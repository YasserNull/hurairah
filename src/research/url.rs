// Small URL helpers: enough to resolve links found in pages, tell hosts apart for pacing,
// and give one spelling to the same page so it is not read twice.

#[derive(Debug, Clone, PartialEq)]
pub struct Url {
    pub scheme: String, // "http" or "https"
    pub host: String,   // lower case, with ":port" when it is not the default
    pub path: String,   // starts with "/", query included, fragment dropped
}

pub fn parse(s: &str) -> Option<Url> {
    let s = s.trim();
    let (scheme, rest) = s.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or("");
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let mut host = rest[..end].to_ascii_lowercase();
    if host.contains('@') || host.is_empty() || host.contains(char::is_whitespace) {
        return None; // user:pass@ links are not followed
    }
    let default = if scheme == "https" { ":443" } else { ":80" };
    if host.ends_with(default) {
        host.truncate(host.len() - default.len());
    }
    let mut path = rest[end..].to_string();
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    Some(Url { scheme, host, path })
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}://{}{}", self.scheme, self.host, self.path)
    }
}

impl Url {
    // host without the port
    pub fn hostname(&self) -> &str {
        if let Some(i) = self.host.find(']') {
            return &self.host[..=i]; // [::1]:8080
        }
        match self.host.rsplit_once(':') {
            Some((h, p)) if p.bytes().all(|b| b.is_ascii_digit()) => h,
            _ => &self.host,
        }
    }

    pub fn path_only(&self) -> &str {
        self.path.split('?').next().unwrap_or("/")
    }
}

// a link as found in a page, made absolute against the page's own address
pub fn resolve(base: &Url, href: &str) -> Option<Url> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    if href.contains("://") {
        return parse(href);
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("mailto:") || lower.starts_with("data:") || lower.starts_with("tel:") {
        return None;
    }
    if let Some(rest) = href.strip_prefix("//") {
        return parse(&format!("{}://{}", base.scheme, rest));
    }
    let href = href.split('#').next().unwrap_or("");
    let path = if href.starts_with('/') {
        href.to_string()
    } else if href.starts_with('?') {
        format!("{}{}", base.path_only(), href)
    } else {
        let dir = match base.path_only().rfind('/') {
            Some(i) => &base.path_only()[..=i],
            None => "/",
        };
        format!("{}{}", dir, href)
    };
    Some(Url { scheme: base.scheme.clone(), host: base.host.clone(), path: dot_segments(&path) })
}

// "/a/b/../c/./d" -> "/a/c/d", the query is left alone
fn dot_segments(path: &str) -> String {
    let (p, q) = match path.find('?') {
        Some(i) => (&path[..i], &path[i..]),
        None => (path, ""),
    };
    let mut out: Vec<&str> = Vec::new();
    let segs: Vec<&str> = p.split('/').collect();
    for (i, s) in segs.iter().enumerate() {
        match *s {
            "." => {
                if i == segs.len() - 1 {
                    out.push("");
                }
            }
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
                if i == segs.len() - 1 {
                    out.push("");
                }
            }
            _ => out.push(s),
        }
    }
    let mut r = out.join("/");
    if !r.starts_with('/') {
        r.insert(0, '/');
    }
    r + q
}

// one spelling for the same page: tracking parameters off, no trailing "?" or "/" difference
pub fn normalize(u: &Url) -> String {
    let (p, q) = match u.path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (u.path.as_str(), ""),
    };
    let keep: Vec<&str> = q
        .split('&')
        .filter(|kv| !kv.is_empty())
        .filter(|kv| {
            let k = kv.split('=').next().unwrap_or("").to_ascii_lowercase();
            !(k.starts_with("utm_") || k == "fbclid" || k == "gclid" || k == "ref" || k == "ref_src")
        })
        .collect();
    let mut p = p.to_string();
    if p.len() > 1 && p.ends_with('/') {
        p.pop();
    }
    let mut s = format!("{}://{}{}", u.scheme, u.host, p);
    if !keep.is_empty() {
        s.push('?');
        s.push_str(&keep.join("&"));
    }
    s
}

// for query strings: letters, digits and -._~ stay, everything else is %XX of its UTF-8 bytes
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

// %XX and "+" back to text; broken escapes are kept as they are
pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// the value of one query parameter, decoded
pub fn query_param(u: &Url, name: &str) -> Option<String> {
    let q = u.path.split_once('?')?.1;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        if k == name {
            Some(decode(v))
        } else {
            None
        }
    })
}
