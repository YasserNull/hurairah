// The edit tool: changes part of a file that exists, so a fix touches only the lines it needs and the rest of
// the file stays as it was. Two forms:
//   text   "old" -> "new": the old text must be in the file exactly once; 0 or several matches is an error
//          that says how many (and where), so the model can give more of the lines around it
//   lines  "start".."end" -> "new": lines start to end (from 1, both in) become the new lines; end = start - 1
//          puts the new lines before line start, and an empty "new" takes the lines out
// The model gets back a short diff and the new lines around the change with their numbers.

use crate::json::Json;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const CONTEXT: usize = 3; // lines shown around the change, with their new numbers
pub const MAX_DIFF: usize = 40; // lines of - and of + shown at most (the change itself is whole in the file)

#[derive(Debug, Clone, PartialEq)]
pub enum Form {
    Text { old: String, new: String },
    Lines { start: usize, end: usize, new: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edited {
    pub text: String,         // the whole file after the edit
    pub start: usize,         // the first changed line, from 1 (in both the old and the new file)
    pub removed: Vec<String>, // the old lines that were changed
    pub added: Vec<String>,   // the new lines in their place
    pub before: usize,        // lines in the file before the edit
    pub after: usize,         // lines in the file after it
}

impl Edited {
    // lines of the file this edit changed: the larger side, so a replacement counts once
    pub fn changed(&self) -> usize {
        self.removed.len().max(self.added.len())
    }
}

fn num(v: &Json, key: &str) -> Option<usize> {
    let x = v.get(key)?;
    x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok())).filter(|n| *n >= 0.0).map(|n| n as usize)
}

// the form from the call's arguments
pub fn form(args: &Json) -> Result<Form, String> {
    let s = |k: &str| args.get(k).and_then(|x| x.as_str()).map(|x| x.to_string());
    let new = s("new").ok_or("edit needs \"new\": the text that goes in (an empty string takes the old text or lines out)")?;
    if let Some(old) = s("old") {
        if old.is_empty() {
            return Err("\"old\" is empty: give the exact text to replace, or use start and end (line numbers) to put lines in".into());
        }
        return Ok(Form::Text { old, new });
    }
    match (num(args, "start"), num(args, "end")) {
        (Some(start), Some(end)) => Ok(Form::Lines { start, end, new }),
        (Some(start), None) => Ok(Form::Lines { start, end: start, new }),
        _ => Err("edit needs either \"old\" (the exact text to replace) or \"start\" and \"end\" (the lines to replace, from 1)".into()),
    }
}

// the line (from 1) a byte offset is on
fn line_at(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn split(text: &str) -> Vec<&str> {
    text.lines().collect()
}

// the new text of the file, or why the edit cannot be made
pub fn apply(text: &str, f: &Form) -> Result<Edited, String> {
    let new_text = match f {
        Form::Text { old, new } => {
            let at: Vec<usize> = text.match_indices(old.as_str()).map(|(i, _)| i).collect();
            match at.len() {
                1 => {
                    let mut t = String::with_capacity(text.len() + new.len());
                    t.push_str(&text[..at[0]]);
                    t.push_str(new);
                    t.push_str(&text[at[0] + old.len()..]);
                    t
                }
                0 => {
                    return Err("the old text was found 0 times in the file. Read the lines first and copy them exactly, spaces and indentation included, or give start and end (line numbers) instead.".into());
                }
                n => {
                    let lines: Vec<String> = at.iter().take(10).map(|i| line_at(text, *i).to_string()).collect();
                    return Err(format!(
                        "the old text was found {} times in the file (at lines {}): it must match exactly once. Give more of the lines around the place you mean, or give start and end (line numbers) instead.",
                        n,
                        lines.join(", ")
                    ));
                }
            }
        }
        Form::Lines { start, end, new } => {
            let lines = split(text);
            let n = lines.len();
            if *start < 1 || *start > n + 1 || *end + 1 < *start || *end > n {
                return Err(format!(
                    "lines {} to {} are not in the file, which has {} lines: start is from 1 to {}, end from start - 1 (to put lines in before start) to {}.",
                    start,
                    end,
                    n,
                    n + 1,
                    n
                ));
            }
            // the file's own line ends and its last newline are kept
            let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let mut v: Vec<&str> = lines[..start - 1].to_vec();
            v.extend(split(new));
            v.extend_from_slice(&lines[*end..]);
            let mut t = v.join(eol);
            if !t.is_empty() && (text.ends_with('\n') || text.is_empty()) {
                t.push_str(eol);
            }
            t
        }
    };
    let (a, b) = (split(text), split(&new_text));
    // the changed lines: what is left once the same lines at the start and the end are taken off
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    Ok(Edited {
        start: pre + 1,
        removed: a[pre..a.len() - suf].iter().map(|s| s.to_string()).collect(),
        added: b[pre..b.len() - suf].iter().map(|s| s.to_string()).collect(),
        before: a.len(),
        after: b.len(),
        text: new_text,
    })
}

// what the model gets back: what changed, as a short diff, and the new lines around it with their numbers
pub fn report(path: &str, e: &Edited) -> String {
    let mut s = if e.removed.is_empty() && e.added.is_empty() {
        format!("{}: nothing changed (the new text is the same as the old)\n", path)
    } else if e.removed.is_empty() {
        format!("edited {}: {} line(s) put in at line {} (the file has {} lines now)\n", path, e.added.len(), e.start, e.after)
    } else {
        format!(
            "edited {}: lines {}-{} replaced by {} line(s) (the file has {} lines now)\n",
            path,
            e.start,
            e.start + e.removed.len() - 1,
            e.added.len(),
            e.after
        )
    };
    let side = |s: &mut String, mark: char, lines: &[String]| {
        for (k, l) in lines.iter().enumerate().take(MAX_DIFF) {
            s.push_str(&format!("{}{} {}\n", mark, e.start + k, l));
        }
        if lines.len() > MAX_DIFF {
            s.push_str(&format!("{} ... {} more\n", mark, lines.len() - MAX_DIFF));
        }
    };
    side(&mut s, '-', &e.removed);
    side(&mut s, '+', &e.added);
    let lines = split(&e.text);
    if !lines.is_empty() {
        let from = e.start.saturating_sub(CONTEXT).max(1);
        let to = (e.start + e.added.len().max(1) - 1 + CONTEXT).min(lines.len());
        if from <= to {
            s.push_str("around the change now:\n");
            for i in from..=to {
                s.push_str(&format!("{:>5} | {}\n", i, lines[i - 1]));
            }
        }
    }
    s.trim_end().to_string()
}

// the path the model gave, inside the folder hurairah runs in (where the command tool runs too)
pub fn resolve(cwd: &Path, path: &str) -> Result<PathBuf, String> {
    let p = path.trim();
    if p.is_empty() {
        return Err("no path: give the file's path from the folder you work in".into());
    }
    let full = if Path::new(p).is_absolute() { PathBuf::from(p) } else { cwd.join(p) };
    // the path as written, with . and .. worked out, so it cannot leave the folder
    let mut out = PathBuf::new();
    for c in full.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    if !out.starts_with(cwd) {
        return Err(format!("{} is outside the folder you work in ({})", p, cwd.display()));
    }
    Ok(out)
}

// ---- a rewrite made of edits (/edit-only) ----

// a file of at most this many lines is small enough to change whole; past it, edits that replace or take out more
// than half of its lines (one edit, or the edits of one step added up) are a rewrite and are refused. Lines put
// in count for nothing: adding a new function to a file is not rewriting it
pub const SMALL: usize = 40;

// base: the file's lines when this step first touched it; so_far: lines of it this step's edits replaced or took
// out already; this: lines of it this edit replaces or takes out
pub fn too_big(base: usize, so_far: usize, this: usize) -> bool {
    let sum = so_far + this;
    base > SMALL && sum > SMALL && sum * 2 > base
}

// what the model is told when an edit would rewrite most of the file
pub fn too_big_note(shown: &str, base: usize, so_far: usize, this: usize) -> String {
    let step = if so_far > 0 { format!(" (with the {} lines this step's edits replaced before, {})", so_far, so_far + this) } else { String::new() };
    format!(
        "this edit would replace or remove {} of the {} lines of {}{}: more than half of the file, which is writing it again. Make smaller edits: each one only the lines around one place that needs the change (a few lines, one function at most), and leave the lines that are right as they are.",
        this, base, shown, step
    )
}

// the edit read from the file, made, and written back; the text for the model and the edit
pub fn run(cwd: &Path, args: &Json) -> Result<(String, Edited), String> {
    run_checked(cwd, args, |_, _| Ok(()))
}

// the same, with a check of the edit before it is written (the rewrite guard)
pub fn run_checked(cwd: &Path, args: &Json, check: impl FnOnce(&Path, &Edited) -> Result<(), String>) -> Result<(String, Edited), String> {
    let (path, f, text) = prepare(cwd, args)?;
    let e = apply(&text, &f)?;
    check(&path, &e)?;
    fs::write(&path, &e.text).map_err(|x| format!("could not write {}: {}", shown(cwd, &path), x))?;
    Ok((report(&shown(cwd, &path), &e), e))
}

// the file and the form, read and checked, before anything is written
pub fn prepare(cwd: &Path, args: &Json) -> Result<(PathBuf, Form, String), String> {
    let p = args.get("path").and_then(|x| x.as_str()).unwrap_or("");
    let path = resolve(cwd, p)?;
    let f = form(args)?;
    if !path.is_file() {
        return Err(format!("{} does not exist: the edit tool changes files that exist (a new file is written whole)", p.trim()));
    }
    let text = fs::read_to_string(&path).map_err(|x| format!("could not read {}: {}", p.trim(), x))?;
    Ok((path, f, text))
}

// the path as the model sees it: from the folder, when it is inside it
pub fn shown(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd).unwrap_or(path).display().to_string()
}
