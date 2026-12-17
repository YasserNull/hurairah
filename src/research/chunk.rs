// Long texts go to the model one piece at a time. A piece is about 40% of the context, cut at a
// paragraph or line break, and the next one starts a little before (10%) so a sentence on the
// edge is seen whole once. The engine has no /tokenize, so tokens are guessed from bytes and the
// guess is corrected from usage.prompt_tokens after each answer.

use super::doc::Doc;

#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    pub bytes_per_token: f64,
}

impl Default for Tokens {
    fn default() -> Self {
        Tokens { bytes_per_token: 3.5 }
    }
}

impl Tokens {
    pub fn count(&self, s: &str) -> usize {
        (s.len() as f64 / self.bytes_per_token).ceil() as usize
    }

    pub fn bytes(&self, tokens: usize) -> usize {
        (tokens as f64 * self.bytes_per_token) as usize
    }

    // the request was `bytes` long and the engine counted `tokens`; small requests say little
    pub fn calibrate(&mut self, bytes: usize, tokens: u64) {
        if tokens < 200 || bytes == 0 {
            return;
        }
        let seen = (bytes as f64 / tokens as f64).clamp(1.0, 8.0);
        self.bytes_per_token = self.bytes_per_token * 0.7 + seen * 0.3;
    }
}

// the best place to end a piece that may not pass `max` (byte offset into text)
fn cut(text: &str, start: usize, max: usize) -> usize {
    let end = (start + max).min(text.len());
    if end == text.len() {
        return end;
    }
    let mut end = end;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let window = &text[start..end];
    // look only in the last 30%, so pieces stay near full size
    let floor = window.len() * 7 / 10;
    for sep in ["\n\n", "\n", ". ", " "] {
        if let Some(i) = window.rfind(sep) {
            if i >= floor {
                return start + i + sep.len();
            }
        }
    }
    end.max(start + 1).min(text.len())
}

// (start, end) byte ranges covering the whole text
pub fn pieces(text: &str, max: usize, overlap: usize) -> Vec<(usize, usize)> {
    let max = max.max(64);
    let overlap = overlap.min(max / 2);
    let mut v = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = cut(text, start, max);
        while end < text.len() && !text.is_char_boundary(end) {
            end += 1;
        }
        v.push((start, end));
        if end >= text.len() {
            break;
        }
        // step back for the overlap, to the start of a line when one is near
        let mut next = end.saturating_sub(overlap).max(start + 1);
        while !text.is_char_boundary(next) {
            next += 1;
        }
        if let Some(nl) = text[next..end].find('\n') {
            next += nl + 1;
        }
        start = next.max(start + 1).min(end);
    }
    v
}

pub fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

// where a piece is, in words the user can follow: "p.12-14" for a PDF, else "lines 40-95 (Install)"
pub fn label(d: &Doc, start: usize, end: usize) -> String {
    let in_place = |at: usize| d.places.iter().rposition(|p| p.at <= at);
    if d.paged && !d.places.is_empty() {
        let a = in_place(start).unwrap_or(0) + 1;
        let b = in_place(end.saturating_sub(1)).unwrap_or(0) + 1;
        return if a == b { format!("p.{}", a) } else { format!("p.{}-{}", a, b) };
    }
    let (a, b) = (line_of(&d.text, start), line_of(&d.text, end.saturating_sub(1).max(start)));
    let mut s = if a == b { format!("line {}", a) } else { format!("lines {}-{}", a, b) };
    if let Some(i) = in_place(start) {
        s.push_str(&format!(" ({})", d.places[i].label));
    }
    s
}
