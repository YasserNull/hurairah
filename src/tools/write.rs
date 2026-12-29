// The write tool and the rule it keeps with the command tool (/edit-only, on by default): a whole file is
// written only when it is new or empty. A file that exists and has text is changed with the edit tool, only
// in the lines that need it, so a fix never comes as the whole file written again (which loses what was right
// in it and hides what changed). A new file is written in parts: the first part, then the next ones with
// append, which is allowed only for a file this request started with the write tool.
//
// The command tool keeps the same rule for code files: a command that would write over one that exists and
// has text (`>`, `tee`, `cp`, `mv`, `dd of=`), or change it in place outside the edit tool (`sed -i`,
// `perl -i`), is not run. `>>` appends and is not a rewrite; logs, notes,
// /dev/null and paths outside the folder are not code files of the project and are not checked.

use super::edit::{resolve, shown};
use crate::json::Json;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

// the lines of a file that exists and has text (not only spaces); None when it is missing or empty
pub fn has_text(path: &Path) -> Option<usize> {
    let t = fs::read(path).ok()?;
    if t.iter().all(|b| b.is_ascii_whitespace()) {
        return None;
    }
    Some(String::from_utf8_lossy(&t).lines().count().max(1))
}

// what the model is told when it would write a whole file over one that exists
pub fn refusal(shown: &str, lines: usize) -> String {
    format!(
        "{} exists and has {} lines, so it is not written again whole. Change it with the edit tool: only the lines that need it, one edit per place (read those lines first). A whole file is written only when it is new or empty.",
        shown, lines
    )
}

// what the model is told when a command would change a code file in place (sed -i, perl -i)
pub fn in_place_refusal(shown: &str) -> String {
    format!(
        "this command changes {} in place, outside the edit tool. Change a file that exists with the edit tool: only the lines that need it, one edit per place, so the change is shown and checked.",
        shown
    )
}

// A file this short that gets a program many times its size is a start that is filled in, not a fix that comes as the
// whole file again: a real run's program was refused twice for the 17 lines of an empty window that it was to replace
pub const SHORT_FILE: usize = 40;

fn outgrown(old: usize, new: usize) -> bool {
    old <= SHORT_FILE && new > SHORT_FILE && new >= old * 3
}

// may the write go? new: its lines; guard: /edit-only; created: the files this request started with the write tool
pub fn check(path: &Path, shown: &str, append: bool, new: usize, created: &HashSet<PathBuf>, guard: bool) -> Result<(), String> {
    if !guard {
        return Ok(());
    }
    match has_text(path) {
        None => Ok(()),
        Some(_) if append && created.contains(path) => Ok(()),
        Some(n) if !append && outgrown(n, new) => Ok(()),
        Some(n) => Err(refusal(shown, n)),
    }
}

#[derive(Debug)]
pub struct Wrote {
    pub text: String,    // what the model gets back
    pub path: PathBuf,   // the file
    pub lines: usize,    // lines written in this call
    pub started: bool,   // the file was new or empty, or written over whole: this call started it
}

// the write: checked, then the folders made and the text written (or added at the end with append)
pub fn run(cwd: &Path, args: &Json, created: &HashSet<PathBuf>, guard: bool) -> Result<Wrote, String> {
    let p = args.get("path").and_then(|x| x.as_str()).unwrap_or("");
    let path = resolve(cwd, p)?;
    let content = args.get("content").and_then(|x| x.as_str()).ok_or("write needs \"content\": the text of the file (or of this part of it)")?;
    let append = matches!(args.get("append"), Some(Json::Bool(true))) || args.get("append").and_then(|x| x.as_str()) == Some("true");
    let name = shown(cwd, &path);
    if path.is_dir() {
        return Err(format!("{} is a folder", name));
    }
    check(&path, &name, append, content.lines().count(), created, guard)?;
    let was = has_text(&path);
    // (written over whole, the file is this request's own: its next parts can be added)
    let started = was.is_none() || !append;
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).map_err(|e| format!("could not make the folder for {}: {}", name, e))?;
    }
    let res = if append {
        fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut f| f.write_all(content.as_bytes()))
    } else {
        fs::write(&path, content)
    };
    res.map_err(|e| format!("could not write {}: {}", name, e))?;
    let lines = content.lines().count();
    let total = has_text(&path).unwrap_or(0);
    let mut text = if append { format!("added {} lines to {} (it has {} lines now)", lines, name, total) } else { format!("wrote {} lines to {}", lines, name) };
    if let Some(n) = was.filter(|_| !append) {
        text.push_str(&format!(" (in the place of the {} lines it had)", n));
    }
    if lines > super::command::LONG_LINES {
        text.push_str(&format!("\n\n{}", super::command::parts_text(lines)));
    }
    Ok(Wrote { text, path, lines, started })
}

// ---- the command tool: writes over code files ----

// the words of a command, with the operators that matter here apart: > >| >> &> and | ; & && ||
pub(crate) fn words(line: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut it = line.chars().peekable();
    let push = |v: &mut Vec<String>, cur: &mut String| {
        if !cur.is_empty() {
            v.push(std::mem::take(cur));
        }
    };
    while let Some(c) = it.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if c == '\\' && q == '"' {
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            } else {
                cur.push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '\\' => {
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            ' ' | '\t' => push(&mut v, &mut cur),
            // a newline outside quotes ends a command, as ; does (inside quotes it is part of the word)
            '\n' => {
                push(&mut v, &mut cur);
                v.push(";".into());
            }
            '>' => {
                // 2> and &> keep their number or & with the operator
                let mut op = if cur == "&" || cur.chars().all(|d| d.is_ascii_digit()) && !cur.is_empty() { std::mem::take(&mut cur) } else { String::new() };
                push(&mut v, &mut cur);
                op.push('>');
                if matches!(it.peek(), Some('>') | Some('|') | Some('&')) {
                    op.push(it.next().unwrap());
                }
                v.push(op);
            }
            '|' | ';' | '&' => {
                push(&mut v, &mut cur);
                let mut op = c.to_string();
                if it.peek() == Some(&c) {
                    op.push(it.next().unwrap());
                }
                v.push(op);
            }
            // a comment runs to the end of its line
            '#' if cur.is_empty() => {
                while it.peek().is_some_and(|c| *c != '\n') {
                    it.next();
                }
            }
            c => cur.push(c),
        }
    }
    push(&mut v, &mut cur);
    v
}

// the command's lines without the bodies of here-documents (the text a command writes is not command)
pub(crate) fn command_lines(cmd: &str) -> Vec<&str> {
    let mut v = Vec::new();
    let mut until: Option<(String, bool)> = None;
    for l in cmd.lines() {
        if let Some((end, tabs)) = &until {
            let t = if *tabs { l.trim_start_matches('\t') } else { l };
            if t.trim_end() == end {
                until = None;
            }
            continue;
        }
        v.push(l);
        if let Some(i) = l.find("<<") {
            let rest = &l[i + 2..];
            if rest.starts_with('<') {
                continue; // <<< a here-string: one line
            }
            let tabs = rest.starts_with('-');
            let rest = rest.trim_start_matches('-').trim_start();
            let end: String = rest.chars().take_while(|c| !c.is_whitespace() && !matches!(c, ';' | '|' | '&' | '>' | ')')).collect();
            let end = end.trim_matches(|c| c == '\'' || c == '"').to_string();
            if !end.is_empty() {
                until = Some((end, tabs));
            }
        }
    }
    v
}

// the files a command would write whole: redirect targets (> >| &> N>), tee's files (without -a), the last
// path of cp, mv and install, and dd's of=; and the files sed -i and perl -i change in place, marked with a
// leading \u{1} (their script is an argument too, but it is never the path of a file that exists)
pub fn targets(cmd: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    // the whole command at once: a quoted string may run over several lines
    {
        let w = words(&command_lines(cmd).join("\n"));
        let mut seg: Vec<&str> = Vec::new();
        let mut i = 0;
        let mut segs: Vec<Vec<&str>> = Vec::new();
        while i < w.len() {
            let t = w[i].as_str();
            if t.ends_with('>') || t.ends_with(">|") {
                // a write over: > >| &> 2> (not >> and not 2>&1, which only points one output at another)
                if !t.ends_with(">>") {
                    if let Some(n) = w.get(i + 1) {
                        if !n.starts_with('&') {
                            v.push(n.clone());
                        }
                    }
                }
                i += 2;
                continue;
            }
            if t.ends_with(">>") || t.ends_with(">&") {
                i += 2;
                continue;
            }
            if matches!(t, "|" | "||" | ";" | "&" | "&&") {
                segs.push(std::mem::take(&mut seg));
            } else {
                seg.push(t);
            }
            i += 1;
        }
        segs.push(seg);
        for s in segs {
            let s: Vec<&str> = s.into_iter().skip_while(|x| matches!(*x, "sudo" | "env" | "command" | "time") || x.contains('=') && !x.starts_with('-')).collect();
            let Some(prog) = s.first() else { continue };
            let args: Vec<&str> = s[1..].to_vec();
            let paths: Vec<&str> = args.iter().copied().filter(|a| !a.starts_with('-')).collect();
            match prog.rsplit('/').next().unwrap_or(prog) {
                "tee" if !args.iter().any(|a| *a == "-a" || *a == "--append") => v.extend(paths.iter().map(|p| p.to_string())),
                "cp" | "mv" | "install" if paths.len() >= 2 => {
                    let dest = paths[paths.len() - 1];
                    // into a folder: the files keep their names there
                    for src in &paths[..paths.len() - 1] {
                        v.push(format!("{}\u{0}{}", dest, src.rsplit('/').next().unwrap_or(src)));
                    }
                }
                "dd" => v.extend(args.iter().filter_map(|a| a.strip_prefix("of=")).map(|p| p.to_string())),
                "sed" | "perl" if args.iter().any(|a| in_place_flag(a)) => v.extend(paths.iter().map(|p| format!("\u{1}{}", p))),
                _ => {}
            }
        }
    }
    v
}

// -i, -i.bak, --in-place, or -i in a group of short flags (sed -Ei, perl -pi -e); not perl's -I (include) or
// -M (modules)
fn in_place_flag(a: &str) -> bool {
    if a == "--in-place" || a.starts_with("--in-place=") || a.starts_with("-i") {
        return true;
    }
    let Some(f) = a.strip_prefix('-') else { return false };
    if f.starts_with('-') || f.starts_with('M') || f.starts_with('I') || f.starts_with('e') {
        return false;
    }
    let letters: String = f.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    letters.contains('i')
}

#[derive(Debug, Clone, PartialEq)]
pub struct Overwrite {
    pub file: String,   // from the folder
    pub lines: usize,   // its lines now
    pub in_place: bool, // sed -i or perl -i, not a write of the whole file
}

impl Overwrite {
    // what the model gets back
    pub fn refusal(&self) -> String {
        if self.in_place {
            in_place_refusal(&self.file)
        } else {
            refusal(&self.file, self.lines)
        }
    }
}

// the first code file (new or not) the command would write or change, as the folder shows it; None when it
// writes no code file (or the path is one the shell works out)
pub fn writes_code(cmd: &str, cwd: &Path) -> Option<String> {
    for t in targets(cmd) {
        let t = t.trim_start_matches('\u{1}');
        let dest = t.split_once('\u{0}').map(|x| x.0).unwrap_or(t);
        if dest.contains(['$', '`', '*', '?', '~']) || dest.is_empty() {
            continue;
        }
        let Ok(path) = resolve(cwd, dest) else { continue };
        let rel = shown(cwd, &path);
        if crate::review::diff::is_code(&rel) && !path.starts_with(cwd.join(".hurairah")) && !path.starts_with(cwd.join(".git")) {
            return Some(rel);
        }
    }
    None
}

// the first code file of the project the command would write over whole or change in place (None: it may run)
pub fn overwrites(cmd: &str, cwd: &Path) -> Option<Overwrite> {
    for t in targets(cmd) {
        let (t, in_place) = match t.strip_prefix('\u{1}') {
            Some(x) => (x.to_string(), true),
            None => (t, false),
        };
        // cp/mv: the destination, or the file of that name inside it when it is a folder
        let (dest, name) = match t.split_once('\u{0}') {
            Some((d, n)) => (d.to_string(), Some(n.to_string())),
            None => (t.clone(), None),
        };
        // a path the shell works out ($VAR, ~, a glob) cannot be known before it runs
        if dest.contains(['$', '`', '*', '?', '~']) || dest.is_empty() {
            continue;
        }
        let Ok(mut path) = resolve(cwd, &dest) else { continue };
        if let Some(n) = name {
            if path.is_dir() {
                path = path.join(n);
            }
        }
        let rel = shown(cwd, &path);
        if !crate::review::diff::is_code(&rel) || path.starts_with(cwd.join(".hurairah")) || path.starts_with(cwd.join(".git")) {
            continue;
        }
        if let Some(n) = has_text(&path) {
            return Some(Overwrite { file: rel, lines: n, in_place });
        }
    }
    None
}

// The longest run of zero values in a row in a file's text (0, 0x00, 0.0, 0b0, between separators), when it is long
// enough to be data left as a placeholder: a real run's step wrote a font table that was all zeros and called it done
pub const ZERO_RUN: usize = 48;

pub fn zero_run(text: &str) -> Option<usize> {
    let (mut run, mut best) = (0usize, 0usize);
    for w in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')).filter(|w| !w.is_empty()) {
        let w = w.trim_end_matches(['u', 'U', 'l', 'L', 'f', 'F']);
        let zero = matches!(w, "0" | "00" | "0.0" | "0.") || ((w.starts_with("0x") || w.starts_with("0X") || w.starts_with("0b")) && w.len() > 2 && w[2..].chars().all(|c| c == '0'));
        if zero {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    (best >= ZERO_RUN).then_some(best)
}

// what the model gets with a write or edit that leaves such a run
pub fn zero_note(n: usize) -> String {
    format!("Note: this file now holds {} zero values in a row. If that is data the step must provide (a font, an image, a table, a sound), it is a placeholder: the step is not done until the real data is there.", n)
}

#[cfg(test)]
mod zero_tests {
    use super::*;

    #[test]
    fn a_table_of_zeros_is_found_and_real_data_is_not() {
        let zeros = format!("static const unsigned char font[] = {{ {} }};", vec!["0x00"; 60].join(", "));
        assert_eq!(zero_run(&zeros), Some(60));
        let real = format!("static const unsigned char font[] = {{ {} }};", (0..60).map(|i| format!("0x{:02x}", i * 7 % 256)).collect::<Vec<_>>().join(", "));
        assert_eq!(zero_run(&real), None);
        assert_eq!(zero_run("int a = 0; int b = 0;"), None);
    }
}
