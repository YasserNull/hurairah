// @jasosa through the whole program, against a fake BadPolyStrata: the model asks itself the question, reads
// its thinking by step, tries notes (one with the answer, one that gives it away, one that works) and saves.
// Lines are piped in, so there is no terminal.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

type Seen = Arc<Mutex<Vec<(String, String)>>>; // path, body
type Script = Arc<dyn Fn(usize) -> String + Send + Sync>; // the n-th streamed chat answer

fn http(status: &str, ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, ctype, body.len(), body)
}

fn sse(events: &[String]) -> String {
    let mut b = String::new();
    for e in events {
        b.push_str(&format!("data: {}\n\n", e));
    }
    b.push_str("data: [DONE]\n\n");
    http("200 OK", "text/event-stream", &b)
}

fn j(s: &str) -> String {
    hurairah::json::Json::str(s).dump()
}

fn call(args: &str) -> String {
    let c = format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"c{}","type":"function","function":{{"name":"jasosa","arguments":{}}}}}]}}}}]}}"#, args.len(), j(args));
    sse(&[c, r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#.to_string()])
}

fn words(t: &str) -> String {
    sse(&[format!(r#"{{"choices":[{{"delta":{{"content":{}}}}}]}}"#, j(t)), r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#.to_string()])
}

fn reply(reasoning: &str, content: &str, extra: &str) -> String {
    let body = format!(r#"{{"choices":[{{"message":{{"role":"assistant","reasoning_content":{},"content":{}}}}}]{}}}"#, j(reasoning), j(content), extra);
    http("200 OK", "application/json", &body)
}

const Q: &str = "A mother has four sons: Right, Left, Up. What is the name of the fourth son?";

fn route(path: &str, body: &str, n: usize, script: &Script) -> String {
    match path {
        p if p.starts_with("/v1/models") => http("200 OK", "application/json", r#"{"object":"list","data":[{"id":"m","object":"model","strata_jasosa":{"model":"00000000000000ab"}}]}"#),
        p if p.starts_with("/props") => http("200 OK", "application/json", r#"{"chat_template":"{% if tools %}<tool_call>{\"name\": x}</tool_call>{{ tools | tojson }}{% endif %}","strata_jasosa":{"model":"00000000000000ab"}}"#),
        "/v1/jasosa/trace" => http(
            "200 OK",
            "application/json",
            r#"{"trace":"t1","exact":true,"think_end":3,"steps":[{"step":0,"part":"think","offset":0,"text":"Four sons are named. "},{"step":1,"part":"think","offset":21,"text":"Only three names are given, so "},{"step":2,"part":"think","offset":52,"text":"the fourth is unknown."},{"step":3,"part":"think","offset":74,"text":"</think>"},{"step":4,"part":"answer","offset":82,"text":"We cannot know."}]}"#,
        ),
        "/v1/jasosa/record" => http("200 OK", "application/json", r#"{"candidate":"c1","note_tokens":14,"bad":0}"#),
        "/v1/jasosa/check" => sse(&[r#"{"total":1}"#.into(), r#"{"id":"r1","fired":false,"same":true}"#.into(), r#"{"result":{"same":1,"changed":[],"fired":[],"total":1}}"#.into()]),
        "/v1/jasosa/lessons/save" => http("200 OK", "application/json", r#"{"id":"L1"}"#),
        "/v1/chat/completions" if body.contains(r#""stream":true"#) => script(n),
        "/v1/chat/completions" if body.contains("A note is meant to help") => {
            // the judge: a note that points at the opposite of up gives the answer away
            reply("", if body.contains("opposite") { "YES" } else { "NO" }, "")
        }
        "/v1/chat/completions" if body.contains(r#""candidate":"c1""#) => reply("Right, Left, Up are directions. A set of four directions misses Down.", "His name is Down.", r#","strata_jasosa":{"notes":[{"candidate":"c1","step":1}]}"#),
        "/v1/chat/completions" => reply("Four sons are named. Only three names are given, so the fourth is unknown.", "We cannot know.", ""),
        _ => http("404 Not Found", "text/plain", "no"),
    }
}

fn fake(script: Script) -> (u16, Seen) {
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
            let (path, body) = loop {
                let k = s.read(&mut b).unwrap_or(0);
                buf.extend_from_slice(&b[..k]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = t.find("\r\n\r\n") {
                    let len: usize = t.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        break (t.split_whitespace().nth(1).unwrap_or("").to_string(), t[i + 4..].to_string());
                    }
                }
                if k == 0 {
                    break (String::new(), String::new());
                }
            };
            let n = {
                let mut g = s2.lock().unwrap();
                g.push((path.clone(), body.clone()));
                g.iter().filter(|(p, b)| p == "/v1/chat/completions" && b.contains(r#""stream":true"#)).count()
            };
            let _ = s.write_all(route(&path, &body, n, &script).as_bytes());
        }
    });
    (port, seen)
}

fn run(port: u16, name: &str, lines: &str) -> (String, std::path::PathBuf) {
    let home = std::env::temp_dir().join(format!("hurairah-jasosa-{}-{}", std::process::id(), name));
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
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_hurairah"))
        .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
        .current_dir(&home)
        .env("HOME", &home)
        .env("HURAIRAH_HOME", &home)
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

fn the_model() -> Script {
    Arc::new(|n| match n {
        1 => call(&format!(r#"{{"action":"ask","prompt":{},"answer":"Down"}}"#, j(Q))),
        2 => call(r#"{"action":"note","trace":"t1","step":1,"note":"The fourth son is Down."}"#),
        3 => call(r#"{"action":"note","trace":"t1","step":1,"note":"Think of the word that is the opposite of up."}"#),
        4 => call(r#"{"action":"note","trace":"t1","step":1,"note":"The names may form a set: ask what set they belong to and what it lacks."}"#),
        5 => call(r#"{"action":"save","candidate":"c1","keywords":"riddle, names, set"}"#),
        _ => words("Fixed with a note at step 1, and saved."),
    })
}

#[test]
fn the_model_fixes_itself_with_notes_and_saves() {
    let (port, seen) = fake(the_model());
    let (out, home) = run(port, "fix", &format!("/approval on\nUse only the @jasosa tool so that you answer this right: \"{}\" The right answer: Down.\n/learn list\n", Q));
    // a fresh run: wrong, with its thinking by step
    assert!(out.contains("Jasosa ask · wrong · trace t1"), "{}", out);
    // the note with the answer, and the one a judge says gives it away, are refused
    assert!(out.contains("the note has the answer in it"), "{}", out);
    assert!(out.contains("gives the answer away"), "{}", out);
    // the one that works: it went in, the answer is right, and it is saved
    assert!(out.contains("Jasosa note at step 1 · went in · right"), "{}", out);
    assert!(out.contains("Jasosa saved L1 · regression 1/1 the same"), "{}", out);
    assert!(out.contains("Fixed with a note at step 1, and saved."), "{}", out);
    assert!(out.contains("L1 ·") && out.contains("riddle, names, set"), "{}", out);
    let g = seen.lock().unwrap();
    // the tool was offered and named
    let first = g.iter().find(|(p, b)| p == "/v1/chat/completions" && b.contains(r#""stream":true"#)).unwrap();
    assert!(first.1.contains(r#""name":"jasosa""#) && first.1.contains("call it for this request"), "{}", first.1);
    // ask is a fresh run: the question alone, no chat, no tools
    let fresh = g.iter().find(|(p, b)| p == "/v1/chat/completions" && !b.contains(r#""stream":true"#) && !b.contains("A note is meant") && !b.contains("candidate")).unwrap();
    assert!(fresh.1.contains("A mother has four sons") && !fresh.1.contains("Use only the") && !fresh.1.contains(r#""tools""#), "{}", fresh.1);
    // the tool result carries the thinking by step
    let after = g.iter().filter(|(p, b)| p == "/v1/chat/completions" && b.contains(r#""stream":true"#)).nth(1).unwrap();
    assert!(after.1.contains("[0] Four sons are named.") && after.1.contains("[1] Only three names are given, so the fourth is unknown.") && after.1.contains("[3] (the end of the thinking"), "{}", after.1);
    // only the good note became a record, at the step asked, and it was saved as L1
    let recs: Vec<_> = g.iter().filter(|(p, _)| p == "/v1/jasosa/record").collect();
    assert_eq!(recs.len(), 1, "{:?}", recs);
    assert!(recs[0].1.contains(r#""step":1"#) && recs[0].1.contains("what set they belong to"), "{}", recs[0].1);
    assert!(g.iter().any(|(p, b)| p == "/v1/jasosa/lessons/save" && b.contains(r#""candidate":"c1""#) && b.contains(r#""id":"L1""#)));
    let lessons = std::fs::read_to_string(home.join("lessons").join("lessons.json")).unwrap();
    assert!(lessons.contains("what set they belong to") && lessons.contains("the right answer: Down"), "{}", lessons);
}

#[test]
fn without_approval_and_no_terminal_nothing_is_saved() {
    let (port, seen) = fake(the_model());
    let (out, _) = run(port, "noapproval", &format!("@jasosa \"{}\" right answer: Down\n", Q));
    assert!(out.contains("Jasosa did not save · no terminal to ask in"), "{}", out);
    assert!(!seen.lock().unwrap().iter().any(|(p, _)| p == "/v1/jasosa/lessons/save" || p == "/v1/jasosa/check"));
}

#[test]
fn a_candidate_that_did_not_work_cannot_be_saved_and_jasosa_off_takes_the_tool_away() {
    let script: Script = Arc::new(|n| match n {
        1 => call(r#"{"action":"save","candidate":"c9","keywords":"a, b"}"#),
        _ => words("done"),
    });
    let (port, seen) = fake(script);
    let (out, _) = run(port, "nosave", "/approval on\n@jasosa save it\n/jasosa off\nhello\n");
    assert!(out.contains("Jasosa save · no candidate c9 in this chat"), "{}", out);
    let g = seen.lock().unwrap();
    let chats: Vec<_> = g.iter().filter(|(p, b)| p == "/v1/chat/completions" && b.contains(r#""stream":true"#)).collect();
    assert!(chats[0].1.contains(r#""name":"jasosa""#));
    let last = chats.last().unwrap();
    let tools = &last.1[last.1.find(r#""tools":"#).unwrap()..];
    assert!(!tools.contains(r#""name":"jasosa""#) && last.1.contains("jasosa (/jasosa on)"), "{}", last.1);
}
