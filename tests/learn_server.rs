// The calls to BadPolyStrata's lesson routes, against a fake server.
use hurairah::http::Endpoint;
use hurairah::json::{self, Json};
use hurairah::learn::server::{self, CheckEvent};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread;

type Seen = Arc<Mutex<Vec<(String, String, String)>>>; // method, path, body

fn fake(route: fn(&str, &str, &str) -> String) -> (Endpoint, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen: Seen = Arc::new(Mutex::new(vec![]));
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
                        break (w.next().unwrap_or("").to_string(), w.next().unwrap_or("").to_string(), t[i + 4..].to_string());
                    }
                }
                if n == 0 {
                    break (String::new(), String::new(), String::new());
                }
            };
            s2.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
            let _ = s.write_all(route(&method, &path, &body).as_bytes());
        }
    });
    (Endpoint { ip: "127.0.0.1".into(), port, key: None }, seen)
}

fn http(status: &str, body: &str) -> String {
    format!("HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, body.len(), body)
}

fn no() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn route(method: &str, path: &str, body: &str) -> String {
    match (method, path) {
        ("POST", "/v1/jasosa/trace") => http(
            "200 OK",
            r#"{"trace":"t1","exact":false,"think_end":2,"steps":[{"step":0,"part":"think","offset":0,"text":"hm"},{"step":1,"part":"think","offset":2,"text":"\n"},{"step":2,"part":"think","offset":3,"text":"</think>"},{"step":3,"part":"answer","offset":11,"text":"xx()"}]}"#,
        ),
        ("POST", "/v1/jasosa/record") => {
            if body.contains("bad note") {
                http("400 Bad Request", r#"{"error":{"message":"note: 1..400 printable ASCII bytes"}}"#)
            } else {
                http("200 OK", r#"{"candidate":"c9","note_tokens":12,"bad":3}"#)
            }
        }
        ("POST", "/v1/jasosa/lessons/save") => http("200 OK", r#"{"id":"L1"}"#),
        ("GET", "/v1/jasosa/lessons") => http("200 OK", r#"{"model":"00000000000000ab","lessons":[{"id":"L1","note":"n"}]}"#),
        ("DELETE", "/v1/jasosa/lessons/L1") => http("200 OK", r#"{"removed":"L1"}"#),
        ("POST", "/v1/chat/completions") => http(
            "200 OK",
            r#"{"choices":[{"message":{"role":"assistant","reasoning_content":"ask first","content":"Which GTK version?"}}],"strata_jasosa":{"notes":[{"candidate":"c9","step":4}],"spy":{"acted":1,"seen":9}}}"#,
        ),
        ("POST", "/v1/jasosa/check") => {
            let ev = [r#"{"total":2}"#, r#"{"id":"q1","fired":false,"same":true}"#, r#"{"id":"q2","fired":true,"same":false,"before":"a","after":"b"}"#, r#"{"result":{"same":1,"changed":["q2"],"fired":["q2"],"total":2}}"#];
            let mut b = String::new();
            for e in ev {
                b.push_str(&format!("data: {}\n\n", e));
            }
            b.push_str("data: [DONE]\n\n");
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{}", b)
        }
        _ => http("404 Not Found", r#"{"error":{"message":"not found"}}"#),
    }
}

#[test]
fn routes() {
    let (ep, seen) = fake(route);
    let req = json::parse(r#"{"model":"m","messages":[{"role":"user","content":"gtk window"}],"stream":true,"return_progress":true,"tools":[]}"#).unwrap();
    let t = server::trace(&ep, &req, "hm", "xx()", no()).unwrap();
    assert_eq!((t.id.as_str(), t.exact, t.think_end, t.steps.len()), ("t1", false, Some(2), 4));
    assert!(t.steps[0].think && !t.steps[3].think);
    assert_eq!(t.text(), "hm\n</think>xx()");
    let sent = json::parse(&seen.lock().unwrap()[0].2).unwrap();
    assert!(sent.get("stream").is_none() && sent.get("return_progress").is_none(), "the trace is not streamed");
    assert_eq!(sent.get("reply").and_then(|r| r.get("content")).and_then(Json::as_str), Some("xx()"));
    assert!(sent.get("tools").is_some(), "the same request, tools included");

    let c = server::record(&ep, "t1", 2, "Ask the GTK version first.", false, 0.9).unwrap();
    assert_eq!((c.id.as_str(), c.note_tokens), ("c9", Some(12)));
    assert!(seen.lock().unwrap()[1].2.contains(r#""action":"note""#));
    let e = server::record(&ep, "t1", 2, "bad note", true, 0.9).unwrap_err();
    assert!(e.contains("printable ASCII"), "{}", e);

    let r = server::ask(&ep, &req, Some(Json::obj(vec![("candidate", Json::str("c9"))])), no()).unwrap();
    assert_eq!(r.content, "Which GTK version?");
    assert_eq!(r.reasoning, "ask first");
    assert_eq!(r.fired, vec![("c9".to_string(), 4)]);
    assert!(r.acted);
    let sent = json::parse(&seen.lock().unwrap().last().unwrap().2).unwrap();
    assert_eq!(sent.get("stream"), Some(&Json::Bool(false)));
    assert_eq!(sent.get("temperature").and_then(Json::as_f64), Some(0.0));
    assert!(sent.get("strata_jasosa").is_some());

    let mut events = vec![];
    let res = server::check(&ep, "c9", &[("L1".to_string(), "gtk window".to_string())], Some("high"), 1500, no(), |e| events.push(e.clone())).unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(res, CheckEvent::Result { same: 1, changed: vec!["q2".into()], fired: vec!["q2".into()], total: 2 });
    assert!(matches!(&events[2], CheckEvent::Question { id, same: false, before, .. } if id == "q2" && before == "a"));

    server::save(&ep, "c9", "L1").unwrap();
    assert_eq!(server::list(&ep).unwrap(), ("00000000000000ab".to_string(), vec!["L1".to_string()]));
    server::remove(&ep, "L1").unwrap();
    assert!(server::remove(&ep, "../x").is_err(), "a bad name is never sent");
    let methods: Vec<String> = seen.lock().unwrap().iter().map(|(m, p, _)| format!("{} {}", m, p)).collect();
    assert_eq!(methods.last().map(|s| s.as_str()), Some("DELETE /v1/jasosa/lessons/L1"));
}

#[test]
fn replies_in_the_wrong_field_are_split() {
    let v = json::parse(r#"{"choices":[{"message":{"content":"<think>\nhm\n</think>\n\nanswer"}}]}"#).unwrap();
    let r = server::parse_reply(&v).unwrap();
    assert_eq!((r.reasoning.as_str(), r.content.as_str()), ("hm\n", "answer"));
    assert!(r.fired.is_empty() && !r.acted);
    assert!(server::parse_reply(&json::parse(r#"{"error":{"message":"no"}}"#).unwrap()).is_err());
    assert!(server::parse_check_event(r#"{"error":"engine died"}"#).is_err());
}

fn route2(method: &str, path: &str, body: &str) -> String {
    let reply = |reasoning: &str, content: &str, extra: &str| {
        http("200 OK", &format!(r#"{{"choices":[{{"message":{{"reasoning_content":{},"content":{}}}}}]{}}}"#, Json::str(reasoning).dump(), Json::str(content).dump(), extra))
    };
    if path == "/v1/jasosa/check" {
        return route(method, path, body);
    }
    if body.contains("strict judge") {
        // the judge passes an answer that asks for the version
        return if body.contains("Which GTK version") { reply("", "PASS\nIt asks for the version.", "") } else { reply("", "FAIL: still uses xx.", "") };
    }
    if body.contains("\"candidate\":\"c9\"") {
        return reply("Note: ask the version.", "Which GTK version do you have?", r#","strata_jasosa":{"notes":[{"candidate":"c9","step":5}],"spy":{"acted":1}}"#);
    }
    if body.contains("\"candidate\":\"c0\"") {
        return reply("hm", "Use xx().", r#","strata_jasosa":{"notes":[],"spy":{"acted":0}}"#);
    }
    if body.contains("Lessons from this user") {
        return reply("", "Which GTK version do you have?", "");
    }
    reply("", "Use xx().", "")
}

#[test]
fn checks_each_layer_alone() {
    use hurairah::learn::check::{self, Ctx};
    let (ep, seen) = fake(route2);
    let c = Ctx { ep: &ep, model: "m", judge_effort: Some("none"), cancel: no() };
    let req = json::parse(r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"gtk window"}],"stream":true}"#).unwrap();
    let r = check::record(&c, &req, "c9", "gtk window", "ask my version").unwrap();
    assert!(r.pass && r.fired, "{:?}", r);
    assert_eq!(r.reason, "It asks for the version.");
    let sent = json::parse(&seen.lock().unwrap()[0].2).unwrap();
    let j = sent.get("strata_jasosa").unwrap();
    assert_eq!(j.get("lessons"), Some(&Json::Arr(vec![])), "only this record, no saved lessons");
    assert_eq!(j.get("notes").and_then(Json::as_str), Some("3:0"));
    let judge = json::parse(&seen.lock().unwrap()[1].2).unwrap();
    assert_eq!(judge.get("reasoning_effort").and_then(Json::as_str), Some("none"));
    assert!(judge.get("strata_jasosa").is_none());
    // a note that never went in fails, with no judge
    let n = seen.lock().unwrap().len();
    let r = check::record(&c, &req, "c0", "gtk window", "ask my version").unwrap();
    assert!(!r.pass && !r.fired);
    assert_eq!(seen.lock().unwrap().len(), n + 1);
    // the text layer: the note before the user's message, no records
    let r = check::text(&c, &req, "Lessons from this user's earlier corrections:\n- Ask the version.\n", "gtk window", "ask my version").unwrap();
    assert!(r.pass, "{:?}", r);
    let sent = json::parse(&seen.lock().unwrap()[n + 1].2).unwrap();
    assert!(sent.get("strata_jasosa").is_none());
    let user = sent.get("messages").unwrap().at(1).unwrap().get("content").and_then(Json::as_str).unwrap();
    assert!(user.starts_with("Lessons from this user") && user.ends_with("\ngtk window"), "{}", user);
    // the regression set, with the saved lessons' questions
    let mut ticks = vec![];
    let g = check::regress(&c, "c9", &[("L1".into(), "q".into())], None, |d, t| ticks.push((d, t))).unwrap();
    assert_eq!(g.changed, vec!["q2"]);
    assert_eq!(g.first, Some(("q2".into(), "a".into(), "b".into())));
    assert_eq!(ticks, vec![(0, 2), (1, 2), (2, 2)]);
}

#[test]
fn verdicts() {
    use hurairah::learn::check::parse_verdict;
    assert_eq!(parse_verdict("PASS\nIt asks."), Some((true, "It asks.".into())));
    assert_eq!(parse_verdict("**FAIL**: uses xx"), Some((false, "uses xx".into())));
    assert_eq!(parse_verdict("pass - fine"), Some((true, "fine".into())));
    assert_eq!(parse_verdict("I think it passes"), None);
    assert_eq!(parse_verdict(""), None);
}
