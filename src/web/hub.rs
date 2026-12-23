// What the web page shows, kept between the chat and the browsers: a log of the chat's events (each with an
// id, so a browser that reconnects gets what it missed) and the state that is drawn in place (the live
// status line, a question waiting for an answer, whether something is running). The chat writes here from
// its own thread; each browser's stream reads from here on its own.

use crate::json::Json;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: u64,
    pub kind: String,
    pub data: String, // JSON
}

// what a browser sends to the chat
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Line(String), // a message, a / command, or a typed answer to a question
    Key(String),  // a question's option (its letter)
    Stop,         // as Ctrl+C
    Set(String),  // a setting's / command: run once nothing else is, with no line of its own in the chat
}

type Sink = Box<dyn Fn(Input) + Send>;

struct Hub {
    log: VecDeque<Event>,
    bytes: usize,
    next: u64,
    status: String,
    live: String, // JSON: how far the reading or the writing of an answer is ("" when there is none)
    ask: Option<String>, // JSON: {question, options:[{label, desc, send}], typed}
    busy: bool,
    info: String,    // JSON: model, context, host
    menu: String,    // JSON: [{text, desc}]
    settings: String, // JSON: the settings panel (web_ui::settings)
    chat: String,     // the saved chat this one is kept in (its id)
    sink: Option<Sink>,
    gen: u64, // bumps on every change, for the streams' wait
}

static HUB: Mutex<Option<Hub>> = Mutex::new(None);
static CHANGED: Condvar = Condvar::new();
static MUTE: AtomicBool = AtomicBool::new(false);

// a setting changed from the page: what the terminal says about it is not part of the page's chat
pub fn mute(on: bool) {
    MUTE.store(on, Ordering::Relaxed);
}

pub fn start() {
    let mut h = HUB.lock().unwrap_or_else(|e| e.into_inner());
    if h.is_none() {
        *h = Some(Hub { log: VecDeque::new(), bytes: 0, next: 1, status: String::new(), live: String::new(), ask: None, busy: false, info: "{}".into(), menu: "[]".into(), settings: "[]".into(), chat: String::new(), sink: None, gen: 0 });
    }
}

pub fn on() -> bool {
    HUB.lock().map(|h| h.is_some()).unwrap_or(false)
}

fn with<R>(f: impl FnOnce(&mut Hub) -> R) -> Option<R> {
    let mut g = HUB.lock().unwrap_or_else(|e| e.into_inner());
    let r = g.as_mut().map(|h| {
        let r = f(h);
        h.gen += 1;
        r
    });
    if r.is_some() {
        CHANGED.notify_all();
    }
    r
}

fn push(h: &mut Hub, kind: &str, data: String) {
    h.bytes += data.len() + kind.len();
    h.log.push_back(Event { id: h.next, kind: kind.to_string(), data });
    h.next += 1;
    while h.bytes > MAX_BYTES {
        match h.log.pop_front() {
            Some(e) => h.bytes -= e.data.len() + e.kind.len(),
            None => break,
        }
    }
}

pub fn event(kind: &str, data: Json) {
    if !on() || MUTE.load(Ordering::Relaxed) {
        return;
    }
    let d = data.dump();
    with(|h| push(h, kind, d));
}

// the escape sequences of a terminal, out of a line meant for the status
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            if it.peek() == Some(&'[') {
                it.next();
                for d in it.by_ref() {
                    if ('@'..='~').contains(&d) {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\r' {
            continue;
        }
        out.push(c);
    }
    out
}

// Text the chat wrote (what the terminal gets). A part after "\r\x1b[2K" (the line rewritten in place) that
// does not end a line is a status, not chat text; colours and styles stay for the page to draw.
pub fn text(s: &str) {
    if !on() || s.is_empty() {
        return;
    }
    const REDRAW: &str = "\r\x1b[2K";
    let mut parts = s.split(REDRAW);
    let first = parts.next().unwrap_or("");
    if !first.is_empty() {
        event("text", Json::str(first));
    }
    for p in parts {
        if p.contains('\n') {
            status("");
            event("text", Json::str(p));
        } else {
            status(p);
        }
    }
}

// The live status line (reading the prompt, a tool running, the speed). It changes several times a second,
// so it is not kept in the log: a stream sends it when it differs from what that browser has.
pub fn status(s: &str) {
    if !on() {
        return;
    }
    let s = strip_ansi(s).trim().to_string();
    let mut g = HUB.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(h) = g.as_mut() {
        if h.status != s {
            h.status = s;
            h.gen += 1;
            CHANGED.notify_all();
        }
    }
}

pub fn status_now() -> String {
    HUB.lock().ok().and_then(|h| h.as_ref().map(|h| h.status.clone())).unwrap_or_default()
}

// how far an answer is, in place as the status is. At most a few times a second, unless it goes away.
pub fn live(j: Option<Json>) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    if !on() {
        return;
    }
    if let Ok(mut l) = LAST.lock() {
        if j.is_some() && l.map(|t| t.elapsed() < Duration::from_millis(200)).unwrap_or(false) {
            return;
        }
        *l = j.as_ref().map(|_| std::time::Instant::now());
    }
    let d = j.map(|j| j.dump()).unwrap_or_default();
    let mut g = HUB.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(h) = g.as_mut().filter(|h| h.live != d) {
        h.live = d;
        h.gen += 1;
        CHANGED.notify_all();
    }
}

// the answer's text as the model wrote it: the page draws the markdown
pub fn md(s: &str) {
    event("md", Json::str(s));
}

// events made elsewhere (view.rs), in order
pub fn parts(v: Vec<(String, Json)>) {
    for (k, d) in v {
        event(&k, d);
    }
}

// the chat starts over (/new, /resume): what was drawn goes, on the page and in the log
pub fn clear() {
    with(|h| {
        h.log.clear();
        h.bytes = 0;
        push(h, "clear", "null".into());
    });
}

pub fn think(s: &str) {
    event("think", Json::str(s));
}

pub fn think_end() {
    event("think_end", Json::Null);
}

// a message as sent, from the terminal or a browser
pub fn user(s: &str) {
    event("user", Json::str(s));
}

// a question waiting for an answer: its options as (label, what it does, what is sent); `typed`: an answer
// can also be typed
pub fn ask(question: &str, options: &[(String, String, String)], typed: bool) {
    if !on() {
        return;
    }
    let opts = Json::Arr(options.iter().map(|(l, d, s)| Json::obj(vec![("label", Json::str(l)), ("desc", Json::str(d)), ("send", Json::str(s))])).collect());
    let j = Json::obj(vec![("question", Json::str(&strip_ansi(question))), ("options", opts), ("typed", Json::Bool(typed))]).dump();
    let changed = with(|h| {
        if h.ask.as_deref() == Some(j.as_str()) {
            return false;
        }
        h.ask = Some(j.clone());
        true
    });
    if changed == Some(true) {
        with(|h| push(h, "ask", j.clone()));
    }
}

pub fn ask_end() {
    let had = with(|h| h.ask.take().is_some());
    if had == Some(true) {
        event("ask_end", Json::Null);
    }
}

pub fn busy(b: bool) {
    let changed = with(|h| {
        let c = h.busy != b;
        h.busy = b;
        c
    });
    if changed == Some(true) {
        event("busy", Json::Bool(b));
    }
}

pub fn set_info(j: Json) {
    let d = j.dump();
    with(|h| h.info = d.clone());
    event("info", j);
}

pub fn set_menu(j: Json) {
    let d = j.dump();
    with(|h| h.menu = d);
}

pub fn set_settings(j: Json) {
    let d = j.dump();
    let new = with(|h| {
        let new = h.settings != d;
        h.settings = d.clone();
        new
    });
    if new == Some(true) {
        with(|h| push(h, "settings", d));
    }
}

pub fn set_chat(id: &str) {
    if with(|h| h.chat != id) == Some(true) {
        with(|h| h.chat = id.to_string());
        with(|h| push(h, "chat", Json::str(id).dump()));
    }
}

pub fn set_sink(f: Sink) {
    with(|h| h.sink = Some(f));
}

// a browser's input to the chat; false when nothing takes it
pub fn input(i: Input) -> bool {
    let g = HUB.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_ref().and_then(|h| h.sink.as_ref()) {
        Some(f) => {
            f(i);
            true
        }
        None => false,
    }
}

pub struct Since {
    pub events: Vec<Event>,
    pub gap: bool,   // the log no longer reaches back that far
    pub last: u64,   // the last event's id
    pub status: String,
    pub live: String,
}

// What a browser that has seen up to `since` (and has the status `status` and the progress `live`) should get: the events after it
// (runs of text and thinking joined, so a reload is fast), the status and the progress. Waits up to `wait` when neither
// changed.
pub fn since(since: u64, status: &str, live: &str, wait: Duration) -> Since {
    let mut g = HUB.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = std::time::Instant::now() + wait;
    loop {
        let h = match g.as_ref() {
            Some(h) => h,
            None => return Since { events: Vec::new(), gap: false, last: since, status: String::new(), live: String::new() },
        };
        let last = h.next - 1;
        let now = std::time::Instant::now();
        if last > since || h.status != status || h.live != live || now >= deadline {
            let first = h.log.front().map(|e| e.id).unwrap_or(h.next);
            let gap = last > since && since + 1 < first;
            let new: Vec<Event> = h.log.iter().filter(|e| e.id > since).cloned().collect();
            return Since { events: if new.len() > 1 { join(new) } else { new }, gap, last, status: h.status.clone(), live: h.live.clone() };
        }
        g = CHANGED.wait_timeout(g, deadline - now).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
    }
}

// consecutive text (or thinking) events as one, carrying the last one's id
pub fn join(evs: Vec<Event>) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    for e in evs {
        if let Some(prev) = out.last_mut() {
            if prev.kind == e.kind && matches!(e.kind.as_str(), "text" | "think" | "md" | "args") {
                if let (Ok(Json::Str(a)), Ok(Json::Str(b))) = (crate::json::parse(&prev.data), crate::json::parse(&e.data)) {
                    prev.data = Json::Str(a + &b).dump();
                    prev.id = e.id;
                    continue;
                }
            }
        }
        out.push(e);
    }
    out
}

// the state drawn in place, for a browser that has just connected
pub fn state() -> Json {
    let g = HUB.lock().unwrap_or_else(|e| e.into_inner());
    match g.as_ref() {
        Some(h) => Json::obj(vec![
            ("status", Json::str(&h.status)),
            ("busy", Json::Bool(h.busy)),
            ("ask", h.ask.as_deref().and_then(|a| crate::json::parse(a).ok()).unwrap_or(Json::Null)),
            ("info", crate::json::parse(&h.info).unwrap_or(Json::Null)),
            ("live", crate::json::parse(&h.live).unwrap_or(Json::Null)),
            ("settings", crate::json::parse(&h.settings).unwrap_or(Json::Null)),
            ("chat", Json::str(&h.chat)),
            ("menu", crate::json::parse(&h.menu).unwrap_or(Json::Arr(vec![]))),
        ]),
        None => Json::Null,
    }
}

// for tests: a clean hub
pub fn reset() {
    let mut h = HUB.lock().unwrap_or_else(|e| e.into_inner());
    *h = None;
}
