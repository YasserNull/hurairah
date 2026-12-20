// /continue against a fake BadPolyStrata: the server stops while answering (its stream ends with no finish reason),
// hurairah asks whether to go on, and the same request goes again with strata_resume and what was written. The
// server sends that text again first, and only what is new shows.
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

fn done(why: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{}"}}]}}"#, why)
}


// runs hurairah with these lines on stdin; gives what it printed
fn run_in(port: u16, lines: &str, tag: &str) -> (String, std::path::PathBuf) {
    run_with(port, lines, tag, &[])
}

// the same, with files put in hurairah's home first (a saved chat)
fn run_with(port: u16, lines: &str, tag: &str, files: &[(&str, String)]) -> (String, std::path::PathBuf) {
    let home = std::env::temp_dir().join(format!("hurairah-cont-{}-{}-{}", std::process::id(), port, tag));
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


fn reasoning(t: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{"reasoning_content":{}}}}}]}}"#, hurairah::json::Json::str(t).dump())
}

// an answer the server stopped in: no finish reason, no [DONE]
fn cut_sse(events: &[String]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {}\n\n", e));
    }
    http("200 OK", "text/event-stream", &body)
}

// a PolyStrata server: its build in /props, and /health
fn strata(path: &str) -> Option<String> {
    if path.starts_with("/v1/models") {
        return Some(http("200 OK", "application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#));
    }
    if path.starts_with("/props") {
        return Some(http("200 OK", "application/json", r#"{"build_info":"PolyStrata 0.1.66","chat_template":"{{ messages }}"}"#));
    }
    if path.starts_with("/health") {
        return Some(http("200 OK", "application/json", r#"{"status":"ok","loaded":true}"#));
    }
    if !path.starts_with("/v1/chat") {
        eprintln!("fake server: {}", path);
        return Some(http("404 Not Found", "application/json", "{}"));
    }
    None
}

fn first_answer() -> String {
    let id = r#"{"choices":[{"delta":{"role":"assistant","content":""}}],"strata_resume_id":"req0001"}"#.to_string();
    cut_sse(&[id, reasoning("Thinking about "), reasoning("the greeting."), content("Hello, wor")])
}

fn json_of(body: &str) -> hurairah::json::Json {
    hurairah::json::parse(body).unwrap()
}

#[test]
fn an_answer_the_server_stopped_in_goes_on_from_where_it_stopped() {
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = strata(path) {
            return r;
        }
        if n == 1 {
            return first_answer();
        }
        // the answer goes on: the text written comes again first, then the rest
        assert!(body.contains("strata_resume\""), "{}", body);
        let first = r#"{"choices":[{"delta":{"role":"assistant","content":""}}],"strata_resume_id":"req0002","strata_resume":{"ok":true,"record":true,"checkpoint_tokens":9,"read_again":2}}"#.to_string();
        // (a line break past the thinking on screen, and a space held before the next word)
        sse(&[first, reasoning("Thinking about the greeting."), reasoning("\n"), content("Hello, wor"), content("ld!"), content(" "), content("All done."), done("stop")])
    }));
    let (out, home) = run_in(port, "/advisor off\nsay hello\n\n", "yes");
    if std::env::var("SHOW").is_ok() { eprintln!("-----\n{}\n-----", out); }
    assert!(out.contains("the server stopped while answering"), "{}", out);
    assert!(out.contains("Continue from where it stopped?"), "{}", out);
    assert!(out.contains("the server goes on from its checkpoint (9 tokens) and 2 tokens read again"), "{}", out);
    // the text written shows once, and the rest after it
    assert_eq!(out.matches("Hello, wor").count(), 1, "{}", out);
    assert!(out.contains("ld! All done."), "{}", out);
    assert_eq!(out.matches("Thinking about").count(), 1, "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "{:?}", got);
    let (a, b) = (json_of(&got[0]), json_of(&got[1]));
    // the project's folder for the server's checkpoints, in both requests
    let dir = a.get("strata_resume_dir").and_then(|d| d.as_str()).unwrap_or("").to_string();
    assert!(dir.ends_with(".hurairah/resume") && dir.starts_with('/'), "{}", got[0]);
    assert!(a.get("strata_resume").is_none());
    let r = b.get("strata_resume").unwrap();
    assert_eq!(r.get("id").and_then(|x| x.as_str()), Some("req0001"));
    assert_eq!(r.get("reasoning").and_then(|x| x.as_str()), Some("Thinking about the greeting."));
    assert_eq!(r.get("content").and_then(|x| x.as_str()), Some("Hello, wor"));
    // the same messages went again
    assert_eq!(a.get("messages"), b.get("messages"));
    // the chat keeps the whole answer, and nothing pending
    let chats = hurairah::session::list(&home.join("sessions"));
    assert_eq!(chats.len(), 1);
    let last = chats[0].messages.last().unwrap();
    assert_eq!(last.get("content").and_then(|x| x.as_str()), Some("Hello, world! All done."), "{:?}", chats[0].messages);
    assert_eq!(chats[0].pending, None);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn no_keeps_the_cut_answer_and_the_next_line_is_a_message() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = strata(path) {
            return r;
        }
        if n == 1 {
            return first_answer();
        }
        sse(&[content("Second answer."), done("stop")])
    }));
    // a line that is not an answer to the question ends the cut answer and goes as the next message
    let (out, home) = run_in(port, "/advisor off\nsay hello\nand now?\n", "no");
    assert!(out.contains("Continue from where it stopped?"), "{}", out);
    assert!(out.contains("Second answer."), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "{:?}", got);
    let b = json_of(&got[1]);
    assert!(b.get("strata_resume").is_none(), "{}", got[1]);
    // the cut answer stayed in the chat as it was, and the new question follows it
    assert!(got[1].contains("Hello, wor") && got[1].contains("and now?"), "{}", got[1]);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn continue_off_only_says_it_failed() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = strata(path) {
            return r;
        }
        if n == 1 {
            return first_answer();
        }
        sse(&[content("never asked"), done("stop")])
    }));
    let (out, home) = run_in(port, "/advisor off\n/continue off\nsay hello\n", "off");
    assert!(!out.contains("Continue from where it stopped?"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn auto_waits_for_the_server_and_asks_again() {
    // the server drops the first request with no answer at all (it went away): /continue auto waits until /health
    // answers and sends the request again; nothing was written, so it is only asked again
    let health = Arc::new(Mutex::new(0usize));
    let h = health.clone();
    let (port, got) = server(Box::new(move |path, _body, n| {
        if path.starts_with("/health") {
            // down for the first two looks
            let mut k = h.lock().unwrap();
            *k += 1;
            if *k <= 2 {
                return http("503 Service Unavailable", "application/json", "{}");
            }
        }
        if let Some(r) = strata(path) {
            return r;
        }
        if n == 1 {
            return String::new();
        }
        sse(&[content("Back again."), done("stop")])
    }));
    let (out, home) = run_in(port, "/advisor off\n/continue auto\nhello?\n", "auto");
    assert!(out.contains("the server stopped while answering"), "{}", out);
    assert!(!out.contains("Continue from where it stopped?"), "{}", out);
    assert!(out.contains("asking again"), "{}", out);
    assert!(out.contains("Back again."), "{}", out);
    assert!(*health.lock().unwrap() >= 3);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "{:?}", got);
    // nothing was written: the request goes again as it was
    assert!(json_of(&got[1]).get("strata_resume").is_none(), "{}", got[1]);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn resume_goes_on_with_an_answer_that_was_cut_off() {
    // hurairah itself stopped while an answer was written: the chat keeps it as pending, and /resume asks to go on
    let req = r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"say hello"}],"stream":true,"strata_resume_dir":"/x/.hurairah/resume"}"#;
    let chat = format!(
        r#"{{"title":"say hello","model":"m","created":1,"updated":2,"messages":[{{"role":"system","content":"s"}},{{"role":"user","content":"say hello"}}],"pending":{{"think":"Thinking.","content":"Hello, wor","resume_id":"req0009","req":{}}}}}"#,
        req
    );
    let (port, got) = server(Box::new(|path, _body, _n| {
        if let Some(r) = strata(path) {
            return r;
        }
        sse(&[reasoning("Thinking."), content("Hello, wor"), content("ld!"), done("stop")])
    }));
    let (out, home) = run_with(port, "/resume\n/resume 1\n\n", "resume", &[("sessions/20261220-1200.json", chat)]);
    assert!(out.contains("its last answer was cut off"), "{}", out);
    assert!(out.contains("this answer was cut off while it was written"), "{}", out);
    assert!(out.contains("Continue from where it stopped?"), "{}", out);
    assert!(out.contains("ld!"), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 1, "{:?}", got);
    // the request it was sent with, again, with what was written
    let b = json_of(&got[0]);
    assert_eq!(b.get("strata_resume").and_then(|r| r.get("id")).and_then(|x| x.as_str()), Some("req0009"));
    assert_eq!(b.get("strata_resume").and_then(|r| r.get("content")).and_then(|x| x.as_str()), Some("Hello, wor"));
    assert_eq!(b.get("strata_resume_dir").and_then(|x| x.as_str()), Some("/x/.hurairah/resume"));
    let chats = hurairah::session::list(&home.join("sessions"));
    assert_eq!(chats[0].pending, None);
    assert_eq!(chats[0].messages.last().and_then(|m| m.get("content")).and_then(|x| x.as_str()), Some("Hello, world!"));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_space_held_past_the_screen_shows_once() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = strata(path) {
            return r;
        }
        if n == 1 {
            let id = r#"{"choices":[{"delta":{"content":""}}],"strata_resume_id":"req0003"}"#.to_string();
            return cut_sse(&[id, content("Hello,")]);
        }
        sse(&[content("Hello,"), content(" "), content("world."), done("stop")])
    }));
    let (out, home) = run_in(port, "/advisor off\nsay hello\ny\n", "space");
    assert!(out.contains("Hello,\n") && out.contains(" world."), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 2);
    let chats = hurairah::session::list(&home.join("sessions"));
    assert_eq!(chats[0].messages.last().and_then(|m| m.get("content")).and_then(|x| x.as_str()), Some("Hello, world."));
    let _ = std::fs::remove_dir_all(&home);
}
