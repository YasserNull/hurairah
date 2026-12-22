// The TLS 1.3 server against real clients: curl and openssl (skipped where they are not installed).
use hurairah::web::cert::{make_ca, make_leaf, pem};
use hurairah::web::crypto::p256::Key;
use hurairah::web::http::{write_response, Conn};
use hurairah::web::tls::{accept, Identity};
use std::io::Write;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().map(|o| o.status.success()).unwrap_or(false) || Command::new(tool).arg("version").output().map(|o| o.status.success()).unwrap_or(false)
}

// a server that answers every request on every connection with the request's path; returns (port, ca file)
fn server(tag: &str) -> (u16, PathBuf) {
    let ca = Key::generate().unwrap();
    let leaf = Key::generate().unwrap();
    let ca_der = make_ca(&ca).unwrap();
    let leaf_der = make_leaf(&leaf, &ca, &[Ipv4Addr::new(127, 0, 0, 1)]).unwrap();
    let dir = std::env::temp_dir().join(format!("hurairah-tls-{}-{}", tag, std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ca_file = dir.join("ca.pem");
    std::fs::write(&ca_file, pem(&ca_der)).unwrap();
    let id = Arc::new(Identity { chain: vec![leaf_der, ca_der], key: leaf });
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            let id = id.clone();
            thread::spawn(move || {
                let tls = match accept(s, &id) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("handshake: {}", e);
                        return;
                    }
                };
                let mut c = Conn::new(tls);
                while let Ok(Some(r)) = c.read_request() {
                    let body = format!("path={} body={}", r.path, String::from_utf8_lossy(&r.body));
                    if write_response(&mut c.stream, 200, "text/plain", &[], body.as_bytes(), r.keep_alive()).is_err() || !r.keep_alive() {
                        break;
                    }
                }
                c.stream.close();
            });
        }
    });
    (port, ca_file)
}

#[test]
fn curl_gets_a_page_and_trusts_the_chain() {
    if !have("curl") {
        eprintln!("curl not installed: skipped");
        return;
    }
    let (port, ca) = server("curl");
    let url = format!("https://127.0.0.1:{}/hello", port);
    let o = Command::new("curl").args(["-sS", "--tlsv1.3", "--cacert"]).arg(&ca).arg(&url).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "path=/hello body=");
    // two requests on one connection, and a larger body both ways
    let big = "x".repeat(40000);
    let o = Command::new("curl").args(["-sS", "--cacert"]).arg(&ca).args(["--data-binary", &big]).arg(&url).arg(format!("https://127.0.0.1:{}/second", port)).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.starts_with("path=/hello body=xxx"), "{}", &out[..60.min(out.len())]);
    assert!(out.contains(&format!("{}path=/second", "x")), "second request missing");
    // without the authority, curl refuses
    let o = Command::new("curl").args(["-sS"]).arg(&url).output().unwrap();
    assert!(!o.status.success());
}

fn s_client(port: u16, ca: &PathBuf, extra: &[&str]) -> (bool, String) {
    let mut c = Command::new("openssl")
        .args(["s_client", "-connect", &format!("127.0.0.1:{}", port), "-tls1_3", "-verify_return_error", "-CAfile"])
        .arg(ca)
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.as_mut().unwrap().write_all(b"GET /via-openssl HTTP/1.1\r\nConnection: close\r\n\r\n").unwrap();
    let o = c.wait_with_output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

#[test]
fn openssl_handshakes_with_and_without_a_retry() {
    if !have("openssl") {
        eprintln!("openssl not installed: skipped");
        return;
    }
    let (port, ca) = server("openssl");
    let (ok, out) = s_client(port, &ca, &["-ign_eof"]);
    assert!(ok, "{}", out);
    assert!(out.contains("Verify return code: 0 (ok)"), "{}", out);
    assert!(out.contains("TLS_CHACHA20_POLY1305_SHA256"), "{}", out);
    assert!(out.contains("path=/via-openssl"), "{}", out);
    // P-256 offered first: the server asks again for X25519 (HelloRetryRequest)
    let (ok, out) = s_client(port, &ca, &["-ign_eof", "-groups", "P-256:X25519"]);
    assert!(ok, "{}", out);
    assert!(out.contains("path=/via-openssl"), "{}", out);
    // only P-256: no common group, refused
    let (ok, _) = s_client(port, &ca, &["-groups", "P-256"]);
    assert!(!ok);
    // only AES suites: refused
    let (ok, _) = s_client(port, &ca, &["-ciphersuites", "TLS_AES_128_GCM_SHA256"]);
    assert!(!ok);
}
