// The web page's certificates: DER pieces, the authority and the server certificate, checked by openssl
// where it is installed.
use hurairah::web::cert::*;
use hurairah::web::crypto::p256::Key;
use std::net::Ipv4Addr;
use std::process::Command;

#[test]
fn der_lengths_and_times() {
    assert_eq!(tlv(0x04, &[1, 2]), vec![0x04, 2, 1, 2]);
    assert_eq!(&tlv(0x04, &[0; 200])[..3], &[0x04, 0x81, 200]);
    assert_eq!(&tlv(0x04, &[0; 300])[..4], &[0x04, 0x82, 1, 44]);
    assert_eq!(time(0), [&[0x17u8, 13][..], b"700101000000Z"].concat());
    assert_eq!(time(1766361600), [&[0x17u8, 13][..], b"251222000000Z"].concat()); // 2025-12-22
    assert_eq!(time(2524608000), [&[0x18u8, 15][..], b"20500101000000Z"].concat());
    assert_eq!(base64(b"hurairah"), "aHVyYWlyYWg=");
    assert_eq!(base64(b"ab"), "YWI=");
    assert_eq!(base64(b"abc"), "YWJj");
}

fn have_openssl() -> bool {
    Command::new("openssl").arg("version").output().map(|o| o.status.success()).unwrap_or(false)
}

#[test]
fn authority_is_made_once_and_kept() {
    let d = std::env::temp_dir().join(format!("hurairah-ca-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let a = authority(&d).unwrap();
    assert!(a.made);
    let b = authority(&d).unwrap();
    assert!(!b.made);
    assert_eq!(a.cert, b.cert);
    assert_eq!(a.key.public(), b.key.public());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(d.join("ca.key")).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fingerprint(&a.cert).len(), 32 * 3 - 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn openssl_verifies_the_chain() {
    if !have_openssl() {
        eprintln!("openssl not installed: skipped");
        return;
    }
    let d = std::env::temp_dir().join(format!("hurairah-chain-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let ca = Key::generate().unwrap();
    let leaf = Key::generate().unwrap();
    let ca_der = make_ca(&ca).unwrap();
    let leaf_der = make_leaf(&leaf, &ca, &[Ipv4Addr::new(192, 168, 1, 20), Ipv4Addr::new(127, 0, 0, 1)]).unwrap();
    std::fs::write(d.join("ca.pem"), pem(&ca_der)).unwrap();
    std::fs::write(d.join("leaf.pem"), pem(&leaf_der)).unwrap();
    let text = Command::new("openssl").args(["x509", "-noout", "-text", "-in"]).arg(d.join("ca.pem")).output().unwrap();
    let t = String::from_utf8_lossy(&text.stdout);
    assert!(text.status.success(), "{}", String::from_utf8_lossy(&text.stderr));
    assert!(t.contains("CA:TRUE, pathlen:0"), "{}", t);
    assert!(t.contains("Name Constraints: critical"), "{}", t);
    assert!(t.contains("IP:192.168.0.0/255.255.0.0"), "{}", t);
    // the server certificate checks out for its address, not for another
    let ok = Command::new("openssl").args(["verify", "-CAfile"]).arg(d.join("ca.pem")).args(["-verify_ip", "192.168.1.20"]).arg(d.join("leaf.pem")).output().unwrap();
    assert!(ok.status.success(), "{}{}", String::from_utf8_lossy(&ok.stdout), String::from_utf8_lossy(&ok.stderr));
    let bad = Command::new("openssl").args(["verify", "-CAfile"]).arg(d.join("ca.pem")).args(["-verify_ip", "192.168.1.21"]).arg(d.join("leaf.pem")).output().unwrap();
    assert!(!bad.status.success());
    // an address outside the constraints is left off the server certificate (a browser would refuse it all)
    let mixed = make_leaf(&leaf, &ca, &[Ipv4Addr::new(192, 0, 2, 2), Ipv4Addr::new(10, 1, 2, 3)]).unwrap();
    std::fs::write(d.join("mixed.pem"), pem(&mixed)).unwrap();
    let ok = Command::new("openssl").args(["verify", "-CAfile"]).arg(d.join("ca.pem")).args(["-verify_ip", "10.1.2.3"]).arg(d.join("mixed.pem")).output().unwrap();
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    assert!(covered(&Ipv4Addr::new(100, 100, 1, 1)) && covered(&Ipv4Addr::new(172, 20, 0, 1)) && !covered(&Ipv4Addr::new(8, 8, 8, 8)) && !covered(&Ipv4Addr::new(100, 128, 0, 1)));
    let _ = std::fs::remove_dir_all(&d);
}
