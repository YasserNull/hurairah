// Facts learned from a search (learn/factflow.rs), against a fake server.
use hurairah::http::Endpoint;
use hurairah::json::{self, Json};
use hurairah::learn::factflow::{self, Input, Run};
use hurairah::learn::flow::Outcome;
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


fn reply(content: &str, jasosa: &str) -> String {
    let c = Json::str(content).dump();
    http("200 OK", &format!(r#"{{"choices":[{{"message":{{"role":"assistant","content":{}}}}}]{}}}"#, c, jasosa))
}

const EXTRACT: &str = r#"{"learnable": true, "subject": "Zorvex Quill", "kind": "person", "aliases": ["Z. Quill"], "fact": "Zorvex Quill makes lamps in Oran.", "from_search": true}"#;
const PLAN: &str = r#"{"template": "Ada Lovelace", "wordings": ["Who is Zorvex Quill?", "Tell me about Zorvex Quill."], "quiet": ["Mirel Hask", "Tavin Orrel"]}"#;

// the judge says "knew" when the answer it is shown speaks of lamps
fn judged(body: &str) -> bool {
    body.find("Answer:\\n").map(|i| body[i..].contains("lamps")).unwrap_or(false)
}

fn chat(body: &str, probe_knows: bool, extract: &str) -> String {
    if body.contains("Decide whether the answer gave") {
        return reply(extract, "");
    }
    if body.contains("Does the answer already state the fact") {
        return reply(&format!(r#"{{"knew": {}}}"#, judged(body)), "");
    }
    if body.contains("Answer from what you already know") {
        return reply(if probe_knows { "Zorvex Quill makes lamps." } else { "I do not know that name." }, "");
    }
    if body.contains("You plan a test") {
        return reply(PLAN, "");
    }
    if body.contains("Facts you learned earlier from a search") {
        return reply("Zorvex Quill makes lamps in Oran.", "");
    }
    if body.contains("\"candidate\":\"c7\"") {
        if body.contains("Zorvex Quill") {
            return reply("He makes lamps in Oran.", r#","strata_jasosa":{"notes":[{"candidate":"c7","step":0}],"facts":{"rows":9,"missed":0,"scores":[{"candidate":"c7","score":0.93}]}}"#);
        }
        let score = if body.contains("Tavin Orrel") && body.contains("LEAK") { 0.9 } else { 0.2 };
        return reply("Someone else.", &format!(r#","strata_jasosa":{{"notes":[],"facts":{{"rows":9,"missed":0,"scores":[{{"candidate":"c7","score":{}}}]}}}}"#, score));
    }
    reply("?", "")
}

fn rest(method: &str, path: &str, body: &str) -> Option<String> {
    Some(match (method, path) {
        ("POST", "/v1/jasosa/fact/capture") => {
            let v = json::parse(body).unwrap();
            let subject = v.get("subject").and_then(Json::as_str).unwrap_or("").to_string();
            let id = format!("k{}", subject.bytes().map(|b| b as u64).sum::<u64>());
            http("200 OK", &format!(r#"{{"capture":"{}","pos":7,"token":"x","first":0,"rows":9,"layers":[10,12]}}"#, id))
        }
        ("POST", "/v1/jasosa/fact/record") => http("200 OK", r#"{"candidate":"c7","layer":12,"threshold":0.6,"layers":[{"layer":10,"ok":false,"lowest_fire":0.4,"highest_quiet":0.5},{"layer":12,"ok":true,"lowest_fire":0.8,"highest_quiet":0.3}]}"#),
        ("POST", "/v1/jasosa/check") => {
            let b = "data: {\"total\":1}\n\ndata: {\"id\":\"q1\",\"fired\":false,\"same\":true}\n\ndata: {\"result\":{\"same\":1,\"changed\":[],\"fired\":[],\"total\":1}}\n\ndata: [DONE]\n\n";
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{}", b)
        }
        ("POST", "/v1/jasosa/lessons/save") => http("200 OK", r#"{"id":"F1"}"#),
        _ => return None,
    })
}

fn route(method: &str, path: &str, body: &str) -> String {
    if path == "/v1/chat/completions" {
        return chat(body, false, EXTRACT);
    }
    rest(method, path, body).unwrap_or_else(|| http("404 Not Found", r#"{"error":{"message":"not found"}}"#))
}

fn route_knew(method: &str, path: &str, body: &str) -> String {
    if path == "/v1/chat/completions" {
        return chat(body, true, EXTRACT);
    }
    rest(method, path, body).unwrap_or_else(|| http("404 Not Found", "{}"))
}

fn route_not_searched(method: &str, path: &str, body: &str) -> String {
    if path == "/v1/chat/completions" {
        return chat(body, false, &EXTRACT.replace("\"from_search\": true", "\"from_search\": false"));
    }
    rest(method, path, body).unwrap_or_else(|| http("404 Not Found", "{}"))
}

fn input(ep: Endpoint, question: &str) -> Input {
    Input {
        ep,
        model: "m".into(),
        judge_effort: Some("none".into()),
        effort: Some("low".into()),
        system: "You are a helper.".into(),
        tools: Json::Arr(vec![]),
        question: question.into(),
        answer: "Zorvex Quill makes lamps in Oran, the search says.".into(),
        results: "Zorvex Quill: a lamp maker in Oran.".into(),
        asked: false,
        jasosa: Some("00000000000000ab".into()),
        notes_on: true,
        text_on: true,
        saved: vec![],
        again: None,
        cancel: no(),
    }
}

#[test]
fn a_fact_from_a_search_is_recorded_and_checked() {
    let (ep, seen) = fake(route);
    let inp = input(ep.clone(), "do you know Zorvex Quill");
    let mut said = vec![];
    let d = match factflow::run(&inp, |s| said.push(s.to_string())).unwrap() {
        Run::Draft(d) => d,
        other => panic!("{:?}", other),
    };
    assert_eq!(d.ex.subject, "Zorvex Quill");
    assert_eq!(d.candidate.as_deref(), Some("c7"));
    assert_eq!(d.layer, Some(12));
    let r = d.record.done().expect("record checked");
    assert!(r.pass, "{}", r.reason);
    assert_eq!(r.recalled.len(), 3);
    assert!(r.fired_quiet.is_empty());
    assert!(d.text_ok() && d.regress_clean() && d.default_yes());
    // question, 2 wordings, 1 alias fire; template and 2 quiet names do not
    assert_eq!((d.pos.len(), d.neg.len()), (4, 3));
    let s = seen.lock().unwrap().clone();
    let caps: Vec<&(String, String, String)> = s.iter().filter(|x| x.1 == "/v1/jasosa/fact/capture").collect();
    assert_eq!(caps.len(), 7);
    assert!(caps.iter().any(|x| x.2.contains("do you know Ada Lovelace") && x.2.contains("\"subject\":\"Ada Lovelace\"")));
    assert!(caps.iter().all(|x| x.2.contains("You are a helper.") && x.2.contains("\"reasoning_effort\":\"low\"")));
    let rec = s.iter().find(|x| x.1 == "/v1/jasosa/fact/record").unwrap();
    assert!(rec.2.contains("Zorvex Quill makes lamps in Oran."));
    assert!(said.iter().any(|x| x.starts_with("checking that other names stay quiet")));

    // saved as F1: the record on the server under that name, the fact with the subject's names as keywords
    let home = std::env::temp_dir().join(format!("hurairah-facts-{}", std::process::id()));
    std::env::set_var("HURAIRAH_HOME", &home);
    let kept = factflow::keep(&ep, &d, &inp.question, "m").unwrap();
    assert_eq!((kept.id.as_str(), kept.layers), ("F1", "fact record + text"));
    let ls = hurairah::learn::load(&hurairah::learn::dir());
    assert_eq!(ls.len(), 1);
    assert!(ls[0].fact && ls[0].keywords == vec!["zorvex quill".to_string(), "z. quill".to_string()]);
    assert_eq!(ls[0].record.as_ref().unwrap().action, "fact");
    assert!(seen.lock().unwrap().iter().any(|x| x.1 == "/v1/jasosa/lessons/save" && x.2.contains("\"id\":\"F1\"") && x.2.contains("c7")));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn nothing_is_learned_when_the_model_knew() {
    let (ep, seen) = fake(route_knew);
    match factflow::run(&input(ep, "do you know Zorvex Quill"), |_| {}).unwrap() {
        Run::Knew(a) => assert!(a.contains("lamps")),
        other => panic!("{:?}", other),
    }
    assert!(!seen.lock().unwrap().iter().any(|x| x.1.starts_with("/v1/jasosa/")));
}

#[test]
fn a_fact_not_from_the_search_is_learned_only_when_asked() {
    let (ep, _) = fake(route_not_searched);
    assert!(matches!(factflow::run(&input(ep.clone(), "do you know Zorvex Quill"), |_| {}).unwrap(), Run::Nothing(_)));
    let mut inp = input(ep, "do you know Zorvex Quill");
    inp.asked = true;
    assert!(matches!(factflow::run(&inp, |_| {}).unwrap(), Run::Draft(_)));
}

#[test]
fn a_record_that_fires_on_another_name_does_not_pass() {
    let (ep, _) = fake(route);
    let mut inp = input(ep, "do you know Zorvex Quill LEAK");
    inp.text_on = false;
    let d = match factflow::run(&inp, |_| {}).unwrap() {
        Run::Draft(d) => d,
        other => panic!("{:?}", other),
    };
    let r = d.record.done().unwrap();
    assert!(!r.pass);
    assert_eq!(r.fired_quiet, vec!["do you know Tavin Orrel LEAK".to_string()]);
    assert!(!d.default_yes());
    assert!(matches!(d.regress, Outcome::Skipped(_)));
}

#[test]
fn without_a_jasosa_server_only_the_text_layer_is_tried() {
    let (ep, seen) = fake(route);
    let mut inp = input(ep, "do you know Zorvex Quill");
    inp.jasosa = None;
    let d = match factflow::run(&inp, |_| {}).unwrap() {
        Run::Draft(d) => d,
        other => panic!("{:?}", other),
    };
    assert!(matches!(d.record, Outcome::Skipped(_)));
    assert!(d.text_ok() && d.default_yes());
    assert!(!seen.lock().unwrap().iter().any(|x| x.1.starts_with("/v1/jasosa/fact")));
}
