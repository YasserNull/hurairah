// loop.md: what was repeated, where, and what was done about it. One entry per repeat caught, by hurairah (a
// repeated tool call or answer, a turn ended) or by the server (repeated text or thinking, from the reply's
// strata_repeat), so the user can see exactly which kind of repeat it was. In the project's .hurairah/ folder,
// else in hurairah's home folder. Entries are only added; the file is the user's to read or delete.

use std::io::Write;
use std::path::{Path, PathBuf};

pub struct Entry {
    pub kind: String,         // "tool call", "answer", "call limit", "thinking", "answer (server)"...
    pub by: &'static str,     // "hurairah" or "server"
    pub what: String,         // the repeated call, or text
    pub matched: String,      // what it repeated (call 8 of this request...), may be empty
    pub action: String,       // what was done about it
    pub step: Option<String>, // the /steps step it happened in
}

pub const WHAT_CHARS: usize = 2000;
pub const VALUE_CHARS: usize = 400; // of each argument of a call (a whole file written by a command is cut)

// a call for the log: its tool, then each argument on its own line, long ones cut with their length
pub fn call_text(name: &str, args: &str) -> String {
    let cut = |t: &str| {
        let n = t.chars().count();
        if n <= VALUE_CHARS {
            t.to_string()
        } else {
            format!("{}\n[... {} more characters, {} in all]", t.chars().take(VALUE_CHARS).collect::<String>(), n - VALUE_CHARS, n)
        }
    };
    let mut out = format!("tool: {}", name.trim());
    match crate::json::parse(args.trim()) {
        Ok(crate::json::Json::Obj(kv)) => {
            for (k, v) in kv {
                let text = match &v {
                    crate::json::Json::Str(t) => t.clone(),
                    other => other.dump(),
                };
                out.push_str(&format!("\n{}: {}", k, cut(&text)));
            }
        }
        _ if !args.trim().is_empty() => out.push_str(&format!("\narguments: {}", cut(args.trim()))),
        _ => {}
    }
    out
}

// a call as the repeat log keeps it ("name {json}", repeat::Log's key) back to its text
pub fn key_text(key: &str) -> String {
    match key.split_once(' ') {
        Some((name, args)) => call_text(name, args),
        None => call_text(key, ""),
    }
}

pub fn path(project_root: Option<&Path>) -> PathBuf {
    match project_root {
        Some(r) => r.join(crate::project::DIR).join("loop.md"),
        None => crate::session::home().join("loop.md"),
    }
}

pub fn format(e: &Entry, secs: u64) -> String {
    // the call limit is no repeat: it is named as what it is
    let limit = e.kind == "call limit";
    let title = if limit { "call limit reached".to_string() } else { format!("repeated {}", e.kind) };
    let mut s = format!("## {} UTC · {} ({})\n\n", crate::research::store::stamp(secs), title, e.by);
    if let Some(st) = &e.step {
        s.push_str(&format!("- step: {}\n", st));
    }
    if !e.matched.is_empty() {
        s.push_str(&format!("- {}: {}\n", if limit { "why" } else { "same as" }, e.matched));
    }
    s.push_str(&format!("- done: {}\n", e.action));
    let total = e.what.chars().count();
    let mut what: String = e.what.chars().take(WHAT_CHARS).collect();
    if total > WHAT_CHARS {
        what.push_str(&format!("\n[... {} more characters]", total - WHAT_CHARS));
    }
    // a fence longer than any run of backticks in the text, so the text cannot close it
    let mut fence = "```".to_string();
    while what.contains(&fence) {
        fence.push('`');
    }
    s.push_str(&format!("- {}:\n\n{}\n{}\n{}\n\n", if limit { "the call it wanted" } else { "repeated" }, fence, what.trim_end(), fence));
    s
}

pub fn write(path: &Path, e: &Entry, secs: u64) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let new = !path.exists();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    if new {
        f.write_all(b"# Repeats caught\n\nWhat hurairah and the server caught repeating, newest last.\n\n")?;
    }
    f.write_all(format(e, secs).as_bytes())
}
