// Repeats within one request of the user: the same tool call with the same arguments when nothing that could
// change its result has run since, and the same answer word for word. A model answering greedily (the same
// context gives the same tokens) that repeats once will repeat again, so hurairah goes back to before the
// repeat and tells the model what it was about to do again; the context is then different and so is the answer.
//
// What may change a result: command (it can touch anything) and skill (it can save a file). Any other call
// reads only. A call counts as a repeat when an identical call ran earlier and no call that may change
// anything ran after it. jasosa is left out: fixing an answer runs it many times on purpose.

use crate::json::{self, Json};

// times in a row hurairah goes back to before a repeat; one more repeat after that ends the message
pub const MAX_BACKS: usize = 1;

pub struct Seen {
    key: String,
    changes: bool,
}

#[derive(Default)]
pub struct Log {
    calls: Vec<Seen>,
    answers: Vec<String>,
}

// a call's identity: its name and its arguments with the keys in order and no spacing, so the same call written
// with other spacing or key order is the same call
pub fn key(name: &str, args: &str) -> String {
    let a = args.trim();
    let canon = if a.is_empty() {
        "{}".to_string()
    } else {
        match json::parse(a) {
            Ok(v) => sorted(&v).dump(),
            Err(_) => a.to_string(),
        }
    };
    format!("{} {}", name.trim(), canon)
}

fn sorted(v: &Json) -> Json {
    match v {
        Json::Obj(kv) => {
            let mut kv: Vec<(String, Json)> = kv.iter().map(|(k, x)| (k.clone(), sorted(x))).collect();
            kv.sort_by(|a, b| a.0.cmp(&b.0));
            Json::Obj(kv)
        }
        Json::Arr(a) => Json::Arr(a.iter().map(sorted).collect()),
        x => x.clone(),
    }
}

pub fn changes(name: &str) -> bool {
    matches!(name.trim(), "command" | "skill")
}

fn watched(name: &str) -> bool {
    name.trim() != "jasosa"
}

impl Log {
    pub fn clear(&mut self) {
        self.calls.clear();
        self.answers.clear();
    }

    // the number (from 1) of the earlier call this one repeats, if it is a repeat
    pub fn earlier(&self, name: &str, args: &str) -> Option<usize> {
        if !watched(name) {
            return None;
        }
        let k = key(name, args);
        let i = self.calls.iter().rposition(|c| c.key == k)?;
        if self.calls[i + 1..].iter().any(|c| c.changes) {
            return None;
        }
        Some(i + 1)
    }

    pub fn add(&mut self, name: &str, args: &str) {
        if watched(name) {
            self.calls.push(Seen { key: key(name, args), changes: changes(name) });
        }
    }

    // an answer with no calls: true when the same text came earlier in this request (an empty one never counts)
    pub fn answer_repeats(&self, text: &str) -> bool {
        let t = text.trim();
        !t.is_empty() && self.answers.iter().any(|a| a == t)
    }

    pub fn add_answer(&mut self, text: &str) {
        let t = text.trim();
        if !t.is_empty() {
            self.answers.push(t.to_string());
        }
    }
}

// shown to the model at the end of the request it is asked again with
pub fn call_note(name: &str, args: &str, n: usize) -> String {
    let a: String = args.trim().chars().take(200).collect();
    format!(
        "(You were about to call {} again with the same arguments as call {} of this request ({}), and nothing has changed since, so it would give the same result, which is above. Do not call it again: use that result, take a different step, or answer the user.)",
        name.trim(),
        n,
        if a.is_empty() { "{}" } else { a.as_str() }
    )
}

pub fn answer_note() -> String {
    "(You were about to write the same answer, word for word, as earlier in this request. Do not repeat it: do this step's own work, or say plainly that it is already done.)".to_string()
}

// the result a repeated call gets when other calls of the same answer are new (only those run)
pub fn result_text(n: usize) -> String {
    format!("not run: the same call with the same arguments as call {} of this request, and nothing has changed since; its result is above.", n)
}
