// @learn, part 2: where the earlier reply went wrong, as a token step of its trace.
//
// The quote the model gave is looked for in the reply's text, first as written (spaces folded, any case),
// then as the run of words that shares at least 80% of the quote's words. The record is keyed at the
// step where that sentence starts: when the model is about to go that way again, the note goes in.
// Notes only go into the thinking, so a quote in the answer, or none found, keys the step that ends the
// thinking (</think>): the note then goes in just before the model would answer. A reply with no thinking
// gets no record, only the text lesson.

use super::server::Trace;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    Quote,    // the quote, as written
    Overlap,  // a run of words close to the quote
    ThinkEnd, // the quote was in the answer or not found: the end of the thinking
}

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub step: u64,
    pub how: How,
    pub before: String, // the reply's text just before the step
    pub at: String,     // the text from the step on
}

// the text folded for matching: lower case, every run of white space one space. `map[i]` is the byte
// in the original text where folded char i came from.
fn fold(s: &str) -> (Vec<char>, Vec<usize>) {
    let mut out = Vec::new();
    let mut map = Vec::new();
    let mut space = true; // no space at the start
    for (i, c) in s.char_indices() {
        if c.is_whitespace() {
            if !space {
                out.push(' ');
                map.push(i);
                space = true;
            }
            continue;
        }
        for l in c.to_lowercase() {
            out.push(l);
            map.push(i);
        }
        space = false;
    }
    if out.last() == Some(&' ') {
        out.pop();
        map.pop();
    }
    (out, map)
}

fn find(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| hay[i..i + needle.len()] == *needle)
}

// words with where each starts in the text (bytes); punctuation at a word's ends does not count
fn words(s: &str) -> Vec<(String, usize)> {
    let mut v = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices().chain(std::iter::once((s.len(), ' '))) {
        if c.is_whitespace() {
            if let Some(a) = start.take() {
                let w: String = s[a..i].trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
                if !w.is_empty() {
                    v.push((w, a));
                }
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    v
}

// the byte where the best run of words starts, when it shares at least 80% of the quote's words
fn overlap(text: &str, quote: &str) -> Option<usize> {
    let q: Vec<String> = words(quote).into_iter().map(|(w, _)| w).collect();
    let t = words(text);
    if q.len() < 3 || t.len() < q.len() {
        return None;
    }
    let mut best: Option<(usize, usize)> = None; // shared words, byte
    for i in 0..=t.len() - q.len() {
        let mut left: Vec<&String> = q.iter().collect();
        let mut shared = 0;
        for (w, _) in &t[i..i + q.len()] {
            if let Some(k) = left.iter().position(|x| *x == w) {
                left.swap_remove(k);
                shared += 1;
            }
        }
        if best.map(|(s, _)| shared > s).unwrap_or(true) {
            // the run starts at its first word that is in the quote
            let first = t[i..i + q.len()].iter().find(|(w, _)| q.contains(w)).map(|(_, b)| *b).unwrap_or(t[i].1);
            best = Some((shared, first));
        }
    }
    let (shared, at) = best?;
    if shared * 5 >= q.len() * 4 {
        Some(at)
    } else {
        None
    }
}

// the step whose text holds this byte of the reply
fn step_at(tr: &Trace, byte: usize) -> u64 {
    tr.steps.iter().rev().find(|s| s.offset <= byte).map(|s| s.step).unwrap_or(0)
}

fn around(text: &str, byte: usize) -> (String, String) {
    let b = (0..=byte.min(text.len())).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
    let before: String = text[..b].chars().rev().take(160).collect::<Vec<_>>().into_iter().rev().collect();
    let at: String = text[b..].chars().take(160).collect();
    (before, at)
}

// None: the reply has no thinking, so it can have no note record
pub fn locate(tr: &Trace, quote: Option<&str>) -> Option<Place> {
    let end = tr.think_end?;
    let text = tr.text();
    let end_byte = tr.steps.iter().find(|s| s.step == end).map(|s| s.offset).unwrap_or(text.len());
    let found = quote.and_then(|q| {
        let (hay, map) = fold(&text);
        let (needle, _) = fold(q);
        if let Some(i) = find(&hay, &needle) {
            return Some((map[i], How::Quote));
        }
        overlap(&text, q).map(|b| (b, How::Overlap))
    });
    let (byte, how) = match found {
        Some((b, how)) if b < end_byte => (b, how),
        _ => (end_byte, How::ThinkEnd),
    };
    let step = if how == How::ThinkEnd { end } else { step_at(tr, byte) };
    let off = tr.steps.iter().find(|s| s.step == step).map(|s| s.offset).unwrap_or(byte);
    let (before, at) = around(&text, off);
    Some(Place { step, how, before, at })
}
