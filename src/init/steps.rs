// /init, part two: the model reads what the scan found and writes AGENTS.md and notes.
//   batches   outlines, a few files at a time: each file's role, facts, which files to read in full
//   files     up to MAX_FULL whole files (README, build files, then what the batches asked for)
//   draft     AGENTS.md, notes.md, open questions for the user, commands to check
// What is learned is kept in .hurairah/knowledge.json after every step, so Ctrl+C loses nothing and a
// later /init reads only files whose hash changed.
//
// Every step starts with the same system message and the same project head (name, languages, build
// files, tree), so the server's prefix cache keeps that part from one step to the next.

use super::scan::{FileInfo, Scan};
use crate::json::{self, Json};
use crate::research::steps::{Brain, CANCELLED};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const SYSTEM: &str = include_str!("../../include/init/system.txt");
const BATCH: &str = include_str!("../../include/init/batch.txt");
const FILE: &str = include_str!("../../include/init/file.txt");
const DRAFT: &str = include_str!("../../include/init/draft.txt");

pub const BATCH_CHARS: usize = 6000; // outline text per batch step
pub const MAX_FULL: usize = 20; // whole files read
pub const FULL_CHARS: usize = 8000; // of each whole file
pub const MAX_FACTS: usize = 80;
pub const MAX_UNKNOWNS: usize = 30;
pub const TREE_CHARS: usize = 4000;

#[derive(Debug, Clone, PartialEq)]
pub struct Cmd {
    pub cmd: String,
    pub kind: String, // build, test, run, lint, other
    pub why: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Role {
    pub path: String,
    pub hash: String,
    pub role: String,
}

// what /init knows about the project so far
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Knowledge {
    pub roles: Vec<Role>,
    pub facts: Vec<String>,
    pub unknowns: Vec<String>,
    pub commands: Vec<Cmd>,
    pub read: Vec<(String, String)>,     // whole files read: path, hash
    pub batched: Vec<(String, String)>,  // files whose outline was in a batch: path, hash
    pub want: Vec<String>,               // whole files the batches asked for, kept for a run after Ctrl+C
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Draft {
    pub agents: String,
    pub notes: String,
    pub questions: Vec<String>,
    pub commands: Vec<Cmd>,
}

pub enum Event {
    Say(String), // what it is doing now: "reading outlines 2/5"
}

fn s(v: &Json, k: &str) -> String {
    v.get(k).and_then(Json::as_str).unwrap_or("").trim().to_string()
}

fn strs(v: &Json, k: &str) -> Vec<String> {
    v.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

fn cmds(v: &Json, k: &str) -> Vec<Cmd> {
    v.get(k)
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|c| {
            let cmd = s(c, "cmd");
            if cmd.is_empty() || cmd.contains('\n') || cmd.chars().count() > 200 {
                return None;
            }
            let kind = match s(c, "kind").as_str() {
                k @ ("build" | "test" | "run" | "lint") => k.to_string(),
                _ => "other".to_string(),
            };
            Some(Cmd { cmd, kind, why: s(c, "why") })
        })
        .collect()
}

fn schema(text: &str) -> Json {
    json::parse(text).expect("schema in code")
}

fn batch_schema() -> Json {
    schema(r#"{"type":"object","properties":{"parts":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string"},"role":{"type":"string"}},"required":["path","role"]}},"facts":{"type":"array","items":{"type":"string"}},"read":{"type":"array","items":{"type":"string"}},"unknowns":{"type":"array","items":{"type":"string"}}},"required":["parts","facts","read","unknowns"]}"#)
}

const CMD_SCHEMA: &str = r#"{"type":"array","items":{"type":"object","properties":{"cmd":{"type":"string"},"kind":{"type":"string","enum":["build","test","run","lint","other"]},"why":{"type":"string"}},"required":["cmd","kind"]}}"#;

fn file_schema() -> Json {
    schema(&format!(r#"{{"type":"object","properties":{{"summary":{{"type":"string"}},"facts":{{"type":"array","items":{{"type":"string"}}}},"commands":{},"unknowns":{{"type":"array","items":{{"type":"string"}}}}}},"required":["summary","facts","commands","unknowns"]}}"#, CMD_SCHEMA))
}

fn draft_schema() -> Json {
    schema(&format!(r#"{{"type":"object","properties":{{"agents_md":{{"type":"string"}},"notes":{{"type":"string"}},"questions":{{"type":"array","items":{{"type":"string"}}}},"commands":{}}},"required":["agents_md","notes","questions","commands"]}}"#, CMD_SCHEMA))
}

// the start every step shares
pub fn head(name: &str, scan: &Scan) -> String {
    let langs: Vec<String> = scan.langs.iter().take(8).map(|(l, n)| format!("{} ({})", l, n)).collect();
    let mut tree = super::scan::tree(&scan.files);
    if tree.chars().count() > TREE_CHARS {
        tree = tree.chars().take(TREE_CHARS).collect::<String>() + "\n(more not shown)";
    }
    format!(
        "PROJECT: {}\nFiles: {}{}\nLanguages: {}\nBuild files: {}\nTree:\n{}\n",
        name,
        scan.files.len(),
        if scan.skipped > 0 { format!(" ({} more left out: binary, too big or too many)", scan.skipped) } else { String::new() },
        if langs.is_empty() { "-".into() } else { langs.join(", ") },
        if scan.build_files.is_empty() { "-".into() } else { scan.build_files.join(", ") },
        tree.trim_end()
    )
}

fn push_new(list: &mut Vec<String>, items: Vec<String>, max: usize) {
    for i in items {
        let key = i.to_lowercase();
        if list.len() < max && !list.iter().any(|x| x.to_lowercase() == key) {
            list.push(i);
        }
    }
}

fn push_cmds(list: &mut Vec<Cmd>, items: Vec<Cmd>) {
    for c in items {
        if !list.iter().any(|x| x.cmd == c.cmd) && list.len() < 20 {
            list.push(c);
        }
    }
}

impl Knowledge {
    // what the model is told it already knows (the end of the step, after the shared head)
    pub fn known(&self) -> String {
        let mut k = String::new();
        if !self.facts.is_empty() {
            k.push_str("Facts:\n");
            for f in &self.facts {
                k.push_str(&format!("- {}\n", f));
            }
        }
        if !self.commands.is_empty() {
            k.push_str("Commands seen:\n");
            for c in &self.commands {
                k.push_str(&format!("- `{}` ({}) {}\n", c.cmd, c.kind, c.why));
            }
        }
        if k.is_empty() {
            "(nothing yet)\n".into()
        } else {
            k
        }
    }

    fn roles_text(&self) -> String {
        let mut k = String::new();
        for r in &self.roles {
            k.push_str(&format!("- {}: {}\n", r.path, r.role));
        }
        k
    }

    // a file's old knowledge is dropped when it changed or is gone
    pub fn forget_changed(&mut self, files: &[FileInfo]) {
        let same = |p: &str, h: &str| files.iter().any(|f| f.path == p && f.hash == h);
        self.roles.retain(|r| same(&r.path, &r.hash));
        self.read.retain(|(p, h)| same(p, h));
        self.batched.retain(|(p, h)| same(p, h));
        self.want.retain(|p| files.iter().any(|f| &f.path == p));
    }

    pub fn to_json(&self) -> Json {
        let pairs = |v: &[(String, String)]| Json::Arr(v.iter().map(|(p, h)| Json::Arr(vec![Json::str(p), Json::str(h)])).collect());
        Json::obj(vec![
            ("roles", Json::Arr(self.roles.iter().map(|r| Json::obj(vec![("path", Json::str(&r.path)), ("hash", Json::str(&r.hash)), ("role", Json::str(&r.role))])).collect())),
            ("facts", Json::Arr(self.facts.iter().map(|f| Json::str(f)).collect())),
            ("unknowns", Json::Arr(self.unknowns.iter().map(|f| Json::str(f)).collect())),
            ("commands", Json::Arr(self.commands.iter().map(cmd_json).collect())),
            ("read", pairs(&self.read)),
            ("batched", pairs(&self.batched)),
            ("want", Json::Arr(self.want.iter().map(|w| Json::str(w)).collect())),
        ])
    }

    pub fn from_json(v: &Json) -> Knowledge {
        let pairs = |k: &str| -> Vec<(String, String)> {
            v.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|p| Some((p.at(0)?.as_str()?.to_string(), p.at(1)?.as_str()?.to_string()))).collect()
        };
        Knowledge {
            roles: v.get("roles").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|r| Some(Role { path: s(r, "path"), hash: s(r, "hash"), role: r.get("role")?.as_str()?.to_string() })).collect(),
            facts: strs(v, "facts"),
            unknowns: strs(v, "unknowns"),
            commands: cmds(v, "commands"),
            read: pairs("read"),
            batched: pairs("batched"),
            want: strs(v, "want"),
        }
    }

    pub fn load(path: &Path) -> Knowledge {
        fs::read_to_string(path).ok().and_then(|t| json::parse(&t).ok()).map(|v| Knowledge::from_json(&v)).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::project::write_atomic(path, &self.to_json().dump())
    }
}

pub fn cmd_json(c: &Cmd) -> Json {
    Json::obj(vec![("cmd", Json::str(&c.cmd)), ("kind", Json::str(&c.kind)), ("why", Json::str(&c.why))])
}

// outlines in groups of about BATCH_CHARS, skipping files already batched with the same hash
pub fn batches(files: &[FileInfo], k: &Knowledge) -> Vec<Vec<FileInfo>> {
    let mut out: Vec<Vec<FileInfo>> = vec![];
    let mut cur: Vec<FileInfo> = vec![];
    let mut size = 0;
    for f in files {
        if k.batched.iter().any(|(p, h)| p == &f.path && h == &f.hash) {
            continue;
        }
        let n = f.path.len() + f.outline.iter().map(|o| o.len() + 3).sum::<usize>() + 4;
        if size + n > BATCH_CHARS && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            size = 0;
        }
        size += n;
        cur.push(f.clone());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn batch_text(files: &[FileInfo]) -> String {
    let mut s = String::new();
    for f in files {
        s.push_str(&format!("== {} ({}, {} lines)\n", f.path, if f.lang.is_empty() { "?" } else { &f.lang }, f.lines));
        for o in &f.outline {
            s.push_str(&format!("   {}\n", o));
        }
    }
    s
}

pub fn is_readme(path: &str) -> bool {
    !path.contains('/') && path.to_lowercase().starts_with("readme")
}

// which whole files to read: README and build files at the root first, then what the batches asked for
// (most asked first), then nothing else; already read with the same hash: skipped
pub fn pick_full(files: &[FileInfo], wanted: &[String], k: &Knowledge) -> Vec<FileInfo> {
    let mut picked: Vec<FileInfo> = vec![];
    let done = |f: &FileInfo| k.read.iter().any(|(p, h)| p == &f.path && h == &f.hash);
    let add = |f: &FileInfo, picked: &mut Vec<FileInfo>| {
        if picked.len() < MAX_FULL && !done(f) && !picked.iter().any(|p| p.path == f.path) {
            picked.push(f.clone());
        }
    };
    for f in files.iter().filter(|f| is_readme(&f.path)) {
        add(f, &mut picked);
    }
    for f in files.iter().filter(|f| super::scan::is_build_file(&f.path) && !f.path.contains('/')) {
        add(f, &mut picked);
    }
    let mut counts: Vec<(String, usize)> = vec![];
    for w in wanted {
        match counts.iter_mut().find(|(p, _)| p == w) {
            Some(c) => c.1 += 1,
            None => counts.push((w.clone(), 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    for (w, _) in counts {
        if let Some(f) = files.iter().find(|f| f.path == w) {
            add(f, &mut picked);
        }
    }
    picked
}

pub struct Init<'a> {
    pub root: &'a Path,
    pub name: String,
    pub brain: &'a mut dyn Brain,
    pub on: &'a mut dyn FnMut(Event),
    pub cancel: Arc<AtomicBool>,
    pub knowledge_file: Option<std::path::PathBuf>, // saved after every step
    pub old_agents: Option<String>,                   // AGENTS.md (or CLAUDE.md) already there
}

impl<'a> Init<'a> {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn keep(&self, k: &Knowledge) {
        if let Some(p) = &self.knowledge_file {
            let _ = k.save(p);
        }
    }

    // batches, whole files, then the draft; the knowledge so far comes back even on an error or Ctrl+C
    pub fn run(&mut self, scan: &Scan, mut k: Knowledge) -> (Knowledge, Result<Draft, String>) {
        k.forget_changed(&scan.files);
        let head = head(&self.name, scan);
        let groups = batches(&scan.files, &k);
        for (i, g) in groups.iter().enumerate() {
            if self.stopped() {
                return (k, Err(CANCELLED.into()));
            }
            (self.on)(Event::Say(format!("reading outlines {}/{}", i + 1, groups.len())));
            let user = format!("{}\nKNOWN:\n{}\n{}\nFILES:\n{}", head, k.known(), BATCH.trim(), batch_text(g));
            let v = match self.brain.ask("init outlines", SYSTEM.trim(), &user, &batch_schema(), &self.cancel) {
                Ok(r) => r.value,
                Err(e) => return (k, Err(e)),
            };
            if let Some(parts) = v.get("parts").and_then(Json::as_arr) {
                for p in parts {
                    let (path, role) = (s(p, "path"), s(p, "role"));
                    if let Some(f) = g.iter().find(|f| f.path == path) {
                        if !role.is_empty() {
                            k.roles.retain(|r| r.path != path);
                            k.roles.push(Role { path, hash: f.hash.clone(), role });
                        }
                    }
                }
            }
            push_new(&mut k.facts, strs(&v, "facts"), MAX_FACTS);
            push_new(&mut k.unknowns, strs(&v, "unknowns"), MAX_UNKNOWNS);
            k.want.extend(strs(&v, "read").into_iter().filter(|p| g.iter().any(|f| &f.path == p)).take(4));
            k.batched.extend(g.iter().map(|f| (f.path.clone(), f.hash.clone())));
            self.keep(&k);
        }
        let full = pick_full(&scan.files, &k.want, &k);
        for (i, f) in full.iter().enumerate() {
            if self.stopped() {
                return (k, Err(CANCELLED.into()));
            }
            (self.on)(Event::Say(format!("reading {} ({}/{})", f.path, i + 1, full.len())));
            let text = match fs::read(self.root.join(&f.path)) {
                Ok(b) => String::from_utf8_lossy(&b).to_string(),
                Err(_) => continue,
            };
            let body = if text.chars().count() > FULL_CHARS {
                format!("{}\n(cut: the file has {} lines)", text.chars().take(FULL_CHARS).collect::<String>(), f.lines)
            } else {
                text
            };
            let user = format!("{}\nKNOWN:\n{}\n{}\nFILE {}:\n{}", head, k.known(), FILE.trim(), f.path, body);
            let v = match self.brain.ask("init read", SYSTEM.trim(), &user, &file_schema(), &self.cancel) {
                Ok(r) => r.value,
                Err(e) => return (k, Err(e)),
            };
            let sum = s(&v, "summary");
            if !sum.is_empty() {
                k.roles.retain(|r| r.path != f.path);
                k.roles.push(Role { path: f.path.clone(), hash: f.hash.clone(), role: sum });
            }
            push_new(&mut k.facts, strs(&v, "facts"), MAX_FACTS);
            push_new(&mut k.unknowns, strs(&v, "unknowns"), MAX_UNKNOWNS);
            push_cmds(&mut k.commands, cmds(&v, "commands"));
            k.read.push((f.path.clone(), f.hash.clone()));
            self.keep(&k);
        }
        if self.stopped() {
            return (k, Err(CANCELLED.into()));
        }
        (self.on)(Event::Say("writing AGENTS.md and notes".into()));
        let mut user = format!("{}\nKNOWN:\n{}File roles:\n{}", head, k.known(), k.roles_text());
        if !k.unknowns.is_empty() {
            user.push_str("Open questions so far:\n");
            for u in &k.unknowns {
                user.push_str(&format!("- {}\n", u));
            }
        }
        if let Some(old) = &self.old_agents {
            user.push_str(&format!("\nOLD AGENTS.md:\n{}\n", old));
        }
        user.push_str(&format!("\n{}", DRAFT.trim()));
        let v = match self.brain.ask("init draft", SYSTEM.trim(), &user, &draft_schema(), &self.cancel) {
            Ok(r) => r.value,
            Err(e) => return (k, Err(e)),
        };
        let (notes, _) = crate::project::cut(&s(&v, "notes"), crate::project::NOTES_MAX);
        let mut questions = strs(&v, "questions");
        questions.truncate(5);
        let mut commands = cmds(&v, "commands");
        commands.truncate(10);
        let draft = Draft { agents: s(&v, "agents_md"), notes, questions, commands };
        if draft.agents.is_empty() {
            return (k, Err("the model wrote an empty AGENTS.md".into()));
        }
        (k, Ok(draft))
    }
}
