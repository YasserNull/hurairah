// The web page's certificates. hurairah makes, once, a local certificate authority of its own (kept in
// ~/.hurairah/web/), installed once on each device that opens the page; every run it issues a certificate for
// the addresses the computer has now, so the browser trusts the page with no warning even when the address
// changes. The authority can only vouch for local addresses (name constraints: private IPv4 ranges, the
// Tailscale range and "localhost"), so its key, if stolen, cannot pass for any website.

use super::crypto::p256::{self, Key};
use super::crypto::sha256::sha256;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

// ---------- DER ----------

pub fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let n = content.len();
    if n < 0x80 {
        out.push(n as u8);
    } else if n < 0x100 {
        out.extend_from_slice(&[0x81, n as u8]);
    } else {
        out.extend_from_slice(&[0x82, (n >> 8) as u8, n as u8]);
    }
    out.extend_from_slice(content);
    out
}

fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    tlv(0x30, &parts.concat())
}

fn set(parts: &[Vec<u8>]) -> Vec<u8> {
    tlv(0x31, &parts.concat())
}

// a positive INTEGER from big-endian bytes
fn int(b: &[u8]) -> Vec<u8> {
    let mut i = 0;
    while i + 1 < b.len() && b[i] == 0 {
        i += 1;
    }
    let mut c = Vec::new();
    if b[i] & 0x80 != 0 {
        c.push(0);
    }
    c.extend_from_slice(&b[i..]);
    tlv(0x02, &c)
}

fn oid(encoded: &[u8]) -> Vec<u8> {
    tlv(0x06, encoded)
}

fn bits(b: &[u8], unused: u8) -> Vec<u8> {
    let mut c = vec![unused];
    c.extend_from_slice(b);
    tlv(0x03, &c)
}

fn octets(b: &[u8]) -> Vec<u8> {
    tlv(0x04, b)
}

const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const OID_CN: &[u8] = &[0x55, 0x04, 0x03];
const OID_BASIC: &[u8] = &[0x55, 0x1d, 0x13];
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];
const OID_EXT_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x25];
const OID_SERVER_AUTH: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];
const OID_SAN: &[u8] = &[0x55, 0x1d, 0x11];
const OID_SKI: &[u8] = &[0x55, 0x1d, 0x0e];
const OID_AKI: &[u8] = &[0x55, 0x1d, 0x23];
const OID_NAME_CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x1e];

fn name(cn: &str) -> Vec<u8> {
    seq(&[set(&[seq(&[oid(OID_CN), tlv(0x0c, cn.as_bytes())])])])
}

fn ext(id: &[u8], critical: bool, value: Vec<u8>) -> Vec<u8> {
    if critical {
        seq(&[oid(id), tlv(0x01, &[0xff]), octets(&value)])
    } else {
        seq(&[oid(id), octets(&value)])
    }
}

// days since 1970-01-01 to (year, month, day)
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

// UTCTime until 2049, GeneralizedTime after (RFC 5280 4.1.2.5)
pub fn time(unix: i64) -> Vec<u8> {
    let (y, mo, d) = civil(unix.div_euclid(86400));
    let s = unix.rem_euclid(86400);
    let (h, mi, se) = (s / 3600, s % 3600 / 60, s % 60);
    if (1950..2050).contains(&y) {
        tlv(0x17, format!("{:02}{:02}{:02}{:02}{:02}{:02}Z", y % 100, mo, d, h, mi, se).as_bytes())
    } else {
        tlv(0x18, format!("{:04}{:02}{:02}{:02}{:02}{:02}Z", y, mo, d, h, mi, se).as_bytes())
    }
}

fn spki(public: &[u8; 65]) -> Vec<u8> {
    seq(&[seq(&[oid(OID_EC_PUBLIC_KEY), oid(OID_P256)]), bits(public, 0)])
}

fn key_id(public: &[u8; 65]) -> Vec<u8> {
    sha256(public)[..20].to_vec()
}

fn serial() -> std::io::Result<Vec<u8>> {
    let mut s = super::crypto::rand::bytes::<16>()?;
    s[0] &= 0x7f;
    s[0] |= 0x01;
    Ok(int(&s))
}

fn signed(tbs: Vec<u8>, key: &Key) -> Vec<u8> {
    let (r, s) = key.sign(&tbs);
    seq(&[tbs, seq(&[oid(OID_ECDSA_SHA256)]), bits(&p256::sig_der(&r, &s), 0)])
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// the ranges the authority may vouch for: 10/8, 172.16/12, 192.168/16, 127/8, 100.64/10 (Tailscale), localhost
fn constraints() -> Vec<u8> {
    let nets: [([u8; 4], [u8; 4]); 5] = [
        ([10, 0, 0, 0], [255, 0, 0, 0]),
        ([172, 16, 0, 0], [255, 240, 0, 0]),
        ([192, 168, 0, 0], [255, 255, 0, 0]),
        ([127, 0, 0, 0], [255, 0, 0, 0]),
        ([100, 64, 0, 0], [255, 192, 0, 0]),
    ];
    let mut subtrees: Vec<Vec<u8>> = nets.iter().map(|(a, m)| seq(&[tlv(0x87, &[&a[..], &m[..]].concat())])).collect();
    subtrees.push(seq(&[tlv(0x82, b"localhost")]));
    seq(&[tlv(0xa0, &subtrees.concat())])
}

// an address the authority may vouch for (inside its name constraints)
pub fn covered(ip: &Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_private() || ip.is_loopback() || (o[0] == 100 && (64..128).contains(&o[1]))
}

pub const CA_NAME: &str = "hurairah local CA";

pub fn make_ca(key: &Key) -> std::io::Result<Vec<u8>> {
    let public = key.public();
    let t = now();
    let tbs = seq(&[
        tlv(0xa0, &int(&[2])),
        serial()?,
        seq(&[oid(OID_ECDSA_SHA256)]),
        name(CA_NAME),
        seq(&[time(t - 86400), time(t + 10 * 365 * 86400)]),
        name(CA_NAME),
        spki(&public),
        tlv(
            0xa3,
            &seq(&[
                ext(OID_BASIC, true, seq(&[tlv(0x01, &[0xff]), int(&[0])])),
                ext(OID_KEY_USAGE, true, bits(&[0x06], 1)),
                ext(OID_SKI, false, octets(&key_id(&public))),
                ext(OID_NAME_CONSTRAINTS, true, constraints()),
            ]),
        ),
    ]);
    Ok(signed(tbs, key))
}

// a server certificate for these addresses (and localhost), signed by the authority
pub fn make_leaf(leaf: &Key, ca: &Key, ips: &[Ipv4Addr]) -> std::io::Result<Vec<u8>> {
    let public = leaf.public();
    let t = now();
    let mut names: Vec<Vec<u8>> = vec![tlv(0x82, b"localhost")];
    // an address outside the authority's constraints would make browsers refuse the whole certificate
    for ip in ips.iter().filter(|ip| covered(ip)) {
        names.push(tlv(0x87, &ip.octets()));
    }
    let tbs = seq(&[
        tlv(0xa0, &int(&[2])),
        serial()?,
        seq(&[oid(OID_ECDSA_SHA256)]),
        name(CA_NAME),
        seq(&[time(t - 86400), time(t + 397 * 86400)]),
        name("hurairah"),
        spki(&public),
        tlv(
            0xa3,
            &seq(&[
                ext(OID_BASIC, true, seq(&[])),
                ext(OID_KEY_USAGE, true, bits(&[0x80], 7)),
                ext(OID_EXT_KEY_USAGE, false, seq(&[oid(OID_SERVER_AUTH)])),
                ext(OID_SAN, false, seq(&names)),
                ext(OID_SKI, false, octets(&key_id(&public))),
                ext(OID_AKI, false, seq(&[tlv(0x80, &key_id(&ca.public()))])),
            ]),
        ),
    ]);
    Ok(signed(tbs, ca))
}

// ---------- PEM, fingerprints ----------

pub fn base64(b: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

pub fn pem(der: &[u8]) -> String {
    let b = base64(der);
    let mut s = String::from("-----BEGIN CERTIFICATE-----\n");
    for i in (0..b.len()).step_by(64) {
        s.push_str(&b[i..(i + 64).min(b.len())]);
        s.push('\n');
    }
    s.push_str("-----END CERTIFICATE-----\n");
    s
}

// SHA-256 of the certificate, as browsers show it (AB:CD:...)
pub fn fingerprint(der: &[u8]) -> String {
    sha256(der).iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(":")
}

// ---------- the authority on disk ----------

pub struct Authority {
    pub key: Key,
    pub cert: Vec<u8>, // DER
    pub made: bool,    // made in this run (to be installed on the devices)
}

// $HURAIRAH_HOME/web, else ~/.hurairah/web
pub fn dir() -> PathBuf {
    crate::session::home().join("web")
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(data)
}

// load the authority from `dir`, or make it there (key file readable only by the user)
pub fn authority(dir: &Path) -> Result<Authority, String> {
    let (kp, cp) = (dir.join("ca.key"), dir.join("ca.crt"));
    if kp.exists() && cp.exists() {
        let hexkey = std::fs::read_to_string(&kp).map_err(|e| format!("{}: {}", kp.display(), e))?;
        let b = super::crypto::rand::unhex(hexkey.trim()).ok_or_else(|| format!("{}: not a key", kp.display()))?;
        let arr: [u8; 32] = b.try_into().map_err(|_| format!("{}: not a key", kp.display()))?;
        let key = Key::from_secret(&arr).ok_or_else(|| format!("{}: not a key", kp.display()))?;
        let cert = std::fs::read(&cp).map_err(|e| format!("{}: {}", cp.display(), e))?;
        return Ok(Authority { key, cert, made: false });
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    let key = Key::generate().map_err(|e| format!("random bytes: {}", e))?;
    let cert = make_ca(&key).map_err(|e| format!("random bytes: {}", e))?;
    write_private(&kp, super::crypto::rand::hex(&key.secret()).as_bytes()).map_err(|e| format!("{}: {}", kp.display(), e))?;
    std::fs::write(&cp, &cert).map_err(|e| format!("{}: {}", cp.display(), e))?;
    Ok(Authority { key, cert, made: true })
}
