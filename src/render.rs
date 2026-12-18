// Markdown for the terminal: the answer's text drawn with colours and styles, as markdown shows it.
// Streamed text is styled a whole line at a time: a line waits until its end comes, so `**` or a fence
// is never cut in two. /raw turns this off and the text goes out as the model wrote it.
//   ``` fences: the code in a box, on a grey ground; a diff (```diff) shows + in green and - in red
//   # headings: bold;   - or * items: a bullet;   **bold**, *italic*, `code`

pub const BOLD: &str = "\x1b[1m";
pub const ITALIC: &str = "\x1b[3m";
pub const GREEN: &str = "\x1b[32m";
pub const RED: &str = "\x1b[31m";
pub const CYAN: &str = "\x1b[36m";
pub const CODE_BG: &str = "\x1b[48;5;236m";
pub const DIM: &str = "\x1b[2m";
pub const RESET: &str = "\x1b[0m";

#[derive(Default)]
pub struct Md {
    pending: String,        // the line not ended yet
    fence: Option<String>,  // inside a fence: its language ("" for none)
}

impl Md {
    // the text that can be shown now: every whole line of `t` (with what was pending), styled
    pub fn feed(&mut self, t: &str) -> String {
        self.pending.push_str(t);
        let mut out = String::new();
        while let Some(i) = self.pending.find('\n') {
            let line: String = self.pending.drain(..=i).collect();
            out.push_str(&self.line(line.trim_end_matches('\n').trim_end_matches('\r')));
            out.push('\n');
        }
        out
    }

    // what is left at the end of the answer, styled (a line without its end)
    pub fn flush(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let l = std::mem::take(&mut self.pending);
        self.line(&l)
    }

    fn line(&mut self, l: &str) -> String {
        let t = l.trim_start();
        if let Some(rest) = t.strip_prefix("```") {
            return match self.fence.take() {
                // the closing fence
                Some(_) => format!("{}╰{}{}\n", DIM, "─".repeat(12), RESET).trim_end().to_string(),
                None => {
                    let lang = rest.trim().to_string();
                    let head = if lang.is_empty() { "code".to_string() } else { lang.clone() };
                    self.fence = Some(lang);
                    format!("{}╭─ {}{}", DIM, head, RESET)
                }
            };
        }
        if let Some(lang) = &self.fence {
            let diff = lang == "diff" || lang == "patch";
            let body = if diff && l.starts_with('+') {
                format!("{}{}{}", GREEN, l, RESET)
            } else if diff && l.starts_with('-') {
                format!("{}{}{}", RED, l, RESET)
            } else if diff && l.starts_with("@@") {
                format!("{}{}{}", CYAN, l, RESET)
            } else {
                l.to_string()
            };
            return format!("{}│ {}{}", CODE_BG, body, RESET);
        }
        // headings: the # marks go, the words are bold
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            return format!("{}{}{}", BOLD, inline(t[hashes..].trim()), RESET);
        }
        // items
        if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            let indent = &l[..l.len() - t.len()];
            return format!("{}• {}", indent, inline(rest));
        }
        inline(l)
    }
}

// **bold**, *italic* (or _italic_), `code`: the marks go, the styles stay. A mark with no end is text.
pub fn inline(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while !rest.is_empty() {
        let next = rest.find(|c| matches!(c, '`' | '*' | '_')).unwrap_or(rest.len());
        out.push_str(&rest[..next]);
        rest = &rest[next..];
        if rest.is_empty() {
            break;
        }
        let (marker, style) = if rest.starts_with("**") {
            ("**", BOLD)
        } else if rest.starts_with('`') {
            ("`", CODE_BG)
        } else if rest.starts_with('*') || rest.starts_with('_') {
            (&rest[..1], ITALIC)
        } else {
            unreachable!()
        };
        let body = &rest[marker.len()..];
        match body.find(marker) {
            Some(end) if end > 0 && !body[..end].starts_with(' ') => {
                out.push_str(style);
                out.push_str(&body[..end]);
                out.push_str(RESET);
                rest = &body[end + marker.len()..];
            }
            _ => {
                out.push_str(marker);
                rest = body;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_marks_become_styles() {
        assert_eq!(inline("a **b** c"), format!("a {}b{} c", BOLD, RESET));
        assert_eq!(inline("*it* and _x_"), format!("{}it{} and {}x{}", ITALIC, RESET, ITALIC, RESET));
        assert_eq!(inline("use `ls -la`"), format!("use {}ls -la{}", CODE_BG, RESET));
        // no end, a space after the mark, or a mark in a word that is not closed: the text stays
        assert_eq!(inline("2 * 3 = 6"), "2 * 3 = 6");
        assert_eq!(inline("a ** b"), "a ** b");
        assert_eq!(inline("snake_case_name"), format!("snake{}case{}name", ITALIC, RESET));
    }

    #[test]
    fn headings_items_and_fences() {
        let mut m = Md::default();
        let out = m.feed("# Title\n- one **two**\n  * nested\n```rust\nfn x() {}\n```\nafter\n");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], format!("{}Title{}", BOLD, RESET));
        assert_eq!(lines[1], format!("• one {}two{}", BOLD, RESET));
        assert_eq!(lines[2], "  • nested");
        assert!(lines[3].contains("╭─ rust"), "{:?}", lines);
        assert_eq!(lines[4], format!("{}│ fn x() {{}}{}", CODE_BG, RESET));
        assert!(lines[5].contains('╰'), "{:?}", lines);
        assert_eq!(lines[6], "after");
    }

    #[test]
    fn a_diff_shows_added_and_removed_lines() {
        let mut m = Md::default();
        let out = m.feed("```diff\n@@ -1 +1 @@\n-old line\n+new line\n context\n```\n");
        assert!(out.contains(&format!("{}-old line{}", RED, RESET)), "{:?}", out);
        assert!(out.contains(&format!("{}+new line{}", GREEN, RESET)), "{:?}", out);
        assert!(out.contains(&format!("{}@@ -1 +1 @@{}", CYAN, RESET)));
    }

    #[test]
    fn a_line_waits_for_its_end_and_the_rest_is_flushed() {
        let mut m = Md::default();
        // a bold mark split over two pieces is styled once the line ends
        assert_eq!(m.feed("**bo"), "");
        assert_eq!(m.feed("ld**\nrest"), format!("{}bold{}\n", BOLD, RESET));
        assert_eq!(m.flush(), "rest");
        assert_eq!(m.flush(), "");
    }

    #[test]
    fn an_open_fence_at_the_end_is_still_a_box() {
        let mut m = Md::default();
        // the fence line is complete, so it is shown; the code line has no end yet and comes at the flush
        assert_eq!(m.feed("```\ncode"), format!("{}╭─ code{}\n", DIM, RESET));
        assert_eq!(m.flush(), format!("{}│ code{}", CODE_BG, RESET));
    }
}
