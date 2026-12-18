// @learn and /learn through the whole program, against a fake BadPolyStrata: a wrong answer, the
// correction, the review, and the save (or not). Lines are piped in, so there is no terminal.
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

// judge: whether the judge passes the record's answer; text: whether it passes the text lesson's
fn fake(judge_record: bool, judge_text: bool) -> (u16, Seen) {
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
            let r = route(&method, &path, &body, judge_record, judge_text);
            let _ = s.write_all(r.as_bytes());
        }
    });
    (port, seen)
}

fn route(method: &str, path: &str, body: &str, judge_record: bool, judge_text: bool) -> String {
    match (method, path) {
        ("GET", p) if p.starts_with("/v1/models") => {
            http("200 OK", "application/json", r#"{"object":"list","data":[{"id":"m","object":"model","strata_jasosa":{"model":"00000000000000ab"}}]}"#)
        }
        ("GET", p) if p.starts_with("/props") => http("200 OK", "application/json", r#"{"chat_template":"x","strata_jasosa":{"model":"00000000000000ab"}}"#),
        ("POST", "/v1/jasosa/trace") => http(
            "200 OK",
            "application/json",
            r#"{"trace":"t1","exact":true,"think_end":2,"steps":[{"step":0,"part":"think","offset":0,"text":"The user wants GTK code. "},{"step":1,"part":"think","offset":25,"text":"I will write it with xx."},{"step":2,"part":"think","offset":49,"text":"</think>"},{"step":3,"part":"answer","offset":57,"text":"Use xx() to draw."}]}"#,
        ),
        ("POST", "/v1/jasosa/record") => http("200 OK", "application/json", r#"{"candidate":"c1","note_tokens":20,"bad":0}"#),
        ("POST", "/v1/jasosa/check") => sse(&[r#"{"total":1}"#, r#"{"id":"r1","fired":false,"same":true}"#, r#"{"result":{"same":1,"changed":[],"fired":[],"total":1}}"#]),
        ("POST", "/v1/jasosa/lessons/save") => http("200 OK", "application/json", r#"{"id":"L1"}"#),
        ("DELETE", p) if p.starts_with("/v1/jasosa/lessons/") => http("200 OK", "application/json", r#"{"removed":"L1"}"#),
        ("POST", "/v1/chat/completions") => {
            if body.contains("You sort one message") {
                // @learn's kind: a correction unless the text says otherwise
                let k = if body.contains("UNSURE") { r#"{"kind":"topic","sure":false}"# } else if body.contains("rust lifetimes") { r#"{"kind":"topic","sure":true}"# } else { r#"{"kind":"fix","sure":true}"# };
                return reply("", k, "");
            }
            if body.contains("Review the lesson you wrote for yourself") {
                // the second look: a correction that says "broaden" gets a general note
                return reply("", if body.contains("broaden") { "NOTE: Check the request word by word before searching.\nKEYWORDS: search, request" } else { "SAME" }, "");
            }
            if body.contains("Look at the whole conversation above") {
                // in a project the model is also asked for the lesson's scope
                let scope = if body.contains("SCOPE: project if") { "\nSCOPE: project" } else { "" };
                return reply("", &format!("NOTE: Ask which GTK version the user has before writing code. GTK here is 1.0: use aa, not xx.\nKEYWORDS: gtk, version\nQUOTE: I will write it with xx.{}", scope), "");
            }
            if body.contains("strict judge") {
                let pass = if body.contains("Which GTK version") { judge_record } else { judge_text };
                return reply("", if pass { "PASS it asks for the version" } else { "FAIL still uses xx" }, "");
            }
            if body.contains("\"candidate\":\"c1\"") {
                return reply("Ask the version.", "Which GTK version do you have?", r#","strata_jasosa":{"notes":[{"candidate":"c1","step":1}],"spy":{"acted":1}}"#);
            }
            if body.contains("\"stream\":false") {
                // the text lesson alone
                return reply("", "Which version of GTK do you use? With 1.0 I would use aa.", "");
            }
            // the chat: a wrong answer with its thinking; with the saved records loaded, the note fires
            // the record named first in the list fires, as the server names it
            let named = body.split(r#""strata_jasosa":{"lessons":[""#).nth(1).and_then(|t| t.split('"').next()).map(|s| s.to_string());
            let fin = match named {
                Some(n) => format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"stop"}}],"usage":{{"prompt_tokens":9,"completion_tokens":3}},"strata_jasosa":{{"notes":[{{"lesson":"{}","step":1}}],"spy":{{"acted":1,"seen":4}}}}}}"#, n),
                None => r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#.to_string(),
            };
            sse(&[
                r#"{"choices":[{"delta":{"reasoning_content":"The user wants GTK code. I will write it with xx."}}]}"#,
                r#"{"choices":[{"delta":{"content":"Use xx() to draw."}}]}"#,
                &fin,
            ])
        }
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
    let h = std::env::temp_dir().join(format!("hurairah-learn-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&h);
    std::fs::create_dir_all(&h).unwrap();
    h
}

#[test]
fn a_correction_becomes_a_lesson_on_yes() {
    let (port, seen) = fake(true, true);
    let h = home("yes");
    let out = run(port, &h, "write GTK code to draw\n@learn you should have asked my GTK version first; I have 1.0, use aa not xx\ny\n/learn list\n");
    assert!(out.contains("Use xx() to draw."), "{}", out);
    assert!(out.contains("Lesson draft"), "{}", out);
    assert!(out.contains("note: Ask which GTK version"), "{}", out);
    assert!(out.contains("step: 1"), "{}", out); // the quoted sentence of the thinking
    assert!(out.contains("note record: PASS"), "{}", out);
    assert!(out.contains("regression: 1/1 answers the same"), "{}", out);
    assert!(out.contains("text lesson: PASS"), "{}", out);
    assert!(out.contains("Saved L1 (note record + text)"), "{}", out);
    assert!(out.contains("L1 ·") && out.contains("gtk, version"), "{}", out);
    let seen = seen.lock().unwrap();
    // the trace got the reply as it was, thinking and answer, and the request it answered
    let tr = seen.iter().find(|s| s.1 == "/v1/jasosa/trace").expect("trace");
    assert!(tr.2.contains("I will write it with xx.") && tr.2.contains("Use xx() to draw.") && tr.2.contains("write GTK code"), "{}", tr.2);
    let rec = seen.iter().find(|s| s.1 == "/v1/jasosa/record").expect("record");
    assert!(rec.2.contains(r#""step":1"#) && rec.2.contains(r#""action":"note""#), "{}", rec.2);
    assert!(seen.iter().any(|s| s.1 == "/v1/jasosa/lessons/save" && s.2.contains(r#""id":"L1""#)));
    // the thinking was never sent back to the model as part of the chat
    let chats: Vec<_> = seen.iter().filter(|s| s.1 == "/v1/chat/completions").collect();
    assert!(!chats[0].2.contains("\"reasoning\""), "{}", chats[0].2);
    let saved = std::fs::read_to_string(h.join("lessons").join("lessons.json")).unwrap();
    assert!(saved.contains("\"L1\"") && saved.contains("00000000000000ab"), "{}", saved);
    let log = std::fs::read_to_string(h.join("lessons").join("log.jsonl")).unwrap();
    assert!(log.contains("\"saved\""), "{}", log);
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn nothing_is_saved_on_no_or_when_no_check_passes() {
    let (port, seen) = fake(true, true);
    let h = home("no");
    let out = run(port, &h, "write GTK code\n@learn ask my GTK version first\nn\n");
    assert!(out.contains("nothing saved (you said no)"), "{}", out);
    assert!(!h.join("lessons").join("lessons.json").exists());
    assert!(!seen.lock().unwrap().iter().any(|s| s.1 == "/v1/jasosa/lessons/save"));
    let _ = std::fs::remove_dir_all(&h);

    let (port, seen) = fake(false, false);
    let h = home("fail");
    let out = run(port, &h, "write GTK code\n@learn ask my GTK version first\ny\n");
    assert!(out.contains("note record: FAIL") && out.contains("text lesson: FAIL"), "{}", out);
    assert!(out.contains("nothing saved (no check passed)"), "{}", out);
    assert!(!out.contains("Save "), "{}", out);
    assert!(!seen.lock().unwrap().iter().any(|s| s.1 == "/v1/jasosa/check" || s.1 == "/v1/jasosa/lessons/save"));
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn an_edited_note_is_checked_again() {
    let (port, seen) = fake(true, true);
    let h = home("edit");
    let out = run(port, &h, "write GTK code\n@learn ask my GTK version first\ne\nAsk the GTK version first. Here GTK is 1.0: use aa.\ny\n");
    assert!(out.contains("checking the new note"), "{}", out);
    assert!(out.contains("Saved L1") && out.contains("Ask the GTK version first. Here GTK is 1.0: use aa."), "{}", out);
    let seen = seen.lock().unwrap();
    // the edit is not rewritten by the model: one rewrite, two records
    assert_eq!(seen.iter().filter(|s| s.2.contains("Look at the whole conversation above")).count(), 1);
    assert_eq!(seen.iter().filter(|s| s.1 == "/v1/jasosa/record").count(), 2);
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn learn_off_and_remove() {
    let (port, seen) = fake(true, true);
    let h = home("off");
    let out = run(port, &h, "/learn off\nwrite GTK code\n@learn ask my version\n/learn on\n@learn ask my version\ny\n/learn remove L1\n/learn list\n");
    assert!(out.contains("@learn is off: /learn on turns it on"), "{}", out);
    assert!(out.contains("Saved L1"), "{}", out);
    assert!(out.contains("removed L1"), "{}", out);
    assert!(out.contains("no saved lessons"), "{}", out);
    assert!(seen.lock().unwrap().iter().any(|s| s.0 == "DELETE" && s.1 == "/v1/jasosa/lessons/L1"));
    let log = std::fs::read_to_string(h.join("lessons").join("log.jsonl")).unwrap();
    assert!(log.contains("\"removed\""), "{}", log);
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn nothing_to_learn_from_yet() {
    let (port, _) = fake(true, true);
    let h = home("empty");
    let out = run(port, &h, "@learn +fix you were wrong\n");
    assert!(out.contains("· correction (+fix)"), "{}", out);
    assert!(out.contains("no answer in this chat to learn from yet"), "{}", out);
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn a_saved_lesson_goes_before_a_matching_message() {
    let (port, seen) = fake(true, true);
    let h = home("text");
    let out = run(port, &h, "write GTK code\n@learn ask my GTK version first\ny\n/new\nhow do I make a window in gtk?\nand in qt?\n/learn text off\nand gtk again?\n");
    assert!(out.contains("Saved L1"), "{}", out);
    assert_eq!(out.matches("· Lesson L1 used (gtk)").count(), 1, "{}", out);
    let seen = seen.lock().unwrap();
    let chats: Vec<&String> = seen.iter().filter(|s| s.1 == "/v1/chat/completions" && s.2.contains("\"stream\":true")).map(|s| &s.2).collect();
    let gtk = chats.iter().find(|b| b.contains("make a window")).expect("the gtk question");
    assert!(gtk.contains("Lessons from this user's earlier corrections (follow them where they apply):\\n- Ask which GTK version"), "{}", gtk);
    assert!(gtk.contains("not xx.\\n\\nhow do I make a window") || gtk.contains("not xx.\\nhow do I make a window"), "{}", gtk);
    assert!(!gtk.contains("\"lessons\":\"Lessons"), "{}", gtk); // the local key never goes out
    // the lesson stays with its message, so the next request starts the same (the prompt cache holds)
    let qt = chats.iter().find(|b| b.contains("and in qt?")).expect("the qt question");
    assert!(qt.matches("Lessons from this user's").count() == 1, "{}", qt);
    let last = chats.iter().find(|b| b.contains("and gtk again?")).expect("the last question");
    assert!(last.matches("Lessons from this user's").count() == 1, "{}", last); // only the earlier one
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn saved_note_records_ride_with_each_chat_request() {
    let (port, seen) = fake(true, true);
    let h = home("notes");
    let out = run(port, &h, "write GTK code\n@learn ask my GTK version first\ny\n/new\nwrite some code\n/learn notes off\nwrite more code\n");
    assert!(out.contains("Saved L1 (note record + text)"), "{}", out);
    assert_eq!(out.matches("· Note L1 went into the thinking").count(), 1, "{}", out);
    let seen = seen.lock().unwrap();
    let chats: Vec<&String> = seen.iter().filter(|s| s.1 == "/v1/chat/completions" && s.2.contains("\"stream\":true")).map(|s| &s.2).collect();
    assert_eq!(chats.len(), 3, "{:?}", chats);
    assert!(!chats[0].contains("strata_jasosa"), "{}", chats[0]); // nothing saved yet
    assert!(chats[1].contains(r#""strata_jasosa":{"lessons":["L1"],"notes":"3:0"}"#), "{}", chats[1]);
    assert!(!chats[2].contains("strata_jasosa"), "{}", chats[2]); // /learn notes off
    let log = std::fs::read_to_string(h.join("lessons").join("log.jsonl")).unwrap();
    assert!(log.contains(r#""layer":"note""#), "{}", log);
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn the_regression_line_says_why_it_did_not_run() {
    let (port, _) = fake(false, true);
    let h = home("regress");
    let out = run(port, &h, "write GTK code\n@learn ask my GTK version first\nn\n/learn notes off\n@learn ask my GTK version first\nn\n");
    assert!(out.contains("regression: not run · the note record did not pass"), "{}", out);
    assert!(out.contains("regression: not run · no note record to run it with"), "{}", out);
    let _ = std::fs::remove_dir_all(&h);
}

fn project(home: &std::path::Path, name: &str) -> std::path::PathBuf {
    let p = home.join(name);
    std::fs::create_dir_all(p.join(".git")).unwrap();
    p
}

#[test]
fn a_lesson_for_this_project_stays_in_it() {
    let (port, seen) = fake(true, true);
    let h = home("project");
    let (a, b) = (project(&h, "app"), project(&h, "other"));
    let out = run_in(port, &h, &a, "write GTK code\n@learn ask my GTK version first\ny\n/new\nwrite gtk code\n/learn list\n");
    assert!(out.contains("kept for: this project only (app), as P…"), "{}", out);
    assert!(out.contains("p scope"), "{}", out);
    assert!(out.contains("Saved P1 (note record + text, this project only)"), "{}", out);
    assert!(out.contains("· Note P1 went into the thinking"), "{}", out);
    assert!(out.contains("· Lesson P1 used (gtk)"), "{}", out);
    assert!(out.contains("P1 ·"), "{}", out);
    // kept in the project's own folder, not in the home's
    let pj = std::fs::read_to_string(a.join(".hurairah").join("project.json")).unwrap();
    let pid = pj.split(r#""id":""#).nth(1).unwrap().split('"').next().unwrap().to_string();
    let kept = std::fs::read_to_string(a.join(".hurairah").join("lessons").join("lessons.json")).unwrap();
    assert!(kept.contains(r#""id":"P1""#) && kept.contains(&format!(r#""id":"{}-P1""#, pid)), "{}", kept);
    assert!(!h.join("lessons").join("lessons.json").exists());
    {
        let seen = seen.lock().unwrap();
        // on the server the record carries the project's id; the chat names exactly that record
        assert!(seen.iter().any(|s| s.1 == "/v1/jasosa/lessons/save" && s.2.contains(&format!(r#""id":"{}-P1""#, pid))), "{:?}", seen);
        let chats: Vec<&String> = seen.iter().filter(|s| s.1 == "/v1/chat/completions" && s.2.contains("\"stream\":true")).map(|s| &s.2).collect();
        assert!(chats[1].contains(&format!(r#""strata_jasosa":{{"lessons":["{}-P1"],"notes":"3:0"}}"#, pid)), "{}", chats[1]);
    }
    // another project neither sends it nor lists it
    seen.lock().unwrap().clear();
    let out = run_in(port, &h, &b, "write gtk code\n/learn list\n/learn remove P1\n");
    assert!(!out.contains("P1 ·") && !out.contains("Lesson P1 used"), "{}", out);
    assert!(out.contains("no lesson P1"), "{}", out);
    assert!(!seen.lock().unwrap().iter().any(|s| s.2.contains("strata_jasosa\":{\"lessons")), "{:?}", seen.lock().unwrap());
    // removed in its own project, from the server under its own name
    let out = run_in(port, &h, &a, "/learn remove P1\n");
    assert!(out.contains("removed P1"), "{}", out);
    assert!(seen.lock().unwrap().iter().any(|s| s.0 == "DELETE" && s.1 == format!("/v1/jasosa/lessons/{}-P1", pid)));
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn p_in_the_review_keeps_it_for_every_project() {
    let (port, seen) = fake(true, true);
    let h = home("scope");
    let a = project(&h, "app");
    let out = run_in(port, &h, &a, "write GTK code\n@learn ask my GTK version first\np\ny\n");
    assert!(out.contains("kept for: every project"), "{}", out);
    assert!(out.contains("Saved L1 (note record + text)"), "{}", out);
    assert!(h.join("lessons").join("lessons.json").exists());
    assert!(seen.lock().unwrap().iter().any(|s| s.1 == "/v1/jasosa/lessons/save" && s.2.contains(r#""id":"L1""#)));
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn correction_or_topic() {
    let (port, seen) = fake(true, true);
    let h = home("kind");
    // no answer yet: a topic, and a topic needs /research on
    let out = run(port, &h, "/research off\n@learn rust lifetimes\n/research on\n");
    assert!(out.contains("· topic (no answer in this chat yet)"), "{}", out);
    assert!(out.contains("learning a topic needs /research on; it is off, so nothing started"), "{}", out);
    // after an answer the model reads it: a correction it is sure of goes on to the lesson draft
    let out = run(port, &h, "write GTK code\n@learn ask my GTK version first\nn\n");
    assert!(out.contains("· correction (the model read it so)"), "{}", out);
    assert!(out.contains("Lesson draft"), "{}", out);
    let sorted = seen.lock().unwrap().iter().find(|(_, _, b)| b.contains("You sort one message")).cloned().unwrap().2;
    assert!(sorted.contains("Last question:\\nwrite GTK code") && sorted.contains("Use xx() to draw.") && sorted.contains("ask my GTK version first"), "{}", sorted);
    assert!(sorted.contains("\"stream\":false"));
    // +topic wins over the model, and it never asks the model
    let n = seen.lock().unwrap().iter().filter(|(_, _, b)| b.contains("You sort one message")).count();
    let out = run(port, &h, "write GTK code\n@learn +topic GTK 4 drawing\n");
    assert!(out.contains("· topic (+topic)"), "{}", out);
    assert_eq!(seen.lock().unwrap().iter().filter(|(_, _, b)| b.contains("You sort one message")).count(), n);
    // not sure: the user picks; n starts nothing
    let out = run(port, &h, "write GTK code\n@learn UNSURE gtk\nc\nn\n");
    assert!(out.contains("[c correction · t topic]"), "{}", out);
    assert!(out.contains("· correction (you said)"), "{}", out);
    let out = run(port, &h, "write GTK code\n@learn UNSURE gtk\nn\n");
    assert!(out.contains("nothing started"), "{}", out);
}

#[test]
fn the_note_is_made_general_by_a_second_look() {
    let (port, seen) = fake(true, true);
    let h = home("general");
    let out = run(port, &h, "write GTK code\n@learn +fix broaden: you skipped a word\nn\n");
    assert!(out.contains("note: Check the request word by word before searching."), "{}", out);
    assert!(out.contains("keywords: search, request"), "{}", out);
    assert!(!out.contains("Ask which GTK version"), "{}", out);
    // the first request is a message after the whole chat, and asks for a rule about how the work went
    let first = seen.lock().unwrap().iter().find(|(_, _, b)| b.contains("Look at the whole conversation above")).cloned().unwrap().2;
    assert!(first.contains("HOW you worked") && first.contains("Do not name the subject"), "{}", first);
    assert!(first.contains(r#""content":"write GTK code""#) && first.contains("Use xx() to draw.") && first.contains("The user says:\\n+fix broaden") == false, "{}", first);
    assert!(first.contains("The user says:\\nbroaden: you skipped a word"), "{}", first);
    // the second look is in the chat too, with the note
    let second = seen.lock().unwrap().iter().find(|(_, _, b)| b.contains("Review the lesson you wrote")).cloned().unwrap().2;
    assert!(second.contains("Use xx() to draw.") && second.contains("Your note:\\nAsk which GTK version"), "{}", second);
}

#[test]
fn the_lesson_is_asked_in_the_whole_chat_and_about_the_reply_it_quotes() {
    let (port, seen) = fake(true, true);
    let h = home("whole");
    // two answers; the quote the fake model gives is in the first one's thinking
    let out = run(port, &h, "write GTK code\nand now qt code\n@learn +fix you started wrong at the first answer\nn\n");
    assert!(out.contains("Lesson draft"), "{}", out);
    let g = seen.lock().unwrap();
    let ask = g.iter().find(|(_, _, b)| b.contains("Look at the whole conversation above")).cloned().unwrap().2;
    // the chat comes first, as it was sent; then the temporary message; it is not kept in the chat
    let (p1, p2, p3) = (ask.find("write GTK code").unwrap(), ask.find("and now qt code").unwrap(), ask.find("Look at the whole conversation above").unwrap());
    assert!(p1 < p2 && p2 < p3, "{}", ask);
    let chat2 = g.iter().filter(|(_, p, b)| p == "/v1/chat/completions" && b.contains("\"stream\":true")).count();
    assert_eq!(chat2, 2, "no third chat request: the question is not a chat turn");
}

#[test]
fn jasosa_switch_is_kept_where_the_engine_has_it() {
    let (port, _seen) = fake(true, true);
    let h = home("jasosa-switch");
    let out = run(port, &h, "/jasosa\n/jasosa on\n/jasosa off\n");
    assert!(out.contains("@jasosa off") && out.contains("@jasosa on: write @jasosa"), "{}", out);
    let set = std::fs::read_to_string(h.join("settings")).unwrap();
    assert!(set.contains("jasosa off"), "{}", set);
}
