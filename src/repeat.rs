// Repeats within one request of the user: the same tool call with the same arguments when nothing that could
// change its result has run since, and the same answer word for word.
// - A repeated call is not run: it gets the result the earlier call had, with a line saying it already ran, so
//   the model sees what came back and goes on (a model often repeats a call whose result it did not take in).
//   Only MAX_RUN repeated calls in a row, with no new call between, end the turn.
// - A repeated answer: hurairah goes back to before it and tells the model it was about to write it again
//   (greedy answers give the same tokens for the same context, so the context must change).
//
// What may change a result: command (it can touch anything), edit and write (they change a file) and skill (it
// can save a file). Any other call reads only. A call counts as a repeat when an identical call ran earlier and
// no call that may change anything ran after it. jasosa is left out: fixing an answer runs it many times on purpose.

use crate::json::{self, Json};

// times in a row hurairah goes back to before a repeated answer; one more repeat after that ends the turn
pub const MAX_BACKS: usize = 1;

// repeated calls in a row (each answered with its earlier result) that end the turn
pub const MAX_RUN: usize = 3;

// how much of the earlier result a repeated call gets back
pub const RESULT_CHARS: usize = 4000;

pub struct Seen {
    key: String,
    changes: bool,
    id: String,
    result: Option<String>,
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
    matches!(name.trim(), "command" | "edit" | "write" | "skill")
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
        self.add_call("", name, args);
    }

    // the same, with the call's id, so its result can be kept (result())
    pub fn add_call(&mut self, id: &str, name: &str, args: &str) {
        if watched(name) {
            self.calls.push(Seen { key: key(name, args), changes: changes(name), id: id.to_string(), result: None });
        }
    }

    // the result a call got (the first one given for its id)
    pub fn result(&mut self, id: &str, text: &str) {
        if id.is_empty() {
            return;
        }
        if let Some(c) = self.calls.iter_mut().rev().find(|c| c.id == id) {
            if c.result.is_none() {
                c.result = Some(text.to_string());
            }
        }
    }

    // the last call seen, as its name and arguments (for a report)
    pub fn last_call(&self) -> Option<String> {
        self.calls.last().map(|c| c.key.clone())
    }

    // the result of call n (from 1), if it was kept
    pub fn result_of(&self, n: usize) -> Option<&str> {
        self.calls.get(n.checked_sub(1)?)?.result.as_deref()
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
pub fn answer_note() -> String {
    "(You were about to write the same answer, word for word, as earlier in this request. Do not repeat it: do this step's own work, or say plainly that it is already done.)".to_string()
}

// the result a repeated call gets: the earlier call's result, said to be that, and what to do now
pub fn result_text(n: usize, earlier: Option<&str>) -> String {
    let head = format!("Not run again: this is the same call with the same arguments as call {} of this request, and nothing has changed since, so the result is the same.", n);
    let tail = "Use this result and go on with the next part of the task; do not make this call again.";
    match earlier {
        Some(e) => {
            let total = e.chars().count();
            let mut body: String = e.chars().take(RESULT_CHARS).collect();
            if total > RESULT_CHARS {
                body.push_str(&format!("\n[... {} more characters]", total - RESULT_CHARS));
            }
            format!("{} Its result was:\n{}\n\n{}", head, body, tail)
        }
        None => format!("{} Its result is above. {}", head, tail),
    }
}

// the line that ends a turn after MAX_RUN repeated calls in a row
pub fn run_note() -> String {
    format!("(stopped: {} calls in a row repeated earlier ones)", MAX_RUN)
}
