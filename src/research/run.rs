// The research loop. The model writes a to-do list for the question and changes it after every step
// (see todo.rs); code runs the steps, holds the clock, the budget, the queue of links and the context,
// and asks the model small things one at a time (see steps.rs). Everything is written to the research
// folder as it happens.
//
// It stops when:
//   - an answer is found, every quote it cites is in its source word for word, and a separate check
//     of the answer against those quotes passes;
//   - the budget of the list's size is spent (steps run, sources opened);
//   - no new fact was found for the size's time or `idle`, the smaller: the clock restarts at each
//     new fact, so a run that keeps learning keeps going;
//   - three steps in a row search and bring no new link, or the list has nothing left to try;
//   - Ctrl+C, the disk limit, or the engine failing three times in a row.

use super::bm25;
use super::chunk::{self, Tokens};
use super::clean::{self, Cleaner};
use super::doc::{self, Doc, Kind};
use super::fetch::{FetchError, Fetched, Fetcher};
use super::html;
use super::repo;
use super::search::{Backend, Hit};
use super::steps::{self, Brain, Choice, Query, Reply, CANCELLED};
use super::store::{self, Store};
use super::todo::{NewStep, Review, Status, Step, Todo};
use super::url;
use crate::json::{self, Json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

// the outside world, so tests can put a fake web here
pub trait Web {
    fn search(&mut self, b: &Backend, q: &str, tmp: &Path, cancel: &AtomicBool) -> Result<Vec<Hit>, String>;
    fn fetch(&mut self, url: &str, dest: &Path, max: u64, cancel: &AtomicBool) -> Result<Fetched, FetchError>;
    fn clone_repo(&mut self, url: &str, dest: &Path, cancel: &AtomicBool) -> Result<(), String>;
}

#[derive(Default)]
pub struct RealWeb {
    pub fetcher: Fetcher,
}

impl Web for RealWeb {
    fn search(&mut self, b: &Backend, q: &str, tmp: &Path, cancel: &AtomicBool) -> Result<Vec<Hit>, String> {
        let f = self.fetcher.get(&b.url(q), tmp, 4 << 20, 60, &b.headers(), cancel).map_err(|e| e.to_string())?;
        let body = fs::read(&f.path).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&f.path);
        b.parse(f.status, &String::from_utf8_lossy(&body))
    }
    fn fetch(&mut self, link: &str, dest: &Path, max: u64, cancel: &AtomicBool) -> Result<Fetched, FetchError> {
        self.fetcher.get(link, dest, max, 600, &[], cancel)
    }
    fn clone_repo(&mut self, link: &str, dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
        repo::clone(link, dest, cancel)
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub question: String,
    pub idle: Duration,
    pub ctx: usize, // the model's context in tokens
    pub searx: Option<String>,
    pub max_page: u64,
    pub max_file: u64,
    pub max_disk: u64,
    pub max_depth: u64,
    pub notes: bool, // write Notes.md: what was found where, and what the model noticed
    pub planner: bool, // /todo: the model writes and reviews the to-do list; off: a fixed plan (search, read, answer)
}

impl Config {
    pub fn new(question: &str, ctx: Option<u64>) -> Config {
        Config {
            question: question.trim().to_string(),
            idle: Duration::from_secs(3600),
            ctx: ctx.unwrap_or(8192).max(2048) as usize,
            searx: None,
            max_page: 20 << 20,
            max_file: 200 << 20,
            max_disk: 2 << 30,
            max_depth: 3,
            notes: true,
            planner: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Status(String), // one line that replaces the last one
    Log(String),    // a line that stays
    Tool(String),   // a line that stays, for each thing done on the web or on disk: Searched, Fetched, Read...
    Todo(String),   // a line of the to-do list that stays: the whole list at the start and the end, then each change
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub found: bool,
    pub answer: String,
    pub sources: Vec<String>, // "[3] https://... · p.120"
    pub reason: String,
    pub report: PathBuf,
}

#[derive(Debug, Clone)]
struct Item {
    url: String,
    title: String,
    snippet: String,
    score: u64,
    depth: u64,
}

impl Item {
    fn to_json(&self) -> Json {
        Json::obj(vec![
            ("url", Json::str(&self.url)),
            ("title", Json::str(&self.title)),
            ("snippet", Json::str(&self.snippet)),
            ("score", Json::Num(self.score as f64)),
            ("depth", Json::Num(self.depth as f64)),
        ])
    }
    fn from_json(v: &Json) -> Option<Item> {
        Some(Item {
            url: v.get("url")?.as_str()?.to_string(),
            title: v.get("title").and_then(Json::as_str).unwrap_or("").to_string(),
            snippet: v.get("snippet").and_then(Json::as_str).unwrap_or("").to_string(),
            score: v.get("score").and_then(Json::as_f64).unwrap_or(0.0) as u64,
            depth: v.get("depth").and_then(Json::as_f64).unwrap_or(0.0) as u64,
        })
    }
}

#[derive(Debug, Clone)]
struct Note {
    n: usize,
    quote: String,
    note: String,
    source: usize,
    place: String,
    url: String,
    title: String,
}

impl Note {
    fn to_json(&self) -> Json {
        Json::obj(vec![
            ("n", Json::Num(self.n as f64)),
            ("quote", Json::str(&self.quote)),
            ("note", Json::str(&self.note)),
            ("source", Json::Num(self.source as f64)),
            ("place", Json::str(&self.place)),
            ("url", Json::str(&self.url)),
            ("title", Json::str(&self.title)),
        ])
    }
    fn from_json(v: &Json) -> Option<Note> {
        let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        Some(Note {
            n: v.get("n")?.as_f64()? as usize,
            quote: s("quote"),
            note: s("note"),
            source: v.get("source").and_then(Json::as_f64).unwrap_or(0.0) as usize,
            place: s("place"),
            url: s("url"),
            title: s("title"),
        })
    }
    fn line(&self) -> String {
        format!("[{}] {} ({}, {})\n", self.n, self.note, short(&self.title, 60), self.place)
    }
}

pub fn size_text(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MB", b as f64 / (1u64 << 20) as f64)
    } else if b >= 1024 {
        format!("{} KB", b / 1024)
    } else {
        format!("{} B", b)
    }
}

fn short(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// what a source is once downloaded
enum Body {
    Doc(Doc, Vec<(String, Option<usize>)>, Clean), // text, its links (absolute) with their place in the text, how to clean it
    Tree(PathBuf),                                 // a repository or an unpacked archive
}

// which repeated lines may go: a web page's (with what its site repeats on other pages), a book's, none
#[derive(Clone, Copy, PartialEq)]
enum Clean {
    Site,
    Book,
    No, // plain text files may be code, where lines repeat for good reason
}

pub struct Run<'a> {
    cfg: Config,
    st: Store,
    brain: &'a mut dyn Brain,
    web: &'a mut dyn Web,
    on: &'a mut dyn FnMut(Event),
    cancel: Arc<AtomicBool>,
    tokens: Tokens,
    started: Instant,
    last_useful: Instant,
    // state kept in the folder
    plan: Todo,
    tried: Vec<String>,
    frontier: Vec<Item>,
    seen: Vec<String>,
    notes: Vec<Note>,
    digest: String,
    sources: usize,
    dry: usize,
    missing: String,
    draft: String,
    notes_at_last_answer: usize,
    hint: String,      // the step the last review asked for next
    now: String,       // the step running, as "2.1 search: ..."
    trail: Vec<String>, // tool lines of the step running, for its review
    added: usize,      // links ever put in the queue, to see whether a step found any
    answered: bool,    // an answer was tried since the last new note
    steps_run: usize,  // steps of the list run so far, for the budget
    fails: usize,
    last_new: usize, // notes the last extract gave, for its tool line
    status: String,
    cleaner: Cleaner,
    prints: Vec<(usize, Vec<u64>)>, // each source read: its number and a sample of its text, to spot copies
    src_dry: usize,                 // model steps in a row on this source that gave no new note
    left: bool,                     // two such steps: the source is left
}

// how many parts of a text go to the model in one step
const TOP: usize = 4;

// what the reading of one text needs to carry around
struct Reading<'r> {
    n: usize,
    link: &'r str,
    title: &'r str,
    d: &'r Doc,
    links: &'r [(String, Option<usize>)],
    depth: u64,
    chunks: &'r [(usize, usize)],
    scores: &'r [f64],
}

enum Stop {
    Found(String, Vec<usize>),
    Because(String),
}

impl<'a> Run<'a> {
    pub fn new(cfg: Config, st: Store, brain: &'a mut dyn Brain, web: &'a mut dyn Web, on: &'a mut dyn FnMut(Event), cancel: Arc<AtomicBool>) -> Run<'a> {
        let mut r = Run {
            cfg,
            st,
            brain,
            web,
            on,
            cancel,
            tokens: Tokens::default(),
            started: Instant::now(),
            last_useful: Instant::now(),
            plan: Todo::default(),
            tried: Vec::new(),
            frontier: Vec::new(),
            seen: Vec::new(),
            notes: Vec::new(),
            digest: String::new(),
            sources: 0,
            dry: 0,
            missing: String::new(),
            draft: String::new(),
            notes_at_last_answer: 0,
            hint: String::new(),
            now: String::new(),
            trail: Vec::new(),
            added: 0,
            answered: false,
            steps_run: 0,
            fails: 0,
            last_new: 0,
            status: String::new(),
            cleaner: Cleaner::default(),
            prints: Vec::new(),
            src_dry: 0,
            left: false,
        };
        r.load();
        r
    }

    pub fn store(&self) -> &Store {
        &self.st
    }

    // ---- the folder ----

    fn load(&mut self) {
        if let Ok(t) = self.st.read("task.json") {
            if let Ok(v) = json::parse(&t) {
                let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
                if self.cfg.question.is_empty() {
                    self.cfg.question = s("question");
                }
                if let Some(t) = v.get("plan").and_then(Todo::from_json) {
                    self.plan = t;
                }
                // a step that was running when the run stopped runs again
                for st in self.plan.steps.iter_mut().filter(|x| x.status == Status::Doing) {
                    st.status = Status::Open;
                }
                self.missing = s("missing");
                self.draft = s("draft");
                self.tried = v.get("tried").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).map(str::to_string).collect();
                self.sources = v.get("sources").and_then(Json::as_f64).unwrap_or(0.0) as usize;
                self.dry = v.get("dry").and_then(Json::as_f64).unwrap_or(0.0) as usize;
                self.steps_run = v.get("steps_run").and_then(Json::as_f64).unwrap_or(0.0) as usize;
            }
        }
        self.frontier = self.st.read_jsonl("frontier.jsonl").iter().filter_map(Item::from_json).collect();
        self.seen = self.st.read("seen.txt").unwrap_or_default().lines().map(str::to_string).collect();
        self.notes = self.st.read_jsonl("notes.jsonl").iter().filter_map(Note::from_json).collect();
        self.notes_at_last_answer = self.notes.len();
        self.digest = self.st.read("digest.md").unwrap_or_default();
        self.prints = self
            .st
            .read_jsonl("prints.jsonl")
            .iter()
            .filter_map(|v| {
                let n = v.get("n")?.as_f64()? as usize;
                let h = v.get("h")?.as_arr()?.iter().filter_map(Json::as_str).filter_map(|x| u64::from_str_radix(x, 16).ok()).collect();
                Some((n, h))
            })
            .collect();
    }

    fn save(&self, status: &str) {
        let q = |v: &[String]| Json::Arr(v.iter().map(|s| Json::str(s)).collect());
        let t = Json::obj(vec![
            ("question", Json::str(&self.cfg.question)),
            ("status", Json::str(status)),
            ("plan", self.plan.to_json()),
            ("tried", q(&self.tried)),
            ("sources", Json::Num(self.sources as f64)),
            ("notes", Json::Num(self.notes.len() as f64)),
            ("dry", Json::Num(self.dry as f64)),
            ("steps_run", Json::Num(self.steps_run as f64)),
            ("missing", Json::str(&self.missing)),
            ("draft", Json::str(&self.draft)),
            ("idle_minutes", Json::Num((self.cfg.idle.as_secs() / 60) as f64)),
            ("updated", Json::Num(store::now_secs() as f64)),
        ]);
        let _ = self.st.write("task.json", &t.dump());
        let _ = self.st.write_jsonl("frontier.jsonl", &self.frontier.iter().map(Item::to_json).collect::<Vec<_>>());
        let _ = self.st.write("digest.md", &self.digest);
        if !self.plan.steps.is_empty() {
            let _ = self.st.write("Todo.md", &self.plan.markdown());
        }
    }

    fn log(&mut self, what: &str, detail: &str) {
        let _ = self.st.append_json(
            "log.jsonl",
            &Json::obj(vec![("t", Json::Num(store::now_secs() as f64)), ("what", Json::str(what)), ("detail", Json::str(detail))]),
        );
    }

    fn say(&mut self, line: &str) {
        self.log("say", line);
        (self.on)(Event::Log(line.to_string()));
    }

    // what was just done, as a line that stays: the way the research went, step by step
    fn tool(&mut self, line: &str) {
        self.log("tool", line);
        self.trail.push(line.to_string());
        (self.on)(Event::Tool(line.to_string()));
    }

    // a line of Notes.md, when notes are on; the file starts with the question
    fn note_md(&mut self, line: &str) {
        if !self.cfg.notes {
            return;
        }
        if !self.st.path("Notes.md").exists() {
            let _ = self.st.write("Notes.md", &format!("# Notes\n\nQuestion: {}\n\n", self.cfg.question.trim()));
        }
        let _ = self.st.append("Notes.md", line);
    }

    fn todo(&mut self, line: &str) {
        self.log("todo", line);
        (self.on)(Event::Todo(line.to_string()));
    }

    fn todo_list(&mut self) {
        for l in self.plan.lines() {
            self.todo(&l);
        }
    }

    fn show(&mut self, doing: &str) {
        let e = self.started.elapsed().as_secs();
        let at = match self.now.split(' ').next() {
            Some(id) if !id.is_empty() => format!("step {} · ", self.plan.place(id)),
            _ => String::new(),
        };
        let line = format!("[{}:{:02}] {}{} · notes {} · sources {}", e / 60, e % 60, at, doing, self.notes.len(), self.sources);
        self.status = doing.to_string();
        (self.on)(Event::Status(line));
    }

    // ---- sizes, in bytes, from the context in tokens ----

    fn piece_bytes(&self) -> usize {
        self.tokens.bytes(self.cfg.ctx * 2 / 5)
    }
    fn digest_cap(&self) -> usize {
        self.tokens.bytes(self.cfg.ctx / 5)
    }
    fn map_cap(&self) -> usize {
        self.tokens.bytes(self.cfg.ctx / 5)
    }

    fn head(&self) -> steps::Head {
        let todo = self.plan.text(self.tokens.bytes(self.cfg.ctx / 10).max(600));
        steps::head(&self.cfg.question, &self.plan.done_when, &self.digest).with_todo(&todo, &self.now).with_unknown(&self.missing)
    }

    // every model step goes through here: cancel, failures in a row, token calibration
    fn step<T>(&mut self, r: Result<(T, Reply), String>) -> Result<Option<T>, Stop> {
        match r {
            Ok((v, reply)) => {
                self.fails = 0;
                // how much of each prompt the engine had cached: the check that the stable start works
                if let Some(p) = reply.prompt_tokens {
                    self.log("prompt", &format!("{} tokens, {} cached", p, reply.cached.unwrap_or(0)));
                }
                if let Some(p) = reply.prompt_tokens {
                    self.tokens.calibrate(reply.bytes, p);
                }
                Ok(Some(v))
            }
            Err(e) if e == CANCELLED => Err(Stop::Because("stopped with Ctrl+C".into())),
            Err(e) => {
                self.fails += 1;
                self.say(&format!("model step failed: {}", e));
                if self.fails >= 3 {
                    return Err(Stop::Because(format!("the model failed three times in a row ({})", e)));
                }
                Ok(None)
            }
        }
    }

    // the time with no new fact that ends the run: the size's, or less when set lower
    fn idle(&self) -> Duration {
        self.cfg.idle.min(Duration::from_secs(self.plan.size.budget().2 * 60))
    }

    fn budget_spent(&self) -> bool {
        let (steps, sources, _) = self.plan.size.budget();
        self.steps_run >= steps || self.sources >= sources
    }

    fn checks(&mut self) -> Result<(), Stop> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Stop::Because("stopped with Ctrl+C".into()));
        }
        let idle = self.idle();
        if self.last_useful.elapsed() >= idle {
            return Err(Stop::Because(format!("no new fact for {} minutes", idle.as_secs() / 60)));
        }
        if self.st.size() > self.cfg.max_disk {
            return Err(Stop::Because(format!("the research folder passed {} MB", self.cfg.max_disk >> 20)));
        }
        Ok(())
    }

    // ---- the loop ----

    pub fn run(&mut self) -> Outcome {
        let stop = match self.go() {
            Ok(()) => Stop::Because("done".into()),
            Err(s) => s,
        };
        self.finish(stop)
    }

    fn go(&mut self) -> Result<(), Stop> {
        if self.cfg.question.is_empty() {
            return Err(Stop::Because("no question".into()));
        }
        if self.plan.steps.is_empty() {
            self.plan()?;
        } else {
            self.say(&format!("resuming: {} notes, {} sources, {} links waiting", self.notes.len(), self.sources, self.frontier.len()));
        }
        loop {
            self.checks()?;
            // the size's budget spent: one last answer from the notes, then the end
            if self.budget_spent() {
                if !(self.answered && self.notes.len() == self.notes_at_last_answer) {
                    if let Some(stop) = self.try_answer()? {
                        return Err(stop);
                    }
                }
                let (steps, sources, _) = self.plan.size.budget();
                return Err(Stop::Because(format!("the budget for a {} question is spent ({} steps, {} sources)", self.plan.size.name(), steps, sources)));
            }
            let i = match self.plan.next(&self.hint) {
                Some(i) => i,
                None => return Err(Stop::Because("the to-do list has no open step left".into())),
            };
            self.hint.clear();
            if self.plan.steps[i].kind == "answer" {
                if let Some(stop) = self.answer_step()? {
                    return Err(stop);
                }
                continue;
            }
            self.plan.steps[i].status = Status::Doing;
            self.plan.steps[i].runs += 1;
            self.steps_run += 1;
            let st = self.plan.steps[i].clone();
            self.now = st.title();
            self.trail.clear();
            self.todo(&self.plan.steps[i].line());
            self.save("running");
            let before = self.notes.len();
            self.run_step(&st)?;
            let gave = self.gave(before);
            let answer_now = self.review(&st.id, &gave)?;
            self.now.clear();
            self.save("running");
            if answer_now {
                if let Some(stop) = self.try_answer()? {
                    return Err(stop);
                }
                // not yet: what is missing becomes a step of its own
                if !self.missing.is_empty() {
                    let m = self.missing.clone();
                    self.plan.missing(&m);
                }
            }
        }
    }

    // the model writes the to-do list; twice failed, the list is: search the question, then answer
    fn plan(&mut self) -> Result<(), Stop> {
        if self.cfg.planner {
            self.show("planning");
        }
        let mut plan = None;
        // /todo off: no model plan, the fixed one below
        for _ in 0..if self.cfg.planner { 2 } else { 0 } {
            let r = steps::plan(self.brain, &self.cfg.question, &self.cancel);
            if let Some(p) = self.step(r)? {
                plan = Some(p);
                break;
            }
        }
        let mut p = plan.unwrap_or_else(|| Todo::fallback(&self.cfg.question));
        if p.goal.is_empty() {
            p.goal = self.cfg.question.clone();
        }
        if p.done_when.is_empty() {
            p.done_when = "a direct answer to the question".into();
        }
        // a list with nothing to do but answer still looks once
        if p.only_answer_left() {
            p.add("", NewStep { kind: "search".into(), what: self.cfg.question.clone(), priority: 1, ..NewStep::default() });
        }
        self.plan = p;
        self.log("plan", &self.plan.text(1 << 20));
        self.todo_list();
        self.save("running");
        Ok(())
    }

    // one step of the list, done by code: searches and reading, or nothing for a step that only weighs
    fn run_step(&mut self, st: &Step) -> Result<(), Stop> {
        match st.kind.as_str() {
            "compare" => Ok(()),
            "read" => {
                let link = st.what.split_whitespace().map(|w| w.trim_matches(|c: char| "()<>[],;\"'".contains(c))).find(|w| w.starts_with("http://") || w.starts_with("https://")).map(str::to_string);
                match link {
                    Some(l) if self.is_new(&l) => {
                        let item = Item { url: l, title: String::new(), snippet: String::new(), score: 10, depth: 0 };
                        self.open(&item)
                    }
                    _ => self.read_best_links(1, false),
                }
            }
            _ => {
                let mut qs = st.queries.clone();
                if qs.is_empty() || st.runs > 1 {
                    self.show(&format!("writing searches for step {}", st.id));
                    let head = self.head();
                    let r = steps::queries(self.brain, &head, &self.tried, &self.cancel);
                    if let Some(more) = self.step(r)? {
                        qs = more;
                    }
                }
                let before = self.added;
                for q in qs.iter().take(4) {
                    self.checks()?;
                    self.search(q)?;
                }
                // searches that bring no new link, step after step: the web has nothing more on this
                if self.added == before && self.frontier.is_empty() {
                    self.dry += 1;
                    if self.dry >= 3 {
                        return Err(Stop::Because("three rounds of new searches found no new links".into()));
                    }
                    return Ok(());
                }
                self.dry = 0;
                self.read_best_links(self.plan.size.reads(), st.kind == "verify")
            }
        }
    }

    // the best links waiting, up to `n`; for a check, a site not read yet comes first
    fn read_best_links(&mut self, n: usize, other_site: bool) -> Result<(), Stop> {
        let hosts: Vec<String> = self.notes.iter().filter_map(|x| url::parse(&x.url).map(|u| u.host.clone())).collect();
        for _ in 0..n {
            self.checks()?;
            if self.frontier.is_empty() || self.budget_spent() {
                return Ok(());
            }
            let new_site = |it: &Item| !other_site || !url::parse(&it.url).map(|u| hosts.contains(&u.host)).unwrap_or(false);
            // the best link next; fewer hops from the search first when scores tie
            let i = (0..self.frontier.len())
                .max_by_key(|&i| (new_site(&self.frontier[i]), self.frontier[i].score, u64::MAX - self.frontier[i].depth, u64::MAX - i as u64))
                .unwrap();
            let item = self.frontier.remove(i);
            self.open(&item)?;
            self.save("running");
        }
        Ok(())
    }

    // what a step gave, for its review: the new notes and the lines of what was done
    fn gave(&self, before: usize) -> String {
        let mut s = match self.notes.len() - before {
            0 => "no new notes\n".to_string(),
            n => format!("{} new note{}:\n", n, if n == 1 { "" } else { "s" }),
        };
        for n in &self.notes[before..] {
            s.push_str(&n.line());
        }
        let t = if self.trail.len() > 12 { &self.trail[self.trail.len() - 12..] } else { &self.trail[..] };
        if !t.is_empty() {
            s.push_str("done:\n");
            for l in t {
                s.push_str(&format!("- {}\n", l));
            }
        }
        s
    }

    // the model looks at what the step gave and changes the list; returns answer_now
    fn review(&mut self, id: &str, gave: &str) -> Result<bool, Stop> {
        if self.cfg.planner {
            self.show(&format!("reviewing step {}", id));
        }
        let head = self.head();
        let ran = self.now.clone();
        // without a review (or with /todo off) the step counts as done, so the list moves on
        let rv = if self.cfg.planner {
            let r = steps::review(self.brain, &head, &ran, gave, &self.cancel);
            self.step(r)?.unwrap_or(Review { done: true, ..Review::default() })
        } else {
            Review { done: true, ..Review::default() }
        };
        let i = match self.plan.steps.iter().position(|x| x.id == id) {
            Some(i) => i,
            None => return Ok(rv.answer_now),
        };
        let kw = self.plan.keywords.len();
        let c = self.plan.apply(i, &rv);
        let notice = rv.notice.split_whitespace().collect::<Vec<_>>().join(" ");
        if !notice.is_empty() {
            self.note_md(&format!("- Noticed (step {}): {}", id, notice));
            if self.cfg.notes {
                (self.on)(Event::Log(format!("noticed: {}", notice)));
            }
        }
        if self.plan.keywords.len() > kw {
            let k = self.plan.keywords[kw..].join(", ");
            self.note_md(&format!("- Keywords (step {}): {}", id, k));
        }
        // only the lines that changed: steps closed, added and dropped
        let mut lines: Vec<String> = c.closed.iter().filter_map(|id| self.plan.get(id)).map(|s| s.line()).collect();
        lines.extend(c.added.iter().filter_map(|id| self.plan.get(id)).map(|s| s.added_line()));
        lines.extend(c.dropped.iter().filter_map(|id| self.plan.get(id)).map(|s| s.line()));
        for l in lines {
            self.todo(&l);
        }
        if let Some(r) = &c.raised {
            self.say(&format!("bigger than planned: {}", r));
        }
        if !c.is_empty() {
            self.log("plan-edit", &format!("closed {:?} added {:?} dropped {:?} raised {:?}", c.closed, c.added, c.dropped, c.raised));
        }
        self.hint = rv.next.clone();
        Ok(rv.answer_now)
    }

    // the answer step: tried when nothing else is left; a rejected answer leaves a step for what is missing
    fn answer_step(&mut self) -> Result<Option<Stop>, Stop> {
        if self.answered && self.notes.len() == self.notes_at_last_answer {
            // asked already with these same notes: look for what is missing instead
            let what = if self.missing.is_empty() { "sources the answer can cite".to_string() } else { self.missing.clone() };
            if self.plan.missing(&what).is_empty() {
                return Ok(Some(Stop::Because("the to-do list ran out before the answer was found".into())));
            }
            self.answered = false;
            return Ok(None);
        }
        self.try_answer()
    }

    fn search(&mut self, q: &Query) -> Result<(), Stop> {
        let key = format!("{}: {}", q.source, q.q);
        if self.tried.contains(&key) {
            return Ok(());
        }
        self.tried.push(key);
        let b = match Backend::named(&q.source, self.cfg.searx.as_deref()) {
            Some(b) => b,
            None => Backend::named("web", self.cfg.searx.as_deref()).unwrap(),
        };
        self.show(&format!("searching {} for \"{}\"", b.name(), short(&q.q, 60)));
        let tmp = self.st.path("search.tmp");
        let hits = match self.web.search(&b, &q.q, &tmp, &self.cancel) {
            Ok(h) => h,
            Err(e) => {
                if self.cancel.load(Ordering::Relaxed) {
                    return Err(Stop::Because("stopped with Ctrl+C".into()));
                }
                self.tool(&format!("Searched {} \"{}\" · failed: {}", b.name(), short(&q.q, 80), e));
                return Ok(());
            }
        };
        self.log("search", &format!("{} \"{}\": {} hits", b.name(), q.q, hits.len()));
        let all = hits.len();
        let fresh: Vec<Hit> = hits.into_iter().filter(|h| self.is_new(&h.url)).take(10).collect();
        let new = if fresh.len() < all { format!(" ({} new)", fresh.len()) } else { String::new() };
        self.tool(&format!("Searched {} \"{}\" · {} result{}{}", b.name(), short(&q.q, 80), all, if all == 1 { "" } else { "s" }, new));
        if fresh.is_empty() {
            return Ok(());
        }
        let head = self.head();
        let cands: Vec<steps::Candidate> = fresh.iter().map(|h| steps::Candidate { url: &h.url, title: &h.title, snippet: &h.snippet }).collect();
        let r = steps::rank(self.brain, &head, &cands, &self.cancel);
        // without scores, keep the search's own order
        let scores = self.step(r)?.unwrap_or_else(|| (0..fresh.len()).map(|i| (10 - i.min(9)) as u8 / 2 + 1).collect());
        for (h, s) in fresh.iter().zip(scores) {
            if s > 0 {
                self.add(&h.url, &h.title, &h.snippet, s as u64, 0);
            }
        }
        Ok(())
    }

    fn is_new(&self, link: &str) -> bool {
        let n = match url::parse(link) {
            Some(u) => url::normalize(&u),
            None => return false,
        };
        !self.seen.contains(&n) && !self.frontier.iter().any(|f| url::parse(&f.url).map(|u| url::normalize(&u)) == Some(n.clone()))
    }

    fn add(&mut self, link: &str, title: &str, snippet: &str, score: u64, depth: u64) {
        if depth > self.cfg.max_depth || !self.is_new(link) {
            return;
        }
        self.frontier.push(Item { url: link.to_string(), title: title.to_string(), snippet: snippet.to_string(), score, depth });
        self.added += 1;
        if self.frontier.len() > 500 {
            let worst = (0..self.frontier.len()).min_by_key(|&i| self.frontier[i].score).unwrap();
            self.frontier.remove(worst);
        }
    }

    // ---- one source ----

    fn open(&mut self, item: &Item) -> Result<(), Stop> {
        if let Some(u) = url::parse(&item.url) {
            let n = url::normalize(&u);
            self.seen.push(n.clone());
            let _ = self.st.append("seen.txt", &n);
        }
        self.sources += 1;
        let n = self.sources;
        let dir = self.st.source_dir(n);
        let _ = fs::create_dir_all(&dir);
        self.show(&format!("opening {}", short(&item.url, 80)));
        let body = match self.download(item, &dir)? {
            Some(b) => b,
            None => return Ok(()),
        };
        let title = if item.title.is_empty() { item.url.clone() } else { item.title.clone() };
        match body {
            Body::Doc(d, links, how) => {
                let title = if d.title.is_empty() { title } else { d.title.clone() };
                let (d, links) = match how {
                    Clean::No => (d, links),
                    _ => {
                        let host = if how == Clean::Site { url::parse(&item.url).map(|u| u.host.clone()).unwrap_or_default() } else { String::new() };
                        let (d, links, dropped) = self.cleaner.doc(&host, &d, &links);
                        if dropped > 0 {
                            self.log("clean", &format!("{} repeated lines dropped from source {}", dropped, n));
                        }
                        (d, links)
                    }
                };
                if d.text.trim().is_empty() {
                    self.tool(&format!("Skipped {} · no text", short(&item.url, 80)));
                    return Ok(());
                }
                // a copy of a page already read (a mirror, the same docs at another address)
                let print = clean::sketch(&d.text);
                if let Some((m, _)) = self.prints.iter().find(|(_, p)| clean::similar(&print, p) >= 0.8) {
                    let m = *m;
                    self.tool(&format!("Skipped {} · same text as source {}", short(&item.url, 80), m));
                    return Ok(());
                }
                if !print.is_empty() {
                    let h = Json::Arr(print.iter().map(|x| Json::str(&format!("{:x}", x))).collect());
                    let _ = self.st.append_json("prints.jsonl", &Json::obj(vec![("n", Json::Num(n as f64)), ("h", h)]));
                    self.prints.push((n, print));
                }
                let _ = fs::write(dir.join("text.txt"), &d.text);
                self.meta(n, item, &title, "doc");
                self.reading(n, &item.url, &title, |r| r.read_doc(n, &item.url, &title, &d, &links, item.depth, true))
            }
            Body::Tree(root) => {
                self.meta(n, item, &title, "tree");
                self.reading(n, &item.url, &title, |r| r.read_tree(n, &item.url, &title, &root, item.depth))
            }
        }
    }

    fn meta(&mut self, n: usize, item: &Item, title: &str, kind: &str) {
        let m = Json::obj(vec![("n", Json::Num(n as f64)), ("url", Json::str(&item.url)), ("title", Json::str(title)), ("kind", Json::str(kind))]);
        let _ = fs::write(self.st.source_dir(n).join("meta.json"), m.dump());
        self.log("source", &format!("{} {} {}", n, kind, item.url));
    }

    fn download(&mut self, item: &Item, dir: &Path) -> Result<Option<Body>, Stop> {
        let failed = |r: &mut Run, e: String| -> Result<Option<Body>, Stop> {
            if r.cancel.load(Ordering::Relaxed) {
                return Err(Stop::Because("stopped with Ctrl+C".into()));
            }
            r.tool(&format!("Skipped {} · {}", short(&item.url, 80), e));
            Ok(None)
        };
        // a whole repository is cloned; one file of it is read raw
        if let Some(raw) = repo::github_raw(&item.url) {
            return self.download(&Item { url: raw, ..item.clone() }, dir);
        }
        if repo::clone_url(&item.url).is_some() {
            self.show(&format!("cloning {}", short(&item.url, 80)));
            let root = dir.join("repo");
            return match self.web.clone_repo(&item.url, &root, &self.cancel) {
                Ok(()) => {
                    self.tool(&format!("Cloned {}", short(&item.url, 80)));
                    Ok(Some(Body::Tree(root)))
                }
                Err(e) => failed(self, e),
            };
        }
        let raw = dir.join("raw");
        let f = match self.web.fetch(&item.url, &raw, self.cfg.max_file, &self.cancel) {
            Ok(f) => f,
            Err(FetchError::Cancelled) => return Err(Stop::Because("stopped with Ctrl+C".into())),
            Err(e) => return failed(self, e.to_string()),
        };
        if f.status >= 400 || f.status == 0 {
            return failed(self, format!("the server answered {}", f.status));
        }
        let mut head = vec![0u8; 8192];
        let n = fs::File::open(&raw).and_then(|mut h| std::io::Read::read(&mut h, &mut head)).unwrap_or(0);
        head.truncate(n);
        let kind = doc::kind(&head, &f.ctype, &f.url);
        if !matches!(kind, Kind::Html | Kind::Text) || f.size <= self.cfg.max_page {
            let what = match &kind {
                Kind::Html => "Fetched",
                Kind::Text => "Fetched text",
                Kind::Pdf => "Downloaded PDF",
                Kind::Epub => "Downloaded EPUB",
                Kind::Zip | Kind::Tar(_) => "Downloaded archive",
                Kind::Other => "Downloaded",
            };
            self.tool(&format!("{} {} · {}", what, short(&f.url, 80), size_text(f.size)));
        }
        let base = url::parse(&f.url).or_else(|| url::parse(&item.url));
        match kind {
            Kind::Html | Kind::Text if f.size > self.cfg.max_page => failed(self, format!("page is over {} MB", self.cfg.max_page >> 20)),
            Kind::Html => {
                let bytes = fs::read(&raw).unwrap_or_default();
                let p = html::to_text(&String::from_utf8_lossy(&bytes));
                let mut links = Vec::new();
                if let Some(b) = &base {
                    for l in &p.links {
                        if let Some(u) = url::resolve(b, &l.href) {
                            let s = u.to_string();
                            if !links.iter().any(|(x, _): &(String, Option<usize>)| *x == s) {
                                links.push((s, l.at));
                            }
                        }
                    }
                }
                Ok(Some(Body::Doc(doc::from_html(&p), links, Clean::Site)))
            }
            Kind::Text => {
                let bytes = fs::read(&raw).unwrap_or_default();
                let name = f.url.rsplit('/').next().unwrap_or("").to_string();
                Ok(Some(Body::Doc(doc::from_text(&String::from_utf8_lossy(&bytes), &name), Vec::new(), Clean::No)))
            }
            Kind::Pdf => {
                self.show(&format!("reading PDF {}", short(&item.url, 80)));
                match doc::pdf(&raw, &self.cancel) {
                    Ok(d) => Ok(Some(Body::Doc(d, Vec::new(), Clean::Book))),
                    Err(e) => failed(self, e),
                }
            }
            Kind::Epub => {
                let x = dir.join("x");
                match doc::unpack(&raw, &kind, &x, self.cfg.max_file, &self.cancel).and_then(|_| doc::epub(&x)) {
                    Ok(d) => Ok(Some(Body::Doc(d, Vec::new(), Clean::Book))),
                    Err(e) => failed(self, e),
                }
            }
            Kind::Zip | Kind::Tar(_) => {
                let x = dir.join("x");
                match doc::unpack(&raw, &kind, &x, self.cfg.max_file, &self.cancel) {
                    Ok(()) => Ok(Some(Body::Tree(x))),
                    Err(e) => failed(self, e),
                }
            }
            Kind::Other => failed(self, format!("cannot read this kind of file ({})", if f.ctype.is_empty() { "unknown" } else { &f.ctype })),
        }
    }

    // one source read from start to end; it is left early once two model steps in a row find nothing
    fn reading(&mut self, _n: usize, _link: &str, title: &str, f: impl FnOnce(&mut Self) -> Result<(), Stop>) -> Result<(), Stop> {
        self.src_dry = 0;
        self.left = false;
        let r = f(self);
        if self.left {
            self.tool(&format!("Left \"{}\" · two reads in a row gave nothing new", short(title, 60)));
            self.left = false;
        }
        r
    }

    // ---- reading: code finds the parts that match the question, the model reads only those ----

    // the words the reading looks for: the question and its plan, and most of all what the last
    // answer said is still unknown
    fn query(&self) -> Vec<(String, f64)> {
        let mut parts: Vec<(&str, f64)> = vec![(&self.cfg.question, 1.0), (&self.plan.goal, 0.7), (&self.plan.done_when, 0.7), (&self.missing, 2.0)];
        for s in &self.plan.aims {
            parts.push((s, 0.7));
        }
        // the step running counts most after what is unknown, then the words it gathered
        parts.push((&self.now, 1.5));
        for k in &self.plan.keywords {
            parts.push((k, 1.0));
        }
        for t in &self.tried {
            parts.push((t, 0.5));
        }
        bm25::query(&parts)
    }

    // small parts, so a few of them make one model step
    fn chunk_bytes(&self) -> usize {
        (self.piece_bytes() / TOP).clamp(300, 1500)
    }

    // a long text: its map first when it has one, else its best parts; `map` false for files in a tree
    #[allow(clippy::too_many_arguments)]
    fn read_doc(&mut self, n: usize, link: &str, title: &str, d: &Doc, links: &[(String, Option<usize>)], depth: u64, map: bool) -> Result<(), Stop> {
        let size = self.chunk_bytes();
        let chunks = chunk::pieces(&d.text, size, size / 10);
        if chunks.is_empty() {
            return Ok(());
        }
        let texts: Vec<&str> = chunks.iter().map(|&(a, b)| &d.text[a..b]).collect();
        let scores = bm25::Index::new(&texts).scores(&self.query());
        let mut read = vec![false; chunks.len()];
        let r = Reading { n, link, title, d, links, depth, chunks: &chunks, scores: &scores };
        // short texts are read whole
        if chunks.len() <= TOP {
            let all: Vec<usize> = (0..chunks.len()).collect();
            self.read_parts(&r, &all, &mut read)?;
            return Ok(());
        }
        if !map || d.places.len() < 3 {
            self.read_best(&r, &mut read, None)?;
            return Ok(());
        }
        let mut greps: Vec<Vec<String>> = Vec::new();
        // sections already chosen: shown as read even when their other parts did not match
        let mut chosen = vec![false; d.places.len()];
        for _round in 0..12 {
            self.checks()?;
            let map = self.doc_map(d, &read, &chosen, &chunks, &scores);
            self.show(&format!("choosing where to read in \"{}\" ({} sections)", short(title, 50), d.places.len()));
            let head = self.head();
            let r2 = steps::choose(self.brain, &head, title, &map, &self.cancel);
            let choice = self.step(r2)?.unwrap_or(Choice::Read);
            self.log("choose", &format!("{:?}", choice));
            match choice {
                Choice::Leave => return Ok(()),
                Choice::Section(k) => {
                    let start = match d.places.get(k.saturating_sub(1)) {
                        Some(p) => p.at,
                        None => continue,
                    };
                    if chosen[k - 1] {
                        return Ok(()); // the same section twice: nothing more here
                    }
                    chosen[k - 1] = true;
                    let end = d.places.get(k).map(|p| p.at).unwrap_or(d.text.len()).max(start + 1);
                    self.read_best(&r, &mut read, Some((start, end)))?;
                }
                Choice::Grep(words) => {
                    if greps.contains(&words) {
                        return Ok(()); // asked the same thing twice: nothing more here
                    }
                    greps.push(words.clone());
                    let found = grep_text(&d.text, &words, self.piece_bytes());
                    if found.is_empty() {
                        self.log("grep", "nothing");
                        self.tool(&format!("Searched in \"{}\" for {} · nothing", short(title, 50), words.join(", ")));
                        continue;
                    }
                    self.show(&format!("searching \"{}\" for {}", short(title, 50), words.join(", ")));
                    let place = format!("lines with {}", words.join(", "));
                    self.extract(n, link, title, &place, &[(place.clone(), found.clone())], &[], depth)?;
                    let got = self.got();
                    self.tool(&format!("Searched in \"{}\" for {} · {} lines{}", short(title, 50), words.join(", "), found.lines().count(), got));
                }
                Choice::Read => {
                    if read.iter().all(|x| *x) {
                        return Ok(());
                    }
                    self.read_best(&r, &mut read, None)?;
                }
            }
            if self.left || read.iter().all(|x| *x) {
                return Ok(());
            }
        }
        Ok(())
    }

    // the best matching parts (in `range` when given), a few per model step, while the model says
    // more helps and the parts still match; when nothing matches, the parts in order from the first
    // not read
    fn read_best(&mut self, r: &Reading, read: &mut [bool], range: Option<(usize, usize)>) -> Result<(), Stop> {
        let inside = |i: usize| match range {
            Some((s, e)) => r.chunks[i].0 < e && r.chunks[i].1 > s,
            None => true,
        };
        let top = (0..r.chunks.len()).filter(|&i| inside(i)).map(|i| r.scores[i]).fold(0.0, f64::max);
        loop {
            self.checks()?;
            let mut s = r.scores.to_vec();
            for (i, x) in s.iter_mut().enumerate() {
                if !inside(i) || *x < top / 4.0 {
                    *x = 0.0;
                }
            }
            let mut pick = bm25::best(&s, read, TOP);
            if pick.is_empty() {
                // nothing (left) that matches: in order, but only once per text or section
                let none_read = (0..r.chunks.len()).filter(|&i| inside(i)).all(|i| !read[i]);
                if top > 0.0 || !none_read {
                    return Ok(());
                }
                pick = (0..r.chunks.len()).filter(|&i| inside(i) && !read[i]).take(TOP).collect();
                if pick.is_empty() {
                    return Ok(());
                }
            }
            if !self.read_parts(r, &pick, read)? || self.left {
                return Ok(());
            }
            if top == 0.0 && (0..r.chunks.len()).filter(|&i| inside(i)).all(|i| read[i]) {
                return Ok(());
            }
        }
    }

    // chosen parts to the model in one step, in text order, next ones joined; returns keep_reading
    fn read_parts(&mut self, r: &Reading, pick: &[usize], read: &mut [bool]) -> Result<bool, Stop> {
        let first = read.iter().all(|x| !x);
        let mut pick = pick.to_vec();
        pick.sort();
        let mut groups: Vec<(usize, usize)> = Vec::new(); // byte ranges
        let mut last = usize::MAX;
        for &i in &pick {
            read[i] = true;
            let (a, b) = r.chunks[i];
            match groups.last_mut() {
                Some(g) if last != usize::MAX && i == last + 1 => g.1 = b,
                _ => groups.push((a, b)),
            }
            last = i;
        }
        let parts: Vec<(String, String)> = groups.iter().map(|&(a, b)| (chunk::label(r.d, a, b), r.d.text[a..b].to_string())).collect();
        let labels: Vec<&str> = parts.iter().map(|p| p.0.as_str()).collect();
        let place = if parts.len() == 1 { labels[0].to_string() } else { format!("the parts that best match the question: {}", labels.join("; ")) };
        // links in these parts, and the page's other links (menus) with the first step
        let here: Vec<String> = r
            .links
            .iter()
            .filter(|(_, at)| match at {
                Some(x) => groups.iter().any(|&(a, b)| *x >= a && *x < b),
                None => first,
            })
            .map(|(u, _)| u.clone())
            .filter(|u| self.is_new(u))
            .take(40)
            .collect();
        let kind = if r.d.paged { "pdf" } else { "reading" };
        let done = read.iter().filter(|x| **x).count();
        self.show(&format!("{} {}/{} parts · \"{}\" {}", kind, done, r.chunks.len(), short(r.title, 50), short(&labels.join(", "), 60)));
        let keep = self.extract(r.n, r.link, r.title, &place, &parts, &here, r.depth)?;
        let got = self.got();
        let at = if labels.iter().all(|l| l.is_empty()) { String::new() } else { format!(" {}", short(&labels.join(", "), 80)) };
        self.tool(&format!("Read \"{}\"{}{}", short(r.title, 60), at, got));
        Ok(keep)
    }

    // a repository or an archive: the model reads its file map, then files or a search through them
    fn read_tree(&mut self, n: usize, link: &str, title: &str, root: &Path, depth: u64) -> Result<(), Stop> {
        let files = repo::files(root);
        if files.is_empty() {
            self.say(&format!("{} has no readable files", short(link, 80)));
            return Ok(());
        }
        let map = repo::map(&files);
        let _ = fs::write(self.st.source_dir(n).join("map.txt"), &map.text);
        let mut read = vec![false; files.len()];
        let mut greps: Vec<Vec<String>> = Vec::new();
        // file paths that share words with the question are marked, and kept when the list is cut
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        let scores = bm25::Index::new(&paths).scores(&self.query());
        for _round in 0..16 {
            self.checks()?;
            let lines: Vec<(String, f64)> = files.iter().enumerate().map(|(i, f)| (format!("{}. {}{}{}", i + 1, f.path, mark(scores[i], &scores), if read[i] { " (read)" } else { "" }), scores[i])).collect();
            let listing = fit_best(&lines, self.map_cap());
            self.show(&format!("choosing files in {} ({} files)", short(title, 50), files.len()));
            let head = self.head();
            let r = steps::choose(self.brain, &head, title, &listing, &self.cancel);
            let choice = self.step(r)?.unwrap_or(Choice::Leave);
            self.log("choose", &format!("{:?}", choice));
            match choice {
                Choice::Leave => return Ok(()),
                Choice::Grep(words) => {
                    if greps.contains(&words) {
                        return Ok(());
                    }
                    greps.push(words.clone());
                    let hits = repo::grep(root, &files, &words, 200);
                    if hits.is_empty() {
                        self.tool(&format!("Grepped {} for {} · nothing", short(title, 50), words.join(", ")));
                        continue;
                    }
                    let mut text = String::new();
                    for h in &hits {
                        text.push_str(&format!("{}:{}: {}\n", h.path, h.line, h.text));
                    }
                    let text = fit(&text, self.piece_bytes());
                    self.show(&format!("searching {} for {}", short(title, 50), words.join(", ")));
                    let place = format!("search for {}", words.join(", "));
                    self.extract(n, link, title, &place, &[(place.clone(), text)], &[], depth)?;
                    let got = self.got();
                    self.tool(&format!("Grepped {} for {} · {} hits{}", short(title, 50), words.join(", "), hits.len(), got));
                }
                other => {
                    let k = match k_of(&other, &read) {
                        Some(k) => k,
                        None => return Ok(()),
                    };
                    read[k] = true;
                    let f = &files[k];
                    if let Some(d) = repo::read(root, &f.path) {
                        let flink = format!("{} {}", link, f.path);
                        self.read_doc(n, &flink, &format!("{} {}", title, f.path), &d, &[], depth, false)?;
                    }
                }
            }
            if self.left {
                return Ok(());
            }
        }
        Ok(())
    }

    // parts of a text to the model in one step; new quotes are checked against those parts before
    // they become notes, and each note gets the place of the part its quote is in
    #[allow(clippy::too_many_arguments)]
    fn extract(&mut self, n: usize, link: &str, title: &str, place: &str, parts: &[(String, String)], links: &[String], depth: u64) -> Result<bool, Stop> {
        self.compact()?;
        let piece = if parts.len() == 1 {
            parts[0].1.clone()
        } else {
            parts.iter().map(|(l, t)| format!("--- {} ---\n{}", l, t.trim_end())).collect::<Vec<_>>().join("\n\n")
        };
        let piece = piece.as_str();
        let head = self.head();
        let r = steps::extract(self.brain, &head, title, place, piece, links, &self.cancel);
        let e = match self.step(r)? {
            Some(e) => e,
            None => return Ok(true),
        };
        let mut new = 0;
        for f in e.facts {
            if !steps::quote_in(piece, &f.quote) {
                self.log("quote-rejected", &short(&f.quote, 200));
                continue;
            }
            let q = norm(&f.quote);
            if self.notes.iter().any(|x| norm(&x.quote) == q) {
                continue;
            }
            let at = parts.iter().find(|p| steps::quote_in(&p.1, &f.quote)).map(|p| p.0.as_str()).unwrap_or(place);
            let note = Note { n: self.notes.len() + 1, quote: q, note: f.note, source: n, place: at.to_string(), url: link.to_string(), title: title.to_string() };
            let _ = self.st.append_json("notes.jsonl", &note.to_json());
            let step = self.now.split(' ').next().filter(|s| !s.is_empty()).map(|s| format!(" (step {})", s)).unwrap_or_default();
            self.note_md(&format!("- Found [{}]{}: {} · \"{}\", {} · {}", note.n, step, note.note, short(&note.title, 80), note.place, note.url));
            self.digest.push_str(&note.line());
            self.notes.push(note);
            new += 1;
        }
        self.last_new = new;
        // a source that gives nothing twice in a row is left
        self.src_dry = if new == 0 { self.src_dry + 1 } else { 0 };
        if self.src_dry >= 2 {
            self.left = true;
        }
        if new > 0 {
            // the hour counts from the last useful fact
            self.last_useful = Instant::now();
            self.log("say", &format!("+{} notes from \"{}\" {}", new, short(title, 50), place));
        }
        for k in e.links {
            if let Some(u) = links.get(k - 1) {
                self.add(u, "", &format!("linked from {}", title), 7, depth + 1);
            }
        }
        Ok(e.keep_reading)
    }

    // the end of a tool line: the notes the last piece gave
    fn got(&mut self) -> String {
        match std::mem::take(&mut self.last_new) {
            0 => String::new(),
            1 => " · +1 note".into(),
            n => format!(" · +{} notes", n),
        }
    }

    fn compact(&mut self) -> Result<(), Stop> {
        if self.digest.len() <= self.digest_cap() {
            return Ok(());
        }
        self.show("shortening the notes");
        let head = self.head();
        let r = steps::compact(self.brain, &head, &self.cancel);
        match self.step(r)? {
            Some(d) if !d.trim().is_empty() && d.len() < self.digest.len() => {
                self.digest = d.trim_end().to_string() + "\n";
                self.log("compact", &format!("{} bytes", self.digest.len()));
            }
            // the model could not shorten it: keep the newest notes that fit
            _ => {
                let cap = self.digest_cap();
                let mut kept = String::new();
                for line in self.digest.lines().rev() {
                    if kept.len() + line.len() + 1 > cap {
                        break;
                    }
                    kept.insert_str(0, &format!("{}\n", line));
                }
                self.digest = kept;
            }
        }
        Ok(())
    }

    fn try_answer(&mut self) -> Result<Option<Stop>, Stop> {
        self.notes_at_last_answer = self.notes.len();
        self.answered = true;
        self.show("trying an answer");
        let head = self.head();
        let r = steps::answer(self.brain, &head, &self.cancel);
        let d = match self.step(r)? {
            Some(d) => d,
            None => return Ok(None),
        };
        if !d.answer.is_empty() {
            self.draft = d.answer.clone();
        }
        if !d.found {
            if !d.missing.is_empty() {
                self.missing = d.missing.clone();
                self.log("missing", &d.missing);
            }
            return Ok(None);
        }
        // code first: every cited note exists and its quote is still in its saved source
        let mut cites = d.cites.clone();
        cites.sort();
        cites.dedup();
        if cites.is_empty() || cites.iter().any(|c| *c < 1 || *c > self.notes.len()) {
            self.log("answer-rejected", &format!("cites notes that do not exist: {:?}", d.cites));
            return Ok(None);
        }
        let mut quotes = String::new();
        for &c in &cites {
            let note = &self.notes[c - 1];
            let text = fs::read_to_string(self.st.source_dir(note.source).join("text.txt")).unwrap_or_default();
            // tree sources keep no single text: their quotes were checked against the piece
            if !text.is_empty() && !steps::quote_in(&text, &note.quote) {
                self.log("answer-rejected", &format!("quote of note {} not in its source", c));
                return Ok(None);
            }
            quotes.push_str(&format!("[{}] \"{}\"\n", c, note.quote));
        }
        self.show("checking the answer against its quotes");
        let r = steps::verify(self.brain, &self.cfg.question, &d.answer, &quotes, &self.cancel);
        match self.step(r)? {
            Some((true, _)) => {
                for st in self.plan.steps.iter_mut().filter(|x| x.kind == "answer" && !x.closed()) {
                    st.status = Status::Done;
                    st.result = "found and checked".into();
                }
                Ok(Some(Stop::Found(d.answer, cites)))
            }
            Some((false, problem)) => {
                self.say(&format!("answer not backed yet: {}", problem));
                self.missing = problem;
                Ok(None)
            }
            None => Ok(None),
        }
    }

    // ---- the end ----

    fn finish(&mut self, stop: Stop) -> Outcome {
        let (found, answer, cites, reason) = match stop {
            Stop::Found(a, c) => (true, a, c, "found and checked".to_string()),
            Stop::Because(r) => (false, self.draft.clone(), Vec::new(), r),
        };
        let status = if found {
            "found"
        } else if reason.contains("Ctrl+C") {
            "stopped"
        } else {
            "ended"
        };
        self.save(status);
        if !self.plan.steps.is_empty() {
            self.todo_list();
        }
        let sources: Vec<String> = cites.iter().filter_map(|&c| self.notes.get(c - 1)).map(|n| format!("[{}] {} · {}", n.n, n.url, n.place)).collect();
        let report = self.write_report(found, &answer, &cites, &reason);
        self.log("end", &reason);
        Outcome { found, answer, sources, reason, report }
    }

    fn write_report(&self, found: bool, answer: &str, cites: &[usize], reason: &str) -> PathBuf {
        let e = self.started.elapsed().as_secs();
        let mut r = format!("# {}\n\n", self.cfg.question.trim());
        if found {
            r.push_str(&format!("## Answer\n\n{}\n\n## Sources\n\n", answer.trim()));
            for &c in cites {
                if let Some(n) = self.notes.get(c - 1) {
                    r.push_str(&format!("[{}] {} · {}\n> {}\n\n", n.n, n.url, n.place, n.quote));
                }
            }
        } else {
            r.push_str(&format!("## Not found yet\n\nStopped: {}.\n\n", reason));
            if !answer.trim().is_empty() {
                r.push_str(&format!("Best answer so far (not checked):\n\n{}\n\n", answer.trim()));
            }
            if !self.missing.is_empty() {
                r.push_str(&format!("Still unknown: {}\n\n", self.missing));
            }
        }
        // the list as it ended: what was planned, found, added and dropped
        if !self.plan.steps.is_empty() {
            r.push_str(&format!("## To-do ({})\n\nGoal: {}\n\n", self.plan.size.name(), self.plan.goal));
            for st in &self.plan.steps {
                r.push_str(&format!("    {}\n", st.line()));
            }
            if !self.plan.keywords.is_empty() {
                r.push_str(&format!("\nKeywords: {}\n", self.plan.keywords.join(", ")));
            }
            r.push('\n');
        }
        r.push_str(&format!("## Notes ({})\n\n", self.notes.len()));
        for n in &self.notes {
            r.push_str(&format!("[{}] {}\n> {}\n— {} · {}\n\n", n.n, n.note, n.quote, n.url, n.place));
        }
        r.push_str(&format!(
            "---\n{} sources opened, {} searches, {} min this session. Folder: {}\n",
            self.sources,
            self.tried.len(),
            e / 60,
            self.st.dir.display()
        ));
        let _ = self.st.write("report.md", &r);
        self.st.path("report.md")
    }

    // the text's sections, each marked by how well its best part matches the question
    fn doc_map(&self, d: &Doc, read: &[bool], chosen: &[bool], chunks: &[(usize, usize)], scores: &[f64]) -> String {
        let mut sec = Vec::new();
        for (i, p) in d.places.iter().enumerate() {
            let end = d.places.get(i + 1).map(|x| x.at).unwrap_or(d.text.len()).max(p.at + 1);
            let inside: Vec<usize> = (0..chunks.len()).filter(|&k| chunks[k].0 < end && chunks[k].1 > p.at).collect();
            let best = inside.iter().map(|&k| scores[k]).fold(0.0, f64::max);
            let done = chosen[i] || (!inside.is_empty() && inside.iter().all(|&k| read[k]));
            sec.push((short(&p.label, 90), best, done));
        }
        let all: Vec<f64> = sec.iter().map(|x| x.1).collect();
        let lines: Vec<(String, f64)> = sec.iter().enumerate().map(|(i, (l, sc, done))| (format!("{}. {}{}{}", i + 1, l, mark(*sc, &all), if *done { " (read)" } else { "" }), *sc)).collect();
        fit_best(&lines, self.map_cap())
    }
}

// which file a Section(n) or Read means: n, or the first one not read (README first)
fn k_of(c: &Choice, read: &[bool]) -> Option<usize> {
    match c {
        Choice::Section(k) if *k >= 1 && *k <= read.len() => Some(k - 1),
        Choice::Read => read.iter().position(|r| !r),
        _ => None,
    }
}

// " [matches]" on the lines that match the question best (a quarter of the best score or more)
fn mark(score: f64, all: &[f64]) -> &'static str {
    let top = all.iter().cloned().fold(0.0, f64::max);
    if score > 0.0 && score >= top / 4.0 {
        " [matches]"
    } else {
        ""
    }
}

// all lines when they fit; else the best matching ones, in their order, then an even spread of the rest
fn fit_best(lines: &[(String, f64)], cap: usize) -> String {
    let total: usize = lines.iter().map(|l| l.0.len() + 1).sum();
    if total <= cap {
        return lines.iter().map(|l| format!("{}\n", l.0)).collect();
    }
    let mut order: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].1 > 0.0).collect();
    order.sort_by(|&a, &b| lines[b].1.partial_cmp(&lines[a].1).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    let mut keep = vec![false; lines.len()];
    let mut used = 0;
    let budget = cap / 2; // half for the best matches, half for the spread
    for i in order {
        if used + lines[i].0.len() + 1 > budget {
            break;
        }
        keep[i] = true;
        used += lines[i].0.len() + 1;
    }
    let rest: String = lines.iter().enumerate().filter(|(i, _)| !keep[*i]).map(|(_, l)| format!("{}\n", l.0)).collect();
    let spread = fit(&rest, cap.saturating_sub(used));
    let spread: Vec<&str> = spread.lines().filter(|l| !l.starts_with("(map cut")).collect();
    let mut out = String::new();
    let mut shown = 0;
    for (i, l) in lines.iter().enumerate() {
        if keep[i] || spread.contains(&l.0.as_str()) {
            out.push_str(&l.0);
            out.push('\n');
            shown += 1;
        }
    }
    out.push_str(&format!("(map cut to fit: {} of {} lines shown, the best matches first; use grep to find the rest)\n", shown, lines.len()));
    out
}

// keep lines from the top and an even spread of the rest until `cap` bytes, so a 500-page map still fits
fn fit(s: &str, cap: usize) -> String {
    if s.len() <= cap {
        return s.to_string();
    }
    let lines: Vec<&str> = s.lines().collect();
    let avg = s.len() / lines.len().max(1) + 1;
    let keep = (cap / avg).max(1);
    let step = lines.len().div_ceil(keep);
    let mut out: String = lines.iter().step_by(step.max(1)).map(|l| format!("{}\n", l)).collect();
    out.push_str(&format!("(map cut to fit: every {} line shown, {} in all; use grep to find the rest)\n", ordinal(step), lines.len()));
    out
}

fn ordinal(n: usize) -> String {
    match n {
        1 => "1st".into(),
        2 => "2nd".into(),
        3 => "3rd".into(),
        _ => format!("{}th", n),
    }
}

// lines holding any of the words, with one line around each, as one piece
fn grep_text(text: &str, words: &[String], cap: usize) -> String {
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).filter(|w| !w.trim().is_empty()).collect();
    let lines: Vec<&str> = text.lines().collect();
    let mut keep = vec![false; lines.len()];
    for (i, l) in lines.iter().enumerate() {
        let low = l.to_lowercase();
        if words.iter().any(|w| low.contains(w.as_str())) {
            let end = (i + 2).min(lines.len());
            keep[i.saturating_sub(1)..end].iter_mut().for_each(|k| *k = true);
        }
    }
    let mut out = String::new();
    let mut last = usize::MAX;
    for (i, l) in lines.iter().enumerate() {
        if !keep[i] {
            continue;
        }
        if last != usize::MAX && i != last + 1 {
            out.push_str("…\n");
        }
        out.push_str(&format!("{}: {}\n", i + 1, l));
        last = i;
        if out.len() > cap {
            break;
        }
    }
    out
}
