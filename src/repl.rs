// The REPL: type a prompt, Enter sends it, the answer streams back.
// Typing "/" at the start shows the commands under the line; Up/Down pick, Tab or Enter take one.
// Ctrl+C stops an answer (or clears the line), Ctrl+D on an empty line or /exit quits.
// Without a terminal (piped input) it reads one prompt or command per line.

use crate::api::{self, Delta, Model, StreamError};
use crate::http::Endpoint;
use crate::json::Json;
use crate::term::{self, Decoder, Key};
use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

const SYSTEM: &str = include_str!("../include/system.txt");

const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[31m";
const INV: &str = "\x1b[7m";
const RESET: &str = "\x1b[0m";
const PROMPT: &str = "\x1b[1;36m›\x1b[0m ";
const PROMPT_WIDTH: usize = 2;

// ---------- the / menu (pure, tested) ----------

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub text: String,
    pub desc: String,
    pub submit: bool, // false: taking it fills the line (it needs an argument)
}

fn item(text: &str, desc: &str, submit: bool) -> Item {
    Item { text: text.into(), desc: desc.into(), submit }
}

pub fn menu(buf: &str, efforts: &[String], effort: Option<&str>) -> Vec<Item> {
    if !buf.starts_with('/') {
        return vec![];
    }
    if let Some(arg) = buf.strip_prefix("/think ") {
        if efforts.is_empty() {
            return vec![];
        }
        let arg = arg.trim_start();
        return efforts
            .iter()
            .filter(|e| e.starts_with(arg))
            .map(|e| {
                let desc = if Some(e.as_str()) == effort { "current" } else { "" };
                item(&format!("/think {}", e), desc, true)
            })
            .collect();
    }
    if buf.contains(char::is_whitespace) {
        return vec![];
    }
    let current = format!("thinking level ({})", effort.unwrap_or("server default"));
    let mut all = vec![];
    if !efforts.is_empty() {
        all.push(item("/think", &current, false));
    }
    all.push(item("/new", "new session", true));
    all.push(item("/exit", "quit", true));
    all.into_iter().filter(|i| i.text.starts_with(buf)).collect()
}

#[derive(Debug, PartialEq)]
pub enum Command {
    Think(Option<String>), // None: list the levels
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
    Some(match name {
        "/think" => Command::Think(arg),
        "/new" => Command::New,
        "/exit" | "/quit" => Command::Exit,
        _ => Command::Unknown(name.to_string()),
    })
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
            Key::Up if !items.is_empty() => {
                self.sel = (self.sel + items.len() - 1) % items.len();
                Edit::Changed
            }
            Key::Down if !items.is_empty() => {
                self.sel = (self.sel + 1) % items.len();
                Edit::Changed
            }
            Key::Tab if !items.is_empty() => {
                let it = &items[self.sel.min(items.len() - 1)];
                self.buf = if it.submit { it.text.clone() } else { format!("{} ", it.text) };
                self.sel = 0;
                Edit::Changed
            }
            Key::Cr | Key::Lf => {
                if !items.is_empty() {
                    let it = &items[self.sel.min(items.len() - 1)];
                    self.sel = 0;
                    if !it.submit {
                        self.buf = format!("{} ", it.text);
                        return Edit::Changed;
                    }
                    self.buf.clear();
                    return Edit::Submit(it.text.clone());
                }
                if self.buf.trim().is_empty() {
                    self.buf.clear();
                    return Edit::Changed;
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
}

pub struct Repl {
    ep: Endpoint,
    model: Model,
    build: Option<String>,
    effort: Option<String>,
    messages: Vec<Json>,
    tty: bool,
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

fn out(s: &str) {
    let mut o = io::stdout().lock();
    let _ = o.write_all(s.as_bytes());
    let _ = o.flush();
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
    in_reasoning: bool,
    any_output: bool,
    ends_nl: bool, // the last text shown ended with a newline
    started: Instant,
    cancel: Arc<AtomicBool>,
    done: Option<Delta>,
}

impl Repl {
    pub fn new(ep: Endpoint, model: Model, build: Option<String>) -> Repl {
        let mut r = Repl { ep, model, build, effort: None, messages: vec![], tty: term::is_tty() };
        r.reset();
        r
    }

    fn reset(&mut self) {
        self.messages.clear();
        let sys = SYSTEM.trim();
        if !sys.is_empty() {
            self.messages.push(msg("system", sys));
        }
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
            info.push(format!("thinking: {}", self.model.efforts.join(", ")));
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
            out(&format!("{}type / for commands, ctrl+c stops an answer, ctrl+d quits{}\n\n", d, r));
        }
    }

    fn event_loop(&mut self, tx: Sender<Ev>, rx: Receiver<Ev>) {
        let mut ed = Editor::default();
        let mut dec = Decoder::default();
        let mut pending: VecDeque<String> = VecDeque::new(); // piped lines waiting for the answer to end
        let mut input_closed = false;
        let mut answer: Option<Answer> = None;
        let mut screen = Screen::default();
        if self.tty {
            screen.draw(&ed, &[]);
        }
        loop {
            // piped mode: take the next line once idle
            if answer.is_none() && !self.tty {
                if let Some(line) = pending.pop_front() {
                    match self.submit(&line, &tx) {
                        Step::Quit => return,
                        Step::Answering(a) => answer = Some(a),
                        Step::Idle => {}
                    }
                    continue;
                }
                if input_closed {
                    return;
                }
            }
            let ev = match rx.recv() {
                Ok(ev) => ev,
                Err(_) => return,
            };
            match ev {
                Ev::Line(l) => pending.push_back(l),
                Ev::InputClosed => {
                    input_closed = true;
                    if self.tty && answer.is_none() {
                        return;
                    }
                }
                Ev::Bytes(bytes) => {
                    for b in bytes {
                        for k in dec.push(b) {
                            if let Some(a) = &answer {
                                if k == Key::CtrlC {
                                    a.cancel.store(true, Ordering::Relaxed);
                                }
                                continue; // typing during an answer is dropped
                            }
                            let items = menu(&ed.buf, &self.model.efforts, self.effort.as_deref());
                            match ed.key(k, &items) {
                                Edit::Nothing => {}
                                Edit::Changed => {
                                    let items = menu(&ed.buf, &self.model.efforts, self.effort.as_deref());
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
                                        Step::Answering(a) => answer = Some(a),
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
                Ev::StreamEnd(res) => {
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

    fn submit(&mut self, line: &str, tx: &Sender<Ev>) -> Step {
        if let Some(c) = command(line) {
            self.run_command(c)
        } else {
            self.messages.push(msg("user", line));
            Step::Answering(self.ask(tx.clone()))
        }
    }

    fn run_command(&mut self, c: Command) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        match c {
            Command::Exit => return Step::Quit,
            Command::New => {
                self.reset();
                out(&format!("{}new session{}\n\n", d, r));
            }
            Command::Think(None) => {
                if self.model.efforts.is_empty() {
                    out(&format!("{}this model does not offer thinking levels{}\n", d, r));
                } else {
                    out(&format!(
                        "{}thinking: {} (levels: {}){}\n",
                        d,
                        self.effort.as_deref().unwrap_or("server default"),
                        self.model.efforts.join(", "),
                        r
                    ));
                }
            }
            Command::Think(Some(level)) => {
                if self.model.efforts.contains(&level) {
                    out(&format!("{}thinking: {}{}\n", d, level, r));
                    self.effort = Some(level);
                } else if self.model.efforts.is_empty() {
                    out(&format!("{}this model does not offer thinking levels{}\n", d, r));
                } else {
                    out(&format!("{}unknown level {} (levels: {}){}\n", d, level, self.model.efforts.join(", "), r));
                }
            }
            Command::Unknown(name) => {
                out(&format!("{}unknown command {} (type / to see them){}\n", d, name, r));
            }
        }
        Step::Idle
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
        Answer { content: String::new(), in_reasoning: false, any_output: false, ends_nl: true, started: Instant::now(), cancel, done: None }
    }

    fn show_delta(&self, a: &mut Answer, d: Delta) {
        let (dim, r) = (self.c(DIM), self.c(RESET));
        match d {
            Delta::Reasoning(t) => {
                if !a.in_reasoning {
                    out(dim);
                    a.in_reasoning = true;
                }
                out(&t);
                a.any_output = true;
                a.ends_nl = t.ends_with('\n');
            }
            Delta::Content(t) => {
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
        }
    }

    fn finish(&mut self, a: Answer, res: Result<(), StreamError>) {
        let (dim, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        if a.in_reasoning {
            out(r);
        }
        if a.any_output && !a.ends_nl {
            out("\n");
        }
        let secs = a.started.elapsed().as_secs_f64();
        match res {
            Ok(()) => {
                let mut info = vec![];
                if let Some(Delta::Done { finish, prompt, tokens, tok_per_s }) = &a.done {
                    if let Some(n) = tokens {
                        info.push(format!("{} tokens", n));
                    }
                    // how full the context is: this exchange is the start of the next prompt
                    if let Some(p) = prompt {
                        let used = p + tokens.unwrap_or(0);
                        match self.model.ctx {
                            Some(c) => info.push(format!("context {}/{} ({}%)", used, c, used * 100 / c.max(1))),
                            None => info.push(format!("context {}", used)),
                        }
                    }
                    if let Some(s) = tok_per_s {
                        info.push(format!("{:.1} tok/s", s));
                    }
                    if finish.as_deref() == Some("length") {
                        info.push("cut at the token limit".into());
                    }
                }
                info.push(format!("{:.1}s", secs));
                out(&format!("{}[{}]{}\n\n", dim, info.join(" · "), r));
                self.messages.push(msg("assistant", &a.content));
            }
            Err(StreamError::Cancelled) => {
                out(&format!("{}[stopped]{}\n\n", dim, r));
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
    }
}

enum Step {
    Idle,
    Answering(Answer),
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
        for (i, it) in items.iter().enumerate() {
            let line: String = format!("  {:<10} {}", it.text, it.desc).chars().take(cols.saturating_sub(1)).collect();
            if i == ed.sel.min(items.len() - 1) {
                s.push_str(&format!("\r\n{}{}{}", INV, line, RESET));
            } else {
                s.push_str(&format!("\r\n{}{}{}", DIM, line, RESET));
            }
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
