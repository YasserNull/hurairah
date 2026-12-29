// Build and test errors as fix steps. When a command fails outside a step (a turn of its own, the testing turn,
// a review's fix turn) and its output names more than FEW errors in the project's files, they are not fixed there: the
// errors (file, line, message) go to the planner, which adds one fix step per error, or per group of errors in
// the same function, to the to-do list. Each fix step then gets only the lines around its errors and the
// function's first line, changes them with the edit tool, runs the same command again as its check, and is
// reviewed like any other step.
//
// The forms read are the usual compiler and test-runner ones:
//   error[E0425]: message            then   --> src/a.rs:12:5        (rustc)
//   src/a.c:12:5: error: message     src/a.go:12:5: message           (gcc, clang, go, many linters)
//   src/a.ts(12,5): error TS2304: message                             (tsc)
//   File "src/a.py", line 12, in f   ...   NameError: message         (a Python traceback)
//   panicked at src/a.rs:12:5:       then the message                 (a Rust test or program that panics)
// Only paths of files that exist in the folder count, so lines that merely look alike are left out.

use super::edit::{resolve, shown};
use std::path::Path;

pub const MAX_ERRORS: usize = 20; // read from one command at most (the first ones: later errors often follow from them)
pub const AROUND: usize = 20; // lines given to a fix step above and below its error
// this many errors or fewer are fixed in the turn that met them: a planner's turn, a step, its review and a new test for
// one wrong line cost a real run more than the program had
pub const FEW: usize = 3;
pub const MAX_ROUNDS: usize = 3; // failures made into fix steps in one request; past them the turn fixes as before

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub file: String, // from the folder commands run in
    pub line: usize,
    pub msg: String,
}

impl Error {
    pub fn place(&self) -> String {
        format!("{}:{}", self.file, self.line)
    }
}

// a project file named in the output: the path as the model sees it, when the file is there
fn project_file(cwd: &Path, p: &str) -> Option<String> {
    let p = p.trim().trim_start_matches("./");
    if p.is_empty() || p.contains(['<', '>', ' ']) {
        return None;
    }
    let full = resolve(cwd, p).ok()?;
    if !full.is_file() {
        return None;
    }
    let s = shown(cwd, &full);
    // build output and dependencies are not the project's own code
    if s.starts_with("target/") || s.contains("node_modules/") || s.starts_with(".hurairah/") {
        return None;
    }
    Some(s)
}

// "path:line" or "path:line:col" at the start of s: the path and the line, and what follows
fn path_line(s: &str) -> Option<(&str, usize, &str)> {
    // a path has no spaces; the line number follows the first ':' that has digits after it
    let mut from = 0;
    while let Some(k) = s[from..].find(':') {
        let i = from + k;
        let rest = &s[i + 1..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && i > 0 {
            let path = &s[..i];
            if path.contains(char::is_whitespace) {
                return None;
            }
            let mut after = &rest[digits.len()..];
            // :col
            if let Some(c) = after.strip_prefix(':') {
                let col: String = c.chars().take_while(|c| c.is_ascii_digit()).collect();
                after = if col.is_empty() { after } else { &c[col.len()..] };
            }
            return Some((path, digits.parse().ok()?, after));
        }
        from = i + 1;
    }
    None
}

fn is_warning(msg: &str) -> bool {
    let m = msg.trim_start().to_ascii_lowercase();
    m.starts_with("warning") || m.starts_with("note") || m.starts_with("help") || m.starts_with("info")
}

// the errors a command's output names in the project's files, in the order they come, each once
pub fn parse(output: &str, cwd: &Path) -> Vec<Error> {
    let mut v: Vec<Error> = Vec::new();
    let mut add = |file: String, line: usize, msg: &str| {
        let msg = msg.trim().trim_start_matches(':').trim().to_string();
        if line == 0 || v.iter().any(|e| e.file == file && e.line == line && e.msg == msg) || v.len() >= MAX_ERRORS {
            return;
        }
        v.push(Error { file, line, msg });
    };
    let lines: Vec<&str> = output.lines().collect();
    let mut pending: Option<String> = None; // rustc: the error line before its --> line
    let mut frame: Option<(String, usize)> = None; // Python: the last frame in a project file
    for (k, raw) in lines.iter().enumerate() {
        let l = raw.trim();
        // rustc
        if l.starts_with("error[") || l.starts_with("error:") {
            pending = Some(l.splitn(2, ':').nth(1).unwrap_or("").trim().to_string());
            continue;
        }
        if l.starts_with("warning") {
            pending = None;
            continue;
        }
        if let Some(rest) = l.strip_prefix("--> ") {
            if let (Some(msg), Some((p, n, _))) = (pending.take(), path_line(rest.trim())) {
                if let Some(f) = project_file(cwd, p) {
                    add(f, n, &msg);
                }
            }
            continue;
        }
        // a panic: "thread 'x' panicked at src/a.rs:12:5:" and the message on the next line
        if let Some(i) = l.find("panicked at ") {
            let rest = l[i + 12..].trim_start_matches('\'');
            if let Some((p, n, after)) = path_line(rest) {
                if let Some(f) = project_file(cwd, p) {
                    let msg = after.trim().trim_start_matches(':').trim();
                    let msg = if msg.is_empty() { lines.get(k + 1).map(|x| x.trim()).unwrap_or("panicked") } else { msg };
                    add(f, n, msg);
                }
            }
            continue;
        }
        // a Python traceback: remember the last frame in a project file; the error line ends it
        if let Some(rest) = l.strip_prefix("File \"") {
            if let Some((p, tail)) = rest.split_once('"') {
                let n: String = tail.trim_start_matches(", line ").chars().take_while(|c| c.is_ascii_digit()).collect();
                if let (Some(f), Ok(n)) = (project_file(cwd, p), n.parse::<usize>()) {
                    frame = Some((f, n));
                }
            }
            continue;
        }
        if !raw.starts_with(' ') && frame.is_some() && (l.contains("Error") || l.contains("Exception")) && l.contains(':') {
            let (f, n) = frame.take().unwrap();
            add(f, n, l);
            continue;
        }
        // tsc: path(line,col): error ...
        if let Some(i) = l.find("): error") {
            if let Some(o) = l[..i].rfind('(') {
                let n: String = l[o + 1..i].chars().take_while(|c| c.is_ascii_digit()).collect();
                if let (Some(f), Ok(n)) = (project_file(cwd, &l[..o]), n.parse::<usize>()) {
                    add(f, n, &l[i + 2..]);
                    continue;
                }
            }
        }
        // path:line[:col]: message (an error, not a warning or a note)
        if let Some((p, n, after)) = path_line(l) {
            if let Some(msg) = after.strip_prefix(':') {
                if !is_warning(msg) && !msg.trim().is_empty() {
                    if let Some(f) = project_file(cwd, p) {
                        add(f, n, msg.trim().trim_start_matches("error:").trim_start_matches("fatal error:"));
                    }
                }
            }
        }
    }
    v
}

// the exit code at the top of the command tool's result ("exit code 1 after 0.4s"); None: it did not end itself
pub fn exit_code(result: &str) -> Option<i32> {
    result.lines().next()?.strip_prefix("exit code ")?.split_whitespace().next()?.parse().ok()
}

// the errors of a command that failed (a nonzero exit) in the project's files; empty when it passed
pub fn failed(result: &str, cwd: &Path) -> Vec<Error> {
    match exit_code(result) {
        Some(c) if c != 0 => parse(result, cwd),
        _ => vec![],
    }
}

// ---- groups: the errors of one function go to one step ----

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub file: String,
    pub func: Option<(usize, String)>, // the definition the errors are in: its line and its first line
    pub errors: Vec<Error>,
}

impl Group {
    pub fn places(&self) -> String {
        self.errors.iter().map(|e| e.place()).collect::<Vec<_>>().join(", ")
    }
}

// the definition a line is in: the last one of the file's outline at or before it
pub fn enclosing(cwd: &Path, file: &str, line: usize) -> Option<(usize, String)> {
    let path = resolve(cwd, file).ok()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let outline = crate::init::scan::outline(crate::init::scan::lang_of(file), &text);
    outline
        .iter()
        .filter_map(|o| {
            let (n, t) = o.split_once(": ")?;
            Some((n.trim().parse::<usize>().ok()?, t.trim().to_string()))
        })
        .filter(|(n, _)| *n <= line)
        .last()
}

// errors in the same definition of the same file are one group; the rest one each
pub fn group(errors: &[Error], cwd: &Path) -> Vec<Group> {
    let mut v: Vec<Group> = Vec::new();
    for e in errors {
        let func = enclosing(cwd, &e.file, e.line);
        match v.iter_mut().find(|g| g.file == e.file && g.func.is_some() && g.func == func) {
            Some(g) => g.errors.push(e.clone()),
            None => v.push(Group { file: e.file.clone(), func, errors: vec![e.clone()] }),
        }
    }
    v
}

// the lines a fix step is given: AROUND lines above and below each error, numbered as they are now, and the
// first line of the definition they are in when that is above them
pub fn snippet(cwd: &Path, e: &Error) -> String {
    let Ok(path) = resolve(cwd, &e.file) else { return String::new() };
    let Ok(text) = std::fs::read_to_string(&path) else { return format!("({} could not be read)", e.file) };
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return format!("({} is empty now)", e.file);
    }
    let at = e.line.min(lines.len());
    let from = at.saturating_sub(AROUND).max(1);
    let to = (at + AROUND).min(lines.len());
    let mut s = format!("{} (lines {}-{}):\n", e.file, from, to);
    if let Some((n, _)) = enclosing(cwd, &e.file, at) {
        if n < from {
            s.push_str(&format!("{:>5} | {}\n  ... |\n", n, lines[n - 1]));
        }
    }
    for i in from..=to {
        s.push_str(&format!("{:>5}{}| {}\n", i, if i == at { ">" } else { " " }, lines[i - 1]));
    }
    s
}

// ---- the prompts ----

fn group_line(k: usize, g: &Group) -> String {
    let mut s = format!("{}. {}", k + 1, g.file);
    if let Some((n, f)) = &g.func {
        s.push_str(&format!(" in `{}` (line {})", f, n));
    }
    s.push('\n');
    for e in &g.errors {
        s.push_str(&format!("   - {}: {}\n", e.place(), e.msg));
    }
    s
}

// the turn that gives the errors to the planner: the to-do list gets the fix steps, nothing else is done
pub fn plan_prompt(cmd: &str, groups: &[Group], planner: Option<&str>) -> String {
    let n: usize = groups.iter().map(|g| g.errors.len()).sum();
    let mut s = format!("The command `{}` failed with {} error{} in the project's files, grouped by the function they are in:\n", cmd.trim(), n, if n == 1 { "" } else { "s" });
    for (k, g) in groups.iter().enumerate() {
        s.push_str(&group_line(k, g));
    }
    s.push_str(
        "\nDo not fix them in this turn. As the planner, add the fix steps to the to-do list with the to-do tool: one step per error, or one per group of errors in the same function as above. \
Each step's text starts with \"Fix\" and names the file:line of every error it covers, as written above (like src/a.rs:12), so that step is given those lines. \
Put the fix steps before the steps that are still open, keep the other steps as they are, and leave every step open. \
Each fix step will change only the lines around its errors with the edit tool and then run the same command again as its check. Write only the to-do list in this turn.",
    );
    if let Some(p) = planner {
        s.push_str(&format!("\n\nThe planner's instructions, for how the steps are made:\n\n{}", p.trim()));
    }
    s
}

// the steps made by code when the planner's turn left a group out
pub fn step_text(g: &Group, cmd: &str) -> String {
    let mut s = format!("Fix {}", g.places());
    if let Some((_, f)) = &g.func {
        s.push_str(&format!(" in `{}`", f));
    }
    let msgs: Vec<String> = g.errors.iter().take(3).map(|e| e.msg.chars().take(100).collect()).collect();
    s.push_str(&format!(": {} (check: {})", msgs.join("; "), cmd.trim()));
    s
}

// the errors a step covers: those whose file:line its text names
pub fn in_step<'a>(text: &str, errors: &'a [Error]) -> Vec<&'a Error> {
    errors
        .iter()
        .filter(|e| {
            let p = e.place();
            // src/a.rs:12 and not src/a.rs:120
            text.match_indices(&p).any(|(i, _)| !text[i + p.len()..].starts_with(|c: char| c.is_ascii_digit()))
        })
        .collect()
}

// a group the to-do list has no step for (no open step names any of its errors)
pub fn missing<'a>(groups: &'a [Group], open: &[&str]) -> Vec<&'a Group> {
    groups.iter().filter(|g| !open.iter().any(|t| !in_step(t, &g.errors).is_empty())).collect()
}

// the message for a fix step: its errors, the lines around them as they are now, the edit tool, the check
pub fn fix_prompt(i: usize, total: usize, text: &str, errors: &[&Error], snippets: &[String], cmd: &str) -> String {
    let mut s = format!("Step {} of {} on the to-do list: {}\nThis step fixes {} error{} that `{}` gave:\n", i + 1, total, text, errors.len(), if errors.len() == 1 { "" } else { "s" }, cmd.trim());
    for e in errors {
        s.push_str(&format!("- {}: {}\n", e.place(), e.msg));
    }
    s.push_str("\nThe lines around them, as they are now (> marks the line of an error; the line numbers of the error may have moved a little since):\n");
    for sn in snippets {
        s.push_str(sn);
        s.push('\n');
    }
    s.push_str(&format!(
        "Find the cause in these lines and change only the lines that need it, with the edit tool (old text to new text, or a range of lines). Do not write the file again and do not change other parts of it; when the cause is somewhere else, change only those lines there. Then run `{}` again as this step's check: this step's errors must be gone (other errors are other steps). Then mark the step done with the to-do tool. Do not start the next step.",
        cmd.trim()
    ));
    s
}

// what the model gets after the failing command's result: the turn ends, the errors become steps
pub fn stop_note(n: usize) -> String {
    format!(
        "(The command failed with {} error{} in the project's files. They are not fixed in this turn: the planner makes them fix steps next, and each is done in a step of its own with the edit tool.)",
        n,
        if n == 1 { "" } else { "s" }
    )
}
