// /init, part one: what plain code can learn about a project before the model reads anything.
// Files come from `git ls-files` (tracked and untracked, without ignored ones), else a walk that
// skips the usual build and dependency folders. Binaries and files over MAX_FILE are left out.
// Each file gets its language, its size, a hash (so a later /init reads only what changed) and an
// outline: the lines that define things (functions, types, headings), found by plain line rules.
// The result is kept in .hurairah/map.jsonl, one file per line.

use crate::json::{self, Json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const MAX_FILE: u64 = 1_000_000;
pub const MAX_FILES: usize = 5000; // more than this: the rest are counted, not read
pub const OUTLINE_MAX: usize = 40; // outline lines kept per file

const SKIP_DIRS: &[&str] = &[
    ".git", ".hurairah", "target", "node_modules", "build", "dist", "out", "__pycache__", ".venv", "venv",
    "vendor", ".gradle", ".idea", ".vscode", ".cache", ".next", "coverage", "bin", "obj",
];

#[derive(Debug, Clone, PartialEq)]
pub struct FileInfo {
    pub path: String, // relative to the root, with /
    pub lang: String,
    pub lines: usize,
    pub bytes: u64,
    pub hash: String,
    pub outline: Vec<String>, // "12: fn main()"
    pub imports: Option<Vec<String>>, // what it imports, as written (links.rs); None in a map from before links were kept
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scan {
    pub files: Vec<FileInfo>,
    pub skipped: usize, // binary, too big, or past MAX_FILES
    pub langs: Vec<(String, usize)>, // most files first
    pub build_files: Vec<String>,   // Cargo.toml, package.json, Makefile...: where build and test commands come from
}

// a file of data and no program: no language that is known
pub fn is_data(path: &str) -> bool {
    matches!(lang_of(path), "" | "text" | "json")
}

pub fn lang_of(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name {
        "Makefile" | "makefile" | "GNUmakefile" => return "make",
        "Dockerfile" => return "docker",
        "CMakeLists.txt" => return "cmake",
        _ => {}
    }
    let ext = match name.rfind('.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => return "",
    };
    match ext.to_ascii_lowercase().as_str() {
        "rs" => "rust",
        "py" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "go" => "go",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "rb" => "ruby",
        "php" => "php",
        "cs" => "csharp",
        "lua" => "lua",
        "sh" | "bash" | "zsh" => "shell",
        "md" | "markdown" => "markdown",
        "toml" => "toml",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "html" | "htm" => "html",
        "css" | "scss" => "css",
        "gradle" => "gradle",
        "txt" => "text",
        _ => "",
    }
}

const BUILD_FILES: &[&str] = &[
    "Cargo.toml", "package.json", "Makefile", "makefile", "CMakeLists.txt", "build.gradle", "build.gradle.kts",
    "settings.gradle", "pom.xml", "pyproject.toml", "setup.py", "requirements.txt", "go.mod", "meson.build",
    "Gemfile", "composer.json", "Package.swift", "justfile", "tox.ini", "pytest.ini",
];

pub fn is_build_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    BUILD_FILES.contains(&name)
}

// FNV-1a: enough to see that a file changed
pub fn hash(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", h)
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|&b| b == 0)
}

// the files of the project, relative paths with /
pub fn list(root: &Path) -> Vec<String> {
    if root.join(".git").exists() {
        if let Some(v) = git_files(root) {
            return v;
        }
    }
    let mut v = vec![];
    walk(root, root, &mut v);
    v.sort();
    v
}

fn git_files(root: &Path) -> Option<Vec<String>> {
    let out = Command::new("git")
        .args(["ls-files", "-co", "--exclude-standard", "-z"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut v: Vec<String> = out
        .stdout
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).to_string())
        // what git does not ignore can still be a build's output when the project has no ignore file for it:
        // the usual build and dependency folders are left out here too, as the walk does
        .filter(|p| !p.split('/').any(|part| part == ".hurairah" || SKIP_DIRS.contains(&part)))
        .collect();
    v.sort();
    v.dedup();
    Some(v)
}

fn walk(root: &Path, dir: &Path, v: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                walk(root, &p, v);
            }
        } else if ft.is_file() {
            if let Ok(rel) = p.strip_prefix(root) {
                v.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

fn cut_line(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.chars().count() > max {
        t.chars().take(max - 1).collect::<String>() + "…"
    } else {
        t.to_string()
    }
}

// does this line define something worth listing?
pub fn defines(lang: &str, line: &str) -> bool {
    let t = line.trim_start();
    let indent = line.len() - t.len();
    let starts = |ps: &[&str]| ps.iter().any(|p| t.starts_with(p));
    match lang {
        "rust" => starts(&[
            "fn ", "pub fn ", "pub(crate) fn ", "async fn ", "pub async fn ", "struct ", "pub struct ", "enum ",
            "pub enum ", "trait ", "pub trait ", "impl", "mod ", "pub mod ", "macro_rules!", "const ", "pub const ",
            "type ", "pub type ",
        ]),
        "python" => starts(&["def ", "async def ", "class "]),
        "javascript" | "typescript" => {
            indent == 0
                && (starts(&["function ", "async function ", "class ", "export ", "interface ", "type "])
                    || (t.starts_with("const ") && (t.contains("=>") || t.contains("function"))))
        }
        "go" => starts(&["func ", "type "]),
        "ruby" => starts(&["def ", "class ", "module "]),
        "php" => t.contains("function ") || starts(&["class ", "interface ", "trait "]),
        "lua" => starts(&["function ", "local function "]),
        "shell" => (t.contains("() {") || t.starts_with("function ")) && indent == 0,
        "markdown" => t.starts_with('#') && indent == 0,
        "make" => indent == 0 && !t.starts_with('#') && !t.starts_with('.') && t.contains(':') && !t.contains(":=") && !t.contains('='),
        "toml" => t.starts_with('['),
        "c" | "cpp" | "java" | "kotlin" | "swift" | "csharp" => {
            let keyword = starts(&["if", "for", "while", "switch", "return", "else", "do ", "case", "catch", "}", "//", "*", "/*", "#"]);
            starts(&["class ", "struct ", "interface ", "enum ", "fun ", "func ", "public ", "private ", "protected ", "internal ", "typedef ", "namespace "])
                || (indent == 0 && !keyword && t.contains('(') && (t.ends_with('{') || t.ends_with(')')) && !t.ends_with(';'))
        }
        _ => false,
    }
}

pub fn outline(lang: &str, text: &str) -> Vec<String> {
    let mut v = vec![];
    for (i, line) in text.lines().enumerate() {
        if defines(lang, line) {
            v.push(format!("{}: {}", i + 1, cut_line(line.trim_end_matches('{').trim_end(), 120)));
            if v.len() >= OUTLINE_MAX {
                break;
            }
        }
    }
    v
}

// reads every file once; `old` (from the last map) keeps the outline of files whose hash did not change
pub fn scan(root: &Path, old: &[FileInfo]) -> Scan {
    let mut s = Scan::default();
    let mut langs: BTreeMap<String, usize> = BTreeMap::new();
    for path in list(root) {
        // the model gets AGENTS.md on its own (OLD AGENTS.md), and /init writes it: not part of the map
        if path == "AGENTS.md" {
            continue;
        }
        if is_build_file(&path) {
            s.build_files.push(path.clone());
        }
        if s.files.len() >= MAX_FILES {
            s.skipped += 1;
            continue;
        }
        let full: PathBuf = root.join(&path);
        let size = match fs::metadata(&full) {
            Ok(m) if m.is_file() => m.len(),
            _ => continue,
        };
        if size > MAX_FILE {
            s.skipped += 1;
            continue;
        }
        let Ok(bytes) = fs::read(&full) else { continue };
        if is_binary(&bytes) {
            s.skipped += 1;
            continue;
        }
        let h = hash(&bytes);
        let lang = lang_of(&path).to_string();
        if let Some(o) = old.iter().find(|f| f.path == path && f.hash == h && f.imports.is_some()) {
            *langs.entry(lang.clone()).or_default() += 1;
            s.files.push(o.clone());
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        *langs.entry(lang.clone()).or_default() += 1;
        s.files.push(FileInfo { outline: outline(&lang, &text), imports: Some(super::links::imports(&lang, &text)), lines: text.lines().count(), bytes: size, hash: h, lang, path });
    }
    let mut l: Vec<(String, usize)> = langs.into_iter().filter(|(k, _)| !k.is_empty()).collect();
    l.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    s.langs = l;
    s
}

impl FileInfo {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("path", Json::str(&self.path)),
            ("lang", Json::str(&self.lang)),
            ("lines", Json::Num(self.lines as f64)),
            ("bytes", Json::Num(self.bytes as f64)),
            ("hash", Json::str(&self.hash)),
            ("outline", Json::Arr(self.outline.iter().map(|o| Json::str(o)).collect())),
            ("imports", Json::Arr(self.imports.as_deref().unwrap_or(&[]).iter().map(|o| Json::str(o)).collect())),
        ])
    }

    pub fn from_json(v: &Json) -> Option<FileInfo> {
        Some(FileInfo {
            path: v.get("path")?.as_str()?.to_string(),
            lang: v.get("lang").and_then(Json::as_str).unwrap_or("").to_string(),
            lines: v.get("lines").and_then(Json::as_f64).unwrap_or(0.0) as usize,
            bytes: v.get("bytes").and_then(Json::as_f64).unwrap_or(0.0) as u64,
            hash: v.get("hash")?.as_str()?.to_string(),
            outline: v.get("outline").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|o| o.as_str().map(String::from)).collect(),
            imports: v.get("imports").and_then(Json::as_arr).map(|a| a.iter().filter_map(|o| o.as_str().map(String::from)).collect()),
        })
    }
}

pub fn save_map(path: &Path, files: &[FileInfo]) -> std::io::Result<()> {
    let mut s = String::new();
    for f in files {
        s.push_str(&f.to_json().dump());
        s.push('\n');
    }
    crate::project::write_atomic(path, &s)
}

pub fn load_map(path: &Path) -> Vec<FileInfo> {
    let Ok(text) = fs::read_to_string(path) else { return vec![] };
    text.lines().filter_map(|l| json::parse(l).ok()).filter_map(|v| FileInfo::from_json(&v)).collect()
}

// which files changed since the last map: (new or changed, gone)
pub fn changes(old: &[FileInfo], new: &[FileInfo]) -> (Vec<String>, Vec<String>) {
    let changed = new.iter().filter(|n| !old.iter().any(|o| o.path == n.path && o.hash == n.hash)).map(|n| n.path.clone()).collect();
    let gone = old.iter().filter(|o| !new.iter().any(|n| n.path == o.path)).map(|o| o.path.clone()).collect();
    (changed, gone)
}

// the folder tree for the model, two levels deep, with file counts
pub fn tree(files: &[FileInfo]) -> String {
    let mut dirs: std::collections::BTreeSet<String> = Default::default();
    let mut s = String::new();
    for f in files {
        let parts: Vec<&str> = f.path.split('/').collect();
        if parts.len() == 1 {
            s.push_str(&f.path);
            s.push('\n');
        }
        if parts.len() >= 2 {
            dirs.insert(format!("{}/", parts[0]));
        }
        if parts.len() >= 3 {
            dirs.insert(format!("{}/{}/", parts[0], parts[1]));
        }
    }
    for d in &dirs {
        let depth = d.matches('/').count() - 1;
        let total = files.iter().filter(|f| f.path.starts_with(d.as_str())).count();
        s.push_str(&format!("{}{} ({} file{})\n", "  ".repeat(depth), d, total, if total == 1 { "" } else { "s" }));
    }
    s
}
