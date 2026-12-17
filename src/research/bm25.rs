// Which parts of a text match the question, found by code (BM25) so the model reads only those.
//
// Words are cut at anything that is not a letter or a digit, lowercased, and an English plural
// "s" is taken off, so "Lifetimes" and "lifetime" match. Very common words are left out.
//
// BM25: a part scores more for each query word it has, less for words every part has (idf), and
// long parts do not win only for being long (b). k1 = 1.2, b = 0.75, the usual values.

use std::collections::HashMap;

const K1: f64 = 1.2;
const B: f64 = 0.75;

const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "can", "do", "does", "for", "from", "has", "have", "how", "if", "in", "into", "is", "it",
    "its", "of", "on", "or", "so", "than", "that", "the", "their", "then", "there", "these", "this", "to", "was", "were", "what", "when", "where",
    "which", "who", "why", "will", "with", "you", "your", "we", "our", "not", "no", "all", "any", "about", "should", "would", "could", "also",
    "في", "من", "على", "إلى", "الى", "عن", "ما", "هل", "هو", "هي", "كيف", "لماذا", "ان", "أن", "مع", "او", "أو", "ذلك", "هذا", "هذه",
];

pub fn words(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    for w in text.split(|c: char| !c.is_alphanumeric()) {
        if w.chars().count() < 2 {
            continue;
        }
        let mut w = w.to_lowercase();
        if STOP.contains(&w.as_str()) {
            continue;
        }
        if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") && w.is_ascii() {
            w.pop();
        }
        v.push(w);
    }
    v
}

// the words to look for, each with a weight; a word given twice keeps its highest weight
pub fn query(parts: &[(&str, f64)]) -> Vec<(String, f64)> {
    let mut m: HashMap<String, f64> = HashMap::new();
    for (text, w) in parts {
        for t in words(text) {
            let e = m.entry(t).or_insert(0.0);
            if *w > *e {
                *e = *w;
            }
        }
    }
    let mut v: Vec<(String, f64)> = m.into_iter().collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

pub struct Index {
    parts: Vec<HashMap<String, u32>>,
    lens: Vec<f64>,
    avg: f64,
    df: HashMap<String, u32>,
}

impl Index {
    pub fn new<S: AsRef<str>>(parts: &[S]) -> Index {
        let mut df: HashMap<String, u32> = HashMap::new();
        let mut v = Vec::new();
        let mut lens = Vec::new();
        for p in parts {
            let ws = words(p.as_ref());
            lens.push(ws.len() as f64);
            let mut tf: HashMap<String, u32> = HashMap::new();
            for w in ws {
                *tf.entry(w).or_insert(0) += 1;
            }
            for w in tf.keys() {
                *df.entry(w.clone()).or_insert(0) += 1;
            }
            v.push(tf);
        }
        let avg = if lens.is_empty() { 1.0 } else { (lens.iter().sum::<f64>() / lens.len() as f64).max(1.0) };
        Index { parts: v, lens, avg, df }
    }

    pub fn len(&self) -> usize {
        self.parts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    // one score per part, in the parts' order
    pub fn scores(&self, q: &[(String, f64)]) -> Vec<f64> {
        let n = self.parts.len() as f64;
        (0..self.parts.len())
            .map(|i| {
                let mut s = 0.0;
                for (w, weight) in q {
                    let tf = *self.parts[i].get(w).unwrap_or(&0) as f64;
                    if tf == 0.0 {
                        continue;
                    }
                    let df = *self.df.get(w).unwrap_or(&0) as f64;
                    let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                    s += weight * idf * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * self.lens[i] / self.avg));
                }
                s
            })
            .collect()
    }
}

// the parts to read next: up to `k` not read yet, scoring at least a quarter of the best one,
// best first; none when no part has a query word
pub fn best(scores: &[f64], read: &[bool], k: usize) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..scores.len()).filter(|&i| !read[i] && scores[i] > 0.0).collect();
    idx.sort_by(|&a, &b| scores[b].partial_cmp(&scores[a]).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    let top = match idx.first() {
        Some(&i) => scores[i],
        None => return Vec::new(),
    };
    idx.into_iter().filter(|&i| scores[i] >= top / 4.0).take(k).collect()
}
