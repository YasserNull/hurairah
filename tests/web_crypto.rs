// The web page's cryptography against the test values in its standards.
use hurairah::web::crypto::rand::{hex, unhex};
use hurairah::web::crypto::sha256::*;

fn h(s: &str) -> Vec<u8> {
    unhex(s).unwrap()
}

#[test]
fn sha256_vectors() {
    assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
    // a million 'a's, fed in uneven pieces
    let mut s = Sha256::new();
    let chunk = vec![b'a'; 997];
    let mut left = 1_000_000;
    while left > 0 {
        let n = left.min(chunk.len());
        s.update(&chunk[..n]);
        left -= n;
    }
    assert_eq!(hex(&s.finish()), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
}

#[test]
fn hmac_rfc4231() {
    assert_eq!(hex(&hmac(&[0x0b; 20], b"Hi There")), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
    assert_eq!(hex(&hmac(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    // a key longer than the block
    assert_eq!(hex(&hmac(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
}

#[test]
fn hkdf_rfc5869_case1() {
    let prk = hkdf_extract(&h("000102030405060708090a0b0c"), &[0x0b; 22]);
    assert_eq!(hex(&prk), "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
    let okm = hkdf_expand(&prk, &h("f0f1f2f3f4f5f6f7f8f9"), 42);
    assert_eq!(hex(&okm), "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865");
}

#[test]
fn tls13_key_schedule_rfc8448() {
    // RFC 8448 section 3: the early secret with no PSK, and "derived" from it
    let early = hkdf_extract(&[0u8; 32], &[0u8; 32]);
    assert_eq!(hex(&early), "33ad0a1c607ec03b09e6cd9893680ce210adf300aa1f2660e1b22e10f170f92a");
    let derived = expand_label(&early, "derived", &sha256(b""), 32);
    assert_eq!(hex(&derived), "6f2615a108c702c5678f54fc9dbab69716c076189c48250cebeac3576c3611ba");
    // the handshake secret from the x25519 shared secret of that trace
    let shared = h("8bd4054fb55b9d63fdfbacf9f04b9f0d35e6d63f537563efd46272900f89492d");
    let hs = hkdf_extract(&derived, &shared);
    assert_eq!(hex(&hs), "1dc826e93606aa6fdc0aadc12f741b01046aa6b99f691ed221a9f0ca043fbeac");
}

#[test]
fn same_compares_whole() {
    assert!(same(b"abc", b"abc"));
    assert!(!same(b"abc", b"abd"));
    assert!(!same(b"abc", b"ab"));
}

use hurairah::web::crypto::chacha;

fn k32(s: &str) -> [u8; 32] {
    h(s).try_into().unwrap()
}
fn n12(s: &str) -> [u8; 12] {
    h(s).try_into().unwrap()
}

#[test]
fn chacha20_block_rfc8439_2_3_2() {
    let key = k32("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
    let b = chacha::block(&key, 1, &n12("000000090000004a00000000"));
    assert_eq!(hex(&b), "10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4ed2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e");
}

#[test]
fn poly1305_rfc8439_2_5_2() {
    let key = k32("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b");
    let mut p = chacha::Poly1305::new(&key);
    p.update(b"Cryptographic Forum Research Group");
    assert_eq!(hex(&p.finish()), "a8061dc1305136c6c22b8baf0c0127a9");
}

#[test]
fn aead_rfc8439_2_8_2() {
    let key = k32("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
    let nonce = n12("070000004041424344454647");
    let aad = h("50515253c0c1c2c3c4c5c6c7");
    let plain = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.".to_vec();
    let mut d = plain.clone();
    chacha::seal(&key, &nonce, &aad, &mut d);
    let tag = &d[d.len() - 16..];
    assert_eq!(hex(tag), "1ae10b594f09e26a7e902ecbd0600691");
    assert_eq!(hex(&d[..16]), "d31a8d34648e60db7b86afbc53ef7ec2");
    let mut back = d.clone();
    assert!(chacha::open(&key, &nonce, &aad, &mut back));
    assert_eq!(back, plain);
    // one bit changed anywhere: refused
    let mut bad = d.clone();
    bad[5] ^= 1;
    assert!(!chacha::open(&key, &nonce, &aad, &mut bad));
    let mut bad_aad = d;
    assert!(!chacha::open(&key, &nonce, b"other", &mut bad_aad));
}

#[test]
fn aead_empty_and_odd_lengths_round_trip() {
    let key = [7u8; 32];
    let nonce = [9u8; 12];
    for len in [0usize, 1, 15, 16, 17, 63, 64, 65, 1000] {
        let p: Vec<u8> = (0..len).map(|i| i as u8).collect();
        let mut d = p.clone();
        chacha::seal(&key, &nonce, b"x", &mut d);
        assert_eq!(d.len(), len + 16);
        assert!(chacha::open(&key, &nonce, b"x", &mut d));
        assert_eq!(d, p);
    }
}

use hurairah::web::crypto::x25519;

#[test]
fn x25519_rfc7748_5_2() {
    let out = x25519::x25519(&k32("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4"), &k32("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c"));
    assert_eq!(hex(&out), "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552");
    let out = x25519::x25519(&k32("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d"), &k32("e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493"));
    assert_eq!(hex(&out), "95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957");
}

#[test]
fn x25519_rfc7748_iterated_1000() {
    let (mut k, mut u) = (x25519::BASE, x25519::BASE);
    for i in 1..=1000 {
        let r = x25519::x25519(&k, &u);
        u = k;
        k = r;
        if i == 1 {
            assert_eq!(hex(&k), "422c8e7a6227d7bca1350b3e2bb7279f7897b87bb6854b783c60e80311ae3079");
        }
    }
    assert_eq!(hex(&k), "684cf59ba83309552800ef566f2f4d3c1c3887c49360e3875f2eb94d99532c51");
}

#[test]
fn x25519_rfc7748_6_1_diffie_hellman() {
    let a = k32("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    let b = k32("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
    assert_eq!(hex(&x25519::public(&a)), "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
    assert_eq!(hex(&x25519::public(&b)), "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
    let s = "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742";
    assert_eq!(hex(&x25519::x25519(&a, &x25519::public(&b))), s);
    assert_eq!(hex(&x25519::x25519(&b, &x25519::public(&a))), s);
}

use hurairah::web::crypto::p256;

// RFC 6979 A.2.5: P-256 with SHA-256
const D: &str = "c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721";

#[test]
fn p256_public_key_rfc6979() {
    let k = p256::Key::from_secret(&k32(D)).unwrap();
    let p = k.public();
    assert_eq!(hex(&p[1..33]), "60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6");
    assert_eq!(hex(&p[33..]), "7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299");
}

#[test]
fn ecdsa_rfc6979_sample_and_test() {
    let k = p256::Key::from_secret(&k32(D)).unwrap();
    let pubk = k.public();
    for (msg, nonce, r, s) in [
        ("sample", "a6e3c57dd01abe90086538398355dd4c3b17aa873382b0f24d6129493d8aad60", "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716", "f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8"),
        ("test", "d16b6ae827f17175e040871a1c7ec3500192c4c92677336ec2537acaee0008e0", "f1abb023518351cd71d881567b1ea663ed3efcf6c5132b354f28d3b0b7d38367", "019f4113742a2b14bd25926b49c649155f267e60d3814b4c0cc84250e46f0083"),
    ] {
        assert_eq!(hex(&p256::to_be(&k.nonce(&sha256(msg.as_bytes())))), nonce, "{}", msg);
        let (rr, ss) = k.sign(msg.as_bytes());
        assert_eq!(hex(&p256::to_be(&rr)), r, "{}", msg);
        assert_eq!(hex(&p256::to_be(&ss)), s, "{}", msg);
        assert!(p256::verify(&pubk, msg.as_bytes(), &rr, &ss));
        assert!(!p256::verify(&pubk, b"other", &rr, &ss));
    }
}

#[test]
fn ecdsa_fresh_keys_sign_and_verify() {
    for i in 0..5u8 {
        let k = p256::Key::generate().unwrap();
        let msg = [i; 40];
        let (r, s) = k.sign(&msg);
        assert!(p256::verify(&k.public(), &msg, &r, &s));
        let der = p256::sig_der(&r, &s);
        assert_eq!(der[0], 0x30);
        assert_eq!(der[1] as usize, der.len() - 2);
    }
}
