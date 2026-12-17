use hurairah::research::html::{self, Heading};

#[test]
fn entities() {
    assert_eq!(html::decode_entities("a &amp; b &lt;c&gt; &#39;x&#x27; &nbsp;&mdash;"), "a & b <c> 'x' \u{a0}—".replace('\u{a0}', " "));
    assert_eq!(html::decode_entities("AT&T &unknown; &#xZZ; &"), "AT&T &unknown; &#xZZ; &");
    assert_eq!(html::decode_entities("&#1593;&#1585;&#1576;&#1610;"), "عربي");
}

#[test]
fn attributes() {
    assert_eq!(html::attr(r#"a class="x" href="/a?b=1&amp;c=2""#, "href").unwrap(), "/a?b=1&c=2");
    assert_eq!(html::attr("a href=/plain target=_blank", "href").unwrap(), "/plain");
    assert_eq!(html::attr("a HREF='q'", "href").unwrap(), "q");
    assert_eq!(html::attr("a data-href='q'", "href"), None);
    assert_eq!(html::attr("input disabled href=z", "href").unwrap(), "z");
}

#[test]
fn page_to_text() {
    let p = html::to_text(
        r#"<!doctype html><html><head><title> The  Book </title><style>p{color:red}</style>
<script>var a = "<p>not text</p>";</script></head>
<body><nav><a href="/">Home</a> <a href="ch2.html">Next chapter</a></nav>
<h1>Getting <em>started</em></h1>
<p>Install   with <code>rustup</code>.<br>Then run it.</p>
<!-- a comment <p>hidden</p> -->
<h2 id="x">Hello, world</h2>
<ul><li>one</li><li>two &amp; three</li></ul>
<pre>fn main() {
    println!("hi");
}</pre>
<p>See <a href="https://doc.rust-lang.org/std/">the std docs</a> and <img src="a.png" alt="a diagram">.</p>
<table><tr><th>k</th><th>v</th></tr><tr><td>a</td><td>1</td></tr></table>
<footer>Copyright junk <a href="/license">License</a></footer>
</body></html>"#,
    );
    assert_eq!(p.title, "The Book");
    let want = "# Getting started

Install with rustup.
Then run it.

## Hello, world

- one
- two & three

fn main() {
    println!(\"hi\");
}

See the std docs and [image: a diagram] .

k | v
a | 1
";
    assert_eq!(p.text, want);
    assert_eq!(p.headings, vec![
        Heading { level: 1, text: "Getting started".into(), at: 0 },
        Heading { level: 2, text: "Hello, world".into(), at: want.find("## Hello").unwrap() },
    ]);
    let links: Vec<(&str, &str)> = p.links.iter().map(|l| (l.href.as_str(), l.text.as_str())).collect();
    assert_eq!(links, vec![("/", "Home"), ("ch2.html", "Next chapter"), ("https://doc.rust-lang.org/std/", "the std docs"), ("/license", "License")]);
    let std = &p.links[2];
    assert!(p.text[std.at.unwrap()..].starts_with("the std docs"));
    assert_eq!(p.links[0].at, None); // in the menu
    assert!(!p.text.contains("not text"));
    assert!(!p.text.contains("hidden"));
    assert!(!p.text.contains("Copyright"));
}

#[test]
fn broken_html_does_not_panic() {
    for s in ["", "<", "<<<>>>", "<a href='x'>open", "<script>never closed", "text < 5 and > 3", "<p>é</p><", "&#99999999;", "<h3>", "</h2>x"] {
        let _ = html::to_text(s);
    }
    assert_eq!(html::to_text("a < b").text, "a < b\n");
    assert_eq!(html::to_text("if a < b and b > c").text, "if a < b and b > c\n");
    assert_eq!(html::to_text("<p>x").text, "x\n");
}

#[test]
fn site_chrome_is_dropped() {
    assert!(html::is_noise(r#"div class="cookie-banner""#));
    assert!(html::is_noise(r#"div id="sidebar""#));
    assert!(html::is_noise(r#"ul class="site-menu""#));
    assert!(html::is_noise(r#"div role="navigation""#));
    assert!(html::is_noise(r#"section aria-hidden="true""#));
    assert!(html::is_noise("div hidden"));
    assert!(!html::is_noise(r#"div class="content has-sidebar""#));
    assert!(!html::is_noise(r#"main class="article""#));
    assert!(!html::is_noise(r#"div class="admonition""#));

    let p = html::to_text(r#"<html><body>
<div class="cookie-banner"><p>We use cookies.</p><div><p>Accept all</p></div></div>
<div class="breadcrumbs"><a href="/docs">Docs</a> › <a href="/docs/io">IO</a></div>
<article><h1>Reading files</h1><p>Use read_to_string to read a whole file at once into a String value.</p>
<div class="note"><p>It fails when the file is not UTF-8.</p></div></article>
<div class="share-buttons"><span>Share on X</span></div>
</body></html>"#);
    assert!(p.text.contains("Use read_to_string"), "{}", p.text);
    assert!(p.text.contains("not UTF-8"), "{}", p.text);
    for gone in ["cookies", "Accept all", "Share on", "›"] {
        assert!(!p.text.contains(gone), "{} still in {}", gone, p.text);
    }
    // the links of the chrome are kept, without a place in the text, like a menu's
    assert!(p.links.iter().any(|l| l.href == "/docs/io" && l.at.is_none()));

    // a page whose whole text sits in a box that looks like chrome is read whole
    let p = html::to_text(r#"<div class="main-menu"><p>The only text on this page is quite long and it matters a lot.</p></div>"#);
    assert!(p.text.contains("only text"));
}
