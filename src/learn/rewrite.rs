// @learn, part 1: the model turns the user's correction into one short note in its own words, picks
// keywords for the text layer, and quotes the sentence of its earlier reply where it should have acted
// differently (part 2 finds that sentence's step in the reply's trace).
//
// The model answers in three lines:
//   NOTE: Ask which library version the user has before writing code. GTK here is 1.0: use aa, not xx.
//   KEYWORDS: gtk, version, library
//   QUOTE: I'll write the window with xx() since it is the usual way.
// It is asked inside the whole chat (see TEMP below). A reply that does not fit is asked once more; a note over the token limit is asked once to be shorter.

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

// What @learn asks is a message in the chat itself, as if the user had sent it: the whole conversation
// goes first (the same start as the chat's own requests, so the server's cache holds), then this message,
// and its answer is read and dropped; none of it is kept in the chat. The model sees its own replies and
// the user's words as they were, and finds where it went wrong. Its thinking in earlier replies is not in
// the chat, so the last few are put into the message (cut).
const TEMP: &str = "[A temporary message, not part of the chat: it is taken out after your answer.]";

const ASK: &str = "Look at the whole conversation above and find where you went wrong, as the user says. The mistake may be in any of your replies, not only the last, and may be in how you worked (what you assumed, skipped, searched for or left unchecked) rather than in what you wrote. Then write a lesson for yourself. Answer with exactly three lines and nothing else:\n\
NOTE: one rule for yourself, in plain English (ASCII only), under 40 tokens. It is about HOW you worked, so that it helps on any later request where the same slip could happen, whatever the subject. Do not name the subject of this conversation (its products, people, places, versions or dates). The one exception: a fact the user gave about their own setup that you could not know, which the rule may carry. No quotes, no markdown.\n\
KEYWORDS: 2 to 6 single words, comma separated, that a future request of the same kind would contain: words for the kind of task or step where the slip happens, not for this conversation's subject. Lower case.\n\
QUOTE: one sentence copied exactly, word for word, from the reply (or from its thinking, where it is shown here) where you should have acted differently. Copy it; do not change it.";

// In a project, a fourth line: is the lesson true only here, or anywhere?
const SCOPE: &str = "\nSCOPE: project if the lesson is only true in this project (its own code, files, paths, tools or rules), general if it holds in any project.";

pub fn head(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if t.len() < s.len() {
        t + "\n[...]"
    } else {
        t
    }
}

// The temporary message. `thinks`: the thinking of the last replies, each already marked with which reply it was.
pub fn request_in(project: Option<&str>, feedback: &str, thinks: &[String]) -> Vec<Json> {
    let mut u = String::from(TEMP);
    u.push('\n');
    if let Some(p) = project {
        u.push_str(&format!("This chat is in the project {}.\n", p));
    }
    u.push_str(&format!("\nThe user says:\n{}\n", head(feedback.trim(), MAX_FEEDBACK)));
    if !thinks.is_empty() {
        u.push_str("\nYour thinking in your last replies (the reply numbers count from the oldest shown; the chat above has no thinking):\n");
        for t in thinks {
            u.push_str(&format!("{}\n", t));
        }
    }
    u.push('\n');
    u.push_str(ASK);
    if project.is_some() {
        u.push_str(SCOPE);
    }
    vec![msg("user", &u)]
}

// The second look: a note written right after a correction tends to keep the correction's subject. The
// model reads its note against the conversation and says whether it would help on a different subject; if
// not, it writes the general rule. Nothing about the subject is known here: the model decides each time.
const GENERALIZE: &str = "Review the lesson you wrote for yourself. A lesson must help on any later request where the same slip could happen, not only on the conversation above. \
If the note is tied to this conversation's subject (its products, people, places, versions, dates or topic) and the slip itself could happen on other subjects, rewrite it as the general rule about how to work: what to do or not do, whatever the subject. \
Keep a specific only when it is a fact about the user's own setup that you could not know otherwise. Answer SAME when the note is already general. Otherwise answer exactly two lines:\n\
NOTE: the general rule, plain English (ASCII only), under 40 tokens, no quotes, no markdown.\n\
KEYWORDS: 2 to 6 single words, comma separated, that a future request of the same kind would contain (the kind of task or step, not this subject). Lower case.";

pub fn generalize_request(feedback: &str, note: &str, keywords: &[String]) -> Vec<Json> {
    let u = format!("{}\n\nThe user said:\n{}\n\nYour note:\n{}\nKeywords: {}\n\n{}", TEMP, head(feedback.trim(), MAX_FEEDBACK), note, keywords.join(", "), GENERALIZE);
    vec![msg("user", &u)]
}

// SAME, or a text that is not a usable note: None (the note stays as it is)
pub fn parse_general(text: &str) -> Option<(String, Vec<String>)> {
    let first = text.trim().lines().next().unwrap_or("").trim().trim_matches(|c: char| !c.is_alphanumeric());
    if first.get(..4).map(|h| h.eq_ignore_ascii_case("same")).unwrap_or(false) && field(text, "NOTE").is_none() {
        return None;
    }
    let note = clean_note(&field(text, "NOTE")?).ok()?;
    let keywords = clean_keywords(&[field(text, "KEYWORDS")?]);
    if keywords.len() < MIN_KEYWORDS {
        return None;
    }
    Some((note, keywords))
}

// Which reply the quote is from: the latest whose thinking or text has it (spaces folded, any case);
// the last one when no quote or no match. `places`: each reply's thinking and text, oldest first.
pub fn pick_target(quote: Option<&str>, places: &[(&str, &str)]) -> usize {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let last = places.len().saturating_sub(1);
    let q = match quote.map(norm) {
        Some(q) if !q.is_empty() => q,
        _ => return last,
    };
    places.iter().rposition(|(t, a)| norm(t).contains(&q) || norm(a).contains(&q)).unwrap_or(last)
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

// The whole rewrite: ask, and ask once more when the answer does not fit, then the second look. `ask`
// gets the temporary messages (the caller puts the chat before them) and gives the model's answer text.
pub fn run_in(project: Option<&str>, feedback: &str, thinks: &[String], mut ask: impl FnMut(Vec<Json>) -> Result<String, String>) -> Result<Rewrite, String> {
    let mut msgs = request_in(project, feedback, thinks);
    let first = ask(msgs.clone())?;
    let mut r = match parse(&first) {
        Ok(r) => r,
        Err(e) => {
            msgs.push(msg("assistant", &first));
            msgs.push(msg("user", &format!("That did not fit ({}). Answer again with exactly the {}.", e, if project.is_some() { "four lines NOTE:, KEYWORDS:, QUOTE: and SCOPE:" } else { "three lines NOTE:, KEYWORDS: and QUOTE:" })));
            parse(&ask(msgs)?).map_err(|e2| format!("the model did not write a usable note: {}", e2))?
        }
    };
    if let Some((note, keywords)) = parse_general(&ask(generalize_request(feedback, &r.note, &r.keywords))?) {
        r.note = note;
        r.keywords = keywords;
    }
    Ok(r)
}
