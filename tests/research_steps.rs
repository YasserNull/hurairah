use hurairah::api::Delta;
use hurairah::http::Endpoint;
use hurairah::json::{self, Json};
use hurairah::research::steps::{self, Brain, Choice, Engine, Reply};
use hurairah::research::todo::Size;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread;

// answers with the next scripted JSON and keeps what it was asked
struct Script {
    replies: Vec<&'static str>,
    asked: Vec<(String, String)>,
}

impl Brain for Script {
    fn ask(&mut self, name: &str, _system: &str, user: &str, _schema: &Json, _c: &Arc<AtomicBool>) -> Result<Reply, String> {
        self.asked.push((name.to_string(), user.to_string()));
        let r = self.replies.remove(0);
        Ok(Reply { value: json::parse(r).unwrap(), prompt_tokens: Some(100), cached: None, bytes: user.len() })
    }
}

fn no() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[test]
fn find_json_in_replies() {
    assert_eq!(steps::find_json(r#"{"a":1}"#).unwrap().get("a").unwrap().as_f64(), Some(1.0));
    assert!(steps::find_json("```json\n{\"a\": [1, 2]}\n```").is_some());
    assert!(steps::find_json("<think>maybe {\"x\":0}</think>\nHere: {\"a\":2} done").unwrap().get("a").is_some());
    assert!(steps::find_json("[1,2]").is_none());
    assert!(steps::find_json("no json } here {").is_none());
}

#[test]
fn quotes_must_be_word_for_word() {
    let text = "Ownership is a set of rules that govern\nhow a Rust program   manages memory.";
    assert!(steps::quote_in(text, "rules that govern how a Rust program manages memory."));
    assert!(!steps::quote_in(text, "rules that control how a Rust program manages memory."));
    assert!(!steps::quote_in(text, "Ownership is ... memory."));
    assert!(!steps::quote_in(text, "a set")); // too short to mean anything
}

#[test]
fn steps_read_replies() {
    let mut b = Script {
        replies: vec![
            r#"{"goal":"g","done_when":"d","size":"deep","aims":["a1"],"steps":[{"do":"search","what":"rustls docs","priority":"high","queries":[{"q":"rust tls","source":"web"},{"q":"","source":"web"},{"q":"rustls","source":""}],"sub":[{"do":"collect","what":"crate names","priority":"normal"}]}]}"#,
            r#"{"scores":[{"n":2,"score":9},{"n":7,"score":10},{"n":1,"score":99}]}"#,
            r#"{"action":"section","n":3}"#,
            r#"{"action":"grep","words":[]}"#,
            r#"{"facts":[{"quote":"q1","note":"n1"},{"quote":"","note":"empty"}],"links":[1,5,0],"keep_reading":true}"#,
            r#"{"found":true,"answer":"yes [1]","cites":[1,-2],"missing":""}"#,
            r#"{"supported":false,"problem":"p"}"#,
        ],
        asked: vec![],
    };
    let (p, _) = steps::plan(&mut b, "how does rustls work?", &no()).unwrap();
    assert_eq!(p.size, Size::Deep);
    assert_eq!(p.aims, ["a1"]);
    let s: Vec<String> = p.steps.iter().map(|s| s.title()).collect();
    assert_eq!(s, ["1 search: rustls docs", "1.1 collect: crate names", "2 answer: answer the question from the notes"]);
    assert_eq!(p.steps[0].queries.len(), 2);
    assert_eq!(p.steps[0].queries[1].source, "web");
    assert!(b.asked[0].1.contains("TASK:
Plan the research"));
    let head = steps::head("q", &p.done_when, "[1] a note");
    assert_eq!(head.start, "QUESTION:\nq\n\nDONE WHEN:\nd\n\nNOTES:\n[1] a note\n\n");
    assert_eq!(head.task("Do it."), format!("{}TASK:\nDo it.", head.start));
    // what is still unknown changes often: it comes after the step's own text, never inside the start
    let h2 = head.clone().with_unknown("the year");
    assert_eq!(h2.start, head.start);
    assert!(h2.task("Do it.").ends_with("Do it.\nSTILL UNKNOWN: the year\n"));

    let c = [steps::Candidate { url: "u1", title: "t1", snippet: "s" }, steps::Candidate { url: "u2", title: "t2", snippet: "s" }];
    assert_eq!(steps::rank(&mut b, &head, &c, &no()).unwrap().0, vec![10, 9]);
    assert_eq!(steps::choose(&mut b, &head, "book", "1. a", &no()).unwrap().0, Choice::Section(3));
    assert_eq!(steps::choose(&mut b, &head, "book", "1. a", &no()).unwrap().0, Choice::Read);
    let (e, _) = steps::extract(&mut b, &head, "src", "p.1", "piece", &["https://a".into(), "https://b".into()], &no()).unwrap();
    assert_eq!(e.facts.len(), 1);
    assert_eq!(e.links, vec![1]);
    assert!(e.keep_reading);
    let (d, _) = steps::answer(&mut b, &head, &no()).unwrap();
    assert!(d.found);
    assert_eq!(d.cites, vec![1]);
    let ((ok, problem), _) = steps::verify(&mut b, "q", "a", "[1] q", &no()).unwrap();
    assert!(!ok);
    assert_eq!(problem, "p");
    // every step's request starts with the same head, so the prefix cache is reused
    for (name, user) in &b.asked[1..6] {
        assert!(user.starts_with(&head.start), "{}", name);
    }
    assert!(b.asked[6].1.starts_with("QUESTION:\nq\n\nTASK:\n"));
}

#[test]
fn review_reads_changes_to_the_list() {
    let mut b = Script {
        replies: vec![r#"{"result":"a developer","done":true,"keywords":["ModA"],"add":[{"under":1,"do":"search","what":"ModA comments","priority":"high","queries":[{"q":"ModA","source":"web"}]},{"under":"","do":"verify","what":"second source","priority":"low"}],"drop":[3,"4"],"next":"1.1","answer_now":false,"size":"deep","why":"many projects","notice":"two sources disagree"}"#],
        asked: vec![],
    };
    let head = steps::head("q", "d", "").with_todo("GOAL: g\n[1] doing search (high): who", "1 search: who").with_unknown("who");
    let (r, _) = steps::review(&mut b, &head, "1 search: who", "2 new notes:\n[1] a dev", &no()).unwrap();
    assert_eq!(r.result, "a developer");
    assert!(r.done && !r.answer_now);
    assert_eq!(r.keywords, ["ModA"]);
    assert_eq!(r.add.len(), 2);
    assert_eq!(r.add[0].0, "1");
    assert_eq!(r.add[0].1.queries[0].q, "ModA");
    assert_eq!(r.add[1].1.priority, 3);
    assert_eq!(r.drop, ["3", "4"]);
    assert_eq!(r.next, "1.1");
    assert_eq!(r.size, Some(Size::Deep));
    assert_eq!(r.notice, "two sources disagree");
    // the list and the step come after the shared start and before the task; what ran comes last
    let user = &b.asked[0].1;
    assert!(user.starts_with(&format!("{}TO-DO:\nGOAL: g\n[1] doing search (high): who\nSTEP NOW: 1 search: who\n\nTASK:\nA step of the to-do list just ran.", head.start)), "{}", user);
    assert!(user.contains("STILL UNKNOWN: who\nSTEP THAT RAN: 1 search: who\nWHAT IT GAVE:\n2 new notes:\n[1] a dev\n"), "{}", user);
}

// a fake engine: one scripted HTTP reply per request, keeps the request bodies
fn engine(replies: Vec<String>) -> (Endpoint, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    thread::spawn(move || {
        for reply in replies {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = Vec::new();
            let mut b = [0u8; 65536];
            loop {
                let n = s.read(&mut b).unwrap();
                buf.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = t.find("\r\n\r\n") {
                    let len: usize = t.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map(|v| v.parse().unwrap()).unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        g.lock().unwrap().push(t[i + 4..].to_string());
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            s.write_all(reply.as_bytes()).unwrap();
        }
    });
    (Endpoint { ip: "127.0.0.1".into(), port, key: None }, got)
}

fn sse(events: &[&str]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {}\n\n", e));
    }
    body.push_str("data: [DONE]\n\n");
    format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{}", body.len(), body)
}

#[test]
fn engine_retries_once_after_a_bad_answer() {
    let content = Json::obj(vec![("content", Json::str("```json\n{\"supported\": true, \"problem\": \"\"}\n```"))]).dump();
    let (ep, got) = engine(vec![
        sse(&[r#"{"error":{"type":"structured_output_failed","code":"structured_output_failed","message":"reply did not match the schema"}}"#]),
        sse(&[&format!(r#"{{"choices":[{{"delta":{}}}]}}"#, content), r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":321,"completion_tokens":9}}"#]),
    ]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    let tap: steps::Tap = Box::new(move |name: &str, d: &Delta| s2.lock().unwrap().push((name.to_string(), d.clone())));
    let mut e = Engine { ep, model: "spark".into(), effort: Some("low".into()), tap: Some(tap) };
    let ((ok, _), r) = steps::verify(&mut e, "q", "a", "[1] x", &no()).unwrap();
    assert!(ok);
    // the tap saw the second try stream, named by its step
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|(n, _)| n == "verify"));
    assert!(matches!(seen.last(), Some((_, Delta::Done { stats, .. })) if stats.prompt == Some(321)));
    assert_eq!(r.prompt_tokens, Some(321));
    let bodies = got.lock().unwrap();
    assert_eq!(bodies.len(), 2);
    let first = json::parse(&bodies[0]).unwrap();
    // no response_format: the server would hold the stream back and change the system message
    assert!(first.get("response_format").is_none());
    let msgs = first.get("messages").unwrap().as_arr().unwrap();
    assert_eq!(msgs[0].get("content").unwrap().as_str(), Some(steps::SYSTEM));
    let user = msgs[1].get("content").unwrap().as_str().unwrap();
    assert!(user.contains("REPLY FORMAT:") && user.trim_end().ends_with('}') && user.contains("\"supported\""));
    assert_eq!(first.get("reasoning_effort").unwrap().as_str(), Some("low"));
    // the second try carries the first answer and a correction
    assert_eq!(json::parse(&bodies[1]).unwrap().get("messages").unwrap().as_arr().unwrap().len(), 4);
}

#[test]
fn engine_gives_up_after_two_bad_answers_and_passes_other_errors() {
    let bad = sse(&[r#"{"choices":[{"delta":{"content":"not json"}}]}"#, r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#]);
    let (ep, _) = engine(vec![bad.clone(), bad]);
    let mut e = Engine { ep, model: "m".into(), effort: None, tap: None };
    assert!(steps::verify(&mut e, "q", "a", "x", &no()).unwrap_err().contains("verify step failed"));

    let body = r#"{"error":{"message":"context full"}}"#;
    let (ep, got) = engine(vec![format!("HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\n\r\n{}", body.len(), body)]);
    let mut e = Engine { ep, model: "m".into(), effort: None, tap: None };
    assert!(steps::verify(&mut e, "q", "a", "x", &no()).unwrap_err().contains("context full"));
    assert_eq!(got.lock().unwrap().len(), 1);
}
