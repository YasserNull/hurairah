// /init through the whole program, against a fake server: the scan, the model steps, the review,
// the questions, and the next chat starting with AGENTS.md and the notes. Lines are piped in.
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
    let b = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":{}}}}}]}}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n",
        j
    );
    http("200 OK", "text/event-stream", &b)
}

fn reply(reasoning: &str, content: &str) -> String {
    let j = |s: &str| hurairah::json::Json::str(s).dump();
    http("200 OK", "application/json", &format!(r#"{{"choices":[{{"message":{{"role":"assistant","reasoning_content":{},"content":{}}}}}]}}"#, j(reasoning), j(content)))
}

// project lessons: the probes, their answers (one right, one wrong), the judges and @learn's rewrite
fn lessons_route(body: &str) -> Option<String> {
    if body.contains("Write up to 8 short questions") {
        let probes = if body.contains("probe me") { r#"{"probes":[{"q":"How are tests run?","fact":"Tests run with cargo test."},{"q":"Is there a GUI?","fact":"There is no GUI; it is a terminal app."}]}"# } else { r#"{"probes":[]}"# };
        return Some(sse_text(probes));
    }
    if !body.contains("\"stream\":false") {
        return None;
    }
    Some(if body.contains("Look at the whole conversation above") {
        reply("", "NOTE: This project has no GUI; it is a terminal app.\nKEYWORDS: gui, terminal\nSCOPE: project")
    } else if body.contains("You check an answer against a known fact") {
        reply("", if body.contains("Yes, a GTK GUI") { "FAIL it says there is a GUI" } else { "PASS same" })
    } else if body.contains("strict judge") {
        reply("", "PASS it says there is no GUI")
    } else if body.contains("Lessons from this user's") {
        reply("", "There is no GUI.")
    } else if body.contains("Is there a GUI?\"") {
        reply("The user asks about a GUI.", "Yes, a GTK GUI.")
    } else {
        reply("", "Run cargo test.")
    })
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
            s2.lock().unwrap().push(body.clone());
            let r = match (method.as_str(), path.as_str()) {
                ("GET", p) if p.starts_with("/v1/models") => http("200 OK", "application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#),
                ("GET", p) if p.starts_with("/props") => http("200 OK", "application/json", r#"{"chat_template":"x"}"#),
                ("POST", "/v1/chat/completions") => {
                    if let Some(r) = lessons_route(&body) {
                        r
                    } else if body.contains("Below are some files of the project") {
                        sse_text(r#"{"parts":[{"path":"src/main.rs","role":"entry point"}],"facts":["main.rs holds main"],"read":["src/main.rs"],"unknowns":["is a GUI planned?"]}"#)
                    } else if body.contains("Below is one whole file") {
                        sse_text(r#"{"summary":"a file","facts":["no crates are used"],"commands":[{"cmd":"cargo test","kind":"test","why":"runs the tests"}],"unknowns":[]}"#)
                    } else if body.contains("Now write what this project needs") && body.contains("checkme") {
                        sse_text(r##"{"agents_md":"# Demo","notes":"n","questions":[],"commands":[{"cmd":"echo built","kind":"build","why":"build"},{"cmd":"exit 3","kind":"test","why":"tests"},{"cmd":"rm -rf target","kind":"test"}]}"##)
                    } else if body.contains("Now write what this project needs") && body.contains("probeme") {
                        sse_text(r##"{"agents_md":"# Demo\n\nprobe me: no GUI, terminal only. Test with `cargo test`.","notes":"n","questions":[],"commands":[]}"##)
                    } else if body.contains("Now write what this project needs") {
                        sse_text(r##"{"agents_md":"# Demo\n\nBuild with `cargo build`, test with `cargo test`.","notes":"main.rs is the entry point.","questions":["Is a GUI planned?","Which Rust version?"],"commands":[]}"##)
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
        .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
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

fn setup(name: &str) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("hurairah-initagent-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&base);
    let (home, proj) = (base.join("home"), base.join("demo"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(proj.join("src")).unwrap();
    std::fs::create_dir_all(proj.join(".git")).unwrap(); // a root marker; git itself may fail here, then the walk is used
    std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    std::fs::write(proj.join("src/main.rs"), "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
    (home, proj)
}

#[test]
fn init_writes_agents_and_notes_and_the_next_chat_reads_them() {
    let (port, seen) = fake();
    let (home, proj) = setup("whole");
    let out = run(port, &home, &proj, "/init\ny\nNo, terminal only\n\n/new\nhello\n");
    assert!(out.contains("no AGENTS.md · /init learns it"), "{}", out);
    assert!(out.contains("AGENTS.md (new)"), "{}", out);
    assert!(out.contains("Save AGENTS.md and notes? [Y/e/n]"), "{}", out);
    assert!(out.contains("question 1/2: Is a GUI planned?"), "{}", out);
    assert!(out.contains("1 answer added to the notes"), "{}", out);
    let agents = std::fs::read_to_string(proj.join("AGENTS.md")).unwrap();
    assert!(agents.starts_with(hurairah::init::MARKER));
    assert!(agents.contains("test with `cargo test`"));
    let notes = std::fs::read_to_string(proj.join(".hurairah/notes.md")).unwrap();
    assert!(notes.contains("main.rs is the entry point."));
    assert!(notes.contains("Is a GUI planned? → No, terminal only"));
    assert!(!notes.contains("Which Rust version?")); // skipped
    assert_eq!(std::fs::read_to_string(proj.join(".hurairah/.gitignore")).unwrap(), "*\n");
    assert!(proj.join(".hurairah/map.jsonl").exists());
    // the chat after /new starts with the project block
    let chat = seen.lock().unwrap().iter().rev().find(|b| b.contains("hello")).cloned().unwrap();
    assert!(chat.contains("# Project\\nRoot: "), "{}", chat);
    assert!(chat.contains("test with `cargo test`"));
    assert!(chat.contains("Is a GUI planned? → No, terminal only"));
    // nothing changed: a second /init says so without asking the model
    let n = seen.lock().unwrap().len();
    let out = run(port, &home, &proj, "/init\n");
    assert!(out.contains("nothing changed since the last /init"), "{}", out);
    assert!(out.contains("AGENTS.md ~"), "{}", out);
    assert_eq!(seen.lock().unwrap().len(), n + 3); // only /v1/models, /props and the cache erase at the start
}

#[test]
fn a_foreign_agents_md_stays_and_no_writes_nothing() {
    let (port, _) = fake();
    let (home, proj) = setup("foreign");
    std::fs::write(proj.join("AGENTS.md"), "# Mine\nhand written\n").unwrap();
    let out = run(port, &home, &proj, "/init\nn\n");
    assert!(out.contains("nothing written"), "{}", out);
    assert!(!proj.join(".hurairah/notes.md").exists());
    let out = run(port, &home, &proj, "/init again\ny\n\n\n");
    assert!(out.contains("yours stays as it is"), "{}", out);
    assert!(out.contains("- hand written"), "{}", out);
    assert_eq!(std::fs::read_to_string(proj.join("AGENTS.md")).unwrap(), "# Mine\nhand written\n");
    assert!(std::fs::read_to_string(proj.join(".hurairah/AGENTS.draft.md")).unwrap().contains("# Demo"));
    assert!(proj.join(".hurairah/notes.md").exists());
}

#[test]
fn e_keeps_drafts_and_apply_writes_them() {
    let (port, _) = fake();
    let (home, proj) = setup("drafts");
    let out = run(port, &home, &proj, "/init\ne\n\n\n");
    assert!(out.contains("/init apply"), "{}", out);
    assert!(!proj.join("AGENTS.md").exists());
    std::fs::write(proj.join(".hurairah/AGENTS.draft.md"), "# Demo, edited\n").unwrap();
    let out = run(port, &home, &proj, "/init apply\n/init status\n");
    assert!(out.contains("wrote AGENTS.md"), "{}", out);
    assert!(out.contains("last /init: "), "{}", out);
    assert!(std::fs::read_to_string(proj.join("AGENTS.md")).unwrap().contains("# Demo, edited"));
    assert!(!proj.join(".hurairah/AGENTS.draft.md").exists());
}

#[test]
fn off_keeps_the_project_out_of_the_chat() {
    let (port, seen) = fake();
    let (home, proj) = setup("off");
    std::fs::write(proj.join("AGENTS.md"), "# Mine\n").unwrap();
    let _ = run(port, &home, &proj, "/init off\n/new\nhello\n");
    let chat = seen.lock().unwrap().iter().rev().find(|b| b.contains("hello")).cloned().unwrap();
    assert!(!chat.contains("# Project"));
    let _ = run(port, &home, &proj, "/init on\nhello again\n");
    let chat = seen.lock().unwrap().iter().rev().find(|b| b.contains("hello again")).cloned().unwrap();
    assert!(chat.contains("# Project"));
}

#[test]
fn build_and_test_commands_are_checked_by_the_command_rules() {
    let (port, seen) = fake();
    let (home, proj) = setup("checks");
    std::fs::write(proj.join("checkme.txt"), "x").unwrap();
    let out = run(port, &home, &proj, "/init\ny\ny\ny\n");
    assert!(out.contains("check? echo built"), "{}", out);
    assert!(!out.contains("rm -rf"), "{}", out); // never offered
    assert!(out.contains("`echo built` works (exit 0"), "{}", out);
    assert!(out.contains("`exit 3` fails (exit 3)"), "{}", out);
    let notes = std::fs::read_to_string(proj.join(".hurairah/notes.md")).unwrap();
    assert!(notes.contains("Checked by /init:\n- `echo built` works"), "{}", notes);
    // with commands off nothing runs
    let (home2, proj2) = setup("checks-off");
    std::fs::write(proj2.join("checkme.txt"), "x").unwrap();
    let out = run(port, &home2, &proj2, "/command off\n/init\ny\n");
    assert!(out.contains("running commands is off, so /init did not check `echo built`, `exit 3`"), "{}", out);
    assert!(!std::fs::read_to_string(proj2.join(".hurairah/notes.md")).unwrap().contains("Checked"));
    let _ = seen;
}

#[test]
fn wrong_answers_become_project_lessons_after_the_review() {
    let (port, seen) = fake();
    let (home, proj) = setup("probes");
    std::fs::write(proj.join("probeme.txt"), "x").unwrap();
    let out = run(port, &home, &proj, "/init\ny\n5\n1\nis there a gui here?\n");
    assert!(out.contains("project lessons: asking what the model knows without AGENTS.md"), "{}", out);
    assert!(out.contains("2 questions: 1 answered right without AGENTS.md, 1 wrong"), "{}", out);
    assert!(out.contains("1. This project has no GUI; it is a terminal app."), "{}", out);
    assert!(out.contains("question: Is there a GUI? · fact: There is no GUI; it is a terminal app."), "{}", out);
    assert!(out.contains("text lesson: PASS"), "{}", out);
    assert!(out.contains("Save as this project's lessons? [Y all · numbers like 1 3 · n none]"), "{}", out);
    assert!(out.contains("Saved P1 (text, this project only): This project has no GUI"), "{}", out);
    let saved = std::fs::read_to_string(proj.join(".hurairah/lessons/lessons.json")).unwrap();
    assert!(saved.contains("\"id\":\"P1\"") && saved.contains("Is there a GUI?") && saved.contains("There is no GUI; it is a terminal app."), "{}", saved);
    assert!(!home.join("lessons/lessons.json").exists());
    // the probe was asked as a chat request with the project's root and notes, without AGENTS.md
    let asked = seen.lock().unwrap().iter().find(|b| b.contains("Is there a GUI?\"") && b.contains("\"stream\":false") && !b.contains("known fact") && !b.contains("Lessons from")).cloned().unwrap();
    assert!(asked.contains("# Project\\nRoot: "), "{}", asked);
    assert!(!asked.contains("probe me"), "{}", asked);
    // the next chat in the project uses the lesson
    assert!(out.contains("· Lesson P1 used (gui)"), "{}", out);
}

#[test]
fn project_lessons_need_learn_on_and_n_saves_none() {
    let (port, _) = fake();
    let (home, proj) = setup("probes-off");
    std::fs::write(proj.join("probeme.txt"), "x").unwrap();
    let out = run(port, &home, &proj, "/learn off\n/init\ny\n");
    assert!(out.contains("wrote AGENTS.md"), "{}", out);
    assert!(!out.contains("project lessons"), "{}", out);
    let (home, proj) = setup("probes-no");
    std::fs::write(proj.join("probeme.txt"), "x").unwrap();
    let out = run(port, &home, &proj, "/init\ny\nn\n");
    assert!(out.contains("no project lesson saved"), "{}", out);
    assert!(!proj.join(".hurairah/lessons/lessons.json").exists());
}

#[test]
fn the_first_message_in_a_project_with_no_index_learns_it_first() {
    let (port, seen) = fake();
    let (home, proj) = setup("auto");
    std::fs::write(proj.join("src/more.rs"), "// more\n".repeat(600)).unwrap();
    let out = run(port, &home, &proj, "what does this project do?\n");
    for l in ["· this project has no index yet: learning it first", "· learned the project", "wrote AGENTS.md and .hurairah/notes.md", "hello back"] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    // no review and no questions were asked
    assert!(!out.contains("Save AGENTS.md and notes?") && !out.contains("question 1/"), "{}", out);
    let agents = std::fs::read_to_string(proj.join("AGENTS.md")).unwrap();
    assert!(agents.contains("Build with `cargo build`"), "{}", agents);
    assert!(proj.join(".hurairah/map.jsonl").exists());
    // the message went after it, with AGENTS.md in the chat
    let seen = seen.lock().unwrap();
    let chat = seen.iter().rev().find(|b| b.contains("what does this project do?")).unwrap();
    assert!(chat.contains("Build with `cargo build`"), "{}", chat);
    // a second run does not learn it again
    drop(seen);
    let out = run(port, &home, &proj, "and now?\n");
    assert!(!out.contains("no index yet"), "{}", out);
}
