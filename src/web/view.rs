// What the web page gets in place of the terminal's text: the parts of an answer as events with a kind of their own
// (the text as markdown, a tool call, its result, the speed of reading and writing), so the page draws each one
// itself. A saved chat becomes the same events, for /resume and for looking at a chat before it is opened.

use crate::json::Json;
use crate::session::Session;

pub type Part = (String, Json);

// how much of a tool's result the page gets: its start and its end
const RESULT_CHARS: usize = 8000;

pub fn result_text(t: &str) -> String {
    let n = t.chars().count();
    if n <= RESULT_CHARS {
        return t.to_string();
    }
    let half = RESULT_CHARS / 2;
    let head: String = t.chars().take(half).collect();
    let tail: String = t.chars().skip(n - half).collect();
    format!("{}\n[... {} more characters ...]\n{}", head, n - 2 * half, tail)
}

fn text(m: &Json, k: &str) -> String {
    m.get(k).and_then(Json::as_str).unwrap_or("").to_string()
}

// a question as it was typed, without the note an @mention or a skill added
pub fn asked(t: &str) -> &str {
    let end = ["\n\n(The user named", "\n\n(The work needs skills", "\n\n(Load the saved skills", "\n\n(An empty interface is"].iter().filter_map(|m| t.find(m)).min().unwrap_or(t.len());
    t[..end].trim_end()
}

// a list of saved messages as the page's events; the results are matched to their calls by order, as they were made
pub fn parts(messages: &[Json]) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    let mut after_summary = false;
    let mut push = |k: &str, v: Json| out.push((k.to_string(), v));
    for m in messages {
        if crate::compact::is_summary(m) {
            push("note", Json::str("The chat was compacted here: the model went on from a summary."));
            after_summary = true;
            continue;
        }
        if std::mem::take(&mut after_summary) && text(m, "role") == "assistant" && text(m, "content") == crate::compact::ACK {
            continue;
        }
        match text(m, "role").as_str() {
            "user" => push("user", Json::str(asked(&text(m, "content")))),
            "assistant" => {
                let think = text(m, "reasoning");
                if !think.trim().is_empty() {
                    push("think", Json::str(think.trim_matches('\n')));
                    push("think_end", Json::Null);
                }
                let c = text(m, "content");
                if !c.trim().is_empty() {
                    push("md", Json::str(c.trim_matches('\n')));
                }
                for call in m.get("tool_calls").and_then(Json::as_arr).unwrap_or(&[]) {
                    let f = call.get("function");
                    let s = |k: &str| f.and_then(|f| f.get(k)).and_then(Json::as_str).unwrap_or("").to_string();
                    push("call", Json::obj(vec![("name", Json::str(&s("name")))]));
                    push("args", Json::str(&crate::tools::ArgView::default().feed(&s("arguments"))));
                }
            }
            "tool" => push("result", Json::str(&result_text(&text(m, "content")))),
            _ => {}
        }
    }
    out
}

// a whole saved chat: what was before each compaction, then the chat, then an answer that was cut off
pub fn chat(s: &Session) -> Vec<Part> {
    let mut v: Vec<Part> = Vec::new();
    for p in s.archive.iter().filter_map(|p| p.as_arr()) {
        v.extend(parts(p));
    }
    v.extend(parts(&s.messages));
    if let Some(p) = &s.pending {
        if !p.think.trim().is_empty() {
            v.push(("think".into(), Json::str(p.think.trim_matches('\n'))));
            v.push(("think_end".into(), Json::Null));
        }
        if !p.content.trim().is_empty() {
            v.push(("md".into(), Json::str(p.content.trim_end())));
        }
        v.push(("note".into(), Json::str("This answer was cut off while it was written.")));
    }
    v
}

pub fn to_json(v: Vec<Part>) -> Json {
    Json::Arr(v.into_iter().map(|(k, d)| Json::Arr(vec![Json::Str(k), d])).collect())
}

// a chat's id: its file's name without .json (letters, digits and dashes only, so it is never a path)
pub fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn id_of(file: &std::path::Path) -> String {
    file.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string()
}

// the drawer's list: the saved chats, the last one used first, without their messages
pub fn list(all: &[Session]) -> Json {
    Json::Arr(
        all.iter()
            .map(|c| {
                let turns = c.archive.iter().filter_map(|p| p.as_arr()).flatten().chain(c.messages.iter()).filter(|m| text(m, "role") == "user" && !crate::compact::is_summary(m)).count();
                Json::obj(vec![
                    ("id", Json::str(&id_of(&c.file))),
                    ("title", Json::str(c.title.split(" (The user named").next().unwrap_or(""))), // a chat saved before titles left the note out
                    ("model", Json::str(&c.model)),
                    ("updated", Json::Num(c.updated as f64)),
                    ("turns", Json::Num(turns as f64)),
                    ("cut", Json::Bool(c.pending.is_some())),
                ])
            })
            .collect(),
    )
}
