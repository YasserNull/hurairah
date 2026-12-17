// Code: a repository is cloned shallow (latest commit only, files over 1MB left on the server),
// then read like any unpacked archive: a map of its files, a search through them, one file at a time.
// git runs with prompts off, symlinks checked out as plain files, and no hooks or submodules.

use super::doc;
use super::proc;
use super::url;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub const MAX_FILE: u64 = 1 << 20;
const MAX_FILES: usize = 20000;
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", "dist", "build", "__pycache__", ".venv", "venv", ".gradle", ".idea", ".next"];

const HOSTS: &[&str] = &["github.com", "gitlab.com", "codeberg.org", "bitbucket.org", "git.sr.ht"];

// "https://github.com/a/b/tree/main/src" -> "https://github.com/a/b.git"; None for anything else
pub fn clone_url(link: &str) -> Option<String> {
    let u = url::parse(link)?;
    let host = u.hostname().trim_start_matches("www.");
    if !HOSTS.contains(&host) {
        return None;
    }
    let parts: Vec<&str> = u.path_only().split('/').filter(|s| !s.is_empty()).collect();
    let (owner, name) = (parts.first()?, parts.get(1)?);
    // pages of the site that are not repositories
    if ["orgs", "topics", "search", "settings", "marketplace", "explore", "users", "-", "sponsors", "features"].contains(owner) {
        return None;
    }
    if host == "github.com" && parts.len() > 2 && !["tree", "blob", "commits", "issues", "pulls", "wiki", "releases"].contains(&parts[2]) {
        return None;
    }
    let name = name.trim_end_matches(".git");
    if name.is_empty() || owner.starts_with('.') || name.starts_with('.') {
        return None;
    }
    Some(format!("https://{}/{}/{}.git", host, owner, name))
}

// one file on GitHub: read it raw instead of cloning the whole repository
pub fn github_raw(link: &str) -> Option<String> {
    let u = url::parse(link)?;
    if u.hostname().trim_start_matches("www.") != "github.com" {
        return None;
    }
    let p: Vec<&str> = u.path_only().split('/').filter(|s| !s.is_empty()).collect();
    if p.len() >= 5 && p[2] == "blob" {
        return Some(format!("https://raw.githubusercontent.com/{}/{}/{}", p[0], p[1], p[3..].join("/")));
    }
    None
}

pub fn clone(link: &str, dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let src = clone_url(link).ok_or_else(|| format!("not a repository address: {}", link))?;
    if let Some(d) = dest.parent() {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let mut c = Command::new("git");
    c.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env("GIT_ASKPASS", "true")
        .args(["-c", "core.symlinks=false", "-c", "protocol.file.allow=never", "-c", "core.hooksPath=/dev/null"])
        .args(["clone", "--quiet", "--depth", "1", "--filter=blob:limit=1m", "--single-branch", "--no-tags", "--"])
        .arg(&src)
        .arg(dest);
    proc::run(c, Duration::from_secs(600), 1 << 20, cancel).map(|_| ()).map_err(|e| {
        if e.starts_with("cannot start") {
            "git is not installed (Termux: pkg install git)".to_string()
        } else {
            e
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub path: String, // relative, with "/"
    pub size: u64,
}

// every readable text file, sorted; big, binary and linked files are left out
pub fn files(root: &Path) -> Vec<File> {
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<File>) {
    let mut entries: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
        Err(_) => return,
    };
    entries.sort();
    for p in entries {
        if out.len() >= MAX_FILES {
            return;
        }
        let md = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if md.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                walk(root, &p, out);
            }
        } else if md.is_file() && md.len() <= MAX_FILE && md.len() > 0 {
            if is_binary(&p) {
                continue;
            }
            let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            out.push(File { path: rel, size: md.len() });
        }
    }
}

fn is_binary(p: &Path) -> bool {
    use std::io::Read;
    let mut buf = [0u8; 8192];
    match fs::File::open(p).and_then(|mut f| f.read(&mut buf)) {
        Ok(n) => buf[..n].contains(&0),
        Err(_) => true,
    }
}

// the file list as text the model can read: one line per file, a place per top folder
pub fn map(files: &[File]) -> doc::Doc {
    let mut d = doc::Doc { title: "files".into(), ..Default::default() };
    let mut top = String::new();
    for f in files {
        let t = f.path.split('/').next().unwrap_or("").to_string();
        let t = if f.path.contains('/') { t + "/" } else { String::from("./") };
        if t != top {
            d.places.push(doc::Place { at: d.text.len(), label: t.clone() });
            top = t;
        }
        d.text.push_str(&format!("{} ({} KB)\n", f.path, f.size.div_ceil(1024)));
    }
    d
}

#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub path: String,
    pub line: usize, // from 1
    pub text: String,
}

// lines holding any of the words, ignoring case; the files whose path holds a word come first
pub fn grep(root: &Path, files: &[File], words: &[String], max: usize) -> Vec<Match> {
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).filter(|w| !w.trim().is_empty()).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<&File> = files.iter().collect();
    order.sort_by_key(|f| {
        let p = f.path.to_lowercase();
        !words.iter().any(|w| p.contains(w.as_str()))
    });
    let mut out = Vec::new();
    for f in order {
        let bytes = match doc::read_inside(root, &f.path) {
            Some(b) => b,
            None => continue,
        };
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            let l = line.to_lowercase();
            if words.iter().any(|w| l.contains(w.as_str())) {
                let t: String = line.trim().chars().take(200).collect();
                out.push(Match { path: f.path.clone(), line: i + 1, text: t });
                if out.len() >= max {
                    return out;
                }
            }
        }
    }
    out
}

pub fn read(root: &Path, path: &str) -> Option<doc::Doc> {
    let b = doc::read_inside(root, path)?;
    let mut d = doc::from_text(&String::from_utf8_lossy(&b), path);
    d.title = path.to_string();
    Some(d)
}
