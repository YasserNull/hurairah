use hurairah::http::{is_cancelled, next_event, request, Endpoint};
use std::io::{BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

// A one-shot server: reads the request head (and body by Content-Length), returns it, writes `reply`.
fn serve(reply: Vec<u8>) -> (Endpoint, thread::JoinHandle<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut got = Vec::new();
        let mut b = [0u8; 4096];
        loop {
            let n = s.read(&mut b).unwrap();
            got.extend_from_slice(&b[..n]);
            let t = String::from_utf8_lossy(&got).to_string();
            if let Some(i) = t.find("\r\n\r\n") {
                let len = t.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map(|v| v.parse::<usize>().unwrap()).unwrap_or(0);
                if got.len() >= i + 4 + len {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        s.write_all(&reply).unwrap();
        String::from_utf8_lossy(&got).to_string()
    });
    (Endpoint { ip: "127.0.0.1".into(), port, key: Some("k1".into()) }, h)
}

fn flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[test]
fn content_length_and_request_shape() {
    let (ep, h) = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhelloEXTRA".to_vec());
    let r = request(&ep, "POST", "/v1/x", Some("{\"a\":1}"), flag()).unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.text().unwrap(), "hello");
    let req = h.join().unwrap();
    assert!(req.starts_with("POST /v1/x HTTP/1.1\r\n"));
    assert!(req.contains(&format!("Host: 127.0.0.1:{}\r\n", ep.port)));
    assert!(req.contains("Authorization: Bearer k1\r\n"));
    assert!(req.contains("Connection: close\r\n"));
    assert!(req.ends_with("\r\n\r\n{\"a\":1}"));
}

#[test]
fn chunked() {
    let (ep, _h) = serve(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n7;x=y\r\n, world\r\n0\r\nTrailer: a\r\n\r\n".to_vec());
    let r = request(&ep, "GET", "/", None, flag()).unwrap();
    assert_eq!(r.text().unwrap(), "hello, world");
}

#[test]
fn until_close_and_100_continue() {
    let (ep, _h) = serve(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 404 Not Found\r\nX-A: b\r\n\r\nno such page".to_vec());
    let r = request(&ep, "GET", "/", None, flag()).unwrap();
    assert_eq!(r.status, 404);
    assert_eq!(r.header("x-a"), Some("b"));
    assert_eq!(r.text().unwrap(), "no such page");
}

#[test]
fn truncated_bodies_are_errors() {
    let (ep, _h) = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nshort".to_vec());
    assert!(request(&ep, "GET", "/", None, flag()).unwrap().text().is_err());
    let (ep, _h) = serve(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\nabc".to_vec());
    assert!(request(&ep, "GET", "/", None, flag()).unwrap().text().is_err());
}

#[test]
fn sse_events() {
    let src = ": ping\n\ndata: {\"a\":1}\n\ndata: line1\r\ndata:line2\r\n\r\nevent: x\nid: 3\n\n\ndata: [DONE]";
    let mut r = BufReader::new(src.as_bytes());
    assert_eq!(next_event(&mut r).unwrap().as_deref(), Some("{\"a\":1}"));
    assert_eq!(next_event(&mut r).unwrap().as_deref(), Some("line1\nline2"));
    assert_eq!(next_event(&mut r).unwrap().as_deref(), Some("[DONE]"));
    assert_eq!(next_event(&mut r).unwrap(), None);
}

#[test]
fn cancel_stops_a_silent_server() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let _h = thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: 1\n\n").unwrap();
        thread::sleep(Duration::from_secs(5)); // then silence, like a long prompt read
    });
    let ep = Endpoint { ip: "127.0.0.1".into(), port, key: None };
    let c = flag();
    let mut r = request(&ep, "GET", "/", None, c.clone()).unwrap();
    assert_eq!(next_event(&mut r.body).unwrap().as_deref(), Some("1"));
    let c2 = c.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        c2.store(true, Ordering::Relaxed);
    });
    let t = Instant::now();
    let e = next_event(&mut r.body).unwrap_err();
    assert!(is_cancelled(&e));
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[test]
fn ipv6_host() {
    let ep = Endpoint { ip: "::1".into(), port: 8080, key: None };
    assert_eq!(ep.host(), "[::1]:8080");
}

#[test]
fn connection_refused() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // freed at once
    let ep = Endpoint { ip: "127.0.0.1".into(), port, key: None };
    assert!(request(&ep, "GET", "/", None, flag()).is_err());
}
