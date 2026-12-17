// Files other than web pages: PDF through pdftotext, EPUB read chapter by chapter in the book's own
// order, archives unpacked into the source folder (then read like a repository), plain text as is.
// Nothing downloaded is ever run: only these readers touch it.

use super::html;
use super::proc;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Html,
    Pdf,
    Epub,
    Zip,
    Tar(&'static str), // tar flag for the compression: "", "z", "J", "j"
    Text,
    Other,
}

// a named place in the text: a page, a chapter, a heading, a file
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub at: usize, // byte offset in Doc::text
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Doc {
    pub title: String,
    pub text: String,
    pub places: Vec<Place>,
    pub paged: bool, // places are PDF pages: locations read "p.12"
}

// what a downloaded file is: the bytes decide first, the server's type and the address after
pub fn kind(head: &[u8], ctype: &str, url: &str) -> Kind {
    let u = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    if head.starts_with(b"%PDF") {
        return Kind::Pdf;
    }
    if head.starts_with(b"PK\x03\x04") {
        if head.len() > 58 && &head[30..58] == b"mimetypeapplication/epub+zip" || u.ends_with(".epub") {
            return Kind::Epub;
        }
        return Kind::Zip;
    }
    if head.starts_with(&[0x1f, 0x8b]) {
        return if u.ends_with(".tar.gz") || u.ends_with(".tgz") || ctype.contains("tar") || ctype.contains("gzip") { Kind::Tar("z") } else { Kind::Other };
    }
    if head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
        return Kind::Tar("J");
    }
    if head.starts_with(b"BZh") && (u.ends_with(".tar.bz2") || u.ends_with(".tbz2")) {
        return Kind::Tar("j");
    }
    if head.len() > 262 && &head[257..262] == b"ustar" {
        return Kind::Tar("");
    }
    let sniff = &head[..head.len().min(8192)];
    if sniff.contains(&0) {
        return Kind::Other;
    }
    let lower = String::from_utf8_lossy(&sniff[..sniff.len().min(1024)]).to_ascii_lowercase();
    if ctype.contains("html") || ctype.contains("xhtml") || lower.contains("<!doctype html") || lower.contains("<html") {
        return Kind::Html;
    }
    if ctype.starts_with("text/") || ctype.contains("json") || ctype.contains("xml") || ctype.contains("javascript") || ctype.is_empty() || ctype.contains("octet-stream") {
        return Kind::Text;
    }
    Kind::Other
}

pub fn from_html(p: &html::Page) -> Doc {
    Doc {
        title: p.title.clone(),
        text: p.text.clone(),
        places: p.headings.iter().map(|h| Place { at: h.at, label: h.text.clone() }).collect(),
        paged: false,
    }
}

// plain text; markdown headings ("# x", "## y") become places
pub fn from_text(text: &str, name: &str) -> Doc {
    let mut places = Vec::new();
    let mut at = 0;
    let mut fence = false;
    for line in text.split_inclusive('\n') {
        let l = line.trim_end();
        if l.starts_with("```") {
            fence = !fence;
        }
        if !fence && l.starts_with('#') {
            let t = l.trim_start_matches('#');
            if l.len() - t.len() <= 6 && t.starts_with(' ') && !t.trim().is_empty() {
                places.push(Place { at, label: t.trim().to_string() });
            }
        }
        at += line.len();
    }
    let title = places.first().map(|p| p.label.clone()).unwrap_or_else(|| name.to_string());
    Doc { title, text: text.to_string(), places, paged: false }
}

// pdftotext keeps the page breaks as form feeds; each page becomes a place, named by its first line
pub fn pdf(path: &Path, cancel: &AtomicBool) -> Result<Doc, String> {
    let mut c = Command::new("pdftotext");
    c.args(["-enc", "UTF-8"]).arg(path).arg("-");
    let out = proc::run(c, Duration::from_secs(300), 256 << 20, cancel).map_err(|e| {
        if e.starts_with("cannot start") {
            "pdftotext is not installed (Termux: pkg install poppler, Debian/Ubuntu: apt install poppler-utils)".to_string()
        } else {
            e
        }
    })?;
    Ok(pdf_text(&String::from_utf8_lossy(&out)))
}

pub fn pdf_text(raw: &str) -> Doc {
    let mut d = Doc { paged: true, ..Default::default() };
    let pages: Vec<&str> = raw.split('\x0c').collect();
    let n = if pages.last().map(|p| p.trim().is_empty()).unwrap_or(false) { pages.len() - 1 } else { pages.len() };
    for (i, page) in pages.iter().take(n).enumerate() {
        let first = page.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let first: String = first.chars().take(80).collect();
        d.places.push(Place { at: d.text.len(), label: format!("p.{} {}", i + 1, first).trim_end().to_string() });
        d.text.push_str(page.trim_end_matches('\n'));
        d.text.push('\n');
    }
    d.title = d.places.first().map(|p| p.label.trim_start_matches("p.1").trim().to_string()).unwrap_or_default();
    d
}

// a path read from an archive must stay inside its folder
fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut p = root.to_path_buf();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(x) => p.push(x),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(p)
}

// read a regular file under root, never through a link
pub fn read_inside(root: &Path, rel: &str) -> Option<Vec<u8>> {
    let p = inside(root, rel)?;
    let mut cur = root.to_path_buf();
    for c in p.strip_prefix(root).ok()?.components() {
        cur.push(c);
        if fs::symlink_metadata(&cur).ok()?.file_type().is_symlink() {
            return None;
        }
    }
    if !fs::symlink_metadata(&p).ok()?.is_file() {
        return None;
    }
    fs::read(p).ok()
}

// total unpacked size from a listing, before anything is written (an archive can unpack to far more)
pub fn unpacked_size(archive: &Path, kind: &Kind, cancel: &AtomicBool) -> Result<u64, String> {
    match kind {
        Kind::Zip | Kind::Epub => {
            let mut c = Command::new("unzip");
            c.arg("-l").arg(archive);
            let out = String::from_utf8_lossy(&proc::run(c, Duration::from_secs(60), 64 << 20, cancel)?).into_owned();
            // the last line holds the total: "  123456    17 files"
            let last = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
            last.split_whitespace().next().and_then(|n| n.parse().ok()).ok_or_else(|| "cannot read the zip listing".to_string())
        }
        Kind::Tar(z) => {
            let mut c = Command::new("tar");
            c.arg(format!("-tv{}f", z)).arg(archive);
            let out = String::from_utf8_lossy(&proc::run(c, Duration::from_secs(120), 256 << 20, cancel)?).into_owned();
            // "-rw-r--r-- user/group  1234 2024-01-01 12:00 path": the size is the third field
            Ok(out.lines().filter_map(|l| l.split_whitespace().nth(2)?.parse::<u64>().ok()).sum())
        }
        _ => Err("not an archive".into()),
    }
}

pub fn unpack(archive: &Path, kind: &Kind, dest: &Path, max: u64, cancel: &AtomicBool) -> Result<(), String> {
    let size = unpacked_size(archive, kind, cancel)?;
    if size > max {
        return Err(format!("unpacks to {} MB, over the {} MB limit", size >> 20, max >> 20));
    }
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    // unzip and GNU tar both refuse absolute paths and ".." in member names by default
    let c = match kind {
        Kind::Zip | Kind::Epub => {
            let mut c = Command::new("unzip");
            c.args(["-q", "-o"]).arg(archive).arg("-d").arg(dest);
            c
        }
        Kind::Tar(z) => {
            let mut c = Command::new("tar");
            c.arg(format!("-x{}f", z)).arg(archive).arg("-C").arg(dest).args(["--no-same-owner", "--no-same-permissions"]);
            c
        }
        _ => return Err("not an archive".into()),
    };
    proc::run(c, Duration::from_secs(600), 1 << 20, cancel).map(|_| ())
}

// an unpacked EPUB: META-INF/container.xml names the OPF, whose spine gives the chapter order
pub fn epub(dir: &Path) -> Result<Doc, String> {
    let container = read_inside(dir, "META-INF/container.xml").ok_or("not an EPUB: no META-INF/container.xml")?;
    let container = String::from_utf8_lossy(&container);
    let opf_path = tag_attr(&container, "rootfile", "full-path").ok_or("EPUB container names no rootfile")?;
    let opf = read_inside(dir, &opf_path).ok_or("EPUB rootfile is missing")?;
    let opf = String::from_utf8_lossy(&opf).into_owned();
    let base = match opf_path.rfind('/') {
        Some(i) => &opf_path[..=i],
        None => "",
    };
    let mut manifest = Vec::new();
    for t in tags(&opf, "item") {
        if let (Some(id), Some(href)) = (html::attr(t, "id"), html::attr(t, "href")) {
            manifest.push((id, href));
        }
    }
    let mut d = Doc::default();
    if let Some(s) = opf.find("<dc:title").and_then(|i| opf[i..].find('>').map(|j| i + j + 1)) {
        if let Some(e) = opf[s..].find('<') {
            d.title = html::decode_entities(opf[s..s + e].trim());
        }
    }
    for t in tags(&opf, "itemref") {
        let id = match html::attr(t, "idref") {
            Some(i) => i,
            None => continue,
        };
        let href = match manifest.iter().find(|(i, _)| *i == id) {
            Some((_, h)) => h.split('#').next().unwrap_or("").to_string(),
            None => continue,
        };
        let rel = format!("{}{}", base, super::url::decode(&href.replace('+', "%2B")));
        let bytes = match read_inside(dir, &rel) {
            Some(b) => b,
            None => continue,
        };
        let page = html::to_text(&String::from_utf8_lossy(&bytes));
        if page.text.trim().is_empty() {
            continue;
        }
        let label = page.headings.first().map(|h| h.text.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| {
            if !page.title.is_empty() { page.title.clone() } else { href.clone() }
        });
        let start = d.text.len();
        d.places.push(Place { at: start, label });
        for h in page.headings.iter().skip(1) {
            d.places.push(Place { at: start + h.at, label: h.text.clone() });
        }
        d.text.push_str(&page.text);
        d.text.push('\n');
    }
    if d.text.is_empty() {
        return Err("EPUB has no readable chapters".into());
    }
    Ok(d)
}

// the inside of every <name ...> tag (namespaced names like <opf:item> count too)
fn tags<'a>(s: &'a str, name: &str) -> Vec<&'a str> {
    let mut v = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let end = match rest.find('>') {
            Some(e) => e,
            None => break,
        };
        let inner = &rest[..end];
        let n: &str = inner.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        let n = n.rsplit(':').next().unwrap_or(n);
        if n.eq_ignore_ascii_case(name) {
            v.push(inner);
        }
        rest = &rest[end..];
    }
    v
}

fn tag_attr(s: &str, tag: &str, a: &str) -> Option<String> {
    tags(s, tag).into_iter().find_map(|t| html::attr(t, a))
}
