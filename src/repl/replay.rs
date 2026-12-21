// /resume: the saved chat drawn again, every turn, as it looked when it was written: the questions with
// the › mark, the answers (markdown unless /raw), a line for each tool call, the thinking only when
// /thinking shows it. Tool results are not drawn (the live chat shows only their lines either).

use crate::json::Json;
use crate::render::Md;

// `md`: draw answers as markdown; `color`: escape codes at all (a terminal); `thinking`: the saved thinking too
pub fn replay(messages: &[Json], md: bool, color: bool, thinking: bool, cols: usize) -> String {
    let (dim, cyan, reset) = if color { ("\x1b[2m", "\x1b[1;36m", "\x1b[0m") } else { ("", "", "") };
    let text = |m: &Json, k: &str| m.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let one = |t: &str| -> String {
        let l = t.split_whitespace().collect::<Vec<_>>().join(" ");
        let n = cols.saturating_sub(4).max(10);
        if l.chars().count() > n { l.chars().take(n - 1).collect::<String>() + "…" } else { l }
    };
    let mut out = String::new();
    let mut after_summary = false;
    for m in messages {
        // a compaction: one line where it happened, not the summary (the turns before it are drawn from the archive)
        if crate::compact::is_summary(m) {
            if !out.is_empty() && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(&format!("{}· the chat was compacted here: the model went on from a summary{}\n\n", dim, reset));
            after_summary = true;
            continue;
        }
        if std::mem::take(&mut after_summary) && text(m, "role") == "assistant" && text(m, "content") == crate::compact::ACK {
            continue;
        }
        match text(m, "role").as_str() {
            "user" => {
                let mut t = text(m, "content");
                // the note an @mention added is not what was typed
                if let Some(i) = ["\n\n(The user named", "\n\n(The work needs skills", "\n\n(Load the saved skills"].iter().filter_map(|m| t.find(m)).min() {
                    t.truncate(i);
                }
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                out.push_str(&format!("{}›{} {}\n\n", cyan, reset, t.trim_end().replace('\n', "\n  ")));
            }
            "assistant" => {
                let think = text(m, "reasoning");
                if !think.trim().is_empty() {
                    if thinking {
                        out.push_str(&format!("{}{}{}\n\n", dim, think.trim_matches('\n'), reset));
                    } else {
                        out.push_str(&format!("{}· thought{}\n", dim, reset));
                    }
                }
                let c = text(m, "content");
                if !c.trim().is_empty() {
                    let c = c.trim_matches('\n');
                    if md && color {
                        let mut r = Md::default();
                        out.push_str(&r.feed(c));
                        out.push_str(&r.flush());
                    } else {
                        out.push_str(c);
                    }
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                }
                for call in m.get("tool_calls").and_then(Json::as_arr).unwrap_or(&[]) {
                    let f = call.get("function");
                    let name = f.and_then(|f| f.get("name")).and_then(Json::as_str).unwrap_or("?");
                    let args = f.and_then(|f| f.get("arguments")).and_then(Json::as_str).unwrap_or("");
                    let args = if args.trim() == "{}" { "" } else { args };
                    out.push_str(&format!("{}·{} {}\n", dim, reset, one(&format!("{} {}", name, args)).trim_end()));
                }
            }
            _ => {} // the system prompt and tool results
        }
    }
    out
}
