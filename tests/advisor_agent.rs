// /advisor through the whole program against a fake server: the questions, the answers (an option and a typed
// one), the new prompt and the choice between it and the original. Lines are piped in, so there is no terminal.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

fn http(ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", ctype, body.len(), body)
}

fn j(s: &str) -> String {
    hurairah::json::Json::str(s).dump()
}

// advisor: the model's text for the questions request; the rewrite is always REWRITTEN
fn fake(questions: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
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
                        break (t.split_whitespace().nth(1).unwrap_or("").to_string(), t[i + 4..].to_string());
                    }
                }
                if n == 0 {
                    break (String::new(), String::new());
                }
            };
            let r = if path.starts_with("/v1/models") {
                http("application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#)
            } else if path.starts_with("/props") {
                http("application/json", "{}")
            } else if body.contains(r#""stream":true"#) {
                g.lock().unwrap().push(body.clone());
                let c = format!(r#"data: {{"choices":[{{"delta":{{"content":"ANSWERED"}}}}]}}{}data: {{"choices":[{{"delta":{{}},"finish_reason":"stop"}}]}}{}data: [DONE]{}"#, "\n\n", "\n\n", "\n\n");
                http("text/event-stream", &c)
            } else {
                g.lock().unwrap().push(format!("ADVISOR {}", body));
                let text = if body.contains("Rewrite this prompt") { "Make a CLI tool in Rust; the user wants: my own words." } else { questions };
                http("application/json", &format!(r#"{{"choices":[{{"message":{{"role":"assistant","content":{}}}}}]}}"#, j(text)))
            };
            let _ = s.write_all(r.as_bytes());
        }
    });
    (port, got)
}

fn run(port: u16, lines: &str) -> String {
    let home = std::env::temp_dir().join(format!("hurairah-advisor-{}-{}", std::process::id(), port));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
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
    let _ = std::fs::remove_dir_all(&home);
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

const QS: &str = "Q: Which language?\nA: Rust\nB: Python\n\nQ: Who uses it?\nA: only me\nB: a team";

#[test]
fn questions_then_the_new_prompt_is_sent() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool\na\nmy own words\ny\n");
    assert!(out.contains("Which language? (1/2)") && out.contains("  A Rust") && out.contains("  Your answer"), "{}", out);
    assert!(out.contains("Who uses it? (2/2)"), "{}", out);
    assert!(out.contains("new prompt:\nMake a CLI tool in Rust; the user wants: my own words."), "{}", out);
    assert!(out.contains("ANSWERED"), "{}", out);
    let g = got.lock().unwrap();
    // the rewrite got the original and both answers: the option's text, and the typed one
    let rw = g.iter().find(|b| b.contains("Rewrite this prompt")).unwrap();
    assert!(rw.contains("make a tool") && rw.contains("Which language? -> Rust") && rw.contains("Who uses it? -> my own words"), "{}", rw);
    // the chat has only the new prompt: no advisor message in it
    let chat: Vec<_> = g.iter().filter(|b| !b.starts_with("ADVISOR")).collect();
    assert_eq!(chat.len(), 1, "{:?}", chat);
    assert!(chat[0].contains("Make a CLI tool in Rust") && !chat[0].contains(r#""content":"make a tool""#) && !chat[0].contains("Which language"), "{}", chat[0]);
}

#[test]
fn no_sends_the_prompt_as_it_was_typed() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool\nb\nb\nn\n");
    assert!(out.contains("ANSWERED"), "{}", out);
    let g = got.lock().unwrap();
    let chat: Vec<_> = g.iter().filter(|b| !b.starts_with("ADVISOR")).collect();
    assert_eq!(chat.len(), 1);
    assert!(chat[0].contains(r#""content":"make a tool""#) && !chat[0].contains("CLI tool in Rust"), "{}", chat[0]);
}

#[test]
fn a_clear_prompt_goes_as_it_is_and_off_asks_nothing() {
    let (port, got) = fake("NONE");
    let out = run(port, "/advisor on\nwhat is 2+2\n");
    assert!(out.contains("the prompt is clear, sent as it is") && out.contains("ANSWERED"), "{}", out);
    assert_eq!(got.lock().unwrap().iter().filter(|b| b.starts_with("ADVISOR")).count(), 1);
    // off (the default): the model is asked nothing but the chat
    let (port, got) = fake(QS);
    run(port, "what is 2+2\n/advisor on\n/advisor off\nand 3+3\n");
    assert!(got.lock().unwrap().iter().all(|b| !b.starts_with("ADVISOR")));
}

#[test]
fn a_failed_advisor_still_sends_the_prompt() {
    // text that is not in the form: no questions, the prompt goes as it is
    let (port, got) = fake("I think you should ask about the language.");
    let out = run(port, "/advisor on\nmake a tool\n");
    assert!(out.contains("ANSWERED"), "{}", out);
    assert!(got.lock().unwrap().iter().any(|b| !b.starts_with("ADVISOR") && b.contains(r#""content":"make a tool""#)));
}

// The advisor asks at the end of the chat as the next main request sends it: the same messages and tools before
// its own message, so the server takes the chat up from its cache for the advisor and again for the main request.
#[test]
fn the_advisor_asks_at_the_end_of_the_chat_with_the_main_requests_start() {
    use hurairah::json::{self, Json};
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool\na\na\ny\nnow add tests\nb\nb\ny\n");
    assert_eq!(out.matches("ANSWERED").count(), 2, "{}", out);
    let g = got.lock().unwrap();
    let parse = |b: &str| json::parse(b.strip_prefix("ADVISOR ").unwrap_or(b)).unwrap();
    let msgs = |v: &Json| v.get("messages").and_then(Json::as_arr).unwrap().to_vec();
    let mains: Vec<Json> = g.iter().filter(|b| !b.starts_with("ADVISOR")).map(|b| parse(b)).collect();
    let advs: Vec<Json> = g.iter().filter(|b| b.starts_with("ADVISOR")).map(|b| parse(b)).collect();
    assert_eq!((mains.len(), advs.len()), (2, 4), "{:?}", g);
    // the second prompt's two advisor requests (questions, rewrite) and the main request after them
    let main = msgs(&mains[1]);
    for a in &advs[2..] {
        let am = msgs(a);
        assert_eq!(am.len(), main.len(), "the chat and one advisor message");
        assert_eq!(am[..am.len() - 1], main[..main.len() - 1], "the same chat before it");
        let last = am.last().unwrap();
        assert_eq!(last.get("role").and_then(Json::as_str), Some("user"));
        assert!(last.get("content").and_then(Json::as_str).unwrap().starts_with(hurairah::advisor::ADVISOR_NOTE));
        assert_eq!(a.get("tools").map(|t| t.dump()), mains[1].get("tools").map(|t| t.dump()), "the same tools");
    }
    // the chat itself holds no advisor message
    assert!(main.iter().all(|m| !m.get("content").and_then(Json::as_str).unwrap_or("").contains(hurairah::advisor::ADVISOR_NOTE)));
}
