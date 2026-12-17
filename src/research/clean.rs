// Cleaning before anything is cut into pieces: what a page repeats is not worth the model's time.
//   - short lines that come back three times or more in one text ("Copy", "Back to top", a PDF's
//     running header "Chapter 3 · 45");
//   - short lines already seen on two other pages of the same site (its chrome, where the HTML
//     did not mark it);
//   - pages that say what an earlier page said (mirrors, copies, the same docs under two addresses),
//     found by comparing samples of their word runs.
// Only lines that read as prose are dropped: code and table rows are kept even when they repeat.

use super::doc::{Doc, Place};
use std::collections::{HashMap, HashSet};

// a line that may be chrome: short words with letters, nothing that looks like code or a table
pub fn may_drop(line: &str) -> bool {
    let t = line.trim();
    let n = t.chars().count();
    if n == 0 || n > 80 || t.starts_with('#') {
        return false;
    }
    if t.chars().any(|c| ";{}()=<>[]|`\\".contains(c)) {
        return false;
    }
    t.chars().filter(|c| c.is_alphabetic()).count() >= 2
}

// the same line with other numbers ("Page 12" and "Page 13") is the same line
fn key(line: &str) -> u64 {
    let mut s = String::new();
    for w in line.split_whitespace() {
        if !s.is_empty() {
            s.push(' ');
        }
        for c in w.chars() {
            if c.is_ascii_digit() {
                if !s.ends_with('#') {
                    s.push('#');
                }
            } else {
                s.extend(c.to_lowercase());
            }
        }
    }
    fnv(s.as_bytes())
}

pub fn fnv(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

// lines that a site shows on many pages, by host
#[derive(Default)]
pub struct Cleaner {
    hosts: HashMap<String, HashMap<u64, u32>>,
}

// what was cut: old offsets are moved to the new text
pub struct Kept {
    spans: Vec<(usize, usize, usize)>, // old start, old end, new start
}

impl Kept {
    // an offset in a dropped line moves to the start of the next kept line
    pub fn map(&self, at: usize) -> usize {
        for &(a, b, n) in &self.spans {
            if at < b || (at == b && at == a) {
                return n + at.saturating_sub(a);
            }
        }
        self.spans.last().map(|&(a, b, n)| n + (b - a)).unwrap_or(0)
    }
}

impl Cleaner {
    // the text without repeated chrome lines; `host` may be empty (no cross-page memory)
    pub fn clean(&mut self, host: &str, text: &str) -> (String, Kept, usize) {
        let mut lines = Vec::new(); // (start, end incl. newline)
        let mut at = 0;
        for l in text.split_inclusive('\n') {
            lines.push((at, at + l.len()));
            at += l.len();
        }
        let mut here: HashMap<u64, u32> = HashMap::new();
        for &(a, b) in &lines {
            let l = &text[a..b];
            if may_drop(l) {
                *here.entry(key(l)).or_insert(0) += 1;
            }
        }
        let site = self.hosts.entry(host.to_string()).or_default();
        let mut out = String::with_capacity(text.len());
        let mut kept = Kept { spans: Vec::new() };
        let mut dropped = 0;
        for &(a, b) in &lines {
            let l = &text[a..b];
            let drop = may_drop(l) && {
                let k = key(l);
                here[&k] >= 3 || (!host.is_empty() && site.get(&k).copied().unwrap_or(0) >= 2)
            };
            // never two empty lines in a row once lines are gone
            let blank_again = l.trim().is_empty() && (out.is_empty() || out.ends_with("\n\n"));
            if drop || blank_again {
                dropped += drop as usize;
                continue;
            }
            kept.spans.push((a, b, out.len()));
            out.push_str(l);
        }
        if !host.is_empty() {
            let seen: HashSet<u64> = here.keys().copied().collect();
            for k in seen {
                *site.entry(k).or_insert(0) += 1;
            }
        }
        (out, kept, dropped)
    }

    // a document cleaned, with its places and its links moved to the new text
    pub fn doc(&mut self, host: &str, d: &Doc, links: &[(String, Option<usize>)]) -> (Doc, Vec<(String, Option<usize>)>, usize) {
        let (text, kept, dropped) = self.clean(host, &d.text);
        if dropped == 0 {
            return (d.clone(), links.to_vec(), 0);
        }
        let places = d.places.iter().map(|p| Place { at: kept.map(p.at), label: p.label.clone() }).collect();
        let links = links.iter().map(|(u, at)| (u.clone(), at.map(|x| kept.map(x)))).collect();
        (Doc { title: d.title.clone(), text, places, paged: d.paged }, links, dropped)
    }
}
// ---- pages that say the same thing ----

const SHINGLE: usize = 5; // words in a run
const SKETCH: usize = 128; // smallest run hashes kept

// a small sample that stands for a text: the smallest hashes of its runs of five words
pub fn sketch(text: &str) -> Vec<u64> {
    let words: Vec<String> = text.split_whitespace().map(|w| w.to_lowercase()).collect();
    if words.len() < SHINGLE * 4 {
        return Vec::new(); // too short to say
    }
    let mut hs: Vec<u64> = words.windows(SHINGLE).map(|w| fnv(w.join(" ").as_bytes())).collect();
    hs.sort_unstable();
    hs.dedup();
    hs.truncate(SKETCH);
    hs
}

// about how much of the two texts' word runs they share (0 to 1)
pub fn similar(a: &[u64], b: &[u64]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (sa, sb): (HashSet<u64>, HashSet<u64>) = (a.iter().copied().collect(), b.iter().copied().collect());
    let mut union: Vec<u64> = sa.union(&sb).copied().collect();
    union.sort_unstable();
    union.truncate(SKETCH.min(union.len()));
    let both = union.iter().filter(|h| sa.contains(h) && sb.contains(h)).count();
    both as f64 / union.len() as f64
}
