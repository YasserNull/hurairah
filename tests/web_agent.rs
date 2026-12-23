// The whole program with the web page on, against a fake model server: a browser logs in with the PIN the
// terminal printed, sends a message, sees the answer stream, and answers the approval the model's command
// needs (no terminal: only the page can say yes). Then the same over HTTPS with the authority hurairah made.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type Route = Box<dyn Fn(&str, &str, usize) -> String + Send>;

fn server(route: Route) -> (u16, Arc<Mutex<Vec<String>>>) {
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
            let n = if path.starts_with("/v1/chat") {
                let mut g = g.lock().unwrap();
                g.push(body.clone());
                g.len()
            } else {
                0
            };
            let _ = s.write_all(route(&path, &body, n).as_bytes());
        }
    });
    (port, got)
}

fn http(status: &str, ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, ctype, body.len(), body)
}

fn sse(events: &[String]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {}\n\n", e));
    }
    body.push_str("data: [DONE]\n\n");
    http("200 OK", "text/event-stream", &body)
}

fn content(t: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{"content":{}}}}}]}}"#, hurairah::json::Json::str(t).dump())
}

fn done(why: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{}"}}]}}"#, why)
}

const NATIVE: &str = "{% if tools %}{{ tools | tojson }}<tool_call>{\"name\": ...}</tool_call>{% endif %}";

fn model(path: &str) -> Option<String> {
    if path.starts_with("/v1/models") {
        return Some(http("200 OK", "application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#));
    }
    if path.starts_with("/props") {
        return Some(http("200 OK", "application/json", &format!(r#"{{"chat_template":{}}}"#, hurairah::json::Json::str(NATIVE).dump())));
    }
    None
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Run {
    child: Child,
    out: Arc<Mutex<String>>,
    home: std::path::PathBuf,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn start(model_port: u16, extra: &[&str], tag: &str) -> Run {
    let home = std::env::temp_dir().join(format!("hurairah-web-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join("work")).unwrap();
    std::fs::write(home.join("settings"), "advisor off\napproval off\nfission off\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_hurairah"))
        .args(["--ip", "127.0.0.1", "--port", &model_port.to_string()])
        .args(extra)
        .env("HURAIRAH_HOME", &home)
        .env("NO_COLOR", "1")
        .current_dir(home.join("work"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // no terminal and no more lines: the chat goes on for the page
    drop(child.stdin.take());
    let out = Arc::new(Mutex::new(String::new()));
    let o = out.clone();
    let stdout = child.stdout.take().unwrap();
    thread::spawn(move || {
        for l in BufReader::new(stdout).lines().map_while(Result::ok) {
            let mut g = o.lock().unwrap();
            g.push_str(&l);
            g.push('\n');
        }
    });
    Run { child, out, home }
}

fn wait_for(buf: &Arc<Mutex<String>>, want: &str, secs: u64) -> String {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let s = buf.lock().unwrap().clone();
        if s.contains(want) {
            return s;
        }
        if Instant::now() > end {
            panic!("waited for {:?}, got:\n{}", want, s);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn pin(out: &str) -> String {
    let i = out.find("PIN for the page: ").expect("no PIN line") + "PIN for the page: ".len();
    out[i..i + 6].to_string()
}

fn get(port: u16, path: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(format!("GET {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", path, port).as_bytes()).unwrap();
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r
}

fn listen(port: u16) -> Arc<Mutex<String>> {
    let events = Arc::new(Mutex::new(String::new()));
    let ev = events.clone();
    thread::spawn(move || {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(b"GET /events HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut b = [0u8; 8192];
        while let Ok(n) = s.read(&mut b) {
            if n == 0 {
                break;
            }
            ev.lock().unwrap().push_str(&String::from_utf8_lossy(&b[..n]));
        }
    });
    wait_for(&events, "event: state", 10);
    events
}

fn post(port: u16, path: &str, body: &str, cookie: Option<&str>) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let c = cookie.map(|c| format!("Cookie: hurairah={}\r\n", c)).unwrap_or_default();
    s.write_all(format!("POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}", path, port, c, body.len(), body).as_bytes()).unwrap();
    let mut r = String::new();
    let _ = s.read_to_string(&mut r);
    r
}

fn token(resp: &str) -> String {
    let l = resp.lines().find(|l| l.starts_with("Set-Cookie: hurairah=")).unwrap_or_else(|| panic!("no cookie: {}", resp));
    l["Set-Cookie: hurairah=".len()..].split(';').next().unwrap().to_string()
}

#[test]
fn a_browser_chats_and_approves_a_command() {
    let (mport, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = model(path) {
            return r;
        }
        if n == 1 {
            let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"command\": \"echo web-ok\"}"}}]}}]}"#;
            sse(&[content("Let me run it."), call.to_string(), done("tool_calls")])
        } else {
            sse(&[content("It printed web-ok."), done("stop")])
        }
    }));
    let wport = free_port();
    let run = start(mport, &["--web", &wport.to_string(), "--web-plain"], "plain");
    let out = wait_for(&run.out, "PIN for the page: ", 20);
    assert!(out.contains(&format!("http://localhost:{}", wport)), "{}", out);
    assert!(out.contains("not encrypted"), "{}", out);
    let tok = token(&post(wport, "/login", &format!("{{\"pin\":\"{}\"}}", pin(&out)), None));

    // the browser's stream
    let events = Arc::new(Mutex::new(String::new()));
    let ev = events.clone();
    let t = tok.clone();
    thread::spawn(move || {
        let mut s = TcpStream::connect(("127.0.0.1", wport)).unwrap();
        s.write_all(format!("GET /events HTTP/1.1\r\nHost: x\r\nCookie: hurairah={}\r\n\r\n", t).as_bytes()).unwrap();
        let mut b = [0u8; 8192];
        while let Ok(n) = s.read(&mut b) {
            if n == 0 {
                break;
            }
            ev.lock().unwrap().push_str(&String::from_utf8_lossy(&b[..n]));
        }
    });
    wait_for(&events, "event: state", 10);

    assert!(post(wport, "/send", "{\"text\":\"what does echo print here?\"}", Some(&tok)).starts_with("HTTP/1.1 204"));
    let s = wait_for(&events, "event: ask", 20);
    assert!(s.contains("event: user\ndata: \"what does echo print here?\""), "{}", s);
    assert!(s.contains("Let me run it."), "{}", s);
    assert!(s.contains("echo web-ok") && s.contains("\"label\":\"Yes\"") && s.contains("\"send\":\"y\""), "{}", s);
    // the page says yes
    assert!(post(wport, "/key", "{\"text\":\"y\"}", Some(&tok)).starts_with("HTTP/1.1 204"));
    let s = wait_for(&events, "It printed web-ok.", 20);
    assert!(s.contains("event: ask_end"), "{}", s);
    let got = got.lock().unwrap().clone();
    assert_eq!(got.len(), 2, "{:?}", got);
    assert!(got[1].contains(r#""role":"tool""#) && got[1].contains("web-ok"), "{}", got[1]);
    // the terminal shows the same chat
    let out = wait_for(&run.out, "It printed web-ok.", 5);
    assert!(out.contains("Let me run it."), "{}", out);
}

#[test]
fn the_page_over_https_with_its_own_authority() {
    if !Command::new("curl").arg("--version").output().map(|o| o.status.success()).unwrap_or(false) {
        eprintln!("curl not installed: skipped");
        return;
    }
    let (mport, _got) = server(Box::new(|path, _body, _n| model(path).unwrap_or_else(|| sse(&[content("hi"), done("stop")]))));
    let wport = free_port();
    let run = start(mport, &["--web", &wport.to_string()], "https");
    let out = wait_for(&run.out, "PIN for the page: ", 20);
    assert!(out.contains(&format!("https://localhost:{}", wport)) && out.contains("certificate authority: "), "{}", out);
    let ca = std::fs::read(run.home.join("web/ca.crt")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(run.home.join("web/ca.key")).unwrap().permissions().mode() & 0o777, 0o600);
    let pem_file = run.home.join("ca.pem");
    std::fs::write(&pem_file, hurairah::web::cert::pem(&ca)).unwrap();
    // the fingerprint printed is the authority's
    assert!(out.contains(&hurairah::web::cert::fingerprint(&ca)), "{}", out);
    let base = format!("https://127.0.0.1:{}", wport);
    let o = Command::new("curl").args(["-sS", "-i", "--cacert"]).arg(&pem_file).args(["-H", "Content-Type: application/json", "--data", &format!("{{\"pin\":\"{}\"}}", pin(&out)), &format!("{}/login", base)]).output().unwrap();
    let r = String::from_utf8_lossy(&o.stdout).replace("set-cookie:", "Set-Cookie:");
    assert!(r.contains("; Secure"), "{}{}", r, String::from_utf8_lossy(&o.stderr));
    let tok = token(&r);
    let o = Command::new("curl").args(["-sS", "--cacert"]).arg(&pem_file).args(["-H", &format!("Cookie: hurairah={}", tok), &format!("{}/state", base)]).output().unwrap();
    let st = String::from_utf8_lossy(&o.stdout);
    assert!(st.contains("\"model\":\"m\""), "{}", st);
    // the page itself
    let o = Command::new("curl").args(["-sS", "--cacert"]).arg(&pem_file).arg(format!("{}/", base)).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("<title>hurairah</title>"));
}

// each part of an answer comes as an event of its own kind, with the speeds as numbers
#[test]
fn an_answer_comes_as_text_a_call_its_result_and_its_speed() {
    let (mport, _got) = server(Box::new(|path, _body, n| {
        if let Some(r) = model(path) {
            return r;
        }
        if n == 1 {
            let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"cmd\": \"echo part-ok\"}"}}]}}]}"#;
            sse(&[content("**Running** it."), call.to_string(), done("tool_calls")])
        } else {
            sse(&[content("Done."), done("stop")])
        }
    }));
    let wport = free_port();
    let _run = start(mport, &["--web", &wport.to_string(), "--web-plain", "--no-password"], "parts");
    wait_for(&_run.out, "no password (--no-password)", 20);
    let events = listen(wport);
    assert!(post(wport, "/set", "{\"text\":\"/approval on\"}", None).starts_with("HTTP/1.1 204"));
    assert!(post(wport, "/send", "{\"text\":\"what does it print?\"}", None).starts_with("HTTP/1.1 204"));
    let s = wait_for(&events, "data: \"Done.\"", 20);
    let at = |w: &str| s.find(w).unwrap_or_else(|| panic!("no {:?} in {}", w, s));
    assert!(at("event: md\ndata: \"**Running** it.\"") < at("event: call\ndata: {\"name\":\"command\"}"), "{}", s);
    assert!(at("event: call\n") < at("event: args\ndata: \"echo part-ok\"") && at("event: args\n") < at("event: stats\n"), "{}", s);
    assert!(at("event: tool\ndata: \"Ran echo part-ok") < at("event: result\n") && s[at("event: result\n")..].contains("part-ok"), "{}", s);
    let s = wait_for(&events, "\"busy\"", 5);
    let stats = &s[s.find("event: stats\ndata: ").unwrap()..];
    assert!(stats.contains("\"wrote\":") && stats.contains("\"write_s\":") && stats.contains("\"secs\":"), "{}", stats);
    // the setting changed with no line in the chat, and it held: no question came
    assert!(s.contains("event: settings") && !s.contains("event: ask\n") && !s.contains("/approval on\"\n"), "{}", s);
}

// the drawer: the saved chats, one looked at without opening it, then loaded
#[test]
fn a_saved_chat_is_looked_at_and_loaded() {
    let (mport, got) = server(Box::new(|path, _body, _n| model(path).unwrap_or_else(|| sse(&[content("fine"), done("stop")]))));
    let wport = free_port();
    let run = start(mport, &["--web", &wport.to_string(), "--web-plain", "--no-password"], "chats");
    wait_for(&run.out, "no password (--no-password)", 20);
    let chat = r#"{"title":"old question","model":"m","created":1,"updated":2,"messages":[{"role":"system","content":"secret system"},{"role":"user","content":"old question"},{"role":"assistant","content":"","tool_calls":[{"id":"a","type":"function","function":{"name":"command","arguments":"{\"cmd\":\"ls\"}"}}],"reasoning":"hm"},{"role":"tool","tool_call_id":"a","content":"a.txt"},{"role":"assistant","content":"one file"}]}"#;
    std::fs::create_dir_all(run.home.join("sessions")).unwrap();
    std::fs::write(run.home.join("sessions/20260101-0101.json"), chat).unwrap();
    std::fs::write(run.home.join("secret.json"), chat).unwrap();
    let l = get(wport, "/sessions");
    assert!(l.contains(r#""id":"20260101-0101""#) && l.contains(r#""title":"old question""#) && l.contains(r#""turns":1"#), "{}", l);
    let v = get(wport, "/session?id=20260101-0101");
    assert!(v.contains(r#"[["user","old question"],["think","hm"],["think_end",null],["call",{"name":"command"}],["args","ls"],["result","a.txt"],["md","one file"]]"#), "{}", v);
    for bad in ["../secret", "..%2Fsecret", "", "nope"] {
        assert!(get(wport, &format!("/session?id={}", bad)).starts_with("HTTP/1.1 404"), "{}", bad);
    }
    assert_eq!(got.lock().unwrap().len(), 0);
    let events = listen(wport);
    assert!(post(wport, "/send", "{\"text\":\"/resume 20260101-0101\"}", None).starts_with("HTTP/1.1 204"));
    let s = wait_for(&events, "data: \"one file\"", 20);
    let s = &s[s.find("event: clear").expect("clear")..];
    assert!(s.contains("event: chat\ndata: \"20260101-0101\"") && s.contains("event: user\ndata: \"old question\""), "{}", s);
    // the chat goes on from there
    assert!(post(wport, "/send", "{\"text\":\"and now?\"}", None).starts_with("HTTP/1.1 204"));
    wait_for(&events, "data: \"fine\"", 20);
    let got = got.lock().unwrap();
    assert!(got[0].contains("old question") && got[0].contains("one file") && got[0].contains("and now?"), "{}", got[0]);
}

// every row of the settings panel: each value it offers is taken by its command and kept in the settings file
#[test]
fn every_setting_of_the_page_can_be_set() {
    use hurairah::json::{self, Json};
    let (mport, _got) = server(Box::new(|path, _body, _n| model(path).unwrap_or_default()));
    let wport = free_port();
    let run = start(mport, &["--web", &wport.to_string(), "--web-plain", "--no-password"], "set");
    wait_for(&run.out, "no password (--no-password)", 20);
    let rows = || -> Vec<Json> {
        let r = get(wport, "/state");
        let v = json::parse(&r[r.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        v.get("settings").and_then(Json::as_arr).unwrap().to_vec()
    };
    let s = |j: &Json, k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let all = rows();
    assert!(all.len() >= 20, "{}", all.len());
    for row in all {
        let cmd = s(&row, "cmd");
        let mut values: Vec<String> = row.get("options").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|o| o.as_str().map(|o| o.to_string())).collect();
        if values.is_empty() {
            values = vec!["42".into(), "7".into()];
        }
        for v in values {
            assert!(post(wport, "/set", &format!("{{\"text\":\"{} {}\"}}", cmd, v), None).starts_with("HTTP/1.1 204"));
            let end = Instant::now() + Duration::from_secs(5);
            while rows().iter().find(|r| s(r, "cmd") == cmd).map(|r| s(r, "value")) != Some(v.clone()) {
                assert!(Instant::now() < end, "{} {} was not taken", cmd, v);
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    // a command that is no setting does not run this way
    assert!(post(wport, "/set", "{\"text\":\"/exit\"}", None).starts_with("HTTP/1.1 204"));
    thread::sleep(Duration::from_millis(400));
    assert!(get(wport, "/state").starts_with("HTTP/1.1 200"));
}

// a message sent while an answer runs waits its turn: the question that comes meanwhile is not answered by it, though
// its first letter is one of the options (a: always)
#[test]
fn a_message_that_waits_does_not_answer_a_question() {
    let (mport, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = model(path) {
            return r;
        }
        if n == 1 {
            thread::sleep(Duration::from_millis(600));
            let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"cmd\": \"touch ran-it\"}"}}]}}]}"#;
            sse(&[call.to_string(), done("tool_calls")])
        } else {
            sse(&[content(&format!("answer {}", n)), done("stop")])
        }
    }));
    let wport = free_port();
    let run = start(mport, &["--web", &wport.to_string(), "--web-plain", "--no-password"], "waits");
    wait_for(&run.out, "no password (--no-password)", 20);
    let events = listen(wport);
    let send = |p: &str, t: &str| assert!(post(wport, p, &format!("{{\"text\":\"{}\"}}", t), None).starts_with("HTTP/1.1 204"));
    send("/set", "/approval off");
    send("/send", "what does it print?");
    wait_for(&events, "\ndata: true", 10);
    send("/send", "and what about the next one?");
    wait_for(&events, "event: ask\n", 20);
    send("/send", "also this?"); // sent while the question waits: not an option, so it waits too
    thread::sleep(Duration::from_millis(500));
    let s = events.lock().unwrap().clone();
    assert!(!s.contains("event: ask_end") && !s.contains("event: tool\n"), "{}", s);
    assert_eq!(got.lock().unwrap().len(), 1);
    // two presses are one answer
    send("/key", "n");
    send("/key", "y");
    let s = wait_for(&events, "answer 4", 20);
    let at = |w: &str| s.find(w).unwrap_or_else(|| panic!("no {:?} in {}", w, s));
    assert!(at("and what about the next one?") < at("answer 3") && at("answer 3") < at("also this?"), "{}", s);
    assert!(!s.contains("exit 0"), "{}", s);
}
