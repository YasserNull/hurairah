// The web server and the hub: the door, the routes, a browser's event stream and its input, over plain
// HTTP (raw sockets) and over HTTPS (curl, where installed). The hub is one per process, so the tests take
// turns.
use hurairah::json::Json;
use hurairah::web::auth::{Auth, Door};
use hurairah::web::hub::{self, Input};
use hurairah::web::server::{start, Config};
use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

static TURN: Mutex<()> = Mutex::new(());

fn req(port: u16, raw: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn post(port: u16, path: &str, body: &str, cookie: Option<&str>, origin: Option<&str>) -> String {
    let mut h = format!("POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", path, port, body.len());
    if let Some(c) = cookie {
        h.push_str(&format!("Cookie: hurairah={}\r\n", c));
    }
    if let Some(o) = origin {
        h.push_str(&format!("Origin: {}\r\n", o));
    }
    req(port, &format!("{}\r\n{}", h, body))
}

fn token(resp: &str) -> String {
    let l = resp.lines().find(|l| l.starts_with("Set-Cookie: hurairah=")).expect("no cookie");
    l["Set-Cookie: hurairah=".len()..].split(';').next().unwrap().to_string()
}

#[test]
fn hub_text_status_and_join() {
    let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
    hub::reset();
    hub::start();
    hub::text("hello ");
    hub::text("world\n");
    hub::text("\r\x1b[2K\x1b[2mreading the prompt 10%\x1b[0m");
    hub::text("\r\x1b[2K· a tool line\n");
    let got = hub::since(0, "", "", Duration::ZERO);
    assert!(!got.gap);
    let kinds: Vec<&str> = got.events.iter().map(|e| e.kind.as_str()).collect();
    // the status line in between is not in the log, so the two texts join
    assert_eq!(kinds, vec!["text"]);
    assert_eq!(got.events[0].data, Json::str("hello world\n· a tool line\n").dump());
    // the status is the latest only, outside the log
    assert_eq!(got.status, "");
    hub::text("\r\x1b[2K\x1b[2mreading the prompt 10%\x1b[0m");
    let last = got.last;
    let got = hub::since(last, "", "", Duration::from_millis(50));
    assert!(got.events.is_empty());
    assert_eq!(got.status, "reading the prompt 10%");
    // nothing new: waits, then gives nothing
    let got = hub::since(last, "reading the prompt 10%", "", Duration::from_millis(50));
    assert!(got.events.is_empty());
    hub::ask("run it? ls", &[("Yes".into(), "run it".into(), "y".into())], false);
    hub::ask("run it? ls", &[("Yes".into(), "run it".into(), "y".into())], false); // same: no second event
    hub::ask_end();
    let evs = hub::since(last, "reading the prompt 10%", "", Duration::ZERO).events;
    assert_eq!(evs.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), vec!["ask", "ask_end"]);
    hub::reset();
}

fn sse_read_until(s: &mut TcpStream, want: &str) -> String {
    let mut got = String::new();
    let mut b = [0u8; 4096];
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while !got.contains(want) && std::time::Instant::now() < end {
        match s.read(&mut b) {
            Ok(0) => break,
            Ok(n) => got.push_str(&String::from_utf8_lossy(&b[..n])),
            Err(_) => {}
        }
    }
    got
}

#[test]
fn plain_server_door_stream_and_input() {
    let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
    hub::reset();
    let auth = Arc::new(Mutex::new(Auth::with_pin("424242")));
    let run = start(Config { bind: IpAddr::from([127, 0, 0, 1]), port: 0, identity: None, ca: None, auth: auth.clone() }).unwrap();
    let port = run.addr.port();
    let (tx, rx) = mpsc::channel();
    hub::set_sink(Box::new(move |i| {
        let _ = tx.send(i);
    }));

    // the page is open to all; the rest needs the cookie
    assert!(req(port, "GET / HTTP/1.1\r\nConnection: close\r\n\r\n").contains("Content-Security-Policy"));
    assert!(req(port, "GET /state HTTP/1.1\r\nConnection: close\r\n\r\n").starts_with("HTTP/1.1 401"));
    assert!(req(port, "GET /ca.crt HTTP/1.1\r\nConnection: close\r\n\r\n").starts_with("HTTP/1.1 404"));
    assert!(req(port, "GET /nope HTTP/1.1\r\nConnection: close\r\n\r\n").starts_with("HTTP/1.1 404"));

    // wrong PIN, a login from another site, then the right PIN
    let r = post(port, "/login", "{\"pin\":\"000000\"}", None, None);
    assert!(r.starts_with("HTTP/1.1 401") && r.contains("\"left\":4"), "{}", r);
    assert!(post(port, "/login", "{\"pin\":\"424242\"}", None, Some("https://evil.example")).starts_with("HTTP/1.1 403"));
    let r = post(port, "/login", "{\"pin\":\"424242\"}", None, Some(&format!("http://127.0.0.1:{}", port)));
    assert!(r.starts_with("HTTP/1.1 200"), "{}", r);
    assert!(r.contains("HttpOnly; SameSite=Strict") && !r.contains("Secure"));
    let tok = token(&r);

    // the stream: what happened before, then live events
    hub::text("before\n");
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    s.write_all(format!("GET /events HTTP/1.1\r\nHost: x\r\nCookie: hurairah={}\r\n\r\n", tok).as_bytes()).unwrap();
    let first = sse_read_until(&mut s, "event: state");
    assert!(first.contains("text/event-stream"), "{}", first);
    assert!(first.contains("event: reset") && first.contains("data: \"before\\n\""), "{}", first);
    hub::user("hi");
    hub::busy(true);
    let live = sse_read_until(&mut s, "event: busy");
    assert!(live.contains("event: user\n") && live.contains("data: \"hi\""), "{}", live);

    // a reconnect with Last-Event-ID gets only what came after
    let id: u64 = live.lines().filter_map(|l| l.strip_prefix("id: ")).last().unwrap().parse().unwrap();
    hub::text("after\n");
    let mut s2 = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s2.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    s2.write_all(format!("GET /events HTTP/1.1\r\nHost: x\r\nCookie: hurairah={}\r\nLast-Event-ID: {}\r\n\r\n", tok, id).as_bytes()).unwrap();
    let again = sse_read_until(&mut s2, "event: state");
    assert!(again.contains("after") && !again.contains("before") && !again.contains("event: reset"), "{}", again);

    // input reaches the chat; a POST without JSON or from another site does not
    assert!(post(port, "/send", "{\"text\":\"hello there\"}", Some(&tok), None).starts_with("HTTP/1.1 204"));
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Input::Line("hello there".into()));
    assert!(post(port, "/key", "{\"text\":\"y\"}", Some(&tok), None).starts_with("HTTP/1.1 204"));
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Input::Key("y".into()));
    assert!(post(port, "/stop", "{}", Some(&tok), None).starts_with("HTTP/1.1 204"));
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Input::Stop);
    assert!(post(port, "/send", "{\"text\":\"x\"}", Some("bad"), None).starts_with("HTTP/1.1 401"));
    assert!(post(port, "/set", "{\"text\":\"/approval on\"}", None, None).starts_with("HTTP/1.1 401"));
    for p in ["/sessions", "/session?id=20260101-0101"] {
        assert!(req(port, &format!("GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", p)).starts_with("HTTP/1.1 401"), "{}", p);
    }
    let no_json = format!("POST /send HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: text/plain\r\nCookie: hurairah={}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi", port, tok);
    assert!(req(port, &no_json).starts_with("HTTP/1.1 403"));
    run.stop();
    hub::reset();
}

#[test]
fn https_server_with_curl() {
    let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if !std::process::Command::new("curl").arg("--version").output().map(|o| o.status.success()).unwrap_or(false) {
        eprintln!("curl not installed: skipped");
        return;
    }
    use hurairah::web::cert::{make_ca, make_leaf, pem};
    use hurairah::web::crypto::p256::Key;
    use hurairah::web::tls::Identity;
    hub::reset();
    let ca = Key::generate().unwrap();
    let leaf = Key::generate().unwrap();
    let ca_der = make_ca(&ca).unwrap();
    let leaf_der = make_leaf(&leaf, &ca, &[std::net::Ipv4Addr::new(127, 0, 0, 1)]).unwrap();
    let dir = std::env::temp_dir().join(format!("hurairah-srv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ca_file = dir.join("ca.pem");
    std::fs::write(&ca_file, pem(&ca_der)).unwrap();
    let auth = Arc::new(Mutex::new(Auth::with_pin("111222")));
    let run = start(Config { bind: IpAddr::from([127, 0, 0, 1]), port: 0, identity: Some(Arc::new(Identity { chain: vec![leaf_der, ca_der.clone()], key: leaf })), ca: Some(ca_der.clone()), auth }).unwrap();
    let port = run.addr.port();
    let base = format!("https://127.0.0.1:{}", port);
    let curl = |args: &[&str]| {
        let o = std::process::Command::new("curl").args(["-sS", "-i", "--cacert"]).arg(&ca_file).args(args).output().unwrap();
        String::from_utf8_lossy(&o.stdout).to_string()
    };
    let r = curl(&["-H", "Content-Type: application/json", "--data", "{\"pin\":\"111222\"}", &format!("{}/login", base)]);
    assert!(r.contains("200") && r.contains("; Secure"), "{}", r);
    let tok = token(&r.replace("set-cookie:", "Set-Cookie:"));
    let st = curl(&["-H", &format!("Cookie: hurairah={}", tok), &format!("{}/state", base)]);
    assert!(st.contains("\"busy\":false"), "{}", st);
    // the authority's certificate is offered as a download
    let o = std::process::Command::new("curl").args(["-sS", "--cacert"]).arg(&ca_file).arg(format!("{}/ca.crt", base)).output().unwrap();
    assert_eq!(o.stdout, ca_der);
    // http:// on the HTTPS port is sent to https://
    let r = req(port, &format!("GET /x HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n", port));
    assert!(r.starts_with("HTTP/1.1 301") && r.contains(&format!("Location: https://127.0.0.1:{}/x", port)), "{}", r);
    run.stop();
    hub::reset();
}

#[test]
fn with_no_password_only_this_computers_names_are_answered() {
    let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
    hub::reset();
    let auth = Arc::new(Mutex::new(Auth::with_door(&Door::Open).unwrap()));
    let run = start(Config { bind: IpAddr::from([127, 0, 0, 1]), port: 0, identity: None, ca: None, auth }).unwrap();
    let get = |host: &str| req(run.addr.port(), &format!("GET /state HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", host));
    for ok in ["127.0.0.1:8765", "192.168.1.20:8765", "localhost:8765", "[::1]:8765", "laptop:8765", "laptop.local"] {
        assert!(get(ok).starts_with("HTTP/1.1 200"), "{}", ok);
    }
    for bad in ["evil.example:8765", "evil.example.", "127.0.0.1.evil.example"] {
        assert!(get(bad).starts_with("HTTP/1.1 421"), "{}", bad);
    }
    assert!(req(run.addr.port(), "GET /state HTTP/1.1\r\nConnection: close\r\n\r\n").starts_with("HTTP/1.1 421"));
    run.stop();
    hub::reset();
}
