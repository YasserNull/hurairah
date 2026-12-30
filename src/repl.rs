// The REPL: type a prompt, Enter sends it, the answer streams back.
// Typing "/" at the start shows the commands under the line; Up/Down pick, Tab or Enter take one.
// Typing "@" at the start of a word shows what can be mentioned: @research makes the message a research.
// Ctrl+C stops an answer or a research (or clears the line), Ctrl+D on an empty line or /exit quits.
// /research <question> runs a long web research on its own thread; its status line redraws in place.
// Without a terminal (piped input) it reads one prompt or command per line.

use crate::api::{self, Delta, Model, StreamError};
use crate::http::Endpoint;
use crate::json::Json;
use crate::research::run::{Config, Event, Outcome, RealWeb, Run};
use crate::research::steps::Engine;
use crate::research::store::{self, now_secs, Store};
use crate::session;
use crate::project::{self, Project};

mod init_ui;
mod topic_ui;
mod advisor_ui;
mod review_ui;
mod replay;
mod compact_ui;
mod web_ui;
pub use replay::replay;
use advisor_ui::AdvisePending;
pub use web_ui::Plan as WebPlan;
use review_ui::Part;
use init_ui::{InitDone, InitPending, ProbeDone};
use topic_ui::{TopicDone, TopicRun};
use crate::tools::{self, todo, Call, Calls, Mode, TextCalls};
use crate::settings::{self, CommandMode, Switches};
use crate::learn::{self, fact as learn_fact, factflow, flow, kind::{self as learn_kind, Kind}, ui::{self as learn_ui, LearnArg}};
use std::path::PathBuf;
use crate::web::hub;
use std::time::Duration;
use crate::term::{self, Decoder, Key};
use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

const SYSTEM: &str = include_str!("../include/system.txt");

const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[31m";
const INV: &str = "\x1b[7m";
const RESET: &str = "\x1b[0m";
const GREY: &str = "\x1b[90m";
const PROMPT: &str = "\x1b[1;36m›\x1b[0m ";
// the input's band: the line typed in, on a grey ground with light text so it reads on dark and light
// terminals alike. One row (a long line wraps onto more). Only while typing: a line sent stays, without it.
const BAND: &str = "\x1b[48;5;236;38;5;255m";
const BAND_PROMPT: &str = "\x1b[1;36m›\x1b[22;38;5;255m ";
const PROMPT_WIDTH: usize = 2;

// the files new or changed between two lists of (path, hash); a file gone counts too
// (notes and plain text, like Notes.md or Todo.md, are not what tests are for)
pub fn changed_files(before: &[(String, String)], after: &[(String, String)]) -> Vec<String> {
    let mut v: Vec<String> = after.iter().filter(|a| !before.iter().any(|b| b == *a)).map(|a| a.0.clone()).collect();
    for b in before {
        if !after.iter().any(|a| a.0 == b.0) {
            v.push(b.0.clone());
        }
    }
    v.retain(|p| !matches!(crate::init::scan::lang_of(p), "markdown" | "text"));
    v
}

// the job a job call is about, as a number or as text ("1", "job 1")
fn job_id(call: &Call) -> usize {
    call.json().and_then(|v| v.get("id").cloned()).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().trim_start_matches("job").trim().parse().ok()))).map(|n| n as usize).unwrap_or(0)
}

fn job_read(call: &Call) -> Option<usize> {
    (call.arg("action").unwrap_or_default().trim() == "read").then(|| job_id(call))
}

// /steps: the step the model is on
struct Drive {
    text: String, // the step, as the to-do list has it
    n: usize,     // steps (and check turns) this request has had
    ran: bool,    // a command ran during this step's turns (its check)
    asked: bool,  // the model was asked once to run the check it skipped
    unended: bool, // it was asked once to run its check in a form that ends (it was cut off)
    cut: bool,    // its last turn ended before the step was done (the call limit, repeats)
    resumed: bool, // it was given one more turn to finish after such an end
    looped: bool, // that end was a repeat, not the call limit
    own_script: bool, // the result is being opened, or was, because the step kept running a check script of its own
    script_over: bool, // that look was right: it is the step's check, unless a file changes after it
    told: bool,   // it was told once that its check passed, so it ends (todo::finish_prompt)
    changed: bool, // a file was written or edited after its last check
    wrote: bool,  // a file was written or edited in this step's turns
    unchecked: usize, // lines of code written since a command last ran or built the work (command::PART_LINES at most)
    looked: bool, // hurairah (or the step itself) opened the result as the user does since the last change, and it was right
    compared: bool, // the step's picture was compared with what it was to show
    look_fixes: usize, // turns it had to fix what a look showed (MAX_LOOK_FIXES at most)
    nudged: bool, // it was told once that half of its calls went and nothing was written
    repeated: Option<String>, // the call that came again and again, when that ended its last turn
    firm: bool,   // `check` ran a program or a build after the step wrote something (or in a step tried again): a look at
                  // a file does not replace it
    check: Option<crate::fission::Check>, // the last command its turns ran (not a background job), and how it ended
}

fn miscall_line(wrong: &[String]) -> String {
    format!("{} against the library's own definition still in the files: asking for the fix", if wrong.len() == 1 { "1 call".to_string() } else { format!("{} calls", wrong.len()) })
}

// the look at the result after a step's turn runs as a tool does, under this name
const LOOK_STEP: &str = "look at the result";
const BEFORE: &str = "look before the work"; // the look before a request that speaks of something wrong (look_before)
const PROVE: &str = "open the result"; // the look that a test's "works" has to stand (prove)
const STOPPED_LOOK: &str = "stopped by the user";
// the turns a step gets to fix what the looks at its result showed
const MAX_LOOK_FIXES: usize = 2;

fn look_picture() -> String {
    crate::session::home().join("look.png").display().to_string()
}

// how the user opens the result, from the to-do call
fn open_said(call: &Call) -> Option<String> {
    call.json().and_then(|v| v.get("open").and_then(|o| o.as_str()).and_then(tools::look::target))
}

impl Drive {
    // The step's last check was a look of its own, which exits 1 for a picture of one colour; judged by what the step
    // was to show, that is no failure (a page that waits for a later step's file: a real step failed three times on it)
    fn look_is_right(&mut self) {
        if let Some(c) = self.check.as_mut().filter(|c| c.code == Some(1) && tools::look::is_look(&c.cmd)) {
            c.code = Some(0);
        }
    }
}

// ---------- the / menu (pure, tested) ----------

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub text: String,
    pub desc: String,
    pub submit: bool,  // false: taking it fills the line (it needs an argument)
    pub enabled: bool, // false: shown grey, the arrows pass over it and it cannot be taken
    pub before: String, // what stays on the line before it when it is taken (an @ mention keeps the words before it)
}

fn item(text: &str, desc: &str, submit: bool) -> Item {
    Item { text: text.into(), desc: desc.into(), submit, enabled: true, before: String::new() }
}

// what can follow an @ inside a message: (name, what it does)
// a line of the research to-do list: the goal and the step running stand out, done steps are dim
pub fn todo_line(l: &str, color: bool) -> String {
    let t = l.trim_start();
    if !color {
        return l.to_string();
    }
    if l.starts_with("To-do") || t.starts_with('✱') {
        format!("{}{}{}", BOLD, l, RESET)
    } else if t.starts_with('✓') || t.starts_with('✗') {
        format!("{}{}{}", GREY, l, RESET)
    } else {
        l.to_string()
    }
}

// why /jasosa and @jasosa are grey
const NO_JASOSA: &str = "this engine takes no note records (BadPolyStrata with jasosa), so @jasosa cannot run here";

const MENTIONS: [(&str, &str); 7] = [
    ("@search", "search the web for this"),
    ("@command", "run a shell command for this"),
    ("@research", "deep web research on this"),
    ("@jasosa", "give a question and its right answer: the model fixes itself with note records"),
    ("@learn", "teach the model: what its last answer got wrong (+fix), or a topic to learn (+topic)"),
    ("@experts/programmer", "the programmer expert's instructions for this"),
    ("@experts/planner", "the planner expert: a plan first, with parts, research and a checklist"),
];

// the @ menu: when the word being typed starts with @, the mentions it can still become.
// None when the last word is not an @ word (or the line ends with a space).
// the level a plan line names: "effort: low" (a bullet or a heading may come before it), lower case
pub fn effort_line(text: &str) -> Option<String> {
    text.lines().rev().find_map(|l| {
        let t = l.trim().trim_start_matches(['-', '*', '#', ' ']).trim_start_matches("**");
        let rest = t.strip_prefix("effort:").or_else(|| t.strip_prefix("Effort:"))?;
        let word: String = rest.trim().trim_start_matches("**").chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        (!word.is_empty()).then(|| word.to_lowercase())
    })
}

pub fn mention_menu(buf: &str) -> Option<Vec<Item>> {
    if buf.ends_with(char::is_whitespace) {
        return None;
    }
    let start = buf.rfind(char::is_whitespace).map(|i| i + buf[i..].chars().next().unwrap().len_utf8()).unwrap_or(0);
    let word = &buf[start..];
    if !word.starts_with('@') {
        return None;
    }
    Some(
        MENTIONS
            .iter()
            .filter(|(m, _)| m.starts_with(word))
            .map(|(m, d)| Item { before: buf[..start].to_string(), ..item(m, d, false) })
            .collect(),
    )
}

// the item the selection is on: `sel`, or the next one that can be taken; None when none can
pub fn selected(items: &[Item], sel: usize) -> Option<usize> {
    let n = items.len();
    (0..n).map(|k| (sel.min(n.saturating_sub(1)) + k) % n).find(|&i| items[i].enabled)
}

// the next item that can be taken, going down (step 1) or up (step n-1)
fn move_sel(items: &[Item], sel: usize, step: usize) -> usize {
    let n = items.len();
    let from = selected(items, sel).unwrap_or(0);
    (1..=n).map(|k| (from + k * step) % n).find(|&i| items[i].enabled).unwrap_or(from)
}

// efforts: the model's thinking levels, effort: the one chosen, thinking: whether thinking is shown
pub fn menu(buf: &str, efforts: &[String], effort: Option<&str>, thinking: bool) -> Vec<Item> {
    menu_with(buf, efforts, effort, thinking, true)
}

// the same, with auto_scroll: whether new text shows as it comes (/auto-scroll)
pub fn menu_with(buf: &str, efforts: &[String], effort: Option<&str>, thinking: bool, auto_scroll: bool) -> Vec<Item> {
    if !buf.starts_with('/') {
        return mention_menu(buf).unwrap_or_default();
    }
    // the argument of /effort (and its old name /think): the levels, and auto (the plan sets them)
    for name in ["/effort", "/think"] {
        if let Some(arg) = buf.strip_prefix(name).and_then(|a| a.strip_prefix(' ')) {
            let arg = arg.trim_start();
            let mut levels: Vec<&str> = efforts.iter().map(String::as_str).collect();
            if !levels.is_empty() {
                levels.push("auto");
            }
            return levels
                .into_iter()
                .filter(|e| e.starts_with(arg))
                .map(|e| {
                    let desc = if effort == Some(e) { "current" } else if e == "auto" { "the plan's effort: lines set it per step" } else { "" };
                    item(&format!("{} {}", name, e), desc, true)
                })
                .collect();
        }
    }
    if let Some(arg) = buf.strip_prefix("/thinking ") {
        let arg = arg.trim_start();
        return [("on", "show the model's thinking"), ("off", "hide it, show only that it is thinking")]
            .iter()
            .filter(|(w, _)| w.starts_with(arg))
            .map(|(w, d)| item(&format!("/thinking {}", w), d, true))
            .collect();
    }
    if let Some(arg) = buf.strip_prefix("/auto-scroll ") {
        let arg = arg.trim_start();
        return [("on", "new text shows as it comes"), ("off", "hold it until the end or a key press, so the view stays put")]
            .iter()
            .filter(|(w, _)| w.starts_with(arg))
            .map(|(w, d)| item(&format!("/auto-scroll {}", w), d, true))
            .collect();
    }
    if let Some(arg) = buf.strip_prefix("/notes ") {
        let arg = arg.trim_start();
        return [("on", "research writes Notes.md: what was found where, what was noticed"), ("off", "no Notes.md")]
            .iter()
            .filter(|(w, _)| w.starts_with(arg))
            .map(|(w, d)| item(&format!("/notes {}", w), d, true))
            .collect();
    }
    if let Some(arg) = buf.strip_prefix("/learn ") {
        let arg = arg.trim_start();
        return [
            ("list", "the saved lessons"),
            ("remove ", "remove a lesson: its note record and its text"),
            ("on", "turn @learn and saved lessons on"),
            ("off", "turn them off"),
            ("text on", "saved lessons go before a message that has their keywords"),
            ("text off", "no text lessons"),
            ("notes on", "saved note records go into the model's thinking (BadPolyStrata)"),
            ("notes off", "no note records"),
        ]
        .iter()
        .filter(|(w, _)| w.starts_with(arg))
        .map(|(w, d)| item(&format!("/learn {}", w), d, !w.ends_with(' ')))
        .collect();
    }
    if buf.contains(char::is_whitespace) {
        return vec![];
    }
    let mut all = vec![];
    // always listed, so it is clear the model has no levels when it is grey
    if efforts.is_empty() {
        all.push(Item { enabled: false, ..item("/effort", "thinking level (this model has none)", false) });
    } else {
        all.push(item("/effort", &format!("thinking level ({})", effort.unwrap_or("server default")), false));
    }
    let shown = if thinking { "shown, enter hides it" } else { "hidden, enter shows it" };
    all.push(item("/thinking", &format!("thinking is {}", shown), true));
    let scroll = if auto_scroll { "on, enter turns it off" } else { "off, enter turns it on" };
    all.push(item("/auto-scroll", &format!("auto-scroll is {}", scroll), true));
    // the Repl puts whether each switch is on in its line (switch_desc)
    all.push(item("/search", "toggle web search", true));
    all.push(item("/command", "toggle running commands", true));
    all.push(item("/approval", "approve everything without asking", true));
    all.push(item("/research", "toggle deep web research", true));
    all.push(item("/todo", "toggle the to-do list", true));
    all.push(item("/steps", "the to-do list's steps sent to the model one at a time", true));
    all.push(item("/fission", "each step a worker with messages of its own; the main chat gets a short report", true));
    all.push(item("/tests", "a request that changed files ends with a turn that tests them", true));
    all.push(item("/code-reviewer", "each part of code written is reviewed (bugs, logic, useless code, a better algorithm) and fixed", true));
    all.push(item("/edit-only", "a file that exists is changed with the edit tool, never written again whole", true));
    all.push(item("/calls", "tool calls for one turn (/calls N); past them the work goes on in a new turn", true));
    all.push(item("/continue", "the server stopped while answering: ask to go on from where it stopped, auto, or off", true));
    all.push(item("/compact", "write a summary of this chat and go on from it, to free the context", true));
    all.push(item("/auto-compact", "compact the chat by itself near the end of the context (on, off, or a percent)", true));
    all.push(item("/web", "a web page for this chat, for a phone or another computer (on, off; enter shows its address and PIN)", true));
    all.push(item("/stall", "seconds a silent server may take before an answer is stopped (/stall N, 0: never)", true));
    all.push(item("/raw", "the answer as the model wrote it (on), or markdown drawn in colour (off)", true));
    all.push(item("/experts", "expert instructions: the model uses them itself, or @experts/<name>", true));
    all.push(item("/skills", "skills: the model loads them; @experts/skills designs one (list shows them)", true));
    all.push(item("/advisor", "questions and a better prompt after each prompt", true));
    all.push(item("/jasosa", "toggle @jasosa: the model fixes itself with note records", true));
    // the Repl puts whether notes are on in this line (notes_desc)
    all.push(item("/notes", "toggle notes (Notes.md during research)", true));
    all.push(item("/learn", "lessons from your corrections: list, remove, on/off", false));
    all.push(item("/init", "learn this project: AGENTS.md and notes (again, status, apply, on/off)", true));
    all.push(item("/resume", "go back to a saved chat", false));
    all.push(item("/clear", "the same as /new", true));
    all.push(item("/new", "clear the screen and start a new chat", true));
    all.push(item("/exit", "quit", true));
    all.into_iter().filter(|i| i.text.starts_with(buf)).collect()
}

// what /auto-compact does now
pub fn auto_compact_desc(percent: u8) -> String {
    if percent == 0 {
        "off: the chat is never compacted by itself (/compact does it now; near the end of the context older tool results are cut)".into()
    } else {
        format!("{}%: once the next prompt would be {}% of the context, the model writes a summary and the chat goes on from it (/auto-compact on, off or {} to {})", percent, percent, crate::compact::MIN_PERCENT, crate::compact::MAX_PERCENT)
    }
}

// the /notes line of the menu, with whether notes are on
pub fn notes_desc(on: bool) -> String {
    if on { "notes are on (Notes.md during research), enter turns them off".into() } else { "notes are off, enter turns them on".into() }
}

// the line of a switch in the / menu, with its state and what Enter does
pub fn switch_desc(name: &str, sw: &Switches) -> Option<String> {
    let (on, what) = match name {
        "/search" => (sw.search, "web search"),
        "/research" => (sw.research, "deep web research"),
        "/todo" => (sw.todo, "the to-do list"),
        "/steps" => (sw.steps, "steps one at a time (each to-do step a turn of its own)"),
        "/fission" => (sw.fission, "fission (each step a worker with messages of its own, a report in the main chat)"),
        "/tests" => (sw.tests, "testing at the end of a request that changed files"),
        "/code-reviewer" => (sw.review, "the code reviewer (each part written is reviewed, then fixed)"),
        "/edit-only" => (sw.edit_only, "edits only for files that exist (no whole rewrites)"),
        "/auto-compact" => return Some(auto_compact_desc(sw.compact)),
        "/calls" => return Some(format!("{} tool calls for one turn; /calls N sets it (1 to {})", sw.calls, crate::settings::MAX_CALLS)),
        "/raw" => (sw.raw, "the answer as written, no colours or styles"),
        "/experts" => (sw.experts, "the experts (the model calls them, or @experts/<name>)"),
        "/skills" => (sw.skills, "the skills (the index, loading, and designing when asked)"),
        "/advisor" => (sw.advisor, "the advisor (questions, then a better prompt)"),
        "/jasosa" => (sw.jasosa, "@jasosa (fixing itself with note records)"),
        "/learn" => {
            return Some(if sw.learn {
                format!("lessons are on (text {}, notes {}, facts {}); list, remove, on/off", if sw.learn_text { "on" } else { "off" }, if sw.learn_notes { "on" } else { "off" }, if sw.learn_facts { "on" } else { "off" })
            } else {
                "lessons are off; /learn on turns them on".into()
            })
        }
        "/approval" => {
            return Some(if sw.approval {
                "auto approval is on: nothing asks before it runs; enter turns it off".into()
            } else {
                "auto approval is off: commands ask first; enter turns it on".into()
            })
        }
        "/continue" => {
            return Some(match sw.cont {
                CommandMode::Off => "off: an answer the server stopped in fails; /continue ask asks to go on".into(),
                CommandMode::Ask => "ask: when the server stops while answering, asks to go on from where it stopped".into(),
                CommandMode::Auto => "auto: when the server stops while answering, goes on from where it stopped".into(),
            })
        }
        "/command" => {
            return Some(match sw.command {
                CommandMode::Off => "running commands is off, enter turns it on (asks before each)".into(),
                CommandMode::Ask => "running commands is on, asks before each; enter turns it off".into(),
                CommandMode::Auto => "running commands is on, runs without asking; enter turns it off".into(),
            })
        }
        _ => return None,
    };
    Some(format!("{} is {}, enter turns it {}", what, if on { "on" } else { "off" }, if on { "off" } else { "on" }))
}

// the argument of /resume: the saved chats, newest first, as (title, when)
pub fn resume_menu(buf: &str, chats: &[(String, String)]) -> Option<Vec<Item>> {
    let arg = buf.strip_prefix("/resume ")?.trim_start().to_lowercase();
    Some(
        chats
            .iter()
            .enumerate()
            .filter(|(i, (t, _))| (i + 1).to_string().starts_with(&arg) || t.to_lowercase().contains(&arg))
            .map(|(i, (t, when))| item(&format!("/resume {}", i + 1), &format!("{} · {}", t, when), true))
            .collect(),
    )
}

#[derive(Debug, PartialEq)]
pub enum Command {
    Effort(Option<String>),   // None: list the levels. /think is its old name
    Thinking(Option<bool>),   // None: toggle
    AutoScroll(Option<bool>), // None: toggle
    Notes(Option<bool>),      // None: toggle
    Search(Option<bool>),     // None: toggle
    Cmd(Option<CommandMode>), // None: toggle between off and ask
    Continue(Option<CommandMode>), // None: say what it does now
    Approval(Option<bool>),   // None: toggle
    Todo(Option<bool>),       // None: toggle
    Jasosa(Option<bool>),     // None: toggle
    Advisor(Option<bool>),    // None: toggle
    Steps(Option<bool>),      // None: toggle
    Fission(Option<bool>),    // None: toggle
    Tests(Option<bool>),      // None: toggle
    Review(Option<bool>),     // /code-reviewer; None: toggle
    EditOnly(Option<bool>),   // /edit-only; None: toggle
    Calls(Option<usize>),     // None: say how many
    Stall(Option<u64>),       // None: say how long
    AutoCompact(Option<u8>),  // a percent, 0: off; None: say what it does now
    Compact,
    Web(Option<bool>),        // None: say where the page is (address and PIN)
    Skills(Option<bool>),
    SkillsList,
    Experts(Option<bool>),    // None: toggle
    Raw(Option<bool>),        // None: toggle
    Learn(LearnArg),
    Init(crate::init::InitArg),
    Research(ResearchArg),
    Resume(Option<String>), // None: list the saved chats
    Clear,
    New,
    Exit,
    Unknown(String),
}

pub fn command(line: &str) -> Option<Command> {
    let line = line.trim();
    if !line.starts_with('/') {
        return None;
    }
    let mut it = line.split_whitespace();
    let name = it.next().unwrap_or("");
    let arg = it.next().map(|s| s.to_string());
    let rest = line[name.len()..].trim();
    Some(match name {
        "/effort" | "/think" => Command::Effort(arg),
        "/thinking" => match arg.as_deref() {
            None => Command::Thinking(None),
            Some("on" | "show") => Command::Thinking(Some(true)),
            Some("off" | "hide") => Command::Thinking(Some(false)),
            Some(_) => Command::Unknown(line.to_string()),
        },
        "/auto-scroll" => match arg.as_deref() {
            None => Command::AutoScroll(None),
            Some("on") => Command::AutoScroll(Some(true)),
            Some("off") => Command::AutoScroll(Some(false)),
            Some(_) => Command::Unknown(line.to_string()),
        },
        "/notes" => match arg.as_deref() {
            None => Command::Notes(None),
            Some("on") => Command::Notes(Some(true)),
            Some("off") => Command::Notes(Some(false)),
            Some(_) => Command::Unknown(line.to_string()),
        },
        "/search" => match arg.as_deref().map(on_off) {
            None => Command::Search(None),
            Some(Some(b)) => Command::Search(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/todo" => match arg.as_deref().map(on_off) {
            None => Command::Todo(None),
            Some(Some(b)) => Command::Todo(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/command" => match arg.as_deref() {
            None => Command::Cmd(None),
            Some(a) => match CommandMode::named(a) {
                Some(m) => Command::Cmd(Some(m)),
                None => Command::Unknown(line.to_string()),
            },
        },
        "/continue" => match arg.as_deref() {
            None => Command::Continue(None),
            Some(a) => match CommandMode::named(a) {
                Some(m) => Command::Continue(Some(m)),
                None => Command::Unknown(line.to_string()),
            },
        },
        "/raw" => match arg.as_deref().map(on_off) {
            None => Command::Raw(None),
            Some(Some(b)) => Command::Raw(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/experts" => match arg.as_deref().map(on_off) {
            None => Command::Experts(None),
            Some(Some(b)) => Command::Experts(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/skills" => match arg.as_deref() {
            Some("list") => Command::SkillsList,
            a => match a.map(on_off) {
                None => Command::Skills(None),
                Some(Some(b)) => Command::Skills(Some(b)),
                Some(None) => Command::Unknown(line.to_string()),
            },
        },
        "/tests" => match arg.as_deref().map(on_off) {
            None => Command::Tests(None),
            Some(Some(b)) => Command::Tests(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/code-reviewer" => match arg.as_deref().map(on_off) {
            None => Command::Review(None),
            Some(Some(b)) => Command::Review(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/edit-only" => match arg.as_deref().map(on_off) {
            None => Command::EditOnly(None),
            Some(Some(b)) => Command::EditOnly(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/calls" => match arg.as_deref() {
            None => Command::Calls(None),
            Some(a) => match crate::settings::calls_named(a) {
                Some(n) => Command::Calls(Some(n)),
                None => Command::Unknown(line.to_string()),
            },
        },
        "/auto-compact" => match arg.as_deref() {
            None => Command::AutoCompact(None),
            Some(a) => match crate::compact::percent_named(a) {
                Some(p) => Command::AutoCompact(Some(p)),
                None => Command::Unknown(line.to_string()),
            },
        },
        "/web" => match arg.as_deref() {
            None | Some("show") => Command::Web(None),
            Some(a) => match on_off(a) {
                Some(b) => Command::Web(Some(b)),
                None => Command::Unknown(line.to_string()),
            },
        },
        // no argument: the summary keeps what the work needs
        "/compact" => match arg {
            None => Command::Compact,
            Some(_) => Command::Unknown(line.to_string()),
        },
        "/stall" => match arg.as_deref() {
            None => Command::Stall(None),
            Some(a) => match crate::settings::stall_named(a) {
                Some(n) => Command::Stall(Some(n)),
                None => Command::Unknown(line.to_string()),
            },
        },
        "/steps" => match arg.as_deref().map(on_off) {
            None => Command::Steps(None),
            Some(Some(b)) => Command::Steps(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/fission" => match arg.as_deref().map(on_off) {
            None => Command::Fission(None),
            Some(Some(b)) => Command::Fission(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/advisor" => match arg.as_deref().map(on_off) {
            None => Command::Advisor(None),
            Some(Some(b)) => Command::Advisor(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/jasosa" => match arg.as_deref().map(on_off) {
            None => Command::Jasosa(None),
            Some(Some(b)) => Command::Jasosa(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/approval" => match arg.as_deref().map(on_off) {
            None => Command::Approval(None),
            Some(Some(b)) => Command::Approval(Some(b)),
            Some(None) => Command::Unknown(line.to_string()),
        },
        "/research" => Command::Research(research_arg(rest)),
        "/learn" => Command::Learn(learn_ui::learn_arg(rest)),
        "/init" => Command::Init(crate::init::init_arg(rest)),
        "/resume" => Command::Resume(arg),
        "/clear" => Command::Clear,
        "/new" => Command::New,
        "/exit" | "/quit" => Command::Exit,
        _ => Command::Unknown(name.to_string()),
    })
}

fn on_off(s: &str) -> Option<bool> {
    match s {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

#[derive(Debug, PartialEq)]
pub enum ResearchArg {
    Set(Option<bool>), // None: toggle
    Text(String),      // a question after /research: research is asked for with @research now
}

// /research turns research on or off; anything else after it is a question, which gets a hint
pub fn research_arg(rest: &str) -> ResearchArg {
    let rest = rest.trim();
    match rest {
        "" => ResearchArg::Set(None),
        "on" => ResearchArg::Set(Some(true)),
        "off" => ResearchArg::Set(Some(false)),
        _ => ResearchArg::Text(rest.to_string()),
    }
}

// ---------- the line editor (pure, tested) ----------

// the / menu shows this many items at a time; Left and Right turn the page when it has more
pub const MENU_PAGE: usize = 6;

// a menu with more than a page, for a line that starts a command
fn paged(items: &[Item], buf: &str) -> bool {
    buf.starts_with('/') && items.len() > MENU_PAGE
}

#[derive(Debug, PartialEq)]
pub enum Edit {
    Nothing,
    Changed,
    Submit(String),
    Interrupt, // Ctrl+C on an empty line
    Exit,
}

#[derive(Default)]
pub struct Editor {
    pub buf: String,
    pub sel: usize,
    // the cursor, as characters from the end: 0 is the end, so a line set from outside starts there
    pub back: usize,
    // the lines sent before, oldest first (Up and Down go through them) and where Up is now:
    // None while the line is being typed, with what was typed kept in `draft`
    pub hist: Vec<String>,
    hpos: Option<usize>,
    draft: String,
    paste: bool,
    skip_lf: bool,
}

impl Editor {
    // an empty line that keeps the history
    pub fn fresh(&mut self) -> Editor {
        Editor { hist: std::mem::take(&mut self.hist), ..Default::default() }
    }

    // a line that was sent: it goes at the end of the history (not twice in a row)
    pub fn remember(&mut self, line: &str) {
        if !line.trim().is_empty() && self.hist.last().map(|l| l != line).unwrap_or(true) {
            self.hist.push(line.to_string());
        }
        self.hpos = None;
    }

    fn recall(&mut self, i: Option<usize>) -> Edit {
        if self.hpos.is_none() {
            self.draft = self.buf.clone();
        }
        self.hpos = i;
        self.buf = match i {
            Some(i) => self.hist[i].clone(),
            None => std::mem::take(&mut self.draft),
        };
        self.back = 0;
        self.sel = 0;
        Edit::Changed
    }

    // the byte where the cursor is
    pub fn at(&self) -> usize {
        let n = self.buf.chars().count();
        let k = n - self.back.min(n);
        self.buf.char_indices().nth(k).map(|(i, _)| i).unwrap_or(self.buf.len())
    }

    fn put(&mut self, c: char) {
        let i = self.at();
        self.buf.insert(i, c);
    }

    pub fn key(&mut self, k: Key, items: &[Item]) -> Edit {
        let after_cr = std::mem::take(&mut self.skip_lf);
        if self.paste {
            // inside a paste, newlines are text (a \r\n pair is one newline)
            match k {
                Key::PasteEnd => self.paste = false,
                Key::Cr => {
                    self.put('\n');
                    self.skip_lf = true;
                }
                Key::Lf if after_cr => {}
                Key::Lf => self.put('\n'),
                Key::Tab => self.put('\t'),
                Key::Char(c) => self.put(c),
                _ => return Edit::Nothing,
            }
            self.sel = 0;
            return Edit::Changed;
        }
        // typing on a line from the history makes it the line being typed
        if !matches!(k, Key::Up | Key::Down | Key::Left | Key::Right | Key::Other) {
            self.hpos = None;
        }
        match k {
            Key::PasteStart => {
                self.paste = true;
                Edit::Nothing
            }
            Key::Char(c) => {
                self.put(c);
                self.sel = 0;
                Edit::Changed
            }
            Key::Backspace => {
                let i = self.at();
                if let Some((j, _)) = self.buf[..i].char_indices().last() {
                    self.buf.replace_range(j..i, "");
                }
                self.sel = 0;
                Edit::Changed
            }
            // the word before the cursor
            Key::CtrlW => {
                let i = self.at();
                let head = self.buf[..i].trim_end();
                let cut = head.rfind(char::is_whitespace).map(|j| j + head[j..].chars().next().unwrap().len_utf8()).unwrap_or(0);
                self.buf.replace_range(cut..i, "");
                self.sel = 0;
                Edit::Changed
            }
            Key::CtrlU | Key::Esc => {
                self.buf.clear();
                self.back = 0;
                self.sel = 0;
                Edit::Changed
            }
            // the menu, when it has more than a page: Left and Right turn the page (the cursor is for the line)
            Key::Left | Key::Right if paged(items, &self.buf) => {
                let cur = selected(items, self.sel).unwrap_or(0) / MENU_PAGE;
                let last = items.len().div_ceil(MENU_PAGE) - 1;
                let to = if k == Key::Left { cur.checked_sub(1) } else { Some(cur + 1).filter(|p| *p <= last) };
                match to {
                    Some(p) => {
                        let from = p * MENU_PAGE;
                        self.sel = (from..(from + MENU_PAGE).min(items.len())).find(|&i| items[i].enabled).unwrap_or(from);
                        Edit::Changed
                    }
                    None => Edit::Nothing,
                }
            }
            Key::Left => {
                let n = self.buf.chars().count();
                if self.back >= n {
                    return Edit::Nothing;
                }
                self.back += 1;
                Edit::Changed
            }
            Key::Right => {
                if self.back == 0 {
                    return Edit::Nothing;
                }
                self.back -= 1;
                Edit::Changed
            }
            // the menu takes Up and Down, unless a line from the history is shown (it may be a command)
            Key::Up if selected(items, self.sel).is_some() && self.hpos.is_none() => {
                self.sel = move_sel(items, self.sel, items.len() - 1);
                Edit::Changed
            }
            Key::Down if selected(items, self.sel).is_some() && self.hpos.is_none() => {
                self.sel = move_sel(items, self.sel, 1);
                Edit::Changed
            }
            Key::Up => match self.hpos {
                None if !self.hist.is_empty() => self.recall(Some(self.hist.len() - 1)),
                Some(i) if i > 0 => self.recall(Some(i - 1)),
                _ => Edit::Nothing,
            },
            Key::Down => match self.hpos {
                Some(i) if i + 1 < self.hist.len() => self.recall(Some(i + 1)),
                Some(_) => self.recall(None),
                None => Edit::Nothing,
            },
            Key::Tab if selected(items, self.sel).is_some() => {
                let it = &items[selected(items, self.sel).unwrap()];
                self.buf = if it.submit { format!("{}{}", it.before, it.text) } else { format!("{}{} ", it.before, it.text) };
                self.back = 0;
                self.sel = 0;
                Edit::Changed
            }
            Key::Cr | Key::Lf => {
                if let Some(i) = selected(items, self.sel) {
                    let it = &items[i];
                    self.sel = 0;
                    self.back = 0;
                    if !it.submit {
                        self.buf = format!("{}{} ", it.before, it.text);
                        return Edit::Changed;
                    }
                    self.buf.clear();
                    return Edit::Submit(it.text.clone());
                }
                self.back = 0;
                if self.buf.trim().is_empty() {
                    self.buf.clear();
                    return Edit::Changed;
                }
                // only grey items match: Enter runs the command, which says why it is grey
                if let Some(it) = items.iter().find(|i| !i.enabled && !self.buf.contains(' ')) {
                    self.buf.clear();
                    return Edit::Submit(it.text.clone());
                }
                Edit::Submit(std::mem::take(&mut self.buf))
            }
            Key::CtrlC => {
                if self.buf.is_empty() {
                    Edit::Interrupt
                } else {
                    self.buf.clear();
                    self.back = 0;
                    self.sel = 0;
                    Edit::Changed
                }
            }
            Key::CtrlD if self.buf.is_empty() => Edit::Exit,
            _ => Edit::Nothing,
        }
    }
}

// ---------- the loop ----------

enum Ev {
    Bytes(Vec<u8>),
    Line(String),
    InputClosed,
    Delta(Delta),
    StreamEnd(Result<(), StreamError>),
    Research(Event),
    ResearchModel(String, Delta), // a piece of a research's model step, with the step's name
    ResearchEnd(Result<Outcome, String>),
    ToolEnd(Call, String, String), // a tool that ran on its own thread: the call, what the model gets, the line shown
    LearnSay(String),              // @learn: what it is doing now
    LearnEnd(Box<flow::Input>, Result<flow::Draft, String>),
    FactEnd(Box<factflow::Input>, Result<factflow::Run, String>), // a fact learned from a search: its draft, or why none
    LearnKind(Box<KindPending>, Result<Option<(Kind, bool)>, String>), // the model's reading: correction or topic, and if it is sure
    InitSay(String),        // /init: what it is doing now
    InitEnd(Box<InitDone>),
    InitRan(Box<InitPending>, String), // a build or test command /init checked, and its result line
    ProbeEnd(Box<ProbeDone>),          // /init's project lessons: the questions tried and the drafts
    TopicSay(String),                  // a topic being learned: what it is doing now
    TopicAsk(String, bool, Sender<bool>), // a topic's question to the user (with its default); the answer goes back
    TopicEnd(Box<TopicDone>),
    AdviseAreas(Box<AdvisePending>, Result<Vec<String>, String>), // /advisor: the areas the questions expert named
    AdviseQs(Box<AdvisePending>, Result<(), String>), // /advisor: the questions are in the pending
    AdviseSkills(Box<AdvisePending>, Result<(), String>), // /advisor: the skills expert's picks are in the pending
    AdviseText(Box<AdvisePending>, Result<String, String>), // /advisor: the model's rewrite
    ReviewEnd(Result<String, String>), // /code-reviewer: the reviewer's answer on the part just written
    ServerBack(bool),                  // /continue: the server answers again (false: the wait was stopped or ran out)
    CompactEnd(compact_ui::Then, Result<String, String>), // /compact, /auto-compact: the model's summary, and what waits on it
    Web(hub::Input),  // the web page: a line, an option's key, or stop
    WebKeys(Vec<u8>), // a web input as the bytes a terminal would send (taken as Bytes)
}

// @learn running on its own thread
struct Learning {
    cancel: Arc<AtomicBool>,
    started: Instant,
    phase: String, // the last line without its count, so "3/11" redraws in place
}

// @learn text whose kind is not known yet: the model reads it, or the user is asked
struct KindPending {
    text: String,
    both: bool,
    fact: bool, // @learn was the last word: it may be a question to learn from
}

// a tool running on its own thread (search, command)
struct ToolRun {
    call: Call,
    what: String, // "running date", for the line that redraws
    started: Instant,
    cancel: Arc<AtomicBool>,
}

struct Researching {
    question: String,
    cancel: Arc<AtomicBool>,
    status: String, // the line that redraws; empty: nothing on screen yet
    model: ModelLive,
    think: String,  // thinking text not shown yet: it is shown a whole line at a time, above the status
    text: String,   // the same for what the model writes
    named: bool,    // this step's lines already started with the step's name
    tool: Option<Call>, // started by the model's research tool: the report goes back to the model
}

// whole lines out of `buf`; a line longer than `width` is cut at a space so it shows before its end comes
pub fn take_lines(buf: &mut String, width: usize) -> Vec<String> {
    let mut v = Vec::new();
    loop {
        let cut = match buf.find('\n') {
            Some(i) if buf[..i].chars().count() <= width => i + 1,
            _ if buf.chars().count() > width => {
                let end = buf.char_indices().nth(width).map(|(i, _)| i).unwrap_or(buf.len());
                buf[..end].rfind(' ').map(|i| i + 1).unwrap_or(end)
            }
            _ => break,
        };
        let line: String = buf.drain(..cut).collect();
        v.push(line.trim_end().to_string());
    }
    v
}

// The research's status, then what the model is doing, in `width` cells. When it does not fit, the status
// is cut (it says where the research is), so the model's part, which shows it is moving, stays whole.
pub fn status_line(status: &str, model: &str, width: usize) -> String {
    let cut = |t: &str, n: usize| -> String {
        if t.chars().count() <= n {
            t.to_string()
        } else if n == 0 {
            String::new()
        } else {
            t.chars().take(n - 1).collect::<String>() + "…"
        }
    };
    match (status.is_empty(), model.is_empty()) {
        (_, true) => cut(status, width),
        (true, false) => cut(model, width),
        (false, false) => {
            let room = width.saturating_sub(model.chars().count() + 3);
            if room < 12 {
                cut(&format!("{} │ {}", status, model), width)
            } else {
                format!("{} │ {}", cut(status, room), model)
            }
        }
    }
}

// the model's side of a research, for its status line and the totals at the end
#[derive(Debug, Clone, Default)]
pub struct ModelLive {
    pub step: String,                          // the step running now; empty: none
    pub step_at: Option<Instant>,
    pub progress: Option<(u64, u64, u64)>,     // prompt reading: processed, total, cached
    pub think_chunks: u64,                     // in this step
    pub chunks: u64,                           // in this step, thinking included
    pub last: Option<(Option<f64>, Option<f64>)>, // the last step's reading and writing speed
    pub steps: u64,                            // steps finished
    pub read: u64,                             // prompt tokens read, over all steps (cached ones left out)
    pub cached: u64,                           // prompt tokens the server had cached, over all steps
    pub wrote: u64,                            // tokens written, over all steps
}

impl ModelLive {
    pub fn on(&mut self, step: &str, d: &Delta) {
        if self.step != step || self.step_at.is_none() {
            self.step = step.to_string();
            self.step_at = Some(Instant::now());
            self.progress = None;
            self.think_chunks = 0;
            self.chunks = 0;
        }
        match d {
            Delta::Progress { processed, total, cache, .. } => self.progress = Some((*processed, *total, *cache)),
            Delta::Reasoning(_) => {
                self.think_chunks += 1;
                self.chunks += 1;
            }
            Delta::Content(_) | Delta::ToolCall { .. } => self.chunks += 1,
            Delta::CallText(_) | Delta::ResumeId(_) | Delta::Resumed(_) => {}
            Delta::Done { stats, .. } => {
                let secs = self.step_at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
                let wrote = stats.tokens.unwrap_or(self.chunks);
                self.steps += 1;
                self.read += stats.read().unwrap_or(0);
                self.cached += stats.cached.unwrap_or(0);
                self.wrote += wrote;
                let ws = stats.write_per_s.or_else(|| rate(wrote, stats.write_ms? / 1000.0)).or_else(|| rate(wrote, secs).filter(|_| secs >= 0.2)); // too short to time from here
                self.last = Some((stats.read_per_s, ws));
                self.step.clear();
                self.step_at = None;
            }
        }
    }

    // what the model is doing now, for the end of the status line
    pub fn part(&self) -> String {
        let speeds = |(r, w): (Option<f64>, Option<f64>)| {
            let mut v = vec![];
            if let Some(r) = r {
                v.push(format!("read {}", speed(r)));
            }
            if let Some(w) = w {
                v.push(format!("write {}", speed(w)));
            }
            v.join(" · ")
        };
        let secs = match self.step_at {
            Some(t) => t.elapsed().as_secs_f64(),
            None => return self.last.map(speeds).unwrap_or_default(),
        };
        let doing = if self.chunks > self.think_chunks {
            format!("writing ~{} tok", self.chunks - self.think_chunks)
        } else if self.think_chunks > 0 {
            format!("thinking ~{} tok", self.think_chunks)
        } else {
            match self.progress {
                Some((done, total, cache)) if total > cache => {
                    let (d, t) = (done.saturating_sub(cache).min(total - cache), total - cache);
                    format!("reading {}/{} tok", d, t)
                }
                _ => "waiting".into(),
            }
        };
        format!("model {}: {} · {:.0}s", self.step, doing, secs)
    }

    // the line after a research: what the model did over all of it
    pub fn totals(&self) -> String {
        let mut t = format!("model: {} step{} · read {} tok", self.steps, if self.steps == 1 { "" } else { "s" }, self.read);
        if self.cached > 0 {
            t.push_str(&format!(" (+{} cached, {}%)", self.cached, self.cached * 100 / (self.read + self.cached)));
        }
        t.push_str(&format!(" · wrote {} tok", self.wrote));
        if let Some((r, w)) = self.last {
            if let Some(r) = r {
                t.push_str(&format!(" · last read {}", speed(r)));
            }
            if let Some(w) = w {
                t.push_str(&format!(" · last write {}", speed(w)));
            }
        }
        t
    }
}

pub struct Repl {
    ep: Endpoint,
    model: Model,
    build: Option<String>,
    effort: Option<String>,
    show_thinking: bool, // /thinking: the thinking text, or only a line that says it is thinking
    auto_scroll: bool,   // /auto-scroll: off holds the output of an answer or a research
    notes: bool,         // /notes: research writes Notes.md
    sw: Switches,        // /search, /command, /research, /todo: kept in the settings file
    sw_saved: Switches,  // the switches as this run loaded or last saved them: a save writes only what changed since
    told_hold: bool,     // the line that says output is held was shown once
    cols: usize,         // terminal width, read once
    messages: Vec<Json>,
    tty: bool,
    searx: Option<String>,
    idle_minutes: u64,
    chat: Option<PathBuf>,                // the file this chat is saved in; None until it has a question
    pending: Option<session::Pending>,    // the answer being written, as far as it got (saved with the chat every few seconds)
    created: u64,
    chats: Option<Vec<session::Session>>, // saved chats other than this one, read when /resume needs them
    mode: Mode,               // how the model calls tools: native tool calls, or CALL lines in the text
    pick: usize,              // the row picked in an approval list (Yes, No, Always)
    commands_ok: bool,        // "a" at the question: commands run without asking for the rest of this chat
    call_n: usize,            // tool calls in this chat, for their ids
    queue: VecDeque<Call>,    // the calls of the last answer still to run, in order
    turn_calls: usize,        // tool calls for the user's last message
    plan_looks: usize,        // of this request: the calls that only looked around while it was planned
    capped: bool,             // the limit of tool calls for it was hit: no call runs again, the model answers
    went_on: bool,            // the user's message already had its one new turn after the call limit (not in /steps)
    repeats: crate::repeat::Log, // the calls and answers of the user's last request, to catch a repeat
    backs: usize,             // times in a row hurairah went back to before a repeat
    repeat_run: usize,        // repeated calls in a row in this turn (each got its earlier result)
    stuck: bool,              // that run reached repeat::MAX_RUN: seen to once the queue is done (unstick)
    rescues: usize,           // times this turn was asked to go on after such a run
    last_words: bool,         // and then asked for its final answer: no tools are offered
    told_loop: bool,          // the user was told once where loop.md is
    skill_ok: bool,           // this message asked for a skill by name (@experts/skills): designing one is allowed
    skills_yes: Vec<String>,  // skills the user said yes to making (the advisor's review): saved without asking again
    skills_project: Vec<String>, // of those, the ones the skills expert said are saved in this project (the rest: every project)
    index: Vec<crate::init::scan::FileInfo>, // the project's index (/init's map), brought up to date before each request
    init_then: Option<String>, // an automatic /init is running for the project: this message goes once it is done
    at_start: Vec<(String, String)>, // the project's files (path, hash) when this request started: what it changed
    touched: std::collections::HashMap<PathBuf, (usize, usize)>, // /edit-only: per file, its lines when this step first edited it and the lines its edits replaced or took out
    libs: Arc<Mutex<tools::libs::Shelf>>, // the libraries' sources read for what is written (tools::libs)
    miscalled: std::collections::BTreeSet<PathBuf>, // the files whose new text held calls that are surely wrong (tools::libs)
    miscalls_told: std::collections::HashSet<String>, // those a turn was sent back for, in this request
    written: std::collections::HashSet<PathBuf>, // the files this request started with the write tool (append may add to them)
    jobs: Arc<Mutex<tools::jobs::Jobs>>, // commands run with background (servers): stopped when the answer ends
    sum: Summary,             // this request's numbers, for the line at its end
    sum_from: Option<Instant>, // when this request started (None: no request going)
    stopped_request: bool,     // the request ended with Ctrl+C
    tested: bool,              // this request had its testing turn
    run_check: Option<bool>,   // in the testing turn: whether a command ran the program (not only looked at or built it)
    testing: bool,             // the testing turn (or one that goes on after it) is what runs
    result: Option<Option<String>>, // the last result line of the testing turns (todo::result_of)
    result_asked: bool,        // the line was asked for once
    test_steps: u64,           // the steps done when the last testing turn began
    blank: bool,               // the last picture a testing turn took of the work shows nothing (tools::look)
    result_rounds: usize,      // how often the request went on after a test that did not show the work working
    result_before: Option<Vec<(String, String)>>, // the files at the last such result
    unshown: Option<String>,   // the request ends with its work not shown to work: why
    run_asked: bool,           // the testing turn was asked once to run the program it only looked at
    shown: bool, // the request's last test ended with `Result: works`
    look_at: Option<String>, // how the user opens the result, from the plan (tools::look::target)
    play_input: Option<String>, // how the user uses it (keys, clicks), from the plan: the last look tries it
    disk_asked: bool,        // a plan was sent back once for a server the user did not speak of
    open_asked: bool,        // a plan was sent back once for saying nothing of it
    drew: bool,              // a look showed something drawn, in this request
    still_blank: bool,       // a step passed though its picture stayed blank: the steps after are told
    look_errors: Vec<String>, // what the last look that failed a step complained of
    sight: bool,             // the result was opened as the user does since the last change, and it was right
    fault: Option<String>,   // the error the last look at a page showed: it stands until a look shows it right
    last_page: Option<String>, // the page of the project that was opened last (its address)
    waiting: Option<String>, // the message that goes once the look before it is over (look_before)
    before: Option<String>,  // what that look saw, for the first prompt of the request
    report: Option<String>,  // the look that spoke against a test's "works", for the turn that goes on
    look_known: Vec<String>, // the same, of steps passed over: they do not fail the steps after
    by_hand: Option<String>, // only the user's clicks and keys were not shown to work: said at the end of the request
    before_test: Option<std::collections::BTreeSet<String>>, // the project's files when the testing began: what comes after is a test's own unless the work names it
    act_now: bool, // the next answer thinks at low: the one before was stopped for thinking too long
    batch: tools::batch::Batch, // what was read since something was written
    looks: Vec<(String, String)>, // the looks of this turn: what was opened, and the files as they were
    run_told: bool, // a new small program was written: told to run it
    ran_told: bool, // small work ran well once: told that its test is a turn of its own
    unplanned: usize, // lines of code this request wrote with no to-do list (todo::UNPLANNED_LINES at most before a plan)
    sized: bool, // a new plan was sent back once for its size (too many steps, or too much in one)
    text_code_asked: bool,     // an answer that wrote the program as text before any plan was dropped once
    part: Option<Part>,        // /code-reviewer: the part being written (a step, or the message), to review once it is over
    as_text: bool,            // the next request asks for its calls as text: the last answer's calls came without their arguments
    bare_run: usize,          // how many answers in a row were only such calls
    bare_tool: String,        // the tool the last of them called
    native_ok: bool,          // the server read a call of this model on its own: one it left in the text is a slip
    empty_calls: usize,       // command calls with no command for it: the first two are free, then they count
    spy_calls: usize,         // jasosa calls for it (counted apart: fixing an answer takes many)
    spy: Arc<Mutex<learn::spy::Spy>>, // @jasosa's runs and candidates in this chat
    todo: Vec<todo::Item>,    // the model's to-do list for this chat
    todo_new: bool,           // the to-do list was written during this request (so /steps may go through it)
    fact_asked: bool,         // the request ended with @learn: its answer's fact is learned (learn/fact.rs)
    planner_used: bool,       // this request had the planner's instructions (the expert tool gave them)
    planner_named: bool,      // the request named @experts/planner (the model was asked to call it; that is not a call)
    experts_called: Vec<String>, // the experts whose instructions this request had, by name
    plan_asked: bool,         // the turn that asks for the to-do list (the planner was used, no list) has run
    listed: bool,             // a to-do list was written in this request (stays true after its steps and the testing turn)
    fix_known: Vec<(tools::errors::Error, String)>, // build and test errors made fix steps in this request, with the command that gave them
    fix_planning: Option<(String, Vec<tools::errors::Group>)>, // the planner's turn for them is running: the command and the groups
    fix_rounds: usize,        // failures made fix steps in this request (at most errors::MAX_ROUNDS)
    fix_part: Option<Part>,   // /code-reviewer: the part the failure cut short, so the first fix step's review covers what it wrote too
    plan_only: bool,          // /steps: the to-do list was written outside a step: the rest of this turn only plans (no command runs) until the steps start
    drive: Option<Drive>,     // /steps: the step given to the model
    fission: Option<crate::fission::Run>, // /fission: this request's workers (while one runs, the main chat waits in it)
    request_line: Option<String>, // the prompt this request started with, as sent (the advisor's, if it rewrote it)
    pinned: Option<(String, u64)>, // /fission on BadPolyStrata: the worker prefix pinned in this run (its hash, its tokens)
    main_size: Option<u64>,   // /fission on BadPolyStrata: the main chat's size when a worker last gave it back (to see it was not read again)
    prompt_used: u64,         // the last prompt's size in tokens with its answer (the server's count): /auto-compact goes by it
    used_len: usize,          // the chat's length when prompt_used was counted: what came after it is guessed
    compacted_at: Option<usize>, // the chat's length right after the last compaction (not compacted again with nothing new)
    compact_retry: bool,      // the request the server refused as too long was compacted and sent again once
    archive: Vec<Json>,       // the main chat before each compaction (saved with it, drawn by /resume)
    worker_archive: Vec<Json>, // the same for the /fission worker running now (saved in its own file)
    last_req: Option<Json>,   // the request of the last answer, as sent: /learn traces that answer with it
    jasosa: Option<String>,   // BadPolyStrata with note records: the loaded model's id for them
    project: Option<Project>, // the project hurairah runs in: AGENTS.md and notes go into the system message
    project_block: String,    // what this chat's system message got from it; fixed for the chat (cache)
    choice_q: Option<(String, Vec<(String, String)>)>, // the approval list shown last (its question and rows), for the web page's buttons
    web_tx: Option<Sender<Ev>>, // where the web page's input goes into the loop
    web: Option<web_ui::Web>,   // the web page's server, while it runs
    web_quiet: bool,          // the line that runs now is a setting the web page changed: not shown in its chat
    web_plan: Option<web_ui::Plan>, // --web: how to start it when the loop starts
}

// The system message: include/system.txt, then the project block. The block stays the same for the
// whole chat, so the start of every request is the same and the server's cache keeps it.
pub fn system_text(sys: &str, project_block: &str) -> String {
    let (s, b) = (sys.trim(), project_block.trim());
    match (s.is_empty(), b.is_empty()) {
        (_, true) => s.to_string(),
        (true, false) => b.to_string(),
        (false, false) => format!("{}\n\n{}", s, b),
    }
}

// the project part of a saved chat's system message, so /resume keeps what the chat started with
pub fn saved_project_block(system: &str) -> Option<String> {
    let i = if system.starts_with("# Project\nRoot: ") { 0 } else { system.find("\n\n# Project\nRoot: ")? + 2 };
    Some(system[i..].trim().to_string())
}

// rough tokens: about four characters each
fn approx_tokens(text: &str) -> usize {
    (text.chars().count() + 3) / 4
}

// under the banner: "project ~/code/x · AGENTS.md ~900 tokens · notes ~120 tokens", or how to start
pub fn project_line(p: &Project) -> String {
    let mut parts = vec![format!("project {}", p.root.display())];
    match &p.agents {
        Some((name, text)) => parts.push(format!("{} ~{} tokens{}", name, approx_tokens(text), if p.agents_cut { " (cut)" } else { "" })),
        None => parts.push("no AGENTS.md".into()),
    }
    if !p.notes.is_empty() {
        parts.push(format!("notes ~{} tokens", approx_tokens(&p.notes)));
    }
    if !p.has_context() {
        parts.push("/init learns it".into());
    }
    parts.join(" · ")
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

// The longest thinking kept with a reply (characters). /learn needs it to find where the reply went wrong.
pub const MAX_REASONING: usize = 200_000;

// A reply with the thinking that led to it, kept as "reasoning": saved with the chat, never sent back
// (tools::wire drops it). No thinking, or thinking that became the answer, adds nothing.
pub fn with_reasoning(m: Json, think: &str, answer: &str) -> Json {
    let t = think.trim_matches('\n');
    if t.trim().is_empty() || t.trim() == answer.trim() || t.chars().count() > MAX_REASONING {
        return m;
    }
    match m {
        Json::Obj(mut kv) => {
            kv.push(("reasoning".to_string(), Json::str(t)));
            Json::Obj(kv)
        }
        other => other,
    }
}

// With /auto-scroll off, what an answer or a research prints is held here, so a terminal that jumps
// to the bottom on new text (Termux does, whatever the program asks) leaves the view alone. A key
// press shows what is held so far; the end shows the rest. The status line that redraws is kept
// apart: only its last state is shown.
struct Held {
    text: String,
    status: Option<String>,
}

static HOLD: Mutex<Option<Held>> = Mutex::new(None);

fn write_now(s: &str) {
    let mut o = io::stdout().lock();
    let _ = o.write_all(s.as_bytes());
    let _ = o.flush();
}

// what every front end gets: the terminal now, and later anything else that shows the chat
fn out(s: &str) {
    hub::text(s);
    out_term(s);
}

// drawing only a terminal understands (the input band, a choice's rows, the live line), which moves the cursor
// or rewrites rows in place: never for text that is part of the chat
fn out_term(s: &str) {
    if let Ok(mut h) = HOLD.lock() {
        if let Some(h) = h.as_mut() {
            h.text.push_str(s);
            return;
        }
    }
    write_now(s);
}

// a line that redraws in place
fn out_status(s: &str) {
    hub::status(s);
    if let Ok(mut h) = HOLD.lock() {
        if let Some(h) = h.as_mut() {
            h.status = Some(s.to_string());
            return;
        }
    }
    write_now(s);
}

pub fn holding() -> bool {
    HOLD.lock().map(|h| h.is_some()).unwrap_or(false)
}

// (what is held already stays: a look before the message holds its line, then the answer starts)
fn hold_start() {
    if let Ok(mut h) = HOLD.lock() {
        h.get_or_insert_with(|| Held { text: String::new(), status: None });
    }
}

// show what is held; `stop` ends holding
fn hold_flush(stop: bool) {
    let held = match HOLD.lock() {
        Ok(mut h) => {
            let taken = if stop { h.take() } else { h.as_mut().map(|x| Held { text: std::mem::take(&mut x.text), status: x.status.take() }) };
            taken
        }
        Err(_) => None,
    };
    if let Some(x) = held {
        write_now(&x.text);
        if let Some(st) = x.status {
            write_now(&st);
        }
    }
}

// at most n characters, with … when cut
fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
    }
}

// what is on screen for the input line: newlines and tabs shown as one cell each
fn shown(buf: &str) -> String {
    buf.chars().map(|c| match c {
        '\n' => '↵',
        '\t' => '→',
        c => c,
    }).collect()
}

struct Answer {
    content: String,
    calls: Calls,      // the tool calls in this answer, put together from their pieces
    as_text: bool,     // this request alone asked for calls as text (the chat's own mode is native)
    text_calls: bool,  // a call came as text (CALL line, or markup the server left unparsed)
    sent_tools: bool,  // the request had a tools list
    think: String, // all the thinking: the answer when a server sends the whole reply as thinking
    in_reasoning: bool,
    any_output: bool,
    ends_nl: bool, // the last text shown ended with a newline
    started: Instant,
    cancel: Arc<AtomicBool>,
    done: Option<Delta>,
    first_at: Option<Instant>,          // the first thinking or text: the prompt was read by then
    progress: Option<(u64, u64, u64)>,  // prompt reading: processed, total, cached
    think_chunks: u64,                  // thinking pieces streamed, about one token each
    chunks: u64,                        // thinking and text pieces streamed
    hidden_thinking: bool,              // thinking now, with /thinking off
    live: bool,                         // the live line is on screen
    md: crate::render::Md,              // the answer's markdown, drawn a line at a time (not with /raw)
    req: Json,                          // the request, as sent
    view: tools::ArgView,               // the tool call being written, drawn as it comes
    view_at: Option<usize>,             // which call that is (its index)
    held: u64,                          // pieces of a call written as text, held until it is whole
    watch: String,                      // the answer's text and calls as they stream, looked at for a loop
    watched: usize,                     // how much of it was looked at last
    looped: Option<String>,             // the piece it kept writing again (the answer was stopped for it)
    most_thinking: Option<usize>,       // bytes it may think before it writes or calls something
    over_thought: bool,                 // it was stopped for that
    last_at: Instant,                   // the server's last sign (any piece, or prompt progress)
    stalled: Option<u64>,               // the answer was stopped after this many seconds with nothing from the server
    resume_id: Option<String>,          // BadPolyStrata: this request's id in its resume store (strata_resume_id)
    kept_at: Instant,                   // what was written was last saved with the chat (keep_pending)
    echo: Option<Echo>,                 // /continue: the text on screen, which the server sends again first
}

impl Answer {
    // what is written: the text taken in so far, or, while an answer that goes on is still coming back (/continue),
    // the text on screen (more of it may be shown than came back yet)
    fn written(&self) -> (String, String) {
        let longer = |now: &str, shown: &str| if now.trim_start().len() < shown.trim_start().len() { shown.to_string() } else { now.to_string() };
        match &self.echo {
            Some(e) => (longer(&self.think, e.shown().0), longer(&self.content, e.shown().1)),
            None => (self.think.clone(), self.content.clone()),
        }
    }

    // the echo ends with nothing wrong in it (a call comes, or the answer ends): the text on screen stands
    fn end_echo(&mut self) {
        let (t, c) = self.written();
        self.think = t;
        self.content = c;
        self.echo = None;
    }
}

// how often an answer being written is saved with the chat, so it can go on after a stop (hurairah's or the server's)
const KEEP_EVERY: Duration = Duration::from_secs(2);

// The one dim line that redraws under the answer while nothing else shows it moving: the prompt being read,
// or the model thinking with /thinking off. None once text is streaming (the text itself shows it moving).
pub fn live_line(secs: f64, any_output: bool, hidden_thinking: bool, think_chunks: u64, progress: Option<(u64, u64, u64)>) -> Option<String> {
    if hidden_thinking {
        return Some(format!("· thinking · ~{} tokens · {:.1}s", think_chunks, secs));
    }
    if any_output {
        return None;
    }
    Some(match progress {
        Some((done, total, cache)) if total > cache => {
            let (d, t) = (done.saturating_sub(cache), total - cache);
            format!("· reading the prompt {}/{} tokens ({}%) · {:.1}s", d.min(t), t, d.min(t) * 100 / t, secs)
        }
        _ => format!("· waiting for the model · {:.1}s", secs),
    })
}

// the live line while an answer that goes on is read back by the server (/continue): what it reads, if it says
pub fn echo_live_line(secs: f64, progress: Option<(u64, u64, u64)>) -> String {
    match progress {
        Some((done, total, cache)) if total > cache => {
            let (d, t) = (done.saturating_sub(cache), total - cache);
            format!("· going on from where it stopped · reading {}/{} tokens · {:.1}s", d.min(t), t, secs)
        }
        _ => format!("· going on from where it stopped · {:.1}s", secs),
    }
}

// the live line while a tool call written as text is held until it is whole: how much and how fast
pub fn call_live_line(pieces: u64, secs: f64) -> String {
    let rate = rate(pieces, secs).map(|r| format!(" · {}", speed(r))).unwrap_or_default();
    format!("· writing a tool call · ~{} tokens{} · {:.1}s", pieces, rate, secs)
}

// An answer that goes on after the server stopped (/continue) comes with the text already written sent again first:
// the server reads it back into the conversation. Echo holds what is on screen, so the pieces that match it are
// taken in without being drawn again, and only what is new shows. Spaces at the ends aside, since the server trims
// them (or adds a line break where the thinking ends).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Echo {
    think: String,   // the thinking on screen
    content: String, // the text on screen
    got_t: String,   // the thinking sent again so far
    got_c: String,   // the text sent again so far
}

#[derive(Debug, Clone, PartialEq)]
pub enum Take {
    Seen,        // all of the piece is on screen already
    New(String), // the piece goes past what is on screen: this is its new end (the echo is over)
    Differs,     // the server's text is not what is on screen: the answer started again
}

impl Echo {
    pub fn new(think: &str, content: &str) -> Echo {
        Echo { think: think.to_string(), content: content.to_string(), ..Echo::default() }
    }

    // what is on screen: (thinking, text)
    pub fn shown(&self) -> (&str, &str) {
        (&self.think, &self.content)
    }

    // what the server sent again so far: (thinking, text)
    pub fn got(&self) -> (&str, &str) {
        (&self.got_t, &self.got_c)
    }

    // the thinking came back whole (spaces at its ends aside: the server may trim them, or add a line break)
    fn think_done(&self) -> bool {
        self.got_t.trim().len() >= self.think.trim().len()
    }

    pub fn take(&mut self, reasoning: bool, t: &str) -> Take {
        // text before the thinking caught up, or thinking after the text began: another answer
        if (!reasoning && !self.think_done()) || (reasoning && !self.got_c.is_empty()) {
            return Take::Differs;
        }
        let (shown, got) = if reasoning { (self.think.trim(), &mut self.got_t) } else { (self.content.trim(), &mut self.got_c) };
        got.push_str(t);
        let g = got.trim_start();
        if shown.starts_with(g) {
            return Take::Seen;
        }
        // only spaces or line breaks past the screen so far: held as seen (they show with the text that follows)
        if g.starts_with(shown) && g[shown.len()..].trim().is_empty() {
            return Take::Seen;
        }
        // thinking that goes on where the screen already had text: another answer
        if g.starts_with(shown) && !(reasoning && !self.content.trim().is_empty()) {
            return Take::New(g[shown.len()..].to_string());
        }
        Take::Differs
    }
}

// What a whole request took, from the message to the end of its last turn (steps, checks and tests included):
// printed once it is over, as one line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub turns: u64,    // answers the model wrote for it
    pub calls: u64,    // tool calls run
    pub steps: u64,    // /steps turns (steps and the checks asked for)
    pub repeats: u64,  // repeats caught (by hurairah or the server)
    pub read: u64,     // prompt tokens read
    pub cached: u64,   // prompt tokens the server already had
    pub wrote: u64,    // tokens written, thinking included
    pub thinking: u64, // of them, thinking (counted from the stream)
    pub guessed: bool, // some written counts are from the stream, not the server
    pub reviews: u64,  // code reviews asked (/code-reviewer)
    pub found: u64,    // findings the reviews sent back to be fixed
    pub left: u64,     // findings still open after the last round of fixes (in .hurairah/review.md)
}

impl Summary {
    // one answer's numbers
    pub fn add(&mut self, st: &api::Stats, ck: &Clock) {
        self.turns += 1;
        self.read += st.read().unwrap_or(0);
        self.cached += st.cached.unwrap_or(0);
        match st.tokens {
            Some(n) => self.wrote += n,
            None => {
                self.wrote += ck.chunks;
                self.guessed |= ck.chunks > 0;
            }
        }
        self.thinking += ck.think_chunks;
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn duration(secs: f64) -> String {
    let s = secs.round() as u64;
    match s {
        0..=59 => format!("{:.1}s", secs),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

// the line at the end of a request: how long, how many turns and calls, what was read and written
pub fn summary_line(s: &Summary, secs: f64, stopped: bool) -> String {
    let plural = |n: u64, one: &str| format!("{} {}{}", n, one, if n == 1 { "" } else { "s" });
    let mut parts = vec![format!("{} in {}", if stopped { "stopped" } else { "done" }, duration(secs))];
    parts.push(plural(s.turns, "turn"));
    if s.calls > 0 {
        parts.push(plural(s.calls, "tool call"));
    }
    if s.steps > 0 {
        parts.push(plural(s.steps, "step"));
    }
    let mut read = format!("read {} tok", thousands(s.read));
    if s.cached > 0 {
        read.push_str(&format!(" (+{} cached)", thousands(s.cached)));
    }
    parts.push(read);
    let mut wrote = format!("wrote {}{} tok", if s.guessed { "~" } else { "" }, thousands(s.wrote));
    if s.thinking > 0 {
        wrote.push_str(&format!(" (~{} thinking)", thousands(s.thinking)));
    }
    parts.push(wrote);
    if s.repeats > 0 {
        parts.push(format!("{} caught", plural(s.repeats, "repeat")));
    }
    // /code-reviewer: the reviews, what they sent back to be fixed, and what is still open (in review.md)
    if s.reviews > 0 {
        let mut rv = plural(s.reviews, "review");
        if s.found > 0 {
            rv.push_str(&format!(" ({} to fix", plural(s.found, "finding")));
            rv.push_str(&if s.left > 0 { format!(", {} open)", s.left) } else { ")".to_string() });
        } else if s.left > 0 {
            rv.push_str(&format!(" ({} open)", s.left));
        }
        parts.push(rv);
    }
    format!("· {}", parts.join(" · "))
}

// what this side measured while an answer streamed, in seconds from the request
#[derive(Debug, Clone, Default)]
pub struct Clock {
    pub first: Option<f64>,   // to the first thinking or text: queue plus prompt reading
    pub writing: Option<f64>, // from the first piece to the end
    pub total: f64,
    pub chunks: u64,          // pieces streamed, about one token each
    pub think_chunks: u64,
}

fn rate(n: u64, secs: f64) -> Option<f64> {
    if n > 0 && secs > 0.0 {
        Some(n as f64 / secs)
    } else {
        None
    }
}

fn speed(s: f64) -> String {
    if s >= 100.0 {
        format!("{:.0} tok/s", s)
    } else {
        format!("{:.1} tok/s", s)
    }
}

// The line under an answer: reading (prompt) and writing speed with their tokens, then the context.
// The server's numbers come first; what this side measured fills a gap and is marked "~".
pub fn stats_line(st: &api::Stats, ctx: Option<u64>, ck: &Clock, finish: Option<&str>) -> String {
    let mut parts = vec![];
    if let Some(read) = st.read() {
        let rs = st.read_per_s.map(speed).or_else(|| Some(speed(rate(read, st.prompt_ms? / 1000.0)?)))
            .or_else(|| Some(format!("~{}", speed(rate(read, ck.first?)?))));
        let mut p = format!("read {} tok", read);
        if let Some(s) = rs {
            p.push_str(&format!(" at {}", s));
        }
        if let Some(c) = st.cached.filter(|&c| c > 0) {
            p.push_str(&format!(" (+{} cached)", c));
        }
        parts.push(p);
    }
    let (wrote, guessed) = match st.tokens {
        Some(n) => (n, false),
        None => (ck.chunks, true),
    };
    if wrote > 0 {
        let ws = st.write_per_s.map(speed).or_else(|| Some(speed(rate(wrote, st.write_ms? / 1000.0)?)))
            .or_else(|| Some(format!("~{}", speed(rate(wrote, ck.writing?)?))));
        let mut p = format!("wrote {}{} tok", if guessed { "~" } else { "" }, wrote);
        if let Some(s) = ws {
            p.push_str(&format!(" at {}", s));
        }
        if ck.think_chunks > 0 {
            p.push_str(&format!(" (~{} thinking)", ck.think_chunks));
        }
        parts.push(p);
    }
    // how full the context is: this exchange is the start of the next prompt
    if let Some(p) = st.prompt {
        let used = p + st.tokens.unwrap_or(0);
        parts.push(match ctx {
            Some(c) => format!("context {}/{} ({}%)", used, c, used * 100 / c.max(1)),
            None => format!("context {}", used),
        });
    }
    if finish == Some("length") {
        parts.push("cut at the token limit".into());
    }
    parts.push(format!("{:.1}s", ck.total));
    parts.join(" · ")
}

// the same for the web page, as numbers; `line` is the whole of it as text
pub fn stats_json(st: &api::Stats, ctx: Option<u64>, ck: &Clock, finish: Option<&str>, line: &str) -> Json {
    let num = |v: Option<f64>| v.filter(|v| v.is_finite()).map(|v| Json::Num((v * 10.0).round() / 10.0)).unwrap_or(Json::Null);
    let int = |v: Option<u64>| v.map(|v| Json::Num(v as f64)).unwrap_or(Json::Null);
    let read = st.read();
    let read_s = st.read_per_s.or_else(|| rate(read?, st.prompt_ms? / 1000.0)).or_else(|| rate(read?, ck.first?));
    let wrote = st.tokens.unwrap_or(ck.chunks);
    let write_s = st.write_per_s.or_else(|| rate(wrote, st.write_ms? / 1000.0)).or_else(|| rate(wrote, ck.writing?));
    Json::obj(vec![
        ("read", int(read)),
        ("read_s", num(read_s)),
        ("cached", int(st.cached.filter(|c| *c > 0))),
        ("wrote", int(Some(wrote).filter(|w| *w > 0))),
        ("write_s", num(write_s)),
        ("think", int(Some(ck.think_chunks).filter(|t| *t > 0))),
        ("used", int(st.prompt.map(|p| p + st.tokens.unwrap_or(0)))),
        ("ctx", int(ctx)),
        ("secs", num(Some(ck.total))),
        ("cut", Json::Bool(finish == Some("length"))),
        ("line", Json::str(line)),
    ])
}

impl Repl {
    pub fn new(ep: Endpoint, model: Model, build: Option<String>) -> Repl {
        let sw = Switches::load(&settings::file());
        // the level kept from the last run, when this model has it (auto: when it has levels at all)
        let effort = Some(sw.effort.clone()).filter(|e| model.efforts.contains(e) || (e == "auto" && !model.efforts.is_empty()));
        let mut r = Repl {
            ep,
            model,
            build,
            effort,
            show_thinking: sw.thinking,
            auto_scroll: sw.auto_scroll,
            notes: sw.notes,
            sw_saved: sw.clone(),
            sw,
            told_hold: false,
            cols: 80,
            messages: vec![],
            tty: term::is_tty(),
            searx: None,
            idle_minutes: 60,
            chat: None,
            pending: None,
            created: 0,
            chats: None,
            mode: Mode::Native,
            commands_ok: false,
            pick: 0,
            call_n: 0,
            queue: VecDeque::new(),
            turn_calls: 0,
            plan_looks: 0,
            capped: false,
            went_on: false,
            repeats: crate::repeat::Log::default(),
            backs: 0,
            repeat_run: 0,
            stuck: false,
            rescues: 0,
            last_words: false,
            told_loop: false,
            skill_ok: false,
            skills_yes: vec![],
            skills_project: vec![],
            index: vec![],
            init_then: None,
            at_start: vec![],
            written: Default::default(),
            touched: Default::default(),
            miscalled: Default::default(),
            miscalls_told: Default::default(),
            libs: Default::default(),
            jobs: Arc::new(Mutex::new(tools::jobs::Jobs::default())),
            sum: Summary::default(),
            sum_from: None,
            stopped_request: false,
            tested: false,
            run_check: None,
            run_asked: false,
            testing: false,
            result: None,
            result_asked: false,
            test_steps: 0,
            blank: false,
            result_rounds: 0,
            result_before: None,
            unshown: None,
            shown: false,
            look_at: None,
            play_input: None,
            disk_asked: false,
            open_asked: false,
            drew: false,
            still_blank: false,
            sight: false,
            fault: None,
            last_page: None,
            waiting: None,
            before: None,
            report: None,
            look_errors: vec![],
            look_known: vec![],
            by_hand: None,
            before_test: None,
            unplanned: 0,
            ran_told: false,
            run_told: false,
            looks: vec![],
            act_now: false,
            batch: tools::batch::Batch::default(),
            sized: false,
            text_code_asked: false,
            part: None,
            as_text: false,
            bare_run: 0,
            bare_tool: String::new(),
            native_ok: false,
            empty_calls: 0,
            spy_calls: 0,
            spy: Arc::new(Mutex::new(learn::spy::Spy::default())),
            todo: vec![],
            todo_new: false,
            fact_asked: false,
            planner_used: false,
            planner_named: false,
            experts_called: vec![],
            plan_asked: false,
            listed: false,
            fix_known: vec![],
            fix_planning: None,
            fix_rounds: 0,
            fix_part: None,
            plan_only: false,
            fission: None,
            request_line: None,
            pinned: None,
            main_size: None,
            drive: None,
            prompt_used: 0,
            used_len: 0,
            compacted_at: None,
            compact_retry: false,
            archive: Vec::new(),
            worker_archive: Vec::new(),
            last_req: None,
            jasosa: None,
            project: None,
            project_block: String::new(),
            choice_q: None,
            web_tx: None,
            web: None,
            web_quiet: false,
            web_plan: None,
        };
        r.reset();
        r
    }

    // --searx and --time, for /research
    pub fn research_options(mut self, searx: Option<String>, minutes: Option<u64>) -> Repl {
        self.searx = searx;
        self.idle_minutes = minutes.unwrap_or(60).max(1);
        self
    }

    // /props says whether the server takes note records (BadPolyStrata jasosa)
    pub fn jasosa(mut self, model: Option<String>) -> Repl {
        self.sw.jasosa_here = model.is_some();
        self.jasosa = model;
        self
    }

    // the project of the folder hurairah started in (main passes project::here())
    pub fn project(mut self, p: Option<Project>) -> Repl {
        self.project = p;
        self.reset();
        self
    }

    // the chat template from /props picks how the model calls tools
    // --web: the page starts with the chat
    pub fn web(mut self, plan: Option<WebPlan>) -> Repl {
        self.web_plan = plan;
        self
    }

    pub fn tool_template(mut self, template: Option<&str>) -> Repl {
        self.mode = tools::mode_for(template);
        self.native_ok = false;
        self
    }

    // a new chat; the one before stays saved for /resume
    fn reset(&mut self) {
        self.commands_ok = false;
        self.queue.clear();
        self.repeats.clear();
        self.backs = 0;
        self.turn_calls = 0;
        self.capped = false;
        self.went_on = false;
        self.repeat_run = 0;
        self.stuck = false;
        self.rescues = 0;
        self.last_words = false;
        self.as_text = false;
        self.bare_run = 0;
        self.empty_calls = 0;
        self.spy_calls = 0;
        *self.spy.lock().unwrap() = learn::spy::Spy::default();
        self.todo.clear();
        self.todo_new = false;
        self.drive = None;
        self.fission = None;
        self.part = None;
        self.prompt_used = 0;
        self.used_len = 0;
        self.compacted_at = None;
        self.compact_retry = false;
        self.archive.clear();
        self.worker_archive.clear();
        self.last_req = None;
        self.chat = None;
        self.pending = None;
        self.created = now_secs();
        self.chats = None;
        self.messages.clear();
        // read again: /init during the last chat counts from this one
        if let Some(p) = &self.project {
            self.project = Some(project::load(&p.root));
        }
        self.project_block = match &self.project {
            Some(p) if self.sw.project => p.block(),
            _ => String::new(),
        };
        // the index: the map tool, and the tree in the system prompt (set here only, so the prompt stays the same)
        self.refresh_index();
        if !self.index.is_empty() && !self.project_block.is_empty() {
            self.project_block.push_str(&format!("\n## Files (from the index; the map tool gives a file's outline and links)\n{}\n", crate::init::index::tree_block(&self.index)));
        }
        let sys = system_text(SYSTEM, &self.project_block);
        if !sys.is_empty() {
            self.messages.push(msg("system", &sys));
        }
    }

    // ---- saved chats ----

    // after each answer: the whole chat to its file
    // /fission: the worker out now, its chat as it is, in .hurairah/fission (its own file per step and try)
    fn save_worker(&self, status: &str) {
        let Some(run) = self.fission.as_ref() else { return };
        let (Some(cur), true) = (run.current.as_ref(), run.working()) else { return };
        let path = crate::fission::worker_path(self.project_root().as_deref(), cur.i, run.tries_of(&cur.text) + 1);
        // a worker compacted: its file has the whole of its chat, the parts before each compaction first
        let mut all: Vec<Json> = self.worker_archive.iter().filter_map(|p| p.as_arr()).flatten().cloned().collect();
        all.extend(self.messages.iter().cloned());
        if let Err(e) = crate::fission::save_worker(&path, cur.i, cur.total, &cur.text, status, &all) {
            crate::debuglog::log("fission_save", vec![("error", Json::str(&e.to_string()))]);
        }
    }

    fn save(&mut self) {
        // while a /fission worker runs, the chat saved is the main one, not the worker's: the worker's goes to its
        // own file, so a worker that fails or loops can be read later
        self.save_worker("running");
        let messages = match self.fission.as_ref().and_then(|f| f.main.as_ref()) {
            Some((m, _)) => m.clone(),
            None => self.messages.clone(),
        };
        if !session::worth_keeping(&messages) {
            return;
        }
        let file = self.chat.get_or_insert_with(|| session::new_file(&session::root())).clone();
        hub::set_chat(&crate::web::view::id_of(&file));
        // a worker's answer is not the main chat's: it is not kept with it
        let pending = if self.fission.as_ref().and_then(|f| f.main.as_ref()).is_some() { None } else { self.pending.clone() };
        let s = session::Session {
            file,
            title: session::title_of(&messages),
            model: self.model.id.clone(),
            created: self.created,
            updated: now_secs(),
            messages,
            pending,
            archive: self.archive.clone(),
        };
        if let Err(e) = s.save() {
            out(&format!("{}could not save this chat ({}): {}{}\n", self.c(DIM), s.file.display(), e, self.c(RESET)));
        }
        self.chats = None;
    }

    fn chats(&mut self) -> &[session::Session] {
        if self.chats.is_none() {
            let me = self.chat.clone();
            self.chats = Some(session::list(&session::root()).into_iter().filter(|c| Some(&c.file) != me.as_ref()).collect());
        }
        self.chats.as_deref().unwrap_or(&[])
    }

    fn items(&mut self, buf: &str) -> Vec<Item> {
        if buf.starts_with("/resume ") {
            let now = now_secs();
            let chats: Vec<(String, String)> = self.chats().iter().map(|c| (c.title.clone(), session::ago(c.updated, now))).collect();
            if let Some(v) = resume_menu(buf, &chats) {
                return v;
            }
        }
        let mut v = menu_with(buf, &self.model.efforts, self.effort.as_deref(), self.show_thinking, self.auto_scroll);
        for i in v.iter_mut() {
            if i.text == "/notes" {
                i.desc = notes_desc(self.notes);
            } else if (i.text == "/jasosa" || i.text == "@jasosa") && self.jasosa.is_none() {
                // grey: Enter on /jasosa says why
                i.enabled = false;
                i.desc = NO_JASOSA.into();
            } else if let Some(d) = switch_desc(&i.text, &self.sw) {
                i.desc = d;
            } else if i.text == "@learn" {
                if !self.sw.learn {
                    i.enabled = false;
                    i.desc = "off: /learn on turns it on".into();
                }
            } else if i.text.starts_with("@experts/") {
                if !self.sw.experts {
                    i.enabled = false;
                    i.desc = "off: /experts on turns it on".into();
                }
            } else if let Some(name) = i.text.strip_prefix('@') {
                if !tools::is_on(&self.sw, name) {
                    i.enabled = false;
                    i.desc = format!("off: /{} on turns it on", name);
                }
            }
        }
        v
    }

    // POST /slots/0?action=erase: the server's cached conversations go (a server without it: false, said nowhere)
    fn erase_server_cache(&self) -> bool {
        api::erase_cache(&self.ep).is_ok()
    }

    fn resume(&mut self, arg: Option<String>, tx: &Sender<Ev>) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        let now = now_secs();
        let cols = self.cols.max(20);
        let list = self.chats().to_vec();
        let arg = match arg {
            None => {
                if list.is_empty() {
                    out(&format!("{}no saved chats yet ({}){}\n", d, session::root().display(), r));
                    return Step::Idle;
                }
                for (i, c) in list.iter().enumerate() {
                    let n = c.messages.iter().filter(|m| m.get("role").and_then(Json::as_str) != Some("system")).count();
                    let cut_off = if c.pending.is_some() { " · its last answer was cut off" } else { "" };
                    let line = format!("{:>3}. {} · {} messages · {}{}", i + 1, c.title, n, session::ago(c.updated, now), cut_off);
                    out(&format!("{}{}{}\n", d, cut(&line, cols - 1), r));
                }
                out(&format!("{}/resume N opens one; research has its own list: /research list{}\n", d, r));
                return Step::Idle;
            }
            Some(a) => a,
        };
        let c = match arg.parse::<usize>() {
            Ok(n) if n >= 1 && n <= list.len() => list[n - 1].clone(),
            // the web page names a chat by its file, since a number changes as chats are saved
            _ if list.iter().any(|c| crate::web::view::id_of(&c.file) == arg) => list.iter().find(|c| crate::web::view::id_of(&c.file) == arg).cloned().unwrap(),
            _ => {
                out(&format!("{}there is no saved chat {} (/resume lists {}){}\n", d, arg, list.len(), r));
                return Step::Idle;
            }
        };
        // the saved turns under today's system prompt, with the project part the chat started with
        self.reset();
        let saved_sys = c.messages.first().filter(|m| m.get("role").and_then(Json::as_str) == Some("system")).and_then(|m| m.get("content")).and_then(Json::as_str).unwrap_or("");
        let block = saved_project_block(saved_sys).unwrap_or_default();
        if block != self.project_block {
            self.project_block = block;
            let sys = system_text(SYSTEM, &self.project_block);
            self.messages.retain(|m| m.get("role").and_then(Json::as_str) != Some("system"));
            if !sys.is_empty() {
                self.messages.insert(0, msg("system", &sys));
            }
        }
        self.messages.extend(c.messages.iter().filter(|m| m.get("role").and_then(Json::as_str) != Some("system")).cloned());
        self.chat = Some(c.file.clone());
        self.created = c.created;
        self.archive = c.archive.clone();
        // the whole chat drawn again on a clear screen, as if it had never stopped
        if self.tty {
            out_term("\x1b[H\x1b[2J\x1b[3J");
        }
        hub::clear();
        hub::set_chat(&crate::web::view::id_of(&c.file));
        let turns = self.messages.iter().filter(|m| m.get("role").and_then(Json::as_str) == Some("user")).count();
        out(&format!("{}resumed{} {}{} · {} question{} · {}{}\n", b, r, d, c.title, turns, if turns == 1 { "" } else { "s" }, session::ago(c.updated, now), r));
        if !c.model.is_empty() && c.model != self.model.id {
            out(&format!("{}it was with {}; the model now is {}{}\n", d, c.model, self.model.id, r));
        }
        out_term("\n");
        hub::parts(crate::web::view::chat(&c));
        // a compacted chat: the parts before each compaction first, then the chat as it goes on now
        for part in self.archive.iter().filter_map(|p| p.as_arr()) {
            out_term(&replay(part, !self.sw.raw, self.tty, self.show_thinking, cols));
        }
        out_term(&replay(&self.messages, !self.sw.raw, self.tty, self.show_thinking, cols));
        out_term("\n");
        // the chat's last answer was cut off (the server or hurairah stopped while it was written): what it had is
        // shown, and it can go on from there with the request it was sent with
        let Some(p) = c.pending.clone() else { return Step::Idle };
        self.pending = Some(p.clone());
        if !p.think.is_empty() && self.show_thinking {
            out_term(&format!("{}{}{}\n\n", d, p.think.trim_end(), r));
        }
        if !p.content.is_empty() {
            out_term(&format!("{}\n", p.content.trim_end()));
        }
        out_term(&format!("{}· this answer was cut off while it was written{}\n", d, r));
        let cut = Cut { think: p.think, content: p.content, resume_id: p.resume_id, req: p.req, why: String::new(), live: None, as_text: false };
        if !self.sw.cont.on() {
            return self.give_up(Box::new(cut), tx);
        }
        self.ask_continue(Box::new(cut), tx)
    }

    // escape codes only on a terminal; piped output stays plain text
    fn c(&self, code: &'static str) -> &'static str {
        if self.tty {
            code
        } else {
            ""
        }
    }

    pub fn run(&mut self) -> io::Result<()> {
        let (tx, rx) = mpsc::channel();
        let _raw = if self.tty { term::Raw::enter() } else { None };
        if self.tty && _raw.is_none() {
            self.tty = false; // stty missing or refused: fall back to plain lines
        }
        if self.tty {
            self.cols = term::size().1;
        }
        spawn_input(tx.clone(), self.tty);
        // a new session: nothing an earlier one left in the server's cache is reused
        self.erase_server_cache();
        self.banner();
        self.event_loop(tx, rx);
        if self.tty {
            out("\n");
        }
        Ok(())
    }

    fn banner(&self) {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        out(&format!("{}hurairah{} {}· {} · {}{}\n", b, r, d, self.model.id, self.ep.host(), r));
        // what the server told us about the model
        let mut info = vec![];
        if let Some(n) = self.model.ctx {
            info.push(format!("context {} tokens", n));
        }
        if !self.model.efforts.is_empty() {
            info.push(format!("effort: {}", self.model.efforts.join(", ")));
        }
        if self.model.vision {
            info.push("images".into());
        }
        if let Some(bi) = &self.build {
            info.push(bi.clone());
        }
        if !info.is_empty() {
            out(&format!("{}{}{}\n", d, info.join(" · "), r));
        }
        if let Some(p) = &self.project {
            out(&format!("{}{}{}\n", d, project_line(p), r));
        }
        if self.tty {
            out(&format!("{}type / for commands, ctrl+c stops an answer or a research, ctrl+d quits{}\n\n", d, r));
        }
    }

    fn event_loop(&mut self, tx: Sender<Ev>, rx: Receiver<Ev>) {
        self.web_begin(&tx);
        let mut web_queue: VecDeque<hub::Input> = VecDeque::new(); // the web page's input not taken yet (terminal)
        let mut web_sets: VecDeque<String> = VecDeque::new(); // settings changed on the page, for when nothing runs
        let mut web_wait = false; // a web input went in as key bytes and has not been taken yet
        let mut ed = Editor::default();
        if self.tty {
            ed.hist = session::history();
        }
        let mut dec = Decoder::default();
        let mut pending: VecDeque<String> = VecDeque::new(); // piped lines waiting for the answer to end
        let mut input_closed = false;
        let mut busy = Step::Idle; // what is running: an answer, a research, a tool, or a question to the user
        let mut screen = Screen::default();
        if self.tty {
            screen.draw(&ed, &[]);
        }
        loop {
            self.web_sync(&busy);
            // a setting the page changed: run between two requests, so none of it moves under an answer
            if matches!(busy, Step::Idle) {
                if let Some(l) = web_sets.pop_front() {
                    if self.tty {
                        screen.clear_menu(&ed);
                        out_term("\n");
                    }
                    self.web_set(&l, &tx);
                    if self.tty {
                        screen = Screen::default();
                        screen.draw(&ed, &[]);
                    }
                    continue;
                }
            }
            // the web page's input, on a terminal: one at a time, as the keys a person would press
            if self.tty && !web_wait {
                if let Some(bytes) = self.web_next(&busy, &mut web_queue) {
                    web_wait = true;
                    let _ = tx.send(Ev::WebKeys(bytes));
                }
            }
            // piped mode: take the next line once idle
            if matches!(busy, Step::Idle) && !self.tty {
                if pending.is_empty() {
                    if let Some(hub::Input::Line(l)) = web_queue.pop_front() {
                        pending.push_back(l);
                    }
                }
                if let Some(line) = pending.pop_front() {
                    if line.trim().is_empty() {
                        continue; // an empty line is only an answer to an advisor's question (its recommended option)
                    }
                    match self.submit(&line, &tx) {
                        Step::Quit => return,
                        s => busy = s,
                    }
                    continue;
                }
                // with the web page on, the chat goes on after a pipe ends (it waits for the page)
                if input_closed && self.web.is_none() {
                    return;
                }
            }
            // piped mode, a lesson waiting for its answer: the next line is y, e or n (or the edited note)
            let topic_asks = matches!(&busy, Step::Topic(t) if t.ask.is_some());
            if !self.tty && (topic_asks || matches!(busy, Step::Review(_) | Step::EditNote(_) | Step::FactReview(_) | Step::FactEdit(_) | Step::InitReview(_) | Step::InitAsk(_) | Step::InitCheck(_) | Step::ProbeReview(_) | Step::LearnKind(_) | Step::TopicAgain(_) | Step::TopicRemove(_) | Step::AdviseAsk(_) | Step::AdviseReview(_) | Step::ContinueAsk(_) | Step::Confirm(_))) {
                if let Some(line) = pending.pop_front() {
                    // an approval (only asked with no terminal when the web page is there to answer): its first letter
                    if let Step::Confirm(call) = &busy {
                        let c = line.trim().chars().next().map(|c| c.to_ascii_lowercase()).unwrap_or('\r');
                        let k = if c == '\r' { Key::Cr } else { Key::Char(c) };
                        if let Some(s) = self.confirm_key(k, call.clone(), &tx) {
                            busy = s;
                        }
                        continue;
                    }
                    // /continue: y, yes or an empty line go on, n or no end the answer; any other line is not an
                    // answer to it (the answer ends, and the line goes as the next message)
                    if let Step::ContinueAsk(_) = &busy {
                        let word = line.trim().to_lowercase();
                        let ans = match word.as_str() {
                            "" | "y" | "yes" => "y",
                            "n" | "no" => "n",
                            _ => {
                                pending.push_front(line);
                                "n"
                            }
                        };
                        out(&format!("{}\n", if ans == "y" { "yes" } else { "no" }));
                        if let Step::ContinueAsk(c) = std::mem::replace(&mut busy, Step::Idle) {
                            busy = self.continue_line(c, ans, &tx);
                        }
                        continue;
                    }
                    if line.trim().is_empty() && !matches!(busy, Step::AdviseAsk(_) | Step::AdviseReview(_)) {
                        continue;
                    }
                    let b = std::mem::replace(&mut busy, Step::Idle);
                    busy = self.on_line(b, &line, &tx);
                    continue;
                }
                if input_closed && self.web.is_none() {
                    // a topic's question: no, and the run goes on to its end
                    if let Step::Topic(t) = &mut busy {
                        self.topic_answer(t, "n");
                        continue;
                    }
                    // nobody left to answer: nothing is saved (answers already given are kept)
                    match std::mem::replace(&mut busy, Step::Idle) {
                        Step::Review(b) | Step::EditNote(b) => self.learn_discard(&b.0, "no answer came"),
                        Step::FactReview(b) | Step::FactEdit(b) => self.fact_discard(&b.0, "no answer came"),
                        Step::InitAsk(p) => {
                            self.init_answers(*p);
                        }
                        Step::ProbeReview(_) => out("no project lesson saved (no answer came)\n"),
                        // nobody to say yes: the answer ends as it would have, and what comes after it runs
                        Step::ContinueAsk(c) => {
                            out("no\n");
                            busy = self.give_up(c, &tx);
                            continue;
                        }
                        _ => {}
                    }
                    return;
                }
            }
            // a quarter-second tick keeps the live line's clock moving while nothing arrives
            let ev = match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(ev) => ev,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    match &mut busy {
                        Step::Answering(a) => {
                            self.check_stall(a);
                            self.draw_live(a)
                        }
                        Step::Researching(r) if r.model.step_at.is_some() => {
                            let s = r.status.clone();
                            self.research_status(r, &s);
                        }
                        Step::Tool(t) => self.tool_status(t),
                        Step::ContinueWait(w) => self.wait_status(w),
                        _ => {}
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            // the web page's input: on a terminal it waits its turn as key bytes; with none it is a line, as a
            // pipe's (Stop is Ctrl+C either way)
            let ev = match ev {
                Ev::WebKeys(b) => {
                    web_wait = false;
                    Ev::Bytes(b)
                }
                Ev::Web(hub::Input::Set(l)) => {
                    web_sets.push_back(l);
                    continue;
                }
                Ev::Web(i) => {
                    // whether a message is an answer is settled when it comes: one that was sent before the question
                    // showed waits for its turn, and never answers it (its first letter could be a yes)
                    let i = match i {
                        hub::Input::Line(l) if self.web_answers(&busy, &l) => hub::Input::Key(l),
                        i => i,
                    };
                    match i {
                        hub::Input::Set(_) => {}
                        hub::Input::Line(_) => web_queue.push_back(i),
                        // one answer to one question: a second press must not answer the next one
                        hub::Input::Key(_) if !Self::is_question(&busy) || web_wait || matches!(web_queue.front(), Some(hub::Input::Key(_))) => {}
                        hub::Input::Key(l) if !self.tty => pending.push_front(l),
                        hub::Input::Stop if !self.tty => {
                            if !matches!(busy, Step::Idle) {
                                let _ = tx.send(Ev::WebKeys(vec![0x03]));
                            }
                        }
                        // Stop and an option do not wait behind the messages
                        _ => web_queue.push_front(i),
                    }
                    continue;
                }
                e => e,
            };
            // what comes next once an answer, research or tool has ended
            let mut next: Option<Step> = None;
            match ev {
                Ev::Web(_) | Ev::WebKeys(_) => {}
                Ev::Line(l) => pending.push_back(l),
                Ev::InputClosed => {
                    input_closed = true;
                    if self.tty && matches!(busy, Step::Idle) {
                        return;
                    }
                }
                Ev::Bytes(bytes) => {
                    for b in bytes {
                        for k in dec.push(b) {
                            match &mut busy {
                                Step::Answering(a) => {
                                    if k == Key::CtrlC {
                                        a.cancel.store(true, Ordering::Relaxed);
                                    } else if holding() {
                                        hold_flush(false); // a key shows what is held so far
                                    }
                                    continue; // typing during an answer is dropped
                                }
                                Step::Researching(r) => {
                                    if k == Key::CtrlC && !r.cancel.swap(true, Ordering::Relaxed) {
                                        let s = format!("{} · stopping…", r.status);
                                        self.research_status(r, &s);
                                        hold_flush(false); // so "stopping" shows with auto-scroll off too
                                    } else if k != Key::CtrlC && holding() {
                                        hold_flush(false);
                                    }
                                    continue;
                                }
                                Step::Tool(t) => {
                                    if k == Key::CtrlC {
                                        t.cancel.store(true, Ordering::Relaxed);
                                    } else if holding() {
                                        hold_flush(false);
                                    }
                                    continue;
                                }
                                Step::Topic(t) => {
                                    if t.ask.is_some() {
                                        let ans = match k {
                                            Key::Cr | Key::Lf => "",
                                            Key::Char('y') | Key::Char('Y') => "y",
                                            Key::Char('n') | Key::Char('N') => "n",
                                            Key::CtrlC => {
                                                t.l.cancel.store(true, Ordering::Relaxed);
                                                "n"
                                            }
                                            _ => continue,
                                        };
                                        out("\n");
                                        self.topic_answer(t, ans);
                                    } else if k == Key::CtrlC && !t.l.cancel.swap(true, Ordering::Relaxed) {
                                        out(&format!("\r\x1b[2K{}· stopping…{}", DIM, RESET));
                                    }
                                    continue;
                                }
                                Step::Learning(l) | Step::Initing(l) | Step::Probing(l) => {
                                    if k == Key::CtrlC && !l.cancel.swap(true, Ordering::Relaxed) {
                                        out(&format!("\r\x1b[2K{}· stopping…{}", DIM, RESET));
                                    }
                                    continue;
                                }
                                Step::ContinueWait(w) => {
                                    if k == Key::CtrlC && !w.cancel.swap(true, Ordering::Relaxed) {
                                        self.wait_status(w);
                                    }
                                    continue;
                                }
                                _ => {}
                            }
                            if let Step::Review(_) | Step::InitReview(_) | Step::FactReview(_) = &busy {
                                let ans = match k {
                                    Key::Cr | Key::Lf => "",
                                    Key::Char('y') | Key::Char('Y') => "y",
                                    Key::Char('n') | Key::Char('N') | Key::CtrlC => "n",
                                    Key::Char('e') | Key::Char('E') => "e",
                                    Key::Char('p') | Key::Char('P') if matches!(&busy, Step::Review(_)) => "p",
                                    _ => continue,
                                };
                                out("\n");
                                let b = std::mem::replace(&mut busy, Step::Idle);
                                match self.on_line(b, ans, &tx) {
                                    Step::EditNote(b) => {
                                        ed = Editor { buf: b.0.note.clone(), ..ed.fresh() };
                                        screen = Screen::default();
                                        screen.draw(&ed, &[]);
                                        busy = Step::EditNote(b);
                                    }
                                    Step::FactEdit(b) => {
                                        ed = Editor { buf: b.0.ex.fact.clone(), ..ed.fresh() };
                                        screen = Screen::default();
                                        screen.draw(&ed, &[]);
                                        busy = Step::FactEdit(b);
                                    }
                                    Step::InitAsk(p) => {
                                        ed = ed.fresh();
                                        screen = Screen::default();
                                        screen.draw(&ed, &[]);
                                        busy = Step::InitAsk(p);
                                    }
                                    Step::Idle => next = Some(Step::Idle),
                                    s => busy = s,
                                }
                                continue;
                            }
                            if let Step::TopicAgain(_) | Step::TopicRemove(_) = &busy {
                                let again = matches!(busy, Step::TopicAgain(_));
                                let ans = match k {
                                    Key::Cr | Key::Lf => if again { "y" } else { "n" },
                                    Key::Char('y') | Key::Char('Y') => "y",
                                    Key::Char('n') | Key::Char('N') | Key::CtrlC => "n",
                                    _ => continue,
                                };
                                out("\n");
                                let b = std::mem::replace(&mut busy, Step::Idle);
                                match self.on_line(b, ans, &tx) {
                                    Step::Idle => next = Some(Step::Idle),
                                    s => busy = s,
                                }
                                continue;
                            }
                            // /continue: Enter (or y) goes on from where the server stopped, n or Ctrl+C ends the answer
                            if let Step::ContinueAsk(_) = &busy {
                                let ans = match k {
                                    Key::Cr | Key::Lf | Key::Char('y') | Key::Char('Y') => "y",
                                    Key::Char('n') | Key::Char('N') | Key::CtrlC => "n",
                                    _ => continue,
                                };
                                out(&format!("{}\n", if ans == "y" { "yes" } else { "no" }));
                                if let Step::ContinueAsk(c) = std::mem::replace(&mut busy, Step::Idle) {
                                    match self.continue_line(c, ans, &tx) {
                                        Step::Idle => next = Some(Step::Idle),
                                        s => busy = s,
                                    }
                                }
                                continue;
                            }
                            if let Step::LearnKind(_) = &busy {
                                let ans = match k {
                                    Key::Char('c') | Key::Char('C') => "c",
                                    Key::Char('t') | Key::Char('T') => "t",
                                    Key::Char('n') | Key::Char('N') | Key::CtrlC => "n",
                                    _ => continue,
                                };
                                out("\n");
                                let b = std::mem::replace(&mut busy, Step::Idle);
                                match self.on_line(b, ans, &tx) {
                                    Step::Idle => next = Some(Step::Idle),
                                    s => busy = s,
                                }
                                continue;
                            }
                            if let Step::InitCheck(_) = &busy {
                                let k = match self.move_choice(k, &CHECK_CHOICES) {
                                    Some(k) => k,
                                    None => continue,
                                };
                                let ans = match k {
                                    Key::Char('y') | Key::Char('Y') => "y",
                                    Key::Char('a') | Key::Char('A') => "a",
                                    Key::Char('n') | Key::Char('N') => "n",
                                    Key::CtrlC => "stop",
                                    _ => continue,
                                };
                                self.end_choice(&CHECK_CHOICES, match ans { "y" => 0, "a" => 2, _ => 1 });
                                if let Step::InitCheck(p) = std::mem::replace(&mut busy, Step::Idle) {
                                    match self.init_check_line(p, ans, &tx) {
                                        Step::Idle => next = Some(Step::Idle),
                                        s => busy = s,
                                    }
                                }
                                continue;
                            }
                            // the advisor's question (a picker whose last row, "Your answer:", is typed on) or its choice
                            if matches!(&busy, Step::AdviseReview(_) | Step::AdviseAsk(_)) {
                                let b = std::mem::replace(&mut busy, Step::Idle);
                                match self.advise_key(k, b, &tx) {
                                    Step::Idle => next = Some(Step::Idle),
                                    s => {
                                        if matches!(s, Step::Answering(_)) {
                                            self.started();
                                        }
                                        busy = s;
                                    }
                                }
                                continue;
                            }
                            if let Step::Confirm(call) = &busy {
                                let call = call.clone();
                                if let Some(s) = self.confirm_key(k, call, &tx) {
                                    if matches!(s, Step::Idle) {
                                        next = Some(Step::Idle);
                                    }
                                    busy = s;
                                }
                                continue;
                            }
                            let items = self.items(&ed.buf);
                            match ed.key(k, &items) {
                                Edit::Nothing => {}
                                Edit::Changed => {
                                    let items = self.items(&ed.buf);
                                    screen.draw(&ed, &items);
                                }
                                Edit::Interrupt if matches!(busy, Step::AdviseAsk(_)) => {
                                    screen.clear_menu(&ed);
                                    out(&format!("\n{}advisor stopped, nothing sent{}\n\n", DIM, RESET));
                                    ed = ed.fresh();
                                    next = Some(Step::Idle);
                                }
                                Edit::Interrupt if matches!(busy, Step::InitAsk(_)) => {
                                    screen.clear_menu(&ed);
                                    out("\n");
                                    ed = ed.fresh();
                                    if let Step::InitAsk(p) = std::mem::replace(&mut busy, Step::Idle) {
                                        next = Some(self.init_answers(*p));
                                    }
                                }
                                Edit::Interrupt if matches!(busy, Step::ProbeReview(_)) => {
                                    screen.clear_menu(&ed);
                                    out("\n");
                                    ed = ed.fresh();
                                    let b = std::mem::replace(&mut busy, Step::Idle);
                                    next = Some(self.on_line(b, "n", &tx));
                                }
                                Edit::Interrupt if matches!(busy, Step::EditNote(_)) => {
                                    screen.clear_menu(&ed);
                                    out("\n");
                                    ed = ed.fresh();
                                    let b = std::mem::replace(&mut busy, Step::Idle);
                                    busy = self.learn_line(b, "", &tx);
                                }
                                Edit::Interrupt => {
                                    screen.clear_menu(&ed);
                                    out(&format!("\n{}(ctrl+d or /exit quits){}\n", DIM, RESET));
                                    screen = Screen::default();
                                    screen.draw(&ed, &[]);
                                }
                                Edit::Exit => return,
                                Edit::Submit(line) => {
                                    // leave the line on screen as typed, without the menu
                                    let mut tmp = Editor { buf: line.clone(), ..Default::default() };
                                    tmp.sel = 0;
                                    screen.clear_menu(&tmp);
                                    out("\n");
                                    if let Step::EditNote(_) | Step::FactEdit(_) | Step::InitAsk(_) | Step::ProbeReview(_) | Step::AdviseAsk(_) = &busy {
                                        let b = std::mem::replace(&mut busy, Step::Idle);
                                        match self.on_line(b, &line, &tx) {
                                            Step::Idle => next = Some(Step::Idle),
                                            // the next question is a picker: no line to type
                                            Step::AdviseAsk(p) => busy = Step::AdviseAsk(p),
                                            s @ Step::Answering(_) => {
                                                busy = s;
                                                self.started();
                                            }
                                            s @ (Step::InitAsk(_) | Step::ProbeReview(_)) => {
                                                ed = ed.fresh();
                                                screen = Screen::default();
                                                screen.draw(&ed, &[]);
                                                busy = s;
                                            }
                                            s => busy = s,
                                        }
                                        continue;
                                    }
                                    ed.remember(&line);
                                    session::add_history(&line);
                                    match self.submit(&line, &tx) {
                                        Step::Quit => return,
                                        Step::Idle => {
                                            screen = Screen::default();
                                            screen.draw(&ed, &[]);
                                        }
                                        // /resume of a chat whose answer was cut off: a question, nothing held
                                        s @ Step::ContinueAsk(_) => busy = s,
                                        s => {
                                            busy = s;
                                            self.started();
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Ev::Delta(d) => {
                    if let Step::Answering(a) = &mut busy {
                        a.last_at = Instant::now();
                        self.show_delta(a, d);
                        if a.kept_at.elapsed() >= KEEP_EVERY {
                            self.keep_pending(a);
                        }
                    }
                }
                Ev::Research(e) => {
                    if let Step::Researching(r) = &mut busy {
                        match e {
                            Event::Status(s) => self.research_status(r, &s),
                            Event::Log(l) => self.research_log(r, &l),
                            Event::Tool(l) => {
                                let line = format!("{}·{} {}", self.c(DIM), self.c(RESET), l);
                                self.research_log(r, &line)
                            }
                            Event::Todo(l) => {
                                let line = todo_line(&l, self.tty);
                                self.research_log(r, &line)
                            }
                        }
                    }
                }
                Ev::ResearchModel(step, d) => {
                    if let Step::Researching(r) = &mut busy {
                        self.research_model(r, &step, d);
                    }
                }
                Ev::ResearchEnd(res) => {
                    if let Step::Researching(r) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.research_done(r, res, &tx));
                    }
                }
                Ev::StreamEnd(res) => {
                    if let Step::Answering(a) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.finish(a, res, &tx));
                    }
                }
                Ev::ServerBack(up) => {
                    if let Step::ContinueWait(w) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.server_back(w, up, &tx));
                    }
                }
                Ev::LearnSay(say) => {
                    if let Step::Learning(l) = &mut busy {
                        self.learn_say(l, &say);
                    }
                }
                Ev::InitSay(say) => {
                    if let Step::Initing(l) | Step::Probing(l) = &mut busy {
                        self.learn_say(l, &say);
                    }
                }
                Ev::InitEnd(done) => {
                    if let Step::Initing(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.init_done(l, *done, &tx));
                    }
                }
                Ev::InitRan(p, line) => {
                    if let Step::Initing(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.init_ran(l, p, line, &tx));
                    }
                }
                Ev::ProbeEnd(done) => {
                    if let Step::Probing(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.probe_done(l, *done));
                    }
                }
                Ev::TopicSay(say) => {
                    if let Step::Topic(t) = &mut busy {
                        self.learn_say(&mut t.l, &say);
                    }
                }
                Ev::TopicAsk(q, default, reply) => {
                    if let Step::Topic(t) = &mut busy {
                        self.topic_ask(t, &q, default, reply);
                    } else {
                        let _ = reply.send(false);
                    }
                }
                Ev::TopicEnd(td) => {
                    if let Step::Topic(t) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.topic_done(t.l, *td));
                    }
                }
                Ev::LearnKind(p, res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.kind_done(l, *p, res, &tx));
                    }
                }
                Ev::AdviseAreas(p, res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.advise_areas(l, *p, res, &tx));
                    }
                }
                Ev::AdviseQs(p, res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.advise_qs(l, *p, res, &tx));
                    }
                }
                Ev::AdviseSkills(p, res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.advise_skills_done(l, *p, res, &tx));
                    }
                }
                Ev::AdviseText(p, res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.advise_text(l, *p, res, &tx));
                    }
                }
                Ev::CompactEnd(then, res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.compact_done(l, then, res, &tx));
                    }
                }
                Ev::ReviewEnd(res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.review_done(l, res, &tx));
                    }
                }
                Ev::LearnEnd(inp, res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.learn_done(l, *inp, res));
                    }
                }
                Ev::FactEnd(inp, res) => {
                    if let Step::Learning(l) = std::mem::replace(&mut busy, Step::Idle) {
                        next = Some(self.fact_done(l, *inp, res));
                    }
                }
                Ev::ToolEnd(call, text, line) => {
                    if let Step::Tool(t) = std::mem::replace(&mut busy, Step::Idle) {
                        if t.call.id == call.id {
                            next = Some(self.tool_done(&call, &text, &line, &tx));
                        }
                    }
                }
            }
            if let Some(s) = next {
                busy = s;
                if matches!(busy, Step::ProbeReview(_)) && self.tty {
                    ed = ed.fresh();
                    screen = Screen::default();
                    screen.draw(&ed, &[]);
                }
                if matches!(busy, Step::Idle) {
                    hold_flush(true);
                    if self.tty {
                        if input_closed {
                            return;
                        }
                        screen = Screen::default();
                        screen.draw(&ed, &[]);
                    }
                }
            }
        }
    }

    // an answer or a research starts: with /auto-scroll off its output is held from here
    fn started(&mut self) {
        if !self.tty || self.auto_scroll {
            return;
        }
        if !self.told_hold {
            out(&format!("{}auto-scroll is off: this shows at the end, or press any key to see it so far{}\n", DIM, RESET));
            self.told_hold = true;
        }
        hold_start();
    }

    fn submit(&mut self, line: &str, tx: &Sender<Ev>) -> Step {
        if !self.web_quiet {
            hub::user(line);
        }
        if let Some(c) = command(line) {
            return self.run_command(c, tx);
        }
        // a message of the user's own: a new request, so the steps of the last one are not gone through again
        self.todo_new = false;
        self.fact_asked = false;
        self.planner_used = false;
        self.planner_named = false;
        self.plan_looks = 0;
        self.experts_called.clear();
        self.plan_asked = false;
        self.listed = false;
        self.plan_only = false;
        // a project with no index: an empty folder is set up from this request; files are learned first
        // (not for @learn, which is about the chat, not a request for work)
        if learn_ui::learn_mention(line).is_none() {
            if let Some(s) = self.auto_init(line, tx) {
                return s;
            }
        }
        // the index (once /init made one) follows the files: only changed files are read
        {
            let n = self.refresh_index();
            if n > 0 {
                out(&format!("{}· index: {} file{} changed{}\n", self.c(DIM), n, if n == 1 { "" } else { "s" }, self.c(RESET)));
            }
        }
        self.skills_yes.clear();
        self.skills_project.clear();
        self.at_start = self.index.iter().map(|f| (f.path.clone(), f.hash.clone())).collect();
        self.written.clear();
        self.touched.clear();
        self.miscalled.clear();
        self.miscalls_told.clear();
        self.libs.lock().unwrap_or_else(|e| e.into_inner()).told.clear();
        self.fix_known.clear();
        self.fix_planning = None;
        self.fix_rounds = 0;
        self.fix_part = None;
        self.sum = Summary::default();
        self.sum_from = Some(Instant::now());
        self.tested = false;
        self.run_check = None;
        self.run_asked = false;
        self.testing = false;
        self.result = None;
        self.result_asked = false;
        self.test_steps = 0;
        self.blank = false;
        self.result_rounds = 0;
        self.result_before = None;
        self.unshown = None;
        self.shown = false;
        self.look_at = None;
        self.play_input = None;
        self.disk_asked = false;
        self.open_asked = false;
        self.drew = false;
        self.still_blank = false;
        self.sight = false;
        self.fault = None;
        self.last_page = None;
        self.waiting = None;
        self.before = None;
        self.report = None;
        self.look_errors.clear();
        self.look_known.clear();
        self.by_hand = None;
        self.before_test = None;
        self.unplanned = 0;
        self.ran_told = false;
        self.run_told = false;
        self.looks.clear();
        self.act_now = false;
        self.batch = tools::batch::Batch::default();
        self.sized = false;
        self.text_code_asked = false;
        self.drive = None;
        self.fission = None;
        self.request_line = None;
        self.went_on = false;
        self.repeats.clear();
        self.backs = 0;
        if let Some((feedback, both)) = learn_ui::learn_mention(line) {
            return self.learn_start(feedback, both, learn_fact::fact_question(line).is_some(), tx);
        }
        // /code-reviewer: the files as they are now, to review what this request changes (a step of /steps
        // takes its own snapshot when it starts)
        self.part_start(line);
        if let Some(s) = self.look_before(line, tx) {
            return s;
        }
        self.send_first(line, tx)
    }

    // a new request goes: to the advisor, or to the model as it is
    fn send_first(&mut self, line: &str, tx: &Sender<Ev>) -> Step {
        if self.sw.advisor && !line.trim().is_empty() {
            return self.advise_start(line, tx);
        }
        self.submit_now(line, tx)
    }

    // the prompt as it goes to the model (the advisor, if on, has had its say)
    fn submit_now(&mut self, line: &str, tx: &Sender<Ev>) -> Step {
        // @search, @command, @research are hints: the message stays as written, with a note after it
        // @skill/<name> (the advisor's): load the saved ones, make the missing ones first
        let skill_note = if self.sw.skills { crate::skills::mention_note(line, self.project_root().as_deref(), &self.skills_project) } else { None };
        // a named planner is a request to call it, not a call: the plan-first gate stays until its instructions are in
        // (a real run named it, never called it, and wrote the whole program as text)
        if self.sw.experts && crate::experts::mentioned(line).iter().any(|n| n == "planner") {
            self.planner_named = true;
        }
        let mut window_note = None;
        // the first prompt of a request is the user's (or the advisor's rewrite of it): /fission's workers get it
        if self.request_line.is_none() {
            self.request_line = Some(line.to_string());
            tools::look::for_request(line);
            window_note = tools::look::asks_empty(line).then(|| tools::look::EMPTY_NOTE.to_string());
        }
        let notes: Vec<String> = [tools::mention_note(line, &self.sw), skill_note, window_note].into_iter().flatten().collect();
        let text = if notes.is_empty() { line.to_string() } else { format!("{}\n\n{}", line, notes.join("\n")) };
        let mut m = msg("user", &text);
        // the lessons and a matching topic's verified lines go before the message (kept apart from it)
        let blocks: Vec<String> = [self.lessons_for(line), self.topic_for(line), self.before.take()].into_iter().flatten().collect();
        if !blocks.is_empty() {
            if let Json::Obj(kv) = &mut m {
                kv.push(("lessons".to_string(), Json::str(&blocks.join("\n"))));
            }
        }
        self.messages.push(m);
        self.queue.clear();
        self.looks.clear();
        self.turn_calls = 0;
        self.capped = false;
        self.repeat_run = 0;
        self.stuck = false;
        self.rescues = 0;
        self.last_words = false;
        self.as_text = false;
        self.bare_run = 0;
        self.empty_calls = 0;
        self.spy_calls = 0;
        // a step of /steps keeps what the request allowed
        self.skill_ok = (self.drive.is_some() && self.skill_ok)
            || crate::experts::mentioned(line).iter().any(|n| n == "skills")
            || (self.sw.skills && !crate::skills::missing(self.project_root().as_deref(), &crate::skills::mentioned(line)).is_empty());
        self.request(tx)
    }

    fn run_command(&mut self, c: Command, _tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        match c {
            Command::Exit => return Step::Quit,
            // /new and /clear are the same: the screen is cleared and a new chat starts
            Command::New | Command::Clear => {
                if self.tty {
                    out_term("\x1b[H\x1b[2J\x1b[3J");
                }
                hub::clear();
                hub::set_chat("");
                self.reset();
                let cleared = if self.erase_server_cache() { " · the server's prompt cache is cleared" } else { "" };
                out_term(&format!("{}new chat (the last one is in /resume){}{}\n\n", d, cleared, r));
            }
            Command::Resume(arg) => return self.resume(arg, _tx),
            Command::AutoScroll(on) => {
                self.auto_scroll = on.unwrap_or(!self.auto_scroll);
                let what = if self.auto_scroll { "on: new text shows as it comes" } else { "off: answers and research show at the end, or when you press a key" };
                out(&format!("{}auto-scroll {}{}\n", d, what, r));
                self.sw.auto_scroll = self.auto_scroll;
                self.save_switches();
            }
            Command::Notes(on) => {
                self.notes = on.unwrap_or(!self.notes);
                let what = if self.notes { "on: research writes Notes.md, what was found where and what was noticed" } else { "off: research writes no Notes.md" };
                out(&format!("{}notes {}{}\n", d, what, r));
                self.sw.notes = self.notes;
                self.save_switches();
            }
            Command::Thinking(on) => {
                self.show_thinking = on.unwrap_or(!self.show_thinking);
                let what = if self.show_thinking { "shown" } else { "hidden (a line counts it while it runs)" };
                out(&format!("{}thinking {}{}\n", d, what, r));
                self.sw.thinking = self.show_thinking;
                self.save_switches();
            }
            Command::Effort(None) => {
                if self.model.efforts.is_empty() {
                    out(&format!("{}this model does not offer thinking levels{}\n", d, r));
                } else {
                    out(&format!(
                        "{}effort: {} (levels: {}){}\n",
                        d,
                        match (self.effort.as_deref(), self.effort_now()) {
                            (Some("auto"), now) => format!("auto (now: {})", now.as_deref().unwrap_or("server default")),
                            (set, _) => set.unwrap_or("server default").to_string(),
                        },
                        self.model.efforts.join(", "),
                        r
                    ));
                }
            }
            Command::Effort(Some(level)) if level == "auto" && !self.model.efforts.is_empty() => {
                out(&format!("{}effort: auto (the plan's effort: lines set it per step){}\n", d, r));
                self.sw.effort = level.clone();
                self.effort = Some(level);
                self.save_switches();
            }
            Command::Effort(Some(level)) => {
                if self.model.efforts.contains(&level) {
                    out(&format!("{}effort: {}{}\n", d, level, r));
                    self.sw.effort = level.clone();
                    self.effort = Some(level);
                    self.save_switches();
                } else if self.model.efforts.is_empty() {
                    out(&format!("{}this model does not offer thinking levels{}\n", d, r));
                } else {
                    out(&format!("{}unknown level {} (levels: {}){}\n", d, level, self.model.efforts.join(", "), r));
                }
            }
            Command::Search(on) => {
                self.sw.search = on.unwrap_or(!self.sw.search);
                let what = if self.sw.search { "on: the model searches the web when it needs to, or when you write @search" } else { "off" };
                out(&format!("{}web search {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Todo(on) => {
                self.sw.todo = on.unwrap_or(!self.sw.todo);
                let what = if self.sw.todo { "on: the model keeps a to-do list for requests with several steps, and research plans its own" } else { "off: no to-do list in chat, and research follows a fixed plan (search, read, answer)" };
                out(&format!("{}to-do list {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Cmd(m) => {
                self.sw.command = m.unwrap_or(if self.sw.command.on() { CommandMode::Off } else { CommandMode::Ask });
                let what = match self.sw.command {
                    CommandMode::Off => "off",
                    CommandMode::Ask => "on: the model can run shell commands here, and asks you before each one (/command auto runs them without asking)",
                    CommandMode::Auto => "on and automatic: the model runs shell commands here without asking",
                };
                out(&format!("{}running commands {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Continue(m) => {
                if let Some(m) = m {
                    self.sw.cont = m;
                    self.save_switches();
                }
                let what = match self.sw.cont {
                    CommandMode::Off => "off: an answer the server stopped in is only said to have failed",
                    CommandMode::Ask => "ask: when the server stops while answering, you are asked whether to go on from where it stopped",
                    CommandMode::Auto => "auto: when the server stops while answering, the answer goes on from where it stopped once the server is back",
                };
                out(&format!("{}continue {}{}\n", d, what, r));
            }
            Command::Raw(on) => {
                self.sw.raw = on.unwrap_or(!self.sw.raw);
                let what = if self.sw.raw { "on: the answer is shown as the model wrote it" } else { "off: markdown is drawn in colour (code boxes, bold headings, + and - in diffs)" };
                out(&format!("{}raw {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Skills(on) => {
                self.sw.skills = on.unwrap_or(!self.sw.skills);
                let what = if self.sw.skills { "on: the model sees the skill index and may load skills; @experts/skills designs one when asked" } else { "off: no skills; the model is not told they exist" };
                out(&format!("{}skills {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::SkillsList => {
                let v = crate::skills::list(self.project_root().as_deref());
                if v.is_empty() {
                    out(&format!("{}no skills yet. Ask: @experts/skills make a skill for ...{}\n", d, r));
                }
                for k in v {
                    out(&format!("{}{} ({}): {}{}\n", d, k.name, if k.project { "project" } else { "global" }, k.description, r));
                }
            }
            Command::Experts(on) => {
                self.sw.experts = on.unwrap_or(!self.sw.experts);
                let what = if self.sw.experts { "on: the model may use the programmer expert, and @experts/programmer works" } else { "off: no experts; the model is not told they exist" };
                out(&format!("{}experts {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Tests(on) => {
                self.sw.tests = on.unwrap_or(!self.sw.tests);
                let what = if self.sw.tests { "on: a request that changed project files ends with a turn that tests them (needs /command on)" } else { "off: no testing turn at the end of a request" };
                out(&format!("{}tests {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Review(on) => {
                self.sw.review = on.unwrap_or(!self.sw.review);
                let what = if self.sw.review {
                    "on: each part of code written (a step, or an answer that changed files) is read by the code reviewer, and what it finds is fixed (needs /command on)"
                } else {
                    "off: no code review"
                };
                out(&format!("{}code-reviewer {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::EditOnly(on) => {
                self.sw.edit_only = on.unwrap_or(!self.sw.edit_only);
                let what = if self.sw.edit_only {
                    "on: a file that exists and has text is changed with the edit tool; the write tool and commands do not write it again whole"
                } else {
                    "off: files that exist may be written again whole (the write tool and commands)"
                };
                out(&format!("{}edit-only {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Calls(n) => {
                if let Some(n) = n {
                    self.sw.calls = n;
                    self.save_switches();
                }
                out(&format!("{}calls {}: tool calls for one turn; past them the turn ends and the work goes on in a new turn{}\n", d, self.sw.calls, r));
            }
            Command::Compact => return self.compact_now(_tx),
            Command::Web(None) => match &self.web {
                Some(w) => {
                    for l in web_ui::lines(w, self.web_plan.as_ref().map(|p| p.plain).unwrap_or(false)) {
                        out(&format!("{}{}{}\n", d, l, r));
                    }
                }
                None => out(&format!("{}the web page is off (/web on starts it, on port {}){}\n", d, crate::args::WEB_PORT, r)),
            },
            Command::Web(Some(true)) => {
                let plan = self.web_plan.clone().unwrap_or(WebPlan { port: crate::args::WEB_PORT, plain: false, door: crate::web::auth::Door::Pin });
                self.web_plan = Some(plan.clone());
                self.web_on(&plan);
            }
            Command::Web(Some(false)) => self.web_off(),
            Command::AutoCompact(p) => {
                if let Some(p) = p {
                    self.sw.compact = p;
                    self.save_switches();
                }
                out(&format!("{}auto-compact {}{}\n", d, auto_compact_desc(self.sw.compact), r));
            }
            Command::Stall(n) => {
                if let Some(n) = n {
                    self.sw.stall = n;
                    self.save_switches();
                }
                let what = if self.sw.stall == 0 { "off: an answer is never stopped for a silent server".to_string() } else { format!("{} s: an answer the server sends nothing for that long is stopped as failed ({} s before its first sign)", self.sw.stall, self.sw.stall * crate::settings::STALL_FIRST) };
                out(&format!("{}stall {}{}\n", d, what, r));
            }
            Command::Steps(on) => {
                self.sw.steps = on.unwrap_or(!self.sw.steps);
                let what = if self.sw.steps { "on: once the model has a to-do list, each open step goes to it as a turn of its own (Ctrl+C stops)" } else { "off: the model works through its to-do list in one go" };
                out(&format!("{}steps {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Fission(on) => {
                self.sw.fission = on.unwrap_or(!self.sw.fission);
                let what = if !self.sw.fission {
                    "off: the steps of /steps share the chat as before"
                } else if self.sw.steps && self.sw.todo {
                    "on: each step of /steps runs as a worker with messages of its own, and the main chat gets a short report (in .hurairah/Fission.md too)"
                } else {
                    "on, but it works only with /steps on and /todo on"
                };
                out(&format!("{}fission {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Advisor(on) => {
                self.sw.advisor = on.unwrap_or(!self.sw.advisor);
                let what = if self.sw.advisor { "on: after each prompt the model asks questions, then rewrites the prompt with your answers; you pick which is sent" } else { "off" };
                out(&format!("{}advisor {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Jasosa(on) => {
                if self.jasosa.is_none() {
                    out(&format!("{}{}{}\n", d, NO_JASOSA, r));
                    return Step::Idle;
                }
                self.sw.jasosa = on.unwrap_or(!self.sw.jasosa);
                let what = if self.sw.jasosa { "on: write @jasosa with a question and its right answer, and the model tries to fix itself with note records" } else { "off" };
                out(&format!("{}@jasosa {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Approval(on) => {
                self.sw.approval = on.unwrap_or(!self.sw.approval);
                let what = if self.sw.approval {
                    "on: everything that would ask for a yes (commands, /init checks, a topic's test programs) runs without asking; /command off still removes the tool"
                } else {
                    "off: commands ask before each one (per /command)"
                };
                out(&format!("{}auto approval {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Research(ResearchArg::Set(on)) => {
                self.sw.research = on.unwrap_or(!self.sw.research);
                let what = if self.sw.research { "on: the model starts a deep research when a question needs many sources, or when you write @research" } else { "off" };
                out(&format!("{}deep research {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Learn(a) => return self.learn_command(a, _tx),
            Command::Init(a) => return self.init_command(a, _tx),
            Command::Research(ResearchArg::Text(q)) => {
                out(&format!("{}/research only turns research on or off now; to research, write: @research {}{}\n", d, q, r));
            }
            Command::Unknown(name) => {
                out(&format!("{}unknown command {} (type / to see them){}\n", d, name, r));
            }
        }
        Step::Idle
    }

    // ---- @learn and /learn ----

    // Note records are sent with each chat request once one is saved for the loaded model. The engine
    // then answers at temperature 0 (its records need repeatable runs); /learn notes off stops it.
    // Only the records of this chat's lessons are named: every project's general ones and this project's
    // own. Empty: nothing is sent, and the engine answers as it would without them.
    fn note_ids(&self) -> Vec<String> {
        match &self.jasosa {
            Some(j) if self.sw.learn && self.sw.learn_notes => learn::record_ids(&self.lessons_all(), j),
            _ => vec![],
        }
    }

    // what research and topics get from the project: notes.md only (never AGENTS.md)
    fn notes_block(&self) -> String {
        match &self.project {
            Some(p) if self.sw.project => p.notes_block(),
            _ => String::new(),
        }
    }

    // commands ask first: /command is on (not auto) and /approval is off
    pub(super) fn asks(&self) -> bool {
        self.sw.command == CommandMode::Ask && !self.sw.approval
    }

    fn project_root(&self) -> Option<PathBuf> {
        self.project.as_ref().map(|p| p.root.clone())
    }

    // the project's name for the lesson review: its folder's name
    fn project_name(&self) -> Option<String> {
        self.project.as_ref().map(|p| p.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.root.display().to_string()))
    }

    // the lessons this chat may use: the general ones, then this project's (P1...)
    fn lessons_all(&self) -> Vec<learn::Lesson> {
        let mut v = learn::load(&learn::dir());
        if let Some(root) = self.project_root() {
            v.extend(learn::load(&learn::project_dir(&root)).into_iter().filter(|l| learn::is_project_id(&l.id)));
        }
        v
    }

    // the text lessons whose keywords are in the message, said on screen and logged; None: no lesson
    fn lessons_for(&self, line: &str) -> Option<String> {
        if !self.sw.learn || !self.sw.learn_text {
            return None;
        }
        let lessons = self.lessons_all();
        let picked = learn::pick(&lessons, line);
        if picked.is_empty() {
            return None;
        }
        let root = self.project_root();
        for (l, words) in &picked {
            out(&format!("{}· Lesson {} used ({}){}\n", self.c(DIM), l.id, words.join(", "), self.c(RESET)));
            learn::log(&learn::dir_of(&l.id, root.as_deref()), "used", vec![("id", Json::str(&l.id)), ("layer", Json::str("text")), ("keywords", Json::str(&words.join(",")))]);
        }
        Some(learn::text_block(&picked))
    }

    // an answer: an assistant message with text and no tool calls
    fn is_answer(&self, i: usize) -> bool {
        let m = &self.messages[i];
        m.get("role").and_then(|v| v.as_str()) == Some("assistant")
            && m.get("tool_calls").is_none()
            && m.get("content").and_then(|v| v.as_str()).map(|s| !s.trim().is_empty() && s.trim() != "(stopped)").unwrap_or(false)
    }

    fn last_answer(&self) -> Option<usize> {
        (0..self.messages.len()).rev().find(|&i| self.is_answer(i))
    }

    // the answer at `idx` as a lesson target: its question and thinking, and the request it answered (as
    // sent when it is the last thing in the chat, else rebuilt from the chat before it)
    fn target_at(&self, idx: usize, note: &str, defs: &Json) -> flow::Target {
        let text = |m: &Json, k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let question = self.messages[..idx].iter().rev().find(|m| m.get("role").and_then(|v| v.as_str()) == Some("user")).map(|m| text(m, "content")).unwrap_or_default();
        let req = match (&self.last_req, idx + 1 == self.messages.len()) {
            (Some(q), true) => q.clone(),
            _ => {
                let messages = tools::wire(&self.messages[..idx], note, self.mode, false);
                api::chat_request_tools(&self.model.id, &messages, self.effort_now().as_deref(), Some(defs))
            }
        };
        flow::Target { question, thinking: text(&self.messages[idx], "reasoning"), answer: text(&self.messages[idx], "content"), req }
    }

    // The thinking level for the next request. Auto: the latest `effort:` line in this turn's answers (the
    // planner writes one under each step: "effort: low"), if it is a level the model has; else the server's.
    fn effort_now(&self) -> Option<String> {
        // a step's turn (a /fission worker's too): the user's level, else the step's own, else medium
        if let Some(dr) = self.drive.as_ref() {
            let step = self.todo.iter().find(|i| i.text == dr.text).map(|i| i.effort.clone()).unwrap_or_default();
            return todo::step_effort(self.effort.as_deref(), &step, &self.model.efforts);
        }
        if self.batch.on() && !self.planning() && !self.testing && matches!(self.effort.as_deref(), Some("medium") | Some("high") | Some("xhigh") | Some("max")) && self.model.efforts.iter().any(|e| e == "low") {
            return Some("low".to_string());
        }
        if self.small_work() && (self.testing || self.new_work() || self.part.as_ref().map(|p| p.round > 0).unwrap_or(false)) {
            if let Some(l) = todo::small_effort(self.effort.as_deref(), &self.model.efforts) {
                return Some(l);
            }
        }
        if self.effort.as_deref() != Some("auto") {
            return self.effort.clone();
        }
        let start = self.messages.iter().rposition(|m| m.get("role").and_then(Json::as_str) == Some("user")).unwrap_or(0);
        for m in self.messages[start..].iter().rev() {
            if m.get("role").and_then(Json::as_str) != Some("assistant") {
                continue;
            }
            let text = m.get("content").and_then(Json::as_str).unwrap_or("");
            if let Some(level) = effort_line(text) {
                return self.model.efforts.iter().any(|e| *e == level).then_some(level);
            }
        }
        None
    }

    fn judge_effort(&self) -> Option<String> {
        if self.model.efforts.iter().any(|e| e == "none") {
            Some("none".to_string())
        } else {
            None
        }
    }

    // @learn: a correction, a topic, or (@learn last) a question to learn from (learn_kind: +fix/+topic/+fact,
    // no answer yet, else the model reads it)
    fn learn_start(&mut self, feedback: String, both: bool, fact: bool, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        if !self.sw.learn {
            out(&format!("{}@learn is off: /learn on turns it on{}\n", d, r));
            return Step::Idle;
        }
        let (text, flag) = learn_kind::flag(&feedback);
        if text.trim().is_empty() {
            out(&format!("{}write what was wrong after @learn, e.g. @learn you should have asked my GTK version first; or a topic to learn, e.g. @learn +topic GTK 4 drawing{}\n", d, r));
            return Step::Idle;
        }
        if let Some(k) = flag {
            let why = match k {
                Kind::Fix => "+fix",
                Kind::Topic => "+topic",
                Kind::Fact => "+fact",
            };
            return self.learn_as(k, text, both, why, tx);
        }
        let idx = match self.last_answer() {
            Some(i) => i,
            None if fact => return self.learn_as(Kind::Fact, text, both, "@learn at the end, no answer in this chat yet", tx),
            None => return self.learn_as(Kind::Topic, text, both, "no answer in this chat yet", tx),
        };
        let content = |m: &Json, k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let answer = content(&self.messages[idx], "content");
        let question = self.messages[..idx].iter().rev().find(|m| m.get("role").and_then(|v| v.as_str()) == Some("user")).map(|m| content(m, "content")).unwrap_or_default();
        let req = api::chat_request(&self.model.id, &learn_kind::request_with(&question, &answer, &text, fact), self.judge_effort().as_deref());
        let cancel = Arc::new(AtomicBool::new(false));
        let (ep, c2, tx) = (self.ep.clone(), cancel.clone(), tx.clone());
        let p = KindPending { text, both, fact };
        thread::spawn(move || {
            let res = learn::server::ask(&ep, &req, None, c2).map(|v| learn_kind::parse(if v.content.trim().is_empty() { &v.reasoning } else { &v.content }));
            let _ = tx.send(Ev::LearnKind(Box::new(p), res));
        });
        Step::Learning(Learning { cancel, started: Instant::now(), phase: String::new() })
    }

    // the model's reading: sure, it starts; else (or when it could not tell) the user picks
    fn kind_done(&mut self, l: Learning, p: KindPending, res: Result<Option<(Kind, bool)>, String>, tx: &Sender<Ev>) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        if self.tty && !l.phase.is_empty() {
            out("\n");
        }
        match res {
            Err(e) if e == "stopped" || l.cancel.load(Ordering::Relaxed) => {
                out(&format!("{}@learn stopped{}\n\n", d, r));
                Step::Idle
            }
            Ok(Some((k, true))) if k != Kind::Fact || p.fact => self.learn_as(k, p.text, p.both, "the model read it so", tx),
            _ => {
                out(&format!("{}{}{} ", b, if p.fact { learn_kind::ASK3 } else { learn_kind::ASK }, r));
                if !self.tty {
                    out("\n");
                }
                Step::LearnKind(Box::new(p))
            }
        }
    }

    fn kind_line(&mut self, p: KindPending, line: &str, tx: &Sender<Ev>) -> Step {
        match learn_kind::key(line) {
            Some(k) if k != Kind::Fact || p.fact => self.learn_as(k, p.text, p.both, "you said", tx),
            _ => {
                out(&format!("{}nothing started{}\n\n", self.c(DIM), self.c(RESET)));
                Step::Idle
            }
        }
    }

    // a dim line says which, then the correction becomes a lesson draft, or the topic is learned
    fn learn_as(&mut self, k: Kind, text: String, both: bool, why: &str, tx: &Sender<Ev>) -> Step {
        out(&format!("{}· {} ({}){}\n", self.c(DIM), k.name(), why, self.c(RESET)));
        match k {
            Kind::Fix => self.learn_fix(text, both, tx),
            Kind::Topic => self.topic_start(text, tx),
            Kind::Fact => self.fact_ask(text, tx),
        }
    }

    // @learn as a correction: the last answer, the correction, and a thread that writes the note and checks it
    fn learn_fix(&mut self, feedback: String, both: bool, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        if self.last_answer().is_none() {
            out(&format!("{}no answer in this chat to learn from yet{}\n", d, r));
            return Step::Idle;
        }
        // The lesson is asked inside the whole chat (the next request's start, so the cache holds). Any
        // reply may be the one it is about: the one the model's quote is in gets checked.
        let note = self.system_text(self.mode);
        let full = self.cut_old();
        let defs = if self.mode == Mode::Native { tools::defs(&self.sw) } else { Json::Arr(vec![]) };
        let chat = api::chat_request_tools(&self.model.id, &tools::wire(&self.messages, &note, self.mode, full), self.effort_now().as_deref(), Some(&defs));
        let idxs: Vec<usize> = (0..self.messages.len()).filter(|&i| self.is_answer(i)).collect();
        let targets: Vec<flow::Target> = idxs.iter().map(|&i| self.target_at(i, &note, &defs)).collect();
        let last = targets.last().cloned().unwrap_or_else(|| flow::Target { question: String::new(), thinking: String::new(), answer: String::new(), req: Json::Null });
        let judge_effort = self.judge_effort();
        let cancel = Arc::new(AtomicBool::new(false));
        let inp = flow::Input {
            ep: self.ep.clone(),
            model: self.model.id.clone(),
            judge_effort,
            effort: self.effort_now(),
            req: last.req,
            question: last.question,
            thinking: last.thinking,
            answer: last.answer,
            feedback: feedback.chars().take(learn::MAX_FEEDBACK).collect(),
            both,
            jasosa: self.jasosa.clone(),
            notes_on: self.sw.learn_notes,
            text_on: self.sw.learn_text,
            saved: self.lessons_all(),
            note: None,
            project: self.project_name(),
            scope: None,
            chat: Some(chat),
            targets,
            target: None,
            cancel: cancel.clone(),
        };
        self.learn_spawn(inp, tx)
    }

    fn learn_spawn(&self, inp: flow::Input, tx: &Sender<Ev>) -> Step {
        let cancel = inp.cancel.clone();
        let tx = tx.clone();
        thread::spawn(move || {
            let t2 = tx.clone();
            let i2 = inp.clone();
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                flow::run(&i2, |s| {
                    let _ = t2.send(Ev::LearnSay(s.to_string()));
                })
            }))
            .unwrap_or_else(|_| Err("the lesson check crashed".into()));
            let _ = tx.send(Ev::LearnEnd(Box::new(inp), res));
        });
        Step::Learning(Learning { cancel, started: Instant::now(), phase: String::new() })
    }

    // a phase line: on a terminal "3/11" redraws in place; on a pipe each new phase gets one line
    fn learn_say(&self, l: &mut Learning, say: &str) {
        let (d, r) = (self.c(DIM), self.c(RESET));
        let phase = match say.rsplit_once(' ') {
            Some((head, n)) if n.contains('/') && n.split('/').all(|p| p.parse::<u64>().is_ok()) => head.to_string(),
            _ => say.to_string(),
        };
        let new = phase != l.phase;
        if self.tty {
            if new && !l.phase.is_empty() {
                out("\n");
            }
            out(&format!("\r\x1b[2K{}· {} · {}s{}", d, say, l.started.elapsed().as_secs(), r));
        } else if new {
            out(&format!("· {}\n", say));
        }
        l.phase = phase;
    }

    fn learn_done(&mut self, l: Learning, inp: flow::Input, res: Result<flow::Draft, String>) -> Step {
        let (d, b, red, r) = (self.c(DIM), self.c(BOLD), self.c(RED), self.c(RESET));
        if self.tty && !l.phase.is_empty() {
            out("\n");
        }
        let draft = match res {
            Ok(dr) => dr,
            Err(e) => {
                if e == "stopped" {
                    out(&format!("{}@learn stopped, nothing saved{}\n\n", d, r));
                } else {
                    out(&format!("{}@learn: {}{}\n\n", red, e, r));
                }
                learn::log(&learn::dir(), "failed", vec![("error", Json::str(&e))]);
                return Step::Idle;
            }
        };
        // what is saved and checked again is about the reply the lesson came from
        let mut inp = inp;
        if let Some(t) = inp.targets.get(draft.target) {
            inp.question = t.question.clone();
            inp.thinking = t.thinking.clone();
            inp.answer = t.answer.clone();
            inp.req = t.req.clone();
        }
        for (i, line) in learn_ui::review_lines(&draft).iter().enumerate() {
            if i == 0 {
                out(&format!("{}{}{}\n", b, line, r));
            } else {
                out(&format!("{}\n", line));
            }
        }
        match learn_ui::save_question(&draft) {
            None => {
                self.learn_discard(&draft, "no check passed");
                out("\n");
                Step::Idle
            }
            Some((q, _)) => {
                out(&format!("{}{}{} ", b, q, r));
                if !self.tty {
                    out("\n");
                }
                Step::Review(Box::new((draft, inp)))
            }
        }
    }

    // a typed line while a lesson or /init waits for one
    fn on_line(&mut self, s: Step, line: &str, tx: &Sender<Ev>) -> Step {
        match s {
            // a command while /init asks its questions: the questions end there and the command runs
            Step::InitAsk(p) if line.trim_start().starts_with('/') => {
                self.init_answers(*p);
                self.submit(line, tx)
            }
            Step::InitCheck(p) => self.init_check_line(p, line, tx),
            Step::ProbeReview(d) => self.probe_line(d, line),
            Step::LearnKind(p) => self.kind_line(*p, line, tx),
            s @ (Step::AdviseAsk(_) | Step::AdviseReview(_)) => self.advise_line(s, line, tx),
            Step::TopicAgain(t) => self.topic_again_line(*t, line, tx),
            Step::TopicRemove(t) => self.topic_remove_line(*t, line),
            Step::Topic(mut t) => {
                self.topic_answer(&mut t, line);
                Step::Topic(t)
            }
            Step::InitReview(_) | Step::InitAsk(_) => self.init_line(s, line, tx),
            s @ (Step::FactReview(_) | Step::FactEdit(_)) => self.fact_line(s, line, tx),
            other => self.learn_line(other, line, tx),
        }
    }

    // ---- facts (learn/fact.rs, learn/factflow.rs) ----

    // @learn at the end of a question: it is asked as any question, and its answer's fact is learned after
    fn fact_ask(&mut self, question: String, tx: &Sender<Ev>) -> Step {
        self.fact_asked = true;
        self.part_start(&question);
        self.submit_now(&question, tx)
    }

    // After an answer: with /learn and /learn facts on, a turn that searched (or a question that ended with
    // @learn) goes through factflow on its own thread. Not for a request that ran steps: that is work, not a
    // question.
    fn fact_after(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        let asked = std::mem::take(&mut self.fact_asked);
        if !self.sw.learn || !self.sw.learn_facts || self.drive.is_some() || self.fission.is_some() {
            return None;
        }
        let turn = learn_fact::last_turn(&self.messages);
        if turn.is_empty() || (!asked && !learn_fact::used_search(turn)) {
            return None;
        }
        let text = |m: &Json| m.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let question = text(&turn[0]);
        let answer = turn.iter().rev().find(|m| m.get("role").and_then(|v| v.as_str()) == Some("assistant")).map(text).unwrap_or_default();
        if question.trim().is_empty() || answer.trim().is_empty() {
            return None;
        }
        let results = learn_fact::search_results(turn);
        out(&format!("{}· learning the fact this answer found (/learn facts off stops this){}\n", self.c(DIM), self.c(RESET)));
        let defs = if self.mode == Mode::Native { tools::defs(&self.sw) } else { Json::Arr(vec![]) };
        let inp = factflow::Input {
            ep: self.ep.clone(),
            model: self.model.id.clone(),
            judge_effort: self.judge_effort(),
            effort: self.effort_now(),
            system: self.messages.first().filter(|m| m.get("role").and_then(|v| v.as_str()) == Some("system")).map(text).unwrap_or_default(),
            tools: defs,
            question: question.chars().take(learn::MAX_PROMPT).collect(),
            answer,
            results,
            asked,
            jasosa: self.jasosa.clone(),
            notes_on: self.sw.learn_notes,
            text_on: self.sw.learn_text,
            saved: self.lessons_all(),
            again: None,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        Some(self.fact_spawn(inp, tx))
    }

    fn fact_spawn(&mut self, inp: factflow::Input, tx: &Sender<Ev>) -> Step {
        let cancel = inp.cancel.clone();
        let tx = tx.clone();
        thread::spawn(move || {
            let t2 = tx.clone();
            let res = factflow::run(&inp, |s| {
                let _ = t2.send(Ev::LearnSay(s.to_string()));
            });
            let _ = tx.send(Ev::FactEnd(Box::new(inp), res));
        });
        Step::Learning(Learning { cancel, started: Instant::now(), phase: String::new() })
    }

    fn fact_done(&mut self, l: Learning, inp: factflow::Input, res: Result<factflow::Run, String>) -> Step {
        let (d, b, red, r) = (self.c(DIM), self.c(BOLD), self.c(RED), self.c(RESET));
        if self.tty && !l.phase.is_empty() {
            out("\n");
        }
        let draft = match res {
            Err(e) if e == "stopped" => {
                out(&format!("{}fact learning stopped, nothing saved{}\n\n", d, r));
                return Step::Idle;
            }
            Err(e) => {
                out(&format!("{}learning the fact: {}{}\n\n", red, e, r));
                learn::log(&learn::dir(), "failed", vec![("error", Json::str(&e)), ("kind", Json::str("fact"))]);
                return Step::Idle;
            }
            Ok(factflow::Run::Nothing(why)) => {
                out(&format!("{}· no fact to learn: {}{}\n\n", d, why, r));
                return Step::Idle;
            }
            Ok(factflow::Run::Knew(_)) => {
                out(&format!("{}· asked again with no tools, the model already said it: nothing to learn{}\n\n", d, r));
                return Step::Idle;
            }
            Ok(factflow::Run::Draft(dr)) => *dr,
        };
        for (i, line) in learn_ui::fact_review_lines(&draft).iter().enumerate() {
            if i == 0 {
                out(&format!("{}{}{}\n", b, line, r));
            } else {
                out(&format!("{}\n", line));
            }
        }
        match learn_ui::fact_save_question(&draft) {
            None => {
                self.fact_discard(&draft, "no check passed");
                out("\n");
                Step::Idle
            }
            Some((q, _)) => {
                out(&format!("{}{}{} ", b, q, r));
                if !self.tty {
                    out("\n");
                }
                Step::FactReview(Box::new((draft, inp)))
            }
        }
    }

    fn fact_discard(&self, d: &factflow::Draft, why: &str) {
        out(&format!("{}nothing saved ({}){}\n", self.c(DIM), why, self.c(RESET)));
        learn::log(&learn::dir(), "declined", vec![("note", Json::str(&d.ex.fact)), ("why", Json::str(why)), ("kind", Json::str("fact"))]);
    }

    fn fact_ask_again(&self, d: &factflow::Draft) {
        if let Some((q, _)) = learn_ui::fact_save_question(d) {
            out(&format!("{}{}{} ", self.c(BOLD), q, self.c(RESET)));
            if !self.tty {
                out("\n");
            }
        }
    }

    // an answer to the fact's review (y, n, e, or Enter for the default), or the edited fact
    fn fact_line(&mut self, s: Step, line: &str, tx: &Sender<Ev>) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        match s {
            Step::FactReview(bx) => {
                let yes = learn_ui::fact_save_question(&bx.0).map(|(_, y)| y).unwrap_or(false);
                match line.trim().to_lowercase().as_str() {
                    "y" | "yes" => self.fact_save(&bx.0, &bx.1),
                    "" if yes => self.fact_save(&bx.0, &bx.1),
                    "" | "n" | "no" => {
                        self.fact_discard(&bx.0, "you said no");
                        out("\n");
                        Step::Idle
                    }
                    "e" | "edit" => {
                        out(&format!("{}type the fact in one plain English sentence and press Enter (an empty line goes back){}\n", d, r));
                        Step::FactEdit(bx)
                    }
                    _ => {
                        self.fact_ask_again(&bx.0);
                        Step::FactReview(bx)
                    }
                }
            }
            Step::FactEdit(bx) => {
                let fact = line.trim();
                if fact.is_empty() {
                    self.fact_ask_again(&bx.0);
                    return Step::FactReview(bx);
                }
                let (mut draft, mut inp) = *bx;
                match learn::clean_note(fact) {
                    Ok(f) => draft.ex.fact = f,
                    Err(e) => {
                        out(&format!("{}{}{}\n", red, e, r));
                        self.fact_ask_again(&draft);
                        return Step::FactReview(Box::new((draft, inp)));
                    }
                }
                inp.again = Some(draft);
                inp.cancel = Arc::new(AtomicBool::new(false));
                out(&format!("{}checking the new fact{}\n", d, r));
                self.fact_spawn(inp, tx)
            }
            other => other,
        }
    }

    fn fact_save(&mut self, draft: &factflow::Draft, inp: &factflow::Input) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        match factflow::keep(&inp.ep, draft, &inp.question, &inp.model) {
            Ok(k) => {
                if let Some(w) = &k.warning {
                    out(&format!("{}{}{}\n", red, w, r));
                }
                out(&format!("{}Saved {} ({}): {}{}\n", d, k.id, k.layers, draft.ex.fact, r));
            }
            Err(e) => out(&format!("{}{}{}\n", red, e, r)),
        }
        out("\n");
        Step::Idle
    }

    fn learn_discard(&self, d: &flow::Draft, why: &str) {
        out(&format!("{}nothing saved ({}){}\n", self.c(DIM), why, self.c(RESET)));
        learn::log(&learn::dir(), "declined", vec![("note", Json::str(&d.note)), ("why", Json::str(why))]);
    }

    // an answer to the review (y, n, e, or Enter for the default), or the edited note
    fn learn_line(&mut self, s: Step, line: &str, tx: &Sender<Ev>) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        match s {
            Step::Review(bx) => {
                let yes = learn_ui::save_question(&bx.0).map(|(_, y)| y).unwrap_or(false);
                match line.trim().to_lowercase().as_str() {
                    "" if yes => self.learn_save(&bx.0, &bx.1),
                    "y" | "yes" => self.learn_save(&bx.0, &bx.1),
                    "" | "n" | "no" => {
                        self.learn_discard(&bx.0, "you said no");
                        out("\n");
                        Step::Idle
                    }
                    "e" | "edit" => {
                        out(&format!("{}type the new note and press Enter (an empty line goes back){}\n", d, r));
                        Step::EditNote(bx)
                    }
                    "p" if bx.0.project.is_some() => {
                        let mut bx = bx;
                        bx.0.scope_project = !bx.0.scope_project;
                        bx.1.scope = Some(bx.0.scope_project);
                        let what = if bx.0.scope_project { format!("this project only ({})", bx.0.project.clone().unwrap_or_default()) } else { "every project".to_string() };
                        out(&format!("{}kept for: {}{}\n", d, what, r));
                        if let Some((q, _)) = learn_ui::save_question(&bx.0) {
                            out(&format!("{}{}{} ", b, q, r));
                            if !self.tty {
                                out("\n");
                            }
                        }
                        Step::Review(bx)
                    }
                    _ => {
                        if let Some((q, _)) = learn_ui::save_question(&bx.0) {
                            out(&format!("{}{}{} ", b, q, r));
                            if !self.tty {
                                out("\n");
                            }
                        }
                        Step::Review(bx)
                    }
                }
            }
            Step::EditNote(bx) => {
                let note = line.trim();
                if note.is_empty() {
                    if let Some((q, _)) = learn_ui::save_question(&bx.0) {
                        out(&format!("{}{}{} ", b, q, r));
                        if !self.tty {
                            out("\n");
                        }
                    }
                    return Step::Review(bx);
                }
                let (draft, mut inp) = *bx;
                inp.note = Some((note.to_string(), draft.keywords.clone()));
                inp.target = Some(draft.target);
                inp.cancel = Arc::new(AtomicBool::new(false));
                out(&format!("{}checking the new note{}\n", d, r));
                self.learn_spawn(inp, tx)
            }
            other => other,
        }
    }

    // saves the layers that passed (flow::keep): the record on the server, the lesson in lessons.json
    fn learn_save(&mut self, draft: &flow::Draft, inp: &flow::Input) -> Step {
        let root = self.project_root();
        match flow::keep(&inp.ep, draft, &inp.question, &inp.feedback, &inp.model, root.as_deref()) {
            Ok(k) => self.kept_line(&k, &draft.note),
            Err(e) => out(&format!("{}{}{}\n", self.c(RED), e, self.c(RESET))),
        }
        out("\n");
        Step::Idle
    }

    fn kept_line(&self, k: &flow::Kept, note: &str) {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        if let Some(w) = &k.warning {
            out(&format!("{}{}{}\n", red, w, r));
        }
        let whose = if k.project { ", this project only" } else { "" };
        out(&format!("{}Saved {} ({}{}): {}{}\n", d, k.id, k.layers, whose, note, r));
    }

    fn learn_command(&mut self, a: LearnArg, _tx: &Sender<Ev>) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        let onoff = |b: bool| if b { "on" } else { "off" };
        match a {
            LearnArg::Status | LearnArg::List => {
                let lessons = self.lessons_all();
                if a == LearnArg::Status {
                    let server = if self.jasosa.is_some() { "this server takes note records" } else { "this server takes no note records, so lessons are text only" };
                    out(&format!(
                        "{}learn {} · text lessons {} · note records {} · facts {} · {}{}\n",
                        d,
                        onoff(self.sw.learn),
                        onoff(self.sw.learn_text),
                        onoff(self.sw.learn_notes),
                        onoff(self.sw.learn_facts),
                        server,
                        r
                    ));
                }
                if lessons.is_empty() {
                    out(&format!("{}no saved lessons; after a wrong answer, write @learn and what was wrong{}\n", d, r));
                } else {
                    for l in learn_ui::list_lines(&lessons) {
                        out(&format!("{}\n", l));
                    }
                }
                self.topic_list();
            }
            LearnArg::Set(on) => {
                self.sw.learn = on;
                let what = if on { "on: @learn turns a correction into a lesson, and saved lessons are used" } else { "off: @learn does nothing and no lesson is used" };
                out(&format!("{}learn {}{}\n", d, what, r));
                self.save_switches();
            }
            LearnArg::Text(on) => {
                self.sw.learn_text = on;
                let what = if on { "on: a saved lesson whose keywords are in your message goes before it" } else { "off: lessons are not added to messages as text" };
                out(&format!("{}text lessons {}{}\n", d, what, r));
                self.save_switches();
            }
            LearnArg::Facts(on) => {
                self.sw.learn_facts = on;
                let what = if on {
                    "on: when an answer used a search (or the question ends with @learn), the fact it found is checked and offered to keep"
                } else {
                    "off: answers that used a search are not learned from"
                };
                out(&format!("{}facts {}{}\n", d, what, r));
                self.save_switches();
            }
            LearnArg::Notes(on) => {
                self.sw.learn_notes = on;
                let what = if on { "on: saved note records go into the thinking where they fit" } else { "off: note records are not loaded" };
                out(&format!("{}note records {}{}\n", d, what, r));
                self.save_switches();
            }
            LearnArg::Remove(id) if crate::research::topic::is_topic_id(&id) => return self.topic_remove_ask(&id),
            LearnArg::Remove(id) => {
                let root = self.project_root();
                if learn::is_project_id(&id) && root.is_none() {
                    out(&format!("{}{} is a project's lesson; run hurairah in that project to remove it{}\n", d, id, r));
                    return Step::Idle;
                }
                let dir = learn::dir_of(&id, root.as_deref());
                let mut lessons = learn::load(&dir);
                let l = match learn::find(&lessons, &id) {
                    Some(l) => l.clone(),
                    None => {
                        out(&format!("{}no lesson {} (/learn list shows them){}\n", d, id, r));
                        return Step::Idle;
                    }
                };
                if let Some(rec) = &l.record {
                    if Some(&rec.model) == self.jasosa.as_ref() {
                        match learn::server::remove(&self.ep, &rec.id) {
                            Ok(()) => {}
                            Err(e) if e.contains("no saved lesson") => {}
                            Err(e) => {
                                out(&format!("{}the server did not remove the note record, so {} stays: {}{}\n", red, l.id, e, r));
                                return Step::Idle;
                            }
                        }
                    } else {
                        out(&format!("{}{}'s note record was made for another model; it stays on that server{}\n", d, l.id, r));
                    }
                }
                lessons.retain(|x| x.id != l.id);
                if let Err(e) = learn::save(&dir, &lessons) {
                    out(&format!("{}could not write the lessons: {}{}\n", red, e, r));
                    return Step::Idle;
                }
                learn::log(&dir, "removed", vec![("id", Json::str(&l.id)), ("note", Json::str(&l.note))]);
                out(&format!("{}removed {}: {}{}\n", d, l.id, l.note, r));
            }
            LearnArg::Bad(s) => out(&format!("{}{}{}\n", d, s, r)),
        }
        Step::Idle
    }

    // ---- /research ----

    // the switches to the settings file, so the next run starts with them
    fn save_switches(&mut self) {
        let f = settings::file();
        self.web_settings();
        match self.sw.save_changes(&self.sw_saved, &f) {
            Ok(()) => self.sw_saved = self.sw.clone(),
            Err(e) => out(&format!("{}could not save the switches ({}): {}{}\n", self.c(DIM), f.display(), e, self.c(RESET))),
        }
    }

    fn research(&mut self, question: String, tx: &Sender<Ev>) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        let root = store::root();
        let st = match Store::create(&root, &question) {
            Ok(st) => st,
            Err(e) => {
                out(&format!("{}error: cannot make a folder in {}: {}{}\n", red, root.display(), e, r));
                return Step::Idle;
            }
        };
        if !crate::research::proc::have("curl") {
            out(&format!("{}error: /research needs curl (apt install curl, or pkg install curl on Termux){}\n", red, r));
            return Step::Idle;
        }
        let mut cfg = Config::new(&question, self.model.ctx);
        cfg.idle = Duration::from_secs(self.idle_minutes * 60);
        cfg.searx = self.searx.clone();
        cfg.notes = self.notes;
        cfg.planner = self.sw.todo;
        out(&format!("{}research folder: {}{}\n", d, st.dir.display(), r));

        let cancel = Arc::new(AtomicBool::new(false));
        let tap_tx = tx.clone();
        let tap: crate::research::steps::Tap = Box::new(move |step: &str, d: &Delta| {
            let _ = tap_tx.send(Ev::ResearchModel(step.to_string(), d.clone()));
        });
        let engine = Engine { ep: self.ep.clone(), model: self.model.id.clone(), effort: self.effort_now(), tap: Some(tap) };
        let brain = crate::research::steps::WithNotes { inner: engine, notes: self.notes_block() };
        let (c, tx) = (cancel.clone(), tx.clone());
        thread::spawn(move || {
            let t2 = tx.clone();
            // a panic in the run must not leave the REPL waiting forever
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let mut brain = brain;
                let mut web = RealWeb::default();
                let mut on = move |e: Event| {
                    let _ = t2.send(Ev::Research(e));
                };
                Run::new(cfg, st, &mut brain, &mut web, &mut on, c).run()
            }));
            let _ = tx.send(Ev::ResearchEnd(res.map_err(|p| {
                p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "the research crashed".into())
            })));
        });
        Step::Researching(Researching { question, cancel, status: String::new(), model: ModelLive::default(), think: String::new(), text: String::new(), named: false, tool: None })
    }

    // the one line that redraws; on a pipe only the lines that stay are printed
    fn research_status(&self, rs: &mut Researching, s: &str) {
        if !s.ends_with("stopping…") {
            rs.status = s.to_string();
        }
        if !self.tty {
            hub::status(&format!("{} {}", s, rs.model.part()));
            return;
        }
        let line = status_line(s, &rs.model.part(), self.cols.max(2) - 1);
        out_status(&format!("\r\x1b[2K{}{}{}", DIM, line, RESET));
    }

    fn research_log(&self, rs: &mut Researching, l: &str) {
        if self.tty {
            out(&format!("\r\x1b[2K{}\n", l));
            let s = rs.status.clone();
            if !s.is_empty() {
                self.research_status(rs, &s);
            }
        } else {
            out(&format!("{}\n", l));
        }
    }

    // a model step's pieces, shown a line at a time above the status as they come: what it writes
    // always, its thinking when /thinking is on
    fn research_model(&self, rs: &mut Researching, step: &str, d: Delta) {
        rs.model.on(step, &d);
        let width = self.cols.saturating_sub(6).max(20);
        match d {
            Delta::Reasoning(t) if self.show_thinking => {
                rs.think.push_str(&t);
                for l in take_lines(&mut rs.think, width) {
                    self.model_line(rs, step, &l, false);
                }
            }
            Delta::Content(t) => {
                // thinking ends where writing starts
                let rest = std::mem::take(&mut rs.think);
                self.model_line(rs, step, rest.trim_end(), false);
                rs.text.push_str(&t);
                for l in take_lines(&mut rs.text, width) {
                    self.model_line(rs, step, &l, true);
                }
            }
            Delta::Done { .. } => {
                let rest = std::mem::take(&mut rs.think);
                self.model_line(rs, step, rest.trim_end(), false);
                let rest = std::mem::take(&mut rs.text);
                self.model_line(rs, step, rest.trim_end(), true);
                rs.named = false;
            }
            _ => {}
        }
        let s = rs.status.clone();
        self.research_status(rs, &s);
    }

    // "│" before thinking, "›" before what the model writes
    fn model_line(&self, rs: &mut Researching, step: &str, line: &str, written: bool) {
        if line.trim().is_empty() {
            return;
        }
        // the first line of a step says which step it is
        let name = if rs.named { String::new() } else { format!("{}: ", step) };
        rs.named = true;
        let l = format!("{}  {} {}{}{}", self.c(DIM), if written { "›" } else { "│" }, name, line, self.c(RESET));
        self.research_log(rs, &l);
    }

    fn research_done(&mut self, mut rs: Researching, res: Result<Outcome, String>, tx: &Sender<Ev>) -> Step {
        let (d, b, red, r) = (self.c(DIM), self.c(BOLD), self.c(RED), self.c(RESET));
        if self.tty {
            out("\r\x1b[2K");
        }
        if rs.model.steps > 0 {
            out(&format!("{}{}{}\n", d, rs.model.totals(), r));
        }
        // started by the model: the report goes back to it, and it writes the answer
        if let Some(call) = rs.tool.take() {
            let q = cut(&rs.question, 60);
            let text = match &res {
                Ok(o) if o.found => format!("Found, and checked against the sources:\n{}\n\nSources:\n{}\n\nReport: {}", o.answer.trim(), o.sources.join("\n"), o.report.display()),
                Ok(o) => format!("Not found yet ({}). Best answer so far, not checked: {}\n\nReport: {}", o.reason, o.answer.trim(), o.report.display()),
                Err(e) => format!("the research failed: {}", e),
            };
            let line = match &res {
                Ok(o) if o.found => format!("Researched \"{}\" · found, {} sources · {}", q, o.sources.len(), o.report.display()),
                Ok(o) => format!("Researched \"{}\" · not found yet: {}", q, o.reason),
                Err(e) => format!("Researched \"{}\" · failed: {}", q, e),
            };
            self.tool_line(&line);
            self.add_result(&call, &text);
            return self.next_call(tx);
        }
        let o = match res {
            Ok(o) => o,
            Err(e) => {
                out(&format!("{}research error: {}{}\n\n", red, e, r));
                return Step::Idle;
            }
        };
        let question = if rs.question.is_empty() { o.report.display().to_string() } else { rs.question.clone() };
        let mut text = String::new();
        if o.found {
            out_term(&format!("{}answer{}\n{}\n", b, r, o.answer.trim()));
            hub::md(&format!("{}\n", o.answer.trim()));
            text.push_str(o.answer.trim());
            if !o.sources.is_empty() {
                out_term(&format!("\n{}sources{}\n", b, r));
                hub::md(&format!("\n**Sources**\n\n{}\n", o.sources.iter().map(|s| format!("{}\n", s)).collect::<String>()));
                text.push_str("\n\nSources:");
                for s in &o.sources {
                    out_term(&format!("{}\n", s));
                    text.push_str(&format!("\n{}", s));
                }
            }
        } else {
            out(&format!("{}not found yet: {}{}\n", b, o.reason, r));
            if !o.answer.trim().is_empty() {
                out_term(&format!("{}best answer so far (not checked):{}\n{}\n", d, r, o.answer.trim()));
                hub::text("best answer so far (not checked):\n");
                hub::md(&format!("{}\n", o.answer.trim()));
                text.push_str(&format!("Not checked against the sources yet: {}", o.answer.trim()));
            }
        }
        out(&format!("{}report: {}{}\n\n", d, o.report.display(), r));
        // the result joins the conversation, so a follow-up question can use it
        if !text.is_empty() {
            self.messages.push(msg("user", &format!("Research this on the web: {}", question)));
            self.messages.push(msg("assistant", &text));
            self.last_req = None;
            self.save();
        }
        Step::Idle
    }

    // what a request adds to the chat's system message, and the tool definitions when they are fixed: a /fission
    // worker's are its frozen prefix (its system message has them already), so the note is empty
    fn chat_parts(&self) -> (String, Option<Json>) {
        match self.fission.as_ref().filter(|f| f.working()) {
            Some(f) => (String::new(), Some(f.prefix.defs.clone())),
            None => (self.system_text(self.mode), None),
        }
    }

    // the tools part of the system prompt, with the skill index after it
    fn system_text(&self, mode: Mode) -> String {
        let n = tools::system_note(&self.sw, mode);
        let k = tools::skills_note(&self.sw, self.project_root().as_deref());
        if k.is_empty() { n } else { format!("{}\n\n{}", n, k) }
    }

    fn ask(&mut self, tx: Sender<Ev>) -> Answer {
        // the system prompt says which tools are on; near the end of the context older results are cut
        let (note, worker_defs) = self.chat_parts();
        let full = self.cut_old();
        // the last answer's calls came without their arguments: this one request takes them as CALL lines
        let as_text = std::mem::take(&mut self.as_text) && self.turn_calls < self.sw.calls && !self.last_words && !self.plan_closing();
        let mode = if as_text { Mode::Text } else { self.mode };
        let note = match (as_text, worker_defs.is_some()) {
            (false, _) => note,
            (true, true) => tools::system_note_for(&crate::fission::worker_switches(&self.sw), mode, &crate::fission::HIDDEN_TOOLS),
            (true, false) => self.system_text(mode),
        };
        // asked for as text already and still without them: said in a message of its own, which this request alone has
        // (a note at the end of the last result did not change what the model wrote)
        let remind = as_text && (self.bare_run > 1 || self.mode == Mode::Text);
        let mut messages = tools::wire(&self.messages, &note, mode, full);
        if remind {
            messages.push(msg("user", &tools::bare_note(&self.bare_tool)));
        }
        if self.turn_calls >= self.sw.calls {
            // at the end of the last message, not in the system prompt, so the cached prefix stays the same
            tools::tail_note(&mut messages, &tools::limit_note(self.sw.calls));
        }
        // /steps: the plan was saved: the planning answer ends in text, with no tools offered, and the steps
        // follow (a model that kept its tools wrote the list again and tried code until its repeats ended it)
        let closing = self.plan_closing();
        if closing {
            tools::tail_note(&mut messages, todo::PLAN_CLOSE);
        }
        // past the limit of calls for one message, no tools: the model answers with what it has. A /fission worker
        // keeps its tools (they are part of the prefix every worker shares); the note says no tool runs again.
        let defs = match worker_defs {
            _ if as_text => Json::Arr(vec![]),
            Some(d) => d,
            None if self.mode == Mode::Native && self.turn_calls < self.sw.calls && !closing && !self.last_words => tools::defs(&self.sw),
            None => Json::Arr(vec![]),
        };
        let sent_tools = defs.as_arr().map(|a| !a.is_empty()).unwrap_or(false);
        // the answer before this one was stopped for thinking too long: this one is to act
        let act = std::mem::take(&mut self.act_now);
        let effort = if act { Some("low".to_string()) } else { self.effort_now() };
        let mut req = api::chat_request_tools(&self.model.id, &messages, effort.as_deref(), Some(&defs));
        let side = self.side_request();
        if side {
            if let Json::Obj(kv) = &mut req {
                kv.push(("strata_side".to_string(), Json::Bool(true)));
            }
        }
        // held from the workers' first request until the main chat speaks again
        if let Some(run) = self.fission.as_mut() {
            run.main_held = run.working() && (run.main_held || side);
        }
        // BadPolyStrata keeps the conversation on disk while it answers, in this project's .hurairah/resume, so an
        // answer the server stops in goes on from its last checkpoint (/continue)
        if let (Some(dir), Json::Obj(kv)) = (self.resume_dir(), &mut req) {
            kv.push(("strata_resume_dir".to_string(), Json::str(&dir)));
        }
        let ids = self.note_ids();
        if !ids.is_empty() {
            // the saved note records of this model go into the thinking where their step comes up
            if let Json::Obj(kv) = &mut req {
                let list = Json::Arr(ids.iter().map(|i| Json::str(i)).collect());
                kv.push(("strata_jasosa".to_string(), Json::obj(vec![("lessons", list), ("notes", Json::str(learn::check::NOTES))])));
            }
        }
        let mut a = self.send(tx, req, sent_tools, mode);
        a.as_text = as_text;
        a.most_thinking = self.most_thinking().filter(|_| !act);
        a
    }

    // the request goes to the server on its own thread; the answer's pieces come back as events
    fn send(&self, tx: Sender<Ev>, req: Json, sent_tools: bool, mode: Mode) -> Answer {
        let cancel = Arc::new(AtomicBool::new(false));
        let ep = self.ep.clone();
        let c = cancel.clone();
        let sent = req.clone();
        thread::spawn(move || {
            let t2 = tx.clone();
            let mut calls = TextCalls::new(mode);
            let mut stopped = false;
            let res = api::chat_stream_ctl(&ep, &req, c, |d| {
                for d in calls.feed(d) {
                    let _ = t2.send(Ev::Delta(d));
                }
                // a call written as text is complete: the model waits for its result, so stop here
                stopped = calls.stop;
                !calls.stop
            });
            let mut rest = Vec::new();
            calls.flush(&mut rest);
            for d in rest {
                let _ = t2.send(Ev::Delta(d));
            }
            if stopped {
                let _ = t2.send(Ev::Delta(Delta::Done { finish: Some("tool_calls".into()), stats: api::Stats::default() }));
            }
            let _ = tx.send(Ev::StreamEnd(res));
        });
        Answer {
            content: String::new(),
            think: String::new(),
            calls: Calls::default(),
            as_text: false,
            text_calls: false,
            sent_tools,
            in_reasoning: false,
            any_output: false,
            ends_nl: true,
            started: Instant::now(),
            cancel,
            done: None,
            first_at: None,
            progress: None,
            think_chunks: 0,
            chunks: 0,
            hidden_thinking: false,
            live: false,
            md: crate::render::Md::default(),
            view: tools::ArgView::default(),
            view_at: None,
            held: 0,
            watch: String::new(),
            watched: 0,
            looped: None,
            most_thinking: None,
            over_thought: false,
            last_at: Instant::now(),
            stalled: None,
            resume_id: None,
            kept_at: Instant::now(),
            echo: None,
            req: sent,
        }
    }

    // the same for the web page, as numbers: what is being read or written, how much and how fast
    fn web_live(&self, a: &Answer) {
        if !hub::on() {
            return;
        }
        let secs = a.started.elapsed().as_secs_f64();
        let n = |v: u64| Json::Num(v as f64);
        let mut kv = match (a.first_at, a.progress) {
            (Some(f), _) if a.echo.is_none() => {
                let took = f.elapsed().as_secs_f64();
                let phase = if a.in_reasoning || a.hidden_thinking { "think" } else { "write" };
                vec![("phase", Json::str(phase)), ("tok", n(a.chunks)), ("rate", rate(a.chunks, took).filter(|_| took > 0.5).map(|r| Json::Num((r * 10.0).round() / 10.0)).unwrap_or(Json::Null))]
            }
            (_, Some((done, total, cache))) if total > cache => {
                let (d, t) = (done.saturating_sub(cache).min(total - cache), total - cache);
                vec![("phase", Json::str("read")), ("tok", n(d)), ("total", n(t)), ("cached", n(cache))]
            }
            _ => vec![("phase", Json::str("wait"))],
        };
        kv.push(("secs", Json::Num((secs * 10.0).round() / 10.0)));
        hub::live(Some(Json::obj(kv)));
    }

    fn draw_live(&self, a: &mut Answer) {
        self.web_live(a);
        if !self.tty || holding() {
            if hub::on() {
                hub::status(&self.live_text(a).unwrap_or_default());
            }
            return;
        }
        let line = self.live_text(a);
        if let Some(t) = &line {
            hub::status(t);
        }
        match line {
            Some(t) => {
                let line: String = t.chars().take(self.cols.saturating_sub(1)).collect();
                out_term(&format!("\r\x1b[2K{}{}{}", DIM, line, RESET));
                a.live = true;
            }
            None => self.clear_live(a),
        }
    }

    // what the live line says now, if anything
    fn live_text(&self, a: &Answer) -> Option<String> {
        if a.echo.is_some() {
            Some(echo_live_line(a.started.elapsed().as_secs_f64(), a.progress))
        } else if a.held > 0 {
            Some(call_live_line(a.held, a.first_at.map(|f| f.elapsed().as_secs_f64()).unwrap_or(0.0)))
        } else {
            live_line(a.started.elapsed().as_secs_f64(), a.any_output, a.hidden_thinking, a.think_chunks, a.progress)
        }
    }

    fn clear_live(&self, a: &mut Answer) {
        hub::status("");
        if a.live {
            out_term("\r\x1b[2K");
            a.live = false;
        }
    }

    fn show_delta(&self, a: &mut Answer, d: Delta) {
        let dim = self.c(DIM);
        self.web_live(a);
        // /continue: the text already on screen comes again first; what matches is taken in, not drawn again
        if a.echo.is_some() {
            match &d {
                Delta::Reasoning(t) | Delta::Content(t) => {
                    let reasoning = matches!(d, Delta::Reasoning(_));
                    let took = a.echo.as_mut().map(|e| e.take(reasoning, t)).unwrap_or(Take::Differs);
                    match took {
                        Take::Seen => {
                            self.echo_in(a, reasoning, t);
                            self.draw_live(a);
                            return;
                        }
                        Take::New(rest) => {
                            a.echo = None;
                            if rest.len() > t.len() {
                                // spaces held from the pieces before: taken in, not drawn; they show now with the rest
                                let held = rest.len() - t.len();
                                let text = if reasoning { &mut a.think } else { &mut a.content };
                                let keep = text.len().saturating_sub(held);
                                if text.is_char_boundary(keep) {
                                    text.truncate(keep);
                                }
                            } else {
                                self.echo_in(a, reasoning, &t[..t.len() - rest.len()]);
                            }
                            if !rest.is_empty() {
                                self.show_delta(a, if reasoning { Delta::Reasoning(rest) } else { Delta::Content(rest) });
                            }
                            return;
                        }
                        Take::Differs => {
                            self.echo_differs(a, "the server's text is not what was written");
                            return;
                        }
                    }
                }
                Delta::Resumed(r) if !r.ok => {
                    self.echo_differs(a, "the server could not go on from there");
                    return;
                }
                // a call: the text before it stands as shown, and the call is new
                Delta::ToolCall { .. } | Delta::CallText(_) => a.end_echo(),
                _ => {}
            }
        }
        // a tool call's pieces count too: writing a file in a call is writing
        if matches!(d, Delta::Reasoning(_) | Delta::Content(_) | Delta::ToolCall { .. } | Delta::CallText(_)) {
            a.chunks += 1;
            if a.first_at.is_none() {
                a.first_at = Some(Instant::now());
            }
        }
        match d {
            Delta::Progress { processed, total, cache, .. } => {
                a.progress = Some((processed, total, cache));
                self.draw_live(a);
            }
            Delta::Reasoning(t) if !self.show_thinking => {
                a.think.push_str(&t);
                a.think_chunks += 1;
                a.hidden_thinking = true;
                Self::watch_thinking(a);
                self.draw_live(a);
            }
            Delta::Reasoning(t) => {
                a.think.push_str(&t);
                a.think_chunks += 1;
                self.clear_live(a);
                if !a.in_reasoning {
                    out_term(dim);
                    a.in_reasoning = true;
                }
                out_term(&t);
                hub::think(&t);
                a.any_output = true;
                a.ends_nl = t.ends_with('\n');
                Self::watch_thinking(a);
            }
            Delta::Content(t) => {
                self.end_thinking(a);
                // the answer drawn as markdown on a terminal; raw, or a pipe, gets the text as it is
                if self.sw.raw || !self.tty {
                    out_term(&t);
                } else {
                    out_term(&a.md.feed(&t));
                }
                // the page gets the text as written and draws it itself
                hub::md(&t);
                a.content.push_str(&t);
                a.any_output = true;
                a.ends_nl = t.ends_with('\n');
                Self::watch(a, &t);
            }
            Delta::Done { .. } => a.done = Some(d),
            Delta::ResumeId(id) => a.resume_id = Some(id),
            Delta::Resumed(r) => {
                if r.ok {
                    self.clear_live(a);
                    let from = if r.record {
                        format!("its checkpoint ({} tokens) and {} tokens read again", r.checkpoint, r.read_again)
                    } else {
                        format!("the text written ({} tokens read again; it had no checkpoint for it)", r.read_again)
                    };
                    out(&format!("{}· the server goes on from {}{}\n", dim, from, self.c(RESET)));
                    self.draw_live(a);
                }
            }
            // a call written as text is held until it is whole: the live line says it is being written
            Delta::CallText(ref t) => {
                Self::watch(a, t);
                if a.held == 0 {
                    self.end_thinking(a);
                }
                a.held += 1;
                self.draw_live(a);
            }
            Delta::ToolCall { index, id, name, args } => {
                Self::watch(a, &args);
                a.text_calls |= index >= 1000;
                self.show_call(a, index, name.as_deref(), &args);
                a.calls.add(index, id, name, &args);
            }
        }
    }

    // a piece the screen already shows: into the answer's text (and the markdown's state), not drawn
    fn echo_in(&self, a: &mut Answer, reasoning: bool, t: &str) {
        if t.is_empty() {
            return;
        }
        if reasoning {
            a.think.push_str(t);
            a.think_chunks += 1;
        } else {
            a.content.push_str(t);
            let _ = a.md.feed(t);
        }
    }

    // the server's answer is not the one on screen: it started again. A line says so, and its text so far is shown.
    fn echo_differs(&self, a: &mut Answer, why: &str) {
        let Some(e) = a.echo.take() else { return };
        self.clear_live(a);
        out(&format!("{}· {}, so the answer starts again{}\n", self.c(DIM), why, self.c(RESET)));
        let (t, c) = (e.got().0.to_string(), e.got().1.to_string());
        a.think.clear();
        a.content.clear();
        a.think_chunks = 0;
        a.md = crate::render::Md::default();
        if !t.is_empty() {
            self.show_delta(a, Delta::Reasoning(t));
        }
        if !c.is_empty() {
            self.show_delta(a, Delta::Content(c));
        }
    }

    // /stall: the server sent nothing (no piece, no prompt progress) for too long: the answer is stopped, and
    // finish() takes it as the server failing (a /fission worker's step then goes to the main agent)
    fn check_stall(&self, a: &mut Answer) {
        if self.sw.stall == 0 || a.stalled.is_some() || a.looped.is_some() || a.cancel.load(Ordering::Relaxed) {
            return;
        }
        // before the first sign, and while an answer that goes on is being read back (the server loads its checkpoint
        // from disk and reads what came after it), the wait is longer
        let limit = if (a.first_at.is_none() && a.progress.is_none()) || a.echo.is_some() { self.sw.stall * crate::settings::STALL_FIRST } else { self.sw.stall };
        let quiet = a.last_at.elapsed().as_secs();
        if quiet >= limit {
            a.stalled = Some(quiet);
            a.cancel.store(true, Ordering::Relaxed);
        }
    }

    // the answer's text and calls as they stream: a piece written again and again (spaces aside, so a copy one
    // level deeper counts) stops the answer; finish() then goes back and asks again
    fn watch(a: &mut Answer, t: &str) {
        if a.looped.is_some() {
            return;
        }
        a.watch.push_str(t);
        if a.watch.len() < a.watched + crate::repeat::LOOK_EVERY {
            return;
        }
        a.watched = a.watch.len();
        if let Some(piece) = crate::repeat::stream_loop(&a.watch) {
            a.looped = Some(piece);
            a.cancel.store(true, Ordering::Relaxed);
        }
    }

    // small work: thought about for long, with nothing written yet
    fn watch_thinking(a: &mut Answer) {
        if a.most_thinking.map(|m| a.think.len() > m && a.content.trim().is_empty() && a.view_at.is_none() && !a.over_thought).unwrap_or(false) && !a.cancel.load(Ordering::Relaxed) {
            a.over_thought = true;
            a.cancel.store(true, Ordering::Relaxed);
        }
    }

    // How much one answer may think: a limit only for work on a small project, outside of plans and steps, once it called a
    // tool (a question that is only thought about keeps the user's level), and only where the model has a lower level
    fn most_thinking(&self) -> Option<usize> {
        let small = || self.index.iter().filter(|f| crate::review::diff::is_code(&f.path)).map(|f| f.lines).sum::<usize>() <= todo::SMALL_PROJECT;
        (self.drive.is_none() && !self.listed && !self.planning() && self.sw.map_here && (self.testing || self.turn_calls > 0) && self.model.efforts.iter().any(|e| e == "low") && small()).then_some(todo::MOST_THINKING)
    }

    // the thinking is over and text follows: a line for hidden thinking, or a blank line after shown thinking
    fn end_thinking(&self, a: &mut Answer) {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        self.clear_live(a);
        if a.hidden_thinking {
            // the thinking stayed hidden: one line says it happened
            let secs = a.first_at.map(|f| f.elapsed().as_secs_f64()).unwrap_or(0.0);
            out(&format!("{}· thought for {:.1}s (~{} tokens){}\n", dim, secs, a.think_chunks, r));
            a.hidden_thinking = false;
        }
        if a.in_reasoning {
            hub::think_end();
            // one blank line between the thinking and the answer
            out_term(&format!("{}{}", r, if a.ends_nl { "\n" } else { "\n\n" }));
            a.in_reasoning = false;
        }
    }

    // A tool call while it is written: a line with its name, then what it says (a command, a file's lines,
    // a search) dim, as it comes. The line under the answer gives the writing speed.
    fn show_call(&self, a: &mut Answer, index: usize, name: Option<&str>, args: &str) {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        if a.view_at != Some(index) {
            self.end_thinking(a);
            if !self.sw.raw && self.tty {
                let rest = a.md.flush();
                if !rest.is_empty() {
                    out_term(&rest);
                    a.ends_nl = rest.ends_with('\n');
                }
            }
            if a.any_output && !a.ends_nl {
                out_term("\n");
            }
            out_term(&format!("{}· writing {}{}\n", dim, name.unwrap_or("a tool call"), r));
            hub::event("call", Json::obj(vec![("name", Json::str(name.unwrap_or("")))]));
            a.view = tools::ArgView::default();
            a.view_at = Some(index);
            a.held = 0;
            a.any_output = true;
            a.ends_nl = true;
        }
        let t = a.view.feed(args);
        if !t.is_empty() {
            out_term(&format!("{}{}{}", dim, t, r));
            hub::event("args", Json::str(&t));
            a.ends_nl = t.ends_with('\n');
        }
    }

    // what this side measured, for servers that do not send timings
    fn clock(&self, a: &Answer) -> Clock {
        Clock {
            first: a.first_at.map(|f| f.duration_since(a.started).as_secs_f64()),
            writing: a.first_at.map(|f| f.elapsed().as_secs_f64()),
            total: a.started.elapsed().as_secs_f64(),
            chunks: a.chunks,
            think_chunks: a.think_chunks,
        }
    }

    // the answer as far as it got, saved with the chat: if the server or hurairah stops, it can go on from there
    fn keep_pending(&mut self, a: &mut Answer) {
        a.kept_at = Instant::now();
        if a.req.is_null() || (a.think.is_empty() && a.content.is_empty()) {
            return;
        }
        let (think, content) = a.written();
        self.pending = Some(session::Pending { think, content, resume_id: a.resume_id.clone(), req: a.req.clone() });
        self.save();
    }

    fn finish(&mut self, mut a: Answer, res: Result<(), StreamError>, tx: &Sender<Ev>) -> Step {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        self.clear_live(&mut a);
        // an answer that went on and ended before it caught up with the screen (stopped, or cut again): its text is
        // what the screen shows
        if a.echo.is_some() {
            a.end_echo();
        }
        // the answer ended: what was kept of it while it was written goes (a cut that can go on keeps it again)
        if self.pending.take().is_some() {
            self.save();
        }
        if a.hidden_thinking {
            let secs = a.first_at.map(|f| f.elapsed().as_secs_f64()).unwrap_or(0.0);
            out(&format!("{}· thought for {:.1}s (~{} tokens){}\n", dim, secs, a.think_chunks, r));
        }
        if a.in_reasoning {
            out(r);
        }
        if !self.sw.raw && self.tty {
            let rest = a.md.flush();
            if !rest.is_empty() {
                out_term(&rest);
                a.ends_nl = false;
            }
        }
        if a.any_output && !a.ends_nl {
            out("\n");
        }
        // /continue: the server stopped while answering (not the user, not a repeat): ask to go on from there
        if let Some(why) = self.cut_reason(&a, &res) {
            if self.sw.cont.on() && !a.req.is_null() {
                return self.cut(a, res, why, tx);
            }
        }
        self.finish_rest(a, res, tx)
    }

    // Why an answer counts as cut by the server, or None. The server went away (it could not be reached, or the
    // stream broke), BadPolyStrata's stream ended with no finish reason (it always sends one), or /stall stopped an
    // answer the server had gone silent in. Ctrl+C and a repeat caught are not cuts.
    fn cut_reason(&self, a: &Answer, res: &Result<(), StreamError>) -> Option<String> {
        if a.looped.is_some() {
            return None;
        }
        match (res, a.stalled) {
            (Err(StreamError::Cancelled), Some(secs)) => Some(format!("it sent nothing for {} s", secs)),
            (Err(StreamError::Lost(e)), _) => Some(e.clone()),
            (Ok(()), _) if self.strata() && matches!(a.done, Some(Delta::Done { finish: None, .. })) => Some("its stream ended before the answer did".into()),
            _ => None,
        }
    }

    // the server stopped while answering: what was written is kept with the chat, and the user is asked whether to
    // go on from there (/continue ask), or it goes on once the server is back (/continue auto)
    fn cut(&mut self, a: Answer, res: Result<(), StreamError>, why: String, tx: &Sender<Ev>) -> Step {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        let (think, content) = (a.think.clone(), a.content.clone());
        let cut = Cut { think, content, resume_id: a.resume_id.clone(), req: a.req.clone(), why, live: None, as_text: a.as_text };
        if !self.fission.as_ref().map(|f| f.main.is_some()).unwrap_or(false) && !(cut.think.is_empty() && cut.content.is_empty()) {
            self.pending = Some(session::Pending { think: cut.think.clone(), content: cut.content.clone(), resume_id: cut.resume_id.clone(), req: cut.req.clone() });
            self.save();
        }
        let cut = Cut { live: Some((Box::new(a), res)), ..cut };
        out(&format!("{}· the server stopped while answering ({}){}\n", dim, crate::repl::cut(&cut.why, 160), r));
        self.ask_continue(Box::new(cut), tx)
    }

    // /continue ask: the question; auto: straight to waiting for the server
    fn ask_continue(&mut self, cut: Box<Cut>, tx: &Sender<Ev>) -> Step {
        if self.sw.cont == CommandMode::Auto {
            return self.wait_server(cut, tx);
        }
        let (dim, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        let n = cut.think.chars().count() + cut.content.chars().count();
        let q = if n == 0 { "Ask again once it is back?".to_string() } else { format!("{} characters were written. Continue from where it stopped?", n) };
        out(&format!("{}{}{} {}[Enter: yes · n: no]{} ", b, q, r, dim, r));
        hold_flush(false);
        Step::ContinueAsk(cut)
    }

    // the answer to "continue?": yes waits for the server and goes on; no ends the answer as it would have ended
    fn continue_line(&mut self, cut: Box<Cut>, line: &str, tx: &Sender<Ev>) -> Step {
        match line.trim().to_lowercase().as_str() {
            "" | "y" | "yes" => self.wait_server(cut, tx),
            _ => self.give_up(cut, tx),
        }
    }

    // the answer does not go on: it ends as it would have without /continue (the error said, the turn closed)
    fn give_up(&mut self, cut: Box<Cut>, tx: &Sender<Ev>) -> Step {
        self.pending = None;
        let cut = *cut;
        match cut.live {
            Some((a, res)) => self.finish_rest(*a, res, tx),
            None => {
                // a chat opened with /resume: the text written is kept as the answer, as a failed answer's is
                out(&format!("{}· the cut answer is kept as it was{}\n\n", self.c(DIM), self.c(RESET)));
                self.close_cut_turn(&cut.content);
                self.save();
                Step::Idle
            }
        }
    }

    // the chat after an answer that stopped: its text closes the turn; with none, a question with no answer goes
    // (turns stay paired), and tool results that came before get an answer
    fn close_cut_turn(&mut self, content: &str) {
        if !content.is_empty() {
            self.messages.push(msg("assistant", content));
        } else if self.messages.last().map(|m| m.get("role").and_then(|x| x.as_str()) == Some("user")).unwrap_or(false) {
            self.messages.pop();
        } else {
            self.messages.push(msg("assistant", "(stopped)"));
        }
    }

    // waiting for the server to answer /health again, on its own thread (every 2 s, at most WAIT_MAX)
    fn wait_server(&mut self, cut: Box<Cut>, tx: &Sender<Ev>) -> Step {
        let cancel = Arc::new(AtomicBool::new(false));
        let (ep, c, tx) = (self.ep.clone(), cancel.clone(), tx.clone());
        thread::spawn(move || {
            let start = Instant::now();
            loop {
                if c.load(Ordering::Relaxed) {
                    let _ = tx.send(Ev::ServerBack(false));
                    return;
                }
                if api::healthy(&ep) {
                    let _ = tx.send(Ev::ServerBack(true));
                    return;
                }
                if start.elapsed() >= WAIT_MAX {
                    let _ = tx.send(Ev::ServerBack(false));
                    return;
                }
                for _ in 0..20 {
                    if c.load(Ordering::Relaxed) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });
        let w = Waiting { cut, cancel, started: Instant::now() };
        self.wait_status(&w);
        Step::ContinueWait(w)
    }

    fn wait_status(&self, w: &Waiting) {
        if !self.tty || holding() {
            return;
        }
        let stop = if w.cancel.load(Ordering::Relaxed) { "stopping…" } else { "Ctrl+C stops" };
        out(&format!("\r\x1b[2K{}· waiting for the server to answer again · {}s · {}{}", DIM, w.started.elapsed().as_secs(), stop, RESET));
    }

    // the server answers again: the same request goes with what was written, and the answer goes on from there
    fn server_back(&mut self, w: Waiting, up: bool, tx: &Sender<Ev>) -> Step {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        if self.tty {
            out("\r\x1b[2K");
        }
        if !up {
            let why = if w.cancel.load(Ordering::Relaxed) { "stopped waiting" } else { "the server did not come back" };
            out(&format!("{}· {}{}\n", dim, why, r));
            return self.give_up(w.cut, tx);
        }
        self.go_on(w.cut, tx)
    }

    fn go_on(&mut self, cut: Box<Cut>, tx: &Sender<Ev>) -> Step {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        let cut = *cut;
        let mut req = cut.req.clone();
        let written = !(cut.think.is_empty() && cut.content.is_empty());
        // BadPolyStrata goes on from its checkpoint (or from the text alone); any other server answers from the
        // start, and what matches the screen is still not drawn again
        if written && self.strata() {
            api::resume_fields(&mut req, cut.resume_id.as_deref(), &cut.think, &cut.content);
        }
        out(&format!("{}· {}{}\n", dim, if written { "going on from where it stopped" } else { "asking again" }, r));
        let sent_tools = req.get("tools").and_then(|t| t.as_arr()).map(|t| !t.is_empty()).unwrap_or(false);
        let as_text = cut.as_text;
        let mut a = self.send(tx.clone(), req, sent_tools, if as_text { Mode::Text } else { self.mode });
        a.as_text = as_text;
        if written {
            a.echo = Some(Echo::new(&cut.think, &cut.content));
        }
        self.started();
        Step::Answering(a)
    }

    // the answer is over, and it was not cut (or it does not go on)
    fn finish_rest(&mut self, mut a: Answer, res: Result<(), StreamError>, tx: &Sender<Ev>) -> Step {
        let (dim, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        // the model wrote its call in the thinking and nothing in the answer: the call is still a call
        if a.content.trim().is_empty() && a.calls.is_empty() && tools::has_raw_markup(&a.think) {
            for (k, (name, args)) in tools::raw_calls_in(&a.think).into_iter().enumerate() {
                a.calls.add(2000 + k, None, Some(name), &args);
            }
            if !a.calls.is_empty() {
                a.text_calls = true;
            }
        }
        let calls = std::mem::take(&mut a.calls).done(&mut self.call_n);
        // the stream ended on its own before the stop reached it (a fast server sends the whole answer at once):
        // a piece written again and again is still a repeat caught, not an answer
        let res = if res.is_ok() && a.looped.is_some() { Err(StreamError::Cancelled) } else { res };
        // /stall: hurairah stopped an answer the server had sent nothing for: the server failed, not the user
        let res = match (res, a.stalled) {
            (Err(StreamError::Cancelled), Some(secs)) => Err(StreamError::Failed(format!("the server sent nothing for {} s, so the answer was stopped (/stall sets how long)", secs))),
            (res, _) => res,
        };
        match res {
            Ok(()) => {
                let (finish, stats) = match &a.done {
                    Some(Delta::Done { finish, stats }) => (finish.clone(), stats.clone()),
                    _ => (None, api::Stats::default()),
                };
                self.check_cache(&stats);
                if let Some(p) = stats.prompt {
                    self.prompt_used = p + stats.tokens.unwrap_or(0);
                    // the answer's own message comes next: it is in the count
                    self.used_len = self.messages.len() + 1;
                }
                self.compact_retry = false;
                let ck = self.clock(&a);
                self.sum.add(&stats, &ck);
                // what the server's repeat guards caught in this answer: named on screen, written to loop.md
                for rp in &stats.repeats {
                    out(&format!("{}· repeat caught by the server · {}: {}{}\n", dim, rp.label(), rp.action, r));
                    let mut matched = format!("at output token {}", rp.at);
                    if let Some(p) = rp.period {
                        matched.push_str(&format!(", a stretch of {} tokens written again", p));
                    }
                    let action = match &rp.banned {
                        Some(b) => format!("{} (the token changed: {:?})", rp.action, b),
                        None => rp.action.clone(),
                    };
                    let step = self.drive.as_ref().map(|d| d.text.clone());
                    let e = crate::looplog::Entry { kind: rp.label(), by: "server", what: rp.repeated.clone(), matched, action, step };
                    self.write_loop(&e);
                }
                let mut fired: Vec<&String> = Vec::new();
                let (lessons, root) = if stats.notes.is_empty() { (vec![], None) } else { (self.lessons_all(), self.project_root()) };
                for (i, rec) in stats.notes.iter().enumerate() {
                    if !fired.contains(&rec) {
                        fired.push(rec);
                        let at = stats.note_steps.get(i).copied().flatten().map(|s| format!(" (step {})", s)).unwrap_or_default();
                        // the server names the record; the user knows the lesson (P1 for "a1b2c3d4-P1")
                        let id = lessons.iter().find(|l| l.record.as_ref().map(|x| &x.id == rec).unwrap_or(false)).map(|l| l.id.clone()).unwrap_or_else(|| rec.clone());
                        out(&format!("{}· Note {} went into the thinking{}{}\n", dim, id, at, r));
                        learn::log(&learn::dir_of(&id, root.as_deref()), "used", vec![("id", Json::str(&id)), ("layer", Json::str("note"))]);
                    }
                }
                let text = api::reply_text(&a.content, &a.think, finish.as_deref());
                crate::debuglog::log(
                    "answer",
                    vec![
                        ("finish", Json::str(finish.as_deref().unwrap_or(""))),
                        ("content_chars", Json::Num(a.content.chars().count() as f64)),
                        ("think_chars", Json::Num(a.think.chars().count() as f64)),
                        ("calls", Json::Num(calls.len() as f64)),
                        ("text_calls", Json::Bool(a.text_calls)),
                        ("raw_markup_left", Json::Bool(tools::has_raw_markup(&text))),
                    ],
                );
                if calls.is_empty() && a.content.trim().is_empty() && !text.is_empty() {
                    // the server sent the whole reply as thinking: it is the answer, shown as one
                    out(&format!("{}· the reply came only as thinking, so it is the answer:{}\n{}\n", dim, r, text));
                }
                // an answer that only asked for tools gets no stats line: the tool line follows
                if calls.is_empty() || a.any_output {
                    let line = stats_line(&stats, self.model.ctx, &self.clock(&a), finish.as_deref());
                    out_term(&format!("{}{}{}\n{}", dim, line, r, if calls.is_empty() { "\n" } else { "" }));
                    hub::event("stats", stats_json(&stats, self.model.ctx, &self.clock(&a), finish.as_deref(), &line));
                }
                if calls.is_empty() && !(self.testing && self.drive.is_none() && todo::result_of(&text).is_some()) && self.repeats.answer_repeats(&text) {
                    self.log_loop("answer", &text, "an earlier answer in this request", if self.backs >= crate::repeat::MAX_BACKS { "the turn ended (the second repeat in a row)" } else { "dropped; asked again with a note that it was about to repeat itself" });
                    return self.go_back("repeat caught · answer: the same answer word for word as earlier in this request", &crate::repeat::answer_note(), tx);
                }
                // a work request that named its experts, still with no plan: an answer that writes the program as text
                // (code blocks, no write tool) skips the plan and the steps. Dropped once, asked again with a note
                if calls.is_empty() && !self.text_code_asked && self.plan_first() && (self.planner_named || !self.named_first().is_empty()) && todo::code_lines(&text) >= todo::TEXT_CODE_LINES {
                    self.text_code_asked = true;
                    out(&format!("{}· the answer wrote {} lines of code as text before any plan: dropped, asked for the plan first{}\n", dim, todo::code_lines(&text), r));
                    tools::tail_note(&mut self.messages, todo::TEXT_CODE_NOTE);
                    return Step::Answering(self.ask(tx.clone()));
                }
                if calls.is_empty() {
                    // the testing turns' result, taken when it is said: a review's fix turn can come after it
                    if self.testing && self.drive.is_none() {
                        self.result = todo::result_of(&text).or(self.result.take());
                    }
                    self.repeats.add_answer(&text);
                    self.backs = 0;
                    self.messages.push(with_reasoning(msg("assistant", &text), &a.think, &text));
                    let mut sent = std::mem::replace(&mut a.req, Json::Null);
                    if let Json::Obj(kv) = &mut sent {
                        kv.retain(|(k, _)| k != "strata_resume");
                    }
                    self.last_req = Some(sent);
                    self.save();
                    if self.capped || self.turn_calls >= self.sw.calls {
                        // the answer the limit asked for (no tools were offered): the turn was cut, not the work done
                        if let Some(s) = self.after_limit(tx) {
                            return s;
                        }
                    }
                    self.fix_fallback();
                    if let Some(s) = self.plan_turn(tx) {
                        return s;
                    }
                    return self.after_answer(tx);
                }
                if self.plan_closing() {
                    // the planning answer's last part still called tools: they are not run, the steps take the work
                    out(&format!("{}· the plan is saved: the calls in this answer wait for their steps{}\n", dim, r));
                    let text = a.content.trim().to_string();
                    self.messages.push(with_reasoning(msg("assistant", if text.is_empty() { "(the plan is saved)" } else { &text }), &a.think, &text));
                    self.save();
                    if let Some(s) = self.next_step(tx) {
                        return s;
                    }
                    self.plan_only = false;
                    self.end_jobs();
                    return Step::Idle;
                }
                if self.capped {
                    // the model was told that no tool runs again for this message and still called one: a refusal
                    // would bring the same call back (the same context gives the same call), so the message ends
                    let said = a.content.trim().to_string();
                    let what = format!("call limit: the model called a tool again after the limit of {} calls", self.sw.calls);
                    let wanted = calls.first().map(|c| crate::looplog::call_text(&c.name, &c.args)).unwrap_or_default();
                    return self.end_turn("call limit", &what, &wanted, if said.is_empty() { "(stopped: the tool call limit for this message was reached)" } else { &said }, tx);
                }
                if self.last_words {
                    // asked for its answer with no tools, it still called one
                    let said = a.content.trim().to_string();
                    let what = format!("repeat caught · tool call: {} calls in a row repeated earlier ones, and one more came in place of the final answer", crate::repeat::MAX_RUN);
                    let wanted = calls.first().map(|c| crate::looplog::call_text(&c.name, &c.args)).unwrap_or_default();
                    return self.end_turn("tool call", &what, &wanted, if said.is_empty() { "(stopped: it kept repeating calls it had already made)" } else { &said }, tx);
                }
                self.backs = 0;
                // Calls without any of their arguments run nothing, and one kept in the chat is copied by the next
                // answer until the repeats end the turn (a real run: 51 of 226 calls, nine turns ended). Such an
                // answer is dropped and asked for again (BARE_ASKS times), with the calls as text, which this program reads itself
                let mut calls = calls;
                let dropped: Vec<String> = calls.iter().filter(|c| tools::bare(&c.name, &c.args)).map(|c| c.name.clone()).collect();
                self.bare_run = if dropped.len() == calls.len() { self.bare_run + 1 } else { 0 };
                if !dropped.is_empty() && self.bare_run <= BARE_ASKS {
                    calls.retain(|c| !tools::bare(&c.name, &c.args));
                    crate::debuglog::log("bare calls", vec![("dropped", Json::Num(dropped.len() as f64)), ("left", Json::Num(calls.len() as f64)), ("in_text", Json::Bool(a.text_calls))]);
                    if calls.is_empty() {
                        out(&format!("{}· the tool call came without its arguments: dropped, asked again with the call as text{}\n", dim, r));
                        self.bare_tool = dropped.into_iter().next().unwrap_or_default();
                        self.as_text = true;
                        return self.request(tx);
                    }
                }
                if !a.text_calls && a.sent_tools {
                    self.native_ok = true;
                }
                if a.text_calls && !a.as_text && !self.native_ok && self.mode == Mode::Native {
                    // the server left the model's calls in the text and has read none on its own: from now on the
                    // model writes them as text. After one it did read, this was a single slip (a call written in the
                    // thinking), and the chat stays native: as text, a whole run lost the server's own reading of calls
                    self.mode = Mode::Text;
                    out(&format!("{}· the server did not parse this model's tool calls, so it writes them as text from now on{}\n", dim, r));
                }
                self.messages.push(with_reasoning(tools::assistant(&a.content, &calls), &a.think, &a.content));
                self.last_req = None;
                self.queue.extend(calls);
                self.save();
                self.next_call(tx)
            }
            // the server refused the request as longer than its context: compacted (with no room, from what is
            // kept word for word) and sent once more
            Err(StreamError::Failed(e)) if a.content.is_empty() && !self.compact_retry && self.model.ctx.is_some() && compact_ui::too_long(&e) => {
                self.compact_retry = true;
                out(&format!("{}· the server says the request is longer than the context ({}): compacting{}\n", dim, cut(&e, 120), r));
                self.prompt_used = self.prompt_used.max(self.model.ctx.unwrap_or(0));
                self.used_len = self.messages.len();
                self.compact_start(compact_ui::Then::Ask, tx)
            }
            Err(StreamError::Failed(e)) if a.sent_tools && a.content.is_empty() && self.mode == Mode::Native && refuses_tools(&e) => {
                // llama-server without --jinja takes no tools in the request: the model writes calls as text
                self.mode = Mode::Text;
                out(&format!("{}· the server takes no tools in the request ({}); the model writes tool calls as text instead{}\n", dim, cut(&e, 120), r));
                self.request(tx)
            }
            // hurairah stopped the answer itself: small work was thought about for too long; asked again, to act
            Err(StreamError::Cancelled) if a.over_thought => {
                self.queue.clear();
                let ck = self.clock(&a);
                self.sum.add(&api::Stats::default(), &ck);
                out(&format!("{}· thought about small work for long ({:.0} s) with nothing written: stopped, and asked to act on it{}\n", dim, ck.writing.unwrap_or(0.0), r));
                crate::debuglog::log("thought long", vec![("chars", Json::Num(a.think.chars().count() as f64))]);
                tools::tail_note(&mut self.messages, &todo::thought_note(&a.think));
                self.act_now = true;
                self.request(tx)
            }
            // hurairah stopped the answer itself: it kept writing the same piece again; dropped, asked again
            Err(StreamError::Cancelled) if a.looped.is_some() => {
                let piece = a.looped.clone().unwrap_or_default();
                self.queue.clear();
                let ck = self.clock(&a);
                self.sum.add(&api::Stats::default(), &ck);
                self.log_loop("text", &piece, "the same piece written again and again in this answer (spaces aside)", if self.backs >= crate::repeat::MAX_BACKS { "the turn ended (the second time)" } else { "the answer was stopped and dropped; asked again with a note" });
                self.go_back("repeat caught · text: the same piece written again and again (spaces aside), so the answer was stopped", &crate::repeat::stream_note(&piece), tx)
            }
            Err(e) => {
                // what the server said, for a worker's report (the main agent decides from it)
                let failure = match &e {
                    StreamError::Failed(t) | StreamError::Lost(t) => t.clone(),
                    StreamError::Cancelled => String::new(),
                };
                match e {
                    StreamError::Cancelled => {
                        self.stopped_request = true;
                        let line = stats_line(&api::Stats::default(), None, &self.clock(&a), None);
                        out(&format!("{}[stopped] {}{}\n\n", dim, line, r));
                    }
                    StreamError::Failed(e) | StreamError::Lost(e) => out(&format!("{}error: {}{}\n\n", red, e, r)),
                }
                self.queue.clear();
                let ck = self.clock(&a);
                self.sum.add(&api::Stats::default(), &ck);
                self.close_cut_turn(&a.content);
                // a worker's chat is set right above; then the main chat comes back with the step's report
                let why = if self.stopped_request { crate::fission::Status::Stopped } else { crate::fission::Status::Failed(format!("{}{}", crate::fission::SERVER_FAILED, cut(failure.trim(), 200))) };
                let back = self.worker_back(None, Some(why));
                // a worker the server failed (not one the user stopped): the main agent decides about its step
                // (retry, revise, skip), as for any step that did not end well, and the steps go on from there
                if let (Some(status), false) = (back, self.stopped_request) {
                    if let Some(dr) = self.drive.take() {
                        self.save();
                        if let Some(s) = self.after_worker(dr, status, tx) {
                            return s;
                        }
                    }
                }
                self.end_jobs();
                self.save();
                Step::Idle
            }
        }
    }

    // /steps: when an answer ends and this request's to-do list has a step open, that step goes to the model
    // as a turn of its own, so it thinks about one part and writes it, then the next. A step it did not mark
    // done itself is done once its turn is over. Ctrl+C stops (an answer that stops starts no next step).
    fn next_step(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        if !self.sw.steps || !self.sw.todo || !(self.todo_new || self.drive.is_some()) {
            self.drive = None;
            return None;
        }
        let (dim, r) = (self.c(DIM), self.c(RESET));
        if let Some(dr) = self.drive.take() {
            let n = dr.n;
            // its last turn ended by itself, but it was the second one after the call limit, nothing was ever written and
            // no program or build was run: that is no done step, whatever a look at a file exited with (a real run's
            // worker read files until its calls were over, answered "nothing written yet", and was reported Completed)
            let mut dr = dr;
            if dr.resumed && !dr.cut && !dr.told && dr.ran && !dr.wrote && !dr.check.as_ref().map(|c| tools::command::runs_or_builds(&c.cmd)).unwrap_or(false) {
                dr.cut = true;
            }
            // the step's turn ended before it was done: one more turn to finish it, from where it stopped (a new
            // turn: the call limit starts again); cut short again, the steps stop and the step stays open
            if dr.cut {
                let i = self.todo.iter().position(|t| t.text == dr.text).unwrap_or(0);
                let total = self.todo.len();
                // it only repeats itself, and its check passed on the files as they are: it is told to end, once; when
                // it repeats itself again it ends here as any step whose check passed (a real run's worker asked for
                // `git status` six times after its tests passed, and the step was reported failed and done again)
                let passed = dr.check.as_ref().filter(|c| dr.looped && !dr.changed && c.passed() && (dr.script_over || tools::command::proves(&c.cmd))).map(|c| c.cmd.clone());
                if let Some(cmd) = passed.filter(|_| n < todo::MAX_STEPS) {
                    if dr.told {
                        out(&format!("{}· step {}/{}: its check passed and it only repeats itself: it ends here{}\n", dim, i + 1, total, r));
                        self.drive = Some(Drive { cut: false, looped: false, ran: true, ..dr });
                        return self.next_step(tx);
                    }
                    out(&format!("{}· step {}/{}: its check passed and it repeats itself: asking it to end{}\n", dim, i + 1, total, r));
                    let prompt = todo::finish_prompt(i, total, &dr.text, &cut(&cmd, 200));
                    self.drive = Some(Drive { n: n + 1, cut: false, looped: false, told: true, resumed: true, ..dr });
                    return Some(self.submit_now(&prompt, tx));
                }
                // it wrote its part (or looked at the result, in a step that only checks) and now only repeats a check
                // script of its own: whether the part works is seen by opening the result, once, and not by that script,
                // which may fail for a mistake of its own, or pass and be run for ever (a real run's two failed steps)
                let own = dr.check.as_ref().filter(|c| dr.looped && tools::command::inline_script(&c.cmd));
                let fails = own.map(|c| !c.passed()).unwrap_or(false);
                let opens = own.is_some() && (dr.wrote || dr.looked && !fails) && !dr.own_script && self.look_at.is_some();
                let script = own.filter(|_| fails && dr.wrote).map(|c| c.tail.clone());
                if opens {
                    out(&format!("{}· step {}/{}: it repeats a check script of its own{}: opening the result instead{}\n", dim, i + 1, total, if fails { " that fails" } else { "" }, r));
                    match self.look_step(Drive { own_script: true, ..dr }, tx) {
                        Ok(s) => return Some(s),
                        Err(back) => dr = *back,
                    }
                }
                // a /fission worker cut short twice (repeats, the call limit): the main agent decides about its step,
                // as for any step that did not end well, so the request does not stop there (a real run's step 1
                // worker repeated itself and the whole request stopped)
                if dr.resumed && n < todo::MAX_STEPS && self.fission.as_ref().map(|f| f.working()).unwrap_or(false) {
                    out(&format!("{}· step {}/{}: its worker was cut short twice: the main agent decides about it{}\n", dim, i + 1, total, r));
                    self.part = None;
                    let none = if dr.wrote { "" } else { ", and it wrote no file" };
                    let why = crate::fission::Status::Failed(format!("its worker's turns were cut short twice (repeats or the call limit){}", none));
                    if let Some(status) = self.worker_back(Some(&dr), Some(why)) {
                        return self.after_worker(dr, status, tx);
                    }
                    return None;
                }
                if dr.resumed || n >= todo::MAX_STEPS {
                    out(&format!("{}· step {}/{} stopped again before it was done: the steps stop here{}\n\n", dim, i + 1, total, r));
                    self.part = None;
                    return None;
                }
                out(&format!("{}· step {}/{}: its turn stopped before it was done, going on with it{}\n", dim, i + 1, total, r));
                let prompt = todo::continue_prompt(i, total, &dr.text) + &todo::continue_note(dr.repeated.as_deref(), dr.wrote) + &script.map(|t| todo::script_note(&cut(&t, 600))).unwrap_or_default();
                self.drive = Some(Drive { n: n + 1, cut: false, looped: false, resumed: true, nudged: false, repeated: None, ..dr });
                return Some(self.submit_now(&prompt, tx));
            }
            // no command ran in this step's turn: the model is asked once to run its check (with commands on)
            if !dr.ran && !dr.asked && self.sw.command.on() && n < todo::MAX_STEPS {
                let i = self.todo.iter().position(|t| t.text == dr.text).unwrap_or(0);
                let total = self.todo.len();
                out(&format!("{}· step {}/{}: no check ran, asking for it{}\n", dim, i + 1, total, r));
                let prompt = todo::check_prompt(i, total, &dr.text);
                self.sum.steps += 1;
                self.drive = Some(Drive { n: n + 1, asked: true, ..dr });
                return Some(self.submit_now(&prompt, tx));
            }
            // a step the plan says shows nothing (its logic) whose only check was a look at the screen: a picture says
            // nothing of rules and sums, so it is asked once for a test that runs its logic without a screen
            if !dr.asked && dr.wrote && self.sw.command.on() && n < todo::MAX_STEPS && self.shows_of(&dr.text).trim().is_empty() && self.look_at.is_some() && dr.check.as_ref().map(|c| tools::look::is_look(&c.cmd)).unwrap_or(false) {
                let i = self.todo.iter().position(|t| t.text == dr.text).unwrap_or(0);
                let total = self.todo.len();
                out(&format!("{}· step {}/{}: its only check was a look at the screen, asking for a test of its logic{}\n", dim, i + 1, total, r));
                let prompt = todo::logic_prompt(i, total, &dr.text);
                self.sum.steps += 1;
                self.drive = Some(Drive { n: n + 1, asked: true, ..dr });
                return Some(self.submit_now(&prompt, tx));
            }
            // its check was cut off (it ran on past the time limit, or a signal ended it): that says nothing of the work.
            // Once more in a form that ends, before the step is called failed for it (a real run's step was reported
            // not completed for a program that has no end, and its work was right)
            let cut_off = dr.check.as_ref().filter(|c| c.code.is_none()).map(|c| c.cmd.clone());
            if let Some(cmd) = cut_off.filter(|_| !dr.unended && self.sw.command.on() && n < todo::MAX_STEPS) {
                let i = self.todo.iter().position(|t| t.text == dr.text).unwrap_or(0);
                let total = self.todo.len();
                out(&format!("{}· step {}/{}: its check did not finish, asking for one that ends{}\n", dim, i + 1, total, r));
                let prompt = todo::unended_prompt(i, total, &dr.text, &cut(&cmd, 200));
                self.drive = Some(Drive { n: n + 1, unended: true, ..dr });
                return Some(self.submit_now(&prompt, tx));
            }
            // calls it was told are wrong still stand in its files: it fixes them before its work is opened
            let wrong = if n < todo::MAX_STEPS { self.miscalls() } else { vec![] };
            if !wrong.is_empty() {
                let i = self.todo.iter().position(|t| t.text == dr.text).unwrap_or(0);
                out(&format!("{}· step {}/{}: {}{}\n", dim, i + 1, self.todo.len(), miscall_line(&wrong), r));
                self.drive = Some(Drive { n: n + 1, looked: false, ..dr });
                return Some(self.submit_now(&todo::miscall_prompt(&wrong), tx));
            }
            // the result is opened as the user does, before anything else is said of the step: not left to the model,
            // which looked in another way (through a server of its own) or not at all
            if !dr.looked {
                match self.look_step(dr, tx) {
                    Ok(s) => return Some(s),
                    Err(back) => dr = *back,
                }
            }
            // /code-reviewer: the step's part (its check has run) is reviewed before it is closed; the fix turns
            // are turns of this step, and the review comes back here once it is over
            if self.part.is_some() {
                self.drive = Some(dr);
                if let Some(s) = self.review_part(tx) {
                    return Some(s);
                }
                let Some(back) = self.drive.take() else { return None };
                return self.close_and_next(back, tx);
            }
            return self.close_and_next(dr, tx);
        }
        // after a turn of the /fission main agent's own, the steps go on where they were
        let n = match self.fission.as_mut() {
            Some(run) => {
                let passed = run.decided(&self.todo);
                let turns = run.turns;
                if let Some(p) = passed {
                    self.look_known.append(&mut self.look_errors);
                    out(&format!("{}· fission: passed over, not completed (its last worker did not end well): {}{}\n", self.c(RED), cut(&p, 100), self.c(RESET)));
                }
                turns
            }
            None => 0,
        };
        self.start_next(n, tx)
    }

    // what the request named that has to come before code: experts not called yet, and named skills not saved yet
    // (with the skills expert not called). Steps' turns and /fission workers are past it.
    fn named_first(&self) -> Vec<String> {
        if self.drive.is_some() || self.fission.as_ref().map(|f| f.working()).unwrap_or(false) {
            return vec![];
        }
        let Some(line) = self.request_line.as_deref() else { return vec![] };
        let mut v: Vec<String> = Vec::new();
        if self.sw.experts {
            for n in crate::experts::mentioned(line) {
                if !self.experts_called.contains(&n) {
                    v.push(format!("the {} expert", n));
                }
            }
        }
        if self.sw.skills && !self.experts_called.iter().any(|n| n == "skills") {
            let miss = crate::skills::missing(self.project_root().as_deref(), &crate::skills::mentioned(line));
            if !miss.is_empty() {
                v.push(format!("the skill{} {} (the skills expert makes {})", if miss.len() == 1 { "" } else { "s" }, miss.join(", "), if miss.len() == 1 { "it" } else { "them" }));
            }
        }
        v
    }

    // /steps with the experts: no plan was made for this request yet (no planner, no to-do list, no step). More code than
    // a small program or change has (past_unplanned) waits for it, whether or not the advisor named the planner
    fn plan_first(&self) -> bool {
        self.sw.steps && self.sw.todo && self.sw.experts && self.drive.is_none() && !self.planner_used && !self.todo_new && !self.listed && !self.plan_only && self.fission.as_ref().map(|f| !f.working()).unwrap_or(true)
    }

    // would this call's code go past what a request writes with no plan?
    fn past_unplanned(&self, call: &Call) -> bool {
        // (what a testing turn or a review's fix turn writes is a test or a repair of work that is there)
        let fixing = self.testing || self.part.as_ref().map(|p| p.round > 0).unwrap_or(false);
        !fixing && self.plan_first() && self.code_written(call).map(|n| self.unplanned + n > todo::UNPLANNED_MOST && !(self.unplanned > 0 && n <= todo::REPAIR_LINES)).unwrap_or(false)
    }

    // the lines of code a write, an edit or a command that writes a file adds; None when it writes no code file. Lines
    // that an edit puts in the place of others are no new ones
    fn code_written(&self, call: &Call) -> Option<usize> {
        let lines = |a: &str| call.arg(a).map(|t| t.lines().count()).unwrap_or(0);
        match call.name.as_str() {
            "write" => call.arg("path").filter(|p| crate::review::diff::is_code(p.trim())).map(|_| lines("content")),
            "edit" => call.arg("path").filter(|p| crate::review::diff::is_code(p.trim())).map(|_| {
                let at = |a: &str| call.json().and_then(|v| v.get(a).and_then(Json::as_f64)).map(|n| n as usize);
                let gone = at("start").zip(at("end")).map(|(s, e)| (e + 1).saturating_sub(s)).unwrap_or(lines("old"));
                lines("new").saturating_sub(gone)
            }),
            "command" => tools::write::writes_code(&call.arg("cmd")?, &std::env::current_dir().unwrap_or_default()).map(|_| lines("cmd")),
            _ => None,
        }
    }

    // code written outside a step, before there is a list
    fn count_unplanned(&mut self, call: &Call) {
        if self.drive.is_none() && !self.listed {
            self.unplanned += self.code_written(call).unwrap_or(0);
        }
    }

    // /steps: the plan was saved outside a step and no step runs yet: the planning answer is closing
    fn plan_closing(&self) -> bool {
        self.plan_only && self.drive.is_none() && self.fission.as_ref().map(|f| !f.working()).unwrap_or(true)
    }

    // the request is being planned: the planner's instructions are in, and there is no step yet
    fn planning(&self) -> bool {
        self.sw.steps && self.sw.todo && self.planner_used && !self.listed && !self.testing && self.drive.is_none() && !self.fission.as_ref().map(|f| f.working()).unwrap_or(false)
    }

    // the planner's instructions, with how a page or a window is looked at here: a planner that did not know of it went
    // looking for a browser of its own to install
    fn planner_text(&self) -> String {
        let look = if self.sw.command.on() { tools::look::note() } else { String::new() };
        let p = crate::fission::planner(self.fission_on());
        if look.is_empty() { p } else { format!("{}

{}", p, look) }
    }

    // /steps: the planner was brought in for this request but the answer ended with no to-do list (a model can
    // follow the plan in its head and write everything at once): one turn asks for the list, so the work then
    // goes one step at a time. Once per request.
    fn plan_turn(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        // `listed`, not todo_new: the testing turn sets todo_new back, and a list made and gone through is a list
        if !self.sw.steps || !self.sw.todo || !(self.planner_used || self.planner_named) || self.plan_asked || self.listed || self.todo_new || self.drive.is_some() {
            return None;
        }
        // the work was small and is written: no steps to go through (its review and its testing turn come next)
        if (1..=todo::UNPLANNED_MOST).contains(&self.unplanned) {
            return None;
        }
        self.plan_asked = true;
        out(&format!("{}· the planner was used but no to-do list was written: asking for it, so the work goes one step at a time{}\n", self.c(DIM), self.c(RESET)));
        Some(self.submit_now(&todo::plan_prompt(), tx))
    }

    // a new plan that does not say how its result is opened, or shows nothing in its first steps (asked for once)
    fn open_missing(&self, call: &Call, items: &[todo::Item]) -> Option<String> {
        if !self.sw.command.on() || !tools::look::can() {
            return None;
        }
        let request = self.request_line.as_deref().unwrap_or("");
        let said = open_said(call);
        if let Some(page) = said.as_deref().filter(|_| !self.disk_asked).and_then(|t| tools::look::against(request, t)) {
            return Some(todo::against_note(&page, said.as_deref().unwrap_or("")));
        }
        if let Some(note) = self.modules_from_disk(items) {
            return Some(note);
        }
        if self.open_asked {
            return None;
        }
        todo::open_note(items, self.opened_as(said).or_else(|| self.look_at.clone()).as_deref())
    }

    // the page the request opens from disk is written with module files, and the plan leaves it so
    fn modules_from_disk(&self, items: &[todo::Item]) -> Option<String> {
        let (page, _) = tools::look::from_disk(self.request_line.as_deref()?).filter(|p| p.1 && !self.disk_asked)?;
        std::fs::read_to_string(&page).ok().filter(|t| tools::look::loads_modules(t)).and_then(|_| todo::module_note(items, &page))
    }

    // How the result is opened: as the plan says, but the user's own word goes first (a page they open from disk is
    // never looked at through a server)
    fn opened_as(&self, said: Option<String>) -> Option<String> {
        match tools::look::from_disk(self.request_line.as_deref().unwrap_or("")) {
            Some((page, true)) if said.as_deref().map(|s| tools::look::command(s, "x").is_none() || !s.ends_with(page.rsplit('/').next().unwrap_or(&page)) || s.starts_with("http")).unwrap_or(true) => Some(page),
            _ => said,
        }
    }

    // Open the result after a step's turn, on a thread of its own (looked() goes on from what it shows). Err: nothing
    // to open, or no command may run: the step goes on.
    fn look_step(&mut self, dr: Drive, tx: &Sender<Ev>) -> Result<Step, Box<Drive>> {
        let shows = self.shows_of(&dr.text);
        let at = self.look_at.clone().filter(|_| self.sw.command.on() && (!self.asks() || self.commands_ok) && dr.n < todo::MAX_STEPS);
        let Some((at, cmd)) = at.and_then(|t| tools::look::command(&t, &look_picture()).map(|c| (t, c))) else { return Err(Box::new(dr)) };
        // no file or server there yet is only wrong for a step that was to show something
        if shows.is_empty() && !tools::look::there(&at) {
            return Err(Box::new(dr));
        }
        self.drive = Some(dr);
        Ok(self.open_result(LOOK_STEP, at, cmd, tx))
    }

    // the look itself, on a thread of its own: its report comes back as the tool `name`
    fn open_result(&mut self, name: &str, at: String, cmd: String, tx: &Sender<Ev>) -> Step {
        let call = Call { id: "look".into(), name: name.into(), args: at.clone() };
        let cancel = Arc::new(AtomicBool::new(false));
        let (c, tx, call2, at2) = (cancel.clone(), tx.clone(), call.clone(), at.clone());
        thread::spawn(move || {
            let text = if !tools::look::there(&at2) {
                format!("look: there is no program or page at {}", at2)
            } else {
                match tools::command::run(&cmd, Duration::from_secs(60), &c) {
                    Ok(ran) => ran.output,
                    Err(e) => format!("look: {}", e),
                }
            };
            let text = if c.load(Ordering::Relaxed) { STOPPED_LOOK.to_string() } else { text };
            let _ = tx.send(Ev::ToolEnd(call2, text, String::new()));
        });
        let t = ToolRun { call, what: format!("opening {} as the user does", cut(&at, 60)), started: Instant::now(), cancel };
        self.tool_status(&t);
        Step::Tool(t)
    }

    // How the result of this request is opened, when a test says that it works: as the plan says, else the page that the
    // changed files belong to (from disk, or at the address it was opened at when it cannot run from there)
    fn result_at(&self) -> Option<String> {
        if let Some(t) = &self.look_at {
            if tools::look::there(t) {
                return Some(t.clone());
            }
            // its server is not running any more
            if t.contains("://") && !t.starts_with("file:") {
                return None;
            }
        }
        let root = self.project_root()?;
        let now: Vec<(String, String)> = self.index.iter().map(|f| (f.path.clone(), f.hash.clone())).collect();
        let web: Vec<String> = changed_files(&self.at_start, &now).into_iter().filter(|p| tools::look::web_file(p)).collect();
        let texts: Vec<(String, String)> = self.index.iter().filter(|f| !web.is_empty() && tools::look::is_page(&f.path) && tools::look::web_file(&f.path)).filter_map(|f| std::fs::read_to_string(root.join(&f.path)).ok().map(|t| (f.path.clone(), t))).collect();
        let (page, text) = tools::look::page_of(&web, &texts)?;
        let served = self.last_page.clone().filter(|p| p.starts_with("http") && (p.ends_with('/') || p.ends_with(&format!("/{}", page))) && tools::look::there(p));
        let own: Vec<String> = web.iter().filter(|p| !tools::look::is_page(p)).filter_map(|p| std::fs::read_to_string(root.join(p)).ok()).collect();
        if served.is_some() || tools::look::loads_modules(text) || std::iter::once(text).chain(own.iter().map(|t| t.as_str())).any(tools::look::needs_server) {
            return served;
        }
        let at = root.join(page);
        let cwd = std::env::current_dir().unwrap_or_default();
        Some(at.strip_prefix(&cwd).map(|p| p.to_path_buf()).unwrap_or(at).to_string_lossy().to_string())
    }

    // A message that says something is wrong: the page is opened as the user does, and the calls in the files it loads are
    // checked against the libraries' own definitions, before the model starts. (Two real turns of 48 calls went on
    // searching a library's minified file for the cause of a black page: one never opened it, and neither saw the one call
    // that was wrong.) None: there is nothing to look at.
    fn look_before(&mut self, line: &str, tx: &Sender<Ev>) -> Option<Step> {
        if !tools::look::speaks_of_fault(line) {
            return None;
        }
        let root = self.project_root()?;
        let texts: Vec<(String, String)> = self.index.iter().filter(|f| tools::look::web_file(&f.path)).filter_map(|f| std::fs::read_to_string(root.join(&f.path)).ok().map(|t| (f.path.clone(), t))).collect();
        let pages: Vec<(String, String)> = texts.iter().filter(|f| tools::look::is_page(&f.0)).cloned().collect();
        let all: Vec<String> = pages.iter().map(|p| p.0.clone()).collect();
        let cwd = std::env::current_dir().unwrap_or_default();
        let near = |p: &str| root.join(p).strip_prefix(&cwd).map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|_| root.join(p).to_string_lossy().to_string());
        // the page the message names, else the project's own (its index.html, or the only one there is)
        let named = tools::look::from_disk(line).and_then(|(p, sure)| pages.iter().find(|x| near(&x.0) == p.trim_start_matches("./") || x.0 == p).map(|x| (x.0.clone(), sure)));
        let main = || tools::look::page_of(&all, &pages).filter(|p| all.len() == 1 || p.0.rsplit('/').next() == Some("index.html")).map(|p| (p.0.to_string(), false));
        let page = named.or_else(main);
        let of = match &page {
            Some((p, _)) => tools::look::loads(p, &texts),
            None => texts.iter().map(|t| t.0.clone()).take(200).collect(),
        };
        // how it is opened: at the address the message gives, or from disk when it can run from there or the user does so
        let served = tools::look::local_address(line).filter(|a| tools::look::there(a));
        let low = line.to_lowercase();
        let server = ["server", "localhost", "127.0.0.1", "سيرفر", "خادم"].iter().any(|w| low.contains(w)) && tools::look::from_disk(line).is_none();
        let disk = page.filter(|(_, sure)| *sure || !server && !texts.iter().filter(|t| of.contains(&t.0)).any(|t| tools::look::needs_server(&t.1) || tools::look::is_page(&t.0) && tools::look::loads_modules(&t.1))).map(|p| near(&p.0));
        let may = self.sw.command.on() && (!self.asks() || self.commands_ok) && tools::look::can();
        let open = served.or(disk).filter(|_| may).and_then(|at| tools::look::command(&at, &look_picture()).map(|c| (at, c)));
        if open.is_none() && of.is_empty() {
            return None;
        }
        let files: Vec<String> = self.index.iter().map(|f| f.path.clone()).collect();
        let (at, cmd) = open.unwrap_or_default();
        let call = Call { id: "look".into(), name: BEFORE.into(), args: at.clone() };
        let cancel = Arc::new(AtomicBool::new(false));
        let (c, tx, call2, shelf, web) = (cancel.clone(), tx.clone(), call.clone(), self.libs.clone(), self.sw.search);
        thread::spawn(move || {
            let (late, over) = (AtomicBool::new(false), AtomicBool::new(false));
            let (report, calls) = thread::scope(|s| {
                // a library that does not come in time is left out: the message waits for this
                s.spawn(|| {
                    let t = Instant::now();
                    while !over.load(Ordering::Relaxed) {
                        if c.load(Ordering::Relaxed) || t.elapsed() > Duration::from_secs(25) {
                            late.store(true, Ordering::Relaxed);
                        }
                        thread::sleep(Duration::from_millis(50));
                    }
                });
                let check = s.spawn(|| {
                    let cache = crate::session::home().join("libs");
                    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shelf.lock().unwrap_or_else(|e| e.into_inner()).check(&root, &files, &of, &cache, web, &late))).unwrap_or_default();
                    over.store(true, Ordering::Relaxed);
                    got
                });
                let report = if cmd.is_empty() {
                    String::new()
                } else {
                    match tools::command::run(&cmd, Duration::from_secs(60), &c) {
                        Ok(ran) => ran.output,
                        Err(e) => format!("look: {}", e),
                    }
                };
                (report, check.join().unwrap_or_default())
            });
            let report = if c.load(Ordering::Relaxed) { STOPPED_LOOK.to_string() } else { report };
            let _ = tx.send(Ev::ToolEnd(call2, report, calls.join("\n")));
        });
        self.waiting = Some(line.to_string());
        let what = if at.is_empty() { "checking the calls in the files".to_string() } else { format!("opening {} as the user does", cut(&at, 60)) };
        let t = ToolRun { call, what, started: Instant::now(), cancel };
        self.tool_status(&t);
        Some(Step::Tool(t))
    }

    // that look is over: the message goes, with what was seen beside it
    fn looked_before(&mut self, at: &str, report: &str, calls: &str, tx: &Sender<Ev>) -> Step {
        use tools::look::Seen;
        let (dim, r) = (self.c(DIM), self.c(RESET));
        let line = self.waiting.take().unwrap_or_default();
        if report == STOPPED_LOOK {
            self.stopped_request = true;
            out(&format!("{}your message was not sent; send it again to go on{}\n\n", dim, r));
            return Step::Idle;
        }
        let mut opened = "";
        if !at.is_empty() {
            let seen = tools::look::judge(report, true, false, &[], &[]);
            self.stands(&seen, at);
            self.drew |= seen == Seen::Fine(true);
            self.last_page = tools::look::opened(report);
            crate::debuglog::log("look before", vec![("at", Json::str(at)), ("seen", Json::str(&format!("{:?}", seen))), ("calls", Json::str(calls))]);
            let t = match &seen {
                Seen::Bad(why, _) => why.clone(),
                Seen::Fine(true) => "it shows something and reports no error".into(),
                Seen::Fine(false) => "it reports no error".into(),
                Seen::Unknown(why) => format!("no look was taken ({})", why.trim_start_matches("look: ")),
            };
            out(&format!("{}· opened {} before the work: {}{}\n", dim, cut(at, 60), cut(&t, 200), r));
            // a look that could not be taken says nothing of the page
            opened = if matches!(seen, Seen::Unknown(_)) { "" } else { at };
        }
        if !calls.is_empty() {
            let n = calls.lines().count();
            out(&format!("{}· checked the calls in the files: {} against the library's own definition{}\n", dim, n, r));
        }
        let sources = self.libs.lock().unwrap_or_else(|e| e.into_inner()).sources();
        if !(opened.is_empty() && calls.is_empty() && sources.is_empty()) {
            self.before = Some(tools::look::before_note(opened, report, calls, &sources));
        }
        let s = self.send_first(&line, tx);
        if matches!(s, Step::Answering(_)) {
            self.started();
        }
        s
    }

    // A test's answer says that the work works: hurairah opens the result itself before it believes that, unless a look
    // since the last change showed it (a real run's last look showed a black page and its error; the files were changed
    // after it and never opened again, the answer said "works", and the request ended as done)
    fn prove(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        if self.sight || !self.sw.command.on() || self.asks() && !self.commands_ok || !tools::look::can() {
            return None;
        }
        let _ = self.refresh_index();
        let at = self.result_at()?;
        // the work is also used the way the user uses it, where the look can play here: keys and clicks from the plan, or
        // the ones most work answers to (a real game's start screen passed every look and broke at the first key)
        let cmd = if tools::look::can_play() {
            tools::look::command_play(&at, &look_picture(), self.play_input.as_deref().unwrap_or(""))?
        } else {
            tools::look::command(&at, &look_picture())?
        };
        Some(self.open_result(PROVE, at, cmd, tx))
    }

    // what a look says of the page: its error is kept for the summary of a compacted chat
    fn stands(&mut self, seen: &tools::look::Seen, at: &str) {
        match seen {
            tools::look::Seen::Bad(why, errors) if !errors.is_empty() => self.fault = Some(format!("{}: {}", cut(at, 100), cut(why, 300))),
            tools::look::Seen::Fine(true) => self.fault = None,
            _ => {}
        }
    }

    // that look's report is there
    fn proved(&mut self, at: &str, report: &str, tx: &Sender<Ev>) -> Step {
        if report == STOPPED_LOOK {
            self.stopped_request = true;
            self.end_jobs();
            self.save();
            return Step::Idle;
        }
        let seen = tools::look::judge(report, tools::look::is_page(at), self.drew, &[], &[]);
        self.stands(&seen, at);
        crate::debuglog::log("prove", vec![("at", Json::str(at)), ("seen", Json::str(&format!("{:?}", seen)))]);
        let (bad, t) = match &seen {
            tools::look::Seen::Bad(why, _) => (true, why.clone()),
            tools::look::Seen::Fine(true) => (false, "it shows something and reports no error".into()),
            tools::look::Seen::Fine(false) => (false, "it reports no error".into()),
            tools::look::Seen::Unknown(why) => (false, format!("no look was taken ({})", why.trim_start_matches("look: "))),
        };
        out(&format!("{}· tests: opened {}: {}{}\n", self.c(if bad { RED } else { DIM }), cut(at, 60), cut(&t, 200), self.c(RESET)));
        if bad {
            self.result = Some(Some(format!("fails - {} was opened as the user does, after the last change: {}", at, t)));
            self.report = Some(report.to_string());
        } else {
            // (opened once is enough, but only a picture that shows something takes back a blank one)
            self.sight = true;
            self.blank &= seen != tools::look::Seen::Fine(true);
            self.result = Some(None);
        }
        self.after_answer(tx)
    }

    // what the plan says must be seen when this step is done
    fn shows_of(&self, step: &str) -> String {
        self.todo.iter().find(|t| t.text == step).map(|t| t.shows.clone()).unwrap_or_default()
    }

    // what a report says of this step's work, by what the plan says is seen after it
    fn judged(&self, report: &str, step: &str) -> tools::look::Seen {
        let (shows, later) = (self.shows_of(step), todo::later_files(&self.todo, step));
        if tools::look::stays_blank(&shows) {
            let report = tools::look::without_missing(report, &todo::named_later(&self.todo, step));
            return tools::look::judge(&report, false, false, &later, &self.look_known);
        }
        tools::look::judge(report, tools::look::visible(&shows), self.drew, &later, &self.look_known)
    }

    // The picture after a step's turn is there: the step goes on when it is right, gets a turn to fix what is wrong or
    // to compare the picture with what it was to show, and does not end well when it still does not work after those.
    fn looked(&mut self, report: &str, tx: &Sender<Ev>) -> Step {
        use tools::look::Seen;
        let Some(dr) = self.drive.take() else { return self.after_answer(tx) };
        if report == STOPPED_LOOK {
            self.stopped_request = true;
            self.end_jobs();
            self.save();
            return Step::Idle;
        }
        let (i, total) = (self.todo.iter().position(|t| t.text == dr.text).unwrap_or(0), self.todo.len());
        let (at, shows) = (self.look_at.clone().unwrap_or_default(), self.shows_of(&dr.text));
        let cmd = tools::look::command(&at, &tools::look::picture()).unwrap_or_default();
        let seen = self.judged(report, &dr.text);
        match &seen {
            Seen::Fine(true) => self.sight = true,
            Seen::Bad(..) => self.sight = false,
            _ => {}
        }
        self.stands(&seen, &self.look_at.clone().unwrap_or_default());
        let say = |s: &Repl, bad: bool, t: &str| out(&format!("{}· step {}/{}: opened {}: {}{}\n", s.c(if bad { RED } else { DIM }), i + 1, total, cut(&at, 60), cut(t, 200), s.c(RESET)));
        // opened because it kept running a check script of its own: only a picture with something in it speaks for the step
        if dr.cut {
            if let Seen::Fine(true) = seen {
                self.drew = true;
                self.still_blank = false;
                say(self, false, "it shows something and reports no error");
                let fault = dr.check.as_ref().filter(|c| !c.passed()).map(|c| cut(&c.tail, 600));
                let prompt = todo::script_prompt(i, total, &dr.text, &at, &shows, fault.as_deref(), report);
                let check = crate::fission::Check { cmd: format!("open {} as the user does", at), code: Some(0), tail: String::new() };
                self.drive = Some(Drive { n: dr.n + 1, check: Some(check), firm: false, script_over: true, changed: false, looked: true, compared: true, cut: false, looped: false, resumed: true, repeated: None, ..dr });
                return self.submit_now(&prompt, tx);
            }
            if !matches!(seen, Seen::Bad(..)) {
                self.drive = Some(dr);
                return self.after_answer(tx);
            }
        }
        let dr = match seen {
            Seen::Bad(why, errors) => {
                say(self, true, &why);
                self.look_errors = errors;
                if dr.look_fixes < MAX_LOOK_FIXES && dr.n < todo::MAX_STEPS {
                    let prompt = todo::look_prompt(i, total, &dr.text, &at, &shows, Some(&why), report, &cmd);
                    self.drive = Some(Drive { n: dr.n + 1, look_fixes: dr.look_fixes + 1, compared: true, cut: false, looped: false, resumed: false, repeated: None, ..dr });
                    return self.submit_now(&prompt, tx);
                }
                // nothing was ever drawn yet and steps that show more are still to come: the picture may need them (a plan
                // can name too early what is seen). They are told, and the last of them does not pass blank
                let more = self.todo.iter().filter(|t| !t.done && t.text != dr.text).any(|t| tools::look::visible(&t.shows));
                if self.look_errors.is_empty() && !self.drew && more {
                    self.still_blank = true;
                    self.drive = Some(Drive { looked: true, ..dr });
                    return self.after_answer(tx);
                }
                // still so after its turns: the step did not end well, whatever its own check said
                self.part = None;
                if !self.fission_on() {
                    self.look_known.append(&mut self.look_errors);
                }
                let check = crate::fission::Check { cmd: format!("open {} as the user does", at), code: Some(1), tail: why };
                Drive { check: Some(check), firm: true, looked: true, cut: false, ..dr }
            }
            Seen::Unknown(why) => {
                say(self, false, &format!("no look was taken ({})", why));
                Drive { looked: true, ..dr }
            }
            Seen::Fine(drawn) => {
                self.drew |= drawn;
                self.still_blank &= !drawn;
                say(self, false, if drawn { "it shows something and reports no error" } else { "no error, nothing drawn yet" });
                // (after the last step the testing turn comes, which opens the result and goes through the request: the
                // same comparison twice in a row was a turn of minutes for each request)
                let tested_next = self.sw.tests && self.sw.map_here && !self.tested && !self.todo.iter().any(|t| !t.done && t.text != dr.text);
                if drawn && tools::look::visible(&shows) && !dr.compared && !tested_next && dr.n < todo::MAX_STEPS {
                    let prompt = todo::look_prompt(i, total, &dr.text, &at, &shows, None, report, &cmd);
                    let mut dr = dr;
                    dr.look_is_right();
                    self.drive = Some(Drive { n: dr.n + 1, looked: true, compared: true, ..dr });
                    return self.submit_now(&prompt, tx);
                }
                let mut dr = Drive { looked: true, ..dr };
                dr.look_is_right();
                dr
            }
        };
        self.drive = Some(dr);
        self.after_answer(tx)
    }

    // An answer is over (or the look after a step's turn): the next step goes, then the turns that review, run and test
    // the work; with nothing left the request is over.
    fn after_answer(&mut self, tx: &Sender<Ev>) -> Step {
        if let Some(s) = self.next_step(tx) {
            return s;
        }
        // the planning answer is over and no step came of it (the list was only marked done): the turns
        // after it, the testing turns first of all, are no planning and keep their tools
        self.plan_only = false;
        if let Some(s) = self.miscall_turn(tx) {
            return s;
        }
        // /code-reviewer with no step driving the work: the answer's changes are reviewed
        if self.drive.is_none() {
            if let Some(s) = self.review_part(tx) {
                return s;
            }
        }
        if let Some(s) = self.run_turn(tx) {
            return s;
        }
        if let Some(s) = self.test_turn(tx) {
            return s;
        }
        if let Some(s) = self.result_turn(tx) {
            return s;
        }
        self.end_jobs();
        if let Some(s) = self.fact_after(tx) {
            return s;
        }
        Step::Idle
    }

    // The calls that are surely wrong in the files as they are now, each said once in a request. Only files whose new text
    // held one are read again.
    fn miscalls(&mut self) -> Vec<String> {
        let Some(root) = self.project_root().filter(|_| !self.miscalled.is_empty()) else { return vec![] };
        let mut files: Vec<String> = self.index.iter().map(|f| f.path.clone()).collect();
        let at: Vec<String> = self.miscalled.iter().filter_map(|p| p.strip_prefix(&root).ok()).map(|p| p.to_string_lossy().to_string()).collect();
        files.extend(at.iter().filter(|p| !self.index.iter().any(|f| &f.path == *p)).cloned());
        let shelf = self.libs.clone();
        let shelf = shelf.lock().unwrap_or_else(|e| e.into_inner());
        let all: Vec<String> = at.iter().flat_map(|p| shelf.wrong(&root, &files, tools::libs::family(p), std::slice::from_ref(p))).collect();
        all.into_iter().filter(|l| self.miscalls_told.insert(l.clone())).collect()
    }

    // the same for an answer with no step driving it
    fn miscall_turn(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        let wrong = if self.drive.is_none() { self.miscalls() } else { vec![] };
        if wrong.is_empty() {
            return None;
        }
        out(&format!("{}· {}{}\n", self.c(DIM), miscall_line(&wrong), self.c(RESET)));
        Some(self.submit_now(&todo::miscall_prompt(&wrong), tx))
    }

    // What a tool call says of the result: a change makes the last look at it old, and a look at a page says what stands
    fn seen_by(&mut self, call: &Call, text: &str) {
        use tools::look::Seen;
        if matches!(call.name.as_str(), "write" | "edit") {
            self.sight = false;
        }
        if call.name != "command" {
            return;
        }
        let cmd = call.arg("cmd").unwrap_or_default();
        self.sight &= !tools::command::may_change(&cmd) || tools::look::is_look(&cmd);
        let Some(page) = tools::look::opened(text).filter(|p| tools::look::takes_look(&cmd) && !p.split('/').any(|d| d.len() > 1 && d.starts_with('.'))) else { return };
        let whole = self.look_at.is_none() || tools::look::same(&cmd, text, &self.look_at);
        let seen = tools::look::judge(text, true, self.drew, &[], &[]);
        self.stands(&seen, &page);
        match seen {
            Seen::Bad(..) => self.sight = false,
            Seen::Fine(true) => {
                // with no plan that says how it is opened: only the page itself, not one made to test it
                self.sight = whole && (self.look_at.is_some() || self.result_at().map(|t| page.ends_with(t.trim_start_matches("./"))).unwrap_or(false));
            }
            _ => {}
        }
        self.last_page = Some(page);
    }

    // the step's own look counts when it opened the result as the user does (not a server's address of the same page) and
    // it was right: hurairah does not take it again
    fn own_look(&mut self, cmd: &str, text: &str) {
        let Some(at) = self.look_at.clone().filter(|_| tools::look::takes_look(cmd) && tools::look::same(cmd, text, &self.look_at)) else { return };
        let Some(step) = self.drive.as_ref().map(|d| d.text.clone()) else { return };
        let seen = self.judged(text, &step);
        crate::debuglog::log("own look", vec![("at", Json::str(&at)), ("seen", Json::str(&format!("{:?}", seen)))]);
        if let tools::look::Seen::Fine(drawn) = seen {
            self.drew |= drawn;
            if let Some(d) = self.drive.as_mut() {
                d.looked = true;
                d.compared = true;
                d.look_is_right();
            }
        }
    }

    // /steps: the step that was given is done; the next open one goes
    fn close_and_next(&mut self, dr: Drive, tx: &Sender<Ev>) -> Option<Step> {
        if let Some(status) = self.worker_back(Some(&dr), None) {
            return self.after_worker(dr, status, tx);
        }
        if todo::close(&mut self.todo, &dr.text) {
            out(&format!("{}· step done: {}{}\n", self.c(DIM), cut(&dr.text, 80), self.c(RESET)));
        }
        self.start_next(dr.n, tx)
    }

    // /fission: a worker's step is over and its report is in the main chat. A completed step is closed, and after
    // every few the main agent checks that the parts fit; a step that did not end well stays open and the main
    // agent decides about it (retry, revise, skip), until it has had its tries. The main agent's turns are turns of
    // the main chat with no step driving them; the steps go on after them (next_step).
    fn after_worker(&mut self, dr: Drive, status: crate::fission::Status, tx: &Sender<Ev>) -> Option<Step> {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        let run = self.fission.as_mut()?;
        run.turns = dr.n;
        let tries = run.tried(&dr.text, &status);
        if status.ok() {
            todo::close(&mut self.todo, &dr.text);
            let run = self.fission.as_mut()?;
            run.since_check += 1;
            if run.since_check >= crate::fission::CHECK_EVERY && todo::next_open(&self.todo).is_some() {
                run.since_check = 0;
                out(&format!("{}· fission: {} steps done, the main agent checks that the parts fit{}\n", dim, crate::fission::CHECK_EVERY, r));
                return Some(self.main_turn(&crate::fission::review_prompt(), None, tx));
            }
            return self.start_next(dr.n, tx);
        }
        if tries >= crate::fission::MAX_TRIES {
            out(&format!("{}· fission: the step had {} workers and still did not end well: the main agent passes over it or stops{}\n", dim, tries, r));
            return Some(self.main_turn(&crate::fission::last_prompt(), Some(dr.text), tx));
        }
        let doubt = self.fission.as_ref().map(|f| f.doubt(&dr.text)).unwrap_or(false);
        out(&format!("{}· fission: the main agent decides about the step (try {} of {}){}\n", dim, tries, crate::fission::MAX_TRIES, r));
        Some(self.main_turn(&crate::fission::failed_prompt(tries, doubt), Some(dr.text), tx))
    }

    // /fission: a step had all its tries: the steps stop on it
    fn no_more_tries(&self, tries: usize) {
        out(&format!("{}· fission: the step had {} workers and still did not end well: the steps stop here (see .hurairah/Fission.md){}\n\n", self.c(RED), tries, self.c(RESET)));
    }

    // a turn of the main agent's own, in the main chat; `deciding`: the step it decides about (it may mark it done)
    fn main_turn(&mut self, prompt: &str, deciding: Option<String>, tx: &Sender<Ev>) -> Step {
        if let Some(run) = self.fission.as_mut() {
            run.deciding = deciding;
        }
        // the main agent writes no code in these turns, so there is no part to review
        self.part = None;
        self.drive = None;
        self.submit_now(prompt, tx)
    }

    // /steps: the next open step goes to the model (n: the turns the steps had so far)
    fn start_next(&mut self, n: usize, tx: &Sender<Ev>) -> Option<Step> {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        let i = todo::next_open(&self.todo)?;
        if n >= todo::MAX_STEPS {
            out(&format!("{}· {} steps for one request is the most: stopped here{}\n\n", dim, todo::MAX_STEPS, r));
            self.part = None;
            return None;
        }
        let text = self.todo[i].text.clone();
        let total = self.todo.len();
        // a step in the place of one that had all its tries (split, or said in other words) gets no new ones
        let failed = self.fission.as_ref().map(|f| f.failed_of(&text)).unwrap_or(0);
        if failed >= crate::fission::MAX_TRIES {
            // it was passed over and the main agent's list has it open again (its report says Failed): it stays
            // passed over, and the steps after it still go on
            if self.fission.as_ref().map(|f| f.passed.contains(&text)).unwrap_or(false) && todo::close(&mut self.todo, &text) {
                out(&format!("{}· fission: step {}/{} stays passed over, it had all its tries: {}{}\n", dim, i + 1, total, cut(&text, 100), r));
                return self.start_next(n, tx);
            }
            self.no_more_tries(failed);
            self.part = None;
            return None;
        }
        out(&format!("{}· step {}/{}: {}{}\n", dim, i + 1, total, cut(&text, 100), r));
        self.sum.steps += 1;
        self.drive = Some(Drive { text: text.clone(), n: n + 1, ran: false, asked: false, unended: false, cut: false, resumed: false, looped: false, own_script: false, script_over: false, told: false, changed: false, wrote: false, unchecked: 0, looked: false, compared: false, look_fixes: 0, nudged: false, repeated: None, firm: false, check: None });
        // the rewrite guard counts each step's edits on their own
        self.touched.clear();
        self.libs.lock().unwrap_or_else(|e| e.into_inner()).told.clear();
        self.plan_only = false;
        self.part_start(&text);
        // a fix step: its errors and only the lines around them, as they are now
        let known: Vec<tools::errors::Error> = self.fix_known.iter().map(|(e, _)| e.clone()).collect();
        let errs = tools::errors::in_step(&text, &known);
        if !errs.is_empty() {
            if let (Some(cut), Some(p)) = (self.fix_part.take(), self.part.as_mut()) {
                p.snap = cut.snap;
            }
            let cwd = std::env::current_dir().unwrap_or_default();
            let cmd = self.fix_known.iter().find(|(e, _)| e == errs[0]).map(|(_, c)| c.clone()).unwrap_or_default();
            let mut snips = Vec::new();
            let mut shown: Vec<&tools::errors::Error> = Vec::new();
            for e in &errs {
                // an error close to one already shown is in its lines
                if !shown.iter().any(|x| x.file == e.file && x.line.abs_diff(e.line) <= tools::errors::AROUND) {
                    snips.push(tools::errors::snippet(&cwd, e));
                    shown.push(e);
                }
            }
            let fix = tools::errors::fix_prompt(i, total, &text, &errs, &snips, &cmd);
            return Some(self.step_submit(i, total, Some(fix), tx));
        }
        Some(self.step_submit(i, total, None, tx))
    }

    // A step goes to the model: as a turn of the chat, or with /fission as a worker with messages of its own (the
    // shared prefix, then its task). `fix`: a fix step's own message (its errors and their lines), which a worker
    // gets in place of the task message.
    fn step_submit(&mut self, i: usize, total: usize, fix: Option<String>, tx: &Sender<Ev>) -> Step {
        let item = self.todo[i].clone();
        // the files later steps create: left to them (a worker for step 1 also wrote step 2's main.c)
        let later = todo::later_files(&self.todo, &item.text);
        let later = if later.is_empty() || fix.is_some() { String::new() } else { format!("\nFiles that later steps create (leave them to those steps; read them only if they exist): {}.", later.join(", ")) };
        // how the result is opened, and what this step must show there
        let seen = self.look_at.as_ref().filter(|_| self.sw.command.on()).and_then(|t| tools::look::command(t, &tools::look::picture()).map(|c| todo::shows_note(t, &item.shows, &c))).unwrap_or_default();
        let seen = if self.still_blank && !seen.is_empty() { format!("{}\nNothing has been drawn there so far, though an earlier step was to show something: find out why first (log the values the picture depends on), its fault may be in that step's code.", seen) } else { seen };
        // (a source still being fetched is not waited for)
        let seen = seen + &self.libs.try_lock().map(|l| l.sources()).unwrap_or_default();
        if !self.fission_on() {
            let prompt = fix.unwrap_or_else(|| todo::step_prompt(i, total, &item.text) + &later + &seen);
            return self.submit_now(&prompt, tx);
        }
        if self.fission.is_none() {
            let prefix = self.worker_prefix();
            self.fission = Some(crate::fission::Run::new(prefix));
            self.pin_prefix();
        }
        let request = self.request_line.clone().unwrap_or_default();
        let run = self.fission.as_mut().expect("made above");
        let doubt = if run.doubt(&item.text) { crate::fission::doubt_note() } else { String::new() };
        let task = fix.unwrap_or_else(|| crate::fission::task_prompt(i, total, &item, &request, &run.reports) + &later + &seen) + &doubt;
        // the main chat waits; the worker starts with the shared prefix alone
        run.main = Some((std::mem::take(&mut self.messages), self.prompt_used));
        // the files as they are now, to say what the step changed (the reviewer's snapshot when it took one)
        let snap = self.part.as_ref().map(|p| p.snap.clone()).or_else(|| self.project_root().map(|r| crate::review::diff::take(&r)));
        let open_before = self.sum.left;
        let run = self.fission.as_mut().expect("made above");
        run.current = Some(crate::fission::Current { i, total, text: item.text.clone(), context: item.context.clone(), snap, open_before });
        self.messages = vec![msg("system", &run.prefix.system)];
        self.prompt_used = 0;
        self.used_len = 0;
        self.worker_archive.clear();
        self.compacted_at = None;
        // another worker's calls are not this one's: a call it repeats is new to it
        self.repeats.clear();
        self.submit_now(&task, tx)
    }

    // /fission on BadPolyStrata: what the server says it had cached shows whether it read again what it should have
    // kept: a worker's first request should go on from the pinned prefix, and the main chat's first request after
    // the workers from where it was. A read again costs only time (a server goes on from a cached state only when
    // its tokens are the request's own, so nothing of one chat reaches another), so it is said and the work goes on.
    fn check_cache(&mut self, stats: &api::Stats) {
        if !self.strata() {
            return;
        }
        let (dim, r) = (self.c(DIM), self.c(RESET));
        let working = self.fission.as_ref().map(|f| f.working()).unwrap_or(false);
        if working {
            // a worker's first request: its system message and its task, nothing more yet
            let first = self.messages.len() == 2;
            let Some(run) = self.fission.as_mut() else { return };
            let Some(pin) = run.pin_tokens else { return };
            if first && crate::fission::prefix_read_again(stats.cached, pin) == Some(true) {
                run.misses += 1;
                let misses = run.misses;
                out(&format!("{}· fission: the workers' prefix was read again (cached {} of {} tokens){}\n", dim, stats.cached.unwrap_or(0), pin, r));
                crate::debuglog::log("fission prefix read again", vec![("cached", Json::Num(stats.cached.unwrap_or(0) as f64)), ("pinned", Json::Num(pin as f64))]);
                if misses == crate::fission::MISSES_TOLD {
                    out(&format!("{}· fission: {} workers read the prefix again: the server may be dropping its pins (a restart, or no room for them); the work is right but slower, and /fission off goes back to one chat{}\n", dim, misses, r));
                }
            }
            return;
        }
        if let Some(size) = self.main_size.take() {
            if crate::fission::main_read_again(stats.cached, size) == Some(true) {
                out(&format!("{}· fission: the main chat was read again after the workers (cached {} of ~{} tokens){}\n", dim, stats.cached.unwrap_or(0), size, r));
                crate::debuglog::log("fission main read again", vec![("cached", Json::Num(stats.cached.unwrap_or(0) as f64)), ("size", Json::Num(size as f64))]);
            }
        }
    }

    // the server is BadPolyStrata (its /props build says so): strata_pin and strata_side are there
    fn strata(&self) -> bool {
        self.build.as_deref().map(|b| b.starts_with("PolyStrata")).unwrap_or(false)
    }

    // where BadPolyStrata keeps this project's checkpoints: <root>/.hurairah/resume (absolute; .hurairah is made
    // with its .gitignore, so git never sees them). None: not that server, or no project (a chat in $HOME or /).
    fn resume_dir(&self) -> Option<String> {
        if !self.strata() {
            return None;
        }
        let root = self.project_root()?;
        let root = if root.is_absolute() { root } else { std::env::current_dir().ok()?.join(root) };
        project::ensure(&root).ok()?;
        Some(project::dir(&root).join("resume").to_string_lossy().to_string())
    }

    // BadPolyStrata: the workers' prefix is read once and pinned, so no worker reads it again; once per prefix in
    // this run (a pin stays when a chat starts again). The pin's own read takes the engine for a moment, so the
    // main chat may be read again once after it. A pin that fails costs only time: each worker reads the prefix.
    fn pin_prefix(&mut self) {
        if !self.strata() {
            return;
        }
        let Some(run) = self.fission.as_ref() else { return };
        let hash = run.prefix.hash.clone();
        if let Some((h, n)) = &self.pinned {
            if *h == hash {
                let n = *n;
                if let Some(run) = self.fission.as_mut() {
                    run.pin_tokens = Some(n);
                }
                return;
            }
        }
        let (dim, r) = (self.c(DIM), self.c(RESET));
        out(&format!("{}· fission: pinning the workers' prefix on the server{}\n", dim, r));
        let messages = vec![msg("system", &run.prefix.system), msg("user", ".")];
        let req = api::pin_request(&self.model.id, &messages, &run.prefix.defs, &crate::fission::pin_name(self.project_root().as_deref()));
        let t = Instant::now();
        match api::pin(&self.ep, &req) {
            Ok(n) => {
                out(&format!("{}· fission: workers' prefix pinned ({} tokens, {:.1}s){}\n", dim, n, t.elapsed().as_secs_f64(), r));
                self.pinned = Some((hash, n));
                if let Some(run) = self.fission.as_mut() {
                    run.pin_tokens = Some(n);
                }
            }
            Err(e) => out(&format!("{}· fission: the workers' prefix was not pinned ({}); each worker reads it{}\n", dim, cut(&e, 120), r)),
        }
    }

    // The first request of the workers after the main chat's own goes as a side request on BadPolyStrata: the engine
    // holds the main chat for it, and the main agent's next turn goes on from there instead of reading the chat again.
    // Only that one: the engine lets a side request's own chat go when it ends, so a worker whose every request was one
    // had its whole chat read again for each tool call (a real run: over half of five hours). One chat is held at a
    // time, so a worker right after another sends none, or the one before it would take the main chat's place.
    fn side_request(&self) -> bool {
        self.strata() && self.fission.as_ref().map(|f| f.working() && !f.main_held).unwrap_or(false)
    }

    // the prefix every worker of this request shares, made from the chat's system parts as they are now
    fn worker_prefix(&self) -> crate::fission::Prefix {
        let wsw = crate::fission::worker_switches(&self.sw);
        let note = tools::system_note_for(&wsw, self.mode, &crate::fission::HIDDEN_TOOLS);
        let skills = tools::skills_note(&self.sw, self.project_root().as_deref());
        let note = if skills.is_empty() { note } else { format!("{}\n\n{}", note, skills) };
        let look = if self.sw.command.on() { tools::look::note() } else { String::new() };
        let note = if look.is_empty() { note } else { format!("{}\n\n{}", note, look) };
        let defs = if self.mode == Mode::Native { tools::defs(&wsw) } else { Json::Arr(vec![]) };
        crate::fission::prefix(SYSTEM, &self.project_block, &note, defs)
    }

    // A worker's step is over (or stopped): its report is made from what hurairah saw (the files it changed, its
    // last check, what the reviewer left open), written to Fission.md, and the main chat comes back with it at its
    // end. `dr`: the step's drive when its turns ended normally (None: stopped, or the server failed: `why`).
    // Returns the step's status; None when no worker runs.
    fn worker_back(&mut self, dr: Option<&Drive>, why: Option<crate::fission::Status>) -> Option<crate::fission::Status> {
        use crate::fission::{self, Report};
        let working = self.fission.as_ref().map(|f| f.working()).unwrap_or(false);
        if !working {
            return None;
        }
        let summary = fission::worker_summary(&self.messages);
        let root = self.project_root();
        // the worker's own chat, kept below with how it ended (the main chat takes its place now)
        let mut worker_chat: Vec<Json> = self.worker_archive.drain(..).filter_map(|p| p.as_arr().map(|a| a.to_vec())).flatten().collect();
        worker_chat.extend(self.messages.iter().cloned());
        let try_n = self.fission.as_ref().and_then(|r| r.current.as_ref().map(|c| r.tries_of(&c.text) + 1)).unwrap_or(1);
        let run = self.fission.as_mut().expect("checked above");
        let (main, used) = run.main.take().expect("working");
        self.messages = main;
        self.prompt_used = used;
        self.used_len = self.messages.len();
        self.compacted_at = None;
        self.main_size = Some(used);
        let cur = run.current.take()?;
        let open = self.sum.left.saturating_sub(cur.open_before);
        let check = dr.and_then(|d| d.check.clone());
        let status = match why {
            Some(s) => s,
            None => fission::status(check.as_ref(), self.sw.command.on(), open),
        };
        let files = match (&cur.snap, &root) {
            (Some(before), Some(r)) => crate::review::diff::all_paths(before, &crate::review::diff::take(r)),
            _ => vec![],
        };
        // a step that leaves placeholder data (a table of zeros) in its files is not done, whatever its check said
        let status = match (&status, &root) {
            (s, Some(r)) if s.ok() => match files.iter().find_map(|f| std::fs::read_to_string(r.join(f)).ok().and_then(|t| tools::write::zero_run(&t)).map(|n| (f.clone(), n))) {
                Some((f, n)) => fission::Status::Failed(format!("{} holds {} zero values in a row: placeholder data, not the real data", f, n)),
                None => status,
            },
            _ => status,
        };
        let chat_path = fission::worker_path(root.as_deref(), cur.i, try_n);
        if let Err(e) = fission::save_worker(&chat_path, cur.i, cur.total, &cur.text, &status.text(), &worker_chat) {
            crate::debuglog::log("fission_save", vec![("error", Json::str(&e.to_string()))]);
        }
        let rep = Report { i: cur.i, total: cur.total, text: cur.text.clone(), context: cur.context.clone(), status: status.clone(), files, check, open, summary };
        let heading = if run.logged { None } else { Some(fission::request_heading(self.request_line.as_deref().unwrap_or(""), crate::research::store::now_secs())) };
        let path = fission::log_path(root.as_deref());
        let logged = fission::log(&path, heading.as_deref(), &rep);
        let run = self.fission.as_mut().expect("checked above");
        run.reports.push(rep.line());
        if logged.is_ok() {
            run.logged = true;
        }
        self.messages.push(msg("user", &rep.message()));
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        out(&format!("{}· fission: {}{}\n", if status.ok() { d } else { red }, cut(&rep.line(), 160), r));
        if let Err(e) = logged {
            out(&format!("{}· fission: could not write {} ({}); the report is in the chat{}\n", red, path.display(), e, r));
        }
        if !status.ok() && chat_path.exists() {
            let shown = root.as_deref().and_then(|r| chat_path.strip_prefix(r).ok()).map(|p| p.display().to_string()).unwrap_or_else(|| chat_path.display().to_string());
            out(&format!("{}· fission: the worker's own chat is in {}{}\n", d, shown, r));
        }
        Some(status)
    }

    // the answer to the message is over: every job still running is stopped
    // (the request is over too: its summary line)
    fn end_jobs(&mut self) {
        // a worker still out when the request ends: its step stopped, and the main chat comes back
        self.worker_back(None, Some(crate::fission::Status::Stopped));
        let was = self.jobs.lock().unwrap().stop_all();
        for c in was {
            out(&format!("{}· stopped the job left running: {}{}\n", self.c(DIM), cut(&c, 80), self.c(RESET)));
        }
        if let Some(t) = self.sum_from.take() {
            // said again at the end: in a long request the line of its own is far above
            if let Some(run) = self.fission.as_ref().filter(|r| !r.passed.is_empty()) {
                // the last test went through the whole request after them: they are no work left undone, but what
                // their own check said is not hidden either
                let steps = cut(&run.passed.join("; "), 300);
                match self.shown && self.by_hand.is_none() {
                    true => out(&format!("{}· passed over, their own check never passed: {} (the last test says the work works){}\n", self.c(DIM), steps, self.c(RESET))),
                    false => out(&format!("{}· not completed, passed over: {}{}\n", self.c(RED), steps, self.c(RESET))),
                }
            }
            if let Some(why) = self.unshown.take().filter(|_| !self.stopped_request) {
                out(&format!("{}· this work is not shown to work: {}{}\n", self.c(RED), cut(&why, 300), self.c(RESET)));
            }
            if let Some(why) = self.by_hand.take().filter(|_| !self.stopped_request) {
                let what = why.trim_start_matches("not shown").trim_start_matches(|c: char| !c.is_alphanumeric());
                out(&format!("{}· try the clicks and keys yourself, nothing here can send them: {}{}\n", self.c(BOLD), cut(what, 300), self.c(RESET)));
            }
            if self.sum.turns > 0 {
                out(&format!("{}{}{}\n\n", self.c(DIM), summary_line(&self.sum, t.elapsed().as_secs_f64(), self.stopped_request), self.c(RESET)));
            }
        }
        self.stopped_request = false;
    }

    // the code files that were made only to test this request's work
    fn test_files(&self) -> Vec<String> {
        match (&self.before_test, self.project_root()) {
            (Some(b), Some(root)) => crate::review::diff::made_for_test(b, &crate::review::diff::take(&root)),
            _ => vec![],
        }
    }

    // written with no plan, in few lines: tested in short
    pub(super) fn small_work(&self) -> bool {
        !self.listed && self.sum.steps == 0 && (1..=todo::SMALL_LINES).contains(&self.unplanned)
    }

    // the project had no code before this request: what is there is what it wrote, and once it is written, running it finds
    // more than thinking does. (A change to a program that was there can be a hard one, and keeps the user's level.)
    fn new_work(&self) -> bool {
        !self.at_start.iter().any(|(p, _)| crate::review::diff::is_code(p))
    }

    // a call that only looks at files, outside of steps and of planning (these have limits of their own)
    fn only_reads(&self, call: &Call) -> bool {
        self.drive.is_none() && !self.planning() && match call.name.as_str() {
            "map" => true,
            "command" => call.arg("cmd").map(|c| tools::batch::reads(&c) && tools::look::opens(&c).is_none()).unwrap_or(false),
            _ => false,
        }
    }

    fn batch_note(&mut self, call: &Call, text: &str) -> Option<String> {
        // (write and edit are counted where they end: written_result)
        if call.name == "command" && text.starts_with("exit code 0") && call.arg("cmd").map(|c| tools::batch::writes(&c)).unwrap_or(false) {
            self.batch.wrote();
        } else if self.only_reads(call) {
            return self.batch.read(text.chars().count(), self.model.ctx.unwrap_or(32_000) as usize);
        }
        None
    }

    // Work in batches: what is written to a data file that was there before goes to its end, also when the call does not
    // say so. (A real run's first batch, a hundred seconds of translated lines, was refused because the file existed.)
    fn batch_args(&self, call: &Call) -> (Json, bool) {
        let mut args = call.json().unwrap_or(Json::Null);
        let path = call.arg("path").unwrap_or_default();
        let old = std::env::current_dir().ok().and_then(|cwd| tools::edit::resolve(&cwd, path.trim()).ok()).and_then(|p| std::fs::read(p).ok()).filter(|t| !t.is_empty());
        let (Some(old), true) = (old, call.name == "write" && self.batch.on() && crate::init::scan::is_data(path.trim()) && !path.trim().ends_with(".json")) else { return (args, false) };
        if let Json::Obj(kv) = &mut args {
            kv.retain(|(k, _)| k != "append");
            kv.push(("append".into(), Json::Bool(true)));
            if let Some((_, Json::Str(t))) = kv.iter_mut().find(|(k, _)| k == "content").filter(|_| !old.ends_with(b"\n")) {
                t.insert(0, '\n');
            }
            if let Some((_, Json::Str(t))) = kv.iter_mut().find(|(k, _)| k == "content").filter(|(_, t)| !t.as_str().unwrap_or("\n").ends_with('\n')) {
                t.push('\n');
            }
        }
        (args, true)
    }

    // What a run in small work is told: in the turn that wrote it, that its test comes later (once); in the testing turn,
    // that it is enough
    fn small_note(&mut self, call: &Call, text: &str) -> Option<String> {
        if self.drive.is_some() || !self.small_work() {
            return None;
        }
        if call.name == "write" && self.sw.command.on() && !self.testing && self.new_work() && !self.run_told && text.starts_with("wrote ") {
            self.run_told = true;
            return Some(todo::RUN_NOTE.to_string());
        }
        if call.name != "command" || !self.sw.tests {
            return None;
        }
        if self.testing {
            return (self.turn_calls >= todo::SMALL_CALLS).then(|| todo::ENOUGH_NOTE.to_string());
        }
        let cmd = call.json().and_then(|v| v.get("cmd").and_then(Json::as_str).map(|s| s.to_string()))?;
        if self.ran_told || self.tested || !text.starts_with("exit code 0") || !tools::command::runs_or_builds(&cmd) {
            return None;
        }
        self.ran_told = true;
        Some(todo::RAN_NOTE.to_string())
    }

    // /tests: once a request is over (its steps too), the files it changed get a turn of their own that tests
    // them: run or write tests, read the output and logs, fix until it passes. Once per request.
    fn test_turn(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        // the steps stopped with a worker out: the main chat comes back before anything else
        self.worker_back(None, Some(crate::fission::Status::Stopped));
        if !self.sw.tests || !self.sw.command.on() || self.tested || !self.sw.map_here {
            return None;
        }
        let _ = self.refresh_index();
        let mut changed = changed_files(&self.at_start, &self.index.iter().map(|f| (f.path.clone(), f.hash.clone())).collect::<Vec<_>>());
        let own = self.test_files();
        changed.retain(|p| !own.contains(p));
        if changed.is_empty() {
            return None;
        }
        self.tested = true;
        if self.before_test.is_none() {
            self.before_test = self.project_root().map(|r| crate::review::diff::take(&r).files.into_keys().collect());
        }
        out(&format!("{}· tests: {} file{} changed, testing them{}\n", self.c(DIM), changed.len(), if changed.len() == 1 { "" } else { "s" }, self.c(RESET)));
        // the steps of this request are over: the testing turn is not one of them
        self.drive = None;
        self.todo_new = false;
        // /code-reviewer: what the testing turn changes (its fixes) is reviewed too, once it is over
        self.part_start("test the files this request changed and fix what fails");
        self.run_check = Some(false);
        self.testing = true;
        self.result = None;
        // the check that a step ran last is what a test runs first: here it is no repeat (it was refused as one, and the
        // work was then said to be never run)
        self.repeats.clear();
        self.test_steps = self.sum.steps;
        // the steps passed over: the answer at the end of the request says them too
        let passed = self.fission.as_ref().map(|f| f.passed.join("; ")).unwrap_or_default();
        let note = if passed.is_empty() { String::new() } else { format!("\nThese steps were passed over and are not completed, so say plainly in your answer that they are not done: {}.", passed) };
        let note = note + &self.look_at.as_ref().map(|t| format!("\nThe user opens the result this way: {}. Test it opened exactly so.", t)).unwrap_or_default();
        let prompt = if self.small_work() { todo::small_test_prompt } else { todo::test_prompt };
        Some(self.submit_now(&(prompt(&changed, self.request_line.as_deref().unwrap_or(""), &tools::look::note()) + &note), tx))
    }

    // /tests: the testing turn is over and no command in it ran the program, only looked at the files or built
    // them (a binary `ls` and `file` show can still do nothing when it runs): one turn asks for a real run. Asked
    // once; still no run, the user is told that the program's run was not checked.
    fn run_turn(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        // only clicks and keys are left, and nothing here sends them: the work is opened as for "works", and the user is told
        // to try them. No turn goes on for that
        if let Some(Some(why)) = self.result.clone().filter(|_| self.testing) {
            if todo::input_only(&why) && !tools::look::sends_input() {
                self.by_hand = Some(why);
                self.result = Some(None);
            }
        }
        if self.run_check != Some(false) {
            self.run_check = None;
            return None;
        }
        // a page or a program that hurairah can open is run by opening it: no turn has to ask for that
        if self.result == Some(None) {
            if let Some(s) = self.prove(tx) {
                self.run_check = None;
                return Some(s);
            }
        }
        if self.run_asked {
            self.run_check = None;
            out(&format!("{}· tests: no command ran the program, so it is not known to work{}\n", self.c(DIM), self.c(RESET)));
            // whatever its result line says, nothing ran
            self.result = Some(Some("not shown - no command ran the program".into()));
            return None;
        }
        self.run_asked = true;
        out(&format!("{}· tests: the program was only looked at or built, not run: asking for a run{}\n", self.c(DIM), self.c(RESET)));
        Some(self.submit_now(&todo::run_prompt(&tools::look::note()), tx))
    }

    // The testing turns are over: the request ends when their result is that the work works. Otherwise it goes on, as its
    // answer would else end it with the work not done and the user has to ask again (a real run did, twice: once with
    // "next turn, to actually finish it", once with a blank picture). At most MAX_GO_ON times, and not again when the
    // last time changed nothing of the work; then the end of the request says that it is not shown to work.
    fn result_turn(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        if !self.testing {
            return None;
        }
        let (dim, r) = (self.c(DIM), self.c(RESET));
        // steps ran since (a failed test's errors become fix steps): what they made is tested again. It counts as going
        // on: each test can add a step again, and the request would never end
        if self.sum.steps > self.test_steps {
            if self.result_rounds >= todo::MAX_GO_ON {
                self.testing = false;
                self.unshown = Some(match self.result.take() {
                    Some(Some(why)) => format!("{} (the last test's result; the steps after it were not tested)", why),
                    _ => "not shown - the steps after the last test were not tested".into(),
                });
                return None;
            }
            self.result_rounds += 1;
            self.result_asked = false;
            self.tested = false;
            self.run_asked = false;
            if let Some(s) = self.test_turn(tx) {
                return Some(s);
            }
        }
        let why = match self.result.take() {
            Some(None) => {
                if let Some(s) = self.prove(tx) {
                    return Some(s);
                }
                if !self.blank {
                    self.testing = false;
                    self.shown = true;
                    return None;
                }
                "fails - the last picture taken of it is blank: nothing is drawn".into()
            }
            Some(Some(why)) => why,
            None if !self.result_asked => {
                self.result_asked = true;
                out(&format!("{}· tests: the answer has no result line: asking for it{}\n", dim, r));
                return Some(self.submit_now(todo::RESULT_ASK, tx));
            }
            None => "not shown - the test gave no result".into(),
        };
        self.by_hand = None;
        let _ = self.refresh_index();
        // (its scripts in hidden folders and the files made only for the test are no change to the work, and what it says in
        // other words is no other result)
        let own = self.test_files();
        let now = self.index.iter().filter(|f| !f.path.split('/').any(|p| p.starts_with('.')) && !own.contains(&f.path)).map(|f| (f.path.clone(), f.hash.clone())).collect::<Vec<_>>();
        if self.result_rounds >= todo::MAX_GO_ON || self.result_before.as_ref() == Some(&now) {
            self.testing = false;
            self.unshown = Some(why);
            return None;
        }
        self.result_before = Some(now);
        self.result_rounds += 1;
        self.result_asked = false;
        self.run_check = Some(false);
        self.run_asked = false;
        self.went_on = false;
        crate::debuglog::log("result", vec![("why", Json::str(&cut(&why, 300))), ("round", Json::Num(self.result_rounds as f64))]);
        out(&format!("{}· tests: the work is not shown to work ({}): going on with it ({} of {}){}\n", dim, cut(&why, 160), self.result_rounds, todo::MAX_GO_ON, r));
        self.part_start("find why the test did not show the work working, and fix it");
        let report = self.report.take().map(|r| format!("\n\nThe report of that look:\n{}", tools::look::for_model(&r, 3000))).unwrap_or_default();
        Some(self.submit_now(&(todo::go_on_prompt(&cut(&why, 400), self.request_line.as_deref().unwrap_or(""), &tools::look::note()) + &report), tx))
    }

    // the first message in a project with no index (and the project context on): make one, so the map
    // tool works from the start; an empty folder also gets an AGENTS.md from this request
    fn auto_init(&mut self, line: &str, tx: &Sender<Ev>) -> Option<Step> {
        if !self.sw.project || line.trim().is_empty() || command(line).is_some() || self.init_then.is_some() {
            return None;
        }
        let root = self.project_root()?;
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        match crate::init::auto(&root, line) {
            Ok(crate::init::Auto::Nothing) => {}
            Ok(crate::init::Auto::Empty) => {
                let when = self.project_now();
                out(&format!("{}· empty project: made .hurairah/ and AGENTS.md from this request; the index follows the files from now on ({}){}\n", d, when, r));
            }
            Ok(crate::init::Auto::Small(n)) => {
                out(&format!("{}· small project ({} file{}): indexed, and not learned first; /init writes its AGENTS.md{}\n", d, n, if n == 1 { "" } else { "s" }, r));
            }
            Ok(crate::init::Auto::Files) => {
                // the whole /init first (no questions, no review, no checks), then this message
                out(&format!("{}· this project has no index yet: learning it first (AGENTS.md, notes and the index, no questions), then your message goes{}\n", d, r));
                self.init_then = Some(line.to_string());
                let s = self.init_start(false, tx);
                if matches!(s, Step::Idle) {
                    self.init_then = None;
                    return None;
                }
                return Some(s);
            }
            Err(e) => out(&format!("{}could not set up {}: {}{}\n", red, root.display(), e, r)),
        }
        None
    }

    // after an automatic /init: the message that was waiting goes (or not, when the user stopped it)
    fn after_auto_init(&mut self, send: bool, tx: &Sender<Ev>) -> Step {
        let Some(line) = self.init_then.take() else { return Step::Idle };
        if !send {
            out(&format!("{}your message was not sent; send it again to go on{}\n\n", self.c(DIM), self.c(RESET)));
            return Step::Idle;
        }
        let s = self.submit(&line, tx);
        if matches!(s, Step::Answering(_)) {
            self.started();
        }
        s
    }

    // the project's index read again against the files (only changed files are read); how many changed
    fn refresh_index(&mut self) -> usize {
        let got = self.project_root().and_then(|r| crate::init::index::refresh(&r));
        match got {
            Some((files, n)) => {
                // an empty index (an empty folder) is an index too: it fills as files are made
                self.sw.map_here = true;
                self.index = files;
                n
            }
            None => {
                self.sw.map_here = false;
                self.index.clear();
                0
            }
        }
    }

    // ---- tools ----

    // the next call of the last answer; with none left, the model answers again with the results
    fn next_call(&mut self, tx: &Sender<Ev>) -> Step {
        let r = self.c(RESET);
        loop {
            let call = match self.queue.pop_front() {
                Some(c) => c,
                None if self.stuck && self.drive.is_none() && !self.fission.as_ref().map(|f| f.working()).unwrap_or(false) => return self.unstick(tx),
                None if self.stuck => {
                    let what = format!("repeat caught · tool call: {} calls in a row repeated earlier ones", crate::repeat::MAX_RUN);
                    let last = self.repeats.last_call().map(|k| crate::looplog::key_text(&k)).unwrap_or_default();
                    return self.end_turn("tool call", &what, &last, &crate::repeat::run_note(), tx);
                }
                None => return self.request(tx),
            };
            let name = call.name.clone();
            crate::debuglog::log("call", vec![("name", Json::str(&name)), ("args", crate::debuglog::text(&call.args))]);
            if name == "jasosa" {
                self.spy_calls += 1;
                if self.spy_calls > learn::spy::MAX_CALLS {
                    self.tool_line(&format!("jasosa not run · {} jasosa calls for one message is the most", learn::spy::MAX_CALLS));
                    self.add_result(&call, &format!("not run: {} jasosa calls for one message is the most. Tell the user how far you got.", learn::spy::MAX_CALLS));
                    continue;
                }
            } else {
                self.turn_calls += 1;
                self.sum.calls += 1;
            }
            if self.turn_calls > self.sw.calls {
                // this call and any left in the queue are refused; the next answer is the last of this message
                self.capped = true;
                self.tool_line(&format!("{} not run · {} tool calls for one turn is the most", name, self.sw.calls));
                self.add_result(&call, "not run.");
                continue;
            }
            // the planning looks at what it needs and then plans: past the most, only the plan is left to call
            if self.planning() && !matches!(name.as_str(), "todo" | "expert" | "write" | "edit") {
                self.plan_looks += 1;
                if self.plan_looks > todo::MAX_PLAN_LOOKS {
                    self.tool_line(&format!("{} not run · {} looks for one plan is the most: asking for the plan", name, todo::MAX_PLAN_LOOKS));
                    self.add_result(&call, &todo::plan_now());
                    continue;
                }
            }
            if !tools::NAMES.contains(&name.as_str()) {
                self.tool_line(&format!("unknown tool \"{}\"", cut(&name, 40)));
                self.add_result(&call, &format!("there is no tool named \"{}\". The tools are: {}.", name, tools::NAMES.join(", ")));
                continue;
            }
            if !tools::is_on(&self.sw, &name) {
                self.tool_line(&format!("{} is off ({} turns it on)", name, tools::turn_on(&name)));
                self.add_result(&call, &format!("the {} tool is off. Tell the user it is off and that {} turns it on.", name, tools::turn_on(&name)));
                continue;
            }
            if call.json().is_none() {
                self.tool_line(&format!("{} · the arguments were not valid JSON", name));
                self.add_result(&call, "the arguments were not valid JSON. Call again with a JSON object.");
                continue;
            }
            // a call that repeats an earlier one of this request: not run, it gets the earlier result back. Reading a
            // job again is waiting for it, not a repeat, while it has something new to say (a real run's step was
            // ended for asking three times after a command of a minute)
            let waiting = name == "job" && job_read(&call).map(|id| self.jobs.lock().unwrap().news(id)).unwrap_or(false);
            if let Some(n) = self.repeats.earlier(&name, &call.args).filter(|_| !waiting) {
                self.repeat_run += 1;
                if self.repeat_run >= crate::repeat::MAX_RUN {
                    self.stuck = true;
                }
                let earlier = self.repeats.result_of(n).map(|t| t.to_string());
                self.tool_line(&format!("repeat caught · tool call: {} with the same arguments as call {}, and nothing changed since: not run, its result went back to the model", name, n));
                let action = format!("not run; the result of call {} went back to the model ({} repeated call{} in a row)", n, self.repeat_run, if self.repeat_run == 1 { "" } else { "s" });
                self.log_loop("tool call", &crate::looplog::call_text(&name, &call.args), &format!("call {} of this request", n), &action);
                self.add_result(&call, &crate::repeat::result_text(n, earlier.as_deref()));
                continue;
            }
            // much to go through, and what was read of it lost once: a part is written before more is read
            if self.batch.full() && self.only_reads(&call) {
                self.repeat_run += 1;
                self.stuck |= self.repeat_run >= crate::repeat::MAX_RUN;
                self.tool_line(&format!("{} not run · the chat was compacted with nothing written, and {} more reads ran: asking for a part of the work first", name, tools::batch::MOST_AFTER_LOSS));
                self.add_result(&call, &tools::batch::full_note());
                continue;
            }
            if let Some(what) = call.arg("cmd").filter(|_| name == "command").and_then(|c| tools::look::opens(&c)) {
                // (the files as they are now: a script may have changed them)
                let _ = self.refresh_index();
                let now = (what, self.index.iter().map(|f| f.hash.as_str()).collect::<String>());
                if self.looks.iter().filter(|l| **l == now).count() >= tools::look::MOST_SAME {
                    self.repeat_run += 1;
                    self.stuck |= self.repeat_run >= crate::repeat::MAX_RUN;
                    self.tool_line(&format!("look not run · {} looks at the same thing with nothing changed is the most", tools::look::MOST_SAME));
                    self.add_result(&call, &tools::look::enough_note());
                    continue;
                }
                self.looks.push(now);
            }
            self.repeat_run = 0;
            self.repeats.add_call(&call.id, &name, &call.args);
            // a /fission worker has no to-do list and no experts (they are the main agent's)
            if self.fission.as_ref().map(|f| f.working()).unwrap_or(false) && crate::fission::HIDDEN_TOOLS.contains(&name.as_str()) {
                self.tool_line(&format!("{} · not a worker's tool", name));
                self.add_result(&call, &format!("{} is not one of your tools: you do one step of a plan the main agent keeps. Do your step with your tools and end with your short answer.", name));
                continue;
            }
            match name.as_str() {
                "expert" => {
                    let want = call.arg("name").unwrap_or_default();
                    let name = want.trim().to_lowercase();
                    if name == "skills" && !self.skill_ok {
                        self.tool_line("Expert skills · not asked for (it designs skills only on @experts/skills)");
                        self.add_result(&call, "the skills expert designs a skill only when the user asks for one by name (@experts/skills) or an advisor says to. Do not call it on your own; answer without it.");
                        continue;
                    }
                    if crate::experts::text(&name).is_some() && !self.experts_called.contains(&name) {
                        self.experts_called.push(name.clone());
                        if name == "programmer" && self.sw.steps && self.sw.todo {
                            self.experts_called.push("planner".into());
                        }
                        if name == "planner" && self.sw.steps && self.sw.todo {
                            self.experts_called.push("programmer".into());
                        }
                    }
                    match crate::experts::text(&name) {
                        // code work is work to plan: the programmer comes with the planner when this request has
                        // not had the planner yet (a model or an advisor can name the programmer alone)
                        Some(t) if name == "programmer" && !self.planner_used && self.sw.steps && self.sw.todo => {
                            self.planner_used = true;
                            self.tool_line("Expert programmer · its instructions, with the planner's");
                            self.add_result(&call, &format!("The planner's instructions come first, because they say whether this work is small enough to write at once. Follow them, then the programmer's, for this request:\n\n{}\n\n---\n\nThe programmer expert's instructions:\n\n{}", self.planner_text(), t));
                        }
                        Some(t) => {
                            if name == "planner" {
                                self.planner_used = true;
                            }
                            // the programmer's instructions come along: a model calls the planner alone and plans code
                            if name == "planner" && self.sw.steps && self.sw.todo {
                                self.tool_line("Expert planner · its instructions, with the programmer's");
                                let p = crate::experts::text("programmer").unwrap_or_default();
                                self.add_result(&call, &format!("The planner expert's instructions. Follow them for this request:\n\n{}\n\n---\n\nThe programmer expert's instructions, for the code:\n\n{}", self.planner_text(), p));
                                continue;
                            }
                            self.tool_line(&format!("Expert {} · its instructions for this request", name));
                            let t = if name == "planner" { self.planner_text() } else { t.to_string() };
                            self.add_result(&call, &format!("The {} expert's instructions. Follow them for this request:\n\n{}", name, t));
                        }
                        None => {
                            let names: Vec<&str> = crate::experts::ALL.iter().map(|(n, _)| *n).collect();
                            self.tool_line(&format!("no expert \"{}\"", cut(&want, 40)));
                            self.add_result(&call, &format!("there is no expert named \"{}\". The experts are: {}.", want, names.join(", ")));
                        }
                    }
                    continue;
                }
                "job" => {
                    if job_read(&call).map(|id| self.jobs.lock().unwrap().quiet(id)).unwrap_or(false) {
                        return self.wait_job(call, tx);
                    }
                    let action = call.arg("action").unwrap_or_default();
                    let id = job_id(&call);
                    let (text, line) = {
                        let mut j = self.jobs.lock().unwrap();
                        match action.trim() {
                            "read" => (j.read(id), format!("Job {} · read", id)),
                            "stop" => (j.stop(id), format!("Job {} · stopped", id)),
                            "list" => (j.list_text(), "Jobs · list".to_string()),
                            a => (format!("job: action must be read, stop or list, not {:?}", a), "Job · unknown action".to_string()),
                        }
                    };
                    self.tool_line(&line);
                    self.add_result(&call, &text);
                    continue;
                }
                "map" => {
                    let action = call.arg("action").unwrap_or_default();
                    let (text, line) = match action.trim() {
                        "tree" => (crate::init::scan::tree(&self.index), "Map · tree".to_string()),
                        "file" => {
                            let p = call.arg("path").unwrap_or_default();
                            (crate::init::index::file_text(&self.index, &p), format!("Map · {}", cut(p.trim(), 60)))
                        }
                        "find" => {
                            let n = call.arg("name").unwrap_or_default();
                            (crate::init::index::find_text(&self.index, &n), format!("Map · find {}", cut(n.trim(), 50)))
                        }
                        a => (format!("map: action must be tree, file or find, not {:?}", a), "Map · unknown action".to_string()),
                    };
                    self.tool_line(&line);
                    self.add_result(&call, &text);
                    continue;
                }
                "skill" => {
                    let action = call.arg("action").unwrap_or_default();
                    let root = self.project_root();
                    match action.trim() {
                        "load" => {
                            let n = call.arg("name").unwrap_or_default();
                            match crate::skills::load(root.as_deref(), n.trim()) {
                                Ok(t) => {
                                    self.tool_line(&format!("Skill {} · loaded", n.trim()));
                                    self.add_result(&call, &format!("The skill {}. Follow it for this request:\n\n{}", n.trim(), t));
                                }
                                Err(e) => {
                                    // a skill the request named that is not saved yet is made first, not skipped
                                    let named = self.request_line.as_deref().map(crate::skills::mentioned).unwrap_or_default();
                                    if named.iter().any(|x| x == n.trim()) {
                                        self.tool_line(&format!("Skill {} · not saved yet: it is made first", n.trim()));
                                        self.add_result(&call, &format!("{}. This request asks for it, so make it before the work: call the expert tool with name skills, research the area, write the skill and save it with the skill tool, then load it.", e));
                                    } else {
                                        self.tool_line(&format!("Skill · {}", cut(&e, 60)));
                                        self.add_result(&call, &e);
                                    }
                                }
                            }
                            continue;
                        }
                        "save" => {
                            if !self.skill_ok {
                                self.tool_line("Skill save · not asked for (only on @experts/skills)");
                                self.add_result(&call, "not saved: a skill is designed only when the user asks for one by name (@experts/skills) or an advisor says to.");
                                continue;
                            }
                            let (name, desc, body, mut project) = self.skill_args(&call);
                            // a skill the advisor's skills expert named is saved where it said
                            if self.skills_yes.contains(&name) {
                                project = self.skills_project.contains(&name) && root.is_some();
                            }
                            if let Err(e) = crate::skills::check(root.as_deref(), &name, &desc, &body, project) {
                                self.tool_line(&format!("Skill save · {}", cut(&e, 70)));
                                self.add_result(&call, &format!("not saved: {}", e));
                                continue;
                            }
                            // a skill the advisor named for every project stays general: this request's names and
                            // sizes are not saved in it (a GTK skill was saved with the app's name and window size)
                            if !project && self.skills_yes.contains(&name) {
                                let details = crate::skills::request_details(self.request_line.as_deref().unwrap_or(""));
                                let found = crate::skills::holds_details(&format!("{}\n{}", desc, body), &details);
                                if !found.is_empty() {
                                    self.tool_line(&format!("Skill save · not saved: it holds this request's details ({})", cut(&found.join(", "), 50)));
                                    self.add_result(&call, &crate::skills::details_note(&found));
                                    continue;
                                }
                            }
                            if !self.sw.approval && !self.skills_yes.contains(&name) {
                                if !self.can_ask() {
                                    self.tool_line("Skill not saved · no terminal to ask in (/approval on saves without asking)");
                                    self.add_result(&call, "not saved: the user could not be asked. They can allow it with /approval on.");
                                    continue;
                                }
                                out(&format!("\n{}skill {} ({}){}\n{}\n{}\n\n", self.c(BOLD), name, if project { "project" } else { "global" }, r, desc, body));
                                self.show_choice(&format!("{}save this skill?{} {}", self.c(BOLD), r, name), &SAVE_CHOICES);
                                return Step::Confirm(call);
                            }
                            self.skill_save(&call);
                            continue;
                        }
                        _ => {
                            self.tool_line("Skill · action must be load or save");
                            self.add_result(&call, "action must be \"load\" or \"save\".");
                            continue;
                        }
                    }
                }
                "todo" => match todo::parse(&call.json().unwrap_or(Json::Null)) {
                    // /steps: a new plan (not an update of the list there is) of too many steps, or with too much in one,
                    // is sent back once in a request, and the next one is saved (a list sent with "keep": true at once).
                    // Marking a step done in the list there is is never checked.
                    Ok(items) if self.sw.steps && self.sw.todo && self.drive.is_none() && !call.json().and_then(|v| v.get("keep").cloned()).map(|k| matches!(k, Json::Bool(true))).unwrap_or(false) && todo::new_plan(&self.todo, &items) && (!self.sized && todo::size_note(&items).is_some() || self.open_missing(&call, &items).is_some()) => {
                        // both at once, so that a plan is not sent back twice
                        let size = todo::size_note(&items).filter(|_| !self.sized);
                        let open = self.open_missing(&call, &items);
                        let served = open_said(&call).and_then(|t| tools::look::against(self.request_line.as_deref().unwrap_or(""), &t)).is_some() && !self.disk_asked;
                        let modules = !served && open.is_some() && self.modules_from_disk(&items).is_some();
                        let against = served || modules;
                        self.disk_asked |= against;
                        self.open_asked |= open.is_some() && !against;
                        if size.is_some() {
                            self.sized = true;
                            // the same list sent again is its answer to this, no repeat
                            self.repeats.clear();
                            let n = items.iter().filter(|i| !i.done).count();
                            self.tool_line(&format!("todo · not saved: {}, asked once", if n > 2 { format!("{} steps is a lot for this work", n) } else { "one step holds a large program".to_string() }));
                        } else if modules {
                            self.tool_line("todo · not saved: the page is opened from disk, and it loads module files, which a browser refuses there");
                        } else if against {
                            self.tool_line("todo · not saved: it opens the result through a server, and the user opens it from disk");
                        } else {
                            self.tool_line("todo · not saved: asking for a first step that shows something, and how the result is opened");
                        }
                        self.add_result(&call, &size.into_iter().chain(open).collect::<Vec<_>>().join("\n\n"));
                    }
                    Ok(items) => {
                        let items = todo::keep_context(&self.todo, items);
                        // which step there is each one is, said in other words too when it is this request's list
                        // given again (a step of it stands there word for word, or the list was made in this request)
                        let same = todo::same_steps(&self.todo, &items, self.listed || !todo::new_plan(&self.todo, &items));
                        // /steps: a step is marked done only in its own turn; the others it marked go back to open
                        let (items, reopened) = if self.sw.steps && self.sw.todo {
                            // the step driven now, or the one the /fission main agent decides about (it may skip it)
                            let step = self.drive.as_ref().map(|d| d.text.clone()).or_else(|| self.fission.as_ref().and_then(|f| f.deciding.clone()));
                            let driving = step.map(|t| (self.todo.iter().position(|x| x.text == t).unwrap_or(usize::MAX), t));
                            // no code written yet in this request: what the plan marks done (its research) has nothing to check
                            // only for a new plan: on the list there is, a step is done only in its own turn (a
                            // real run's next request marked a stopped step done with no check)
                            let no_code = self.written.is_empty() && self.touched.is_empty() && todo::new_plan(&self.todo, &items);
                            // every step of this request's list is done: a line added as done says what was just done
                            // (a check, a look), and is no step to open again (a real run gave "verified by ..." to
                            // three workers, who did the same check again until their repeats ended them)
                            let record = self.listed && !self.todo.is_empty() && todo::next_open(&self.todo).is_none();
                            todo::guard(&self.todo, items, driving.as_ref().map(|(i, t)| (*i, t.as_str())), no_code || record, &same)
                        } else {
                            (items, vec![])
                        };
                        for l in todo::lines(&items) {
                            out(&format!("{}\n", todo_line(&l, self.tty)));
                        }
                        let mut res = todo::result(&items);
                        if !reopened.is_empty() {
                            out(&format!("{}· kept open (each is done in its own step): {}{}\n", self.c(DIM), cut(&reopened.join(", "), 120), self.c(RESET)));
                            res.push_str(&format!("\n{}", todo::reopened_note(&reopened)));
                        }
                        // the step driven now keeps being it when its text changed, so it is closed once its turn ends
                        if let Some(dr) = self.drive.as_mut() {
                            if let Some(k) = self.todo.iter().position(|t| t.text == dr.text).and_then(|i| todo::place_of(&same, i)) {
                                dr.text = items[k].text.clone();
                            }
                        }
                        if let Some(run) = self.fission.as_mut() {
                            run.follow(&self.todo, &items, &same);
                        }
                        self.todo = items;
                        self.todo_new = true;
                        self.listed = true;
                        self.fetch_libs();
                        // how the user uses the result (its keys and clicks): the look that a test's "works" has to stand tries it
                        if let Some(i) = call.json().and_then(|v| v.get("input").and_then(|x| x.as_str()).map(tools::look::input_of)).filter(|i| !i.is_empty()) {
                            self.play_input = Some(i);
                        }
                        if let Some(t) = self.opened_as(open_said(&call)).filter(|t| self.look_at.as_ref() != Some(t) && self.sw.steps && tools::look::can()) {
                            out(&format!("{}· opened after each step, as the user does: {}{}\n", self.c(DIM), cut(&t, 120), self.c(RESET)));
                            self.look_at = Some(t);
                        }
                        // the list written outside a step: this turn only plans; the code is written in the steps,
                        // each its own turn (a model can go on writing everything at once after its list)
                        // (a testing turn that only marks steps done goes on with its test)
                        if self.drive.is_none() && self.sw.steps && self.sw.todo && (!self.testing || todo::next_open(&self.todo).is_some()) {
                            self.plan_only = true;
                            res.push_str(&format!("\n{}", todo::plan_saved(&self.todo)));
                        }
                        self.add_result(&call, &res);
                    }
                    Err(e) => {
                        self.tool_line(&format!("todo · {}", e));
                        self.add_result(&call, &e);
                    }
                },
                // a step's turn writes a part at a time: a write or an edit's new text over PART_MOST is refused
                // before anything is written
                "edit" | "write" if self.drive.is_some() && call.arg(if name == "write" { "content" } else { "new" }).map(|t| t.lines().count()).unwrap_or(0) > tools::command::PART_MOST => {
                    let n = call.arg(if name == "write" { "content" } else { "new" }).map(|t| t.lines().count()).unwrap_or(0);
                    self.tool_line(&format!("{} {} · not run: {} lines at once (at most {} in a step)", name, cut(call.arg("path").unwrap_or_default().trim(), 60), n, tools::command::PART_LINES));
                    self.add_result(&call, &tools::command::part_refusal(if name == "write" { "write" } else { "edit" }, n));
                }
                // and the parts together: past that many lines with no run or build in between, a check comes first
                "edit" | "write" if self.unchecked_over(&call) > 0 => {
                    let (n, u) = (self.unchecked_over(&call), self.drive.as_ref().map(|d| d.unchecked).unwrap_or(0));
                    self.tool_line(&format!("{} {} · not run: {} lines not checked yet, a check comes first", name, cut(call.arg("path").unwrap_or_default().trim(), 60), u));
                    self.add_result(&call, &tools::command::unchecked_refusal(u, n));
                }
                "edit" | "write" if !self.named_first().is_empty() && call.arg("path").map(|p| crate::review::diff::is_code(p.trim())).unwrap_or(false) => {
                    let first = self.named_first();
                    self.tool_line(&format!("{} · not run: first {}", name, first.join(", ")));
                    self.add_result(&call, &todo::named_first_note(&first));
                }
                "edit" | "write" if self.past_unplanned(&call) => {
                    self.tool_line(&format!("{} · not run: over {} lines of code, plan first (the planner, then the steps)", name, todo::UNPLANNED_LINES));
                    self.add_result(&call, &todo::plan_first_note());
                }
                "write" if self.later_step_file(&call.arg("path").unwrap_or_default()).is_some() => {
                    let (rel, note) = self.later_step_file(&call.arg("path").unwrap_or_default()).unwrap_or_default();
                    self.tool_line(&format!("write {} · not run: a later step's file", cut(&rel, 60)));
                    self.add_result(&call, &note);
                }
                "edit" | "write" if self.plan_only && self.drive.is_none() => {
                    self.tool_line(&format!("{} · not run now: the plan is saved, this goes in its step", name));
                    self.add_result(&call, todo::PLAN_ONLY);
                }
                "edit" | "write" => {
                    // a change that cannot be made asks nothing: the model gets the reason back
                    let preview = match self.file_preview(&call) {
                        Ok(p) => p,
                        Err(e) => {
                            self.tool_line(&format!("{} {} · {}", name, cut(call.arg("path").unwrap_or_default().trim(), 60), cut(&e, 100)));
                            self.add_result(&call, &format!("not {}: {}", if name == "write" { "written" } else { "edited" }, e));
                            continue;
                        }
                    };
                    // it writes a file, as a command does: asked the same way, and Always covers both
                    if self.asks() && !self.commands_ok {
                        let what = call.arg("path").unwrap_or_default();
                        if !self.can_ask() {
                            self.tool_line(&format!("Did not {} {} · no terminal to ask in (/command auto runs it without asking)", name, cut(&what, 60)));
                            self.add_result(&call, "the user could not be asked, so this was not done. They can allow it with /command auto.");
                            continue;
                        }
                        out(&format!("{}{}{}\n", self.c(DIM), preview, r));
                        self.show_choice(&format!("{}{}?{} {}", self.c(BOLD), name, r, what), &RUN_CHOICES);
                        return Step::Confirm(call);
                    }
                    if let Some(s) = self.file_tool(&call, tx) {
                        return s;
                    }
                }
                "command" if self.plan_only && self.drive.is_none() => {
                    self.tool_line("command · not run now: the plan is saved, this goes in its step");
                    self.add_result(&call, todo::PLAN_ONLY);
                }
                "command" => {
                    let cmd = match call.arg("cmd") {
                        Some(c) if !c.trim().is_empty() => c,
                        _ => {
                            self.tool_line("command · no command given");
                            // a call that ran nothing does not use up the message's calls, twice; after that it
                            // counts, so a model that sends empty calls again and again still meets the limit
                            self.empty_calls += 1;
                            if self.empty_calls <= 2 {
                                self.turn_calls = self.turn_calls.saturating_sub(1);
                            }
                            self.add_result(&call, "no command: give {\"cmd\": \"...\"}");
                            continue;
                        }
                    };
                    // the request's named experts or skills not brought in yet: a command that writes code waits too
                    if !self.named_first().is_empty() {
                        let cwd = std::env::current_dir().unwrap_or_default();
                        if let Some(f) = tools::write::writes_code(&cmd, &cwd) {
                            let first = self.named_first();
                            self.tool_line(&format!("Did not run {} · it writes {}: first {}", cut(&cmd, 60), f, first.join(", ")));
                            self.add_result(&call, &todo::named_first_note(&first));
                            continue;
                        }
                    }
                    // no plan yet for this request: a command that writes much code waits for the plan
                    if self.past_unplanned(&call) {
                        let cwd = std::env::current_dir().unwrap_or_default();
                        if let Some(f) = tools::write::writes_code(&cmd, &cwd) {
                            self.tool_line(&format!("Did not run {} · it writes {}, over {} lines of code: plan first (the planner, then the steps)", cut(&cmd, 60), f, todo::UNPLANNED_LINES));
                            self.add_result(&call, &todo::plan_first_note());
                            continue;
                        }
                    }
                    // /steps: a command that writes a code file of more than PART_MOST lines at once (a
                    // here-document) is refused in a step's turn, as a write of that size is
                    if self.drive.is_some() && cmd.lines().count() > tools::command::PART_MOST && (cmd.contains("<<") || cmd.contains('>')) {
                        let cwd = std::env::current_dir().unwrap_or_default();
                        if tools::write::writes_code(&cmd, &cwd).is_some() {
                            let n = cmd.lines().count();
                            self.tool_line(&format!("Did not run {} · {} lines at once (at most {} in a step)", cut(&cmd, 60), n, tools::command::PART_LINES));
                            self.add_result(&call, &tools::command::part_refusal("command", n));
                            continue;
                        }
                    }
                    // the planning only looks at what is here: it installs nothing, unless the request asks for it
                    if self.planning() {
                        let asked = self.request_line.as_deref().map(|l| ["install", "download", "ثبت", "نزل"].iter().any(|w| l.to_lowercase().contains(w))).unwrap_or(false);
                        if let (Some(w), false) = (tools::command::installs(&cmd), asked) {
                            self.tool_line(&format!("Did not run {} · {} installs, and this is the planning", cut(&cmd, 60), w));
                            self.add_result(&call, &todo::install_note(&w));
                            continue;
                        }
                    }
                    // /steps: a step's turn does not commit or change the repository's state unless the request
                    // speaks of git (a worker committed its step on its own and called that its check)
                    if self.drive.is_some() {
                        let asked = self.request_line.as_deref().map(|l| {
                            let l = l.to_lowercase();
                            l.contains("git") || l.contains("commit")
                        });
                        if let (Some(g), false) = (tools::command::git_change(&cmd), asked.unwrap_or(false)) {
                            self.tool_line(&format!("Did not run {} · {} in a step: not asked for", cut(&cmd, 60), g));
                            self.add_result(&call, &todo::git_note(&g));
                            continue;
                        }
                    }
                    // /steps: a command that creates a later step's file is that step's work, as with the write tool
                    if self.drive.is_some() {
                        let cwd = std::env::current_dir().unwrap_or_default();
                        if let Some((rel, note)) = tools::write::writes_code(&cmd, &cwd).and_then(|f| self.later_step_file(&f)) {
                            self.tool_line(&format!("Did not run {} · it creates {}: a later step's file", cut(&cmd, 60), rel));
                            self.add_result(&call, &note);
                            continue;
                        }
                    }
                    // /edit-only: a whole code file written over one that exists is not run (before anything is asked)
                    if self.sw.edit_only {
                        let cwd = std::env::current_dir().unwrap_or_default();
                        if let Some(o) = tools::write::overwrites(&cmd, &cwd) {
                            let how = if o.in_place { "changes" } else { "writes" };
                            let again = if o.in_place { "in place" } else { "again whole" };
                            self.tool_line(&format!("Did not run {} · it {} {} {}: use edit (/edit-only off allows it)", cut(&cmd, 60), how, o.file, again));
                            self.add_result(&call, &format!("not run: {}", o.refusal()));
                            continue;
                        }
                    }
                    if self.asks() && !self.commands_ok {
                        if !self.can_ask() {
                            self.tool_line(&format!("Did not run {} · no terminal to ask in (/command auto runs commands without asking)", cut(&cmd, 60)));
                            self.add_result(&call, "the user could not be asked, so this did not run. They can allow commands with /command auto.");
                            continue;
                        }
                        self.show_choice(&format!("{}run?{} {}", self.c(BOLD), r, cmd), &RUN_CHOICES);
                        return Step::Confirm(call);
                    }
                    return self.start_command(call, cmd, tx);
                }
                "jasosa" => {
                    let action = call.arg("action").unwrap_or_default();
                    if action.trim() == "save" {
                        if let Err(e) = learn::spy::savable(&self.spy, &call.json().and_then(|v| v.get("candidate").and_then(Json::as_str).map(|s| s.to_string()))) {
                            self.tool_line(&format!("Jasosa save · {}", e));
                            self.add_result(&call, &format!("not saved: {}", e));
                            continue;
                        }
                        if !self.sw.approval {
                            if !self.can_ask() {
                                self.tool_line("Jasosa did not save · no terminal to ask in (/approval on saves without asking)");
                                self.add_result(&call, "not saved: the user could not be asked. They can allow it with /approval on.");
                                continue;
                            }
                            let note = call.json().and_then(|v| v.get("candidate").and_then(Json::as_str).map(|s| s.to_string())).unwrap_or_default();
                            let n = self.spy.lock().unwrap().cands.iter().find(|c| c.id == note).map(|c| c.note.clone()).unwrap_or_default();
                            self.show_choice(&format!("{}save this note as a lesson?{} {}", self.c(BOLD), r, n), &SAVE_CHOICES);
                            return Step::Confirm(call);
                        }
                    }
                    return self.start_spy(call, tx);
                }
                "search" => {
                    let q = match call.arg("query") {
                        Some(q) if !q.trim().is_empty() => q,
                        _ => {
                            self.tool_line("search · no query given");
                            self.add_result(&call, "no query: give {\"query\": \"...\"}");
                            continue;
                        }
                    };
                    if !crate::research::proc::have("curl") {
                        self.tool_line("search needs curl (apt install curl, or pkg install curl on Termux)");
                        self.add_result(&call, "search could not run: curl is not installed. Tell the user.");
                        continue;
                    }
                    return self.start_search(call, q, tx);
                }
                _ => {
                    let q = match call.arg("question") {
                        Some(q) if !q.trim().is_empty() => q,
                        _ => {
                            self.tool_line("research · no question given");
                            self.add_result(&call, "no question: give {\"question\": \"...\"}");
                            continue;
                        }
                    };
                    match self.research(q, tx) {
                        Step::Researching(mut rs) => {
                            rs.tool = Some(call);
                            return Step::Researching(rs);
                        }
                        _ => {
                            self.add_result(&call, "the research could not start (see the error above).");
                            continue;
                        }
                    }
                }
            }
        }
    }

    fn tool_line(&self, l: &str) {
        crate::debuglog::log("tool", vec![("line", crate::debuglog::text(l))]);
        out_term(&format!("{}·{} {}\n", self.c(DIM), self.c(RESET), l));
        hub::event("tool", Json::str(&hub::strip_ansi(l)));
    }

    // Repeated calls in a row, outside a step: taken out of the chat and the model asked to go on, then asked for its
    // final answer with no tools. Ending there left the request with no answer at all: a real testing turn ran 20
    // checks, wrote the last one again three times and said nothing of what it had found.
    fn unstick(&mut self, tx: &Sender<Ev>) -> Step {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        let call = self.repeats.last_call().map(|k| crate::looplog::key_text(&k)).unwrap_or_default();
        self.stuck = false;
        self.repeat_run = 0;
        self.last_words = self.rescues >= crate::repeat::RESCUES;
        self.rescues += 1;
        crate::repeat::drop_repeats(&mut self.messages);
        self.messages.push(msg("user", &crate::repeat::stuck_note(&cut(&call, 400), self.last_words)));
        crate::debuglog::log("unstick", vec![("last", Json::Bool(self.last_words))]);
        let how = if self.last_words { "asked for its final answer, with no tools" } else { "taken out of the chat, asked to go on" };
        out(&format!("{}· {} calls in a row repeated earlier ones: {}{}\n", dim, crate::repeat::MAX_RUN, how, r));
        self.save();
        self.request(tx)
    }

    // A repeat (see repeat.rs): the answer is not kept, the model gets a note at the end of the request saying
    // what it was about to repeat, and it is asked again. A second repeat in a row ends the message.
    fn go_back(&mut self, what: &str, note: &str, tx: &Sender<Ev>) -> Step {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        self.backs += 1;
        if self.backs > crate::repeat::MAX_BACKS {
            return self.end_turn("", &format!("{} once more after going back", what), "", "(stopped: it repeated the same answer)", tx);
        }
        out(&format!("{}· {}: went back to before it and asked again{}\n", dim, what, r));
        crate::debuglog::log("repeat", vec![("what", Json::str(what))]);
        tools::tail_note(&mut self.messages, note);
        self.request(tx)
    }

    // A turn that cannot go on (the call limit, repeats): its last message closes the turn's messages, and the
    // turn ends here. A step of /steps is not dropped: it gets one more turn to finish (next_step).
    // `kind` names the loop.md entry it writes ("" when the caller wrote one)
    // `call` is the call that ended it, as looplog::call_text writes it
    fn end_turn(&mut self, kind: &str, what: &str, call: &str, said: &str, tx: &Sender<Ev>) -> Step {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        crate::debuglog::log("end_turn", vec![("what", Json::str(what))]);
        if kind == "call limit" && self.drive.is_none() && self.batch.goes_on() {
            self.went_on = false;
        }
        if !kind.is_empty() {
            let action = if self.drive.is_some() {
                "the turn ended; the step goes on in a turn of its own"
            } else if kind == "call limit" && !self.went_on {
                "the turn ended; the work goes on in a new turn"
            } else {
                "the turn ended"
            };
            self.log_loop(kind, call, what, action);
        }
        self.queue.clear();
        if kind != "call limit" {
            // the model copies what is in the chat: the repeated calls go, the one they repeat stays with its result
            crate::repeat::drop_repeats(&mut self.messages);
        }
        self.messages.push(msg("assistant", said));
        self.save();
        if let Some(dr) = self.drive.as_mut() {
            dr.repeated = (kind != "call limit" && !call.is_empty()).then(|| cut(call, 400));
            out(&format!("{}· {}: this turn ends here{}\n", dim, what, r));
            dr.cut = true;
            dr.looped = kind != "call limit";
            if let Some(s) = self.next_step(tx) {
                return s;
            }
            self.drive = None;
        } else if kind == "call limit" && !self.went_on {
            out(&format!("{}· {}: this turn ends here{}\n", dim, what, r));
            if let Some(s) = self.after_limit(tx) {
                return s;
            }
        } else {
            out(&format!("{}· {}: this message ends here{}\n\n", dim, what, r));
        }
        // a testing turn cut short gave no result: the request does not end as if it had passed
        if std::mem::take(&mut self.testing) {
            self.unshown = Some(match self.result.take() {
                Some(Some(why)) => why,
                _ => "not shown - the testing turn stopped before it was over".into(),
            });
        }
        self.end_jobs();
        Step::Idle
    }

    // A turn cut by the limit of calls: a step of /steps is marked cut (next_step gives it one more turn);
    // otherwise the message goes on in one new turn, where the limit starts again. A second cut ends it.
    fn after_limit(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        // (work in batches, where each turn wrote its part, goes on as long as they do)
        if self.drive.is_none() && self.batch.goes_on() {
            self.went_on = false;
        }
        crate::debuglog::log("call limit", vec![("calls", Json::Num(self.turn_calls as f64)), ("step", Json::Bool(self.drive.is_some()))]);
        if let Some(dr) = self.drive.as_mut() {
            dr.cut = true;
            return None;
        }
        // a test whose answer at the limit says that the work works is over: a new turn would test it all again. One that
        // says what fails is over too: the turn after it is told what failed and to fix it (result_turn), and not only to
        // go on (a real run's went on measuring for twelve minutes and changed nothing)
        if self.went_on || (self.testing && matches!(self.result, Some(None)) && !self.blank) || (self.testing && matches!(self.result, Some(Some(_)))) {
            return None;
        }
        self.went_on = true;
        out(&format!("{}· the limit of {} tool calls was reached before the work was done: going on in a new turn{}\n", self.c(DIM), self.sw.calls, self.c(RESET)));
        Some(self.submit_now(&tools::go_on_prompt(self.sw.calls), tx))
    }

    // an entry of loop.md (looplog.rs); the first one of a chat says where the file is
    fn log_loop(&mut self, kind: &str, what: &str, matched: &str, action: &str) {
        self.sum.repeats += 1;
        let step = self.drive.as_ref().map(|d| {
            let i = self.todo.iter().position(|t| t.text == d.text).map(|i| i + 1).unwrap_or(0);
            format!("{}/{} {}", i, self.todo.len(), d.text)
        });
        let e = crate::looplog::Entry { kind: kind.to_string(), by: "hurairah", what: what.to_string(), matched: matched.to_string(), action: action.to_string(), step };
        self.write_loop(&e);
    }

    fn write_loop(&mut self, e: &crate::looplog::Entry) {
        let path = crate::looplog::path(self.project_root().as_deref());
        match crate::looplog::write(&path, e, crate::research::store::now_secs()) {
            Ok(()) if !self.told_loop => {
                self.told_loop = true;
                out(&format!("{}· the details of each repeat go to {}{}\n", self.c(DIM), path.display(), self.c(RESET)));
            }
            Ok(()) => {}
            Err(err) => out(&format!("{}· could not write {}: {}{}\n", self.c(DIM), path.display(), err, self.c(RESET))),
        }
    }

    fn add_result(&mut self, call: &Call, text: &str) {
        self.repeats.result(&call.id, text);
        hub::event("result", Json::str(&crate::web::view::result_text(text)));
        self.messages.push(tools::result(call, text));
    }

    // the line that redraws while a tool runs
    fn tool_status(&self, t: &ToolRun) {
        if !self.tty || holding() {
            return;
        }
        let l = format!("· {} · {:.1}s (ctrl+c stops it)", t.what, t.started.elapsed().as_secs_f64());
        let l: String = l.chars().take(self.cols.saturating_sub(1)).collect();
        out_status(&format!("\r\x1b[2K{}{}{}", DIM, l, RESET));
    }

    // a call the user said yes to: a command starts; a file tool is done here and the next call goes
    fn run_approved(&mut self, call: Call, cmd: String, tx: &Sender<Ev>) -> Step {
        if call.name == "command" {
            return self.start_command(call, cmd, tx);
        }
        match self.file_tool(&call, tx) {
            Some(s) => s,
            None => self.next_call(tx),
        }
    }

    // the edit a file tool would make, as the diff it gives back, without writing anything (for the question)
    fn file_preview(&self, call: &Call) -> Result<String, String> {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let (args, adds) = self.batch_args(call);
        if call.name == "write" {
            let p = call.arg("path").unwrap_or_default();
            let path = tools::edit::resolve(&cwd, &p)?;
            let append = matches!(args.get("append"), Some(Json::Bool(true))) || args.get("append").and_then(|x| x.as_str()) == Some("true");
            tools::write::check(&path, &tools::edit::shown(&cwd, &path), append, call.arg("content").map(|t| t.lines().count()).unwrap_or(0), &self.written, self.sw.edit_only && !adds)?;
            let content = args.get("content").and_then(|x| x.as_str()).ok_or("write needs \"content\"")?;
            let head: Vec<&str> = content.lines().take(12).collect();
            let more = content.lines().count().saturating_sub(12);
            return Ok(format!("{} {} lines to {}:\n{}{}", if append { "add" } else { "write" }, content.lines().count(), tools::edit::shown(&cwd, &path), head.join("\n"), if more > 0 { format!("\n... {} more", more) } else { String::new() }));
        }
        let (path, f, text) = tools::edit::prepare(&cwd, &args)?;
        let e = tools::edit::apply(&text, &f)?;
        self.edit_guard(&cwd, &path, &e)?;
        Ok(tools::edit::report(&tools::edit::shown(&cwd, &path), &e))
    }

    // /edit-only: an edit that would change more than half of a file (with this step's earlier edits to it) is a
    // rewrite; small files and files this request started are not counted
    fn edit_guard(&self, cwd: &std::path::Path, path: &std::path::Path, e: &tools::edit::Edited) -> Result<(), String> {
        if !self.sw.edit_only || self.written.contains(path) {
            return Ok(());
        }
        let (base, so_far) = self.touched.get(path).copied().unwrap_or((e.before, 0));
        // the lines of the file this edit replaces or takes out (lines it only puts in are not a rewrite)
        if tools::edit::too_big(base, so_far, e.removed.len()) {
            return Err(tools::edit::too_big_note(&tools::edit::shown(cwd, path), base, so_far, e.removed.len()));
        }
        Ok(())
    }

    // /steps: a new file the step being worked on would create that a later open step names and this step does
    // not (its path as the model sees it, and what the model gets back); None when it is this step's to write
    fn later_step_file(&self, path: &str) -> Option<(String, String)> {
        let dr = self.drive.as_ref()?;
        let cwd = std::env::current_dir().ok()?;
        let full = tools::edit::resolve(&cwd, path).ok()?;
        if full.exists() {
            return None;
        }
        let rel = tools::edit::shown(&cwd, &full);
        let (j, text) = todo::later_owner(&self.todo, &dr.text, &rel)?;
        Some((rel.clone(), todo::later_note(&rel, j, &text)))
    }

    // a step's write or edit that would leave more than PART_LINES lines of code unchecked: its lines, else 0. The first
    // part after a check always goes, and so does everything where no command may run.
    fn unchecked_over(&self, call: &Call) -> usize {
        let Some(d) = self.drive.as_ref().filter(|d| d.unchecked > 0 && self.sw.command.on()) else { return 0 };
        if !call.arg("path").map(|p| crate::review::diff::is_code(p.trim())).unwrap_or(false) {
            return 0;
        }
        let n = call.arg(if call.name == "write" { "content" } else { "new" }).map(|t| t.lines().count()).unwrap_or(0);
        if n > 0 && d.unchecked + n > tools::command::PART_LINES { n } else { 0 }
    }

    // edit: the change is made in the folder hurairah runs in (where commands run), and the result goes back
    // (after what it wrote was looked up in the libraries it uses: Some(the step that waits for that))
    fn file_tool(&mut self, call: &Call, tx: &Sender<Ev>) -> Option<Step> {
        let cwd = std::env::current_dir().unwrap_or_default();
        let (args, adds) = self.batch_args(call);
        let path = call.arg("path").unwrap_or_default();
        if call.name == "write" {
            match tools::write::run(&cwd, &args, &self.written, self.sw.edit_only && !adds) {
                Ok(w) => {
                    if w.started {
                        self.written.insert(w.path.clone());
                    }
                    self.count_unplanned(call);
                    if let Some(d) = self.drive.as_mut() {
                        d.changed = true;
                        d.wrote = true;
                        d.looked = false;
                        if crate::review::diff::is_code(path.trim()) {
                            d.unchecked += call.arg("content").map(|t| t.lines().count()).unwrap_or(0);
                        }
                    }
                    let line = format!("Wrote {} · {} lines", cut(path.trim(), 60), w.lines);
                    // placeholder data (a table of zeros) is said at once, while the step can still fill it in
                    let zeros = std::fs::read_to_string(&w.path).ok().and_then(|t| tools::write::zero_run(&t));
                    let text = match zeros {
                        Some(n) => format!("{}\n\n{}", w.text, tools::write::zero_note(n)),
                        None => w.text.clone(),
                    };
                    return self.written_result(call, &text, &line, tx);
                }
                Err(e) => {
                    self.tool_line(&format!("Write {} · {}", cut(path.trim(), 60), cut(&e, 100)));
                    self.add_result(call, &format!("not written: {}", e));
                }
            }
            return None;
        }
        let mut checked = None;
        let got = tools::edit::run_checked(&cwd, &args, |p, e| {
            self.edit_guard(&cwd, p, e)?;
            checked = Some(p.to_path_buf());
            Ok(())
        });
        match got {
            Ok((text, e)) => {
                self.count_unplanned(call);
                if let Some(p) = checked {
                    let t = self.touched.entry(p).or_insert((e.before, 0));
                    t.1 += e.removed.len();
                }
                if let Some(d) = self.drive.as_mut() {
                    d.changed = true;
                    d.wrote = true;
                    d.looked = false;
                    if crate::review::diff::is_code(path.trim()) {
                        d.unchecked += e.added.len();
                    }
                }
                let what = if e.removed.is_empty() { format!("+{} lines at {}", e.added.len(), e.start) } else { format!("lines {}-{} → {} lines", e.start, e.start + e.removed.len() - 1, e.added.len()) };
                let line = format!("Edited {} · {}", cut(path.trim(), 60), what);
                return self.written_result(call, &text, &line, tx);
            }
            Err(e) => {
                self.tool_line(&format!("Edit {} · {}", cut(path.trim(), 60), cut(&e, 100)));
                self.add_result(call, &format!("not edited: {}", e));
            }
        }
        None
    }

    // the sources of the libraries the project names are read while the plan is finished, for the steps
    fn fetch_libs(&self) {
        let Some(root) = self.project_root() else { return };
        let files: Vec<String> = self.index.iter().map(|f| f.path.clone()).collect();
        let (shelf, web) = (self.libs.clone(), self.sw.search);
        thread::spawn(move || {
            let cache = crate::session::home().join("libs");
            for fam in ["js", "py", "rs", "c"] {
                if files.iter().any(|f| tools::libs::family(f) == fam) {
                    shelf.lock().unwrap_or_else(|e| e.into_inner()).open(&root, &files, fam, &cache, web, &AtomicBool::new(false));
                }
            }
        });
    }

    // What a write or an edit gives back. The calls in the new text are first looked up in the source of the libraries
    // the project names (tools::libs), on a thread of its own; with nothing to look up the result is given at once.
    fn written_result(&mut self, call: &Call, text: &str, line: &str, tx: &Sender<Ev>) -> Option<Step> {
        self.batch.wrote();
        let new = call.arg(if call.name == "write" { "content" } else { "new" }).unwrap_or_default();
        let cwd = std::env::current_dir().unwrap_or_default();
        let path = call.arg("path").and_then(|p| tools::edit::resolve(&cwd, p.trim()).ok());
        let place = self.project_root().zip(path).and_then(|(r, p)| p.strip_prefix(&r).ok().map(|x| x.to_string_lossy().to_string()).map(|x| (r.clone(), x)));
        let Some((root, rel)) = place.filter(|(_, rel)| !tools::libs::family(rel).is_empty() && !new.trim().is_empty()) else {
            self.tool_line(line);
            // (a program in a language whose libraries are not looked up: a shell script)
            let code = call.arg("path").map(|p| crate::review::diff::is_code(p.trim())).unwrap_or(false);
            match code.then(|| self.small_note(call, text)).flatten() {
                Some(n) => self.add_result(call, &format!("{}\n\n{}", text, n)),
                None => self.add_result(call, text),
            }
            return None;
        };
        let mut files: Vec<String> = self.index.iter().map(|f| f.path.clone()).collect();
        // the index is from the request's start: what was written since is added
        for p in self.written.iter().chain(self.touched.keys()).filter_map(|p| p.strip_prefix(&root).ok()).map(|p| p.to_string_lossy().to_string()).chain([rel.clone()]) {
            if !files.contains(&p) {
                files.push(p);
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (c, tx, call2, shelf, web) = (cancel.clone(), tx.clone(), call.clone(), self.libs.clone(), self.sw.search);
        let (text, line) = (text.to_string(), line.to_string());
        thread::spawn(move || {
            let cache = crate::session::home().join("libs");
            // a panic in here must not leave the turn waiting: the write itself is done
            let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shelf.lock().unwrap_or_else(|e| e.into_inner()).look(&root, &files, &rel, &new, &cache, web, &c))).ok().flatten();
            let (text, line) = match got {
                Some(f) => {
                    let what = match (f.names, f.wrong) {
                        (0, _) => "a library's source could not be read".to_string(),
                        (n, 0) => format!("looked up {} function{}", n, if n == 1 { "" } else { "s" }),
                        (n, w) => format!("looked up {} function{}, {} called wrongly", n, if n == 1 { "" } else { "s" }, w),
                    };
                    (format!("{}\n\n{}", text, f.text), format!("{} · {}", line, what))
                }
                None => (text, line),
            };
            let _ = tx.send(Ev::ToolEnd(call2, text, line));
        });
        let t = ToolRun { call: call.clone(), what: "looking up the functions it calls".into(), started: Instant::now(), cancel };
        self.tool_status(&t);
        Some(Step::Tool(t))
    }

    fn start_command(&mut self, call: Call, cmd: String, tx: &Sender<Ev>) -> Step {
        // a command in a step's turn that runs or builds the code counts as its check (`git commit`, `ls` do not)
        if let Some(d) = self.drive.as_mut() {
            if tools::command::is_check(&cmd) {
                d.ran = true;
            }
        }
        let background = call.json().and_then(|v| v.get("background").cloned()).map(|b| matches!(b, Json::Bool(true)) || b.as_str() == Some("true")).unwrap_or(false);
        // the testing turn: a program started (a background job is one) counts as a run; `ls`, `file`, a build do not
        if self.run_check == Some(false) && (background || tools::command::runs_program(&cmd)) {
            self.run_check = Some(true);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (c, tx, call2) = (cancel.clone(), tx.clone(), call.clone());
        // background: a server or another command with no end runs on as a job
        if background {
            let jobs = self.jobs.clone();
            let what = format!("starting {}", cut(&cmd, 60));
            thread::spawn(move || {
                let (text, line) = match jobs.lock().unwrap().start(&cmd) {
                    Ok((id, text)) => (text, format!("Started job {} · {}", id, cut(&cmd, 60))),
                    Err(e) => (format!("could not start: {}", e), format!("Job {} · failed: {}", cut(&cmd, 60), e)),
                };
                let _ = tx.send(Ev::ToolEnd(call2, text, line));
            });
            let t = ToolRun { call, what, started: Instant::now(), cancel };
            self.tool_status(&t);
            return Step::Tool(t);
        }
        let what = format!("running {}", cut(&cmd, 60));
        thread::spawn(move || {
            let (text, line) = match tools::command::run(&cmd, Duration::from_secs(60), &c) {
                Ok(ran) => match tools::command::parts_note(&cmd).or_else(|| tools::command::lookup_note(&cmd)).or_else(|| tools::command::link_note(&cmd, &ran.text())) {
                    Some(n) => (format!("{}\n\n{}", ran.text(), n), format!("Ran {} · {}", cut(&cmd, 60), ran.summary())),
                    None => (ran.text(), format!("Ran {} · {}", cut(&cmd, 60), ran.summary())),
                },
                Err(e) => (format!("could not run: {}", e), format!("Ran {} · failed: {}", cut(&cmd, 60), e)),
            };
            let _ = tx.send(Ev::ToolEnd(call2, text, line));
        });
        let t = ToolRun { call, what, started: Instant::now(), cancel };
        self.tool_status(&t);
        Step::Tool(t)
    }

    // a read of a job that has nothing new: it waits for output or the job's end, on its own thread, so a model that
    // waits for a job does not spend its calls on asking
    fn wait_job(&mut self, call: Call, tx: &Sender<Ev>) -> Step {
        let cancel = Arc::new(AtomicBool::new(false));
        let (c, tx, call2, jobs, id) = (cancel.clone(), tx.clone(), call.clone(), self.jobs.clone(), job_id(&call));
        thread::spawn(move || {
            let t = Instant::now();
            while t.elapsed() < tools::jobs::READ_WAIT && !c.load(Ordering::Relaxed) && jobs.lock().unwrap().quiet(id) {
                thread::sleep(Duration::from_millis(100));
            }
            let text = jobs.lock().unwrap().read(id);
            let _ = tx.send(Ev::ToolEnd(call2, text, format!("Job {} · read", id)));
        });
        let t = ToolRun { call, what: format!("waiting for job {}", id), started: Instant::now(), cancel };
        self.tool_status(&t);
        Step::Tool(t)
    }

    // a jasosa call on its own thread: ask, note or save
    fn start_spy(&mut self, call: Call, tx: &Sender<Ev>) -> Step {
        let cancel = Arc::new(AtomicBool::new(false));
        let c = learn::spy::Ctx {
            ep: self.ep.clone(),
            model: self.model.id.clone(),
            jasosa: self.jasosa.clone().unwrap_or_default(),
            effort: self.effort_now(),
            judge_effort: self.judge_effort(),
            cancel: cancel.clone(),
        };
        let saved: Vec<(String, String)> = self.lessons_all().into_iter().filter(|l| !l.prompt.trim().is_empty()).map(|l| (l.id, l.prompt)).collect();
        let (tx, call2, spy) = (tx.clone(), call.clone(), self.spy.clone());
        let v = call.json().unwrap_or(Json::Null);
        let s = |k: &str| v.get(k).and_then(|x| x.as_str().map(|s| s.to_string()).or_else(|| x.as_f64().map(|n| n.to_string())));
        let step = v.get("step").and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))).filter(|n| *n >= 0.0).map(|n| n as u64);
        let action = s("action").unwrap_or_default().trim().to_lowercase();
        let (prompt, answer, trace, note, cand, words) = (s("prompt"), s("answer"), s("trace"), s("note"), s("candidate"), s("keywords"));
        let what = format!("jasosa {}", action);
        thread::spawn(move || {
            let r = match action.as_str() {
                "ask" => learn::spy::ask(&spy, &c, &prompt, &answer),
                "note" => learn::spy::note(&spy, &c, &trace, step, &note),
                "save" => learn::spy::save(&spy, &c, &cand, &words, &saved),
                _ => Err("action must be ask, note or save".into()),
            };
            let (text, line) = match r {
                Ok(x) => x,
                Err(e) => (format!("could not: {}", e), format!("Jasosa {} · {}", action, cut(&e, 100))),
            };
            let _ = tx.send(Ev::ToolEnd(call2, text, line));
        });
        let t = ToolRun { call, what, started: Instant::now(), cancel };
        self.tool_status(&t);
        Step::Tool(t)
    }

    fn start_search(&mut self, call: Call, q: String, tx: &Sender<Ev>) -> Step {
        let cancel = Arc::new(AtomicBool::new(false));
        let (c, tx, call2, searx) = (cancel.clone(), tx.clone(), call.clone(), self.searx.clone());
        let what = format!("searching \"{}\"", cut(&q, 60));
        thread::spawn(move || {
            let tmp = std::env::temp_dir().join(format!("hurairah-search-{}-{}", std::process::id(), call2.id));
            let mut web = RealWeb::default();
            let (text, line) = match tools::search::run(&mut web, &q, searx.as_deref(), &tmp, &c) {
                Ok(f) => {
                    let pages = if f.read == 1 { "1 page".to_string() } else { format!("{} pages", f.read) };
                    (f.text, format!("Searched \"{}\" · {} results, read {}", cut(&q, 60), f.hits, pages))
                }
                Err(e) if c.load(Ordering::Relaxed) => (format!("search stopped by the user: {}", e), format!("Searched \"{}\" · stopped", cut(&q, 60))),
                Err(e) => (format!("search failed: {}", e), format!("Searched \"{}\" · failed: {}", cut(&q, 60), e)),
            };
            let _ = std::fs::remove_dir_all(&tmp);
            let _ = tx.send(Ev::ToolEnd(call2, text, line));
        });
        let t = ToolRun { call, what, started: Instant::now(), cancel };
        self.tool_status(&t);
        Step::Tool(t)
    }

    fn tool_done(&mut self, call: &Call, text: &str, line: &str, tx: &Sender<Ev>) -> Step {
        if self.tty {
            out_term("\r\x1b[2K");
        }
        hub::status("");
        if call.name == LOOK_STEP {
            return self.looked(text, tx);
        }
        if call.name == BEFORE {
            return self.looked_before(&call.args, text, line, tx);
        }
        if call.name == PROVE {
            return self.proved(&call.args, text, tx);
        }
        self.seen_by(call, text);
        self.tool_line(line);
        if matches!(call.name.as_str(), "write" | "edit") && text.contains(tools::libs::WRONG) {
            let cwd = std::env::current_dir().unwrap_or_default();
            self.miscalled.extend(call.arg("path").and_then(|p| tools::edit::resolve(&cwd, p.trim()).ok()));
        }
        // a step's last command and how it ended: /fission's report says it from this, not from the model
        if call.name == "command" && !call.json().and_then(|v| v.get("background").cloned()).map(|b| matches!(b, Json::Bool(true)) || b.as_str() == Some("true")).unwrap_or(false) {
            // only a command that runs or builds the code is a check: a worker's step was reported done on its
            // `git commit` exiting 0
            let cmd = call.arg("cmd").unwrap_or_default();
            let strong = tools::command::runs_or_builds(&cmd);
            self.count_unplanned(call);
            // a step tried again has to show that it works, also when its new worker wrote nothing
            let again = self.fission.as_ref().and_then(|r| r.current.as_ref().map(|c| r.tries_of(&c.text) > 0)).unwrap_or(false);
            if let (Some(d), true) = (self.drive.as_mut(), strong) {
                d.unchecked = 0;
            }
            if let (Some(d), true) = (self.drive.as_mut(), tools::command::may_change(&cmd)) {
                let wrote = tools::command::writes_file(&cmd);
                d.wrote |= wrote;
                d.looked &= !wrote;
                d.changed = true;
            }
            if let (Some(d), true) = (self.drive.as_mut(), tools::command::is_check(&cmd)) {
                if strong || !d.firm {
                    d.check = Some(crate::fission::check_of(&cmd, text));
                    d.changed = false;
                    d.firm = strong && (d.wrote || again);
                }
            }
            self.own_look(&cmd, text);
        }
        if let (true, "command", Some(b)) = (self.testing, call.name.as_str(), tools::look::blank(text)) {
            self.blank = b;
        }
        // a step that only reads: said once, at half of its calls, while there are calls left to write with
        let (used, limit) = (self.turn_calls, self.sw.calls);
        let note = self.drive.as_mut().filter(|d| !d.wrote && !d.nudged && used * 2 >= limit && limit >= 8).map(|d| {
            d.nudged = true;
            todo::reading_note(used, limit)
        }).or_else(|| (self.planning() && self.plan_looks == todo::PLAN_LOOKS).then(|| todo::plan_now_note(self.plan_looks))).or_else(|| self.small_note(&call, text));
        let note = self.batch_note(call, text).or(note);
        let noted = note.map(|n| format!("{}\n\n{}", text, n));
        let text = noted.as_deref().unwrap_or(text);
        // a build or a test that failed outside a step: its errors become fix steps, not a fix in this turn
        if call.name == "command" && self.fix_on() {
            let cwd = std::env::current_dir().unwrap_or_default();
            let mut errs = tools::errors::failed(text, &cwd);
            // errors in what was made only for the test get no steps: the turn that wrote it fixes it or leaves it
            if let (false, Some(root)) = (errs.is_empty(), self.project_root()) {
                let own: Vec<std::path::PathBuf> = self.test_files().iter().map(|f| root.join(f)).collect();
                errs.retain(|e| !own.contains(&cwd.join(&e.file)));
            }
            // few of them, or work small enough to have no plan: the turn that met them fixes them where it is
            let small = !self.listed && (1..=todo::UNPLANNED_MOST).contains(&self.unplanned);
            if errs.len() > tools::errors::FEW && !small {
                self.add_result(call, &format!("{}\n\n{}", text, tools::errors::stop_note(errs.len())));
                return self.errors_to_steps(call.arg("cmd").unwrap_or_default(), errs, tx);
            }
        }
        self.add_result(call, text);
        self.next_call(tx)
    }

    // /fission works only on top of /steps and /todo
    fn fission_on(&self) -> bool {
        self.sw.fission && self.sw.steps && self.sw.todo
    }

    // many errors become fix steps when no step drives the work (a turn of its own, the testing turn, a review's fix
    // turn); inside a step, the step fixes its own check (with the edit tool)
    fn fix_on(&self) -> bool {
        self.sw.steps && self.sw.todo && self.drive.is_none() && !self.plan_only && self.fix_planning.is_none() && self.fix_rounds < tools::errors::MAX_ROUNDS
    }

    // the turn ends here (the calls left are not run) and the planner gets the errors, to make the fix steps
    fn errors_to_steps(&mut self, cmd: String, errs: Vec<tools::errors::Error>, tx: &Sender<Ev>) -> Step {
        for c in std::mem::take(&mut self.queue) {
            self.add_result(&c, "not run: the command failed, and its errors become fix steps first");
        }
        self.messages.push(msg("assistant", "The command failed; its errors become fix steps."));
        self.save();
        let cwd = std::env::current_dir().unwrap_or_default();
        let groups = tools::errors::group(&errs, &cwd);
        let places: Vec<String> = errs.iter().map(|e| e.place()).collect();
        out(&format!(
            "{}· {} failed with {} error{} ({}): the planner makes them fix steps{}\n",
            self.c(DIM),
            cut(&cmd, 60),
            errs.len(),
            if errs.len() == 1 { "" } else { "s" },
            cut(&places.join(", "), 100),
            self.c(RESET)
        ));
        self.fix_rounds += 1;
        // what the cut turn wrote before the failure is reviewed with the first fix step (a step's own snapshot
        // would start after it and leave it out)
        if self.fix_part.is_none() {
            self.fix_part = self.part.take();
        }
        self.fix_known.extend(errs.into_iter().map(|e| (e, cmd.clone())));
        // the planner's instructions come with the errors when this request has not had them yet
        let planner = if self.planner_used { None } else { Some(self.planner_text()) };
        self.planner_used = true;
        self.plan_asked = true;
        self.drive = None;
        let prompt = tools::errors::plan_prompt(&cmd, &groups, planner.as_deref());
        self.fix_planning = Some((cmd, groups));
        self.submit_now(&prompt, tx)
    }

    // the planner's turn for the errors is over: a group it left without a step gets one, made from the errors
    fn fix_fallback(&mut self) {
        let Some((cmd, groups)) = self.fix_planning.take() else { return };
        let open: Vec<&str> = self.todo.iter().filter(|t| !t.done).map(|t| t.text.as_str()).collect();
        let items: Vec<todo::Item> = tools::errors::missing(&groups, &open).iter().map(|g| todo::Item { text: tools::errors::step_text(g, &cmd), ..todo::Item::default() }).collect();
        if items.is_empty() {
            return;
        }
        out(&format!("{}· {} error group{} had no fix step in the to-do list: added{}\n", self.c(DIM), items.len(), if items.len() == 1 { "" } else { "s" }, self.c(RESET)));
        let at = todo::next_open(&self.todo).unwrap_or(self.todo.len());
        self.todo.splice(at..at, items);
        for l in todo::lines(&self.todo) {
            out(&format!("{}\n", todo_line(&l, self.tty)));
        }
        self.todo_new = true;
    }

    // a key while the command waits for a yes: Enter runs it, n declines, a runs this and the rest of
    // the chat's commands, Ctrl+C declines and stops the answer
    // an approval question as a list like the / menu (on a terminal; a pipe gets the text question)
    pub(super) fn show_choice(&mut self, question: &str, opts: &[(&str, &str)]) {
        self.show_choice_at(question, opts, 0);
    }

    // the choice with row `pick` picked when it shows (Enter takes it)
    pub(super) fn show_choice_at(&mut self, question: &str, opts: &[(&str, &str)], pick: usize) {
        self.choice_q = Some((question.to_string(), opts.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()));
        self.pick = pick.min(opts.len().saturating_sub(1));
        out_term(&format!("{}\n", question)); // the page asks it itself, with buttons
        self.draw_choice(opts, false);
    }

    fn draw_choice(&self, opts: &[(&str, &str)], redraw: bool) {
        let mut s = String::new();
        if redraw {
            s.push_str(&cursor_up(opts.len() - 1));
        }
        s.push_str("\r\x1b[J");
        let rows = choice_rows(opts, self.pick, self.cols.max(20));
        let lines: Vec<String> = rows.iter().map(|(l, sel)| format!("{}{}{}", if *sel { self.c(INV) } else { "" }, l, self.c(RESET))).collect();
        s.push_str(&lines.join("\r\n"));
        out_term(&s);
    }

    // Up and Down move the pick; anything else is a key for the caller (Enter as the picked row's letter)
    pub(super) fn move_choice(&mut self, k: Key, opts: &[(&str, &str)]) -> Option<Key> {
        let letters: Vec<char> = opts.iter().map(|(n, _)| n.chars().next().unwrap_or('y').to_ascii_lowercase()).collect();
        let (sel, key) = choice_key(k, self.pick, opts.len(), &letters);
        self.pick = sel;
        match key {
            None => {
                self.draw_choice(opts, true);
                None
            }
            Some(k) => Some(k),
        }
    }

    // the rows go, the answer stays as one line
    pub(super) fn end_choice(&mut self, opts: &[(&str, &str)], took: usize) {
        out_term(&format!("{}\r\x1b[J{}  {}{}\n", cursor_up(opts.len() - 1), self.c(DIM), opts[took.min(opts.len() - 1)].0, self.c(RESET)));
    }

    // a key while a jasosa save waits for a yes
    // (name, description, body, project?) of a skill save call; scope defaults to project when there is one
    fn skill_args(&self, call: &Call) -> (String, String, String, bool) {
        let g = |k: &str| call.arg(k).unwrap_or_default();
        let project = match g("scope").trim() {
            "global" => false,
            "project" => true,
            _ => self.project_root().is_some(),
        };
        (g("name").trim().to_string(), g("description").trim().to_string(), g("body"), project)
    }

    fn skill_save(&mut self, call: &Call) {
        let (name, desc, body, project) = self.skill_args(call);
        match crate::skills::save(self.project_root().as_deref(), &name, &desc, &body, project) {
            Ok(f) => {
                self.tool_line(&format!("Skill {} saved · {}", name, f.display()));
                self.add_result(call, &format!("saved: {}. It is in the skill index from now on.", f.display()));
            }
            Err(e) => {
                self.tool_line(&format!("Skill not saved · {}", cut(&e, 70)));
                self.add_result(call, &format!("not saved: {}", e));
            }
        }
    }

    fn skill_key(&mut self, k: Key, call: Call, tx: &Sender<Ev>) -> Option<Step> {
        let k = self.move_choice(k, &SAVE_CHOICES)?;
        match k {
            Key::Char('y') | Key::Char('Y') => {
                self.end_choice(&SAVE_CHOICES, 0);
                self.skill_save(&call);
                Some(self.next_call(tx))
            }
            Key::Char('n') | Key::Char('N') => {
                self.end_choice(&SAVE_CHOICES, 1);
                self.tool_line("Skill not saved · you declined");
                self.add_result(&call, "not saved: the user declined. Ask what to change in the draft.");
                Some(self.next_call(tx))
            }
            Key::CtrlC => {
                self.end_choice(&SAVE_CHOICES, 1);
                self.tool_line("Skill not saved · stopped");
                self.add_result(&call, "the user stopped this");
                for c in std::mem::take(&mut self.queue) {
                    self.add_result(&c, "not run: the user stopped");
                }
                self.messages.push(msg("assistant", "(stopped)"));
                self.save();
                out("\n");
                Some(Step::Idle)
            }
            _ => None,
        }
    }

    fn spy_key(&mut self, k: Key, call: Call, tx: &Sender<Ev>) -> Option<Step> {
        let k = self.move_choice(k, &SAVE_CHOICES)?;
        match k {
            Key::Char('y') | Key::Char('Y') => {
                self.end_choice(&SAVE_CHOICES, 0);
                Some(self.start_spy(call, tx))
            }
            Key::Char('n') | Key::Char('N') => {
                self.end_choice(&SAVE_CHOICES, 1);
                self.tool_line("Jasosa did not save · you declined");
                self.add_result(&call, "not saved: the user declined");
                Some(self.next_call(tx))
            }
            Key::CtrlC => {
                self.end_choice(&SAVE_CHOICES, 1);
                self.tool_line("Jasosa did not save · stopped");
                self.add_result(&call, "the user stopped this");
                for c in std::mem::take(&mut self.queue) {
                    self.add_result(&c, "not run: the user stopped");
                }
                self.messages.push(msg("assistant", "(stopped)"));
                self.save();
                out("\n");
                Some(Step::Idle)
            }
            _ => None,
        }
    }

    fn confirm_key(&mut self, k: Key, call: Call, tx: &Sender<Ev>) -> Option<Step> {
        if call.name == "jasosa" {
            return self.spy_key(k, call, tx);
        }
        if call.name == "skill" {
            return self.skill_key(k, call, tx);
        }
        let cmd = if call.name == "command" { call.arg("cmd") } else { call.arg("path") }.unwrap_or_default();
        let k = match self.move_choice(k, &RUN_CHOICES) {
            Some(k) => k,
            None => return None,
        };
        match k {
            Key::Char('y') | Key::Char('Y') => {
                self.end_choice(&RUN_CHOICES, 0);
                Some(self.run_approved(call, cmd, tx))
            }
            Key::Char('a') | Key::Char('A') => {
                self.end_choice(&RUN_CHOICES, 2);
                self.commands_ok = true;
                Some(self.run_approved(call, cmd, tx))
            }
            Key::Char('n') | Key::Char('N') => {
                self.end_choice(&RUN_CHOICES, 1);
                self.tool_line(&format!("Did not run {} · you declined", cut(&cmd, 60)));
                self.add_result(&call, "the user declined to run this");
                Some(self.next_call(tx))
            }
            Key::CtrlC => {
                self.end_choice(&RUN_CHOICES, 1);
                self.tool_line(&format!("Did not run {} · stopped", cut(&cmd, 60)));
                self.add_result(&call, "the user stopped this");
                for c in std::mem::take(&mut self.queue) {
                    self.add_result(&c, "not run: the user stopped");
                }
                self.messages.push(msg("assistant", "(stopped)"));
                self.save();
                out("\n");
                Some(Step::Idle)
            }
            _ => None,
        }
    }
}

enum Step {
    Idle,
    Answering(Answer),
    Researching(Researching),
    Tool(ToolRun),
    Confirm(Call), // waiting for the user's yes to run a command
    Learning(Learning),
    Review(Box<(flow::Draft, flow::Input)>),   // a lesson draft, waiting for y, e or n
    EditNote(Box<(flow::Draft, flow::Input)>), // the line being typed is the new note
    FactReview(Box<(factflow::Draft, factflow::Input)>), // a fact draft, waiting for y, e or n
    FactEdit(Box<(factflow::Draft, factflow::Input)>),   // the line being typed is the new fact
    LearnKind(Box<KindPending>),               // waiting for c (correction) or t (topic)
    Initing(Learning),             // /init running on its own thread
    InitReview(Box<InitPending>),  // AGENTS.md and notes, waiting for y, e or n
    InitAsk(Box<InitPending>),     // the line being typed answers one of /init's questions
    InitCheck(Box<InitPending>),   // waiting for the user's yes to run a build or test command
    Probing(Learning),             // /init's project lessons running on their own thread
    ProbeReview(Box<ProbeDone>),   // the line being typed picks the project lessons to save
    Topic(TopicRun),               // a topic being learned on its own thread (maybe waiting for a yes)
    TopicAgain(Box<crate::research::topic::Topic>),  // the topic was learned before: go on? [Y/n]
    TopicRemove(Box<crate::research::topic::Topic>), // /learn remove T1: sure? [y/N]
    AdviseAsk(Box<AdvisePending>),    // /advisor: a question waiting for its option, or for the typed answer
    AdviseReview(Box<AdvisePending>), // /advisor: the new prompt, waiting for yes or no
    ContinueAsk(Box<Cut>),            // /continue: the server stopped while answering: go on? [Enter: yes · n: no]
    ContinueWait(Waiting),            // /continue: waiting for the server to answer again, then the answer goes on
    Quit,
}

// An answer the server stopped in (it went away, its stream ended early, or it went silent): what it had, so it
// can go on from there. `live` is the answer itself when it was cut in this run (a chat opened with /resume has
// only what was saved); `res` is how its stream ended, for when it does not go on.
struct Cut {
    as_text: bool,             // it asked for calls as text
    think: String,
    content: String,
    resume_id: Option<String>,
    req: Json,
    why: String,
    live: Option<(Box<Answer>, Result<(), StreamError>)>,
}

// how many answers in a row that are only calls without arguments are dropped and asked for again
const BARE_ASKS: usize = 2;

// waiting for the server to answer again (/health), on its own thread; Ctrl+C stops
struct Waiting {
    cut: Box<Cut>,
    cancel: Arc<AtomicBool>,
    started: Instant,
}

// the longest wait for a server to come back before the answer is given up (a model can take minutes to load)
const WAIT_MAX: Duration = Duration::from_secs(15 * 60);

fn spawn_input(tx: Sender<Ev>, tty: bool) {
    thread::spawn(move || {
        if tty {
            let mut stdin = io::stdin().lock();
            let mut buf = [0u8; 4096];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(Ev::Bytes(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
        } else {
            for line in io::stdin().lock().lines() {
                match line {
                    // an empty line goes too: it takes the recommended option of an advisor's question
                    Ok(l) => {
                        if tx.send(Ev::Line(l)).is_err() {
                            return;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
        let _ = tx.send(Ev::InputClosed);
    });
}

// The rows of an approval question, drawn like the / menu: a name and what it does. Enter takes the
// highlighted one; the first letter takes one at once.
pub const SAVE_CHOICES: [(&str, &str); 2] = [("Yes", "save it as a lesson"), ("No", "do not save it")];
pub const RUN_CHOICES: [(&str, &str); 3] = [("Yes", "run it"), ("No", "do not run it"), ("Always", "yes for the rest of this chat")];
pub const CHECK_CHOICES: [(&str, &str); 3] = [("Yes", "run this check"), ("No", "skip it"), ("All", "yes for all the checks")];

// the text of each row and whether it is the picked one; "›" marks it where there is no colour
// the cursor up n rows; nothing for 0 (a terminal reads "ESC[0A" as one row up, which wiped the line above a
// choice that has one row, like a question with only "Your answer:")
pub fn cursor_up(n: usize) -> String {
    if n == 0 { String::new() } else { format!("\x1b[{}A", n) }
}

pub fn choice_rows(opts: &[(&str, &str)], sel: usize, cols: usize) -> Vec<(String, bool)> {
    opts.iter()
        .enumerate()
        .map(|(i, (name, what))| {
            let line: String = format!("{} {:<8} {}", if i == sel { "›" } else { " " }, name, what).chars().take(cols.saturating_sub(1)).collect();
            (line, i == sel)
        })
        .collect()
}

// Up and Down (and Tab) move the pick and redraw the rows: None. Enter becomes the key of the picked row
// (y, n or a); any other key comes back as it is.
pub fn choice_key(k: Key, sel: usize, n: usize, letters: &[char]) -> (usize, Option<Key>) {
    match k {
        Key::Up => ((sel + n - 1) % n, None),
        Key::Down | Key::Tab => ((sel + 1) % n, None),
        Key::Cr | Key::Lf => (sel, Some(Key::Char(letters[sel.min(n - 1)]))),
        k => (sel, Some(k)),
    }
}

// Redraws the input line and the menu under it. Remembers how far the cursor is below the
// start of the input (a long line wraps), so the next draw starts from the right place.
#[derive(Default)]
struct Screen {
    up: usize, // rows from the start of the input to the cursor
    cols: usize,
}

impl Screen {
    fn draw(&mut self, ed: &Editor, items: &[Item]) {
        self.draw_as(ed, items, true)
    }

    // The row above the input (left plain), the input (it may wrap, grey while typing); then the menu.
    // `up` is from the row above to the cursor, so the next draw starts there.
    fn draw_as(&mut self, ed: &Editor, items: &[Item], band: bool) {
        if self.cols == 0 {
            self.cols = term::size().1;
        }
        let cols = self.cols;
        let mut s = String::from("\r");
        if self.up > 0 {
            s.push_str(&format!("\x1b[{}A", self.up));
        }
        s.push_str("\x1b[J");
        let text = shown(&ed.buf);
        if band {
            s.push_str(&format!("\r\n{}{}{}", BAND, BAND_PROMPT, text));
        } else {
            s.push_str(&format!("\r\n{}{}", PROMPT, text));
        }
        let w = PROMPT_WIDTH + text.chars().count();
        let cw = PROMPT_WIDTH + shown(&ed.buf[..ed.at()]).chars().count();
        // after exactly `cols` cells the cursor waits at the last column (deferred wrap); a cursor inside
        // the line at such a place is at the start of the next row
        let (row, col) = if cw == w && w > 0 && w.is_multiple_of(cols) { (w / cols - 1, cols) } else { (cw / cols, cw % cols) };
        let end = if w > 0 && w.is_multiple_of(cols) { w / cols - 1 } else { w / cols };
        if band {
            // the rest of the last row grey too; not when the text ends at the edge (the erase would take its
            // last letter), where the row is full already
            if !(w > 0 && w.is_multiple_of(cols)) {
                s.push_str("\x1b[K");
            }
            s.push_str(RESET);
        }
        // the menu shows one page of MENU_PAGE items: the page of the selected item
        let sel = selected(items, ed.sel);
        let start = sel.unwrap_or(0) / MENU_PAGE * MENU_PAGE;
        let page = &items[start.min(items.len())..(start + MENU_PAGE).min(items.len())];
        for (k, it) in page.iter().enumerate() {
            let i = start + k;
            let line: String = format!("  {:<10} {}", it.text, it.desc).chars().take(cols.saturating_sub(1)).collect();
            let look = if !it.enabled {
                GREY
            } else if Some(i) == sel {
                INV
            } else {
                "" // plain, so a grey item stands out
            };
            s.push_str(&format!("\r\n{}{}{}", look, line, RESET));
        }
        let pages = items.len().div_ceil(MENU_PAGE);
        let footer = pages > 1;
        if footer {
            let text = format!("  page {}/{} · ← → turns the page", start / MENU_PAGE + 1, pages);
            s.push_str(&format!("\r\n{}{}{}", DIM, text.chars().take(cols.saturating_sub(1)).collect::<String>(), RESET));
        }
        // back up from the end of the text (or the menu under it) to the cursor's row
        let lift = page.len() + footer as usize + end - row;
        if lift > 0 {
            s.push_str(&format!("\x1b[{}A", lift));
        }
        s.push('\r');
        if col > 0 {
            s.push_str(&format!("\x1b[{}C", col.min(cols - 1)));
        }
        self.up = row + 1;
        out_term(&s);
    }

    // the line as it is, without the menu or the band: before it is sent, or the input is left
    fn clear_menu(&mut self, ed: &Editor) {
        self.draw_as(ed, &[], false);
    }
}

// the server refused a request because of the tools in it (llama-server without --jinja, or a
// template with no tool support): the chat goes on in text mode
fn refuses_tools(e: &str) -> bool {
    let e = e.to_lowercase();
    e.contains("jinja") || e.contains("tool")
}

// leaving hurairah stops every job too
impl Drop for Repl {
    fn drop(&mut self) {
        if let Ok(mut j) = self.jobs.lock() {
            let _ = j.stop_all();
        }
        if let Some(w) = self.web.take() {
            w.run.stop();
        }
    }
}
