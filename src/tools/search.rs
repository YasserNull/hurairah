// The search tool: one query, the top hits, then the best parts of the first pages that can be read
// (BM25 on the query), kept to about 1500 tokens in all.

use crate::research::run::Web;
use crate::research::search::{Backend, Hit};
use crate::research::{bm25, chunk, html};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub const HITS: usize = 5;
pub const PAGES: usize = 2;
pub const MAX: usize = 6000; // bytes in all, about 1500 tokens
const PART: usize = 900;

pub struct Found {
    pub text: String,  // what the model gets back
    pub hits: usize,
    pub read: usize,   // pages read
}

pub fn run(web: &mut dyn Web, query: &str, searx: Option<&str>, tmp: &Path, cancel: &AtomicBool) -> Result<Found, String> {
    let b = Backend::named("web", searx).ok_or("no search backend")?;
    let _ = fs::create_dir_all(tmp);
    let hits: Vec<Hit> = web.search(&b, query, &tmp.join("search.tmp"), cancel)?.into_iter().take(HITS).collect();
    if hits.is_empty() {
        return Ok(Found { text: format!("no results for \"{}\"", query), hits: 0, read: 0 });
    }
    let mut s = String::from("Results:\n");
    for (k, h) in hits.iter().enumerate() {
        s.push_str(&format!("{}. {} <{}>\n", k + 1, h.title.trim(), h.url));
        if !h.snippet.trim().is_empty() {
            s.push_str(&format!("   {}\n", h.snippet.trim()));
        }
    }
    let q = bm25::query(&[(query, 1.0)]);
    let mut read = 0;
    let per_page = (MAX.saturating_sub(s.len()) / PAGES).max(PART);
    for (k, h) in hits.iter().enumerate() {
        if read == PAGES || s.len() >= MAX {
            break;
        }
        let dest = tmp.join(format!("page{}.html", k));
        let f = match web.fetch(&h.url, &dest, 4 << 20, cancel) {
            Ok(f) => f,
            Err(_) => continue,
        };
        let body = fs::read(&f.path).unwrap_or_default();
        let _ = fs::remove_file(&f.path);
        if f.status >= 400 || !(f.ctype.contains("html") || f.ctype.starts_with("text/")) {
            continue;
        }
        let raw = String::from_utf8_lossy(&body);
        let text = if f.ctype.contains("html") { html::to_text(&raw).text } else { raw.into_owned() };
        let parts = chunk::pieces(&text, PART, PART / 10);
        if parts.is_empty() {
            continue;
        }
        let texts: Vec<&str> = parts.iter().map(|&(a, b)| &text[a..b]).collect();
        let scores = bm25::Index::new(&texts).scores(&q);
        let mut order: Vec<usize> = (0..parts.len()).collect();
        order.sort_by(|a, b| scores[*b].partial_cmp(&scores[*a]).unwrap_or(std::cmp::Ordering::Equal));
        let mut chosen: Vec<usize> = Vec::new();
        let mut used = 0;
        for i in order {
            if used + texts[i].len() > per_page && !chosen.is_empty() {
                break;
            }
            used += texts[i].len();
            chosen.push(i);
        }
        chosen.sort();
        read += 1;
        s.push_str(&format!("\nFrom {} <{}>:\n", h.title.trim(), f.url));
        for i in chosen {
            let t = texts[i].split_whitespace().collect::<Vec<_>>().join(" ");
            s.push_str(&format!("… {}\n", cut(&t, per_page)));
        }
    }
    Ok(Found { text: cut(&s, MAX + 400), hits: hits.len(), read })
}

fn cut(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut i = n;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    format!("{}…", &s[..i])
}
