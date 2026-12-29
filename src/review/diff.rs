// What a step changed in the project's files, for the code reviewer. A snapshot of the files' text is taken
// when the step starts; when it ends, the files are read again and each changed one is written as a diff of
// changed lines with a few lines around them. This works with or without git: the model commits each change
// (the programmer expert asks it to), so `git diff` of the working tree would often show nothing.

use crate::init::scan;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub const MAX_FILE: usize = 256 * 1024; // a larger file is followed by its hash only (its change is named, not shown)
pub const MAX_TOTAL: usize = 16 * 1024 * 1024; // text kept in one snapshot; past it, files are followed by hash
pub const CONTEXT: usize = 3; // lines kept around a change
pub const MAX_MIDDLE: usize = 4000; // changed region (after the same start and end are taken off) that is diffed line by line

#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    Text(String),
    Big(String), // hash: too large, or not text
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub files: BTreeMap<String, Seen>,
}

// the project's files as they are now (the same files /init's map lists: git's, else a walk without build dirs)
pub fn take(root: &Path) -> Snapshot {
    let mut s = Snapshot::default();
    let mut total = 0usize;
    for p in scan::list(root) {
        let Ok(bytes) = fs::read(root.join(&p)) else { continue };
        let seen = match String::from_utf8(bytes) {
            Ok(t) if t.len() <= MAX_FILE && total + t.len() <= MAX_TOTAL => {
                total += t.len();
                Seen::Text(t)
            }
            Ok(t) => Seen::Big(scan::hash(t.as_bytes())),
            Err(e) => Seen::Big(scan::hash(e.as_bytes())),
        };
        s.files.insert(p, seen);
    }
    s
}

// whether the reviewer reads a file: code and its build files, not prose (Todo.md, Notes.md, index.md, a
// README), plain text, logs or lock files written by tools
pub fn is_code(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    if matches!(scan::lang_of(path), "markdown" | "text") {
        return false;
    }
    if lower.ends_with(".lock") || lower.ends_with(".log") || lower == "package-lock.json" || lower == "pnpm-lock.yaml" {
        return false;
    }
    true
}

// the code files that differ between two snapshots, in path order: (path, before, after); None is a file not there
pub fn changed<'a>(before: &'a Snapshot, after: &'a Snapshot) -> Vec<(&'a str, Option<&'a Seen>, Option<&'a Seen>)> {
    let mut v = Vec::new();
    for (p, a) in &after.files {
        let b = before.files.get(p);
        if b != Some(a) && is_code(p) {
            v.push((p.as_str(), b, Some(a)));
        }
    }
    for (p, b) in &before.files {
        if !after.files.contains_key(p) && is_code(p) {
            v.push((p.as_str(), Some(b), None));
        }
    }
    v.sort_by(|x, y| x.0.cmp(y.0));
    v
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Same,
    Gone,
    Added,
}

// the lines of a and b as (op, line in a or b), by the longest common subsequence of their middle part
fn ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(Op, &'a str)> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut v: Vec<(Op, &str)> = a[..pre].iter().map(|l| (Op::Same, *l)).collect();
    if ma.len() > MAX_MIDDLE || mb.len() > MAX_MIDDLE || ma.len() * mb.len() > MAX_MIDDLE * MAX_MIDDLE / 4 {
        // too large to diff line by line: the whole middle as gone, then added
        v.extend(ma.iter().map(|l| (Op::Gone, *l)));
        v.extend(mb.iter().map(|l| (Op::Added, *l)));
    } else {
        // lcs[i][j]: the common length of ma[i..] and mb[j..]
        let w = mb.len() + 1;
        let mut lcs = vec![0u32; (ma.len() + 1) * w];
        for i in (0..ma.len()).rev() {
            for j in (0..mb.len()).rev() {
                lcs[i * w + j] = if ma[i] == mb[j] { lcs[(i + 1) * w + j + 1] + 1 } else { lcs[(i + 1) * w + j].max(lcs[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < ma.len() || j < mb.len() {
            if i < ma.len() && j < mb.len() && ma[i] == mb[j] {
                v.push((Op::Same, ma[i]));
                i += 1;
                j += 1;
            } else if i < ma.len() && (j == mb.len() || lcs[(i + 1) * w + j] >= lcs[i * w + j + 1]) {
                // a line taken out comes before the line put in its place
                v.push((Op::Gone, ma[i]));
                i += 1;
            } else {
                v.push((Op::Added, mb[j]));
                j += 1;
            }
        }
    }
    v.extend(a[a.len() - suf..].iter().map(|l| (Op::Same, *l)));
    v
}

// one file's diff: hunks of changed lines (- gone, + added) with CONTEXT lines around, each hunk headed by
// the line in the new file where it starts. Empty when the texts have the same lines.
pub fn file_diff(before: &str, after: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    let v = ops(&a, &b);
    // the new file's line number of each entry (an entry that is gone takes the number of the next line)
    let mut line = Vec::with_capacity(v.len());
    let mut n = 1;
    for (op, _) in &v {
        line.push(n);
        if *op != Op::Gone {
            n += 1;
        }
    }
    let changed: Vec<usize> = (0..v.len()).filter(|&k| v[k].0 != Op::Same).collect();
    if changed.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut k = 0;
    while k < changed.len() {
        let start = changed[k].saturating_sub(CONTEXT);
        let mut end = changed[k];
        while k + 1 < changed.len() && changed[k + 1] <= end + 2 * CONTEXT + 1 {
            k += 1;
            end = changed[k];
        }
        let end = (end + CONTEXT + 1).min(v.len());
        out.push_str(&format!("@@ line {}\n", line[start]));
        for (op, l) in &v[start..end] {
            let m = match op {
                Op::Same => ' ',
                Op::Gone => '-',
                Op::Added => '+',
            };
            out.push(m);
            out.push_str(l);
            out.push('\n');
        }
        k += 1;
    }
    out
}

// everything a step changed, as the reviewer reads it: per file a header and its diff, cut to `max` bytes
pub fn text(before: &Snapshot, after: &Snapshot, max: usize) -> String {
    let mut s = String::new();
    for (p, b, a) in changed(before, after) {
        match (b, a) {
            (None, Some(Seen::Text(t))) => {
                s.push_str(&format!("=== {} (new file)\n", p));
                s.push_str(&file_diff("", t));
            }
            (Some(Seen::Text(x)), Some(Seen::Text(y))) => {
                let d = file_diff(x, y);
                if d.is_empty() {
                    continue; // only line endings or a final newline changed
                }
                s.push_str(&format!("=== {}\n", p));
                s.push_str(&d);
            }
            (Some(_), None) => s.push_str(&format!("=== {} (deleted)\n", p)),
            _ => s.push_str(&format!("=== {} (changed; too large or not text, not shown)\n", p)),
        }
    }
    crate::tools::head_tail(&s, max / 2)
}

// The code files that came while the work was tested (`before`: the files there were) and that nothing else in the project
// speaks of: a test's own tools, no part of the work. A module that the test found missing is named by the file that uses it.
pub fn made_for_test(before: &BTreeSet<String>, after: &Snapshot) -> Vec<String> {
    let mut made: Vec<&String> = after.files.keys().filter(|p| !before.contains(*p) && is_code(p) && !joins_unnamed(p)).collect();
    loop {
        let used = made.iter().position(|p| after.files.iter().any(|(q, s)| !made.contains(&q) && is_code(q) && matches!(s, Seen::Text(t) if speaks_of(t, p))));
        match used {
            Some(i) => drop(made.remove(i)),
            None => return made.into_iter().cloned().collect(),
        }
    }
}

// languages whose files are part of a program without any file naming them: such a file is taken for the work, unless its
// own name says that it is a test
fn joins_unnamed(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    ["go", "java", "kt", "cs", "swift", "scala"].iter().any(|e| name.ends_with(&format!(".{}", e))) && !name.to_ascii_lowercase().contains("test")
}

// is the file named in this text: by its name (`#include "a.h"`, `src="js/a.js"`), or by its stem where one is brought in
// (`import a`, `mod a;`, `require("./a")`)
fn speaks_of(text: &str, path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map(|s| s.0).filter(|s| !s.is_empty()).unwrap_or(name);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let at = |l: &str, w: &str| l.match_indices(w).any(|(i, _)| !l[..i].ends_with(|c: char| word(c) || c == '-') && !l[i + w.len()..].starts_with(word));
    text.lines().any(|l| at(l, name) || (["include", "import", "from", "mod", "use", "require", "source"].iter().any(|k| at(l, k)) && at(l, stem)))
}

// every file that differs between two snapshots (prose and plain text too), in path order: what /fission's report
// says a step changed
pub fn all_paths(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    let mut v: Vec<String> = after.files.iter().filter(|(p, a)| before.files.get(*p) != Some(*a)).map(|(p, _)| p.clone()).collect();
    v.extend(before.files.keys().filter(|p| !after.files.contains_key(*p)).cloned());
    v.sort();
    v
}

// the files a step changed, by path
pub fn paths(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    changed(before, after).into_iter().map(|c| c.0.to_string()).collect()
}
