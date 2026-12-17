// HTML to plain text, with the title, the headings (the page's map) and the links (the next pages
// to read). It is a plain scanner, not a full HTML parser: good enough for docs, articles and
// forums, and it never runs anything from the page.

#[derive(Debug, Clone, PartialEq)]
pub struct Heading {
    pub level: usize,
    pub text: String,
    pub at: usize, // byte offset in Page::text
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub href: String, // as written in the page, entities decoded
    pub text: String,
    pub at: Option<usize>, // where it is in Page::text; None for links in menus and footers
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub title: String,
    pub text: String,
    pub headings: Vec<Heading>,
    pub links: Vec<Link>,
}

// whole subtrees whose text is never wanted
const SKIP: &[&str] = &["script", "style", "noscript", "svg", "template", "iframe", "object", "canvas", "select", "button"];
// text is dropped but links are kept: menus and footers lead to the other pages of a site
const QUIET: &[&str] = &["nav", "footer", "aside"];
// boxes that hold either content or a site's chrome: the class, id, role or hidden flag says which
const BOXES: &[&str] = &["div", "section", "header", "ul", "ol", "span", "table", "form", "dialog"];
const NOISE_ROLES: &[&str] = &["navigation", "banner", "contentinfo", "complementary", "search", "dialog", "alertdialog"];
const NOISE_WORDS: &[&str] = &[
    "cookie", "cookies", "consent", "gdpr", "breadcrumb", "breadcrumbs", "sidebar", "navbar", "menu", "footer", "share", "sharing",
    "social", "advert", "advertisement", "ads", "ad", "banner", "newsletter", "subscribe", "popup", "modal", "skip", "promo",
];

// a box whose text is the site around the content: menus, cookie notes, share buttons, ads
pub fn is_noise(tag: &str) -> bool {
    if attr(tag, "hidden").is_some() || attr(tag, "aria-hidden").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return true;
    }
    if attr(tag, "role").is_some_and(|r| NOISE_ROLES.contains(&r.trim().to_ascii_lowercase().as_str())) {
        return true;
    }
    for key in ["class", "id"] {
        let v = match attr(tag, key) {
            Some(v) => v.to_ascii_lowercase(),
            None => continue,
        };
        for name in v.split_whitespace() {
            // "has-sidebar" or "is-menu-open" describe the page, not a box of chrome
            if ["has-", "with-", "no-", "is-", "js-"].iter().any(|p| name.starts_with(p)) {
                continue;
            }
            let parts: Vec<&str> = name.split(['-', '_']).filter(|p| !p.is_empty()).collect();
            let (first, last) = (parts.first().copied().unwrap_or(""), parts.last().copied().unwrap_or(""));
            if NOISE_WORDS.contains(&first) || NOISE_WORDS.contains(&last) {
                return true;
            }
        }
    }
    false
}

const BLOCK: &[&str] = &[
    "p", "div", "br", "li", "ul", "ol", "tr", "table", "section", "article", "header", "main", "blockquote", "dt", "dd", "dl", "hr", "pre",
    "form", "figure", "figcaption", "details", "summary", "h1", "h2", "h3", "h4", "h5", "h6", "title", "caption", "body",
];

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).map(|e| e + 1).unwrap_or(rest.len());
        let name = &rest[1..end];
        let ch = if let Some(n) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
            u32::from_str_radix(n, 16).ok().and_then(char::from_u32)
        } else if let Some(n) = name.strip_prefix('#') {
            n.parse().ok().and_then(char::from_u32)
        } else {
            match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "trade" => Some('™'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "laquo" => Some('«'),
                "raquo" => Some('»'),
                "times" => Some('×'),
                "rarr" => Some('→'),
                "larr" => Some('←'),
                "middot" => Some('·'),
                "bull" => Some('•'),
                "deg" => Some('°'),
                _ => None,
            }
        };
        match ch {
            Some(c) if !name.is_empty() => {
                out.push(c);
                rest = &rest[end..];
                if rest.starts_with(';') {
                    rest = &rest[1..];
                }
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

// attribute value from the inside of a tag: `a href="x" class=y`
pub fn attr(tag: &str, name: &str) -> Option<String> {
    let b = tag.as_bytes();
    let mut i = 0;
    // skip the tag name
    while i < b.len() && !b[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let ks = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'>' {
            i += 1;
        }
        let key = &tag[ks..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = "";
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let vs = i + 1;
                i = vs;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                val = &tag[vs..i.min(b.len())];
                i += 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                val = &tag[vs..i];
            }
        }
        if key.eq_ignore_ascii_case(name) {
            return Some(decode_entities(val));
        }
        if ks == i {
            i += 1;
        }
    }
    None
}

struct Out {
    text: String,
    space: bool, // a space is owed before the next word
}

impl Out {
    // text outside <pre>: runs of white space become one space
    fn word(&mut self, s: &str) {
        if s.starts_with(char::is_whitespace) {
            self.space = true;
        }
        for (i, w) in s.split_whitespace().enumerate() {
            if (i > 0 || self.space) && !self.text.is_empty() && !self.text.ends_with(['\n', ' ']) {
                self.text.push(' ');
            }
            self.text.push_str(w);
            self.space = false;
        }
        if s.ends_with(char::is_whitespace) {
            self.space = true;
        }
    }
    fn raw(&mut self, s: &str) {
        // never more than one empty line in a row, even inside <pre>
        let s = if self.text.is_empty() || self.text.ends_with("\n\n") { s.trim_start_matches('\n') } else { s };
        self.text.push_str(s);
        self.space = false;
    }
    // end the line, and leave n line breaks at most
    fn newline(&mut self, n: usize) {
        let t = self.text.trim_end_matches([' ', '\t']).len();
        self.text.truncate(t);
        self.space = false;
        if self.text.is_empty() {
            return;
        }
        let have = self.text.len() - self.text.trim_end_matches('\n').len();
        for _ in have..n {
            self.text.push('\n');
        }
    }
}

// The page's text without the site's chrome. A page built so that the chrome test takes most of its
// text away (a whole article inside <div class="...-menu">) is read again without that test.
pub fn to_text(html: &str) -> Page {
    let clean = scan(html, true);
    let all = scan(html, false);
    if clean.text.len() * 4 < all.text.len() {
        all
    } else {
        clean
    }
}

fn scan(html: &str, drop_noise: bool) -> Page {
    let mut page = Page::default();
    let mut open: std::collections::HashMap<String, usize> = std::collections::HashMap::new(); // open BOXES by name
    let mut noisy: Vec<(String, usize)> = Vec::new(); // the noise boxes we are in: name, depth of that name
    let mut out = Out { text: String::new(), space: false };
    let mut skip: Option<String> = None; // inside a SKIP tag until its end tag
    let mut quiet = 0usize;
    let mut pre = 0usize;
    let mut in_title = false;
    let mut heading: Option<(usize, usize)> = None; // level, start offset in text
    let mut link: Option<(String, usize)> = None; // href, start offset in text
    let mut link_text_quiet = String::new();
    let mut rest = html;

    while !rest.is_empty() {
        let lt = rest.find('<').unwrap_or(rest.len());
        let chunk = &rest[..lt];
        rest = &rest[lt..];
        if skip.is_none() && !chunk.is_empty() {
            let t = decode_entities(chunk);
            if in_title {
                page.title.push_str(&t);
            } else if quiet > 0 {
                if link.is_some() {
                    link_text_quiet.push_str(&t);
                }
            } else if pre > 0 {
                out.raw(&t);
            } else {
                out.word(&t);
            }
        }
        if rest.is_empty() {
            break;
        }
        // comments and <!doctype>, <![CDATA[ ]]>
        if rest.starts_with("<!--") {
            rest = match rest.find("-->") {
                Some(e) => &rest[e + 3..],
                None => "",
            };
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = match rest.find('>') {
                Some(e) => &rest[e + 1..],
                None => "",
            };
            continue;
        }
        let gt = match rest.find('>') {
            Some(g) => g,
            None => {
                if skip.is_none() && quiet == 0 && !in_title {
                    out.word(&decode_entities(rest));
                }
                break;
            }
        };
        let inner = &rest[1..gt];
        rest = &rest[gt + 1..];
        let closing = inner.starts_with('/');
        let inner_t = inner.trim_start_matches('/');
        let name: String = inner_t.chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if name.is_empty() {
            // a lone "<" in text, like "a < b"
            if skip.is_none() && quiet == 0 {
                out.word(&format!("<{}>", inner));
            }
            continue;
        }
        if let Some(s) = &skip {
            if closing && &name == s {
                skip = None;
            }
            continue;
        }
        if !closing && SKIP.contains(&name.as_str()) && !inner.ends_with('/') {
            skip = Some(name);
            continue;
        }
        if QUIET.contains(&name.as_str()) {
            if closing {
                quiet = quiet.saturating_sub(1);
            } else {
                quiet += 1;
            }
            continue;
        }
        if drop_noise && BOXES.contains(&name.as_str()) && !inner.ends_with('/') {
            let depth = open.entry(name.clone()).or_insert(0);
            if closing {
                if noisy.last().is_some_and(|(n, d)| *n == name && *d == *depth) {
                    noisy.pop();
                    quiet = quiet.saturating_sub(1);
                }
                *depth = depth.saturating_sub(1);
            } else {
                *depth += 1;
                if is_noise(inner_t) {
                    noisy.push((name.clone(), *depth));
                    quiet += 1;
                }
            }
        }
        if name == "title" {
            in_title = !closing && page.title.is_empty();
            continue;
        }
        if BLOCK.contains(&name.as_str()) {
            let n = if name == "br" || name == "li" || name == "tr" || name == "dd" || name == "dt" { 1 } else { 2 };
            if !(in_title || quiet > 0) {
                out.newline(n);
            }
        }
        match name.as_str() {
            "pre" => {
                if closing {
                    pre = pre.saturating_sub(1);
                } else {
                    pre += 1;
                }
            }
            "li" if !closing && quiet == 0 => out.raw("- "),
            "td" | "th" if !closing && quiet == 0 && !out.text.is_empty() && !out.text.ends_with('\n') => {
                let t = out.text.trim_end().len();
                out.text.truncate(t);
                out.raw(" | ")
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if quiet == 0 => {
                let level = (name.as_bytes()[1] - b'0') as usize;
                if closing {
                    if let Some((lv, start)) = heading.take() {
                        let t = out.text[start..].trim().to_string();
                        if !t.is_empty() {
                            page.headings.push(Heading { level: lv, text: t, at: start - lv - 1 });
                        }
                        out.newline(2);
                    }
                } else {
                    out.raw(&format!("{} ", "#".repeat(level)));
                    heading = Some((level, out.text.len()));
                }
            }
            "a" => {
                if closing {
                    if let Some((href, start)) = link.take() {
                        let t = if quiet > 0 { std::mem::take(&mut link_text_quiet) } else { out.text[start.min(out.text.len())..].to_string() };
                        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
                        let start = start.min(out.text.len());
                        let lead = out.text[start..].len() - out.text[start..].trim_start().len();
                        let at = if quiet > 0 { None } else { Some(start + lead) };
                        page.links.push(Link { href, text: t, at });
                    }
                } else if let Some(h) = attr(inner_t, "href") {
                    link_text_quiet.clear();
                    link = Some((h, out.text.len()));
                }
            }
            "img" if !closing && quiet == 0 => {
                if let Some(a) = attr(inner_t, "alt") {
                    if !a.trim().is_empty() {
                        out.word(&format!(" [image: {}] ", a.trim()));
                    }
                }
            }
            _ => {}
        }
    }
    let mut text = out.text.trim_end().to_string();
    text.push('\n');
    page.title = page.title.split_whitespace().collect::<Vec<_>>().join(" ");
    page.text = if text.trim().is_empty() { String::new() } else { text };
    page
}
