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
use crate::settings::{self, CommandMode, Switches};
use std::path::PathBuf;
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
const PROMPT_WIDTH: usize = 2;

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

const MENTIONS: [(&str, &str); 1] = [("@research", "deep web research on this message")];

// the @ menu: when the word being typed starts with @, the mentions it can still become.
// None when the last word is not an @ word (or the line ends with a space).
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

// "Hello , @research what is llm?" is a research on the message with the mention taken out.
// None when the line is a command or has no @research word; Some("") when nothing else is left.
pub fn mention(line: &str) -> Option<String> {
    if line.trim_start().starts_with('/') {
        return None;
    }
    let mut found = false;
    let mut rest: Vec<&str> = Vec::new();
    for w in line.split_whitespace() {
        // a mark right after it, like "@research:", still counts
        if w.trim_end_matches([':', ',', '.', ';']) == "@research" {
            found = true;
        } else {
            rest.push(w);
        }
    }
    found.then(|| rest.join(" "))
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
    // the argument of /effort (and its old name /think): the levels
    for name in ["/effort", "/think"] {
        if let Some(arg) = buf.strip_prefix(name).and_then(|a| a.strip_prefix(' ')) {
            let arg = arg.trim_start();
            return efforts
                .iter()
                .filter(|e| e.starts_with(arg))
                .map(|e| {
                    let desc = if Some(e.as_str()) == effort { "current" } else { "" };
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
    all.push(item("/research", "toggle deep web research", true));
    all.push(item("/todo", "toggle the to-do list", true));
    // the Repl puts whether notes are on in this line (notes_desc)
    all.push(item("/notes", "toggle notes (Notes.md during research)", true));
    all.push(item("/resume", "go back to a saved chat", false));
    all.push(item("/clear", "clear the screen and start a new chat", true));
    all.push(item("/new", "new chat (the screen stays)", true));
    all.push(item("/exit", "quit", true));
    all.into_iter().filter(|i| i.text.starts_with(buf)).collect()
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
    Todo(Option<bool>),       // None: toggle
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
        "/research" => Command::Research(research_arg(rest)),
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
    paste: bool,
    skip_lf: bool,
}

impl Editor {
    pub fn key(&mut self, k: Key, items: &[Item]) -> Edit {
        let after_cr = std::mem::take(&mut self.skip_lf);
        if self.paste {
            // inside a paste, newlines are text (a \r\n pair is one newline)
            match k {
                Key::PasteEnd => self.paste = false,
                Key::Cr => {
                    self.buf.push('\n');
                    self.skip_lf = true;
                }
                Key::Lf if after_cr => {}
                Key::Lf => self.buf.push('\n'),
                Key::Tab => self.buf.push('\t'),
                Key::Char(c) => self.buf.push(c),
                _ => return Edit::Nothing,
            }
            self.sel = 0;
            return Edit::Changed;
        }
        match k {
            Key::PasteStart => {
                self.paste = true;
                Edit::Nothing
            }
            Key::Char(c) => {
                self.buf.push(c);
                self.sel = 0;
                Edit::Changed
            }
            Key::Backspace => {
                self.buf.pop();
                self.sel = 0;
                Edit::Changed
            }
            Key::CtrlW => {
                let t = self.buf.trim_end().len();
                self.buf.truncate(t);
                let cut = self.buf.rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0);
                self.buf.truncate(cut);
                self.sel = 0;
                Edit::Changed
            }
            Key::CtrlU | Key::Esc => {
                self.buf.clear();
                self.sel = 0;
                Edit::Changed
            }
            Key::Up if selected(items, self.sel).is_some() => {
                self.sel = move_sel(items, self.sel, items.len() - 1);
                Edit::Changed
            }
            Key::Down if selected(items, self.sel).is_some() => {
                self.sel = move_sel(items, self.sel, 1);
                Edit::Changed
            }
            Key::Tab if selected(items, self.sel).is_some() => {
                let it = &items[selected(items, self.sel).unwrap()];
                self.buf = if it.submit { format!("{}{}", it.before, it.text) } else { format!("{}{} ", it.before, it.text) };
                self.sel = 0;
                Edit::Changed
            }
            Key::Cr | Key::Lf => {
                if let Some(i) = selected(items, self.sel) {
                    let it = &items[i];
                    self.sel = 0;
                    if !it.submit {
                        self.buf = format!("{}{} ", it.before, it.text);
                        return Edit::Changed;
                    }
                    self.buf.clear();
                    return Edit::Submit(it.text.clone());
                }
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
}

struct Researching {
    question: String,
    cancel: Arc<AtomicBool>,
    status: String, // the line that redraws; empty: nothing on screen yet
    model: ModelLive,
    think: String,  // thinking text not shown yet: it is shown a whole line at a time, above the status
    text: String,   // the same for what the model writes
    named: bool,    // this step's lines already started with the step's name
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
    told_hold: bool,     // the line that says output is held was shown once
    cols: usize,         // terminal width, read once
    messages: Vec<Json>,
    tty: bool,
    searx: Option<String>,
    idle_minutes: u64,
    chat: Option<PathBuf>,                // the file this chat is saved in; None until it has a question
    created: u64,
    chats: Option<Vec<session::Session>>, // saved chats other than this one, read when /resume needs them
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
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

fn out(s: &str) {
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

fn hold_start() {
    if let Ok(mut h) = HOLD.lock() {
        *h = Some(Held { text: String::new(), status: None });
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
}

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

impl Repl {
    pub fn new(ep: Endpoint, model: Model, build: Option<String>) -> Repl {
        let mut r = Repl { ep, model, build, effort: None, show_thinking: true, auto_scroll: true, notes: true, sw: Switches::load(&settings::file()), told_hold: false, cols: 80, messages: vec![], tty: term::is_tty(), searx: None, idle_minutes: 60, chat: None, created: 0, chats: None };
        r.reset();
        r
    }

    // --searx and --time, for /research
    pub fn research_options(mut self, searx: Option<String>, minutes: Option<u64>) -> Repl {
        self.searx = searx;
        self.idle_minutes = minutes.unwrap_or(60).max(1);
        self
    }

    // a new chat; the one before stays saved for /resume
    fn reset(&mut self) {
        self.chat = None;
        self.created = now_secs();
        self.chats = None;
        self.messages.clear();
        let sys = SYSTEM.trim();
        if !sys.is_empty() {
            self.messages.push(msg("system", sys));
        }
    }

    // ---- saved chats ----

    // after each answer: the whole chat to its file
    fn save(&mut self) {
        if !session::worth_keeping(&self.messages) {
            return;
        }
        let file = self.chat.get_or_insert_with(|| session::new_file(&session::root())).clone();
        let s = session::Session {
            file,
            title: session::title_of(&self.messages),
            model: self.model.id.clone(),
            created: self.created,
            updated: now_secs(),
            messages: self.messages.clone(),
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
            } else if let Some(d) = switch_desc(&i.text, &self.sw) {
                i.desc = d;
            }
        }
        v
    }

    fn resume(&mut self, arg: Option<String>) {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        let now = now_secs();
        let cols = self.cols.max(20);
        let list = self.chats().to_vec();
        let arg = match arg {
            None => {
                if list.is_empty() {
                    out(&format!("{}no saved chats yet ({}){}\n", d, session::root().display(), r));
                    return;
                }
                for (i, c) in list.iter().enumerate() {
                    let n = c.messages.iter().filter(|m| m.get("role").and_then(Json::as_str) != Some("system")).count();
                    let line = format!("{:>3}. {} · {} messages · {}", i + 1, c.title, n, session::ago(c.updated, now));
                    out(&format!("{}{}{}\n", d, cut(&line, cols - 1), r));
                }
                out(&format!("{}/resume N opens one; research has its own list: /research list{}\n", d, r));
                return;
            }
            Some(a) => a,
        };
        let c = match arg.parse::<usize>() {
            Ok(n) if n >= 1 && n <= list.len() => list[n - 1].clone(),
            _ => {
                out(&format!("{}there is no saved chat {} (/resume lists {}){}\n", d, arg, list.len(), r));
                return;
            }
        };
        // the saved turns under today's system prompt
        self.reset();
        self.messages.extend(c.messages.iter().filter(|m| m.get("role").and_then(Json::as_str) != Some("system")).cloned());
        self.chat = Some(c.file.clone());
        self.created = c.created;
        let turns = self.messages.iter().filter(|m| m.get("role").and_then(Json::as_str) == Some("user")).count();
        out(&format!("{}resumed{} {}{} · {} question{} · {}{}\n", b, r, d, c.title, turns, if turns == 1 { "" } else { "s" }, session::ago(c.updated, now), r));
        if !c.model.is_empty() && c.model != self.model.id {
            out(&format!("{}it was with {}; the model now is {}{}\n", d, c.model, self.model.id, r));
        }
        // the last exchange, so it is clear where it stopped
        let last = |role: &str| self.messages.iter().rev().find(|m| m.get("role").and_then(Json::as_str) == Some(role)).and_then(|m| m.get("content")).and_then(Json::as_str).unwrap_or("").to_string();
        let one = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let (q, a) = (last("user"), last("assistant"));
        if !q.is_empty() {
            out(&format!("{}  you: {}{}\n", d, cut(&one(&q), cols - 8), r));
        }
        if !a.is_empty() {
            out(&format!("{}  › {}{}\n", d, cut(&one(&a), cols - 6), r));
        }
        out("\n");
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
        if self.tty {
            out(&format!("{}type / for commands, ctrl+c stops an answer or a research, ctrl+d quits{}\n\n", d, r));
        }
    }

    fn event_loop(&mut self, tx: Sender<Ev>, rx: Receiver<Ev>) {
        let mut ed = Editor::default();
        let mut dec = Decoder::default();
        let mut pending: VecDeque<String> = VecDeque::new(); // piped lines waiting for the answer to end
        let mut input_closed = false;
        let mut answer: Option<Answer> = None;
        let mut research: Option<Researching> = None;
        let mut screen = Screen::default();
        if self.tty {
            screen.draw(&ed, &[]);
        }
        loop {
            // piped mode: take the next line once idle
            if answer.is_none() && research.is_none() && !self.tty {
                if let Some(line) = pending.pop_front() {
                    match self.submit(&line, &tx) {
                        Step::Quit => return,
                        Step::Answering(a) => answer = Some(a),
                        Step::Researching(r) => research = Some(r),
                        Step::Idle => {}
                    }
                    continue;
                }
                if input_closed {
                    return;
                }
            }
            // a quarter-second tick keeps the live line's clock moving while nothing arrives
            let ev = match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(ev) => ev,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(a) = &mut answer {
                        self.draw_live(a);
                    }
                    if let Some(r) = &mut research {
                        if r.model.step_at.is_some() {
                            let s = r.status.clone();
                            self.research_status(r, &s);
                        }
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            match ev {
                Ev::Line(l) => pending.push_back(l),
                Ev::InputClosed => {
                    input_closed = true;
                    if self.tty && answer.is_none() && research.is_none() {
                        return;
                    }
                }
                Ev::Bytes(bytes) => {
                    for b in bytes {
                        for k in dec.push(b) {
                            if let Some(a) = &answer {
                                if k == Key::CtrlC {
                                    a.cancel.store(true, Ordering::Relaxed);
                                } else if holding() {
                                    hold_flush(false); // a key shows what is held so far
                                }
                                continue; // typing during an answer is dropped
                            }
                            if let Some(r) = &mut research {
                                if k == Key::CtrlC && !r.cancel.swap(true, Ordering::Relaxed) {
                                    let s = format!("{} · stopping…", r.status);
                                    self.research_status(r, &s);
                                    hold_flush(false); // so "stopping" shows with auto-scroll off too
                                } else if k != Key::CtrlC && holding() {
                                    hold_flush(false);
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
                                Edit::Interrupt => {
                                    screen.clear_menu(&ed);
                                    out(&format!("\n{}(ctrl+d or /exit quits){}\n", DIM, RESET));
                                    screen.draw(&ed, &[]);
                                }
                                Edit::Exit => return,
                                Edit::Submit(line) => {
                                    // leave the line on screen as typed, without the menu
                                    let mut tmp = Editor { buf: line.clone(), ..Default::default() };
                                    tmp.sel = 0;
                                    screen.draw(&tmp, &[]);
                                    out("\n");
                                    match self.submit(&line, &tx) {
                                        Step::Quit => return,
                                        Step::Answering(a) => {
                                            answer = Some(a);
                                            self.started();
                                        }
                                        Step::Researching(r) => {
                                            research = Some(r);
                                            self.started();
                                        }
                                        Step::Idle => {
                                            screen = Screen::default();
                                            screen.draw(&ed, &[]);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Ev::Delta(d) => {
                    if let Some(a) = &mut answer {
                        self.show_delta(a, d);
                    }
                }
                Ev::Research(e) => {
                    if let Some(r) = &mut research {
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
                    if let Some(r) = &mut research {
                        self.research_model(r, &step, d);
                    }
                }
                Ev::ResearchEnd(res) => {
                    hold_flush(true);
                    if let Some(r) = research.take() {
                        self.research_done(r, res);
                    }
                    if self.tty {
                        if input_closed {
                            return;
                        }
                        screen = Screen::default();
                        screen.draw(&ed, &[]);
                    }
                }
                Ev::StreamEnd(res) => {
                    hold_flush(true);
                    if let Some(a) = answer.take() {
                        self.finish(a, res);
                    }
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
        if let Some(c) = command(line) {
            self.run_command(c, tx)
        } else if let Some(q) = mention(line) {
            if q.is_empty() {
                out(&format!("{}@research needs a question after it: \"@research what is llm?\"{}\n", self.c(DIM), self.c(RESET)));
                return Step::Idle;
            }
            self.research(q, tx)
        } else {
            self.messages.push(msg("user", line));
            Step::Answering(self.ask(tx.clone()))
        }
    }

    fn run_command(&mut self, c: Command, _tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        match c {
            Command::Exit => return Step::Quit,
            Command::New => {
                self.reset();
                out(&format!("{}new chat (the last one is in /resume){}\n\n", d, r));
            }
            Command::Clear => {
                if self.tty {
                    out("\x1b[H\x1b[2J\x1b[3J");
                }
                self.reset();
                out(&format!("{}new chat (the last one is in /resume){}\n\n", d, r));
            }
            Command::Resume(arg) => self.resume(arg),
            Command::AutoScroll(on) => {
                self.auto_scroll = on.unwrap_or(!self.auto_scroll);
                let what = if self.auto_scroll { "on: new text shows as it comes" } else { "off: answers and research show at the end, or when you press a key" };
                out(&format!("{}auto-scroll {}{}\n", d, what, r));
            }
            Command::Notes(on) => {
                self.notes = on.unwrap_or(!self.notes);
                let what = if self.notes { "on: research writes Notes.md, what was found where and what was noticed" } else { "off: research writes no Notes.md" };
                out(&format!("{}notes {}{}\n", d, what, r));
            }
            Command::Thinking(on) => {
                self.show_thinking = on.unwrap_or(!self.show_thinking);
                let what = if self.show_thinking { "shown" } else { "hidden (a line counts it while it runs)" };
                out(&format!("{}thinking {}{}\n", d, what, r));
            }
            Command::Effort(None) => {
                if self.model.efforts.is_empty() {
                    out(&format!("{}this model does not offer thinking levels{}\n", d, r));
                } else {
                    out(&format!(
                        "{}effort: {} (levels: {}){}\n",
                        d,
                        self.effort.as_deref().unwrap_or("server default"),
                        self.model.efforts.join(", "),
                        r
                    ));
                }
            }
            Command::Effort(Some(level)) => {
                if self.model.efforts.contains(&level) {
                    out(&format!("{}effort: {}{}\n", d, level, r));
                    self.effort = Some(level);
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
            Command::Research(ResearchArg::Set(on)) => {
                self.sw.research = on.unwrap_or(!self.sw.research);
                let what = if self.sw.research { "on: the model starts a deep research when a question needs many sources, or when you write @research" } else { "off" };
                out(&format!("{}deep research {}{}\n", d, what, r));
                self.save_switches();
            }
            Command::Research(ResearchArg::Text(q)) => {
                out(&format!("{}/research only turns research on or off now; to research, write: @research {}{}\n", d, q, r));
            }
            Command::Unknown(name) => {
                out(&format!("{}unknown command {} (type / to see them){}\n", d, name, r));
            }
        }
        Step::Idle
    }

    // ---- /research ----

    // the switches to the settings file, so the next run starts with them
    fn save_switches(&self) {
        let f = settings::file();
        if let Err(e) = self.sw.save(&f) {
            out(&format!("{}could not save the switches ({}): {}{}\n", self.c(DIM), f.display(), e, self.c(RESET)));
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
        let brain = Engine { ep: self.ep.clone(), model: self.model.id.clone(), effort: self.effort.clone(), tap: Some(tap) };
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
        Step::Researching(Researching { question, cancel, status: String::new(), model: ModelLive::default(), think: String::new(), text: String::new(), named: false })
    }

    // the one line that redraws; on a pipe only the lines that stay are printed
    fn research_status(&self, rs: &mut Researching, s: &str) {
        if !s.ends_with("stopping…") {
            rs.status = s.to_string();
        }
        if !self.tty {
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

    fn research_done(&mut self, rs: Researching, res: Result<Outcome, String>) {
        let (d, b, red, r) = (self.c(DIM), self.c(BOLD), self.c(RED), self.c(RESET));
        if self.tty {
            out("\r\x1b[2K");
        }
        if rs.model.steps > 0 {
            out(&format!("{}{}{}\n", d, rs.model.totals(), r));
        }
        let o = match res {
            Ok(o) => o,
            Err(e) => {
                out(&format!("{}research error: {}{}\n\n", red, e, r));
                return;
            }
        };
        let question = if rs.question.is_empty() { o.report.display().to_string() } else { rs.question.clone() };
        let mut text = String::new();
        if o.found {
            out(&format!("{}answer{}\n{}\n", b, r, o.answer.trim()));
            text.push_str(o.answer.trim());
            if !o.sources.is_empty() {
                out(&format!("\n{}sources{}\n", b, r));
                text.push_str("\n\nSources:");
                for s in &o.sources {
                    out(&format!("{}\n", s));
                    text.push_str(&format!("\n{}", s));
                }
            }
        } else {
            out(&format!("{}not found yet: {}{}\n", b, o.reason, r));
            if !o.answer.trim().is_empty() {
                out(&format!("{}best answer so far (not checked):{}\n{}\n", d, r, o.answer.trim()));
                text.push_str(&format!("Not checked against the sources yet: {}", o.answer.trim()));
            }
        }
        out(&format!("{}report: {}{}\n\n", d, o.report.display(), r));
        // the result joins the conversation, so a follow-up question can use it
        if !text.is_empty() {
            self.messages.push(msg("user", &format!("Research this on the web: {}", question)));
            self.messages.push(msg("assistant", &text));
            self.save();
        }
    }

    fn ask(&self, tx: Sender<Ev>) -> Answer {
        let cancel = Arc::new(AtomicBool::new(false));
        let req = api::chat_request(&self.model.id, &self.messages, self.effort.as_deref());
        let ep = self.ep.clone();
        let c = cancel.clone();
        thread::spawn(move || {
            let t2 = tx.clone();
            let res = api::chat_stream(&ep, &req, c, move |d| {
                let _ = t2.send(Ev::Delta(d));
            });
            let _ = tx.send(Ev::StreamEnd(res));
        });
        Answer {
            content: String::new(),
            think: String::new(),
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
        }
    }

    fn draw_live(&self, a: &mut Answer) {
        if !self.tty || holding() {
            return;
        }
        match live_line(a.started.elapsed().as_secs_f64(), a.any_output, a.hidden_thinking, a.think_chunks, a.progress) {
            Some(t) => {
                let line: String = t.chars().take(self.cols.saturating_sub(1)).collect();
                out(&format!("\r\x1b[2K{}{}{}", DIM, line, RESET));
                a.live = true;
            }
            None => self.clear_live(a),
        }
    }

    fn clear_live(&self, a: &mut Answer) {
        if a.live {
            out("\r\x1b[2K");
            a.live = false;
        }
    }

    fn show_delta(&self, a: &mut Answer, d: Delta) {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        if matches!(d, Delta::Reasoning(_) | Delta::Content(_)) {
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
                self.draw_live(a);
            }
            Delta::Reasoning(t) => {
                a.think.push_str(&t);
                a.think_chunks += 1;
                self.clear_live(a);
                if !a.in_reasoning {
                    out(dim);
                    a.in_reasoning = true;
                }
                out(&t);
                a.any_output = true;
                a.ends_nl = t.ends_with('\n');
            }
            Delta::Content(t) => {
                self.clear_live(a);
                if a.hidden_thinking {
                    // the thinking stayed hidden: one line says it happened
                    let secs = a.first_at.map(|f| f.elapsed().as_secs_f64()).unwrap_or(0.0);
                    out(&format!("{}· thought for {:.1}s (~{} tokens){}\n", dim, secs, a.think_chunks, r));
                    a.hidden_thinking = false;
                }
                if a.in_reasoning {
                    // one blank line between the thinking and the answer
                    out(&format!("{}{}", r, if a.ends_nl { "\n" } else { "\n\n" }));
                    a.in_reasoning = false;
                }
                out(&t);
                a.content.push_str(&t);
                a.any_output = true;
                a.ends_nl = t.ends_with('\n');
            }
            Delta::Done { .. } => a.done = Some(d),
            Delta::ToolCall { .. } => {}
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

    fn finish(&mut self, mut a: Answer, res: Result<(), StreamError>) {
        let (dim, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        self.clear_live(&mut a);
        if a.hidden_thinking {
            let secs = a.first_at.map(|f| f.elapsed().as_secs_f64()).unwrap_or(0.0);
            out(&format!("{}· thought for {:.1}s (~{} tokens){}\n", dim, secs, a.think_chunks, r));
        }
        if a.in_reasoning {
            out(r);
        }
        if a.any_output && !a.ends_nl {
            out("\n");
        }
        match res {
            Ok(()) => {
                let (finish, stats) = match &a.done {
                    Some(Delta::Done { finish, stats }) => (finish.clone(), stats.clone()),
                    _ => (None, api::Stats::default()),
                };
                let text = api::reply_text(&a.content, &a.think, finish.as_deref());
                if a.content.trim().is_empty() && !text.is_empty() {
                    // the server sent the whole reply as thinking: it is the answer, shown as one
                    out(&format!("{}· the reply came only as thinking, so it is the answer:{}\n{}\n", dim, r, text));
                }
                let line = stats_line(&stats, self.model.ctx, &self.clock(&a), finish.as_deref());
                out(&format!("{}{}{}\n\n", dim, line, r));
                self.messages.push(msg("assistant", &text));
            }
            Err(StreamError::Cancelled) => {
                let line = stats_line(&api::Stats::default(), None, &self.clock(&a), None);
                out(&format!("{}[stopped] {}{}\n\n", dim, line, r));
                if a.content.is_empty() {
                    self.messages.pop(); // the question had no answer: drop it so turns stay paired
                } else {
                    self.messages.push(msg("assistant", &a.content));
                }
            }
            Err(StreamError::Failed(e)) => {
                out(&format!("{}error: {}{}\n\n", red, e, r));
                if a.content.is_empty() {
                    self.messages.pop();
                } else {
                    self.messages.push(msg("assistant", &a.content));
                }
            }
        }
        self.save();
    }
}

enum Step {
    Idle,
    Answering(Answer),
    Researching(Researching),
    Quit,
}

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
                    Ok(l) if l.trim().is_empty() => continue,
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

// Redraws the input line and the menu under it. Remembers how far the cursor is below the
// start of the input (a long line wraps), so the next draw starts from the right place.
#[derive(Default)]
struct Screen {
    up: usize, // rows from the start of the input to the cursor
    cols: usize,
}

impl Screen {
    fn draw(&mut self, ed: &Editor, items: &[Item]) {
        if self.cols == 0 {
            self.cols = term::size().1;
        }
        let cols = self.cols;
        let mut s = String::from("\r");
        if self.up > 0 {
            s.push_str(&format!("\x1b[{}A", self.up));
        }
        s.push_str("\x1b[J");
        s.push_str(PROMPT);
        let text = shown(&ed.buf);
        s.push_str(&text);
        let w = PROMPT_WIDTH + text.chars().count();
        // after exactly `cols` cells the cursor waits at the last column (deferred wrap)
        let row = if w > 0 && w.is_multiple_of(cols) { w / cols - 1 } else { w / cols };
        let col = w - row * cols;
        let sel = selected(items, ed.sel);
        for (i, it) in items.iter().enumerate() {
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
        if !items.is_empty() {
            s.push_str(&format!("\x1b[{}A", items.len()));
        }
        s.push('\r');
        if col > 0 {
            s.push_str(&format!("\x1b[{}C", col.min(cols - 1)));
        }
        self.up = row;
        out(&s);
    }

    fn clear_menu(&mut self, ed: &Editor) {
        self.draw(ed, &[]);
    }
}
