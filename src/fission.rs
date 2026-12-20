// /fission: each step of /steps runs as a worker, the same model with messages of its own: a fixed prefix shared
// by every worker (the system text, the worker's role, the programmer expert, the tool definitions) and the step's
// task. The main chat gets a short report of each step, written from what hurairah saw itself (the files the step
// changed, its last check), and the reports go to .hurairah/Fission.md too. The engine only keeps the shared prefix
// and the main chat from being read again: a worker sees nothing of another one, because a server goes on from a
// cached state only when its tokens are the request's own.

use crate::json::Json;
use crate::settings::Switches;

// what the planner is told on top of its own instructions when the steps run as workers
pub const PLANNER_NOTE: &str = include_str!("../include/fission/planner.txt");

// the worker's role: what a worker is and how it does its one step (part of the shared prefix)
pub const WORKER: &str = include_str!("../include/fission/worker.txt");

// The tools a worker does not get: the to-do list is the main agent's, and the experts it would call are in its
// prefix already (the programmer's) or the main agent's (the planner's).
pub const HIDDEN_TOOLS: [&str; 2] = ["todo", "expert"];

// What every worker of a request starts with, made once when the request's first step goes out and never made
// again for that request: the system message and the tool definitions. A server goes on from a cached state only
// when the request starts with the same tokens, so these must be the same to the byte for every worker; nothing
// here reads the clock, the step or the chat. `hash` names the pair, to tell when a new request's prefix changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Prefix {
    pub system: String,
    pub defs: Json,
    pub hash: String,
}

// sys: include/system.txt; project_block: the main chat's (fixed for the chat); note: the tools part and the skill
// index, as tools::system_note_for and tools::skills_note give them for the worker's switches; defs: the worker's
// tool definitions (tools::defs with the hidden tools off). Empty parts are left out.
pub fn prefix(sys: &str, project_block: &str, note: &str, defs: Json) -> Prefix {
    let programmer = format!("The programmer expert's instructions, which you follow for code:\n\n{}", crate::experts::PROGRAMMER.trim());
    let parts = [sys.trim(), project_block.trim(), WORKER.trim(), programmer.as_str(), note.trim()];
    let system = parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("\n\n");
    let hash = format!("{:016x}", crate::research::clean::fnv(format!("{}\u{0}{}", system, defs.dump()).as_bytes()));
    Prefix { system, defs, hash }
}

// the switches a worker's tools come from: the user's, without the hidden tools
pub fn worker_switches(sw: &Switches) -> Switches {
    Switches { todo: false, experts: false, ..sw.clone() }
}

// the planner's instructions, with the part about each step's context when fission is on
pub fn planner(on: bool) -> String {
    let p = crate::experts::PLANNER.trim_end();
    if on {
        format!("{}\n\n{}", p, PLANNER_NOTE.trim())
    } else {
        p.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_does_one_step_and_names_no_topic() {
        assert!(WORKER.contains("Do your step only") && WORKER.contains("Read the files your step uses"));
        // no step, file or language of any one project is written into the role
        for w in ["game", "flappy", "python", "rust", "cargo", "html"] {
            assert!(!WORKER.to_lowercase().contains(w), "{}", w);
        }
    }

    fn defs() -> Json {
        crate::tools::defs(&worker_switches(&Switches::default()))
    }

    #[test]
    fn the_prefix_is_the_same_to_the_byte_and_its_hash_follows_it() {
        let a = prefix("You are Hurairah.", "# Project\nRoot: /x", "tools note", defs());
        let b = prefix("You are Hurairah.", "# Project\nRoot: /x", "tools note", defs());
        assert_eq!(a, b);
        assert!(a.system.starts_with("You are Hurairah.\n\n# Project\nRoot: /x\n\n") && a.system.contains("working as a worker") && a.system.ends_with("tools note"), "{}", a.system);
        assert!(a.system.contains(crate::experts::PROGRAMMER.trim()));
        // another part or other tools: another hash
        assert_ne!(prefix("You are Hurairah.", "", "tools note", defs()).hash, a.hash);
        assert_ne!(prefix("You are Hurairah.", "# Project\nRoot: /x", "tools note", Json::Arr(vec![])).hash, a.hash);
        // empty parts leave no blank lines behind
        assert!(!prefix("", "", "", Json::Arr(vec![])).system.contains("\n\n\n"));
    }

    #[test]
    fn a_worker_has_no_todo_list_and_no_experts_and_is_not_told_of_them() {
        let names: Vec<String> = defs().as_arr().unwrap().iter().filter_map(|d| d.get("function").and_then(|f| f.get("name")).and_then(Json::as_str).map(String::from)).collect();
        assert!(names.contains(&"command".to_string()) && names.contains(&"edit".to_string()));
        assert!(!names.contains(&"todo".to_string()) && !names.contains(&"expert".to_string()), "{:?}", names);
        let note = crate::tools::system_note_for(&worker_switches(&Switches::default()), crate::tools::Mode::Native, &HIDDEN_TOOLS);
        assert!(!note.contains("todo") && !note.contains("expert"), "{}", note);
        // the user's own off switches are still said
        let off = crate::tools::system_note_for(&worker_switches(&Switches { search: false, ..Switches::default() }), crate::tools::Mode::Native, &HIDDEN_TOOLS);
        assert!(off.contains("search (/search on)") || off.contains("search ("), "{}", off);
    }

    #[test]
    fn the_planner_gets_the_context_part_only_with_fission_on() {
        assert_eq!(planner(false), crate::experts::PLANNER.trim_end());
        let on = planner(true);
        assert!(on.starts_with(crate::experts::PLANNER.trim_end()) && on.contains("give every step a context"), "{}", on);
    }
}
