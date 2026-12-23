// Chats are kept on disk so /resume can go back to one. Research has its own folders (research/);
// this is only the conversation.
//   $HURAIRAH_HOME/sessions, else ~/.hurairah/sessions
//   one file per chat: {"title", "model", "created", "updated", "messages": [...]}, and "pending" while an answer is
//   being written: what it has so far and its request, so an answer cut off (the server or hurairah stopped) can go
//   on from where it stopped (/continue, /resume); "archive" once the chat was compacted (/compact): each part
//   of the chat before a compaction, as it was, so /resume draws the whole chat

use crate::json::{self, Json};
use crate::research::store::{now_secs, stamp};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

// $HURAIRAH_HOME, else ~/.hurairah (Termux sets HOME too)
pub fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("HURAIRAH_HOME") {
        return PathBuf::from(h);
    }
    match std::env::var_os("HOME") {
        Some(h) => PathBuf::from(h).join(".hurairah"),
        None => PathBuf::from(".hurairah"),
    }
}

pub fn root() -> PathBuf {
    home().join("sessions")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub file: PathBuf,
    pub title: String,
    pub model: String,
    pub created: u64,
    pub updated: u64,
    pub messages: Vec<Json>,
    pub pending: Option<Pending>,
    pub archive: Vec<Json>, // the chat before each compaction, oldest first (each a list of messages)
}

// An answer not finished yet: its thinking and text so far, the server's id for its request (BadPolyStrata's resume
// store) and the request as it was sent, so the same request goes again with what is written.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub think: String,
    pub content: String,
    pub resume_id: Option<String>,
    pub req: Json,
}

impl Pending {
    pub fn to_json(&self) -> Json {
        let mut kv = vec![("think", Json::str(&self.think)), ("content", Json::str(&self.content))];
        if let Some(id) = &self.resume_id {
            kv.push(("resume_id", Json::str(id)));
        }
        kv.push(("req", self.req.clone()));
        Json::obj(kv)
    }

    // None for anything but an object with a request that has messages
    pub fn from_json(v: &Json) -> Option<Pending> {
        let req = v.get("req")?;
        req.get("messages")?.as_arr()?;
        let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let id = v.get("resume_id").and_then(Json::as_str).filter(|i| crate::api::resume_id_ok(i)).map(|i| i.to_string());
        Some(Pending { think: s("think"), content: s("content"), resume_id: id, req: req.clone() })
    }

    // what was written, in characters (thinking and text)
    pub fn chars(&self) -> usize {
        self.think.chars().count() + self.content.chars().count()
    }
}

// the first question, on one line, for the list
pub fn title_of(messages: &[Json]) -> String {
    let first = messages.iter().find(|m| m.get("role").and_then(Json::as_str) == Some("user"));
    // a compacted chat: its first request is kept in the summary message
    let kept = first.and_then(|m| m.get(crate::compact::KEY)).and_then(|c| c.get("first")).and_then(Json::as_str);
    let text = kept.or_else(|| first.and_then(|m| m.get("content")).and_then(Json::as_str)).unwrap_or("");
    // as it was typed: the note an @ word or a skill adds to the message is not part of its title
    let line = crate::web::view::asked(text).split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 70 {
        line.chars().take(69).collect::<String>() + "…"
    } else {
        line
    }
}

// a chat is worth keeping once it has a question in it
pub fn worth_keeping(messages: &[Json]) -> bool {
    messages.iter().any(|m| m.get("role").and_then(Json::as_str) == Some("user"))
}

// a new file name: the time, then a number when two chats start in the same minute
pub fn new_file(root: &Path) -> PathBuf {
    let base = stamp(now_secs());
    let mut f = root.join(format!("{}.json", base));
    let mut n = 2;
    while f.exists() {
        f = root.join(format!("{}-{}.json", base, n));
        n += 1;
    }
    f
}

impl Session {
    pub fn to_json(&self) -> Json {
        let mut kv = vec![
            ("title", Json::str(&self.title)),
            ("model", Json::str(&self.model)),
            ("created", Json::Num(self.created as f64)),
            ("updated", Json::Num(self.updated as f64)),
            ("messages", Json::Arr(self.messages.clone())),
        ];
        if let Some(p) = &self.pending {
            kv.push(("pending", p.to_json()));
        }
        if !self.archive.is_empty() {
            kv.push(("archive", Json::Arr(self.archive.clone())));
        }
        Json::obj(kv)
    }

    // write a temporary file, then rename: a crash leaves the old chat or the new one, never half
    pub fn save(&self) -> io::Result<()> {
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.file.with_extension("tmp");
        fs::write(&tmp, self.to_json().dump())?;
        fs::rename(tmp, &self.file)
    }

    pub fn load(file: &Path) -> Result<Session, String> {
        let text = fs::read_to_string(file).map_err(|e| format!("{}: {}", file.display(), e))?;
        let v = json::parse(&text).map_err(|e| format!("{}: {}", file.display(), e))?;
        let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let n = |k: &str| v.get(k).and_then(Json::as_f64).unwrap_or(0.0) as u64;
        let messages = v.get("messages").and_then(Json::as_arr).map(|a| a.to_vec()).unwrap_or_default();
        let pending = v.get("pending").and_then(Pending::from_json);
        let archive = v.get("archive").and_then(Json::as_arr).map(|a| a.iter().filter(|p| p.as_arr().is_some()).cloned().collect()).unwrap_or_default();
        Ok(Session { file: file.to_path_buf(), title: s("title"), model: s("model"), created: n("created"), updated: n("updated"), messages, pending, archive })
    }
}

// saved chats, the last one used first
pub fn list(root: &Path) -> Vec<Session> {
    let mut v: Vec<Session> = match fs::read_dir(root) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("json"))
            .filter_map(|p| Session::load(&p).ok())
            .collect(),
        Err(_) => vec![],
    };
    v.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.file.cmp(&a.file)));
    v
}

// "5m ago", "3h ago", "2d ago"
pub fn ago(then: u64, now: u64) -> String {
    let s = now.saturating_sub(then);
    if s < 60 {
        "just now".into()
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else if s < 86400 {
        format!("{}h ago", s / 3600)
    } else {
        format!("{}d ago", s / 86400)
    }
}

// ---- the prompt history (Up and Down at the prompt) ----
// $HURAIRAH_HOME/history: one line sent per line, as a JSON string (so a pasted line keeps its newlines).
// The newest MAX_HISTORY are kept.

pub const MAX_HISTORY: usize = 500;

pub fn history_file() -> PathBuf {
    home().join("history")
}

pub fn history_in(file: &Path) -> Vec<String> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let v: Vec<String> = text.lines().filter_map(|l| json::parse(l).ok()).filter_map(|j| j.as_str().map(|s| s.to_string())).collect();
    let n = v.len().saturating_sub(MAX_HISTORY);
    v[n..].to_vec()
}

pub fn history() -> Vec<String> {
    history_in(&history_file())
}

// appends a line (not the same as the last); when the file holds twice the most kept, it is written
// again with only the newest
pub fn add_history_in(file: &Path, line: &str) {
    if line.trim().is_empty() {
        return;
    }
    if let Some(d) = file.parent() {
        let _ = fs::create_dir_all(d);
    }
    let all = fs::read_to_string(file).unwrap_or_default();
    let one = Json::str(line).dump();
    if all.lines().last() == Some(one.as_str()) {
        return;
    }
    if all.lines().count() + 1 >= 2 * MAX_HISTORY {
        let mut keep = history_in(file);
        keep.push(line.to_string());
        let n = keep.len().saturating_sub(MAX_HISTORY);
        let text: String = keep[n..].iter().map(|l| Json::str(l).dump() + "\n").collect();
        let _ = fs::write(file, text);
        return;
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(file) {
        use std::io::Write;
        let _ = writeln!(f, "{}", one);
    }
}

pub fn add_history(line: &str) {
    add_history_in(&history_file(), line)
}
