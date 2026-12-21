// /compact and /auto-compact against a fake server with a 10000-token context: the model writes a summary in a request
// at the end of the chat, and the next request starts from it.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

type Route = Box<dyn Fn(&str, &str, usize) -> String + Send>;

// a fake server: route(path, body, n) gives the reply, n counts the chat requests; keeps chat bodies
fn server(route: Route) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let mut s = match s {
                Ok(s) => s,
                Err(_) => return,
            };
            let mut buf = Vec::new();
            let mut b = [0u8; 65536];
            let (path, body) = loop {
                let n = s.read(&mut b).unwrap_or(0);
                buf.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = t.find("\r\n\r\n") {
                    let len: usize = t.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        let path = t.split_whitespace().nth(1).unwrap_or("").to_string();
                        break (path, t[i + 4..].to_string());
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

fn http(status: &str, ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, ctype, body.len(), body)
}

fn sse(events: &[String]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {}\n\n", e));
    }
    body.push_str("data: [DONE]\n\n");
    http("200 OK", "text/event-stream", &body)
}

fn content(t: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{"content":{}}}}}]}}"#, hurairah::json::Json::str(t).dump())
}



// runs hurairah with these lines on stdin; gives what it printed
fn run_in(port: u16, lines: &str, tag: &str) -> (String, std::path::PathBuf) {
    run_with(port, lines, tag, &[])
}

// the same, with files put in hurairah's home first (a saved chat)
fn run_with(port: u16, lines: &str, tag: &str, files: &[(&str, String)]) -> (String, std::path::PathBuf) {
    let home = std::env::temp_dir().join(format!("hurairah-compact-{}-{}-{}", std::process::id(), port, tag));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // these tests were written when the advisor, auto approval and fission were off by default; every switch is on by
    // default now, so they start with those three off (a test turns one on itself)
    {
        let h: &std::path::Path = home.as_ref();
        let _ = std::fs::create_dir_all(h);
        if !h.join("settings").exists() {
            let _ = std::fs::write(h.join("settings"), "advisor off\napproval off\nfission off\n");
        }
        for (name, text) in files {
            let f = h.join(name);
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            std::fs::write(f, text).unwrap();
        }
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_hurairah"))
        .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
        .env("HURAIRAH_HOME", &home)
        // a folder of its own: never the repository the tests run in (the first message sets up a project there)
        .current_dir({
            let w = home.join("work");
            std::fs::create_dir_all(&w).unwrap();
            w
        })
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    (format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), home)
}



const CTX: u64 = 10000;

fn models(path: &str) -> Option<String> {
    if path.starts_with("/v1/models") {
        return Some(http("200 OK", "application/json", &format!(r#"{{"object":"list","data":[{{"id":"m","object":"model","context_length":{}}}]}}"#, CTX)));
    }
    if path.starts_with("/props") || path.starts_with("/health") {
        return Some(http("200 OK", "application/json", r#"{"status":"ok"}"#));
    }
    if !path.starts_with("/v1/chat") {
        return Some(http("404 Not Found", "application/json", "{}"));
    }
    None
}

// a finished answer with the server's count of its prompt and its tokens
fn answer(text: &str, prompt: u64, tokens: u64) -> String {
    let end = format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":{},"completion_tokens":{}}}}}"#, prompt, tokens);
    sse(&[content(text), end])
}

fn summary_reply(text: &str) -> String {
    http("200 OK", "application/json", &format!(r#"{{"choices":[{{"message":{{"role":"assistant","content":{}}}}}]}}"#, hurairah::json::Json::str(text).dump()))
}

fn is_summary_request(body: &str) -> bool {
    body.contains("The context of this chat is nearly full")
}

fn messages(body: &str) -> Vec<hurairah::json::Json> {
    hurairah::json::parse(body).unwrap().get("messages").and_then(|m| m.as_arr()).map(|a| a.to_vec()).unwrap_or_default()
}

fn text_of(m: &hurairah::json::Json) -> String {
    m.get("content").and_then(|c| c.as_str()).unwrap_or("").to_string()
}

// the chat requests that are answers (not the summary)
fn answers(got: &[String]) -> Vec<String> {
    got.iter().filter(|b| !is_summary_request(b)).cloned().collect()
}

#[test]
fn the_chat_is_compacted_before_a_request_past_the_percent() {
    let (port, got) = server(Box::new(|path, body, _| {
        if let Some(r) = models(path) {
            return r;
        }
        if is_summary_request(body) {
            assert!(body.contains("\"max_tokens\""), "{}", body);
            return summary_reply("<think>x</think>Goal: say hello twice. Done: the first hello.");
        }
        if body.contains("second hello") {
            return answer("Hello again.", 3000, 10);
        }
        // the first answer leaves the chat at 7800 of 10000 tokens
        answer("FIRST-ANSWER Hello.", 7700, 100)
    }));
    let (out, _home) = run_in(port, "say the first hello\nsay the second hello\n", "auto");
    if std::env::var("SHOW").is_ok() { eprintln!("-----\n{}\n-----", out); }
    assert!(out.contains("· compacting"), "{}", out);
    assert!(out.contains("· compacted:"), "{}", out);
    assert!(out.contains("Hello again."), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.iter().filter(|b| is_summary_request(b)).count(), 1, "{:?}", got);
    // the summary request is the chat as it was, then the request at its end
    let s = got.iter().find(|b| is_summary_request(b)).unwrap();
    let sm = messages(s);
    assert!(text_of(&sm[sm.len() - 2]).contains("FIRST-ANSWER") || sm.iter().any(|m| text_of(m).contains("FIRST-ANSWER")), "{}", s);
    let a = answers(&got);
    let last = messages(a.last().unwrap());
    // system, the summary, its answer, the new message: the first answer is gone, the summary is in
    assert_eq!(last.len(), 4, "{:?}", last);
    let sum = text_of(&last[1]);
    assert!(sum.contains("Goal: say hello twice.") && sum.contains("say the first hello") && !sum.contains("<think>"), "{}", sum);
    assert!(!last.iter().any(|m| text_of(m).contains("FIRST-ANSWER")), "{:?}", last);
    assert!(text_of(&last[3]).starts_with("say the second hello"), "{:?}", last);
    assert!(last[1].get("compacted").is_none()); // the local key stays on this side
}

#[test]
fn auto_compact_off_sends_the_whole_chat() {
    let (port, got) = server(Box::new(|path, body, _| {
        if let Some(r) = models(path) {
            return r;
        }
        assert!(!is_summary_request(body), "{}", body);
        if body.contains("second hello") {
            return answer("Hello again.", 9000, 10);
        }
        answer("FIRST-ANSWER Hello.", 7700, 100)
    }));
    let (out, _home) = run_in(port, "/auto-compact off\nsay the first hello\nsay the second hello\n", "off");
    assert!(!out.contains("compacting"), "{}", out);
    let got = got.lock().unwrap();
    assert!(messages(got.last().unwrap()).iter().any(|m| text_of(m).contains("FIRST-ANSWER")));
}

#[test]
fn compact_command_compacts_between_turns() {
    let (port, got) = server(Box::new(|path, body, _| {
        if let Some(r) = models(path) {
            return r;
        }
        if is_summary_request(body) {
            return summary_reply("Goal: greetings.");
        }
        if body.contains("after compact") {
            return answer("Fine.", 100, 5);
        }
        answer("FIRST-ANSWER Hello.", 100, 20)
    }));
    let (out, _home) = run_in(port, "say hello\n/compact now\n/compact\nafter compact\n", "cmd");
    if std::env::var("SHOW").is_ok() { eprintln!("-----\n{}\n-----", out); }
    assert!(out.contains("/compact now"), "{}", out); // an argument is not taken
    assert!(out.contains("· compacted:"), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.iter().filter(|b| is_summary_request(b)).count(), 1, "{:?}", got);
    let last = messages(answers(&got).last().unwrap());
    assert_eq!(last.len(), 4, "{:?}", last);
    let sum = text_of(&last[1]);
    assert!(sum.contains("Goal: greetings.") && sum.contains("The user's last message (answered):\nsay hello"), "{}", sum);
    assert!(text_of(&last[3]).starts_with("after compact"));
}

#[test]
fn a_request_the_server_refuses_as_too_long_is_compacted_and_sent_again() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models(path) {
            return r;
        }
        if n == 1 {
            return http("400 Bad Request", "application/json", r#"{"error":{"message":"request exceeds the context window: prompt (12000 tokens) + max tokens (0) exceeds the context (10000)","type":"invalid_request_error","code":"context_length_exceeded"}}"#);
        }
        answer("Short now.", 200, 5)
    }));
    let (out, _home) = run_in(port, "a very long message\n", "over");
    if std::env::var("SHOW").is_ok() { eprintln!("-----\n{}\n-----", out); }
    assert!(out.contains("longer than the context"), "{}", out);
    assert!(out.contains("no room left for a summary"), "{}", out);
    assert!(out.contains("Short now."), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "{:?}", got);
    let last = messages(&got[1]);
    assert!(text_of(&last[1]).contains("none could be written"), "{:?}", last);
    assert!(text_of(last.last().unwrap()).starts_with("a very long message"));
}

#[test]
fn the_chat_before_a_compaction_is_kept_for_resume() {
    let (port, _got) = server(Box::new(|path, body, _| {
        if let Some(r) = models(path) {
            return r;
        }
        if is_summary_request(body) {
            return summary_reply("Goal: greetings.");
        }
        if body.contains("after compact") {
            return answer("Fine.", 100, 5);
        }
        answer("FIRST-ANSWER Hello.", 100, 20)
    }));
    let (_out, home) = run_in(port, "say hello\n/compact\nafter compact\n", "keep");
    let chats = hurairah::session::list(&home.join("sessions"));
    assert_eq!(chats.len(), 1);
    let c = &chats[0];
    assert_eq!(c.title, "say hello");
    assert_eq!(c.archive.len(), 1);
    let old = c.archive[0].as_arr().unwrap();
    assert!(old.iter().any(|m| text_of(m).contains("FIRST-ANSWER")));
    assert!(hurairah::compact::is_summary(&c.messages[1]));
    // /resume draws the whole chat: the part before the compaction, the line, then what came after
    let (out, _) = run_with(port, "/resume 1\n", "keep2", &[("sessions/chat.json", c.to_json().dump())]);
    let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("{:?} not in {}", s, out));
    assert!(at("FIRST-ANSWER") < at("the chat was compacted here") && at("the chat was compacted here") < at("› after compact"), "{}", out);
}
