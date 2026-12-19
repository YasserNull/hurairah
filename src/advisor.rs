// /advisor: after each prompt the model reads it and asks the questions a better prompt would answer
// (options A, B, C... and a last "Your answer"), then rewrites the prompt with the answers in it. The
// user sees the new prompt and picks which one is sent. The questions and the rewrite are requests of
// their own: they are not part of the chat, so the chat holds only the prompt that was sent.

use crate::json::Json;
use crate::term::Key;

pub const MAX_QUESTIONS: usize = 5;
pub const MAX_OPTIONS: usize = 5;
pub const MIN_OPTIONS: usize = 2;
pub const YOURS: &str = "Your answer";

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub text: String,
    pub options: Vec<String>, // A, B, C... (YOURS is added by the screen, never here)
}

fn msg(c: &str) -> Vec<Json> {
    vec![Json::obj(vec![("role", Json::str("user")), ("content", Json::str(c))])]
}

fn head(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if t.len() < s.len() { t + " [...]" } else { t }
}

// `before`: the last exchange of the chat as (user, assistant), when there is one: what the prompt may refer to
pub fn questions_request(prompt: &str, before: Option<(&str, &str)>) -> Vec<Json> {
    let mut u = String::from("A user is about to send a prompt to an AI assistant. Find what is missing or open in it that would change the answer: the goal, the scope, the format, the tools or versions, the audience, the limits.\n");
    if let Some((q, a)) = before {
        u.push_str(&format!("\nThe chat so far ended with:\nUser: {}\nAssistant: {}\n(What the prompt already settles by that, do not ask again.)\n", head(q, 600), head(a, 600)));
    }
    u.push_str(&format!("\nThe prompt:\n{}\n\n", head(prompt.trim(), 4000)));
    u.push_str(&format!(
        "Ask at most {} questions, the most important first, in the language of the prompt. Each has {} to {} short options that are real, different answers. Use exactly this form, one item per line, a blank line between questions, and nothing else:\nQ: the question\nA: first option\nB: second option\nC: third option\n\nIf the prompt is already clear enough to answer well, answer only: NONE",
        MAX_QUESTIONS, MIN_OPTIONS, MAX_OPTIONS
    ));
    msg(&u)
}

// The questions in the model's text; empty for NONE, for no question, or for text that is not in the form.
pub fn parse_questions(text: &str) -> Vec<Question> {
    let mut out: Vec<Question> = Vec::new();
    for line in text.lines() {
        let l = line.trim().trim_start_matches(['*', '-', ' ']).trim_end_matches('*');
        if let Some(q) = l.strip_prefix("Q:").or_else(|| l.strip_prefix("Q.")) {
            let q = q.trim().trim_matches('*').trim();
            if !q.is_empty() {
                out.push(Question { text: q.to_string(), options: vec![] });
            }
            continue;
        }
        // "A: text", "A) text", "A. text": the letter that is next in the row
        let mut ch = l.chars();
        let (c, sep) = (ch.next(), ch.next());
        if let (Some(c), Some(sep), Some(q)) = (c, sep, out.last_mut()) {
            let want = (b'A' + q.options.len() as u8) as char;
            if c.to_ascii_uppercase() == want && matches!(sep, ':' | ')' | '.') {
                let t = l[c.len_utf8() + sep.len_utf8()..].trim().trim_matches('*').trim();
                if !t.is_empty() && q.options.len() < MAX_OPTIONS {
                    q.options.push(t.to_string());
                }
            }
        }
    }
    out.retain(|q| q.options.len() >= MIN_OPTIONS);
    out.truncate(MAX_QUESTIONS);
    out
}

// `answers`: each question with what the user chose or wrote
pub fn rewrite_request(prompt: &str, answers: &[(String, String)]) -> Vec<Json> {
    let mut u = format!("Rewrite this prompt for an AI assistant as one clear, complete prompt that has the user's answers worked in.\n\nThe user's prompt:\n{}\n\nWhat the user answered when asked:\n", head(prompt.trim(), 4000));
    for (q, a) in answers {
        u.push_str(&format!("- {} -> {}\n", head(q, 300), head(a, 600)));
    }
    u.push_str("\nRules: write it as the user speaking to the assistant, in the language of the user's prompt. Keep every fact, name, number, path and @tool word of the original (an @search or @command stays as it is). If the user asks to make or design a skill, the new prompt must contain @experts/skills. Add the answers as details, goals or limits. Add nothing the user did not say: no new facts, no invented requirements. Not longer than it needs to be. Answer with the new prompt only: no title, no quotes, no explanation.");
    msg(&u)
}

// the model's rewrite as the prompt: the text without a code fence or quotes around it; None when empty
pub fn clean_prompt(text: &str) -> Option<String> {
    let mut t = text.trim();
    if let Some(r) = t.strip_prefix("```") {
        t = r.split_once('\n').map(|x| x.1).unwrap_or(r);
        t = t.trim_end().strip_suffix("```").unwrap_or(t).trim();
    }
    let t = t.trim_matches(['"', '“', '”']).trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

// the answer to a question typed in a pipe: a letter picks an option, anything else is the user's own
pub fn answer_of(q: &Question, line: &str) -> String {
    let l = line.trim();
    let mut ch = l.chars();
    if let (Some(c), None) = (ch.next(), ch.next()) {
        let i = c.to_ascii_uppercase() as i32 - 'A' as i32;
        if i >= 0 && (i as usize) < q.options.len() {
            return q.options[i as usize].clone();
        }
    }
    l.to_string()
}

// The last row of a question, "Your answer:", takes the answer typed right on it: while the pick is on
// that row, keys write there and Enter sends it (no second line to open).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OwnEdit {
    Changed, // the text changed: draw the row again
    Submit,  // Enter with text: it is the answer
    Nothing, // a key that does nothing on the row (Enter with no text)
    Pass,    // not for the row: Up, Down, Ctrl+C... go to the picker
}

pub fn own_key(own: &mut String, pasting: &mut bool, k: Key) -> OwnEdit {
    match k {
        Key::PasteStart => {
            *pasting = true;
            OwnEdit::Nothing
        }
        Key::PasteEnd => {
            *pasting = false;
            OwnEdit::Nothing
        }
        // a newline inside a paste is a space: the answer is one line
        Key::Cr | Key::Lf if *pasting => {
            own.push(' ');
            OwnEdit::Changed
        }
        Key::Cr | Key::Lf if own.trim().is_empty() => OwnEdit::Nothing,
        Key::Cr | Key::Lf => OwnEdit::Submit,
        Key::Char(c) => {
            own.push(c);
            OwnEdit::Changed
        }
        Key::Backspace => {
            if own.pop().is_some() { OwnEdit::Changed } else { OwnEdit::Nothing }
        }
        Key::CtrlU => {
            own.clear();
            OwnEdit::Changed
        }
        Key::CtrlW => {
            let t = own.trim_end().to_string();
            let cut = t.rfind(' ').map(|i| i + 1).unwrap_or(0);
            own.truncate(cut);
            OwnEdit::Changed
        }
        _ => OwnEdit::Pass,
    }
}

// the typed answer as the row shows it in `room` cells: its end when it is longer, so the cursor's side shows
pub fn own_shown(own: &str, room: usize) -> String {
    let n = own.chars().count();
    if n <= room || room < 2 {
        return own.to_string();
    }
    let tail: String = own.chars().skip(n - (room - 1)).collect();
    format!("…{}", tail)
}
