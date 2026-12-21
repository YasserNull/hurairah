// Lessons: what the user taught the model with @learn, kept so it is not told twice.
//   $HURAIRAH_HOME/lessons/lessons.json   {"lessons": [...]}, one entry per lesson (below)
//   $HURAIRAH_HOME/lessons/log.jsonl      one line per event: made, checked, saved, removed, used
//   <project>/.hurairah/lessons/           the same two files for lessons true only in one project:
//                                          their ids are P1, P2... and they are used only there
// Facts (F1, F2..., fact.rs) are kept in the general file beside the lessons: the note is a fact a search
// taught the model, its keywords are the subject's names (whole phrases), and its record is a fact record
// that listens to the prompt.
//
// A lesson has two layers, each switchable in the settings file:
// - text: the note goes before the user's message when one of its keywords is in it
//   (whole words, any case). Simple, and works with any server.
// - note record: an engine record (BadPolyStrata jasosa) kept on the server. It puts the note
//   into the model's thinking when the model goes down the same path again, whatever the words.
//   Only on a server that has it, for the model it was made with.
// A lesson saves only the layers that passed their check. The note is the user's correction in
// the model's words: it is data, shown as it is, and capped.

pub mod server;
pub mod rewrite;
pub mod locate;
pub mod check;
pub mod flow;
pub mod kind;
pub mod ui;
pub mod spy;
pub mod fact;
pub mod factflow;

use crate::json::{self, Json};
use crate::research::store::{now_secs, stamp};
use crate::session;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const MAX_LESSONS: usize = 200;
pub const MAX_NOTE_CHARS: usize = 240;
pub const MAX_NOTE_TOKENS: u64 = 48;
pub const MAX_FEEDBACK: usize = 2000;
pub const MAX_PROMPT: usize = 2000;
pub const MAX_KEYWORD: usize = 32;
pub const MIN_KEYWORDS: usize = 2;
pub const MAX_KEYWORDS: usize = 6;
// text lessons put before one message: at most this many, this many characters in all
pub const TEXT_MAX: usize = 3;
pub const TEXT_CHARS: usize = 600;

#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: String,    // the lesson's name on the server (the record file's name)
    pub model: String, // the server's model id the record was made for (jasosa_model, hex)
    pub step: u64,     // the token step of the reply it was keyed at
    pub action: String, // "note", "both" with @learn +penalty, "fact" for a fact record
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lesson {
    pub id: String, // L1, L2...
    pub created: u64,
    pub note: String,
    pub keywords: Vec<String>,
    pub prompt: String,   // the question the wrong reply answered, cut
    pub feedback: String, // what the user wrote after @learn, cut
    pub model: String,    // the model's name as the server lists it
    pub record: Option<Record>,
    pub text_ok: bool, // the text layer passed its check
    pub fact: bool,    // a fact learned from a search (F1...): keywords are the subject's names
}

pub fn dir() -> PathBuf {
    session::home().join("lessons")
}

// a project's own lessons, beside its AGENTS.md notes
pub fn project_dir(root: &Path) -> PathBuf {
    crate::project::dir(root).join("lessons")
}

// the dir a lesson is kept in: P ids are the project's
pub fn dir_of(id: &str, root: Option<&Path>) -> PathBuf {
    match root {
        Some(r) if is_project_id(id) => project_dir(r),
        _ => dir(),
    }
}

pub fn is_project_id(id: &str) -> bool {
    id.strip_prefix(['P', 'p']).map(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).unwrap_or(false)
}

// The lesson's name on the server. The server keeps one folder of records for each model, so a
// project lesson's name carries the project's id: P1 of one project is never P1 of another.
// "a1b2c3d4-P1" fits the server's names (letters, digits, - and _, at most 32).
pub fn record_name(project_id: Option<&str>, lesson_id: &str) -> String {
    match project_id {
        Some(p) if !p.is_empty() && is_project_id(lesson_id) => format!("{}-{}", p, lesson_id),
        _ => lesson_id.to_string(),
    }
}

// The note records a chat request names: those made for the loaded model, from the lessons it may
// use (every project's general ones and this project's own). An explicit list, not "all", so the
// records of other projects stay out.
pub fn record_ids(lessons: &[Lesson], jasosa: &str) -> Vec<String> {
    let mut v: Vec<String> = lessons.iter().filter_map(|l| l.record.as_ref()).filter(|r| r.model == jasosa).map(|r| r.id.clone()).collect();
    v.dedup();
    v
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

impl Lesson {
    pub fn to_json(&self) -> Json {
        let rec = match &self.record {
            Some(r) => Json::obj(vec![
                ("id", Json::str(&r.id)),
                ("model", Json::str(&r.model)),
                ("step", Json::Num(r.step as f64)),
                ("action", Json::str(&r.action)),
            ]),
            None => Json::Null,
        };
        Json::obj(vec![
            ("id", Json::str(&self.id)),
            ("created", Json::Num(self.created as f64)),
            ("date", Json::str(&stamp(self.created))),
            ("note", Json::str(&self.note)),
            ("keywords", Json::Arr(self.keywords.iter().map(|k| Json::str(k)).collect())),
            ("prompt", Json::str(&cut(&self.prompt, MAX_PROMPT))),
            ("feedback", Json::str(&cut(&self.feedback, MAX_FEEDBACK))),
            ("model", Json::str(&self.model)),
            ("record", rec),
            ("text_ok", Json::Bool(self.text_ok)),
            ("kind", Json::str(if self.fact { "fact" } else { "lesson" })),
        ])
    }

    pub fn from_json(v: &Json) -> Option<Lesson> {
        let s = |o: &Json, k: &str| o.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let id = s(v, "id");
        let note = clean_note(&s(v, "note")).ok()?;
        if check_id(&id).is_err() {
            return None;
        }
        let record = v.get("record").filter(|r| !r.is_null()).and_then(|r| {
            let id = s(r, "id");
            check_id(&id).ok()?;
            Some(Record {
                id,
                model: s(r, "model"),
                step: r.get("step").and_then(Json::as_f64).unwrap_or(0.0) as u64,
                action: match s(r, "action").as_str() {
                    "both" => "both".into(),
                    "fact" => "fact".into(),
                    _ => "note".into(),
                },
            })
        });
        let fact = s(v, "kind") == "fact";
        let words: Vec<String> = v.get("keywords").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|k| k.as_str().map(|x| x.to_string())).collect();
        Some(Lesson {
            id,
            created: v.get("created").and_then(Json::as_f64).unwrap_or(0.0) as u64,
            note,
            keywords: if fact { clean_phrases(&words) } else { clean_keywords(&words) },
            prompt: cut(&s(v, "prompt"), MAX_PROMPT),
            feedback: cut(&s(v, "feedback"), MAX_FEEDBACK),
            model: s(v, "model"),
            record,
            text_ok: v.get("text_ok") == Some(&Json::Bool(true)),
            fact,
        })
    }
}

// L1, L2... and the server's names: letters, digits, - and _ only, so a name is never a path
pub fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 32 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("not a lesson name: {:?}", cut(id, 40)));
    }
    Ok(())
}

// A note as it is kept: one line, its spaces folded, no chat markup that could end the thinking or
// open a turn. Too long or empty is an error, not cut, so what is saved is what was shown.
pub fn clean_note(s: &str) -> Result<String, String> {
    let n = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = n.trim_matches(|c: char| c == '"' || c == '\'' || c == '`').trim().to_string();
    if n.is_empty() {
        return Err("the note is empty".into());
    }
    if n.chars().count() > MAX_NOTE_CHARS {
        return Err(format!("the note is {} characters; at most {}", n.chars().count(), MAX_NOTE_CHARS));
    }
    for bad in ["<|", "<think>", "</think>"] {
        if n.contains(bad) {
            return Err(format!("the note cannot hold {}", bad));
        }
    }
    if n.chars().any(|c| c.is_control()) {
        return Err("the note has control characters".into());
    }
    Ok(n)
}

// the engine keeps note records in printable ASCII; other notes are text lessons only
pub fn record_ok(note: &str) -> bool {
    note.len() <= 400 && note.bytes().all(|b| (0x20..0x7f).contains(&b))
}

// Keywords: lower case, letters and digits with - _ . + #, each at most 32 characters, no repeats,
// at most 6. Fewer than 2 is fine here; the caller says when it needs more.
pub fn clean_keywords(words: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words.iter().flat_map(|w| w.split(|c: char| c == ',' || c.is_whitespace())) {
        let k: String = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '+' && c != '#').to_lowercase();
        if k.is_empty() || k.chars().count() > MAX_KEYWORD {
            continue;
        }
        if !k.chars().all(|c| c.is_alphanumeric() || "-_.+#".contains(c)) {
            continue;
        }
        if !out.contains(&k) {
            out.push(k);
        }
        if out.len() == MAX_KEYWORDS {
            break;
        }
    }
    out
}

pub fn load(dir: &Path) -> Vec<Lesson> {
    let text = match fs::read_to_string(dir.join("lessons.json")) {
        Ok(t) => t,
        Err(_) => return vec![],
    };
    let v = match json::parse(&text) {
        Ok(v) => v,
        Err(_) => return vec![],
    };
    v.get("lessons").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Lesson::from_json).collect()
}

// a temporary file, then rename: a crash leaves the old list or the new one, never half
pub fn save(dir: &Path, lessons: &[Lesson]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let v = Json::obj(vec![("lessons", Json::Arr(lessons.iter().map(Lesson::to_json).collect()))]);
    let tmp = dir.join("lessons.json.tmp");
    fs::write(&tmp, v.dump())?;
    fs::rename(tmp, dir.join("lessons.json"))
}

pub fn next_id(lessons: &[Lesson]) -> String {
    next_id_with(lessons, 'L')
}

// L for lessons kept for every project, P for one project's
pub fn next_id_with(lessons: &[Lesson], prefix: char) -> String {
    let n = lessons.iter().filter_map(|l| l.id.strip_prefix(prefix)?.parse::<u64>().ok()).max().unwrap_or(0);
    format!("{}{}", prefix, n + 1)
}

pub fn find<'a>(lessons: &'a [Lesson], id: &str) -> Option<&'a Lesson> {
    lessons.iter().find(|l| l.id.eq_ignore_ascii_case(id))
}

// One line per event, so what was learned, checked, used or removed can be read later.
// A failed write is not worth stopping for: the log is for reading, not for running.
pub fn log(dir: &Path, event: &str, fields: Vec<(&str, Json)>) {
    let mut kv = vec![("time", Json::Num(now_secs() as f64)), ("event", Json::str(event))];
    kv.extend(fields);
    let line = Json::obj(kv).dump();
    let _ = fs::create_dir_all(dir);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(dir.join("log.jsonl")) {
        let _ = writeln!(f, "{}", line);
    }
}

// A fact's keywords: the subject's names as whole phrases (a name is often two words, and in any script),
// lower case, spaces folded, each at most fact::MAX_SUBJECT characters, no repeats, at most 5.
pub fn clean_phrases(words: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words {
        let k = w.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        let k = k.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
        if k.is_empty() || k.chars().count() > fact::MAX_SUBJECT || k.chars().any(|c| c.is_control()) || k.contains("<|") {
            continue;
        }
        if !out.contains(&k) {
            out.push(k);
        }
        if out.len() == 5 {
            break;
        }
    }
    out
}

// ---- the text layer ----

// a keyword is found as a whole word: what is next to it is not a letter or digit
pub fn has_word(text: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let a = from + i;
        let b = a + word.len();
        let before = text[..a].chars().next_back().map(|c| c.is_alphanumeric()).unwrap_or(false);
        let after = text[b..].chars().next().map(|c| c.is_alphanumeric()).unwrap_or(false);
        if !before && !after {
            return true;
        }
        from = a + text[a..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    false
}

// the keywords of a lesson that are in the message
pub fn matched(l: &Lesson, message: &str) -> Vec<String> {
    let m = message.to_lowercase();
    l.keywords.iter().filter(|k| has_word(&m, k)).cloned().collect()
}

// The text lessons for one message: those whose keywords are in it, most keywords first, then the
// newest; at most TEXT_MAX and TEXT_CHARS of notes in all.
pub fn pick<'a>(lessons: &'a [Lesson], message: &str) -> Vec<(&'a Lesson, Vec<String>)> {
    let mut hits: Vec<(&Lesson, Vec<String>)> = lessons.iter().filter(|l| l.text_ok).map(|l| (l, matched(l, message))).filter(|(_, k)| !k.is_empty()).collect();
    hits.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(b.0.created.cmp(&a.0.created)));
    let mut out = Vec::new();
    let mut chars = 0;
    for h in hits {
        let n = h.0.note.chars().count();
        if out.len() == TEXT_MAX || chars + n > TEXT_CHARS {
            break;
        }
        chars += n;
        out.push(h);
    }
    out
}

// what goes before the user's message: lessons, then facts, each under its own line
pub fn text_block(picked: &[(&Lesson, Vec<String>)]) -> String {
    let mut s = String::new();
    let lessons: Vec<&Lesson> = picked.iter().map(|(l, _)| *l).filter(|l| !l.fact).collect();
    let facts: Vec<&Lesson> = picked.iter().map(|(l, _)| *l).filter(|l| l.fact).collect();
    if !lessons.is_empty() {
        s.push_str("Lessons from this user's earlier corrections (follow them where they apply):\n");
        for l in lessons {
            s.push_str(&format!("- {}\n", l.note));
        }
    }
    if !facts.is_empty() {
        s.push_str("Facts you learned earlier from a search (use them where they apply):\n");
        for l in facts {
            s.push_str(&format!("- {}\n", l.note));
        }
    }
    s
}
