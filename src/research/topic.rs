// Learn mode for topics (@learn +topic): research in rounds on top of the research engine (run.rs).
// Each round:
//   plan      the model lists subtopics, least known first, and keywords for the topic
//   gather    one research run per subtopic (up to 3 a round): quotes and sources (research/)
//   claims    the model turns each subtopic's notes into claims; code marks each one
//             verified (2+ sites agree, or a test program passed), sourced (2+ quotes from one site),
//             single (one quote) or contradicted (sources disagree, or the test program failed)
//   test      small programs for claims code can check, in code/NN, run under the /command rules
//             (off runs none, ask asks first), 60 s each, from their folder only, up to 3 fixes
//   compare   once 2-3 repositories were found: compare.md
//   quiz      the model asks itself about the new claims; wrong answers become lesson drafts (flow::run)
// knowledge.md (every claim, quotes, sources, tests), guide.md (verified and sourced claims, short),
// quiz.jsonl, drafts.jsonl, claims.jsonl and state.json are written after every round, so Ctrl+C
// loses nothing and the same topic later goes on from there. After 3 rounds with nothing new the user
// is asked whether to keep going.
//
// Topics live in <project>/.hurairah/learn/ in a project, else in ~/.hurairah/learn/: topics.json
// lists them (T1, T2...), each has its folder.

use crate::init::probe::{self, Probe, Tried, Verdict};
use crate::json::{self, Json};
use crate::research::steps::{Brain, Reply, CANCELLED};
use crate::research::store::{now_secs, slug};
use crate::settings::CommandMode;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const SYSTEM: &str = include_str!("../../include/topic/system.txt");
const PLAN: &str = include_str!("../../include/topic/plan.txt");
const CLAIMS: &str = include_str!("../../include/topic/claims.txt");
const CODE: &str = include_str!("../../include/topic/code.txt");
const FIX: &str = include_str!("../../include/topic/fix.txt");
const COMPARE: &str = include_str!("../../include/topic/compare.txt");
const QUIZ: &str = include_str!("../../include/topic/quiz.txt");

pub const SUBS_PER_ROUND: usize = 3;
pub const PROGRAMS_PER_ROUND: usize = 2;
pub const FIXES: usize = 3;
pub const RUN_LIMIT: Duration = Duration::from_secs(60);
pub const DRY_ROUNDS: u64 = 3;
pub const QUIZ_MAX: usize = 5;
pub const SUMMARY_CHARS: usize = 1500;
pub const MAX_FILES: usize = 10;
pub const MAX_FILE_BYTES: usize = 64 * 1024;
pub const MAX_CLAIM: usize = 300;

// ---------- topics ----------

pub fn dir(project_root: Option<&Path>) -> PathBuf {
    match project_root {
        Some(r) => crate::project::dir(r).join("learn"),
        None => crate::session::home().join("learn"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Topic {
    pub id: String, // T1, T2...
    pub name: String,
    pub slug: String, // its folder's name
    pub created: u64,
    pub keywords: Vec<String>,
    pub rounds: u64,
}

impl Topic {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("id", Json::str(&self.id)),
            ("name", Json::str(&self.name)),
            ("slug", Json::str(&self.slug)),
            ("created", Json::Num(self.created as f64)),
            ("keywords", Json::Arr(self.keywords.iter().map(|k| Json::str(k)).collect())),
            ("rounds", Json::Num(self.rounds as f64)),
        ])
    }

    pub fn from_json(v: &Json) -> Option<Topic> {
        let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let (id, sl) = (s("id"), s("slug"));
        if !is_topic_id(&id) || sl.is_empty() || sl.contains('/') || sl.contains("..") {
            return None;
        }
        let words: Vec<String> = v.get("keywords").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|k| k.as_str().map(|x| x.to_string())).collect();
        Some(Topic {
            id,
            name: s("name"),
            slug: sl,
            created: v.get("created").and_then(Json::as_f64).unwrap_or(0.0) as u64,
            keywords: crate::learn::clean_keywords(&words),
            rounds: v.get("rounds").and_then(Json::as_f64).unwrap_or(0.0) as u64,
        })
    }
}

pub fn is_topic_id(id: &str) -> bool {
    id.strip_prefix(['T', 't']).map(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).unwrap_or(false)
}

pub fn load(dir: &Path) -> Vec<Topic> {
    let v = match fs::read_to_string(dir.join("topics.json")).ok().and_then(|t| json::parse(&t).ok()) {
        Some(v) => v,
        None => return vec![],
    };
    v.get("topics").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Topic::from_json).collect()
}

pub fn save(dir: &Path, topics: &[Topic]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let v = Json::obj(vec![("topics", Json::Arr(topics.iter().map(Topic::to_json).collect()))]);
    crate::project::write_atomic(&dir.join("topics.json"), &v.dump())
}

pub fn folder(dir: &Path, t: &Topic) -> PathBuf {
    dir.join(&t.slug)
}

pub fn find<'a>(topics: &'a [Topic], id: &str) -> Option<&'a Topic> {
    topics.iter().find(|t| t.id.eq_ignore_ascii_case(id))
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

// the same topic: the same words, whatever the case and the signs between them
pub fn find_named<'a>(topics: &'a [Topic], name: &str) -> Option<&'a Topic> {
    let n = norm(name);
    topics.iter().find(|t| !n.is_empty() && norm(&t.name) == n)
}

// a new entry: the next id, a folder name from the words that no other topic has
pub fn new_topic(topics: &[Topic], name: &str) -> Topic {
    let n = topics.iter().filter_map(|t| t.id[1..].parse::<u64>().ok()).max().unwrap_or(0);
    let base = slug(name);
    let mut sl = base.clone();
    let mut k = 2;
    while topics.iter().any(|t| t.slug == sl) {
        sl = format!("{}-{}", base, k);
        k += 1;
    }
    let words: Vec<String> = name.split_whitespace().filter(|w| w.chars().count() > 2).map(|w| w.to_string()).collect();
    Topic { id: format!("T{}", n + 1), name: name.trim().to_string(), slug: sl, created: now_secs(), keywords: crate::learn::clean_keywords(&words), rounds: 0 }
}

// the topic whose keywords are in the message (whole words), the most keywords first
pub fn pick<'a>(topics: &'a [Topic], message: &str) -> Option<(&'a Topic, Vec<String>)> {
    let m = message.to_lowercase();
    topics
        .iter()
        .map(|t| (t, t.keywords.iter().filter(|k| crate::learn::has_word(&m, k)).cloned().collect::<Vec<_>>()))
        .filter(|(_, k)| !k.is_empty())
        .max_by(|a, b| a.1.len().cmp(&b.1.len()).then(b.0.created.cmp(&a.0.created)))
}

// ---------- claims ----------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    Verified,
    Sourced,
    Single,
    Contradicted,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Verified => "verified",
            Status::Sourced => "sourced",
            Status::Single => "single",
            Status::Contradicted => "contradicted",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Src {
    pub url: String,
    pub quote: String,
    pub place: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Test {
    pub dir: String, // code/03
    pub pass: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub id: String, // C1, C2...
    pub sub: String,
    pub text: String,
    pub sources: Vec<Src>,
    pub contradicted: bool,
    pub code: bool, // a program could check it
    pub test: Option<Test>,
    pub round: u64,
}

// the site of a link, without www.
pub fn host(url: &str) -> String {
    let u = url.split("://").nth(1).unwrap_or(url);
    let h = u.split(['/', '?', '#']).next().unwrap_or("").to_lowercase();
    h.strip_prefix("www.").unwrap_or(&h).to_string()
}

impl Claim {
    pub fn status(&self) -> Status {
        if self.contradicted || self.test.as_ref().map(|t| !t.pass).unwrap_or(false) {
            return Status::Contradicted;
        }
        if self.test.as_ref().map(|t| t.pass).unwrap_or(false) {
            return Status::Verified;
        }
        let mut hosts: Vec<String> = self.sources.iter().map(|s| host(&s.url)).filter(|h| !h.is_empty()).collect();
        hosts.sort();
        hosts.dedup();
        match (hosts.len(), self.sources.len()) {
            (h, _) if h >= 2 => Status::Verified,
            (_, n) if n >= 2 => Status::Sourced,
            _ => Status::Single,
        }
    }

    pub fn to_json(&self) -> Json {
        let srcs = self.sources.iter().map(|s| Json::obj(vec![("url", Json::str(&s.url)), ("quote", Json::str(&s.quote)), ("place", Json::str(&s.place))])).collect();
        let test = match &self.test {
            Some(t) => Json::obj(vec![("dir", Json::str(&t.dir)), ("pass", Json::Bool(t.pass))]),
            None => Json::Null,
        };
        Json::obj(vec![
            ("id", Json::str(&self.id)),
            ("sub", Json::str(&self.sub)),
            ("text", Json::str(&self.text)),
            ("status", Json::str(self.status().name())),
            ("sources", Json::Arr(srcs)),
            ("contradicted", Json::Bool(self.contradicted)),
            ("code", Json::Bool(self.code)),
            ("test", test),
            ("round", Json::Num(self.round as f64)),
        ])
    }

    pub fn from_json(v: &Json) -> Option<Claim> {
        let s = |o: &Json, k: &str| o.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let text = s(v, "text");
        if text.is_empty() {
            return None;
        }
        Some(Claim {
            id: s(v, "id"),
            sub: s(v, "sub"),
            text,
            sources: v.get("sources").and_then(Json::as_arr).unwrap_or(&[]).iter().map(|x| Src { url: s(x, "url"), quote: s(x, "quote"), place: s(x, "place") }).collect(),
            contradicted: v.get("contradicted") == Some(&Json::Bool(true)),
            code: v.get("code") == Some(&Json::Bool(true)),
            test: v.get("test").filter(|t| !t.is_null()).map(|t| Test { dir: s(t, "dir"), pass: t.get("pass") == Some(&Json::Bool(true)) }),
            round: v.get("round").and_then(Json::as_f64).unwrap_or(0.0) as u64,
        })
    }
}

// New claims join the list; one with the same words as a known claim adds its sources to it instead.
// Returns how many were new.
pub fn add_claims(all: &mut Vec<Claim>, new: Vec<Claim>) -> usize {
    let mut n = all.iter().filter_map(|c| c.id.strip_prefix('C')?.parse::<u64>().ok()).max().unwrap_or(0);
    let mut added = 0;
    for mut c in new {
        if let Some(old) = all.iter_mut().find(|o| norm(&o.text) == norm(&c.text)) {
            for s in c.sources {
                if !old.sources.iter().any(|o| o.url == s.url && o.quote == s.quote) {
                    old.sources.push(s);
                }
            }
            old.contradicted |= c.contradicted;
            continue;
        }
        n += 1;
        c.id = format!("C{}", n);
        all.push(c);
        added += 1;
    }
    added
}

pub fn counts(claims: &[Claim]) -> [usize; 4] {
    let mut c = [0; 4];
    for x in claims {
        c[match x.status() {
            Status::Verified => 0,
            Status::Sourced => 1,
            Status::Single => 2,
            Status::Contradicted => 3,
        }] += 1;
    }
    c
}

fn subs_in_order(claims: &[Claim]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for c in claims {
        if !v.contains(&c.sub) {
            v.push(c.sub.clone());
        }
    }
    v
}

// every claim, with its quotes, sources and test
pub fn knowledge_md(t: &Topic, claims: &[Claim]) -> String {
    let c = counts(claims);
    let mut s = format!("# {} ({})\n\n{} claims: {} verified, {} sourced, {} single, {} contradicted. Rounds: {}.\n", t.name, t.id, claims.len(), c[0], c[1], c[2], c[3], t.rounds);
    for sub in subs_in_order(claims) {
        s.push_str(&format!("\n## {}\n", sub));
        for x in claims.iter().filter(|x| x.sub == sub) {
            s.push_str(&format!("\n- {} [{}] {}\n", x.id, x.status().name(), x.text));
            for src in &x.sources {
                s.push_str(&format!("  > {}\n  — {}{}\n", src.quote, src.url, if src.place.is_empty() { String::new() } else { format!(" · {}", src.place) }));
            }
            if let Some(tt) = &x.test {
                s.push_str(&format!("  test: {} {}\n", tt.dir, if tt.pass { "passed" } else { "failed" }));
            }
        }
    }
    s
}

// the short guide: verified and sourced claims by subtopic, each line marked
pub fn guide_md(t: &Topic, claims: &[Claim]) -> String {
    let mut s = format!("# {}: guide\n\nOnly verified and sourced claims; knowledge.md has all of them with their quotes.\n", t.name);
    for sub in subs_in_order(claims) {
        let lines: Vec<String> = claims.iter().filter(|x| x.sub == sub && matches!(x.status(), Status::Verified | Status::Sourced)).map(|x| format!("- [{}] {}", x.status().name(), x.text)).collect();
        if !lines.is_empty() {
            s.push_str(&format!("\n## {}\n{}\n", sub, lines.join("\n")));
        }
    }
    s
}

// What goes before a matching message: the verified lines of guide.md, under their headings, at most
// `max` characters. Empty: nothing verified yet.
pub fn summary(guide: &str, max: usize) -> String {
    let mut out = String::new();
    let mut head: Option<&str> = None;
    for line in guide.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            head = Some(h);
            continue;
        }
        if let Some(rest) = line.strip_prefix("- [verified] ") {
            let mut add = String::new();
            if let Some(h) = head.take() {
                add.push_str(&format!("{}:\n", h));
            }
            add.push_str(&format!("- {}\n", rest));
            if out.chars().count() + add.chars().count() > max {
                break;
            }
            out.push_str(&add);
        }
    }
    out
}

// ---------- programs ----------

// a file of a test program: a relative path inside its folder
pub fn safe_path(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && !p.starts_with('~') && !p.contains('\\') && p.split('/').all(|c| !c.is_empty() && c != ".." && c != ".") && p.len() <= 120
}

// A program's command runs from its folder: nothing that leaves it or changes the machine.
pub fn safe_command(cmd: &str) -> Result<(), String> {
    let c = cmd.trim();
    if c.is_empty() || c.len() > 300 || c.contains('\n') {
        return Err("the command is empty, long or has more than one line".into());
    }
    if c.contains("..") || c.contains('~') || c.contains('$') || c.contains('`') {
        return Err("the command reaches outside its folder".into());
    }
    if c.split(|ch: char| ch.is_whitespace() || ";&|<>()".contains(ch)).any(|w| w.starts_with('/')) {
        return Err("the command names an absolute path".into());
    }
    let risky = ["sudo", "rm ", "curl", "wget", "install", "publish", "push", "ssh", "scp", "chmod", "chown", "mkfs", "dd ", "kill", "reboot", "cd "];
    if let Some(r) = risky.iter().find(|r| c.contains(*r)) {
        return Err(format!("the command has {:?}, which test programs may not use", r.trim()));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub claims: Vec<String>,
    pub files: Vec<(String, String)>,
    pub run: String,
}

fn files_of(v: &Json) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for f in v.get("files").and_then(Json::as_arr).unwrap_or(&[]) {
        let p = f.get("path").and_then(Json::as_str).unwrap_or("").trim().to_string();
        let c = f.get("content").and_then(Json::as_str).unwrap_or("").to_string();
        if !safe_path(&p) {
            return Err(format!("not a path inside the program's folder: {:?}", p.chars().take(60).collect::<String>()));
        }
        if c.len() > MAX_FILE_BYTES {
            return Err(format!("{} is too big", p));
        }
        out.push((p, c));
    }
    if out.is_empty() || out.len() > MAX_FILES {
        return Err("a program needs 1 to 10 files".into());
    }
    Ok(out)
}

pub fn parse_programs(v: &Json) -> Vec<Result<Program, String>> {
    v.get("programs")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .take(PROGRAMS_PER_ROUND)
        .map(|p| {
            let run = p.get("run").and_then(Json::as_str).unwrap_or("").trim().to_string();
            safe_command(&run)?;
            let claims = p.get("claims").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|c| c.as_str().map(|s| s.trim().to_string())).collect();
            Ok(Program { claims, files: files_of(p)?, run })
        })
        .collect()
}

pub fn parse_fix(v: &Json, claims: &[String]) -> Result<Program, String> {
    let run = v.get("run").and_then(Json::as_str).unwrap_or("").trim().to_string();
    safe_command(&run)?;
    Ok(Program { claims: claims.to_vec(), files: files_of(v)?, run })
}

// writes the program's files under its folder (and nothing else)
pub fn write_program(dir: &Path, p: &Program) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for (path, content) in &p.files {
        let f = dir.join(path);
        if let Some(parent) = f.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(f, content)?;
    }
    Ok(())
}

// owner/name of a repository link on the code hosts research reads
pub fn repo_of(url: &str) -> Option<String> {
    let h = host(url);
    if !matches!(h.as_str(), "github.com" | "gitlab.com" | "codeberg.org") {
        return None;
    }
    let path = url.split("://").nth(1).unwrap_or(url).split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').skip(1).filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let name = parts[1].trim_end_matches(".git");
    Some(format!("https://{}/{}/{}", h, parts[0], name))
}

// ---------- the run ----------

// what a research run found: its notes
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub url: String,
    pub quote: String,
    pub note: String,
    pub place: String,
}

pub fn found_from(v: &Json) -> Option<Found> {
    let s = |k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let quote = s("quote");
    if quote.is_empty() {
        return None;
    }
    Some(Found { url: s("url"), quote, note: s("note"), place: s("place") })
}

// the outside world: research runs, the user, commands and the quiz; tests put fakes here
pub trait Io {
    fn say(&mut self, line: &str);
    fn research(&mut self, question: &str, into: &Path) -> Result<Vec<Found>, String>;
    fn approve(&mut self, question: &str) -> bool; // /command ask: before each program run
    fn run(&mut self, cmd: &str, dir: &Path) -> Result<(Option<i32>, String), String>; // RUN_LIMIT
    fn quiz(&mut self, probes: &[Probe]) -> (Vec<Tried>, bool);
    fn keep_going(&mut self) -> bool; // after DRY_ROUNDS rounds with nothing new
}

#[derive(Debug, Clone, PartialEq, Default)]
struct State {
    rounds: u64,
    dry: u64,
    compared: bool,
    programs: u64,
}

impl State {
    fn load(dir: &Path) -> State {
        let v = match fs::read_to_string(dir.join("state.json")).ok().and_then(|t| json::parse(&t).ok()) {
            Some(v) => v,
            None => return State::default(),
        };
        let n = |k: &str| v.get(k).and_then(Json::as_f64).unwrap_or(0.0) as u64;
        State { rounds: n("rounds"), dry: n("dry"), compared: v.get("compared") == Some(&Json::Bool(true)), programs: n("programs") }
    }
    fn save(&self, dir: &Path) {
        let v = Json::obj(vec![
            ("rounds", Json::Num(self.rounds as f64)),
            ("dry", Json::Num(self.dry as f64)),
            ("compared", Json::Bool(self.compared)),
            ("programs", Json::Num(self.programs as f64)),
        ]);
        let _ = crate::project::write_atomic(&dir.join("state.json"), &v.dump());
    }
}

pub struct Learner<'a> {
    pub dir: PathBuf, // the topic's folder
    pub topic: Topic,
    pub brain: &'a mut dyn Brain,
    pub io: &'a mut dyn Io,
    pub command: CommandMode,
    pub notes: String, // project::notes_block, added to every step's system message
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone)]
pub struct Done {
    pub topic: Topic,
    pub rounds: u64, // this run
    pub new_claims: usize,
    pub counts: [usize; 4],
    pub tests: (usize, usize), // run, passed
    pub quiz: Vec<Tried>,
    pub stopped: bool,
    pub reason: String,
}

fn stop_err(e: &str) -> bool {
    e == CANCELLED || e == "stopped"
}

fn append(dir: &Path, name: &str, v: &Json) {
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(dir.join(name)) {
        let _ = writeln!(f, "{}", v.dump());
    }
}

fn schema(s: &str) -> Json {
    json::parse(s).expect("schema in code")
}

impl<'a> Learner<'a> {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn system(&self) -> String {
        if self.notes.trim().is_empty() {
            SYSTEM.trim().to_string()
        } else {
            format!("{}\n\n{}", SYSTEM.trim(), self.notes.trim())
        }
    }

    fn ask(&mut self, name: &str, user: &str, schema: &Json) -> Result<Reply, String> {
        let sys = self.system();
        self.brain.ask(name, &sys, &format!("TOPIC: {}\n\n{}", self.topic.name, user), schema, &self.cancel)
    }

    fn claims_file(&self) -> PathBuf {
        self.dir.join("claims.jsonl")
    }

    pub fn load_claims(dir: &Path) -> Vec<Claim> {
        fs::read_to_string(dir.join("claims.jsonl")).unwrap_or_default().lines().filter_map(|l| json::parse(l).ok()).filter_map(|v| Claim::from_json(&v)).collect()
    }

    fn write_all(&self, claims: &[Claim]) {
        let lines: String = claims.iter().map(|c| c.to_json().dump() + "\n").collect();
        let _ = crate::project::write_atomic(&self.claims_file(), &lines);
        let _ = crate::project::write_atomic(&self.dir.join("knowledge.md"), &knowledge_md(&self.topic, claims));
        let _ = crate::project::write_atomic(&self.dir.join("guide.md"), &guide_md(&self.topic, claims));
    }

    fn known(claims: &[Claim]) -> String {
        if claims.is_empty() {
            return "nothing yet\n".into();
        }
        let mut s = String::new();
        for sub in subs_in_order(claims) {
            let c = counts(&claims.iter().filter(|x| x.sub == sub).cloned().collect::<Vec<_>>());
            s.push_str(&format!("- {}: {} verified, {} sourced, {} single, {} contradicted\n", sub, c[0], c[1], c[2], c[3]));
        }
        s
    }

    pub fn run(&mut self) -> Done {
        fs::create_dir_all(&self.dir).ok();
        let mut st = State::load(&self.dir);
        let mut claims = Self::load_claims(&self.dir);
        let mut done = Done { topic: self.topic.clone(), rounds: 0, new_claims: 0, counts: [0; 4], tests: (0, 0), quiz: vec![], stopped: false, reason: String::new() };
        if st.rounds > 0 {
            self.io.say(&format!("going on from round {}: {} claims", st.rounds, claims.len()));
        }
        // going on is the user's choice: dry rounds count again from here
        st.dry = 0;
        let reason = loop {
            if self.stopped() {
                break "stopped (Ctrl+C)".to_string();
            }
            match self.round(&mut st, &mut claims, &mut done) {
                Ok(Some(r)) => break r,
                Ok(None) => {}
                Err(e) if stop_err(&e) => break "stopped (Ctrl+C)".to_string(),
                Err(e) => break e,
            }
            if st.dry >= DRY_ROUNDS {
                if !self.io.keep_going() {
                    break format!("{} rounds in a row found nothing new", st.dry);
                }
                st.dry = 0;
                st.save(&self.dir);
            }
        };
        done.stopped = self.stopped();
        done.reason = reason;
        done.counts = counts(&claims);
        self.topic.rounds = st.rounds;
        done.topic = self.topic.clone();
        self.write_all(&claims);
        done
    }

    // one round; Some(reason) ends the run
    fn round(&mut self, st: &mut State, claims: &mut Vec<Claim>, done: &mut Done) -> Result<Option<String>, String> {
        let round = st.rounds + 1;
        self.io.say(&format!("round {}: planning", round));
        let v = self.ask(
            "topic plan",
            &format!("KNOWN:\n{}\n{}", Self::known(claims), PLAN.trim()),
            &schema(r#"{"type":"object","properties":{"subtopics":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"known":{"type":"number"},"question":{"type":"string"}},"required":["name","question"]}},"keywords":{"type":"array","items":{"type":"string"}}},"required":["subtopics"]}"#),
        )?
        .value;
        let mut subs: Vec<(String, f64, String)> = v
            .get("subtopics")
            .and_then(Json::as_arr)
            .unwrap_or(&[])
            .iter()
            .filter_map(|s| {
                let name = s.get("name").and_then(Json::as_str)?.trim().to_string();
                let q = s.get("question").and_then(Json::as_str)?.trim().to_string();
                if name.is_empty() || q.is_empty() {
                    return None;
                }
                Some((name.chars().take(80).collect(), s.get("known").and_then(Json::as_f64).unwrap_or(5.0), q.chars().take(300).collect()))
            })
            .collect();
        // least known first; ties keep the model's order
        subs.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        subs.truncate(SUBS_PER_ROUND);
        let words: Vec<String> = v.get("keywords").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|k| k.as_str().map(|s| s.to_string())).collect();
        if !words.is_empty() {
            let mut all = words;
            all.extend(self.topic.keywords.clone());
            self.topic.keywords = crate::learn::clean_keywords(&all);
        }
        if subs.is_empty() {
            return Ok(Some("the model found nothing left to learn".into()));
        }
        let before = claims.len();
        let mut new_ids: Vec<String> = Vec::new();
        let mut repos: Vec<String> = claims.iter().flat_map(|c| c.sources.iter().filter_map(|s| repo_of(&s.url))).collect();
        for (i, (name, _, q)) in subs.iter().enumerate() {
            if self.stopped() {
                return Err(CANCELLED.into());
            }
            self.io.say(&format!("round {}: researching {} ({}/{})", round, name, i + 1, subs.len()));
            let found = match self.io.research(&format!("{}: {}", self.topic.name, q), &self.dir.join("research")) {
                Ok(f) => f,
                Err(e) if stop_err(&e) => return Err(e),
                Err(e) => {
                    self.io.say(&format!("research on {} failed: {}", name, e));
                    continue;
                }
            };
            repos.extend(found.iter().filter_map(|f| repo_of(&f.url)));
            if found.is_empty() {
                continue;
            }
            let found: Vec<Found> = found.into_iter().take(40).collect();
            let list: String = found.iter().enumerate().map(|(k, f)| format!("[{}] {}\n    \"{}\" — {}\n", k + 1, f.note, f.quote.chars().take(400).collect::<String>(), f.url)).collect();
            self.io.say(&format!("round {}: claims about {}", round, name));
            let v = self.ask(
                "topic claims",
                &format!("SUBTOPIC: {}\n\nNOTES:\n{}\n{}", name, list, CLAIMS.trim()),
                &schema(r#"{"type":"object","properties":{"claims":{"type":"array","items":{"type":"object","properties":{"text":{"type":"string"},"notes":{"type":"array","items":{"type":"number"}},"contradicted":{"type":"boolean"},"code":{"type":"boolean"}},"required":["text","notes"]}}},"required":["claims"]}"#),
            )?
            .value;
            let mut new = Vec::new();
            for c in v.get("claims").and_then(Json::as_arr).unwrap_or(&[]) {
                let text: String = c.get("text").and_then(Json::as_str).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_CLAIM).collect();
                // a claim stands on the notes it names; one that names none of them is dropped
                let sources: Vec<Src> = c
                    .get("notes")
                    .and_then(Json::as_arr)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|n| n.as_f64())
                    .filter(|n| *n >= 1.0)
                    .filter_map(|n| found.get(n as usize - 1))
                    .map(|f| Src { url: f.url.clone(), quote: f.quote.clone(), place: f.place.clone() })
                    .collect();
                if text.is_empty() || sources.is_empty() {
                    continue;
                }
                new.push(Claim { id: String::new(), sub: name.clone(), text, sources, contradicted: c.get("contradicted") == Some(&Json::Bool(true)), code: c.get("code") == Some(&Json::Bool(true)), test: None, round });
            }
            let at = claims.len();
            add_claims(claims, new);
            new_ids.extend(claims[at..].iter().map(|c| c.id.clone()));
            self.write_all(claims);
        }
        let added = claims.len() - before;
        done.new_claims += added;
        self.programs(st, claims, done)?;
        self.compare(st, claims, &repos)?;
        self.quiz(round, claims, &new_ids, done)?;
        st.rounds = round;
        st.dry = if added == 0 { st.dry + 1 } else { 0 };
        self.topic.rounds = round;
        done.rounds += 1;
        self.write_all(claims);
        st.save(&self.dir);
        self.io.say(&format!("round {}: {} new claims ({} in all)", round, added, claims.len()));
        Ok(None)
    }

    fn programs(&mut self, st: &mut State, claims: &mut [Claim], done: &mut Done) -> Result<(), String> {
        let todo: Vec<&Claim> = claims.iter().filter(|c| c.code && c.test.is_none() && c.status() != Status::Contradicted).take(6).collect();
        if todo.is_empty() {
            return Ok(());
        }
        if self.command == CommandMode::Off {
            self.io.say(&format!("{} claims could be checked by a program; running commands is off (/command on lets it)", todo.len()));
            return Ok(());
        }
        let list: String = todo.iter().map(|c| format!("{}: {}\n", c.id, c.text)).collect();
        let ids: Vec<String> = todo.iter().map(|c| c.id.clone()).collect();
        let v = self.ask(
            "topic code",
            &format!("CLAIMS:\n{}\n{}", list, CODE.trim()),
            &schema(r#"{"type":"object","properties":{"programs":{"type":"array","items":{"type":"object","properties":{"claims":{"type":"array","items":{"type":"string"}},"files":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}},"run":{"type":"string"},"expect":{"type":"string"}},"required":["claims","files","run"]}}},"required":["programs"]}"#),
        )?
        .value;
        for p in parse_programs(&v) {
            if self.stopped() {
                return Err(CANCELLED.into());
            }
            let mut p = match p {
                Ok(p) => p,
                Err(e) => {
                    self.io.say(&format!("a test program was left out: {}", e));
                    continue;
                }
            };
            p.claims.retain(|c| ids.contains(c));
            if p.claims.is_empty() {
                continue;
            }
            st.programs += 1;
            let rel = format!("code/{:02}", st.programs);
            let dir = self.dir.join(&rel);
            let mut pass = None;
            for attempt in 0..=FIXES {
                if write_program(&dir, &p).is_err() {
                    break;
                }
                if self.command == CommandMode::Ask && !self.io.approve(&format!("run `{}` in {}?", p.run, rel)) {
                    self.io.say(&format!("{} not run", rel));
                    break;
                }
                self.io.say(&format!("running {} ({})", rel, p.run));
                let (code, output) = match self.io.run(&p.run, &dir) {
                    Ok(r) => r,
                    Err(e) if stop_err(&e) => return Err(e),
                    Err(e) => (None, e),
                };
                let _ = fs::write(dir.join("output.txt"), &output);
                if code == Some(0) {
                    pass = Some(true);
                    break;
                }
                pass = Some(false);
                if attempt == FIXES {
                    break;
                }
                self.io.say(&format!("{} failed (exit {}); fix {}/{}", rel, code.map(|c| c.to_string()).unwrap_or("?".into()), attempt + 1, FIXES));
                let files: String = p.files.iter().map(|(f, c)| format!("FILE {}:\n{}\n", f, c)).collect();
                let tail: String = output.chars().rev().take(3000).collect::<Vec<_>>().into_iter().rev().collect();
                let v = self.ask(
                    "topic fix",
                    &format!("CLAIMS: {}\nRUN: {}\n{}\nOUTPUT:\n{}\n\n{}", p.claims.join(", "), p.run, files, tail, FIX.trim()),
                    &schema(r#"{"type":"object","properties":{"files":{"type":"array","items":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}},"run":{"type":"string"}},"required":["files","run"]}"#),
                )?
                .value;
                match parse_fix(&v, &p.claims) {
                    Ok(np) => p = np,
                    Err(e) => {
                        self.io.say(&format!("the fix was left out: {}", e));
                        break;
                    }
                }
            }
            if let Some(ok) = pass {
                done.tests.0 += 1;
                if ok {
                    done.tests.1 += 1;
                }
                self.io.say(&format!("{} {}", rel, if ok { "passed" } else { "failed" }));
                for c in claims.iter_mut().filter(|c| p.claims.contains(&c.id)) {
                    c.test = Some(Test { dir: rel.clone(), pass: ok });
                }
            }
        }
        Ok(())
    }

    fn compare(&mut self, st: &mut State, claims: &[Claim], repos: &[String]) -> Result<(), String> {
        let mut rs: Vec<String> = Vec::new();
        for r in repos {
            if !rs.contains(r) {
                rs.push(r.clone());
            }
        }
        if st.compared || rs.len() < 2 {
            return Ok(());
        }
        rs.truncate(3);
        self.io.say(&format!("comparing {} repositories", rs.len()));
        let notes: String = claims
            .iter()
            .flat_map(|c| c.sources.iter().filter(|s| repo_of(&s.url).map(|r| rs.contains(&r)).unwrap_or(false)).map(move |s| format!("- {} (\"{}\" — {})\n", c.text, s.quote.chars().take(200).collect::<String>(), s.url)))
            .take(40)
            .collect();
        let v = self.ask(
            "topic compare",
            &format!("REPOSITORIES:\n{}\n\nNOTES:\n{}\n{}", rs.join("\n"), notes, COMPARE.trim()),
            &schema(r#"{"type":"object","properties":{"markdown":{"type":"string"}},"required":["markdown"]}"#),
        )?
        .value;
        let md = v.get("markdown").and_then(Json::as_str).unwrap_or("").trim().to_string();
        if !md.is_empty() {
            let text = format!("# {}: repositories\n\n{}\n\n{}\n", self.topic.name, rs.iter().map(|r| format!("- {}", r)).collect::<Vec<_>>().join("\n"), md);
            let _ = crate::project::write_atomic(&self.dir.join("compare.md"), &text);
            st.compared = true;
        }
        Ok(())
    }

    // questions about this round's verified and sourced claims, asked without them
    fn quiz(&mut self, round: u64, claims: &[Claim], new_ids: &[String], done: &mut Done) -> Result<(), String> {
        let good: Vec<&Claim> = claims.iter().filter(|c| new_ids.contains(&c.id) && matches!(c.status(), Status::Verified | Status::Sourced)).collect();
        if good.is_empty() || self.stopped() {
            return Ok(());
        }
        let list: String = good.iter().map(|c| format!("- {}\n", c.text)).collect();
        self.io.say(&format!("round {}: quiz", round));
        let v = self.ask("topic quiz", &format!("CLAIMS:\n{}\n{}", list, QUIZ.trim()), &probe::schema())?.value;
        let mut probes = probe::parse(&v);
        probes.truncate(QUIZ_MAX);
        if probes.is_empty() {
            return Ok(());
        }
        let (tried, stopped) = self.io.quiz(&probes);
        for t in &tried {
            let verdict = match &t.verdict {
                Verdict::Pass(w) => ("pass", w.clone()),
                Verdict::Fail(w) => ("fail", w.clone()),
                Verdict::Failed(e) => ("error", e.clone()),
            };
            append(
                &self.dir,
                "quiz.jsonl",
                &Json::obj(vec![("round", Json::Num(round as f64)), ("q", Json::str(&t.probe.q)), ("fact", Json::str(&t.probe.fact)), ("answer", Json::str(&t.asked.answer)), ("verdict", Json::str(verdict.0)), ("why", Json::str(&verdict.1))]),
            );
            if let Some(l) = &t.lesson {
                let (note, keywords, ok, err) = match l {
                    Ok(d) => (d.note.clone(), d.keywords.join(", "), d.record_ok() || d.text_ok(), String::new()),
                    Err(e) => (String::new(), String::new(), false, e.clone()),
                };
                append(
                    &self.dir,
                    "drafts.jsonl",
                    &Json::obj(vec![("round", Json::Num(round as f64)), ("q", Json::str(&t.probe.q)), ("fact", Json::str(&t.probe.fact)), ("note", Json::str(&note)), ("keywords", Json::str(&keywords)), ("passed", Json::Bool(ok)), ("error", Json::str(&err))]),
                );
            }
        }
        done.quiz.extend(tried);
        if stopped {
            return Err(CANCELLED.into());
        }
        Ok(())
    }
}

// the summary after a run, before the lesson review
pub fn done_lines(d: &Done, folder: &Path) -> Vec<String> {
    let c = d.counts;
    let right = d.quiz.iter().filter(|t| matches!(t.verdict, Verdict::Pass(_))).count();
    let wrong = d.quiz.iter().filter(|t| matches!(t.verdict, Verdict::Fail(_))).count();
    vec![
        format!("Topic {} · {}", d.topic.id, d.topic.name),
        format!("  {} · {} round{} this time, {} in all", d.reason, d.rounds, if d.rounds == 1 { "" } else { "s" }, d.topic.rounds),
        format!("  claims: {} new · {} verified, {} sourced, {} single, {} contradicted", d.new_claims, c[0], c[1], c[2], c[3]),
        format!("  test programs: {} run, {} passed · quiz: {} right, {} wrong", d.tests.0, d.tests.1, right, wrong),
        {
            let files: Vec<&str> = ["guide.md", "knowledge.md", "compare.md", "quiz.jsonl", "drafts.jsonl"].into_iter().filter(|f| folder.join(f).exists()).collect();
            format!("  folder: {}{}", folder.display(), if files.is_empty() { String::new() } else { format!(" ({})", files.join(", ")) })
        },
    ]
}
