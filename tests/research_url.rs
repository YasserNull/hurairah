use hurairah::research::url::{self, Url};

fn u(s: &str) -> Url {
    url::parse(s).unwrap()
}

#[test]
fn parse_urls() {
    let a = u("HTTPS://Docs.RS:443/serde/latest/serde/?x=1#top");
    assert_eq!(a.scheme, "https");
    assert_eq!(a.host, "docs.rs");
    assert_eq!(a.path, "/serde/latest/serde/?x=1");
    assert_eq!(u("http://127.0.0.1:8080").path, "/");
    assert_eq!(u("http://127.0.0.1:8080?q=1").path, "/?q=1");
    assert_eq!(u("http://127.0.0.1:8080/a").hostname(), "127.0.0.1");
    assert_eq!(u("http://[::1]:8080/a").hostname(), "[::1]");
    assert!(url::parse("ftp://x.org/a").is_none());
    assert!(url::parse("https://user:pw@x.org/").is_none());
    assert!(url::parse("not a url").is_none());
}

#[test]
fn resolve_links() {
    let base = u("https://doc.rust-lang.org/book/ch01-00/index.html?x=1");
    let r = |h: &str| url::resolve(&base, h).map(|x| x.to_string());
    assert_eq!(r("ch02.html").unwrap(), "https://doc.rust-lang.org/book/ch01-00/ch02.html");
    assert_eq!(r("../ch03/a.html#s").unwrap(), "https://doc.rust-lang.org/book/ch03/a.html");
    assert_eq!(r("/std/").unwrap(), "https://doc.rust-lang.org/std/");
    assert_eq!(r("//crates.io/x").unwrap(), "https://crates.io/x");
    assert_eq!(r("?page=2").unwrap(), "https://doc.rust-lang.org/book/ch01-00/index.html?page=2");
    assert_eq!(r("./").unwrap(), "https://doc.rust-lang.org/book/ch01-00/");
    assert_eq!(r("../../../../x").unwrap(), "https://doc.rust-lang.org/x");
    assert_eq!(r("http://other.org/p").unwrap(), "http://other.org/p");
    assert!(r("#top").is_none());
    assert!(r("javascript:void(0)").is_none());
    assert!(r("mailto:a@b.c").is_none());
}

#[test]
fn normalize_drops_tracking() {
    assert_eq!(url::normalize(&u("https://a.org/x/?utm_source=t&id=3&fbclid=9")), "https://a.org/x?id=3");
    assert_eq!(url::normalize(&u("https://a.org/x?utm_medium=1")), "https://a.org/x");
    assert_eq!(url::normalize(&u("https://a.org/")), "https://a.org/");
}

#[test]
fn encode_decode() {
    assert_eq!(url::encode("rust tls é"), "rust%20tls%20%C3%A9");
    assert_eq!(url::decode("rust+tls%20%C3%A9"), "rust tls é");
    assert_eq!(url::decode("100%"), "100%");
    assert_eq!(url::decode("%zz"), "%zz");
    assert_eq!(url::decode(&url::encode("كتاب rust")), "كتاب rust");
    let x = u("https://duckduckgo.com/l/?uddg=https%3A%2F%2Fa.org%2Fb&rut=1");
    assert_eq!(url::query_param(&x, "uddg").unwrap(), "https://a.org/b");
    assert!(url::query_param(&x, "none").is_none());
}
