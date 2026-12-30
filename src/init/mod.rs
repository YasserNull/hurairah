// /init: learn a project once, keep what was learned in the project.
//   scan   plain code: files, languages, outlines, build files (map.jsonl)
//   steps  the model: outlines in batches, whole files, then AGENTS.md, notes and questions
// Everything is written under <root>/.hurairah/ (see project.rs); AGENTS.md goes at the root.
// An AGENTS.md that hurairah did not write is never replaced: the draft goes to .hurairah/AGENTS.draft.md.

pub mod scan;
pub mod steps;
pub mod probe;
pub mod links;
pub mod index;

use crate::json::{self, Json};
use crate::project;
use crate::research::store::now_secs;
use std::fs;
use std::path::{Path, PathBuf};
use steps::Draft;

// the first line of an AGENTS.md that /init wrote
pub const MARKER: &str = "<!-- written by hurairah /init; edit it freely, the next /init keeps what is still true -->";

pub fn map_file(root: &Path) -> PathBuf {
    project::dir(root).join("map.jsonl")
}

pub fn log_file(root: &Path) -> PathBuf {
    project::dir(root).join("init.log.jsonl")
}

pub fn knowledge_file(root: &Path) -> PathBuf {
    project::dir(root).join("knowledge.json")
}

pub fn draft_file(root: &Path) -> PathBuf {
    project::dir(root).join("AGENTS.draft.md")
}

pub fn notes_draft_file(root: &Path) -> PathBuf {
    project::dir(root).join("notes.draft.md")
}

#[derive(Debug, Clone, PartialEq)]
pub enum InitArg {
    Run,      // learn the project, or only what changed since the last /init
    Again,    // forget what was learned and read everything
    Status,
    Apply,    // write the drafts kept by "e" at the review
    On(bool), // the project block in new chats
    Bad(String),
}

pub fn init_arg(rest: &str) -> InitArg {
    match rest.trim() {
        "" => InitArg::Run,
        "again" => InitArg::Again,
        "status" => InitArg::Status,
        "apply" => InitArg::Apply,
        "on" => InitArg::On(true),
        "off" => InitArg::On(false),
        other => InitArg::Bad(other.to_string()),
    }
}

pub fn is_ours(text: &str) -> bool {
    text.trim_start().starts_with(MARKER)
}

// the text without the marker line, for the model and the diff
pub fn without_marker(text: &str) -> String {
    let t = text.trim_start();
    match t.strip_prefix(MARKER) {
        Some(rest) => rest.trim_start_matches('\n').to_string(),
        None => t.to_string(),
    }
}

// a line diff: "  same", "- old", "+ new" (longest common subsequence; long files are compared by
// their first MAX_DIFF lines, the rest shown as added)
pub const MAX_DIFF: usize = 400;

pub fn diff(old: &str, new: &str) -> Vec<String> {
    let a: Vec<&str> = old.lines().take(MAX_DIFF).collect();
    let b: Vec<&str> = new.lines().collect();
    let bb = &b[..b.len().min(MAX_DIFF)];
    let (n, m) = (a.len(), bb.len());
    let mut l = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            l[i][j] = if a[i] == bb[j] { l[i + 1][j + 1] + 1 } else { l[i + 1][j].max(l[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = vec![];
    while i < n && j < m {
        if a[i] == bb[j] {
            out.push(format!("  {}", a[i]));
            i += 1;
            j += 1;
        } else if l[i + 1][j] >= l[i][j + 1] {
            out.push(format!("- {}", a[i]));
            i += 1;
        } else {
            out.push(format!("+ {}", bb[j]));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|x| format!("- {}", x)));
    out.extend(b[j..].iter().map(|x| format!("+ {}", x)));
    out
}

// what the review shows: changed lines with up to 2 same lines around them, "…" for the gaps
pub fn diff_view(lines: &[String]) -> Vec<String> {
    let changed: Vec<bool> = lines.iter().map(|l| !l.starts_with("  ")).collect();
    let near = |i: usize| (i.saturating_sub(2)..(i + 3).min(lines.len())).any(|k| changed[k]);
    let mut out = vec![];
    let mut gap = false;
    for (i, l) in lines.iter().enumerate() {
        if near(i) {
            out.push(l.clone());
            gap = false;
        } else if !gap {
            out.push("  …".into());
            gap = true;
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum Wrote {
    Agents,           // AGENTS.md written (new, or ours replaced)
    Draft(String),    // an AGENTS.md hurairah did not write is there: the draft went to .hurairah/
}

// y at the review: AGENTS.md (or its draft), notes.md and the map
pub fn apply(root: &Path, draft: &Draft, files: &[scan::FileInfo]) -> std::io::Result<Wrote> {
    project::ensure(root)?;
    let agents = root.join("AGENTS.md");
    let text = format!("{}\n{}\n", MARKER, draft.agents.trim());
    let wrote = match fs::read_to_string(&agents) {
        Ok(old) if !old.trim().is_empty() && !is_ours(&old) => {
            project::write_atomic(&draft_file(root), &(draft.agents.trim().to_string() + "\n"))?;
            Wrote::Draft("AGENTS.md".into())
        }
        _ => {
            project::write_atomic(&agents, &text)?;
            Wrote::Agents
        }
    };
    project::save_notes(root, &draft.notes)?;
    scan::save_map(&map_file(root), files)?;
    Ok(wrote)
}

// e at the review: both drafts to .hurairah/, for /init apply after editing them
pub fn keep_drafts(root: &Path, draft: &Draft, files: &[scan::FileInfo]) -> std::io::Result<()> {
    project::ensure(root)?;
    project::write_atomic(&draft_file(root), &(draft.agents.trim().to_string() + "\n"))?;
    project::write_atomic(&notes_draft_file(root), &(draft.notes.trim().to_string() + "\n"))?;
    scan::save_map(&map_file(root), files)
}

// /init apply: the edited drafts become AGENTS.md and notes.md
pub fn apply_drafts(root: &Path) -> Result<Wrote, String> {
    let agents = fs::read_to_string(draft_file(root)).map_err(|_| "no draft to apply: /init writes one".to_string())?;
    let notes = fs::read_to_string(notes_draft_file(root)).unwrap_or_default();
    let d = Draft { agents: without_marker(&agents), notes: notes.trim().to_string(), questions: vec![], commands: vec![] };
    let files = scan::load_map(&map_file(root));
    let foreign = fs::read_to_string(root.join("AGENTS.md")).map(|t| !t.trim().is_empty() && !is_ours(&t)).unwrap_or(false);
    if foreign {
        return Err("AGENTS.md was not written by hurairah, so it stays as it is; copy what you want from .hurairah/AGENTS.draft.md".into());
    }
    let w = apply(root, &d, &files).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(draft_file(root));
    let _ = fs::remove_file(notes_draft_file(root));
    Ok(w)
}

// the user's answers to the open questions go at the end of notes.md (still within NOTES_MAX)
pub fn add_answers(notes: &str, answers: &[(String, String)]) -> String {
    let given: Vec<&(String, String)> = answers.iter().filter(|(_, a)| !a.trim().is_empty()).collect();
    if given.is_empty() {
        return notes.to_string();
    }
    let mut s = notes.trim().to_string();
    s.push_str("\nFrom the user:\n");
    for (q, a) in given {
        s.push_str(&format!("- {} → {}\n", q.trim(), a.trim()));
    }
    project::cut(&s, project::NOTES_MAX).0
}

pub fn log(root: &Path, event: &str, fields: Vec<(&str, Json)>) {
    let mut kv = vec![("time", Json::Num(now_secs() as f64)), ("event", Json::str(event))];
    kv.extend(fields);
    let line = Json::obj(kv).dump() + "\n";
    if project::ensure(root).is_ok() {
        use std::io::Write;
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(log_file(root)) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

// the time of the last finished /init, from the log
pub fn last_done(root: &Path) -> Option<u64> {
    let text = fs::read_to_string(log_file(root)).ok()?;
    text.lines().rev().filter_map(|l| json::parse(l).ok()).find(|v| v.get("event").and_then(Json::as_str) == Some("saved")).and_then(|v| v.get("time")?.as_f64()).map(|t| t as u64)
}

// commands worth running before the review: build, test and lint, at most MAX_CHECKS, never one that
// looks like it changes or removes things outside a build
pub const MAX_CHECKS: usize = 3;

pub fn checks(cmds: &[steps::Cmd]) -> Vec<steps::Cmd> {
    let risky = ["rm ", "sudo", "install", "publish", "deploy", "push", "curl ", "wget ", "> /", "dd ", "mkfs", "chmod", "chown", "reset --hard", "clean"];
    cmds.iter()
        .filter(|c| matches!(c.kind.as_str(), "build" | "test" | "lint"))
        .filter(|c| !risky.iter().any(|r| c.cmd.contains(r)))
        .take(MAX_CHECKS)
        .cloned()
        .collect()
}

// the command as run: in the project root, whatever folder hurairah started in
pub fn in_root(root: &Path, cmd: &str) -> String {
    format!("cd '{}' && {}", root.to_string_lossy().replace('\'', "'\\''"), cmd)
}

// one line for the notes: "`cargo test` works (exit 0, 3.2s)" or "`make` fails (exit 2): last line"
pub fn check_line(cmd: &str, code: Option<i32>, secs: f64, stopped: Option<&str>, output: &str) -> String {
    let last = output.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let last: String = last.chars().take(120).collect();
    match (stopped, code) {
        (Some(w), _) => format!("`{}` did not finish ({} after {:.0}s)", cmd, w, secs),
        (None, Some(0)) => format!("`{}` works (exit 0, {:.1}s)", cmd, secs),
        (None, Some(c)) => format!("`{}` fails (exit {}): {}", cmd, c, last),
        (None, None) => format!("`{}` was ended by a signal", cmd),
    }
}

// the check lines at the end of the notes (still within NOTES_MAX)
pub fn add_checks(notes: &str, lines: &[String]) -> String {
    if lines.is_empty() {
        return notes.to_string();
    }
    let mut s = notes.trim().to_string();
    s.push_str("\nChecked by /init:\n");
    for l in lines {
        s.push_str(&format!("- {}\n", l));
    }
    project::cut(&s, project::NOTES_MAX).0
}

// What the first request in a project with no index does on its own (full automation):
#[derive(Debug, Clone, PartialEq)]
pub enum Auto {
    Nothing,        // an index is there already (or no project)
    Empty,          // an empty folder: .hurairah/, an AGENTS.md from the request, and an empty index that grows
    Small(usize),   // a few short files (how many): the index alone, they are read faster than they are learned
    Files,          // files but no index: the whole /init runs first, with no questions and no review
}

// the AGENTS.md of an empty folder: the request it starts from; /init replaces it once there are files
pub fn starting_agents(root: &Path, request: &str) -> String {
    let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".into());
    let req: String = request.trim().chars().take(1500).collect();
    let quoted: Vec<String> = req.lines().map(|l| format!("> {}", l)).collect();
    format!("{}\n# {}\n\nThis project starts from this request:\n\n{}\n\nNothing is built yet. Run /init once there are files, to write this file from them.\n", MARKER, name, quoted.join("\n"))
}

// A project this small is not learned before the first message: a real run learned a calculator of one file and 71 lines for
// 101 seconds, and then changed it in 95
pub const SMALL_FILES: usize = 6;
pub const SMALL_LINES: usize = 500;

pub fn auto(root: &Path, request: &str) -> std::io::Result<Auto> {
    if map_file(root).exists() {
        return Ok(Auto::Nothing);
    }
    let files = scan::list(root);
    project::ensure(root)?;
    if files.is_empty() {
        let agents = root.join("AGENTS.md");
        if !agents.exists() {
            project::write_atomic(&agents, &starting_agents(root, request))?;
        }
        scan::save_map(&map_file(root), &[])?;
        return Ok(Auto::Empty);
    }
    // (the lines of a data file do not count: learning does not read it whole either)
    let read = files.iter().filter(|f| !matches!(scan::lang_of(f), "" | "text" | "json"));
    if files.len() <= SMALL_FILES && read.map(|f| std::fs::read(root.join(f)).map(|b| b.iter().filter(|c| **c == b'\n').count()).unwrap_or(0)).sum::<usize>() <= SMALL_LINES {
        scan::save_map(&map_file(root), &scan::scan(root, &[]).files)?;
        return Ok(Auto::Small(files.len()));
    }
    Ok(Auto::Files)
}
