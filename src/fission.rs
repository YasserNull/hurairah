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

// The step a worker is doing now: its place in the list, its text and context.
#[derive(Debug, Clone)]
pub struct Current {
    pub i: usize,
    pub total: usize,
    pub text: String,
    pub context: String,
}

// One request's run of workers. Made when its first step goes out, dropped when the user's next message starts
// a new request. While a worker runs, `main` holds the main chat (and the prompt size it had), and the REPL's
// messages are the worker's.
#[derive(Debug, Clone)]
pub struct Run {
    pub prefix: Prefix,
    pub main: Option<(Vec<Json>, u64)>,
    pub current: Option<Current>,
    pub reports: Vec<String>, // one line per step that ended, in order (the next workers get them)
}

impl Run {
    pub fn new(prefix: Prefix) -> Run {
        Run { prefix, main: None, current: None, reports: Vec::new() }
    }

    pub fn working(&self) -> bool {
        self.main.is_some()
    }
}

// the report line of a step as the main chat and the next workers get it
pub fn report_line(c: &Current, status: &str) -> String {
    format!("Step {}/{} {}: {}", c.i + 1, c.total, status, c.text.trim())
}

// the message that brings a step's report into the main chat
pub fn report_message(line: &str) -> String {
    format!("[Fission report: a worker did this step in its own chat, and the application recorded how it ended]\n{}", line)
}

// the most earlier steps a worker's task lists (the newest), and how much of the user's request it gets
pub const EARLIER: usize = 10;
pub const REQUEST_MAX: usize = 4000;

// The message that gives a worker its step (i counts from 0): the step, the context the plan gave it, the user's
// request (so it knows the goal), and one line for each step done before it (the newest EARLIER of them).
pub fn task_prompt(i: usize, total: usize, step: &crate::tools::todo::Item, request: &str, earlier: &[String]) -> String {
    let mut s = format!("Your step, {} of {}: {}\n", i + 1, total, step.text.trim());
    if !step.context.trim().is_empty() {
        s.push_str(&format!("\nWhat it needs from the steps before it (from the plan):\n{}\n", step.context.trim()));
    }
    let req = request.trim();
    if !req.is_empty() {
        let cut: String = req.chars().take(REQUEST_MAX).collect();
        let more = if req.chars().count() > REQUEST_MAX { "\n[the rest of the request is cut]" } else { "" };
        s.push_str(&format!("\nThe user's request, for the goal (do only your step of it):\n{}{}\n", cut, more));
    }
    if !earlier.is_empty() {
        let from = earlier.len().saturating_sub(EARLIER);
        s.push_str("\nSteps done before yours (what the application saw: the files they changed and their checks):\n");
        if from > 0 {
            s.push_str(&format!("- ({} earlier steps not listed)\n", from));
        }
        for l in &earlier[from..] {
            s.push_str(&format!("- {}\n", l.trim()));
        }
    }
    s.push_str("\nDo this step only: read what it uses, write its part, run its check and fix it until it passes, then end with your short answer.");
    s
}

// A step's check as hurairah saw it run: the command, its exit code (None: stopped, a signal, or it could not
// run) and the last lines of its output, for a check that failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub cmd: String,
    pub code: Option<i32>,
    pub tail: String,
}

impl Check {
    pub fn passed(&self) -> bool {
        self.code == Some(0)
    }
}

// the lines of a failed check's output a report keeps
pub const TAIL_LINES: usize = 2;

// the check from the command and what the command tool gave back ("exit code N after ...", then the output)
pub fn check_of(cmd: &str, result: &str) -> Check {
    let first = result.lines().next().unwrap_or("");
    let code = first.strip_prefix("exit code ").and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok());
    let lines: Vec<&str> = result.lines().skip(1).map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n");
    let tail = if code.is_none() && !first.is_empty() { format!("{}{}{}", first.trim(), if tail.is_empty() { "" } else { "\n" }, tail) } else { tail };
    Check { cmd: cmd.trim().to_string(), code, tail }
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
    fn a_task_has_the_step_its_context_the_goal_and_the_earlier_steps() {
        use crate::tools::todo::Item;
        let it = Item { text: "write the parser".into(), context: "src/p.rs: fn parse(s: &str) -> Vec<Tok>".into(), ..Item::default() };
        let t = task_prompt(1, 4, &it, "make a calculator", &["Step 1 Completed: src/tok.rs · check exit 0".into()]);
        assert!(t.starts_with("Your step, 2 of 4: write the parser\n"), "{}", t);
        assert!(t.contains("fn parse(s: &str) -> Vec<Tok>") && t.contains("make a calculator") && t.contains("- Step 1 Completed: src/tok.rs"), "{}", t);
        assert!(!t.contains("to-do tool"), "{}", t);
        // no context, no request, nothing before: only the step and the closing line
        let bare = task_prompt(0, 1, &Item { text: "a".into(), ..Item::default() }, "", &[]);
        assert!(!bare.contains("needs from") && !bare.contains("request") && !bare.contains("before yours"), "{}", bare);
        // only the newest earlier steps, and a long request is cut
        let many: Vec<String> = (1..=15).map(|n| format!("Step {} done", n)).collect();
        let t = task_prompt(15, 16, &it, &"x".repeat(REQUEST_MAX + 10), &many);
        assert!(t.contains("(5 earlier steps not listed)") && !t.contains("Step 5 done") && t.contains("Step 6 done") && t.contains("Step 15 done"), "{}", t);
        assert!(t.contains("[the rest of the request is cut]"));
    }

    #[test]
    fn a_check_is_read_from_the_command_result() {
        let c = check_of(" cargo test ", "exit code 101 after 2.0s\nrunning 3 tests\n\ntest a ... FAILED\nerror: 1 failed\n");
        assert_eq!((c.cmd.as_str(), c.code, c.tail.as_str()), ("cargo test", Some(101), "test a ... FAILED\nerror: 1 failed"));
        assert!(!c.passed());
        assert!(check_of("make", "exit code 0 after 0.1s\n(no output)").passed());
        // stopped, a signal or could not run: no code, and why is kept
        let s = check_of("sleep 99", "stopped: the time limit after 60.0s\n(no output)");
        assert_eq!(s.code, None);
        assert!(s.tail.starts_with("stopped: the time limit"), "{}", s.tail);
        assert_eq!(check_of("x", "could not run: no such file").code, None);
    }

    #[test]
    fn the_planner_gets_the_context_part_only_with_fission_on() {
        assert_eq!(planner(false), crate::experts::PLANNER.trim_end());
        let on = planner(true);
        assert!(on.starts_with(crate::experts::PLANNER.trim_end()) && on.contains("give every step a context"), "{}", on);
    }
}
