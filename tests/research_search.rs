use hurairah::research::search::{self, Backend};

const DDG: &str = r#"<html><body><div class="serp__results">
<div class="result results_links results_links_deep result--ad">
 <h2 class="result__title"><a rel="nofollow" class="result__a" href="https://duckduckgo.com/y.js?ad_domain=x.com&amp;u3=1">Buy stuff</a></h2>
 <a class="result__snippet" href="https://duckduckgo.com/y.js?x">An ad</a>
</div>
<div class="result results_links results_links_deep web-result ">
 <div class="links_main links_deep result__body">
  <h2 class="result__title"><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdoc.rust%2Dlang.org%2Fbook%2Fch04%2D01.html&amp;rut=abc">What is <b>Ownership</b>? - The Rust Programming Language</a></h2>
  <div class="result__extras"><div class="result__extras__url"><a class="result__url" href="//duckduckgo.com/l/?uddg=x">doc.rust-lang.org/book/ch04-01.html</a></div></div>
  <a class="result__snippet" href="//duckduckgo.com/l/?uddg=x"><b>Ownership</b> is a set of rules that govern how a Rust program manages memory.</a>
 </div>
</div>
<div class="result results_links results_links_deep web-result ">
  <h2 class="result__title"><a rel="nofollow" class="result__a" href="https://example.org/direct?a=1&amp;b=2">Direct &amp; plain</a></h2>
</div>
<div class="result"><h2><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdoc.rust%2Dlang.org%2Fbook%2Fch04%2D01.html">dup</a></h2></div>
</div></body></html>"#;

#[test]
fn duckduckgo() {
    let h = search::parse_ddg(DDG).unwrap();
    assert_eq!(h.len(), 2, "{:#?}", h);
    assert_eq!(h[0].url, "https://doc.rust-lang.org/book/ch04-01.html");
    assert_eq!(h[0].title, "What is Ownership? - The Rust Programming Language");
    assert_eq!(h[0].snippet, "Ownership is a set of rules that govern how a Rust program manages memory.");
    assert_eq!(h[1].url, "https://example.org/direct?a=1&b=2");
    assert_eq!(h[1].title, "Direct & plain");
    assert_eq!(h[1].snippet, "");
    assert!(search::parse_ddg("<div class='anomaly-modal'>").unwrap_err().contains("--searx"));
    assert!(search::parse_ddg("<html>no results</html>").unwrap().is_empty());
}

#[test]
fn json_backends() {
    let s = search::parse_searx(r#"{"query":"q","results":[{"url":"https://a.org","title":"A","content":"about a"},{"title":"no url"}]}"#).unwrap();
    assert_eq!((s.len(), s[0].url.as_str(), s[0].snippet.as_str()), (1, "https://a.org", "about a"));
    assert!(search::parse_searx("<html>").is_err());

    let g = search::parse_github(r#"{"total_count":1,"items":[{"full_name":"rust-lang/rust","html_url":"https://github.com/rust-lang/rust","description":"Empowering everyone","stargazers_count":100000,"language":"Rust"}]}"#).unwrap();
    assert_eq!(g[0].url, "https://github.com/rust-lang/rust");
    assert_eq!(g[0].snippet, "Empowering everyone (100000 stars, Rust)");

    let w = search::parse_wikipedia(r#"["rust",["Rust (programming language)","Rust"],["",""],["https://en.wikipedia.org/wiki/Rust_(programming_language)","https://en.wikipedia.org/wiki/Rust"]]"#).unwrap();
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].title, "Rust (programming language)");

    let c = search::parse_crates(r#"{"crates":[{"name":"serde","description":" A serialization framework ","downloads":5,"repository":"https://github.com/serde-rs/serde"},{"name":"x","description":null}]}"#).unwrap();
    let urls: Vec<&str> = c.iter().map(|h| h.url.as_str()).collect();
    assert_eq!(urls, vec!["https://docs.rs/serde", "https://github.com/serde-rs/serde", "https://docs.rs/x"]);

    let n = search::parse_npm(r#"{"objects":[{"package":{"name":"left-pad","description":"pad","links":{"npm":"https://www.npmjs.com/package/left-pad","repository":"git+https://github.com/x/left-pad.git"}}}]}"#).unwrap();
    assert_eq!(n.len(), 2);
    assert_eq!(n[1].url, "https://github.com/x/left-pad");
}

#[test]
fn arxiv_prefers_pdf() {
    let a = search::parse_arxiv(r#"<feed><entry><id>http://arxiv.org/abs/1706.03762v7</id><title>Attention Is
 All You Need</title><summary>The dominant &amp; sequence models</summary>
<link href="http://arxiv.org/abs/1706.03762v7" rel="alternate" type="text/html"/>
<link title="pdf" href="http://arxiv.org/pdf/1706.03762v7" rel="related" type="application/pdf"/></entry>
<entry><id>http://arxiv.org/abs/2</id><title>No pdf</title></entry></feed>"#);
    assert_eq!(a.len(), 2);
    assert_eq!(a[0].url, "https://arxiv.org/pdf/1706.03762v7");
    assert_eq!(a[0].title, "Attention Is All You Need");
    assert_eq!(a[0].snippet, "The dominant & sequence models");
    assert_eq!(a[1].url, "https://arxiv.org/abs/2");
}

#[test]
fn backends_and_addresses() {
    assert_eq!(Backend::named("web", None), Some(Backend::Ddg));
    assert_eq!(Backend::named("web", Some("http://127.0.0.1:8888")), Some(Backend::Searx("http://127.0.0.1:8888".into())));
    assert_eq!(Backend::named("wikipedia:ar", None), Some(Backend::Wikipedia("ar".into())));
    assert_eq!(Backend::named("pypi", None), None);
    assert_eq!(Backend::Ddg.url("rust tls"), "https://html.duckduckgo.com/html/?q=rust%20tls");
    assert_eq!(Backend::Searx("http://h:1/".into()).url("a"), "http://h:1/search?q=a&format=json");
    assert_eq!(Backend::Wikipedia("a/r".into()).url("x"), "https://ar.wikipedia.org/w/api.php?action=opensearch&search=x&limit=10&namespace=0&format=json");
    assert!(Backend::Github.parse(403, "").unwrap_err().contains("limit"));
    assert!(Backend::Crates.parse(500, "").is_err());
    assert!(Backend::Arxiv.parse(200, "<feed></feed>").unwrap().is_empty());
}

#[test]
fn repository_links() {
    assert_eq!(search::repo_url("git+https://github.com/a/b.git"), "https://github.com/a/b");
    assert_eq!(search::repo_url("git://github.com/a/b.git"), "https://github.com/a/b");
    assert_eq!(search::repo_url("git@github.com:a/b.git"), "https://github.com/a/b");
    assert_eq!(search::repo_url("https://gitlab.com/a/b/"), "https://gitlab.com/a/b");
}
