// /compact and /auto-compact: when the chat nears the end of the model's context, the model writes a summary of it
// in a request at the end of the chat (the same start as the last request, so the server reads only that request),
// and the chat starts again from: the system prompt, one message with the summary and what is kept word for word
// (the user's first request, the to-do list, the files changed, the last tool results), and, in an open turn, the
// user's last message. The whole chat before that is kept in the session file (archive) for /resume.
//
// Why a summary by the model and not only cutting: cut tool results change the chat's start (the server reads it all
// again) and the chat still grows; a summary makes the next prompt small, and one read of it is cheap.

use crate::json::{self, Json};

pub const PROMPT: &str = include_str!("../include/compact.txt");

// before the summary request's text, as the advisor's note is: it is not part of the chat
pub const NOTE: &str = "[This message is from hurairah, not the user, and it is not part of the chat: answer it with text only, in the form it asks for, and call no tool.]";

// /auto-compact's default: the chat is compacted once the next prompt would be this much of the context
pub const DEFAULT_PERCENT: u8 = 75;
pub const MIN_PERCENT: u8 = 30;
pub const MAX_PERCENT: u8 = 95;

pub const MAX_FIRST: usize = 6000; // characters of the first request kept
pub const MAX_RESULT: usize = 4000; // characters of each kept tool result (its start and its end)
pub const RESULTS_KEPT: usize = 2;
pub const MIN_ROOM: u64 = 1024; // tokens the summary needs at least; less room: no summary, only what is kept
const MARGIN: u64 = 256; // tokens left free so the summary request's own text and template fit

// the summary message's own key (kept on this side, never sent): what the next compaction takes from it
pub const KEY: &str = "compacted";

pub const ACK: &str = "I have the summary of the chat so far, and I go on from it.";

// added to the user's last message when the turn was already under way: it is not started again
pub const CONTINUE_NOTE: &str = "[hurairah: the chat was compacted while you were working on this message. The summary and the last tool results above say what you already did: go on from there, do not start again.]";

// what goes from the old chat into the new one word for word
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Kept {
    pub first: String,                  // the user's first request (an earlier compaction's when there was one)
    pub files: Vec<String>,             // files written or edited, in the order first touched
    pub results: Vec<(String, String)>, // the last tool results: the tool's name and its text
    pub last_user: Option<Json>,        // the user's last message as stored (with its lessons)
    pub worked: bool,                   // something came after that message (an answer, calls, results)
}

fn role(m: &Json) -> &str {
    m.get("role").and_then(Json::as_str).unwrap_or("")
}

fn text(m: &Json) -> &str {
    m.get("content").and_then(Json::as_str).unwrap_or("")
}

pub fn is_summary(m: &Json) -> bool {
    m.get(KEY).is_some()
}

fn chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// the start and the end of a long text, with a line where the middle was
pub fn ends(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        return s.to_string();
    }
    let half = n / 2;
    let head: String = s.chars().take(half).collect();
    let tail: String = s.chars().skip(count - half).collect();
    format!("{}\n[... {} characters left out ...]\n{}", head, count - 2 * half, tail)
}

// the paths the write and edit calls in the chat named
fn touched(m: &Json, files: &mut Vec<String>) {
    for c in m.get("tool_calls").and_then(Json::as_arr).unwrap_or(&[]) {
        let f = c.get("function");
        let name = f.and_then(|f| f.get("name")).and_then(Json::as_str).unwrap_or("");
        if name != "write" && name != "edit" {
            continue;
        }
        let args = f.and_then(|f| f.get("arguments")).and_then(Json::as_str).unwrap_or("{}");
        if let Some(p) = json::parse(args).ok().and_then(|a| a.get("path").and_then(Json::as_str).map(|s| s.trim().to_string())) {
            if !p.is_empty() && !files.contains(&p) {
                files.push(p);
            }
        }
    }
}

pub fn kept(messages: &[Json]) -> Kept {
    let mut k = Kept::default();
    let mut names: Vec<(String, String)> = Vec::new(); // call id, tool name
    let mut results: Vec<(String, String)> = Vec::new();
    let mut last_user: Option<usize> = None;
    for (i, m) in messages.iter().enumerate() {
        if let Some(c) = m.get(KEY) {
            if let Some(f) = c.get("first").and_then(Json::as_str) {
                k.first = f.to_string();
            }
            for p in c.get("files").and_then(Json::as_arr).unwrap_or(&[]) {
                if let Some(p) = p.as_str() {
                    if !k.files.iter().any(|x| x == p) {
                        k.files.push(p.to_string());
                    }
                }
            }
            continue;
        }
        match role(m) {
            "user" => {
                if k.first.is_empty() {
                    k.first = chars(text(m), MAX_FIRST);
                }
                last_user = Some(i);
            }
            "assistant" => {
                for c in m.get("tool_calls").and_then(Json::as_arr).unwrap_or(&[]) {
                    let id = c.get("id").and_then(Json::as_str).unwrap_or("").to_string();
                    let name = c.get("function").and_then(|f| f.get("name")).and_then(Json::as_str).unwrap_or("").to_string();
                    names.push((id, name));
                }
                touched(m, &mut k.files);
            }
            "tool" => {
                let id = m.get("tool_call_id").and_then(Json::as_str).unwrap_or("");
                let name = names.iter().rev().find(|(i, _)| i == id).map(|(_, n)| n.clone()).unwrap_or_else(|| "tool".into());
                results.push((name, ends(text(m), MAX_RESULT)));
            }
            _ => {}
        }
    }
    let from = results.len().saturating_sub(RESULTS_KEPT);
    k.results = results.split_off(from);
    if let Some(i) = last_user {
        k.last_user = Some(messages[i].clone());
        k.worked = i + 1 < messages.len();
    }
    k
}

// the summary as the model wrote it, without thinking it left in the text
pub fn clean(summary: &str) -> String {
    let mut s = summary.to_string();
    while let (Some(a), Some(b)) = (s.find("<think>"), s.find("</think>")) {
        if b < a {
            break;
        }
        s.replace_range(a..b + "</think>".len(), "");
    }
    if let Some(b) = s.find("</think>") {
        s = s[b + "</think>".len()..].to_string();
    }
    s.trim().to_string()
}

// the message that stands for the old chat
pub fn summary_text(k: &Kept, summary: &str, todo: &[String], open: bool) -> String {
    let mut t = String::from("[The chat before this point was compacted to save context. This is what it holds.]\n");
    if !k.first.trim().is_empty() {
        t.push_str(&format!("\nThe user's first request:\n{}\n", k.first.trim()));
    }
    if summary.trim().is_empty() {
        t.push_str("\nSummary of the chat so far: none could be written; what is below is what was kept.\n");
    } else {
        t.push_str(&format!("\nSummary of the chat so far:\n{}\n", summary.trim()));
    }
    if !todo.is_empty() {
        t.push_str(&format!("\n{}\n", todo.join("\n")));
    }
    if !k.files.is_empty() {
        t.push_str("\nFiles changed in this chat:\n");
        for f in &k.files {
            t.push_str(&format!("- {}\n", f));
        }
    }
    if !k.results.is_empty() {
        t.push_str("\nThe last tool results:\n");
        for (name, r) in &k.results {
            t.push_str(&format!("--- {} ---\n{}\n", name, r.trim_end()));
        }
    }
    // a chat compacted between turns: the last message is in the summary; in an open turn it follows as it is
    if !open {
        if let Some(u) = &k.last_user {
            if !is_summary(u) {
                t.push_str(&format!("\nThe user's last message (answered):\n{}\n", ends(text(u), MAX_FIRST)));
            }
        }
    }
    t
}

// The new chat. `open`: a turn is under way (the next request answers the user's last message), so that message
// follows the summary as it is, with a note when work on it had already started.
pub fn rebuild(messages: &[Json], summary: &str, todo: &[String], open: bool) -> Vec<Json> {
    let k = kept(messages);
    let mut out: Vec<Json> = Vec::new();
    if let Some(sys) = messages.first().filter(|m| role(m) == "system") {
        out.push(sys.clone());
    }
    let mut files = Vec::new();
    for f in &k.files {
        files.push(Json::str(f));
    }
    let info = Json::obj(vec![("first", Json::str(&k.first)), ("files", Json::Arr(files))]);
    out.push(Json::obj(vec![("role", Json::str("user")), ("content", Json::str(&summary_text(&k, summary, todo, open))), (KEY, info)]));
    out.push(Json::obj(vec![("role", Json::str("assistant")), ("content", Json::str(ACK))]));
    if open {
        if let Some(u) = k.last_user.as_ref().filter(|u| !is_summary(u)) {
            let mut u = u.clone();
            if k.worked {
                if let Json::Obj(kv) = &mut u {
                    for (key, v) in kv.iter_mut() {
                        if key == "content" {
                            let c = v.as_str().unwrap_or("").to_string();
                            if !c.ends_with(CONTINUE_NOTE) {
                                *v = Json::str(&format!("{}\n\n{}", c, CONTINUE_NOTE));
                            }
                        }
                    }
                }
            }
            out.push(u);
        }
    }
    out
}

// The chat compacted between two turns to make room for a helper's request at its end (the code review). The user's last
// message and the answer to it follow the summary: with the answer in the summary only, the next turn did not see that
// the message was answered, and a worker's report would be the line that takes the summary.
pub fn rebuild_answered(messages: &[Json], summary: &str, todo: &[String]) -> Vec<Json> {
    let mut out = rebuild(messages, summary, todo, true);
    let from = messages.iter().rposition(|m| role(m) == "user").map(|i| i + 1).unwrap_or(messages.len());
    let answer = messages[from..].iter().rev().find(|m| role(m) == "assistant" && !text(m).trim().is_empty()).map(|m| ends(text(m).trim(), MAX_FIRST));
    // (no message of the user's follows an earlier summary: there is nothing to answer)
    if let (Some(answer), Some("user")) = (answer, out.last().map(role)) {
        if let Some(Json::Obj(kv)) = out.last_mut() {
            for (_, v) in kv.iter_mut().filter(|(k, _)| k == "content") {
                *v = Json::str(v.as_str().unwrap_or("").trim_end_matches(CONTINUE_NOTE).trim_end());
            }
        }
        out.push(Json::obj(vec![("role", Json::str("assistant")), ("content", Json::str(&answer))]));
    }
    out
}

// tokens a list of messages may take: UTF-8 bytes over 3 (code is about 3.5 bytes a token, Arabic about 2 to 3:
// this guesses high, so the chat is compacted a little early rather than late)
pub fn estimate(messages: &[Json]) -> u64 {
    let mut bytes = 0usize;
    for m in messages {
        bytes += text(m).len() + 8;
        for c in m.get("tool_calls").and_then(Json::as_arr).unwrap_or(&[]) {
            bytes += c.dump().len();
        }
    }
    (bytes / 3) as u64
}

// the next prompt is `used` tokens of `ctx`: is it time? 0 percent: never (off)
pub fn due(used: u64, ctx: u64, percent: u8) -> bool {
    percent > 0 && ctx > 0 && used * 100 >= ctx * percent as u64
}

// the most tokens the summary may take, with `used` tokens of `ctx` in the chat; None: no room for one
pub fn budget(used: u64, ctx: u64) -> Option<u64> {
    let room = ctx.checked_sub(used + MARGIN)?;
    if room < MIN_ROOM {
        return None;
    }
    Some(room.min((ctx / 4).max(MIN_ROOM)))
}

// /auto-compact's value from text: on (the default percent), off (0), or a percent
pub fn percent_named(v: &str) -> Option<u8> {
    match v {
        "on" => Some(DEFAULT_PERCENT),
        "off" => Some(0),
        _ => v.trim_end_matches('%').parse::<u8>().ok().filter(|p| (MIN_PERCENT..=MAX_PERCENT).contains(p)),
    }
}
