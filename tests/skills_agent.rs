// Skills through the whole program against a fake server (mocks only; no real model): the index in the
// system prompt, load, the gate on designing (only on @experts/skills), the save, and /skills off.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

fn http(body: &str, ctype: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", ctype, body.len(), body)
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

// the stream of an answer that calls one tool; `args` is the JSON text of its arguments
fn call(name: &str, args: &str) -> String {
    let a = esc(args);
    format!("data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{{\"name\":\"{}\",\"arguments\":\"{}\"}}}}]}}}}]}}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n", name, a)
}

fn say(t: &str) -> String {
    format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{}\"}}}}]}}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n", esc(t))
}

fn fake(script: Vec<String>) -> (u16, Arc<Mutex<Vec<String>>>) {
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
                http(r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#, "application/json")
            } else if path.starts_with("/slots/") {
                // the cache erase at the start and at /new: a server without it
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
            } else if path.starts_with("/props") {
                http("{}", "application/json")
            } else {
                let n = {
                    let mut g = g.lock().unwrap();
                    g.push(body.clone());
                    g.len()
                };
                http(script.get(n - 1).map(|s| s.as_str()).unwrap_or(&say("end")), "text/event-stream")
            };
            let _ = s.write_all(r.as_bytes());
        }
    });
    (port, got)
}

// a fresh home (with the skills given as (name, description, body)) and an empty folder to work in
fn run(port: u16, tag: &str, skills: &[(&str, &str, &str)], lines: &str) -> (String, PathBuf) {
    let base = std::env::temp_dir().join(format!("hz-skagent-{}-{}-{}", tag, std::process::id(), port));
    let _ = std::fs::remove_dir_all(&base);
    let home = base.join("home");
    let work = base.join("work");
    std::fs::create_dir_all(&work).unwrap();
    for (n, d, b) in skills {
        let dir = home.join("skills").join(n);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), hurairah::skills::render(n, d, b)).unwrap();
    }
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
        .env("HURAIRAH_HOME", &home)
        .env("NO_COLOR", "1")
        .current_dir(&work)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    (format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), home)
}

#[test]
fn the_index_is_in_the_prompt_and_a_skill_is_loaded() {
    let (port, got) = fake(vec![call("skill", r#"{"action":"load","name":"translate-game"}"#), say("Followed it.")]);
    let (out, home) = run(port, "load", &[("translate-game", "translating a game's text to Arabic", "STEP ONE: find the strings file")], "translate my game\n");
    assert!(out.contains("Skill translate-game") && out.contains("Followed it."), "{}", out);
    let g = got.lock().unwrap();
    assert!(g[0].contains("- translate-game: translating a game's text to Arabic"), "{}", g[0]);
    assert!(g[1].contains("STEP ONE: find the strings file"), "{}", g[1]);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

#[test]
fn designing_is_refused_unless_asked_by_name() {
    let (port, got) = fake(vec![call("expert", r#"{"name":"skills"}"#), call("skill", r#"{"action":"save","name":"x","description":"d","body":"b","scope":"global"}"#), say("ok")]);
    let (out, home) = run(port, "refuse", &[], "write a parser\n");
    assert!(out.contains("not asked for"), "{}", out);
    let g = got.lock().unwrap();
    assert!(g[1].contains("do not call it on your own") || g[1].contains("Do not call it on your own"), "{}", g[1]);
    assert!(g[2].contains("only when the user asks"), "{}", g[2]);
    assert!(!home.join("skills/x").exists());
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

#[test]
fn asked_by_name_it_gets_the_expert_and_saves_only_with_approval() {
    let save = r#"{"action":"save","name":"stardew-arabic","description":"translate Stardew Valley mods to Arabic","body":"1. find the i18n json\n2. keep keys","scope":"global"}"#;
    // no terminal and no /approval: nothing is written
    let (port, got) = fake(vec![call("expert", r#"{"name":"skills"}"#), call("skill", save), say("could not save")]);
    let (out, home) = run(port, "nosave", &[], "@experts/skills make a skill to translate Stardew Valley to Arabic\n");
    assert!(out.contains("no terminal to ask in"), "{}", out);
    {
        let g = got.lock().unwrap();
        assert!(g[0].contains("@experts/skills"), "{}", g[0]);
        assert!(g[1].contains("skills expert") || g[1].contains("You are the skills expert"), "{}", g[1]);
        assert!(g[2].contains("not saved: the user could not be asked"), "{}", g[2]);
    }
    assert!(!home.join("skills/stardew-arabic").exists());
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
    // /approval on: saved, and the next request has it in the index
    let (port, got) = fake(vec![call("skill", save), say("saved it")]);
    let (out, home) = run(port, "save", &[], "/approval on\n@experts/skills make a skill to translate Stardew Valley to Arabic\n");
    assert!(out.contains("Skill stardew-arabic saved"), "{}", out);
    let text = std::fs::read_to_string(home.join("skills/stardew-arabic/SKILL.md")).unwrap();
    assert!(text.contains("name: stardew-arabic") && text.contains("2. keep keys"), "{}", text);
    assert!(got.lock().unwrap()[1].contains("saved:"), "{}", got.lock().unwrap()[1]);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

#[test]
fn a_bad_draft_and_an_existing_name_are_refused() {
    let (port, got) = fake(vec![call("skill", r#"{"action":"save","name":"Bad Name","description":"d","body":"b","scope":"global"}"#), call("skill", r#"{"action":"save","name":"old","description":"d","body":"b","scope":"global"}"#), say("ok")]);
    let (_out, home) = run(port, "bad", &[("old", "an old one", "OLD")], "/approval on\n@experts/skills make one\n");
    let g = got.lock().unwrap();
    assert!(g[1].contains("not saved: the name must be"), "{}", g[1]);
    assert!(g[2].contains("already exists"), "{}", g[2]);
    assert!(std::fs::read_to_string(home.join("skills/old/SKILL.md")).unwrap().contains("OLD"));
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

#[test]
fn skills_off_takes_the_tool_and_the_index_away() {
    let (port, got) = fake(vec![say("fine")]);
    let (out, home) = run(port, "off", &[("one", "first skill", "B")], "/skills off\nhello\n");
    assert!(out.contains("skills off"), "{}", out);
    let g = got.lock().unwrap();
    assert!(!g[0].contains(r#""name":"skill""#) && !g[0].contains("first skill"), "{}", g[0]);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}

#[test]
fn the_list_command_shows_the_skills() {
    let (port, _got) = fake(vec![]);
    let (out, home) = run(port, "list", &[("one", "first skill", "B")], "/skills list\n");
    assert!(out.contains("one (global): first skill"), "{}", out);
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
}
