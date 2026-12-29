// /code-reviewer through the whole program, against a fake server: a part of code is written, the reviewer
// reads what changed at the end of the chat, its findings come back as a turn that fixes them, and what is
// still open after the last round of fixes is written to .hurairah/review.md.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

type Route = Box<dyn Fn(&str, &str, usize) -> String + Send>;

// a fake server: route(path, body, n) gives the reply, n counts the chat requests (the reviewer's too)
fn server(route: Route) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut buf = Vec::new();
            let mut b = [0u8; 65536];
            let (path, body) = loop {
                let n = s.read(&mut b).unwrap_or(0);
                buf.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = t.find("\r\n\r\n") {
                    let len: usize = t.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        break (t.split_whitespace().nth(1).unwrap_or("").to_string(), t[i + 4..].to_string());
                    }
                }
                if n == 0 {
                    break (String::new(), String::new());
                }
            };
            let n = if path.starts_with("/v1/chat") {
                let mut g = g.lock().unwrap();
                g.push(body.clone());
                g.len()
            } else {
                0
            };
            let _ = s.write_all(route(&path, &body, n).as_bytes());
        }
    });
    (port, got)
}

fn http(ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", ctype, body.len(), body)
}

fn sse(events: &[String]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {}\n\n", e));
    }
    body.push_str("data: [DONE]\n\n");
    http("text/event-stream", &body)
}

fn content(t: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{"content":{}}}}}]}}"#, hurairah::json::Json::str(t).dump())
}

fn done(why: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{}"}}]}}"#, why)
}

// the reviewer's answer: a request of its own, not streamed
fn reviewed(t: &str) -> String {
    http("application/json", &format!(r#"{{"choices":[{{"message":{{"content":{}}},"finish_reason":"stop"}}]}}"#, hurairah::json::Json::str(t).dump()))
}

fn call(id: &str, name: &str, args: &str) -> String {
    let a = hurairah::json::Json::str(args).dump();
    format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"{}","type":"function","function":{{"name":"{}","arguments":{}}}}}]}}}}]}}"#, id, name, a)
}

const NATIVE: &str = "{% if tools %}{{ tools | tojson }}<tool_call>{\"name\": ...}</tool_call>{% endif %}";

fn base(path: &str) -> Option<String> {
    if path.starts_with("/v1/models") {
        return Some(http("application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#));
    }
    if path.starts_with("/props") {
        return Some(http("application/json", &format!(r#"{{"chat_template":{}}}"#, hurairah::json::Json::str(NATIVE).dump())));
    }
    None
}

// runs hurairah in a folder of its own; gives what it printed and .hurairah/review.md (empty when none)
fn run(port: u16, lines: &str) -> (String, String) {
    let home = std::env::temp_dir().join(format!("hurairah-review-agent-{}-{}", std::process::id(), port));
    let _ = std::fs::remove_dir_all(&home);
    let work = home.join("work");
    std::fs::create_dir_all(&work).unwrap();
    // these tests were written when the advisor, auto approval and fission were off by default; every switch is on by
    // default now, so they start with those three off (a test turns one on itself)
    {
        let h: &std::path::Path = home.as_ref();
        let _ = std::fs::create_dir_all(h);
        if !h.join("settings").exists() {
            let _ = std::fs::write(h.join("settings"), "advisor off\napproval off\nfission off\n");
        }
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_hurairah"))
        .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
        .env("HURAIRAH_HOME", &home)
        .current_dir(&work)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    let log = std::fs::read_to_string(work.join(".hurairah").join("review.md")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&home);
    (format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), log)
}

const BUG: &str = "ISSUE: logic | calc.py:2 | the second state is entered but the first is never left | after start() both are active, so input still goes to the first | leave the first state in start()";

#[test]
fn a_step_is_reviewed_after_its_check_and_the_findings_are_fixed() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "write start()"}]}"#), done("tool_calls")]),
            2 => sse(&[content("The plan is ready."), done("stop")]),
            // the step: the unit written, then checked
            3 => sse(&[call("c1", "command", r#"{"cmd": "printf 'def start():\n    state = 2\n' > calc.py && python3 -c 1"}"#), done("tool_calls")]),
            4 => sse(&[content("Wrote start()."), done("stop")]),
            // the review: one finding
            5 => reviewed(&format!("Looking at it.\n{}", BUG)),
            // the fix turn
            6 => sse(&[call("c2", "command", r#"{"cmd": "printf 'def start():\n    leave(1)\n    state = 2\n' > calc.py"}"#), done("tool_calls")]),
            7 => sse(&[content("1. start() leaves the first state now."), done("stop")]),
            // the review again: nothing left
            8 => reviewed("OK"),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, log) = run(port, "/command auto\n/tests off\n/edit-only off\nmake start\n");
    for l in ["· step 1/1: write start()", "· code review: reading what this part changed (calc.py)", "· code review: 1 finding: 1 logic", "· fixing what the review found (round 1 of 2)", "· code review: reading the part again after the fixes (review 2)", "· code review: nothing to fix", "· step done: write start()"] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    assert!(log.is_empty(), "{}", log);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 8, "{}", got.len());
    // the reviewer reads the step and the diff of the part, at the end of the chat (the same start as the main request)
    let r = &got[4];
    assert!(r.contains("code reviewer") && r.contains("The step: write start()") && r.contains("=== calc.py (new file)") && r.contains("+def start():"), "{}", r);
    assert!(r.contains("Wrote start()."), "the chat comes first: {}", r);
    // the fix turn gives the finding; the reviewer's own message is not kept in the chat
    assert!(got[5].contains("The code reviewer read the part you just wrote") && got[5].contains("logic at calc.py:2"), "{}", got[5]);
    assert!(!got[5].contains("You are the code reviewer"), "{}", got[5]);
    // the second review sees the part as it is now and knows it was fixed
    assert!(got[7].contains("+    leave(1)") && got[7].contains("just fixed"), "{}", got[7]);
}

#[test]
fn findings_still_open_after_the_last_round_are_written_down() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("c1", "command", r#"{"cmd": "printf 'x = 1\n' > calc.py"}"#), done("tool_calls")]),
            2 => sse(&[content("Wrote calc.py."), done("stop")]),
            3 | 6 | 9 => reviewed(BUG),
            4 => sse(&[call("c2", "command", r#"{"cmd": "printf 'x = 2\n' > calc.py"}"#), done("tool_calls")]),
            7 => sse(&[call("c3", "command", r#"{"cmd": "printf 'x = 3\n' > calc.py"}"#), done("tool_calls")]),
            _ => sse(&[content(&format!("Tried to fix it (turn {}).", n)), done("stop")]),
        }
    }));
    let (out, log) = run(port, "/command auto\n/tests off\n/steps off\n/edit-only off\nwrite calc\n");
    for l in ["· fixing what the review found (round 1 of 2)", "· fixing what the review found (round 2 of 2)", "· 1 still open after 2 rounds of fixes: written to .hurairah/review.md"] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    assert!(log.contains("· write calc") && log.contains("files: calc.py") && log.contains("- logic at calc.py:2"), "{}", log);
    // three reviews, two fix turns, nothing more
    assert_eq!(got.lock().unwrap().len(), 9);
    // the request's summary line counts them
    assert!(out.contains("· 3 reviews (2 findings to fix, 1 open)"), "{}", out);
}

#[test]
fn no_review_when_nothing_changed_or_it_is_off() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("c1", "command", r#"{"cmd": "echo hi > notes.txt"}"#), done("tool_calls")]),
            _ => sse(&[content("Just an answer."), done("stop")]),
        }
    }));
    // a text file changed: not code, so not reviewed
    let (out, _) = run(port, "/command auto\n/tests off\nwhat is rust?\n");
    assert!(!out.contains("code review"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 2);

    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("c1", "command", r#"{"cmd": "echo 'x = 1' > calc.py"}"#), done("tool_calls")]),
            _ => sse(&[content("Wrote it."), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\nwrite calc\n");
    assert!(out.contains("code-reviewer off") && !out.contains("code review:"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 2);
}

// a model with a context of 10000 tokens; the turn that writes calc.py ends with `used` of them taken. `refuse`: the
// server takes no review before the chat is compacted
fn with_context(used: u64, refuse: bool) -> (u16, Arc<Mutex<Vec<String>>>) {
    server(Box::new(move |path, body, n| {
        if path.starts_with("/v1/models") {
            return http("application/json", r#"{"object":"list","data":[{"id":"m","object":"model","context_length":10000}]}"#);
        }
        if let Some(r) = base(path) {
            return r;
        }
        if body.contains("The context of this chat is nearly full") {
            return reviewed("Goal: a calc. Done: start() is written.");
        }
        if body.contains("You are the code reviewer") {
            if refuse && !body.contains("Goal: a calc.") {
                let e = r#"{"error":{"message":"request exceeds the context window: prompt (12000 tokens) leaves no room to answer"}}"#;
                return format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", e.len(), e);
            }
            return reviewed("OK");
        }
        if n == 1 {
            return sse(&[call("c1", "command", r#"{"cmd": "printf 'def start():\n    state = 2\n' > calc.py && python3 -c 1"}"#), done("tool_calls")]);
        }
        let end = format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":{},"completion_tokens":10}}}}"#, used);
        sse(&[content("WROTE-START it is done."), end])
    }))
}

const SMALL: &str = "/command auto\n/tests off\n/edit-only off\n/auto-compact 95\nmake start\n";

fn of<'a>(got: &'a [String], what: &str) -> Vec<&'a String> {
    got.iter().filter(|b| b.contains(what)).collect()
}

#[test]
fn a_review_with_no_room_in_the_chat_is_asked_after_a_compaction() {
    // no room as this side counts it, and room as it counts but not for the server
    for (used, refuse) in [(8500, false), (2000, true)] {
        let (port, got) = with_context(used, refuse);
        let (out, _) = run(port, SMALL);
        assert!(out.contains("the chat is compacted first") && out.contains("· code review: nothing to fix"), "{}", out);
        assert!(!out.contains("code review failed") && out.contains("1 review") && !out.contains("2 reviews"), "{}", out);
        let got = got.lock().unwrap();
        assert_eq!(of(&got, "The context of this chat is nearly full").len(), 1, "{}", out);
        let reviews = of(&got, "You are the code reviewer");
        assert_eq!(reviews.len(), if refuse { 2 } else { 1 }, "{}", out);
        // it reads the summary, the answer and what changed
        let r = reviews.last().unwrap();
        assert!(r.contains("Goal: a calc.") && r.contains("WROTE-START") && r.contains("+def start():"), "{}", r);
        assert_eq!(got.len(), if refuse { 5 } else { 4 }, "{}", out);
    }
}

#[test]
fn a_review_that_fits_compacts_nothing_and_neither_does_auto_compact_off() {
    let (port, got) = with_context(2000, false);
    let (out, _) = run(port, SMALL);
    assert!(!out.contains("· compact"), "{}", out);
    assert!(out.contains("· code review: nothing to fix"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 3, "{}", out);
    let (port, _) = with_context(2000, true);
    let (out, _) = run(port, &SMALL.replace("compact 95", "compact off"));
    assert!(out.contains("code review failed") && !out.contains("· compact"), "{}", out);
}
