// The project's index for the chat: what /init's map holds (files, outlines, links), asked through the
// map tool so the model finds its way without reading files. The map is brought up to date before each
// request: only files whose hash changed are read again (scan.rs).

use super::links;
use super::scan::{self, FileInfo};
use std::path::Path;

pub const TREE_LINES: usize = 60; // lines of the tree in the system prompt
pub const FIND_MAX: usize = 30;

// the map read again against the files there are now; saved when something changed. (files, files changed)
pub fn refresh(root: &Path) -> Option<(Vec<FileInfo>, usize)> {
    let file = super::map_file(root);
    if !file.exists() {
        return None;
    }
    let old = scan::load_map(&file);
    let new = scan::scan(root, &old).files;
    let (changed, gone) = scan::changes(&old, &new);
    let n = changed.len() + gone.len();
    if n > 0 || new.len() != old.len() {
        let _ = scan::save_map(&file, &new);
    }
    Some((new, n))
}

// the tree for the system prompt, cut to TREE_LINES
pub fn tree_block(files: &[FileInfo]) -> String {
    let t = scan::tree(files);
    let lines: Vec<&str> = t.lines().collect();
    let mut s = lines.iter().take(TREE_LINES).cloned().collect::<Vec<_>>().join("\n");
    if lines.len() > TREE_LINES {
        s.push_str(&format!("\n... {} more (map tool, action tree)", lines.len() - TREE_LINES));
    }
    s
}

// action file: one file's outline, what it uses and what uses it
pub fn file_text(files: &[FileInfo], path: &str) -> String {
    let p = path.trim().trim_start_matches("./");
    let Some(f) = files.iter().find(|f| f.path == p) else {
        let near: Vec<&str> = files.iter().filter(|f| f.path.ends_with(p) || f.path.contains(p)).map(|f| f.path.as_str()).take(10).collect();
        return if near.is_empty() { format!("no file {} in the index", p) } else { format!("no file {} in the index; close: {}", p, near.join(", ")) };
    };
    let all = links::links(files);
    let uses: Vec<&str> = all.iter().filter(|(a, _)| *a == f.path).map(|(_, b)| b.as_str()).collect();
    let used_by: Vec<&str> = all.iter().filter(|(_, b)| *b == f.path).map(|(a, _)| a.as_str()).collect();
    let mut s = format!("{} ({}, {} lines)\n", f.path, if f.lang.is_empty() { "text" } else { &f.lang }, f.lines);
    if f.outline.is_empty() {
        s.push_str("outline: none found\n");
    } else {
        s.push_str("outline (line: definition):\n");
        for o in &f.outline {
            s.push_str(&format!("  {}\n", o));
        }
    }
    s.push_str(&format!("uses: {}\n", if uses.is_empty() { "no project file".to_string() } else { uses.join(", ") }));
    s.push_str(&format!("used by: {}\n", if used_by.is_empty() { "no project file".to_string() } else { used_by.join(", ") }));
    s
}

// action find: where a name is defined (outline lines that hold it as a word) and the files named after it
pub fn find_text(files: &[FileInfo], name: &str) -> String {
    let n = name.trim();
    if n.is_empty() {
        return "find needs a name".into();
    }
    let word = |line: &str| {
        line.match_indices(n).any(|(i, _)| {
            let before = line[..i].chars().last().map(|c| c.is_alphanumeric() || c == '_').unwrap_or(false);
            let after = line[i + n.len()..].chars().next().map(|c| c.is_alphanumeric() || c == '_').unwrap_or(false);
            !before && !after
        })
    };
    let mut hits: Vec<String> = Vec::new();
    for f in files {
        for o in &f.outline {
            if word(o) && hits.len() < FIND_MAX {
                hits.push(format!("{}:{}", f.path, o));
            }
        }
    }
    let named: Vec<&str> = files.iter().filter(|f| f.path.rsplit('/').next().map(|b| b.contains(n)).unwrap_or(false)).map(|f| f.path.as_str()).take(10).collect();
    let mut s = String::new();
    if hits.is_empty() {
        s.push_str(&format!("no definition of {} in the outlines\n", n));
    } else {
        s.push_str(&format!("definitions of {} (file:line: text):\n{}\n", n, hits.join("\n")));
    }
    if !named.is_empty() {
        s.push_str(&format!("files named with it: {}\n", named.join(", ")));
    }
    s
}
