// A small web server on 127.0.0.1 and the real curl.
use hurairah::research::fetch::{self, FetchError, Fetcher};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

fn serve() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    thread::spawn(move || {
        for s in l.incoming() {
            let mut s = match s {
                Ok(s) => s,
                Err(_) => continue,
            };
            thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut first = String::new();
                r.read_line(&mut first).unwrap();
                let mut ua = String::new();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap() == 0 || h == "\r\n" {
                        break;
                    }
                    if h.to_ascii_lowercase().starts_with("user-agent:") {
                        ua = h[11..].trim().to_string();
                    }
                }
                let path = first.split(' ').nth(1).unwrap_or("/").to_string();
                let _ = match path.as_str() {
                    "/a" => write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"),
                    "/ua" => write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", ua.len(), ua),
                    "/redir" => write!(s, "HTTP/1.1 302 Found\r\nLocation: /a\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                    "/missing" => write!(s, "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno"),
                    "/big" => {
                        // no length given: only the size watch can stop it
                        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n");
                        let chunk = vec![b'x'; 64 * 1024];
                        for _ in 0..200 {
                            if s.write_all(&chunk).is_err() {
                                break;
                            }
                        }
                        Ok(())
                    }
                    "/slow" => {
                        thread::sleep(Duration::from_secs(10));
                        Ok(())
                    }
                    _ => write!(s, "HTTP/1.1 500 Oops\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                };
            });
        }
    });
    addr
}

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-fetch-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn fetch_with_curl() {
    if !fetch::have("curl") {
        eprintln!("curl not found, skipped");
        return;
    }
    let base = serve();
    let d = dir("main");
    let no = AtomicBool::new(false);
    let mut f = Fetcher::with_gap(Duration::from_millis(0));

    let r = f.get(&format!("{}/a", base), &d.join("a"), 1000, 10, &[], &no).unwrap();
    assert_eq!((r.status, r.ctype.as_str(), r.size), (200, "text/html", 5));
    assert_eq!(std::fs::read_to_string(&r.path).unwrap(), "hello");

    let r = f.get(&format!("{}/redir", base), &d.join("r"), 1000, 10, &[], &no).unwrap();
    assert_eq!(r.status, 200);
    assert!(r.url.ends_with("/a"), "{}", r.url);

    let r = f.get(&format!("{}/missing", base), &d.join("m"), 1000, 10, &[], &no).unwrap();
    assert_eq!(r.status, 404);

    let r = f.get(&format!("{}/ua", base), &d.join("u"), 1000, 10, &[], &no).unwrap();
    assert_eq!(std::fs::read_to_string(&r.path).unwrap(), fetch::UA);

    // 12MB with no length against a 1MB cap
    assert_eq!(f.get(&format!("{}/big", base), &d.join("b"), 1 << 20, 30, &[], &no), Err(FetchError::TooBig));
    assert!(!d.join("b").exists());

    assert!(matches!(f.get("ftp://x/y", &d.join("x"), 10, 10, &[], &no), Err(FetchError::Failed(_))));
    assert!(matches!(f.get("http://127.0.0.1:1/", &d.join("x"), 10, 10, &[], &no), Err(FetchError::Failed(_))));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn cancel_and_pacing() {
    if !fetch::have("curl") {
        return;
    }
    let base = serve();
    let d = dir("cancel");
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        c2.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let mut f = Fetcher::default();
    let t = Instant::now();
    assert_eq!(f.get(&format!("{}/slow", base), &d.join("s"), 1000, 30, &[], &cancel), Err(FetchError::Cancelled));
    assert!(t.elapsed() < Duration::from_secs(3));

    // the second request to the same host waits for the gap
    let no = AtomicBool::new(false);
    let mut f = Fetcher::with_gap(Duration::from_millis(700));
    let t = Instant::now();
    f.get(&format!("{}/a", base), &d.join("1"), 1000, 10, &[], &no).unwrap();
    f.get(&format!("{}/a", base), &d.join("2"), 1000, 10, &[], &no).unwrap();
    assert!(t.elapsed() >= Duration::from_millis(700));
    let _ = std::fs::remove_dir_all(d);
}
