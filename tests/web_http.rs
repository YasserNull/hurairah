// The web server's HTTP: requests read from a stream, keep-alive, limits, responses and events.
use hurairah::web::http::*;
use std::io::{Cursor, Read, Write};

// a stream that gives its input in small pieces (as a socket may) and keeps what is written
struct Pieces {
    input: Vec<u8>,
    at: usize,
    step: usize,
    written: Vec<u8>,
}

impl Read for Pieces {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = self.step.min(b.len()).min(self.input.len() - self.at);
        b[..n].copy_from_slice(&self.input[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Write for Pieces {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.written.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn conn(s: &str, step: usize) -> Conn<Pieces> {
    Conn::new(Pieces { input: s.as_bytes().to_vec(), at: 0, step, written: vec![] })
}

#[test]
fn reads_a_get_with_query_headers_and_cookie() {
    let mut c = conn("GET /events?since=12&x=a%20b+c HTTP/1.1\r\nHost: h\r\nCookie: a=1; hurairah=tok; z=3\r\n\r\n", 3);
    let r = c.read_request().unwrap().unwrap();
    assert_eq!(r.method, "GET");
    assert_eq!(r.path, "/events");
    assert_eq!(r.param("since").as_deref(), Some("12"));
    assert_eq!(r.param("x").as_deref(), Some("a b c"));
    assert_eq!(r.header("HOST"), Some("h"));
    assert_eq!(r.cookie("hurairah").as_deref(), Some("tok"));
    assert_eq!(r.cookie("nope"), None);
    assert!(r.keep_alive());
    assert_eq!(c.read_request().unwrap(), None);
}

#[test]
fn two_requests_on_one_connection_with_bodies() {
    let mut c = conn("POST /send HTTP/1.1\r\nContent-Length: 5\r\n\r\nhelloPOST /stop HTTP/1.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}", 7);
    let a = c.read_request().unwrap().unwrap();
    assert_eq!((a.path.as_str(), a.body.as_slice()), ("/send", &b"hello"[..]));
    let b = c.read_request().unwrap().unwrap();
    assert_eq!((b.path.as_str(), b.body.as_slice()), ("/stop", &b"{}"[..]));
    assert!(!b.keep_alive());
    assert_eq!(c.read_request().unwrap(), None);
}

#[test]
fn refuses_what_it_does_not_take() {
    assert!(conn("GET / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n", 100).read_request().is_err());
    assert!(conn(&format!("POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n", MAX_BODY + 1), 100).read_request().is_err());
    assert!(conn("GARBAGE\r\n\r\n", 100).read_request().is_err());
    assert!(conn("GET / HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc", 100).read_request().is_err());
    let big = format!("GET / HTTP/1.1\r\nX: {}\r\n", "a".repeat(MAX_HEAD + 10));
    assert!(conn(&big, 4096).read_request().is_err());
}

#[test]
fn url_decode_keeps_bad_escapes() {
    assert_eq!(url_decode("%D9%87%D8%B1"), "هر");
    assert_eq!(url_decode("100%"), "100%");
    assert_eq!(url_decode("%zz"), "%zz");
}

#[test]
fn responses_carry_length_and_safe_headers() {
    let r = String::from_utf8(response(200, "text/plain", &[("Set-Cookie", "a=b".into())], b"hi", false)).unwrap();
    assert!(r.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(r.contains("Content-Length: 2\r\n"));
    assert!(r.contains("Cache-Control: no-store\r\n"));
    assert!(r.contains("X-Frame-Options: DENY\r\n"));
    assert!(r.contains("Set-Cookie: a=b\r\n"));
    assert!(r.contains("Connection: close\r\n\r\nhi"));
    let mut w = Cursor::new(Vec::new());
    write_response(&mut w, 404, "text/plain", &[], b"", true).unwrap();
    assert!(String::from_utf8(w.into_inner()).unwrap().contains("404 Not Found"));
}

#[test]
fn events_split_lines_into_data_lines() {
    assert_eq!(sse_event(7, "text", "a\nb\r\n"), "id: 7\nevent: text\ndata: a\ndata: b\ndata: \n\n");
    assert!(String::from_utf8(sse_head()).unwrap().contains("text/event-stream"));
}
