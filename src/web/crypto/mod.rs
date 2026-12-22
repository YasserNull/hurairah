// The cryptography behind the web page's HTTPS, written here because hurairah takes no dependencies.
// Each part is checked against its RFC's test values (tests/web_crypto.rs) and, as a whole, against
// openssl and curl (tests/web_tls.rs).

pub mod chacha;
pub mod p256;
pub mod rand;
pub mod x25519;
pub mod sha256;
