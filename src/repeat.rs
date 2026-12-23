// Repeats within one request of the user: the same tool call with the same arguments when nothing that could
// change its result has run since, and the same answer word for word.
// - A repeated call is not run: it gets the result the earlier call had, with a line saying it already ran, so
//   the model sees what came back and goes on (a model often repeats a call whose result it did not take in).
//   After MAX_RUN repeated calls in a row, with no new call between, they are taken out of the chat (the model
//   copies them) and a message asks it to go on, RESCUES times; then it is asked for its final answer, with no
//   tools. Only a call in place of that answer ends the turn. A step has its own way out (Repl::next_step).
// - A repeated answer: hurairah goes back to before it and tells the model it was about to write it again
//   (greedy answers give the same tokens for the same context, so the context must change).
//
// What may change a result: command (it can touch anything), edit and write (they change a file) and skill (it
// can save a file). Any other call reads only. A call counts as a repeat when an identical call ran earlier and
// no call that may change anything ran after it. jasosa is left out: fixing an answer runs it many times on purpose.

use crate::json::{self, Json};

// times in a row hurairah goes back to before a repeated answer; one more repeat after that ends the turn
pub const MAX_BACKS: usize = 1;

// repeated calls in a row (each answered with its earlier result) that stop the turn's way of going on
pub const MAX_RUN: usize = 3;

// how many times in one turn the model is asked to go on after that, before it is asked for its final answer (with
// two, a real testing turn went on with checks of the same thing for minutes)
pub const RESCUES: usize = 1;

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

const NOT_RUN: &str = "Not run again:";

// takes the answers at the end of the chat whose calls were all repeats out of it, with their results: the call
// they repeat stays, with its own result
pub fn drop_repeats(messages: &mut Vec<Json>) {
    let is = |m: &Json, role: &str| m.get("role").and_then(Json::as_str) == Some(role);
    loop {
        let repeats = messages.iter().rev().take_while(|m| is(m, "tool") && m.get("content").and_then(Json::as_str).map(|c| c.starts_with(NOT_RUN)).unwrap_or(false)).count();
        match messages.len().checked_sub(repeats + 1) {
            Some(i) if repeats > 0 && is(&messages[i], "assistant") => messages.truncate(i),
            _ => return,
        }
    }
}

// what the model reads after that: to go on, or (`last`) to write its answer with no tools
pub fn stuck_note(call: &str, last: bool) -> String {
    let head = format!("(You made the same call {} times in a row. It already ran, nothing has changed since, and its result is above:\n{}\n", MAX_RUN, call);
    if last {
        format!("{}No tool runs again in this turn: do not call any. Write your final answer now, from the results above: what is done, what was checked and what came out, and what is not done or not checked.)", head)
    } else {
        format!("{}Do not make it again. If something is left to do or to check, do that now with a different call. If nothing is left, write your final answer, and say what was not done or not checked.)", head)
    }
}

// the result a repeated call gets: the earlier call's result, said to be that, and what to do now
pub fn result_text(n: usize, earlier: Option<&str>) -> String {
    let head = format!("{} this is the same call with the same arguments as call {} of this request, and nothing has changed since, so the result is the same.", NOT_RUN, n);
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

// ---- a piece written again and again while the answer streams ----

// The shortest piece (spaces collapsed) that counts, how many times in a row, the least written in all, and the
// longest piece looked for. Code can hold short repeated lines (a table, a list of zeros); a piece of at least
// MIN_PIECE characters written MIN_COPIES times in a row, MIN_TOTAL characters in all, is a loop.
pub const MIN_PIECE: usize = 64;
pub const MIN_COPIES: usize = 3;
pub const MIN_TOTAL: usize = 400;
pub const MAX_PIECE: usize = 3000;
// how much new text there is between two looks
pub const LOOK_EVERY: usize = 256;

// the text with every run of white space made one space: a piece written again one level deeper (more spaces
// in front of each line) is the same piece, which an exact match misses
pub fn squeeze(text: &str) -> Vec<char> {
    let mut v: Vec<char> = Vec::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !v.is_empty() {
            v.push(' ');
        }
        space = false;
        v.push(c);
    }
    if space && !v.is_empty() {
        v.push(' ');
    }
    v
}

// The piece the end of `text` repeats MIN_COPIES times in a row, spaces aside (its start, cut to 160
// characters), or None. The candidates come from where the last 48 characters were written before.
pub fn stream_loop(text: &str) -> Option<String> {
    let t = squeeze(text);
    let n = t.len();
    const W: usize = 48;
    if n < MIN_TOTAL.max(MIN_PIECE * MIN_COPIES) || n < W {
        return None;
    }
    let tail = &t[n - W..];
    let lo = n.saturating_sub(MAX_PIECE + W);
    let mut e = n - 1; // an earlier copy of the tail ends at e (exclusive)
    while e > lo + W {
        e -= 1;
        if t[e - W..e] != *tail {
            continue;
        }
        let p = n - e;
        if p < MIN_PIECE || p * MIN_COPIES > n || p * MIN_COPIES < MIN_TOTAL {
            continue;
        }
        let last = &t[n - p..n];
        // a piece that is itself a short piece over and over (a row of zeros) is not one
        if (1..MIN_PIECE).any(|q| q < p && last[q..] == last[..p - q]) {
            continue;
        }
        if (2..=MIN_COPIES).all(|k| &t[n - k * p..n - (k - 1) * p] == last) {
            return Some(last.iter().take(160).collect());
        }
    }
    None
}

// what the model is told after hurairah stopped such an answer and asks again
pub fn stream_note(piece: &str) -> String {
    format!("[hurairah: your last answer was stopped because it kept writing the same piece again and again (\"{}...\"). That answer was dropped. Write it again without the repeat: each part once, and a call or a function only where it belongs.]", piece.chars().take(80).collect::<String>())
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    #[test]
    fn a_piece_written_deeper_each_time_is_caught() {
        let piece = "button = new_button(\"Click Me\"); on_click(button, callback main(char **argv) {\n    Widget *window, *button;\n    init(&argc, &argv);\n";
        let mut t = String::from("int main(void) {\n");
        for depth in 0..6 {
            for l in piece.lines() {
                t.push_str(&" ".repeat(depth * 4));
                t.push_str(l);
                t.push('\n');
            }
        }
        let got = stream_loop(&t).expect("caught");
        assert!(got.contains("new_button"), "{}", got);
        // the exact text never repeats (each copy is indented deeper), so only squeezing finds it
        assert!(stream_note(&got).contains("again and again"));
    }

    #[test]
    fn ordinary_code_and_short_repeats_pass() {
        let mut t = String::new();
        for i in 0..200 {
            t.push_str(&format!("fn part_{}(x: i32) -> i32 {{ x + {} }}\n", i, i));
        }
        assert!(stream_loop(&t).is_none());
        // a short line many times (a table of zeros): under MIN_PIECE
        assert!(stream_loop(&"0, 0, 0, 0,\n".repeat(200)).is_none());
        // a long piece only twice: not a loop yet
        let piece: String = (0..30).map(|i| format!("word{} ", i)).collect();
        assert!(stream_loop(&format!("{}{}", piece, piece)).is_none());
        assert!(stream_loop(&format!("{}{}{}", piece, piece, piece)).is_some());
    }
}
