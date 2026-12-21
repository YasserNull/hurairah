// @learn takes three kinds of text: a correction of the last answer (a lesson, as before), a topic to
// learn in depth (research learn mode), or, when @learn is the message's last word, a question to answer
// and learn the fact from (learn/fact.rs). The first rule that applies decides:
//   1. +fix, +topic or +fact in the message
//   2. no answer in the chat yet: a question when @learn was the last word, else a topic
//   3. the model, thinking off, reads the last question and answer (cut) and the text:
//      {"kind": "fix"|"topic"|"question", "sure": bool} ("question" only offered when @learn was last);
//      when it is not sure, the user is asked
// Pure, tested; the REPL makes the request.

use crate::json::Json;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Fix,
    Topic,
    Fact, // a question to answer, then learn its fact
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Fix => "correction",
            Kind::Topic => "topic",
            Kind::Fact => "question to learn from",
        }
    }
}

pub const Q_CHARS: usize = 600;
pub const A_CHARS: usize = 1200;
pub const T_CHARS: usize = 600;
pub const ASK: &str = "Is this a correction of the last answer or a topic to learn? [c correction · t topic]";
pub const ASK3: &str = "Is this a correction of the last answer, a topic to learn, or a question to answer and learn from? [c correction · t topic · q question]";

// +fix or +topic as a word: the text without it, and the kind it names (the last one wins)
pub fn flag(text: &str) -> (String, Option<Kind>) {
    let mut kind = None;
    let mut rest = Vec::new();
    for w in text.split_whitespace() {
        match w {
            "+fix" => kind = Some(Kind::Fix),
            "+topic" => kind = Some(Kind::Topic),
            "+fact" => kind = Some(Kind::Fact),
            _ => rest.push(w),
        }
    }
    (rest.join(" "), kind)
}

fn cut(s: &str, n: usize) -> String {
    let c: Vec<char> = s.trim().chars().collect();
    if c.len() <= n {
        c.into_iter().collect()
    } else {
        c[..n].iter().collect::<String>() + "…"
    }
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

pub fn request(question: &str, answer: &str, text: &str) -> Vec<Json> {
    request_with(question, answer, text, false)
}

// `fact`: @learn was the message's last word, so it may also be a new question to answer and learn from
pub fn request_with(question: &str, answer: &str, text: &str, fact: bool) -> Vec<Json> {
    if fact {
        let u = format!(
            "A user wrote a message that ends with @learn after a chat. Either it corrects the last answer (a fix: it says what was wrong, or what to do \
instead), or it asks to learn a subject in depth (a topic: it names something to study, like a library, a tool or a field), or it is a new \
question (it asks something, about anything, and the user wants you to answer it and learn the answer).\n\n\
Last question:\n{}\n\nLast answer:\n{}\n\nThe message:\n{}\n\n\
Reply with only this JSON: {{\"kind\":\"fix\" or \"topic\" or \"question\",\"sure\":true or false}}. sure is false when it could be more than one.",
            cut(question, Q_CHARS),
            cut(answer, A_CHARS),
            cut(text, T_CHARS)
        );
        return vec![msg("system", "You sort one message. You answer only with JSON."), msg("user", &u)];
    }
    let u = format!(
        "A user wrote @learn after a chat. Either it corrects the last answer (a fix: it says what was wrong, or what to do \
instead) or it asks to learn a subject in depth (a topic: it names something to study, like a library, a tool or a field).\n\n\
Last question:\n{}\n\nLast answer:\n{}\n\nThe @learn text:\n{}\n\n\
Reply with only this JSON: {{\"kind\":\"fix\" or \"topic\",\"sure\":true or false}}. sure is false when it could be either.",
        cut(question, Q_CHARS),
        cut(answer, A_CHARS),
        cut(text, T_CHARS)
    );
    vec![msg("system", "You sort one message. You answer only with JSON."), msg("user", &u)]
}

// the model's answer; None when it is not one (the user is asked then)
pub fn parse(text: &str) -> Option<(Kind, bool)> {
    let v = crate::research::steps::find_json(text)?;
    let kind = match v.get("kind").and_then(Json::as_str)?.trim().to_lowercase().as_str() {
        "fix" | "correction" => Kind::Fix,
        "topic" => Kind::Topic,
        "question" | "fact" => Kind::Fact,
        _ => return None,
    };
    Some((kind, v.get("sure") == Some(&Json::Bool(true))))
}

// the user's answer to ASK: c or t; None for anything else (n, Ctrl+C: nothing starts)
pub fn key(line: &str) -> Option<Kind> {
    match line.trim().to_lowercase().as_str() {
        "c" | "correction" | "fix" => Some(Kind::Fix),
        "t" | "topic" => Some(Kind::Topic),
        "q" | "question" => Some(Kind::Fact),
        _ => None,
    }
}
