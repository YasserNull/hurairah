// The web side's HTTP/1.1: requests read from any stream (a plain socket, or TLS over one), responses and
// server-sent events written back. Only what a browser sends to this page: no chunked uploads, no ranges.

use std::io::{Read, Write};

pub const MAX_HEAD: usize = 16 * 1024;
pub const MAX_BODY: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub method: String,
    pub path: String,  // without the query
    pub query: String, // after '?', as sent
    pub headers: Vec<(String, String)>, // names in lower case
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str())
    }

    pub fn cookie(&self, name: &str) -> Option<String> {
        self.headers.iter().filter(|(k, _)| k == "cookie").flat_map(|(_, v)| v.split(';')).find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name).then(|| v.to_string())
        })
    }

    pub fn param(&self, name: &str) -> Option<String> {
        self.query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (url_decode(k) == name).then(|| url_decode(v))
        })
    }

    // the browser wants to keep the connection for the next request
    pub fn keep_alive(&self) -> bool {
        !self.header("connection").map(|c| c.eq_ignore_ascii_case("close")).unwrap_or(false)
    }
}

pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                Ok(v) => {
                    out.push(v);
                    i += 2;
                }
                Err(_) => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// A connection: bytes read past one request stay for the next.
pub struct Conn<S> {
    pub stream: S,
    buf: Vec<u8>,
}

impl<S: Read + Write> Conn<S> {
    pub fn new(stream: S) -> Conn<S> {
        Conn { stream, buf: Vec::new() }
    }

    fn fill(&mut self) -> Result<bool, String> {
        let mut b = [0u8; 8192];
        match self.stream.read(&mut b) {
            Ok(0) => Ok(false),
            Ok(n) => {
                self.buf.extend_from_slice(&b[..n]);
                Ok(true)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    // Ok(None): the other side closed before a new request began
    pub fn read_request(&mut self) -> Result<Option<Request>, String> {
        let head_end = loop {
            if let Some(i) = find(&self.buf, b"\r\n\r\n") {
                break i;
            }
            if self.buf.len() > MAX_HEAD {
                return Err("request head too large".into());
            }
            if !self.fill()? {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                return Err("connection closed inside a request".into());
            }
        };
        let head = String::from_utf8_lossy(&self.buf[..head_end]).into_owned();
        let mut lines = head.split("\r\n");
        let first = lines.next().unwrap_or("");
        let mut parts = first.split(' ');
        let (method, target, version) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if method.is_empty() || !target.starts_with('/') || !version.starts_with("HTTP/1.") {
            return Err(format!("bad request line: {}", first.chars().take(80).collect::<String>()));
        }
        let mut headers = Vec::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
        if headers.iter().any(|(k, v)| k == "transfer-encoding" && !v.eq_ignore_ascii_case("identity")) {
            return Err("chunked request bodies are not taken".into());
        }
        let len: usize = match headers.iter().find(|(k, _)| k == "content-length") {
            Some((_, v)) => v.parse().map_err(|_| format!("bad content-length: {}", v))?,
            None => 0,
        };
        if len > MAX_BODY {
            return Err("request body too large".into());
        }
        while self.buf.len() < head_end + 4 + len {
            if !self.fill()? {
                return Err("connection closed inside a request body".into());
            }
        }
        let body = self.buf[head_end + 4..head_end + 4 + len].to_vec();
        self.buf.drain(..head_end + 4 + len);
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p.to_string(), q.to_string()),
            None => (target.to_string(), String::new()),
        };
        Ok(Some(Request { method: method.to_string(), path, query, headers, body }))
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        421 => "Misdirected Request",
        429 => "Too Many Requests",
        _ => "Error",
    }
}

// headers every answer carries: nothing cached, nothing framed, nothing sniffed, no referrer leaves
pub const SAFE_HEADERS: &str = "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n";

pub fn response(status: u16, ctype: &str, extra: &[(&str, String)], body: &[u8], keep: bool) -> Vec<u8> {
    let mut h = format!("HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}", status, reason(status), ctype, body.len(), SAFE_HEADERS);
    for (k, v) in extra {
        h.push_str(&format!("{}: {}\r\n", k, v));
    }
    h.push_str(if keep { "Connection: keep-alive\r\n\r\n" } else { "Connection: close\r\n\r\n" });
    let mut out = h.into_bytes();
    out.extend_from_slice(body);
    out
}

pub fn write_response<W: Write>(w: &mut W, status: u16, ctype: &str, extra: &[(&str, String)], body: &[u8], keep: bool) -> std::io::Result<()> {
    w.write_all(&response(status, ctype, extra, body, keep))?;
    w.flush()
}

// the head of a server-sent event stream; events follow until either side closes
pub fn sse_head() -> Vec<u8> {
    format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\n{}X-Accel-Buffering: no\r\nConnection: keep-alive\r\n\r\n", SAFE_HEADERS).into_bytes()
}

// one event: its id (for Last-Event-ID after a reconnect), its name, its data (one "data:" line per line)
pub fn sse_event(id: u64, event: &str, data: &str) -> String {
    let mut s = format!("id: {}\nevent: {}\n", id, event);
    for l in data.split('\n') {
        s.push_str("data: ");
        s.push_str(l.strip_suffix('\r').unwrap_or(l));
        s.push('\n');
    }
    s.push('\n');
    s
}

// a line that keeps an idle stream open through proxies and tells a dead browser apart
pub const SSE_PING: &str = ": ping\n\n";
