// /init: learn a project once, keep what was learned in the project.
//   scan   plain code: files, languages, outlines, build files (map.jsonl)
//   steps  the model: outlines in batches, whole files, then AGENTS.md, notes and questions
// Everything is written under <root>/.hurairah/ (see project.rs); AGENTS.md goes at the root.

pub mod scan;
pub mod steps;

use std::path::{Path, PathBuf};

pub fn map_file(root: &Path) -> PathBuf {
    crate::project::dir(root).join("map.jsonl")
}

pub fn log_file(root: &Path) -> PathBuf {
    crate::project::dir(root).join("init.log.jsonl")
}

pub fn knowledge_file(root: &Path) -> PathBuf {
    crate::project::dir(root).join("knowledge.json")
}
