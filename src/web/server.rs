// The web server: one thread takes connections, each connection has its own thread. HTTPS by default
// (the TLS in tls.rs); a request for http:// on the same port gets sent to https://. Every route but the page
// itself, the authority's certificate and the login needs the cookie the PIN or the password gave (--no-password: none
// does, and a request must then name this computer, see host_ok).

use super::auth::{self, Auth, Refused};
use super::http::{self, write_response, Conn, Request};
use super::hub::{self, Input};
use super::tls::{self, Identity};
use super::view;
use crate::json::{self, Json};
use crate::session;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const PAGE: &str = include_str!("../../include/web/index.html");

pub struct Config {
    pub bind: IpAddr,
    pub port: u16,
    pub identity: Option<Arc<Identity>>, // None: plain HTTP (--web-plain)
    pub ca: Option<Vec<u8>>,             // the authority's certificate, offered at /ca.crt
    pub auth: Arc<Mutex<Auth>>,
}

pub struct Running {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Running {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // wake the accept loop
        let _ = TcpStream::connect_timeout(&SocketAddr::new(if self.addr.ip().is_unspecified() { IpAddr::from([127, 0, 0, 1]) } else { self.addr.ip() }, self.addr.port()), Duration::from_millis(300));
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

struct Shared {
    https: bool,
    identity: Option<Arc<Identity>>,
    ca: Option<Vec<u8>>,
    auth: Arc<Mutex<Auth>>,
    stop: Arc<AtomicBool>,
}

pub fn start(cfg: Config) -> Result<Running, String> {
    hub::start();
    let l = TcpListener::bind((cfg.bind, cfg.port)).map_err(|e| format!("cannot listen on {}:{}: {}", cfg.bind, cfg.port, e))?;
    let addr = l.local_addr().map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let sh = Arc::new(Shared { https: cfg.identity.is_some(), identity: cfg.identity, ca: cfg.ca, auth: cfg.auth, stop: stop.clone() });
    thread::spawn(move || {
        for s in l.incoming() {
            if sh.stop.load(Ordering::Relaxed) {
                return;
            }
            let s = match s {
                Ok(s) => s,
                Err(_) => continue,
            };
            let sh = sh.clone();
            thread::spawn(move || connection(s, &sh));
        }
    });
    Ok(Running { addr, stop })
}

fn connection(s: TcpStream, sh: &Shared) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = s.set_nodelay(true);
    let peer = s.peer_addr().ok();
    match &sh.identity {
        Some(id) => {
            // a plain request on the HTTPS port: send it to https://
            let mut first = [0u8; 1];
            if s.peek(&mut first).map(|n| n == 1 && first[0] != 0x16).unwrap_or(false) {
                let mut c = Conn::new(s);
                if let Ok(Some(r)) = c.read_request() {
                    let host = r.header("host").unwrap_or("").to_string();
                    let to = format!("https://{}{}", host, r.path);
                    let _ = write_response(&mut c.stream, 301, "text/plain", &[("Location", to)], b"https only\n", false);
                }
                return;
            }
            match tls::accept(s, id) {
                Ok(t) => serve(Conn::new(t), sh, peer),
                Err(e) => crate::debuglog::log("web", vec![("tls", crate::debuglog::text(&e.to_string()))]),
            }
        }
        None => serve(Conn::new(s), sh, peer),
    }
}

fn json_body(r: &Request) -> Json {
    json::parse(&String::from_utf8_lossy(&r.body)).unwrap_or(Json::Null)
}

// a POST from this page and not from another site: JSON, and an Origin (when sent) naming this host
fn same_origin(r: &Request) -> bool {
    let json = r.header("content-type").map(|c| c.starts_with("application/json")).unwrap_or(false);
    let origin_ok = match (r.header("origin"), r.header("host")) {
        (Some(o), Some(h)) => o.split("://").nth(1).map(|x| x == h).unwrap_or(false),
        (Some(_), None) => false,
        (None, _) => true,
    };
    json && origin_ok
}

// With no password, any page the user has open could reach this one through a name of its own that it points at this
// computer (DNS rebinding), and its requests would look like this page's. So the host must be an address, localhost or
// a name with no public domain. With a PIN or a password the cookie, which another name does not have, is the guard.
pub fn host_ok(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => return v6.split(']').next().map(|a| a.parse::<IpAddr>().is_ok()).unwrap_or(false),
        None => host.rsplit_once(':').map(|(n, _)| n).unwrap_or(host).trim_end_matches('.').to_ascii_lowercase(),
    };
    !name.is_empty() && (name.parse::<IpAddr>().is_ok() || !name.contains('.') || name.ends_with(".local"))
}

const CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn serve<S: Read + Write>(mut c: Conn<S>, sh: &Shared, _peer: Option<SocketAddr>) {
    loop {
        let r = match c.read_request() {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                let _ = write_response(&mut c.stream, 400, "text/plain", &[], e.as_bytes(), false);
                return;
            }
        };
        let keep = r.keep_alive();
        let (authed, open, kind) = sh.auth.lock().map(|a| (a.check(&r.cookie(auth::COOKIE).unwrap_or_default()), a.open(), a.kind())).unwrap_or((false, false, "pin"));
        if open && !r.header("host").map(host_ok).unwrap_or(false) {
            let _ = write_response(&mut c.stream, 421, "text/plain", &[], b"open this page by the computer's address\n", false);
            return;
        }
        let mut reply = |status: u16, ctype: &str, extra: &[(&str, String)], body: &[u8]| write_response(&mut c.stream, status, ctype, extra, body, keep);
        let ok = match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/") | ("GET", "/index.html") => reply(200, "text/html; charset=utf-8", &[("Content-Security-Policy", CSP.into())], PAGE.as_bytes()),
            ("GET", "/ca.crt") => match &sh.ca {
                Some(der) => reply(200, "application/x-x509-ca-cert", &[("Content-Disposition", "attachment; filename=\"hurairah-ca.crt\"".into())], der),
                None => reply(404, "text/plain", &[], b"no certificate authority (plain HTTP)\n"),
            },
            ("POST", "/login") => {
                if !same_origin(&r) {
                    reply(403, "text/plain", &[], b"not from this page\n")
                } else {
                    let pin = json_body(&r).get("pin").and_then(|p| p.as_str()).unwrap_or("").to_string();
                    let res = sh.auth.lock().map(|mut a| a.login(&pin, Instant::now()));
                    match res {
                        Ok(Ok(token)) => reply(200, "application/json", &[("Set-Cookie", auth::cookie(&token, sh.https))], b"{\"ok\":true}"),
                        Ok(Err(Refused::Wrong(left))) => reply(401, "application/json", &[], Json::obj(vec![("left", Json::Num(left as f64))]).dump().as_bytes()),
                        Ok(Err(Refused::Locked(secs))) => reply(429, "application/json", &[], Json::obj(vec![("locked", Json::Num(secs as f64))]).dump().as_bytes()),
                        Err(_) => reply(500, "text/plain", &[], b"lock poisoned\n"),
                    }
                }
            }
            (_, "/state" | "/events" | "/send" | "/key" | "/stop" | "/set" | "/sessions" | "/session") if !authed => reply(401, "application/json", &[], Json::obj(vec![("login", Json::Bool(true)), ("kind", Json::str(kind))]).dump().as_bytes()),
            ("GET", "/state") => reply(200, "application/json", &[], hub::state().dump().as_bytes()),
            // the saved chats, read from their files here: looking at one changes nothing in the chat that runs
            ("GET", "/sessions") => reply(200, "application/json", &[], view::list(&session::list(&session::root())).dump().as_bytes()),
            ("GET", "/session") => {
                let id = r.param("id").unwrap_or_default();
                let found = if view::id_ok(&id) { session::Session::load(&session::root().join(format!("{}.json", id))).ok() } else { None };
                match found {
                    Some(s) => reply(200, "application/json", &[], view::to_json(view::chat(&s)).dump().as_bytes()),
                    None => reply(404, "text/plain", &[], b"no such chat\n"),
                }
            }
            ("GET", "/events") => {
                let since = r.header("last-event-id").and_then(|v| v.parse().ok()).or_else(|| r.param("since").and_then(|v| v.parse().ok())).unwrap_or(0u64);
                events(&mut c.stream, since, sh);
                return;
            }
            ("POST", "/send" | "/key" | "/stop" | "/set") => {
                if !same_origin(&r) {
                    reply(403, "text/plain", &[], b"not from this page\n")
                } else {
                    let b = json_body(&r);
                    let text = b.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
                    let input = match r.path.as_str() {
                        "/send" => Input::Line(text),
                        "/key" => Input::Key(text),
                        "/set" => Input::Set(text),
                        _ => Input::Stop,
                    };
                    if hub::input(input) {
                        reply(204, "text/plain", &[], b"")
                    } else {
                        reply(409, "text/plain", &[], b"the chat is not taking input\n")
                    }
                }
            }
            (_, "/" | "/ca.crt" | "/login" | "/state" | "/events" | "/send" | "/key" | "/stop" | "/set" | "/sessions" | "/session") => reply(405, "text/plain", &[], b"method not allowed\n"),
            _ => reply(404, "text/plain", &[], b"not found\n"),
        };
        if ok.is_err() || !keep {
            return;
        }
    }
}

// a browser's event stream: what it missed (from `since`), the state, then events and the status as they
// come; a ping every 15 seconds so a closed browser is noticed and proxies keep the stream
fn events<S: Read + Write>(w: &mut S, mut since: u64, sh: &Shared) {
    if w.write_all(&http::sse_head()).is_err() {
        return;
    }
    let first = hub::since(since, "", "", Duration::ZERO);
    let mut s = String::new();
    if since == 0 || first.gap {
        s.push_str(&http::sse_event(first.last, "reset", "null"));
    }
    for e in &first.events {
        s.push_str(&http::sse_event(e.id, &e.kind, &e.data));
    }
    s.push_str(&http::sse_event(first.last, "state", &hub::state().dump()));
    since = first.last;
    let mut status = first.status;
    let mut live = first.live;
    if w.write_all(s.as_bytes()).and_then(|_| w.flush()).is_err() {
        return;
    }
    loop {
        if sh.stop.load(Ordering::Relaxed) {
            return;
        }
        let got = hub::since(since, &status, &live, Duration::from_secs(15));
        let mut s = String::new();
        if got.gap {
            s.push_str(&http::sse_event(got.last, "reset", "null"));
            s.push_str(&http::sse_event(got.last, "state", &hub::state().dump()));
        }
        for e in &got.events {
            s.push_str(&http::sse_event(e.id, &e.kind, &e.data));
        }
        if got.status != status {
            s.push_str(&http::sse_event(got.last, "status", &Json::str(&got.status).dump()));
            status = got.status;
        }
        if got.live != live {
            s.push_str(&http::sse_event(got.last, "live", if got.live.is_empty() { "null" } else { &got.live }));
            live = got.live;
        }
        if s.is_empty() {
            s.push_str(http::SSE_PING);
        }
        since = got.last;
        if w.write_all(s.as_bytes()).and_then(|_| w.flush()).is_err() {
            return;
        }
    }
}
