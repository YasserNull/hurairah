// Minimal HTTP/1.1 client over std TcpStream, for a local model server.
// One request per connection ("Connection: close"), which keeps the code small:
// PolyStrata then streams without chunking, llama-server may still chunk, both are read here.
// Reads wake every 200 ms so a cancel flag can stop a long generation.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Endpoint {
    pub ip: String,
    pub port: u16,
    pub key: Option<String>,
}

impl Endpoint {
    // IPv6 literals need brackets in an address and in the Host header
    pub fn host(&self) -> String {
        if self.ip.contains(':') && !self.ip.starts_with('[') {
            format!("[{}]:{}", self.ip, self.port)
        } else {
            format!("{}:{}", self.ip, self.port)
        }
    }
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: BufReader<Body>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn text(mut self) -> io::Result<String> {
        let mut s = String::new();
        self.body.read_to_string(&mut s)?;
        Ok(s)
    }
}

// Not ErrorKind::Interrupted: std's read_line/read_until silently retry on that kind, which would spin forever.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

pub fn cancelled() -> io::Error {
    io::Error::other(Cancelled)
}

pub fn is_cancelled(e: &io::Error) -> bool {
    e.get_ref().map(|x| x.is::<Cancelled>()).unwrap_or(false)
}

// The socket, with polling reads so `cancel` is seen while the server is quiet (e.g. reading a long prompt).
pub struct Conn {
    s: TcpStream,
    cancel: Arc<AtomicBool>,
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            match self.s.read(buf) {
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                r => return r,
            }
        }
    }
}

enum Framing {
    Length(u64),
    Chunked { left: u64, done: bool },
    UntilClose,
}

pub struct Body {
    r: BufReader<Conn>,
    framing: Framing,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

impl Read for Body {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        match &mut self.framing {
            Framing::UntilClose => self.r.read(buf),
            Framing::Length(left) => {
                if *left == 0 {
                    return Ok(0);
                }
                let max = (*left).min(buf.len() as u64) as usize;
                let n = self.r.read(&mut buf[..max])?;
                if n == 0 {
                    return Err(bad("connection closed before the end of the body"));
                }
                *left -= n as u64;
                Ok(n)
            }
            Framing::Chunked { left, done } => {
                if *done {
                    return Ok(0);
                }
                if *left == 0 {
                    // chunk header: hex size, optional ";ext", CRLF
                    let mut line = String::new();
                    if self.r.read_line(&mut line)? == 0 {
                        return Err(bad("connection closed inside a chunked body"));
                    }
                    let hex = line.trim().split(';').next().unwrap_or("").trim();
                    let size = u64::from_str_radix(hex, 16).map_err(|_| bad("bad chunk size"))?;
                    if size == 0 {
                        // trailers until the empty line
                        loop {
                            let mut t = String::new();
                            if self.r.read_line(&mut t)? == 0 || t.trim().is_empty() {
                                break;
                            }
                        }
                        *done = true;
                        return Ok(0);
                    }
                    *left = size;
                }
                let max = (*left).min(buf.len() as u64) as usize;
                let n = self.r.read(&mut buf[..max])?;
                if n == 0 {
                    return Err(bad("connection closed inside a chunk"));
                }
                *left -= n as u64;
                if *left == 0 {
                    let mut crlf = [0u8; 2];
                    self.r.read_exact(&mut crlf)?;
                    if &crlf != b"\r\n" {
                        return Err(bad("chunk not followed by CRLF"));
                    }
                }
                Ok(n)
            }
        }
    }
}

pub fn request(
    ep: &Endpoint,
    method: &str,
    path: &str,
    body: Option<&str>,
    cancel: Arc<AtomicBool>,
) -> io::Result<Response> {
    let host = ep.host();
    let addr = host
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("cannot resolve {}", host)))?;
    let s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(Duration::from_millis(200)))?;
    s.set_write_timeout(Some(Duration::from_secs(30)))?;

    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: hurairah\r\nAccept: */*\r\nConnection: close\r\n",
        method, path, host
    );
    if let Some(k) = &ep.key {
        head.push_str(&format!("Authorization: Bearer {}\r\n", k));
    }
    if let Some(b) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
    }
    head.push_str("\r\n");
    let mut w = &s;
    w.write_all(head.as_bytes())?;
    if let Some(b) = body {
        w.write_all(b.as_bytes())?;
    }
    w.flush()?;

    let mut r = BufReader::new(Conn { s, cancel });
    let (status, headers) = loop {
        let (status, headers) = read_head(&mut r)?;
        if !(100..200).contains(&status) {
            break (status, headers);
        }
        // 1xx (e.g. 100 Continue): skip and read the real head
    };

    let get = |n: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.clone());
    let framing = if method == "HEAD" || status == 204 || status == 304 {
        Framing::Length(0)
    } else if get("transfer-encoding").map(|v| v.to_ascii_lowercase().contains("chunked")).unwrap_or(false) {
        Framing::Chunked { left: 0, done: false }
    } else if let Some(n) = get("content-length") {
        Framing::Length(n.trim().parse().map_err(|_| bad("bad Content-Length"))?)
    } else {
        Framing::UntilClose
    };
    Ok(Response { status, headers, body: BufReader::new(Body { r, framing }) })
}

const MAX_HEAD: usize = 64 * 1024;

fn read_head(r: &mut BufReader<Conn>) -> io::Result<(u16, Vec<(String, String)>)> {
    let mut line = String::new();
    if r.read_line(&mut line)? == 0 {
        return Err(bad("server closed the connection without a reply"));
    }
    // "HTTP/1.1 200 OK"
    let mut parts = line.split_whitespace();
    let proto = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/") {
        return Err(bad("not an HTTP reply"));
    }
    let status: u16 = parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| bad("bad status line"))?;
    let mut headers = Vec::new();
    let mut total = line.len();
    loop {
        let mut h = String::new();
        let n = r.read_line(&mut h)?;
        total += n;
        if n == 0 || total > MAX_HEAD {
            return Err(bad("bad or too long reply headers"));
        }
        let h = h.trim_end_matches(['\r', '\n']);
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Ok((status, headers))
}

// Server-sent events: returns the data of the next event (its "data:" lines joined by \n),
// or None at the end of the stream. Comments (":" lines, used as keep-alive pings) are skipped.
pub fn next_event<R: BufRead>(r: &mut R) -> io::Result<Option<String>> {
    let mut data: Option<String> = None;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 {
            return Ok(data); // stream ended; flush a last event without its blank line
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if data.is_some() {
                return Ok(data);
            }
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        if field == "data" {
            match &mut data {
                Some(d) => {
                    d.push('\n');
                    d.push_str(value);
                }
                None => data = Some(value.to_string()),
            }
        }
        // "event", "id", "retry": not used by the chat completions stream
    }
}
