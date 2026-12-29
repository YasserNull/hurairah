// The expert tool through the whole program against a fake server: the model asks for the programmer's
// instructions itself, they go back as the tool's result, and the answer follows. Also the @experts/ hint.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

fn http(body: &str, ctype: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", ctype, body.len(), body)
}

// route: the n-th chat request answers by the script; every chat body is kept
fn fake(script: fn(usize) -> String) -> (u16, Arc<Mutex<Vec<String>>>) {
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
                http(&script(n), "text/event-stream")
            };
            let _ = s.write_all(r.as_bytes());
        }
    });
    (port, got)
}

fn run(port: u16, lines: &str) -> String {
    let home = std::env::temp_dir().join(format!("hurairah-experts-{}-{}", std::process::id(), port));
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

// the first answer is a call of the expert tool; the second, the answer after its instructions. Each is the
// whole stream body: its events and the end mark.
fn script(n: usize) -> String {
    if n == 1 {
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"e1\",\"type\":\"function\",\"function\":{\"name\":\"expert\",\"arguments\":\"{\\\"name\\\": \\\"programmer\\\"}\"}}]}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n".to_string()
    } else {
        "data: {\"choices\":[{\"delta\":{\"content\":\"Done with git.\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_string()
    }
}

#[test]
fn the_model_gets_the_programmer_and_follows_it() {
    let (port, got) = fake(script);
    let out = run(port, "write a parser\n");
    assert!(out.contains("Expert programmer"), "{}", out);
    assert!(out.contains("Done with git."), "{}", out);
    let g = got.lock().unwrap();
    // the second request carries the expert's instructions as the tool's result
    assert!(g.len() >= 2, "{:?}", g);
    assert!(g[1].contains("The programmer expert's instructions") && g[1].contains("Use git"), "{}", g[1]);
}

#[test]
fn experts_off_takes_the_tool_away() {
    let (port, got) = fake(script);
    let out = run(port, "/experts off\nwrite a parser\n");
    assert!(out.contains("experts off"), "{}", out);
    let g = got.lock().unwrap();
    assert!(!g[0].contains(r#""name":"expert""#), "{}", g[0]);
    let _ = out;
}

#[test]
fn the_planner_is_there_and_every_expert_is_named_to_the_model() {
    use hurairah::experts;
    for (name, _) in experts::ALL {
        assert!(experts::text(name).is_some(), "{}", name);
    }
    let p = experts::text("planner").unwrap();
    assert!(p.contains("do not start building until the plan is written") && p.contains("expert tool"), "{}", p);
    // small work is written at once; larger work looks up what is not known and goes one step at a time
    assert!(p.contains("No research, no to-do list") && p.contains("Research before you plan") && p.contains("What you know well needs no search") && p.contains("one step at a time"), "{}", p);
    // nothing about one kind of project: the text stays general
    for word in ["game", "bird", "canvas", "score"] {
        assert!(!p.to_lowercase().contains(word), "{} in the planner", word);
    }
    // the expert tool's description names every expert, so the model can call one from another
    let sw = hurairah::settings::Switches::default();
    let defs = hurairah::tools::defs(&sw).dump();
    for (name, _) in experts::ALL {
        assert!(defs.contains(name), "{} not named in {}", name, defs);
    }
    assert_eq!(experts::mentioned("@experts/planner build it").first().map(String::as_str), Some("planner"));
}
