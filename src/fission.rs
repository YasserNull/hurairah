// /fission: each step of /steps runs as a worker, the same model with messages of its own: a fixed prefix shared
// by every worker (the system text, the worker's role, the programmer expert, the tool definitions) and the step's
// task. The main chat gets a short report of each step, written from what hurairah saw itself (the files the step
// changed, its last check), and the reports go to .hurairah/Fission.md too. The engine only keeps the shared prefix
// and the main chat from being read again: a worker sees nothing of another one, because a server goes on from a
// cached state only when its tokens are the request's own.

use crate::json::Json;
use crate::settings::Switches;
use crate::tools::todo::Item;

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
    pub snap: Option<crate::review::diff::Snapshot>, // the project's files when the step started: what it changed
    pub open_before: u64, // review findings left open in this request before the step (what it leaves open is its own)
}

// The workers one step has had. The step is known by its text, and the entry goes with it when the main agent says it
// in other words or puts other steps in its place (Run::follow).
#[derive(Debug, Clone, PartialEq)]
pub struct Tries {
    pub text: String,
    pub workers: usize, // all of them (its chat files are numbered by it)
    pub failed: usize,  // those that did not end well since the step was last completed: MAX_TRIES is the most
    pub own: usize,     // of those, the ones the server did not fail: from DOUBT_AFTER on, the check is doubted first
}

// One request's run of workers. Made when its first step goes out, dropped when the user's next message starts
// a new request. While a worker runs, `main` holds the main chat (and the prompt size it had), and the REPL's
// messages are the worker's.
#[derive(Debug, Clone)]
pub struct Run {
    pub prefix: Prefix,
    pub main: Option<(Vec<Json>, u64)>,
    pub current: Option<Current>,
    pub main_held: bool,      // BadPolyStrata holds the main chat since a worker's side request (Repl::side_request)
    pub reports: Vec<String>, // one line per step that ended, in order (the next workers get them)
    pub logged: bool,         // this request's heading is in Fission.md
    pub turns: usize,         // the turns the steps have had (todo::MAX_STEPS counts across the main agent's turns)
    pub since_check: usize,   // steps completed since the main agent last checked that the parts fit
    pub tries: Vec<Tries>,    // per step: the workers it had
    pub deciding: Option<String>,    // the step the main agent is deciding about now (it may mark that one done)
    pub passed: Vec<String>,         // the steps the main agent marked done though their last worker did not end well
    pub passed_told: usize,          // how many of them the user was told of
    pub pin_tokens: Option<u64>,     // BadPolyStrata: the tokens of the prefix it keeps pinned (None: not pinned)
    pub misses: usize,               // workers that read the pinned prefix again in this request
}

impl Run {
    pub fn new(prefix: Prefix) -> Run {
        Run { prefix, main: None, current: None, main_held: false, reports: Vec::new(), logged: false, turns: 0, since_check: 0, tries: Vec::new(), deciding: None, passed: Vec::new(), passed_told: 0, pin_tokens: None, misses: 0 }
    }

    pub fn working(&self) -> bool {
        self.main.is_some()
    }

    fn of(&self, step: &str) -> Option<&Tries> {
        self.tries.iter().find(|t| t.text == step)
    }

    // the workers this step has had so far (the one out now not counted)
    pub fn tries_of(&self, step: &str) -> usize {
        self.of(step).map(|t| t.workers).unwrap_or(0)
    }

    // the workers of it that did not end well
    pub fn failed_of(&self, step: &str) -> usize {
        self.of(step).map(|t| t.failed).unwrap_or(0)
    }

    // Is its check to be doubted before its code? After DOUBT_AFTER workers that did not end well, whatever each one's
    // last command gave: a worker whose turns were cut short often ran something that exited 0 last.
    pub fn doubt(&self, step: &str) -> bool {
        self.of(step).map(|t| t.own >= DOUBT_AFTER).unwrap_or(false)
    }

    // one more worker for this step is over (completed: its count starts again); returns how many did not end well
    pub fn tried(&mut self, step: &str, status: &Status) -> usize {
        let k = match self.tries.iter().position(|t| t.text == step) {
            Some(k) => k,
            None => {
                self.tries.push(Tries { text: step.to_string(), workers: 0, failed: 0, own: 0 });
                self.tries.len() - 1
            }
        };
        let t = &mut self.tries[k];
        t.workers += 1;
        if status.ok() {
            t.failed = 0;
            t.own = 0;
            // passed over before, and completed by a later worker after all
            self.passed.retain(|p| p != step);
            self.passed_told = self.passed_told.min(self.passed.len());
        } else {
            t.failed += 1;
            t.own += usize::from(!status.by_server());
        }
        t.failed
    }

    // The main agent's turn about a step is over: the step it passed over (marked done, or taken off the list), None
    // when it goes to a worker again or the steps stop on it.
    pub fn decided(&mut self, list: &[Item]) -> Option<String> {
        if let Some(d) = self.deciding.take() {
            if list.iter().any(|t| t.done && t.text == d) {
                self.passed.push(d);
            }
        }
        let new = self.passed.get(self.passed_told..).and_then(|v| v.last().cloned());
        self.passed_told = self.passed.len();
        new
    }

    // The main agent gave its list again: a step's tries go with it. `same`: which step of `old` each of `new` is
    // (todo::same_steps). The step it decides about may be split or replaced: what stands in its place has its tries
    // too, else a step that never ends well gets three new workers each time it is written anew (a real run gave one
    // piece of work nine workers that way).
    pub fn follow(&mut self, old: &[Item], new: &[Item], same: &[Option<usize>]) {
        let before = self.tries.clone();
        let mut carry = |from: &str, to: &str| {
            if from == to {
                return;
            }
            let Some(f) = before.iter().find(|t| t.text == from) else { return };
            match self.tries.iter_mut().find(|t| t.text == to) {
                Some(t) => {
                    t.workers = t.workers.max(f.workers);
                    t.failed = t.failed.max(f.failed);
                    t.own = t.own.max(f.own);
                }
                None => self.tries.push(Tries { text: to.to_string(), ..f.clone() }),
            }
        };
        for (n, s) in new.iter().zip(same) {
            if let Some(i) = s {
                carry(&old[*i].text, &n.text);
                for p in self.passed.iter_mut().filter(|p| **p == old[*i].text) {
                    *p = n.text.clone();
                }
            }
        }
        let Some(d) = self.deciding.clone() else { return };
        if new.iter().any(|n| n.text == d) {
            return;
        }
        let Some(i) = old.iter().position(|o| o.text == d) else { return };
        let here = crate::tools::todo::in_place_of(same, i);
        for k in &here {
            carry(&d, &new[*k].text);
        }
        // taken off the list with nothing in its place: passed over too
        if here.is_empty() {
            self.passed.push(d);
            self.deciding = None;
            return;
        }
        if let Some(k) = crate::tools::todo::place_of(same, i) {
            self.deciding = Some(new[k].text.clone());
        }
    }
}

// how the reason of a worker the server failed starts (what the server said follows)
pub const SERVER_FAILED: &str = "the server failed: ";

// How a step ended, from what hurairah saw itself, never from what the worker said.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Completed,       // its last check passed and the reviewer left nothing open
    Unchecked,       // commands are off, so nothing could be checked
    Failed(String),  // why: the check failed, no check ran, the reviewer left findings open, the server failed
    Stopped,         // Ctrl+C, or the steps stopped before it was done
}

impl Status {
    pub fn text(&self) -> String {
        match self {
            Status::Completed => "Completed".into(),
            Status::Unchecked => "Completed (not checked: commands are off)".into(),
            Status::Failed(why) => format!("Failed ({})", why),
            Status::Stopped => "Stopped".into(),
        }
    }

    // the server failed, not the worker
    pub fn by_server(&self) -> bool {
        matches!(self, Status::Failed(why) if why.starts_with(SERVER_FAILED))
    }

    pub fn ok(&self) -> bool {
        matches!(self, Status::Completed | Status::Unchecked)
    }
}

// a step's turns are over: how it ended. commands: /command is on; open: review findings it left open
pub fn status(check: Option<&Check>, commands: bool, open: u64) -> Status {
    match check {
        None if !commands => Status::Unchecked,
        None => Status::Failed("no check ran".into()),
        Some(c) if !c.passed() => Status::Failed(match c.code {
            Some(n) => format!("check `{}` exited {}", cut(&c.cmd, 80), n),
            None => format!("check `{}` did not finish", cut(&c.cmd, 80)),
        }),
        Some(_) if open > 0 => Status::Failed(format!("the code review left {} finding{} open", open, if open == 1 { "" } else { "s" })),
        Some(_) => Status::Completed,
    }
}

// What the log and the main chat say of a step: hurairah's facts (status, files, check, review) and, kept apart,
// the worker's own last answer.
#[derive(Debug, Clone)]
pub struct Report {
    pub i: usize,
    pub total: usize,
    pub text: String,
    pub context: String,
    pub status: Status,
    pub files: Vec<String>,
    pub check: Option<Check>,
    pub open: u64,
    pub summary: String, // the worker's last answer (its claim), cut
}

pub const SUMMARY_MAX: usize = 800;

impl Report {
    // the one line the main chat's report and the next workers get
    pub fn line(&self) -> String {
        let mut s = format!("Step {}/{} {}: {}", self.i + 1, self.total, self.status.text(), self.text.trim());
        if !self.files.is_empty() {
            s.push_str(&format!(" · files: {}", cut(&self.files.join(", "), 200)));
        }
        if let Some(c) = &self.check {
            match c.code {
                Some(n) => s.push_str(&format!(" · check `{}` exit {}", cut(&c.cmd, 80), n)),
                None => s.push_str(&format!(" · check `{}` did not finish", cut(&c.cmd, 80))),
            }
        }
        s
    }

    // the message that brings it into the main chat: the line, a failed check's last lines, and the worker's answer
    pub fn message(&self) -> String {
        let mut s = format!("[Fission report: a worker did this step in its own chat; the application recorded how it ended]\n{}", self.line());
        if let Some(c) = self.check.as_ref().filter(|c| !c.passed() && !c.tail.is_empty()) {
            s.push_str(&format!("\nLast lines of the check:\n{}", c.tail));
        }
        if !self.summary.trim().is_empty() {
            s.push_str(&format!("\nThe worker's own answer (its claim, not checked):\n{}", self.summary.trim()));
        }
        s
    }

    // its entry in Fission.md (n: its number in the file)
    pub fn entry(&self, n: usize) -> String {
        let mut s = format!("### Task {:03}: {}\n\n", n, self.text.trim());
        s.push_str(&format!("- Step: {} of {}\n- Status: {}\n", self.i + 1, self.total, self.status.text()));
        if self.files.is_empty() {
            s.push_str("- Files: none changed\n");
        } else {
            s.push_str(&format!("- Files: {}\n", self.files.join(", ")));
        }
        match &self.check {
            Some(c) => {
                let how = match c.code {
                    Some(n) => format!("exit {}", n),
                    None => "did not finish".into(),
                };
                s.push_str(&format!("- Check: `{}` {}\n", c.cmd, how));
                if !c.passed() && !c.tail.is_empty() {
                    s.push_str(&format!("{}\n", fenced(&c.tail)));
                }
            }
            None => s.push_str("- Check: none ran\n"),
        }
        if self.open > 0 {
            s.push_str(&format!("- Review: {} finding{} left open (see review.md)\n", self.open, if self.open == 1 { "" } else { "s" }));
        }
        if !self.context.trim().is_empty() {
            s.push_str(&format!("- Handoff (from the plan): {}\n", self.context.trim()));
        }
        if !self.summary.trim().is_empty() {
            s.push_str(&format!("- Worker's answer (its claim):\n{}\n", fenced(self.summary.trim())));
        }
        s.push_str("\n");
        s
    }
}

// text in a fence longer than any run of backticks in it, so it cannot close the fence
fn fenced(t: &str) -> String {
    let mut most = 0;
    let mut run = 0;
    for c in t.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        most = most.max(run);
    }
    let f = "`".repeat((most + 1).max(3));
    format!("{}\n{}\n{}", f, t, f)
}

fn cut(s: &str, n: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n {
        one
    } else {
        format!("{}...", one.chars().take(n).collect::<String>())
    }
}

// the worker's last answer, from its messages: the last assistant message with text, cut
pub fn worker_summary(messages: &[Json]) -> String {
    let t = messages
        .iter()
        .rev()
        .filter(|m| m.get("role").and_then(Json::as_str) == Some("assistant"))
        .filter_map(|m| m.get("content").and_then(Json::as_str))
        .find(|c| !c.trim().is_empty() && c.trim() != "(stopped)")
        .unwrap_or("")
        .trim()
        .to_string();
    if t.chars().count() <= SUMMARY_MAX {
        t
    } else {
        format!("{}\n[cut]", t.chars().take(SUMMARY_MAX).collect::<String>())
    }
}

// .hurairah/Fission.md (else in hurairah's home folder): entries are only added
pub fn log_path(project_root: Option<&std::path::Path>) -> std::path::PathBuf {
    match project_root {
        Some(r) => r.join(crate::project::DIR).join("Fission.md"),
        None => crate::session::home().join("Fission.md"),
    }
}

// Where a worker's own chat is kept: .hurairah/fission/step-N.json (step-N-try-K.json for a step's later
// workers). The main chat holds only a step's report, so without this a worker that failed or looped could not be
// read afterwards. `try_n` counts from 1.
pub fn worker_path(project_root: Option<&std::path::Path>, i: usize, try_n: usize) -> std::path::PathBuf {
    let dir = match project_root {
        Some(r) => r.join(crate::project::DIR).join("fission"),
        None => crate::session::home().join("fission"),
    };
    if try_n <= 1 {
        dir.join(format!("step-{}.json", i + 1))
    } else {
        dir.join(format!("step-{}-try-{}.json", i + 1, try_n))
    }
}

// writes a worker's chat: its step, how it ended ("running" while it works) and its messages, as they were sent
pub fn save_worker(path: &std::path::Path, i: usize, total: usize, step: &str, status: &str, messages: &[Json]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let j = Json::obj(vec![
        ("step", Json::Num((i + 1) as f64)),
        ("of", Json::Num(total as f64)),
        ("text", Json::str(step)),
        ("status", Json::str(status)),
        ("messages", Json::Arr(messages.to_vec())),
    ]);
    std::fs::write(path, j.dump())
}

// the heading of a request's entries
pub fn request_heading(request: &str, secs: u64) -> String {
    let first = request.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    format!("## {} UTC · {}\n\n", crate::research::store::stamp(secs), cut(first, 120))
}

// adds the report to the log, with the request's heading first when `heading` is given; the file starts with a
// title. Returns the task's number in the file.
pub fn log(path: &std::path::Path, heading: Option<&str>, r: &Report) -> std::io::Result<usize> {
    use std::io::Write;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let had = std::fs::read_to_string(path).unwrap_or_default();
    let n = had.lines().filter(|l| l.starts_with("### Task ")).count() + 1;
    let mut add = String::new();
    if had.is_empty() {
        add.push_str("# Fission Execution Log\n\nWritten by hurairah from what it saw (the files each step changed, its check), not from what the workers said.\n\n");
    }
    if let Some(h) = heading {
        add.push_str(h);
    }
    add.push_str(&r.entry(n));
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(add.as_bytes())?;
    Ok(n)
}

// BadPolyStrata keeps the workers' prefix under one name per project, so a new prefix takes the old one's place
// (the name's characters are the server's: letters, digits, . _ -)
pub fn pin_name(project_root: Option<&std::path::Path>) -> String {
    let key = project_root.map(|r| r.display().to_string()).unwrap_or_default();
    format!("hurairah-fission-{:012x}", crate::research::clean::fnv(key.as_bytes()) & 0xffff_ffff_ffff)
}

// Whether a request read again what the server should have had: the worker's pinned prefix (`expected`: its
// tokens; the engine goes on from a checkpoint a token or so before a prompt's end, hence the slack), or the main
// chat when it comes back (`expected`: its size before the workers; a reply's thinking is not sent again, so only
// a read of most of it counts). None: the server did not say what it had cached.
pub fn prefix_read_again(cached: Option<u64>, expected: u64) -> Option<bool> {
    cached.map(|c| c + 8 < expected)
}

pub fn main_read_again(cached: Option<u64>, expected: u64) -> Option<bool> {
    cached.map(|c| c * 2 < expected)
}

// after this many workers read the prefix again in one request, the user is told how to keep it
pub const MISSES_TOLD: usize = 3;

// The main agent gets a turn of its own only now and then, not after every step (each turn of its own reads the
// reports and thinks, which is the growth fission is there to stop): when a step did not end well, and after every
// CHECK_EVERY completed steps to check that the parts fit together. The end of the request has the testing turn.
pub const CHECK_EVERY: usize = 3;
// the tries a step gets (the first and two more); then the main agent passes over it or the steps stop on it
pub const MAX_TRIES: usize = 3;
// After this many workers that did not end well, the next one and the main agent are told to doubt the step's check
// before its code: a check that expects a wrong value fails right code for as long as someone tries.
pub const DOUBT_AFTER: usize = 2;

pub const REVIEW: &str = include_str!("../include/fission/review.txt");
pub const FAILED: &str = include_str!("../include/fission/failed.txt");
pub const LAST: &str = include_str!("../include/fission/last.txt");
pub const DOUBT: &str = include_str!("../include/fission/doubt.txt");
pub const DOUBT_MAIN: &str = include_str!("../include/fission/doubt_main.txt");

// the main agent's turn after CHECK_EVERY completed steps
pub fn review_prompt() -> String {
    REVIEW.trim().to_string()
}

// the main agent's turn after a step that did not end well (tries: how many it has had; doubt: Run::doubt)
pub fn failed_prompt(tries: usize, doubt: bool) -> String {
    let doubt = if doubt { format!("\n{}", DOUBT_MAIN.trim()) } else { String::new() };
    format!("{}{}\nThis step has had {} of {} tries.", FAILED.trim(), doubt, tries, MAX_TRIES)
}

// the main agent's turn after a step's last try: pass over it, or stop
pub fn last_prompt() -> String {
    LAST.trim().to_string()
}

// what a worker's task ends with when the step's check is to be doubted. In the task, not in the shared prefix,
// which stays the same to the byte.
pub fn doubt_note() -> String {
    format!("\n\n{}", DOUBT.trim())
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

    fn report(status: Status, check: Option<Check>) -> Report {
        Report { i: 1, total: 3, text: "parse it".into(), context: "src/p.rs: fn parse".into(), status, files: vec!["src/p.rs".into()], check, open: 0, summary: "I wrote parse; all good".into() }
    }

    #[test]
    fn a_step_is_completed_only_on_what_hurairah_saw() {
        let ok = check_of("make test", "exit code 0 after 1.0s\nok");
        let bad = check_of("make test", "exit code 2 after 1.0s\nboom");
        assert_eq!(status(Some(&ok), true, 0), Status::Completed);
        assert_eq!(status(None, false, 0), Status::Unchecked);
        assert_eq!(status(None, true, 0), Status::Failed("no check ran".into()));
        assert_eq!(status(Some(&bad), true, 0), Status::Failed("check `make test` exited 2".into()));
        assert_eq!(status(Some(&ok), true, 2), Status::Failed("the code review left 2 findings open".into()));
        assert!(Status::Completed.ok() && Status::Unchecked.ok() && !Status::Stopped.ok());
    }

    #[test]
    fn a_report_keeps_the_facts_and_the_worker_s_claim_apart() {
        let r = report(Status::Failed("check `make test` exited 2".into()), Some(check_of("make test", "exit code 2 after 1.0s\nline a\nline b\nline c")));
        assert_eq!(r.line(), "Step 2/3 Failed (check `make test` exited 2): parse it · files: src/p.rs · check `make test` exit 2");
        let m = r.message();
        assert!(m.contains("Last lines of the check:\nline b\nline c") && m.contains("The worker's own answer (its claim, not checked):\nI wrote parse"), "{}", m);
        let e = r.entry(7);
        assert!(e.starts_with("### Task 007: parse it\n") && e.contains("- Status: Failed") && e.contains("- Files: src/p.rs") && e.contains("- Check: `make test` exit 2") && e.contains("- Handoff (from the plan): src/p.rs: fn parse"), "{}", e);
        // a completed step's report has no check lines
        let ok = report(Status::Completed, Some(check_of("make test", "exit code 0 after 1.0s\nfine")));
        assert!(!ok.message().contains("Last lines"));
    }

    #[test]
    fn the_log_is_only_added_to_and_numbers_its_tasks() {
        let dir = std::env::temp_dir().join(format!("hurairah-fission-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join(".hurairah").join("Fission.md");
        let h = request_heading("make a thing\nmore", 0);
        assert_eq!(log(&p, Some(&h), &report(Status::Completed, None)).unwrap(), 1);
        assert_eq!(log(&p, None, &report(Status::Stopped, None)).unwrap(), 2);
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.starts_with("# Fission Execution Log") && t.contains("UTC · make a thing\n") && t.contains("### Task 001") && t.contains("### Task 002") && t.contains("- Status: Stopped"), "{}", t);
        assert_eq!(t.matches("# Fission Execution Log").count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_worker_s_answer_is_its_last_text() {
        let m = vec![
            Json::obj(vec![("role", Json::str("assistant")), ("content", Json::str("first"))]),
            Json::obj(vec![("role", Json::str("tool")), ("content", Json::str("x"))]),
            Json::obj(vec![("role", Json::str("assistant")), ("content", Json::str("(stopped)"))]),
        ];
        assert_eq!(worker_summary(&m), "first");
        let long = vec![Json::obj(vec![("role", Json::str("assistant")), ("content", Json::str(&"y".repeat(SUMMARY_MAX + 5)))])];
        assert!(worker_summary(&long).ends_with("[cut]"));
    }

    #[test]
    fn a_step_s_tries_are_counted_by_its_text() {
        let mut r = Run::new(prefix("", "", "", Json::Arr(vec![])));
        let cut = Status::Failed("its worker's turns were cut short".into());
        assert_eq!((r.tried("a", &cut), r.tried("a", &cut), r.tried("b", &cut)), (1, 2, 1));
        // twice not ended well: its check is doubted; not for a server that failed, nor once the step is completed
        assert!(r.doubt("a") && !r.doubt("b"));
        // passed over, then completed by a later worker after all: no longer told as not completed
        r.passed = vec!["z".into(), "y".into()];
        r.passed_told = 2;
        r.tried("z", &Status::Completed);
        assert_eq!((r.passed.clone(), r.passed_told), (vec!["y".to_string()], 1));
        r.passed.clear();
        r.passed_told = 0;
        let server = Status::Failed(format!("{}no answer", SERVER_FAILED));
        assert_eq!((r.tried("b", &server), r.doubt("b")), (2, false));
        assert_eq!((r.tried("a", &Status::Completed), r.failed_of("a"), r.tries_of("a"), r.doubt("a")), (0, 0, 3, false));
        // the step it decides about: marked done, or taken off the list, is passed over and told once
        let it = |t: &str, done: bool| Item { text: t.into(), done, ..Item::default() };
        r.deciding = Some("b".into());
        assert_eq!(r.decided(&[it("a", true), it("b", false)]), None);
        r.deciding = Some("b".into());
        assert_eq!(r.decided(&[it("a", true), it("b", true)]), Some("b".into()));
        r.deciding = Some("c".into());
        let (old, new) = (vec![it("a", true), it("c", false)], vec![it("a", true)]);
        r.follow(&old, &new, &crate::tools::todo::same_steps(&old, &new, true));
        assert_eq!((r.decided(&new), r.decided(&new), r.passed.len()), (Some("c".into()), None, 2));
        assert!(!failed_prompt(1, false).contains("its check is wrong") && failed_prompt(2, true).contains("its check is wrong"));
        assert!(failed_prompt(2, false).ends_with("2 of 3 tries.") && failed_prompt(2, false).contains("Do not write or change code yourself"));
        assert!(review_prompt().contains("run the build"));
    }

    #[test]
    fn the_pin_is_named_by_the_project() {
        let a = pin_name(Some(std::path::Path::new("/x/a")));
        assert_eq!(a, pin_name(Some(std::path::Path::new("/x/a"))));
        assert_ne!(a, pin_name(Some(std::path::Path::new("/x/b"))));
        assert!(a.len() <= 64 && a.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)), "{}", a);
    }

    #[test]
    fn a_read_again_is_told_only_when_the_server_said_what_it_had() {
        assert_eq!(prefix_read_again(Some(1230), 1234), Some(false));
        assert_eq!(prefix_read_again(Some(0), 1234), Some(true));
        assert_eq!(prefix_read_again(None, 1234), None);
        assert_eq!(main_read_again(Some(9000), 10000), Some(false));
        assert_eq!(main_read_again(Some(100), 10000), Some(true));
        assert_eq!(main_read_again(None, 10000), None);
    }

    #[test]
    fn the_planner_gets_the_context_part_only_with_fission_on() {
        assert_eq!(planner(false), crate::experts::PLANNER.trim_end());
        let on = planner(true);
        assert!(on.starts_with(crate::experts::PLANNER.trim_end()) && on.contains("give every step a context"), "{}", on);
    }
}
