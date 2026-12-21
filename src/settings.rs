// The tool switches, kept between runs in $HURAIRAH_HOME/settings (else ~/.hurairah/settings).
// One "name value" per line:
//   search on|off
//   command ask|auto|off     (ask: a yes or no before each command; auto: runs without asking)
//   research on|off
//   todo on|off
//   learn on|off             (/learn and @learn: lessons from the user's corrections)
//   learn text on|off        (saved lessons as text added to the prompt when their keywords match)
//   learn notes on|off       (saved lessons as engine note records, given to the server)
//   raw on|off               (/raw: on, the answer's text as the model wrote it; off, markdown is drawn in colour)
//   skills on|off            (skills: the index, the skill tool and the skills expert; on by default)
//   experts on|off           (the expert instructions: the model calls them, or @experts/<name>; on by default)
//   advisor on|off           (/advisor: questions and a better prompt after each prompt; on by default)
//   jasosa on|off            (@jasosa: the model fixes an answer by itself with note records)
//   steps on|off             (/steps: the to-do list's steps sent to the model one at a time; on by default)
//   tests on|off             (/tests: a request that changed project files ends with a turn that tests them; on by default)
//   code-reviewer on|off     (/code-reviewer: each part of code written is reviewed, and its findings fixed; on by default)
//   edit-only on|off         (/edit-only: a file that exists is changed with the edit tool, never written again whole; on by default)
//   fission on|off           (/fission: each step of /steps a worker with messages of its own; on by default)
//   approval on|off          (/approval: nothing asks for a yes; on by default)
//   continue ask|auto|off   (/continue: the server stopped while answering: ask to go on from where it stopped, go on
//                            without asking, or only say it failed; ask by default)
//   auto-compact N|off      (/auto-compact: the chat is compacted once the next prompt would be N% of the context;
//                            75 by default)
//   calls N, stall N, thinking on|off, auto-scroll on|off, notes on|off, effort <level>|default
// A missing file, line or value keeps the default: every switch on (raw, a way of showing, off), commands asked.

use crate::session;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommandMode {
    Off,
    Ask,
    Auto,
}

impl CommandMode {
    pub fn on(self) -> bool {
        self != CommandMode::Off
    }
    pub fn name(self) -> &'static str {
        match self {
            CommandMode::Off => "off",
            CommandMode::Ask => "ask",
            CommandMode::Auto => "auto",
        }
    }
    pub fn named(s: &str) -> Option<CommandMode> {
        Some(match s {
            "off" => CommandMode::Off,
            "on" | "ask" => CommandMode::Ask,
            "auto" => CommandMode::Auto,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Switches {
    pub search: bool,
    pub command: CommandMode,
    pub research: bool,
    pub todo: bool,
    pub learn: bool,
    pub learn_text: bool,
    pub learn_notes: bool,
    pub learn_facts: bool, // /learn facts on: a fact a search taught the model is learned (learn/fact.rs)
    pub project: bool, // /init on|off: the project's AGENTS.md and notes go into the chat
    pub approval: bool, // /approval on: everything that would ask for a yes is approved without asking
    pub raw: bool,      // /raw on: the answer as the model wrote it (no colours or styles)
    pub skills: bool,   // /skills on: the skill index is given to the model, and it may load and (when asked) design skills
    pub experts: bool,  // /experts on: the model may call experts (and @experts/<name> works)
    pub advisor: bool,  // /advisor on: each prompt gets questions and a rewrite before it is sent
    pub jasosa: bool,   // /jasosa on: the jasosa tool is offered (only where the engine has it)
    pub tests: bool,    // /tests on: a request that changed project files gets one more turn to test them
    pub steps: bool,    // /steps on: once the model has a to-do list, each open step goes to it as a turn of its own
    pub fission: bool,  // /fission on: each step of /steps runs as a worker with messages of its own; on by default
    pub review: bool,   // /code-reviewer on: each part of code written (a step, or an answer that changed files) is reviewed
    pub edit_only: bool, // /edit-only on: a file that exists and has text is changed with the edit tool, never written again whole
    pub calls: usize,   // /calls N: tool calls for one turn; past them the turn ends and the work goes on in a new turn
    pub cont: CommandMode, // /continue: an answer the server stopped in goes on from where it stopped (ask, auto) or fails (off)
    pub compact: u8,    // /auto-compact: compacted at this percent of the context; 0: off
    pub stall: u64,     // /stall N: seconds the server may send nothing during an answer before it is stopped; 0: never
    pub thinking: bool, // /thinking: the thinking text shown (off: a line counts it)
    pub auto_scroll: bool, // /auto-scroll: new text shows as it comes
    pub notes: bool,    // /notes: research writes Notes.md
    pub effort: String, // /effort: the level picked ("auto", or one the model lists); "": the server's default
    pub map_here: bool, // not kept: the project has an index (/init's map); set by the REPL
    pub jasosa_here: bool, // not kept: the server takes note records (BadPolyStrata jasosa); set by the REPL
}

// tool calls for one turn. 8 ended real work (a file written in a few commands, then its checks) half way
pub const DEFAULT_CALLS: usize = 24;
pub const MAX_CALLS: usize = 200;

// seconds the server may send nothing during an answer (no text, thinking or prompt progress) before hurairah stops
// it as failed. A real run's worker waited 846 s for an engine that said nothing, until the server ended it. Before
// the answer's first sign the wait is longer (STALL_FIRST times), for a server that reads a long prompt silently.
pub const DEFAULT_STALL: u64 = 180;
pub const STALL_FIRST: u64 = 3;
pub const MAX_STALL: u64 = 3600;

// seconds from text: 0 (never) or 5 to MAX_STALL
pub fn stall_named(v: &str) -> Option<u64> {
    v.parse::<u64>().ok().filter(|n| *n == 0 || (5..=MAX_STALL).contains(n))
}

// a number of calls from text: 1 to MAX_CALLS
pub fn calls_named(v: &str) -> Option<usize> {
    v.parse::<usize>().ok().filter(|n| (1..=MAX_CALLS).contains(n))
}

impl Default for Switches {
    fn default() -> Switches {
        Switches { search: true, command: CommandMode::Ask, research: true, todo: true, learn: true, learn_text: true, learn_notes: true, learn_facts: true, project: true, approval: true, jasosa: true, jasosa_here: false, map_here: false, advisor: true, experts: true, skills: true, raw: false, steps: true, fission: true, tests: true, review: true, edit_only: true, calls: DEFAULT_CALLS, cont: CommandMode::Ask, compact: crate::compact::DEFAULT_PERCENT, stall: DEFAULT_STALL, thinking: true, auto_scroll: true, notes: true, effort: String::new() }
    }
}

fn on_off(s: &str) -> Option<bool> {
    match s {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

impl Switches {
    pub fn parse(text: &str) -> Switches {
        let mut s = Switches::default();
        for line in text.lines() {
            let mut it = line.split_whitespace();
            let (k, v) = match (it.next(), it.next()) {
                (Some(k), Some(v)) => (k, v),
                _ => continue,
            };
            // "learn text on", "learn notes on" and "learn facts on" have a second word
            if k == "learn" && (v == "text" || v == "notes" || v == "facts") {
                if let Some(b) = it.next().and_then(on_off) {
                    match v {
                        "text" => s.learn_text = b,
                        "notes" => s.learn_notes = b,
                        _ => s.learn_facts = b,
                    }
                }
                continue;
            }
            match k {
                "search" => s.search = on_off(v).unwrap_or(s.search),
                "command" => s.command = CommandMode::named(v).unwrap_or(s.command),
                "research" => s.research = on_off(v).unwrap_or(s.research),
                "todo" => s.todo = on_off(v).unwrap_or(s.todo),
                "learn" => s.learn = on_off(v).unwrap_or(s.learn),
                "project" => s.project = on_off(v).unwrap_or(s.project),
                "approval" => s.approval = on_off(v).unwrap_or(s.approval),
                "advisor" => s.advisor = on_off(v).unwrap_or(s.advisor),
                "skills" => s.skills = on_off(v).unwrap_or(s.skills),
                "experts" => s.experts = on_off(v).unwrap_or(s.experts),
                "raw" => s.raw = on_off(v).unwrap_or(s.raw),
                "steps" => s.steps = on_off(v).unwrap_or(s.steps),
                "fission" => s.fission = on_off(v).unwrap_or(s.fission),
                "tests" => s.tests = on_off(v).unwrap_or(s.tests),
                "code-reviewer" => s.review = on_off(v).unwrap_or(s.review),
                "edit-only" => s.edit_only = on_off(v).unwrap_or(s.edit_only),
                "jasosa" => s.jasosa = on_off(v).unwrap_or(s.jasosa),
                "calls" => s.calls = calls_named(v).unwrap_or(s.calls),
                "stall" => s.stall = stall_named(v).unwrap_or(s.stall),
                "auto-compact" => s.compact = crate::compact::percent_named(v).unwrap_or(s.compact),
                "continue" => s.cont = CommandMode::named(v).unwrap_or(s.cont),
                "thinking" => s.thinking = on_off(v).unwrap_or(s.thinking),
                "auto-scroll" => s.auto_scroll = on_off(v).unwrap_or(s.auto_scroll),
                "notes" => s.notes = on_off(v).unwrap_or(s.notes),
                // a level is one word; "default" is the server's
                "effort" => s.effort = if v == "default" { String::new() } else { v.to_string() },
                _ => {}
            }
        }
        s
    }

    pub fn text(&self) -> String {
        let w = |b: bool| if b { "on" } else { "off" };
        format!(
            "search {}\ncommand {}\nresearch {}\ntodo {}\nlearn {}\nlearn text {}\nlearn notes {}\nlearn facts {}\nproject {}\napproval {}\njasosa {}\nadvisor {}\nexperts {}\nskills {}\nraw {}\nsteps {}\nfission {}\ntests {}\ncode-reviewer {}\nedit-only {}\ncalls {}\ncontinue {}\nauto-compact {}\nstall {}\nthinking {}\nauto-scroll {}\nnotes {}\neffort {}\n",
            w(self.search),
            self.command.name(),
            w(self.research),
            w(self.todo),
            w(self.learn),
            w(self.learn_text),
            w(self.learn_notes),
            w(self.learn_facts),
            w(self.project),
            w(self.approval),
            w(self.jasosa),
            w(self.advisor),
            w(self.experts),
            w(self.skills),
            w(self.raw),
            w(self.steps),
            w(self.fission),
            w(self.tests),
            w(self.review),
            w(self.edit_only),
            self.calls,
            self.cont.name(),
            if self.compact == 0 { "off".to_string() } else { self.compact.to_string() },
            self.stall,
            w(self.thinking),
            w(self.auto_scroll),
            w(self.notes),
            if self.effort.is_empty() { "default" } else { &self.effort }
        )
    }

    pub fn load(file: &Path) -> Switches {
        fs::read_to_string(file).map(|t| Switches::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(d) = file.parent() {
            fs::create_dir_all(d)?;
        }
        fs::write(file, self.text())
    }
}

// The key of a line of the file: its first word, or two words for "learn text" and "learn notes".
fn key_of(line: &str) -> Option<String> {
    let mut it = line.split_whitespace();
    let k = it.next()?;
    match (k, it.next()) {
        ("learn", Some(w @ ("text" | "notes"))) => Some(format!("learn {}", w)),
        _ => Some(k.to_string()),
    }
}

// What is written when this run saves: the file as it is on disk now, with only the lines this run changed (the
// ones where `now` differs from `before`, what it loaded or last saved) put in. Another hurairah running at the
// same time, or an older one, keeps what it set, and a line this build does not know (a switch of a newer one)
// stays in the file instead of being dropped.
pub fn merge(disk: &str, before: &str, now: &str) -> String {
    let lines = |t: &str| t.lines().filter_map(|l| Some((key_of(l)?, l.trim().to_string()))).collect::<Vec<(String, String)>>();
    let (b, n) = (lines(before), lines(now));
    let mut out: Vec<String> = disk.lines().map(|l| l.to_string()).collect();
    for (k, line) in &n {
        if b.iter().any(|(bk, bl)| bk == k && bl == line) {
            continue;
        }
        let mut put = false;
        out.retain_mut(|l| {
            if key_of(l).as_deref() != Some(k.as_str()) {
                return true;
            }
            if put {
                return false;
            }
            *l = line.clone();
            put = true;
            true
        });
        if !put {
            out.push(line.clone());
        }
    }
    let mut t = out.join("\n");
    if !t.is_empty() {
        t.push('\n');
    }
    t
}

impl Switches {
    // saves what this run changed since `before` into the file as it is now (merge), written whole at once
    pub fn save_changes(&self, before: &Switches, file: &Path) -> io::Result<()> {
        if let Some(d) = file.parent() {
            fs::create_dir_all(d)?;
        }
        let disk = fs::read_to_string(file).unwrap_or_default();
        crate::project::write_atomic(file, &merge(&disk, &before.text(), &self.text()))
    }
}

pub fn file() -> PathBuf {
    session::home().join("settings")
}
