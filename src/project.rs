// The project hurairah runs in. Everything it learns about one project stays in that project:
//   <root>/.hurairah/            (git ignores it: its own .gitignore says "*")
//     project.json               {"id", "created", "root"}: the id keeps project lessons apart
//     notes.md                   short notes /init writes for the model, at most NOTES_MAX characters
//     map.jsonl, init.log.jsonl, lessons/, learn/   (written by /init and topic learning)
//   <root>/AGENTS.md             what /init writes for people and the model; CLAUDE.md is read when it is missing
// The root is the nearest folder with .git, else the folder hurairah started in.
// $HOME and / are never a project: a chat started there has no project block.

use crate::json::{self, Json};
use crate::research::store::now_secs;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

pub const AGENTS_MAX: usize = 6000;
pub const NOTES_MAX: usize = 1200;
pub const DIR: &str = ".hurairah";

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub root: PathBuf,
    pub id: String,                       // empty until .hurairah/project.json exists
    pub agents: Option<(String, String)>, // (file name, text cut to AGENTS_MAX)
    pub agents_cut: bool,
    pub notes: String, // cut to NOTES_MAX
    pub notes_cut: bool,
}

// the nearest folder with .git at or above `cwd`, else `cwd`; None for $HOME and /
pub fn find_root(cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let mut at = Some(cwd);
    let mut root = cwd;
    while let Some(p) = at {
        if p.join(".git").exists() {
            root = p;
            break;
        }
        at = p.parent();
    }
    let bad = root.parent().is_none() || home.map(|h| same(h, root)).unwrap_or(false);
    if bad {
        None
    } else {
        Some(root.to_path_buf())
    }
}

fn same(a: &Path, b: &Path) -> bool {
    let ca = fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let cb = fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    ca == cb
}

// the project for the folder hurairah started in
pub fn here() -> Option<Project> {
    let cwd = std::env::current_dir().ok()?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    find_root(&cwd, home.as_deref()).map(|r| load(&r))
}

pub fn dir(root: &Path) -> PathBuf {
    root.join(DIR)
}

// creates .hurairah/ with its .gitignore and project.json; returns the id (an old one stays)
pub fn ensure(root: &Path) -> io::Result<String> {
    let d = dir(root);
    fs::create_dir_all(&d)?;
    let ignore = d.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, "*\n")?;
    }
    if let Some(id) = read_id(root) {
        return Ok(id);
    }
    let id = new_id(root);
    let v = Json::obj(vec![
        ("id", Json::str(&id)),
        ("created", Json::Num(now_secs() as f64)),
        ("root", Json::str(&root.to_string_lossy())),
    ]);
    write_atomic(&d.join("project.json"), &v.dump())?;
    Ok(id)
}

fn read_id(root: &Path) -> Option<String> {
    let text = fs::read_to_string(dir(root).join("project.json")).ok()?;
    let v = json::parse(&text).ok()?;
    let id = v.get("id")?.as_str()?;
    if id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(id.to_string())
    } else {
        None
    }
}

// 8 hex digits from the path and the time: two projects never share one by chance
fn new_id(root: &Path) -> String {
    let mut h = DefaultHasher::new();
    root.hash(&mut h);
    std::time::SystemTime::now().hash(&mut h);
    std::process::id().hash(&mut h);
    format!("{:08x}", h.finish() as u32)
}

pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

// cut at a line end before `max` characters
pub fn cut(text: &str, max: usize) -> (String, bool) {
    let t = text.trim();
    if t.chars().count() <= max {
        return (t.to_string(), false);
    }
    let head: String = t.chars().take(max).collect();
    let end = head.rfind('\n').filter(|&i| i > max / 2).unwrap_or(head.len());
    (head[..end].trim_end().to_string(), true)
}

pub fn load(root: &Path) -> Project {
    let mut agents = None;
    let mut agents_cut = false;
    for name in ["AGENTS.md", "CLAUDE.md"] {
        if let Ok(t) = fs::read_to_string(root.join(name)) {
            if t.trim().is_empty() {
                continue;
            }
            let (text, c) = cut(&t, AGENTS_MAX);
            agents = Some((name.to_string(), text));
            agents_cut = c;
            break;
        }
    }
    let (notes, notes_cut) = match fs::read_to_string(dir(root).join("notes.md")) {
        Ok(t) => cut(&t, NOTES_MAX),
        Err(_) => (String::new(), false),
    };
    Project { root: root.to_path_buf(), id: read_id(root).unwrap_or_default(), agents, agents_cut, notes, notes_cut }
}

pub fn save_notes(root: &Path, text: &str) -> io::Result<()> {
    ensure(root)?;
    let (t, _) = cut(text, NOTES_MAX);
    write_atomic(&dir(root).join("notes.md"), &(t + "\n"))
}

impl Project {
    // what goes into the system message once per chat (and is kept with the chat for /resume)
    pub fn block(&self) -> String {
        let mut s = format!("# Project\nRoot: {}\n", self.root.display());
        if let Some((name, text)) = &self.agents {
            s.push_str(&format!("\n## {} (from the project root)\n{}\n", name, text));
            if self.agents_cut {
                s.push_str("(cut here; read the file for the rest)\n");
            }
        }
        if !self.notes.is_empty() {
            // the notes describe the project as it was when /init wrote them: a later request in the same folder can
            // be about something else (a real run's notes still said a goal from an earlier request), so the
            // request comes first where they differ
            let when = fs::metadata(dir(&self.root).join("notes.md"))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| format!(" on {} UTC", stamp_day(d.as_secs())))
                .unwrap_or_default();
            s.push_str(&format!(
                "\n## Notes (your own notes on this project, written by /init{}: they say what the project was then; where they differ from the user's request now, the request is right)\n{}\n",
                when, self.notes
            ));
        }
        s
    }

    // research and topic learning get the notes only
    pub fn notes_block(&self) -> String {
        if self.notes.is_empty() {
            String::new()
        } else {
            format!("Project notes ({}):\n{}\n", self.root.display(), self.notes)
        }
    }

    pub fn has_context(&self) -> bool {
        self.agents.is_some() || !self.notes.is_empty()
    }
}

// a day and time as YYYY-MM-DD HH:MM, from seconds since 1970 (UTC)
fn stamp_day(secs: u64) -> String {
    let t = crate::research::store::stamp(secs); // YYYYMMDD-HHMM
    format!("{}-{}-{} {}:{}", &t[0..4], &t[4..6], &t[6..8], &t[9..11], &t[11..13])
}
