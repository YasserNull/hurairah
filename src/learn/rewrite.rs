// @learn, part 1: the model turns the user's correction into one short note in its own words, picks
// keywords for the text layer, and quotes the sentence of its earlier reply where it should have acted
// differently (part 2 finds that sentence's step in the reply's trace).
//
// The model answers in three lines:
//   NOTE: Ask which library version the user has before writing code. GTK here is 1.0: use aa, not xx.
//   KEYWORDS: gtk, version, library
//   QUOTE: I'll write the window with xx() since it is the usual way.
// A reply that does not fit is asked once more; a note over the token limit is asked once to be shorter.

use super::{clean_keywords, clean_note, MAX_FEEDBACK, MIN_KEYWORDS};
use crate::json::Json;

#[derive(Debug, Clone, PartialEq)]
pub struct Rewrite {
    pub note: String,
    pub keywords: Vec<String>,
    pub quote: Option<String>,
    pub project: Option<bool>, // SCOPE: true for "project", false for "general"; None: not asked or not said
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

fn head(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if t.len() < s.len() {
        t + "\n[...]"
    } else {
        t
    }
}

const SYSTEM: &str = "You turn a user's correction into a lesson for yourself. Answer with exactly three lines and nothing else:\n\
NOTE: one instruction to yourself, in your own words, in plain English (ASCII only), under 40 tokens. Say what to do next time, with the concrete facts the user gave (versions, names, what to use instead). No quotes, no markdown.\n\
KEYWORDS: 2 to 6 single words, comma separated, that a future question on this subject would contain (for example a library or tool name). Lower case.\n\
QUOTE: one sentence copied exactly, word for word, from your earlier reply (from the thinking if there is one), where you should have acted differently. Copy it; do not change it.";

// In a project, a fourth line: is the lesson true only here, or anywhere?
const SCOPE: &str = "\nSCOPE: project if the lesson is only true in this project (its own code, files, paths, tools or rules), general if it holds in any project.";

// The messages that ask for the rewrite. The thinking and the answer are cut so the request stays small:
// the start of each is where the reply took its path.
pub fn request(question: &str, thinking: &str, answer: &str, feedback: &str) -> Vec<Json> {
    request_in(None, question, thinking, answer, feedback)
}

// `project`: the project's name when the chat is in one; the model then also says the lesson's scope
pub fn request_in(project: Option<&str>, question: &str, thinking: &str, answer: &str, feedback: &str) -> Vec<Json> {
    let mut u = String::new();
    if let Some(p) = project {
        u.push_str(&format!("This chat is in the project {}.\n\n", p));
    }
    u.push_str("The user asked:\n");
    u.push_str(&head(question, 2000));
    if !thinking.trim().is_empty() {
        u.push_str("\n\nYour thinking then:\n");
        u.push_str(&head(thinking.trim(), 6000));
    }
    u.push_str("\n\nYour answer then:\n");
    u.push_str(&head(answer.trim(), 3000));
    u.push_str("\n\nThe user's correction:\n");
    u.push_str(&head(feedback.trim(), MAX_FEEDBACK));
    let system = if project.is_some() { SYSTEM.replace("exactly three lines", "exactly four lines") + SCOPE } else { SYSTEM.to_string() };
    vec![msg("system", &system), msg("user", &u)]
}

pub fn shorter(note: &str, tokens: u64) -> Vec<Json> {
    let u = format!(
        "This note is {} tokens; it must be under 40. Write it shorter, keeping every concrete fact. Answer with one line:\nNOTE: ...\n\nThe note:\n{}",
        tokens, note
    );
    vec![msg("user", &u)]
}

// the value of a "NAME:" line, markdown bold and bullets allowed around the name
fn field(text: &str, name: &str) -> Option<String> {
    for l in text.lines() {
        let l = l.trim().trim_start_matches(['-', '*', '#', ' ']).trim();
        let l = l.strip_prefix("**").unwrap_or(l);
        if l.get(..name.len()).map(|h| h.eq_ignore_ascii_case(name)).unwrap_or(false) {
            let rest = l[name.len()..].trim_start_matches('*').trim_start();
            if let Some(v) = rest.strip_prefix(':') {
                let v = v.trim().trim_start_matches("**").trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

pub fn parse(text: &str) -> Result<Rewrite, String> {
    let note = clean_note(&field(text, "NOTE").ok_or("no NOTE line")?)?;
    let words: Vec<String> = field(text, "KEYWORDS").map(|k| vec![k]).unwrap_or_default();
    let keywords = clean_keywords(&words);
    if keywords.len() < MIN_KEYWORDS {
        return Err(format!("{} keywords; at least {}", keywords.len(), MIN_KEYWORDS));
    }
    let quote = field(text, "QUOTE").map(|q| q.trim_matches(|c: char| c == '"' || c == '\u{201c}' || c == '\u{201d}' || c == '`').trim().to_string()).filter(|q| !q.is_empty());
    let project = field(text, "SCOPE").and_then(|v| {
        let v = v.to_lowercase();
        if v.starts_with("project") {
            Some(true)
        } else if v.starts_with("general") || v.starts_with("global") || v.starts_with("any") {
            Some(false)
        } else {
            None
        }
    });
    Ok(Rewrite { note, keywords, quote, project })
}

pub fn parse_note(text: &str) -> Result<String, String> {
    clean_note(&field(text, "NOTE").unwrap_or_else(|| text.trim().to_string()))
}

// The whole rewrite: ask, and ask once more when the answer does not fit. `ask` sends messages and
// gives the model's answer text.
pub fn run(question: &str, thinking: &str, answer: &str, feedback: &str, ask: impl FnMut(Vec<Json>) -> Result<String, String>) -> Result<Rewrite, String> {
    run_in(None, question, thinking, answer, feedback, ask)
}

pub fn run_in(project: Option<&str>, question: &str, thinking: &str, answer: &str, feedback: &str, mut ask: impl FnMut(Vec<Json>) -> Result<String, String>) -> Result<Rewrite, String> {
    let mut msgs = request_in(project, question, thinking, answer, feedback);
    let first = ask(msgs.clone())?;
    match parse(&first) {
        Ok(r) => Ok(r),
        Err(e) => {
            msgs.push(msg("assistant", &first));
            msgs.push(msg("user", &format!("That did not fit ({}). Answer again with exactly the {}.", e, if project.is_some() { "four lines NOTE:, KEYWORDS:, QUOTE: and SCOPE:" } else { "three lines NOTE:, KEYWORDS: and QUOTE:" })));
            parse(&ask(msgs)?).map_err(|e2| format!("the model did not write a usable note: {}", e2))
        }
    }
}
