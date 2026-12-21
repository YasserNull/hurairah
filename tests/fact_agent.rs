// Facts through the whole program, against a fake BadPolyStrata: a question that ends with @learn is
// answered, its fact is checked and saved as F1, and the next chat carries it. Lines are piped in.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

fn http(status: &str, ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, ctype, body.len(), body)
}

fn sse(events: &[&str]) -> String {
    let mut b = String::new();
    for e in events {
        b.push_str(&format!("data: {}\n\n", e));
    }
    b.push_str("data: [DONE]\n\n");
    http("200 OK", "text/event-stream", &b)
}

fn reply(reasoning: &str, content: &str, extra: &str) -> String {
    let j = |s: &str| hurairah::json::Json::str(s).dump();
    let body = format!(r#"{{"choices":[{{"message":{{"role":"assistant","reasoning_content":{},"content":{}}}}}]{}}}"#, j(reasoning), j(content), extra);
    http("200 OK", "application/json", &body)
}

fn fake(knew: bool) -> (u16, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let mut s = match s {
                Ok(s) => s,
                Err(_) => return,
            };
            let mut buf = Vec::new();
            let mut b = [0u8; 65536];
            let (method, path, body) = loop {
                let n = s.read(&mut b).unwrap_or(0);
                buf.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = t.find("\r\n\r\n") {
                    let len: usize = t.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        let mut w = t.split_whitespace();
                        let m = w.next().unwrap_or("").to_string();
                        let p = w.next().unwrap_or("").to_string();
                        break (m, p, t[i + 4..].to_string());
                    }
                }
                if n == 0 {
                    break (String::new(), String::new(), String::new());
                }
            };
            s2.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
            let r = route(&method, &path, &body, knew);
            let _ = s.write_all(r.as_bytes());
        }
    });
    (port, seen)
}


fn route(method: &str, path: &str, body: &str, knew: bool) -> String {
    let json = |b: &str| http("200 OK", "application/json", b);
    match (method, path) {
        ("GET", p) if p.starts_with("/v1/models") => json(r#"{"object":"list","data":[{"id":"m","object":"model","strata_jasosa":{"model":"00000000000000ab"}}]}"#),
        ("GET", p) if p.starts_with("/props") => json(r#"{"chat_template":"x","strata_jasosa":{"model":"00000000000000ab"}}"#),
        ("POST", "/v1/jasosa/fact/capture") => json(r#"{"capture":"k1","pos":7,"token":"x","first":0,"rows":9,"layers":[10,12]}"#),
        ("POST", "/v1/jasosa/fact/record") => json(r#"{"candidate":"c7","layer":12,"threshold":0.6,"layers":[{"layer":12,"ok":true,"lowest_fire":0.8,"highest_quiet":0.3}]}"#),
        ("POST", "/v1/jasosa/check") => sse(&[r#"{"total":1}"#, r#"{"id":"r1","fired":false,"same":true}"#, r#"{"result":{"same":1,"changed":[],"fired":[],"total":1}}"#]),
        ("POST", "/v1/jasosa/lessons/save") => json(r#"{"id":"F1"}"#),
        ("DELETE", p) if p.starts_with("/v1/jasosa/lessons/") => json(r#"{"removed":"F1"}"#),
        ("POST", "/v1/chat/completions") if body.contains("\"stream\":false") => {
            if body.contains("Decide whether the answer gave") {
                return reply("", r#"{"learnable": true, "subject": "Zorvex Quill", "kind": "person", "aliases": [], "fact": "Zorvex Quill makes lamps in Oran.", "from_search": false}"#, "");
            }
            if body.contains("Does the answer already state the fact") {
                let k = body.find("Answer:\\n").map(|i| body[i..].contains("lamps")).unwrap_or(false);
                return reply("", &format!(r#"{{"knew": {}}}"#, k), "");
            }
            if body.contains("Answer from what you already know") {
                return reply("", if knew { "Zorvex Quill makes lamps." } else { "I do not know that name." }, "");
            }
            if body.contains("You plan a test") {
                return reply("", r#"{"template": "Ada Lovelace", "wordings": ["Who is Zorvex Quill?"], "quiet": ["Mirel Hask"]}"#, "");
            }
            if body.contains("\"candidate\":\"c7\"") {
                if body.contains("Zorvex Quill") {
                    return reply("Note to self: Zorvex Quill makes lamps in Oran.", "He makes lamps in Oran.", r#","strata_jasosa":{"notes":[{"candidate":"c7","step":0}],"facts":{"rows":9,"missed":0,"scores":[{"candidate":"c7","score":0.9}]}}"#);
                }
                return reply("", "Someone else.", r#","strata_jasosa":{"notes":[],"facts":{"rows":9,"missed":0,"scores":[{"candidate":"c7","score":0.1}]}}"#);
            }
            if body.contains("Facts you learned earlier from a search") {
                return reply("", "Zorvex Quill makes lamps in Oran.", "");
            }
            reply("", "{}", "")
        }
        ("POST", "/v1/chat/completions") => sse(&[
            r#"{"choices":[{"delta":{"reasoning_content":"I should answer."}}]}"#,
            r#"{"choices":[{"delta":{"content":"Zorvex Quill makes lamps in Oran."}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]),
        _ => http("404 Not Found", "application/json", r#"{"error":{"message":"not found"}}"#),
    }
}
// run in `home` with HOME there too: no project, the lessons are the general ones
fn run(port: u16, home: &std::path::Path, lines: &str) -> String {
    run_in(port, home, home, lines)
}

// run with `cwd` as the working directory: a folder with .git is a project
fn run_in(port: u16, home: &std::path::Path, cwd: &std::path::Path, lines: &str) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hurairah"))
        .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
        .current_dir(cwd)
        .env("HOME", home)
        .env("HURAIRAH_HOME", home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn home(name: &str) -> std::path::PathBuf {
    let h = std::env::temp_dir().join(format!("hurairah-fact-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&h);
    std::fs::create_dir_all(&h).unwrap();
    h
}


#[test]
fn a_question_that_ends_with_learn_is_answered_then_its_fact_is_kept() {
    let (port, seen) = fake(false);
    let h = home("yes");
    let out = run(port, &h, "do you know Zorvex Quill @learn\ny\n/learn list\n/new\nwho is Zorvex Quill?\n");
    assert!(out.contains("· question to learn from (@learn at the end, no answer in this chat yet)"), "{}", out);
    assert!(out.contains("Zorvex Quill makes lamps in Oran."), "{}", out);
    assert!(out.contains("· learning the fact this answer found"), "{}", out);
    assert!(out.contains("Fact learned from a search"), "{}", out);
    assert!(out.contains("fact record: PASS (layer 12, threshold 0.60)"), "{}", out);
    assert!(out.contains("tested against: Ada Lovelace, Mirel Hask"), "{}", out);
    assert!(out.contains("as text: PASS"), "{}", out);
    assert!(out.contains("Save the fact record and the fact as text? [Y yes"), "{}", out);
    assert!(out.contains("Saved F1 (fact record + text): Zorvex Quill makes lamps in Oran."), "{}", out);
    assert!(out.contains("F1 ·") && out.contains("fact record + text"), "{}", out);
    let seen = seen.lock().unwrap();
    // the question went to the model without @learn
    let chats: Vec<&String> = seen.iter().filter(|s| s.1 == "/v1/chat/completions" && s.2.contains("\"stream\":true")).map(|s| &s.2).collect();
    assert!(chats[0].contains("do you know Zorvex Quill") && !chats[0].contains("@learn"), "{}", chats[0]);
    assert!(seen.iter().any(|s| s.1 == "/v1/jasosa/lessons/save" && s.2.contains(r#""id":"F1""#)));
    // the next chat names the fact record and carries the fact as text
    let last = chats.iter().rev().find(|b| b.contains("who is Zorvex Quill?")).expect("the later question");
    assert!(last.contains(r#""strata_jasosa":{"lessons":["F1"]"#), "{}", last);
    assert!(last.contains("Facts you learned earlier from a search (use them where they apply):\\n- Zorvex Quill makes lamps in Oran."), "{}", last);
    let saved = std::fs::read_to_string(h.join("lessons").join("lessons.json")).unwrap();
    assert!(saved.contains(r#""kind":"fact""#) && saved.contains(r#""action":"fact""#) && saved.contains("zorvex quill"), "{}", saved);
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn nothing_is_kept_when_the_model_knew_or_facts_are_off() {
    let (port, seen) = fake(true);
    let h = home("knew");
    let out = run(port, &h, "do you know Zorvex Quill @learn\n");
    assert!(out.contains("the model already said it: nothing to learn"), "{}", out);
    assert!(!seen.lock().unwrap().iter().any(|s| s.1.starts_with("/v1/jasosa/fact")));
    let _ = std::fs::remove_dir_all(&h);

    let (port, seen) = fake(false);
    let h = home("off");
    let out = run(port, &h, "/learn facts off\ndo you know Zorvex Quill @learn\n/learn\n");
    assert!(out.contains("facts off: answers that used a search are not learned from"), "{}", out);
    assert!(out.contains("Zorvex Quill makes lamps in Oran."), "{}", out);
    assert!(!out.contains("learning the fact"), "{}", out);
    assert!(out.contains("· facts off ·"), "{}", out);
    assert!(!seen.lock().unwrap().iter().any(|s| s.2.contains("Decide whether the answer gave")));
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn an_edited_fact_is_checked_again_and_no_keeps_nothing() {
    let (port, seen) = fake(false);
    let h = home("edit");
    let out = run(port, &h, "do you know Zorvex Quill @learn\ne\nZorvex Quill designs lamps in Oran.\nn\n");
    assert!(out.contains("checking the new fact"), "{}", out);
    assert!(out.contains("fact: Zorvex Quill designs lamps in Oran."), "{}", out);
    assert!(out.contains("nothing saved (you said no)"), "{}", out);
    assert!(!h.join("lessons").join("lessons.json").exists());
    let seen = seen.lock().unwrap();
    // the captures are made once; the record is made again with the new fact
    let caps = seen.iter().filter(|s| s.1 == "/v1/jasosa/fact/capture").count();
    assert_eq!(caps, 4, "question, one wording, the template and one quiet name");
    let recs: Vec<&String> = seen.iter().filter(|s| s.1 == "/v1/jasosa/fact/record").map(|s| &s.2).collect();
    assert_eq!(recs.len(), 2);
    assert!(recs[1].contains("designs lamps"), "{}", recs[1]);
    let _ = std::fs::remove_dir_all(&h);
}
