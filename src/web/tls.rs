// A TLS 1.3 server (RFC 8446), only what the web page needs: TLS_CHACHA20_POLY1305_SHA256, X25519 (with a
// HelloRetryRequest when the browser sent another group first), an ECDSA P-256 certificate, no session
// resumption, no early data, no client certificates. The stream it gives reads and writes plain bytes, so the
// HTTP side does not know whether it is encrypted.

use super::crypto::chacha;
use super::crypto::p256::{self, Key};
use super::crypto::rand;
use super::crypto::sha256::{expand_label, hkdf_extract, hmac, same, sha256, Sha256};
use super::crypto::x25519;
use std::io::{self, Read, Write};

const CHACHA_SUITE: u16 = 0x1303;
const X25519: u16 = 0x001d;
const ECDSA_P256_SHA256: u16 = 0x0403;
const TLS13: u16 = 0x0304;
const MAX_PLAIN: usize = 16384;
const HRR_RANDOM: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91, 0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

// alerts (RFC 8446 6)
const ALERT_CLOSE: u8 = 0;
const ALERT_UNEXPECTED: u8 = 10;
const ALERT_BAD_MAC: u8 = 20;
const ALERT_OVERFLOW: u8 = 22;
const ALERT_HANDSHAKE: u8 = 40;
const ALERT_ILLEGAL: u8 = 47;
const ALERT_DECODE: u8 = 50;
const ALERT_DECRYPT: u8 = 51;
const ALERT_VERSION: u8 = 70;
const ALERT_MISSING_EXT: u8 = 109;

pub struct Identity {
    pub chain: Vec<Vec<u8>>, // the server's certificate first, then the authority's
    pub key: Key,            // the server certificate's key
}

#[derive(Debug)]
pub struct TlsError {
    pub alert: u8,
    pub why: String,
}

impl std::fmt::Display for TlsError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "tls: {}", self.why)
    }
}

fn err<T>(alert: u8, why: impl Into<String>) -> Result<T, TlsError> {
    Err(TlsError { alert, why: why.into() })
}

struct Dir {
    secret: [u8; 32],
    key: [u8; 32],
    iv: [u8; 12],
    seq: u64,
}

impl Dir {
    fn new(secret: &[u8]) -> Dir {
        let mut d = Dir { secret: [0; 32], key: [0; 32], iv: [0; 12], seq: 0 };
        d.secret.copy_from_slice(secret);
        d.key.copy_from_slice(&expand_label(secret, "key", &[], 32));
        d.iv.copy_from_slice(&expand_label(secret, "iv", &[], 12));
        d
    }

    fn nonce(&self) -> [u8; 12] {
        let mut n = self.iv;
        for (i, b) in self.seq.to_be_bytes().iter().enumerate() {
            n[4 + i] ^= b;
        }
        n
    }

    // KeyUpdate: the next generation of this direction's secret
    fn update(&mut self) {
        let next = expand_label(&self.secret, "traffic upd", &[], 32);
        *self = Dir::new(&next);
    }
}

// ---------- reading bytes ----------

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Reader<'a> {
        Reader { b, at: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], TlsError> {
        if self.at + n > self.b.len() {
            return err(ALERT_DECODE, "message cut short");
        }
        let s = &self.b[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, TlsError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, TlsError> {
        let s = self.take(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }
    fn vec8(&mut self) -> Result<&'a [u8], TlsError> {
        let n = self.u8()? as usize;
        self.take(n)
    }
    fn vec16(&mut self) -> Result<&'a [u8], TlsError> {
        let n = self.u16()? as usize;
        self.take(n)
    }
    fn done(&self) -> bool {
        self.at == self.b.len()
    }
}

// ---------- the ClientHello ----------

#[derive(Default, Debug)]
struct Hello {
    session_id: Vec<u8>,
    chacha: bool,
    tls13: bool,
    groups: Vec<u16>,
    x25519_share: Option<[u8; 32]>,
    key_share_sent: bool,
    sig_ecdsa: bool,
    sig_sent: bool,
    alpn_http1: bool,
}

fn parse_hello(body: &[u8]) -> Result<Hello, TlsError> {
    let mut r = Reader::new(body);
    let mut h = Hello::default();
    r.take(2)?; // legacy_version
    r.take(32)?; // random
    let sid = r.vec8()?;
    if sid.len() > 32 {
        return err(ALERT_ILLEGAL, "session id too long");
    }
    h.session_id = sid.to_vec();
    let suites = r.vec16()?;
    for c in suites.chunks(2) {
        if c.len() == 2 && u16::from_be_bytes([c[0], c[1]]) == CHACHA_SUITE {
            h.chacha = true;
        }
    }
    let comp = r.vec8()?;
    if comp != [0] {
        return err(ALERT_ILLEGAL, "compression offered");
    }
    let exts = r.vec16()?;
    let mut e = Reader::new(exts);
    while !e.done() {
        let typ = e.u16()?;
        let data = e.vec16()?;
        let mut d = Reader::new(data);
        match typ {
            43 => {
                let v = d.vec8()?;
                h.tls13 = v.chunks(2).any(|c| c.len() == 2 && u16::from_be_bytes([c[0], c[1]]) == TLS13);
            }
            10 => {
                let g = d.vec16()?;
                h.groups = g.chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            }
            51 => {
                h.key_share_sent = true;
                let shares = d.vec16()?;
                let mut s = Reader::new(shares);
                while !s.done() {
                    let g = s.u16()?;
                    let k = s.vec16()?;
                    if g == X25519 && k.len() == 32 {
                        let mut a = [0u8; 32];
                        a.copy_from_slice(k);
                        h.x25519_share = Some(a);
                    }
                }
            }
            13 => {
                h.sig_sent = true;
                let s = d.vec16()?;
                h.sig_ecdsa = s.chunks(2).any(|c| c.len() == 2 && u16::from_be_bytes([c[0], c[1]]) == ECDSA_P256_SHA256);
            }
            16 => {
                let list = d.vec16()?;
                let mut l = Reader::new(list);
                while !l.done() {
                    if l.vec8()? == b"http/1.1" {
                        h.alpn_http1 = true;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(h)
}

// ---------- writing messages ----------

fn u16b(v: usize) -> [u8; 2] {
    (v as u16).to_be_bytes()
}

fn u24b(v: usize) -> [u8; 3] {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

fn handshake(typ: u8, body: &[u8]) -> Vec<u8> {
    let mut m = vec![typ];
    m.extend_from_slice(&u24b(body.len()));
    m.extend_from_slice(body);
    m
}

fn ext(typ: u16, data: &[u8]) -> Vec<u8> {
    let mut e = typ.to_be_bytes().to_vec();
    e.extend_from_slice(&u16b(data.len()));
    e.extend_from_slice(data);
    e
}

fn server_hello(random: &[u8; 32], session_id: &[u8], key_share: &[u8]) -> Vec<u8> {
    let mut b = vec![0x03, 0x03];
    b.extend_from_slice(random);
    b.push(session_id.len() as u8);
    b.extend_from_slice(session_id);
    b.extend_from_slice(&CHACHA_SUITE.to_be_bytes());
    b.push(0);
    let exts = [ext(43, &TLS13.to_be_bytes()), ext(51, key_share)].concat();
    b.extend_from_slice(&u16b(exts.len()));
    b.extend_from_slice(&exts);
    handshake(2, &b)
}

// ---------- the stream ----------

pub struct TlsStream<S> {
    s: S,
    rd: Dir,
    wr: Dir,
    plain: Vec<u8>, // application data read and not yet taken
    eof: bool,
}

fn record(typ: u8, body: &[u8]) -> Vec<u8> {
    let mut r = vec![typ, 0x03, 0x03];
    r.extend_from_slice(&u16b(body.len()));
    r.extend_from_slice(body);
    r
}

fn read_record<S: Read>(s: &mut S) -> Result<(u8, Vec<u8>), TlsError> {
    let mut h = [0u8; 5];
    read_exact(s, &mut h)?;
    let len = u16::from_be_bytes([h[3], h[4]]) as usize;
    if len > MAX_PLAIN + 256 {
        return err(ALERT_OVERFLOW, "record too large");
    }
    let mut body = vec![0u8; len];
    read_exact(s, &mut body)?;
    Ok((h[0], body))
}

fn read_exact<S: Read>(s: &mut S, b: &mut [u8]) -> Result<(), TlsError> {
    s.read_exact(b).map_err(|e| TlsError { alert: ALERT_CLOSE, why: if e.kind() == io::ErrorKind::UnexpectedEof { "closed by the other side".into() } else { e.to_string() } })
}

fn seal(d: &mut Dir, typ: u8, content: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(content.len() + 17);
    inner.extend_from_slice(content);
    inner.push(typ);
    let len = inner.len() + 16;
    let aad = [23, 0x03, 0x03, (len >> 8) as u8, len as u8];
    let nonce = d.nonce();
    chacha::seal(&d.key, &nonce, &aad, &mut inner);
    d.seq += 1;
    record(23, &inner)
}

// (inner type, content) of an encrypted record
fn open(d: &mut Dir, typ: u8, body: Vec<u8>) -> Result<(u8, Vec<u8>), TlsError> {
    if typ != 23 {
        return err(ALERT_UNEXPECTED, format!("plain record of type {} after the keys", typ));
    }
    if body.len() > MAX_PLAIN + 256 {
        return err(ALERT_OVERFLOW, "record too large");
    }
    let aad = [23, 0x03, 0x03, (body.len() >> 8) as u8, body.len() as u8];
    let nonce = d.nonce();
    let mut b = body;
    if !chacha::open(&d.key, &nonce, &aad, &mut b) {
        return err(ALERT_BAD_MAC, "record failed its check");
    }
    d.seq += 1;
    while b.last() == Some(&0) {
        b.pop();
    }
    let t = match b.pop() {
        Some(t) => t,
        None => return err(ALERT_UNEXPECTED, "record with no type"),
    };
    if b.len() > MAX_PLAIN {
        return err(ALERT_OVERFLOW, "record too large");
    }
    Ok((t, b))
}

// handshake messages from records: the next whole message (type, whole message bytes)
struct Messages {
    buf: Vec<u8>,
}

impl Messages {
    fn next(&mut self) -> Option<(u8, Vec<u8>)> {
        if self.buf.len() < 4 {
            return None;
        }
        let n = ((self.buf[1] as usize) << 16) | ((self.buf[2] as usize) << 8) | self.buf[3] as usize;
        if self.buf.len() < 4 + n {
            return None;
        }
        let m: Vec<u8> = self.buf.drain(..4 + n).collect();
        Some((m[0], m))
    }
}

fn send_alert<S: Write>(s: &mut S, keys: Option<&mut Dir>, alert: u8) {
    let level = if alert == ALERT_CLOSE { 1 } else { 2 };
    let rec = match keys {
        Some(d) => seal(d, 21, &[level, alert]),
        None => record(21, &[level, alert]),
    };
    let _ = s.write_all(&rec);
    let _ = s.flush();
}

// the next plaintext handshake message before the keys (ChangeCipherSpec skipped)
fn plain_message<S: Read>(s: &mut S, m: &mut Messages) -> Result<(u8, Vec<u8>), TlsError> {
    loop {
        if let Some(x) = m.next() {
            return Ok(x);
        }
        let (t, body) = read_record(s)?;
        match t {
            22 => m.buf.extend_from_slice(&body),
            21 => return err(ALERT_CLOSE, format!("the browser sent alert {}", body.get(1).copied().unwrap_or(0))),
            20 => {}
            _ => return err(ALERT_UNEXPECTED, format!("record of type {} in the hello", t)),
        }
        if m.buf.len() > 64 * 1024 {
            return err(ALERT_DECODE, "hello too large");
        }
    }
}

// the server side of a handshake on `s`; on failure an alert is sent where it can be
pub fn accept<S: Read + Write>(mut s: S, id: &Identity) -> Result<TlsStream<S>, TlsError> {
    let mut hs_keys: Option<Dir> = None;
    match handshake_inner(&mut s, id, &mut hs_keys) {
        Ok((rd, wr)) => Ok(TlsStream { s, rd, wr, plain: Vec::new(), eof: false }),
        Err(e) => {
            if e.alert != ALERT_CLOSE {
                send_alert(&mut s, hs_keys.as_mut(), e.alert);
            }
            Err(e)
        }
    }
}

fn handshake_inner<S: Read + Write>(s: &mut S, id: &Identity, hs_keys: &mut Option<Dir>) -> Result<(Dir, Dir), TlsError> {
    let mut msgs = Messages { buf: Vec::new() };
    let mut transcript = Sha256::new();
    let (t, ch) = plain_message(s, &mut msgs)?;
    if t != 1 {
        return err(ALERT_UNEXPECTED, "the first message is not a ClientHello");
    }
    let mut hello = parse_hello(&ch[4..])?;
    if !hello.tls13 {
        return err(ALERT_VERSION, "the browser does not offer TLS 1.3");
    }
    if !hello.chacha {
        return err(ALERT_HANDSHAKE, "the browser does not offer ChaCha20-Poly1305");
    }
    if !hello.sig_sent || !hello.key_share_sent {
        return err(ALERT_MISSING_EXT, "signature algorithms or key share missing");
    }
    if !hello.sig_ecdsa {
        return err(ALERT_HANDSHAKE, "the browser does not take ECDSA P-256 signatures");
    }
    let mut ccs_sent = false;
    let middlebox = !hello.session_id.is_empty();
    transcript.update(&ch);
    if hello.x25519_share.is_none() {
        if !hello.groups.contains(&X25519) {
            return err(ALERT_HANDSHAKE, "the browser does not offer X25519");
        }
        // HelloRetryRequest: ask for an X25519 share; the transcript starts again from the first hello's hash
        let h1 = transcript.finish();
        transcript = Sha256::new();
        transcript.update(&handshake(254, &h1));
        let hrr = server_hello(&HRR_RANDOM, &hello.session_id, &X25519.to_be_bytes());
        transcript.update(&hrr);
        let mut out = record(22, &hrr);
        if middlebox {
            out.extend_from_slice(&record(20, &[1]));
            ccs_sent = true;
        }
        s.write_all(&out).map_err(|e| TlsError { alert: ALERT_CLOSE, why: e.to_string() })?;
        let (t, ch2) = plain_message(s, &mut msgs)?;
        if t != 1 {
            return err(ALERT_UNEXPECTED, "no second ClientHello");
        }
        let h2 = parse_hello(&ch2[4..])?;
        if h2.x25519_share.is_none() || !h2.chacha || !h2.tls13 || h2.session_id != hello.session_id {
            return err(ALERT_ILLEGAL, "the second ClientHello does not answer the retry");
        }
        transcript.update(&ch2);
        hello = h2;
    }
    if !msgs.buf.is_empty() {
        return err(ALERT_UNEXPECTED, "data after the ClientHello before the keys");
    }
    let client_pub = hello.x25519_share.expect("checked above");
    let secret = rand::bytes::<32>().map_err(|e| TlsError { alert: ALERT_HANDSHAKE, why: format!("random bytes: {}", e) })?;
    let shared = x25519::x25519(&secret, &client_pub);
    if shared == [0u8; 32] {
        return err(ALERT_ILLEGAL, "bad X25519 share");
    }
    let random = rand::bytes::<32>().map_err(|e| TlsError { alert: ALERT_HANDSHAKE, why: format!("random bytes: {}", e) })?;
    let mut ks = X25519.to_be_bytes().to_vec();
    ks.extend_from_slice(&u16b(32));
    ks.extend_from_slice(&x25519::public(&secret));
    let sh = server_hello(&random, &hello.session_id, &ks);
    transcript.update(&sh);
    let mut out = record(22, &sh);
    if middlebox && !ccs_sent {
        out.extend_from_slice(&record(20, &[1]));
    }

    // key schedule (RFC 8446 7.1), no PSK
    let early = hkdf_extract(&[0u8; 32], &[0u8; 32]);
    let derived = expand_label(&early, "derived", &sha256(b""), 32);
    let hs = hkdf_extract(&derived, &shared);
    let th = transcript.clone().finish();
    let c_hs = expand_label(&hs, "c hs traffic", &th, 32);
    let s_hs = expand_label(&hs, "s hs traffic", &th, 32);
    let mut wr = Dir::new(&s_hs);
    let mut rd = Dir::new(&c_hs);

    // EncryptedExtensions, Certificate, CertificateVerify, Finished
    let ee_exts = if hello.alpn_http1 {
        let mut proto = vec![8u8];
        proto.extend_from_slice(b"http/1.1");
        let mut list = u16b(proto.len()).to_vec();
        list.extend_from_slice(&proto);
        ext(16, &list)
    } else {
        Vec::new()
    };
    let mut ee_body = u16b(ee_exts.len()).to_vec();
    ee_body.extend_from_slice(&ee_exts);
    let ee = handshake(8, &ee_body);
    transcript.update(&ee);

    let mut list = Vec::new();
    for c in &id.chain {
        list.extend_from_slice(&u24b(c.len()));
        list.extend_from_slice(c);
        list.extend_from_slice(&[0, 0]);
    }
    let mut cert_body = vec![0u8];
    cert_body.extend_from_slice(&u24b(list.len()));
    cert_body.extend_from_slice(&list);
    let cert = handshake(11, &cert_body);
    transcript.update(&cert);

    let mut signed = vec![0x20u8; 64];
    signed.extend_from_slice(b"TLS 1.3, server CertificateVerify\0");
    signed.extend_from_slice(&transcript.clone().finish());
    let (r, sg) = id.key.sign(&signed);
    let der = p256::sig_der(&r, &sg);
    let mut cv_body = ECDSA_P256_SHA256.to_be_bytes().to_vec();
    cv_body.extend_from_slice(&u16b(der.len()));
    cv_body.extend_from_slice(&der);
    let cv = handshake(15, &cv_body);
    transcript.update(&cv);

    let s_fin_key = expand_label(&s_hs, "finished", &[], 32);
    let s_fin = handshake(20, &hmac(&s_fin_key, &transcript.clone().finish()));
    transcript.update(&s_fin);
    for m in [&ee, &cert, &cv, &s_fin] {
        out.extend_from_slice(&seal(&mut wr, 22, m));
    }
    *hs_keys = Some(Dir::new(&s_hs));
    if let Some(k) = hs_keys.as_mut() {
        k.seq = wr.seq;
    }
    s.write_all(&out).and_then(|_| s.flush()).map_err(|e| TlsError { alert: ALERT_CLOSE, why: e.to_string() })?;

    let th_server_fin = transcript.clone().finish();
    let ms = hkdf_extract(&expand_label(&hs, "derived", &sha256(b""), 32), &[0u8; 32]);
    let c_ap = expand_label(&ms, "c ap traffic", &th_server_fin, 32);
    let s_ap = expand_label(&ms, "s ap traffic", &th_server_fin, 32);

    // the browser's Finished (a ChangeCipherSpec may come first)
    let c_fin_key = expand_label(&c_hs, "finished", &[], 32);
    let mut hbuf = Messages { buf: Vec::new() };
    loop {
        if let Some((t, m)) = hbuf.next() {
            if t != 20 {
                return err(ALERT_UNEXPECTED, format!("handshake message {} where Finished was due", t));
            }
            let want = hmac(&c_fin_key, &th_server_fin);
            if !same(&m[4..], &want) {
                return err(ALERT_DECRYPT, "the browser's Finished does not match");
            }
            if !hbuf.buf.is_empty() {
                return err(ALERT_UNEXPECTED, "data after Finished in a handshake record");
            }
            break;
        }
        let (t, body) = read_record(s)?;
        if t == 20 {
            if body != [1] {
                return err(ALERT_UNEXPECTED, "bad ChangeCipherSpec");
            }
            continue;
        }
        if t == 21 {
            return err(ALERT_CLOSE, format!("the browser sent alert {} (does it trust the certificate?)", body.get(1).copied().unwrap_or(0)));
        }
        let (it, content) = open(&mut rd, t, body)?;
        match it {
            22 => hbuf.buf.extend_from_slice(&content),
            21 => return err(ALERT_CLOSE, format!("the browser sent alert {} (does it trust the certificate?)", content.get(1).copied().unwrap_or(0))),
            _ => return err(ALERT_UNEXPECTED, format!("record of type {} before Finished", it)),
        }
    }
    let _ = &mut wr;
    Ok((Dir::new(&c_ap), Dir::new(&s_ap)))
}

impl<S: Read + Write> TlsStream<S> {
    pub fn get_ref(&self) -> &S {
        &self.s
    }

    // read one record's worth into `plain`; false at the end of the stream
    fn fill(&mut self) -> io::Result<bool> {
        let to_io = |e: TlsError| io::Error::other(e.to_string());
        loop {
            let (t, body) = match read_record(&mut self.s) {
                Ok(x) => x,
                Err(e) if e.alert == ALERT_CLOSE => return Ok(false), // closed with no close_notify
                Err(e) => return Err(to_io(e)),
            };
            if t == 20 {
                continue; // a stray ChangeCipherSpec
            }
            let (it, content) = match open(&mut self.rd, t, body) {
                Ok(x) => x,
                Err(e) => {
                    send_alert(&mut self.s, Some(&mut self.wr), e.alert);
                    return Err(to_io(e));
                }
            };
            match it {
                23 => {
                    if content.is_empty() {
                        continue;
                    }
                    self.plain.extend_from_slice(&content);
                    return Ok(true);
                }
                21 => {
                    if content.get(1) == Some(&ALERT_CLOSE) {
                        return Ok(false);
                    }
                    return Err(io::Error::other(format!("tls: the browser sent alert {}", content.get(1).copied().unwrap_or(0))));
                }
                22 => {
                    // after the handshake only a KeyUpdate is expected from a browser
                    if content.len() == 5 && content[0] == 24 {
                        self.rd.update();
                        if content[4] == 1 {
                            let ku = handshake(24, &[0]);
                            let rec = seal(&mut self.wr, 22, &ku);
                            self.s.write_all(&rec)?;
                            self.wr.update();
                        }
                        continue;
                    }
                    send_alert(&mut self.s, Some(&mut self.wr), ALERT_UNEXPECTED);
                    return Err(io::Error::other("tls: unexpected handshake message after the handshake"));
                }
                _ => {
                    send_alert(&mut self.s, Some(&mut self.wr), ALERT_UNEXPECTED);
                    return Err(io::Error::other("tls: unexpected record"));
                }
            }
        }
    }

    // a close_notify, so the browser knows the end was meant
    pub fn close(&mut self) {
        send_alert(&mut self.s, Some(&mut self.wr), ALERT_CLOSE);
    }
}

impl<S: Read + Write> Read for TlsStream<S> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if self.plain.is_empty() {
            if self.eof || !self.fill()? {
                self.eof = true;
                return Ok(0);
            }
        }
        let n = b.len().min(self.plain.len());
        b[..n].copy_from_slice(&self.plain[..n]);
        self.plain.drain(..n);
        Ok(n)
    }
}

impl<S: Read + Write> Write for TlsStream<S> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let mut out = Vec::with_capacity(b.len() + 64);
        for chunk in b.chunks(MAX_PLAIN) {
            out.extend_from_slice(&seal(&mut self.wr, 23, chunk));
        }
        self.s.write_all(&out)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.s.flush()
    }
}
