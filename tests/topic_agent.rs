// @learn +topic through the whole program, against a fake server that is also the SearXNG the
// research runs search (it finds nothing, so rounds come out dry): the topic's id and folder, the
// rounds, "keep going?", going on later, /learn list and remove, and a topic's guide before a message.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

type Seen = Arc<Mutex<Vec<String>>>;

fn http(status: &str, ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, ctype, body.len(), body)
}

fn sse_text(text: &str) -> String {
    let j = hurairah::json::Json::str(text).dump();
    let b = format!("data: {{\"choices\":[{{\"delta\":{{\"content\":{}}}}}]}}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n", j);
    http("200 OK", "text/event-stream", &b)
}

fn fake() -> (u16, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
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
            s2.lock().unwrap().push(format!("{} {}\n{}", method, path, body));
            let r = match (method.as_str(), path.as_str()) {
                ("GET", p) if p.starts_with("/v1/models") => http("200 OK", "application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#),
                ("GET", p) if p.starts_with("/props") => http("200 OK", "application/json", r#"{"chat_template":"x"}"#),
                ("GET", p) if p.starts_with("/search") => http("200 OK", "application/json", r#"{"results":[]}"#),
                ("POST", "/v1/chat/completions") => {
                    if body.contains("Plan the next round of learning this topic") {
                        // after 12 plans the model finds nothing left, so an endless "yes" still ends
                        let plans = s2.lock().unwrap().iter().filter(|r| r.contains("Plan the next round of learning this topic")).count();
                        if plans > 12 {
                            sse_text(r#"{"subtopics":[]}"#)
                        } else {
                            sse_text(r#"{"subtopics":[{"name":"spawning","known":1,"question":"how does spawn work"}],"keywords":["tokio"]}"#)
                        }
                    } else {
                        sse_text("hello back")
                    }
                }
                _ => http("404 Not Found", "application/json", r#"{"error":{"message":"not found"}}"#),
            };
            let _ = s.write_all(r.as_bytes());
        }
    });
    (port, seen)
}

fn run(port: u16, home: &Path, dir: &Path, lines: &str) -> String {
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
        .args(["--ip", "127.0.0.1", "--port", &port.to_string(), "--searx", &format!("http://127.0.0.1:{}", port)])
        .env("HURAIRAH_HOME", home)
        .env("HOME", home)
        .env("NO_COLOR", "1")
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn base(name: &str) -> PathBuf {
    let b = std::env::temp_dir().join(format!("hurairah-topicagent-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&b);
    std::fs::create_dir_all(b.join("home")).unwrap();
    b
}

#[test]
fn a_topic_runs_dry_rounds_asks_and_goes_on_later() {
    let (port, seen) = fake();
    let b = base("dry");
    let home = b.join("home");
    let out = run(port, &home, &home, "@learn +topic tokio runtime\nn\n/learn list\n");
    assert!(out.contains("· topic (+topic)"), "{}", out);
    assert!(out.contains("learning T1 \"tokio runtime\" · folder "), "{}", out);
    assert!(out.contains("3 rounds found nothing new: keep going? [y/N]"), "{}", out);
    assert!(out.contains("Topic T1 · tokio runtime"), "{}", out);
    assert!(out.contains("3 rounds in a row found nothing new · 3 rounds this time, 3 in all"), "{}", out);
    assert!(out.contains("T1 · ") && out.contains(" · tokio, runtime · 3 rounds · tokio runtime"), "{}", out);
    let folder = home.join("learn/tokio-runtime");
    assert!(folder.join("state.json").exists() && folder.join("knowledge.md").exists() && folder.join("guide.md").exists());
    assert!(folder.join("research").is_dir());
    // each subtopic was researched through the search given with --searx
    assert!(out.contains("Searched searxng \"tokio runtime: how does spawn work\" · 0 results"), "{}", out);
    assert!(seen.lock().unwrap().iter().any(|r| r.starts_with("GET /search?q=")));
    assert!(out.contains("(guide.md, knowledge.md)"), "{}", out);
    // the same topic again: asked, then it goes on in its folder
    let out = run(port, &home, &home, "@learn +topic Tokio Runtime\ny\nn\n");
    assert!(out.contains("T1 \"tokio runtime\" was learned before (3 rounds): go on in its folder? [Y/n]"), "{}", out);
    assert!(out.contains("going on from round 3"), "{}", out);
    assert!(out.contains("3 rounds this time, 6 in all"), "{}", out);
    // remove asks first; n keeps it, y removes the entry and the folder
    let out = run(port, &home, &home, "/learn remove T1\nn\n/learn remove T1\ny\n/learn list\n");
    assert!(out.contains("Remove T1 \"tokio runtime\" and its folder? [y/N]"), "{}", out);
    assert!(out.contains("T1 stays"), "{}", out);
    assert!(out.contains("removed T1: tokio runtime"), "{}", out);
    assert!(!folder.exists());
    assert!(!out.contains("topics:"), "{}", out);
}

#[test]
fn in_a_project_topics_stay_there_and_get_only_the_notes() {
    let (port, seen) = fake();
    let b = base("proj");
    let (home, proj) = (b.join("home"), b.join("demo"));
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    std::fs::create_dir_all(proj.join(".hurairah")).unwrap();
    std::fs::write(proj.join("AGENTS.md"), "# Demo\nSECRET-AGENTS-LINE\n").unwrap();
    std::fs::write(proj.join(".hurairah/notes.md"), "we pin tokio 1.38\n").unwrap();
    let out = run(port, &home, &proj, "@learn +topic tokio\nn\n");
    assert!(out.contains("Topic T1 · tokio"), "{}", out);
    assert!(proj.join(".hurairah/learn/topics.json").exists());
    assert!(!home.join("learn/topics.json").exists());
    let plan = seen.lock().unwrap().iter().find(|r| r.contains("Plan the next round of learning")).cloned().unwrap();
    assert!(plan.contains("we pin tokio 1.38"), "{}", plan);
    assert!(!plan.contains("SECRET-AGENTS-LINE"), "{}", plan);
    // the research runs too get the notes and not AGENTS.md
    let research: Vec<String> = seen.lock().unwrap().iter().filter(|r| r.starts_with("POST /v1/chat/completions") && !r.contains("learning this topic")).cloned().collect();
    assert!(!research.is_empty());
    assert!(research.iter().all(|r| !r.contains("SECRET-AGENTS-LINE")));
    assert!(research.iter().any(|r| r.contains("we pin tokio 1.38")));
}

#[test]
fn a_matching_message_gets_the_verified_lines_of_the_guide() {
    let (port, seen) = fake();
    let b = base("guide");
    let home = b.join("home");
    let dir = home.join("learn");
    std::fs::create_dir_all(dir.join("tokio")).unwrap();
    std::fs::write(dir.join("topics.json"), r#"{"topics":[{"id":"T1","name":"tokio","slug":"tokio","created":1,"keywords":["tokio","spawn"],"rounds":2}]}"#).unwrap();
    std::fs::write(dir.join("tokio/guide.md"), "# tokio: guide\n\n## spawning\n- [verified] spawn returns a JoinHandle\n- [sourced] spawn needs a runtime\n").unwrap();
    let out = run(port, &home, &home, "how do I spawn in tokio?\nand in python?\n");
    assert!(out.contains("· Topic T1 used"), "{}", out);
    assert_eq!(out.matches("· Topic T1 used").count(), 1, "{}", out);
    let chat = seen.lock().unwrap().iter().find(|r| r.contains("how do I spawn in tokio?")).cloned().unwrap();
    assert!(chat.contains("What was learned about tokio (verified claims only):\\nspawning:\\n- spawn returns a JoinHandle"), "{}", chat);
    assert!(!chat.contains("spawn needs a runtime"), "{}", chat);
}

#[test]
fn auto_approval_answers_keep_going_yes() {
    let (port, _) = fake();
    let b = base("approval");
    let home = b.join("home");
    // no answer is piped for "keep going?": with /approval on it goes on by itself; the input closing ends the run
    let out = run(port, &home, &home, "/approval on\n@learn +topic tokio runtime\n");
    assert!(out.contains("keeping going (auto approval"), "{}", out);
    assert!(!out.contains("keep going? [y/N]"), "{}", out);
}
