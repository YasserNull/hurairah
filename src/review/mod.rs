// /code-reviewer: when a part of code has been written (a step of /steps, after its check passed; with /steps
// off, an answer that changed files), the reviewer reads what changed (diff.rs) and looks for bugs, logic
// errors, useless code and a clearly better algorithm, without nitpicking. It is asked at the end of the chat
// as the main request sends it (advisor::in_chat_with), so the server reads only its message; when it finds
// nothing, its message is not kept. Its findings go back to the model as a turn of their own (fix, run the
// check again), at most MAX_ROUNDS rounds per part; what is still open after that is written to
// .hurairah/review.md and counted in the request's summary line.

pub mod diff;

use crate::json::Json;
use std::fs;
use std::io::Write;
use std::path::Path;

pub const REVIEWER: &str = include_str!("../../include/experts/reviewer.txt");
pub const MAX_ROUNDS: usize = 2; // review, fix, review, fix: then the work goes on and what is left is written down
pub const MAX_FINDINGS: usize = 12; // only stops a broken reply from filling the turn
pub const MAX_DIFF: usize = 16_000; // bytes of changes the reviewer reads at most (the start and the end are kept)

pub const ANSWER_ROOM: u64 = 2048; // tokens of the context left for the reviewer's answer: one cut short reads as "nothing to fix"

// a small script's reviewer found that a word counter miscounts the bytes of a file that is not text; the fix took longer
// than the script
pub const SMALL: &str = "(This is a small program. Report only what goes wrong when it is used the way the request means it; rare input that the request says nothing of is no finding.)";

pub const NOTE: &str = "[This message is from the assistant's code reviewer, not the user, and it is not part of the chat: answer it with text only, in the form it asks for, and call no tool.]";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Bug,
    Logic,
    Useless,
    Algorithm,
}

impl Kind {
    pub fn named(s: &str) -> Option<Kind> {
        Some(match s.trim().to_lowercase().as_str() {
            "bug" | "error" => Kind::Bug,
            "logic" => Kind::Logic,
            "useless" | "unused" | "dead" => Kind::Useless,
            "algorithm" | "better-algorithm" | "performance" => Kind::Algorithm,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Bug => "bug",
            Kind::Logic => "logic",
            Kind::Useless => "useless",
            Kind::Algorithm => "algorithm",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub kind: Kind,
    pub place: String,
    pub what: String,
    pub why: String,
    pub fix: String,
}

impl Finding {
    pub fn line(&self) -> String {
        let mut s = format!("{} at {}: {} (why: {})", self.kind.name(), self.place, self.what, self.why);
        if !self.fix.is_empty() {
            s.push_str(&format!("; fix: {}", self.fix));
        }
        s
    }
}

// The reviewer's answer: OK, or ISSUE lines. A line with an unknown kind, or without what is wrong or without
// its reason, is not counted: a finding the reviewer cannot ground is the nitpick this is meant to leave out.
// Lines that are not ISSUE lines (a word before, thinking left in) are passed over.
pub fn parse(text: &str) -> Vec<Finding> {
    let mut v: Vec<Finding> = Vec::new();
    for l in text.lines() {
        let l = l.trim().trim_start_matches(['-', '*', ' ']).trim();
        let Some(rest) = l.strip_prefix("ISSUE:").or_else(|| l.strip_prefix("Issue:")) else { continue };
        let parts: Vec<&str> = rest.split('|').map(str::trim).collect();
        if parts.len() < 4 {
            continue;
        }
        let Some(kind) = Kind::named(parts[0]) else { continue };
        let (what, why) = (parts[2], parts[3]);
        if what.is_empty() || why.is_empty() || why.eq_ignore_ascii_case("none") || why == "-" {
            continue;
        }
        let f = Finding { kind, place: parts[1].to_string(), what: what.to_string(), why: why.to_string(), fix: parts[4..].join(" | ") };
        if !v.iter().any(|x| x.place == f.place && x.what == f.what) {
            v.push(f);
        }
        if v.len() >= MAX_FINDINGS {
            break;
        }
    }
    v
}

// the reviewer's message: its instructions, the step the part was written for, and what changed
pub fn request(step: &str, changes: &str, round: usize) -> Vec<Json> {
    let mut u = String::from(REVIEWER.trim_end());
    u.push_str(&format!("\n\nThe step: {}\n", step.trim()));
    if round > 1 {
        u.push_str("The assistant has just fixed what you found in this part the last time; check the part as it is now, and do not report again what is fixed.\n");
    }
    u.push_str(&format!("\nWhat changed (=== a file; @@ the line in the file where the lines below start; - a line taken out, + a line put in):\n{}\n", changes.trim_end()));
    vec![Json::obj(vec![("role", Json::str("user")), ("content", Json::str(&u))])]
}

// the turn that gives the model the findings: fix each one (or, where the code is right, say why in a comment),
// then run the part's check again
pub fn fix_prompt(step: &str, found: &[Finding], round: usize) -> String {
    let mut s = format!("The code reviewer read the part you just wrote ({}) and found {}:\n", step.trim(), plural(found.len(), "thing"));
    for (i, f) in found.iter().enumerate() {
        s.push_str(&format!("{}. {}\n", i + 1, f.line()));
    }
    s.push_str("Fix each of them in this part with the edit tool, changing only the lines the finding needs. Where a finding is wrong because the line is there for a reason, keep the line and write that reason in a short comment above it instead. Then run the part's check again with the command tool and fix until it passes. Say in one line per finding what you did.");
    if round >= MAX_ROUNDS {
        s.push_str(" This is the last round of fixes for this part.");
    }
    s
}

fn plural(n: usize, w: &str) -> String {
    format!("{} {}{}", n, w, if n == 1 { "" } else { "s" })
}

// the line shown under the review: what it found, by kind
pub fn summary(found: &[Finding]) -> String {
    if found.is_empty() {
        return "nothing to fix".into();
    }
    let mut kinds: Vec<(Kind, usize)> = Vec::new();
    for f in found {
        match kinds.iter_mut().find(|k| k.0 == f.kind) {
            Some(k) => k.1 += 1,
            None => kinds.push((f.kind, 1)),
        }
    }
    let k: Vec<String> = kinds.iter().map(|(k, n)| format!("{} {}", n, k.name())).collect();
    format!("{}: {}", plural(found.len(), "finding"), k.join(", "))
}

// what is still open after the last round, written to the project's .hurairah/review.md (one entry each time)
pub fn log(path: &Path, when: &str, step: &str, files: &[String], left: &[Finding]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let new = !path.exists();
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path)?;
    if new {
        writeln!(f, "# Code review: findings still open\n\nWhat the code reviewer found that was not fixed after {} rounds. Each entry: when, the step, the files, the findings.\n", MAX_ROUNDS)?;
    }
    writeln!(f, "## {} · {}\n", when, step.trim())?;
    if !files.is_empty() {
        writeln!(f, "files: {}\n", files.join(", "))?;
    }
    for x in left {
        writeln!(f, "- {}", x.line())?;
    }
    writeln!(f)?;
    Ok(())
}
