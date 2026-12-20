// The model's part: small steps, each one request that asks for a JSON object. The request always starts
// the same way (system, question, notes) and ends with the step and its schema, so the engine's prefix
// cache can reuse the start from one step to the next.
//
// The schema is written at the end of the user message and the reply is checked here, not sent as
// response_format: PolyStrata holds back a structured reply (thinking included) until it is whole and
// valid, so nothing would stream, and it adds the schema to the end of the system message, so the system
// message would differ from step to step and the cache would stop right after it.

use crate::api;
use crate::http::Endpoint;
use super::todo::{self, NewStep, Review, Size, Todo};
use crate::json::{self, Json};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub const SYSTEM: &str = include_str!("../../include/research/system.txt");
const PLAN: &str = include_str!("../../include/research/plan.txt");
const REVIEW: &str = include_str!("../../include/research/review.txt");
const RANK: &str = include_str!("../../include/research/rank.txt");
const CHOOSE: &str = include_str!("../../include/research/choose.txt");
const EXTRACT: &str = include_str!("../../include/research/extract.txt");
const ANSWER: &str = include_str!("../../include/research/answer.txt");
const VERIFY: &str = include_str!("../../include/research/verify.txt");
const QUERIES: &str = include_str!("../../include/research/queries.txt");
const COMPACT: &str = include_str!("../../include/research/compact.txt");

#[derive(Debug, Clone)]
pub struct Reply {
    pub value: Json,
    pub prompt_tokens: Option<u64>,
    pub cached: Option<u64>, // prompt tokens the server already had from an earlier step
    pub bytes: usize, // size of what was sent, to correct the token guess
}

// the model as the run sees it; tests put a fake one here
pub trait Brain {
    fn ask(&mut self, name: &str, system: &str, user: &str, schema: &Json, cancel: &Arc<AtomicBool>) -> Result<Reply, String>;
}

// sees every piece of every model step as it streams, with the step's name: the REPL shows thinking,
// prompt reading and speeds from it
pub type Tap = Box<dyn FnMut(&str, &api::Delta) + Send>;

pub struct Engine {
    pub ep: Endpoint,
    pub model: String,
    pub effort: Option<String>,
    pub tap: Option<Tap>,
}

pub const CANCELLED: &str = "cancelled";

impl Brain for Engine {
    fn ask(&mut self, name: &str, system: &str, user: &str, schema: &Json, cancel: &Arc<AtomicBool>) -> Result<Reply, String> {
        let mut messages = vec![msg("system", system), msg("user", &with_schema(user, schema))];
        let mut last = String::new();
        // one more try when the answer is not JSON or does not fit
        for _ in 0..2 {
            let req = api::chat_request(&self.model, &messages, self.effort.as_deref());
            let bytes = req.dump().len();
            let mut text = String::new();
            let mut think = String::new();
            let mut finish = None;
            let mut prompt = None;
            let mut cached = None;
            let tap = &mut self.tap;
            let r = api::chat_stream(&self.ep, &req, cancel.clone(), |d| {
                if let Some(t) = tap.as_mut() {
                    t(name, &d);
                }
                match d {
                    api::Delta::Content(s) => text.push_str(&s),
                    api::Delta::Reasoning(s) => think.push_str(&s),
                    api::Delta::Done { stats, finish: f } => {
                        finish = f;
                        prompt = stats.prompt;
                        cached = stats.cached;
                    }
                    api::Delta::Progress { .. } | api::Delta::ToolCall { .. } | api::Delta::CallText(_) | api::Delta::ResumeId(_) | api::Delta::Resumed(_) => {}
                }
            });
            match r {
                Err(api::StreamError::Cancelled) => return Err(CANCELLED.into()),
                Err(api::StreamError::Lost(e)) => return Err(e),
                Err(api::StreamError::Failed(e)) => {
                    // a server that still checks a schema on its own may refuse a reply: one more try
                    if !e.contains("structured_output") && !e.contains("schema") {
                        return Err(e);
                    }
                    last = e;
                }
                Ok(()) => match find_json(&api::reply_text(&text, &think, finish.as_deref())) {
                    Some(v) if fits(&v, schema) => return Ok(Reply { value: v, prompt_tokens: prompt, cached, bytes }),
                    _ => last = format!("not JSON for the schema: {}", text.chars().take(200).collect::<String>()),
                },
            }
            messages.push(msg("assistant", &text));
            messages.push(msg("user", "That was not valid JSON for the schema. Answer again with only the JSON object."));
        }
        Err(format!("{} step failed: {}", name, last))
    }
}

// the user message with what the reply must look like at its end, after everything that stays the same
pub fn with_schema(user: &str, schema: &Json) -> String {
    format!("{}\n\nREPLY FORMAT:\nOnly one JSON object that fits this JSON Schema. No text, Markdown or code fence around it.\n{}\n", user.trim_end(), schema.dump())
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

// the JSON object in a reply, even when a model wraps it in a code fence or thinks out loud first
pub fn find_json(text: &str) -> Option<Json> {
    let t = match text.rfind("</think>") {
        Some(i) => &text[i + 8..],
        None => text,
    };
    if let Ok(v) = json::parse(t.trim()) {
        if matches!(v, Json::Obj(_)) {
            return Some(v);
        }
    }
    let (a, b) = (t.find('{')?, t.rfind('}')?);
    if b <= a {
        return None;
    }
    json::parse(&t[a..=b]).ok().filter(|v| matches!(v, Json::Obj(_)))
}

// only what the steps rely on: an object holding every required key
fn fits(v: &Json, schema: &Json) -> bool {
    schema.get("required").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).all(|k| v.get(k).is_some())
}

fn schema(s: &str) -> Json {
    json::parse(s).expect("schema in code")
}

fn s(v: &Json, k: &str) -> String {
    v.get(k).and_then(Json::as_str).unwrap_or("").trim().to_string()
}

fn strs(v: &Json, k: &str) -> Vec<String> {
    v.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

fn nums(v: &Json, k: &str) -> Vec<usize> {
    v.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_f64).filter(|n| *n >= 0.0).map(|n| n as usize).collect()
}

fn flag(v: &Json, k: &str) -> bool {
    matches!(v.get(k), Some(Json::Bool(true)))
}

// The shared start of every request: the question, what counts as done, the notes. It changes only
// when a note is added (at its end) or the notes are shortened, so from one step to the next the engine
// reads again only what follows the old notes. The to-do list, the step being run and what is still
// unknown change after every step, so they go after it, with the step's own text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Head {
    pub start: String,
    pub todo: String,
    pub now: String,
    pub unknown: String,
}

pub fn head(question: &str, done_when: &str, notes: &str) -> Head {
    let notes = if notes.trim().is_empty() { "(none yet)" } else { notes.trim_end() };
    let start = format!("QUESTION:\n{}\n\nDONE WHEN:\n{}\n\nNOTES:\n{}\n\n", question.trim(), if done_when.is_empty() { "(not set)" } else { done_when }, notes);
    Head { start, ..Head::default() }
}

impl Head {
    pub fn with_unknown(mut self, unknown: &str) -> Head {
        self.unknown = unknown.trim().to_string();
        self
    }

    // the list as it stands and the step now running
    pub fn with_todo(mut self, todo: &str, now: &str) -> Head {
        self.todo = todo.trim_end().to_string();
        self.now = now.trim().to_string();
        self
    }

    // the start, the to-do list, the step's instructions, then what is still unknown
    pub fn task(&self, text: &str) -> String {
        let mut s = self.start.clone();
        if !self.todo.is_empty() {
            s.push_str(&format!("TO-DO:\n{}\n", self.todo));
            if !self.now.is_empty() {
                s.push_str(&format!("STEP NOW: {}\n", self.now));
            }
            s.push('\n');
        }
        s.push_str("TASK:\n");
        s.push_str(text);
        if !self.unknown.is_empty() {
            if !s.ends_with('\n') {
                s.push('\n');
            }
            s.push_str(&format!("STILL UNKNOWN: {}\n", self.unknown));
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub q: String,
    pub source: String,
}

const QUERY_ITEM: &str = r#"{"type":"object","properties":{"q":{"type":"string"},"source":{"type":"string","enum":["web","github","arxiv","wikipedia","crates","npm"]}},"required":["q","source"]}"#;

fn queries_of(v: &Json) -> Vec<Query> {
    v.get("queries")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|q| {
            let text = s(q, "q");
            if text.is_empty() {
                return None;
            }
            let src = s(q, "source");
            Some(Query { q: text, source: if src.is_empty() { "web".into() } else { src } })
        })
        .collect()
}

fn step_schema(sub: bool) -> String {
    let more = if sub { format!(r#","sub":{{"type":"array","items":{}}}"#, step_schema(false)) } else { String::new() };
    format!(
        r#"{{"type":"object","properties":{{"do":{{"type":"string","enum":["search","read","collect","verify","compare","answer"]}},"what":{{"type":"string"}},"aim":{{"type":"string"}},"priority":{{"type":"string","enum":["high","normal","low"]}},"queries":{{"type":"array","items":{}}}{}}},"required":["do","what","priority"]}}"#,
        QUERY_ITEM, more
    )
}

fn new_step(v: &Json) -> NewStep {
    NewStep {
        kind: s(v, "do"),
        what: s(v, "what"),
        aim: s(v, "aim"),
        priority: todo::priority_of(&s(v, "priority")),
        queries: queries_of(v),
        sub: v.get("sub").and_then(Json::as_arr).unwrap_or(&[]).iter().map(new_step).collect(),
    }
}

// the model writes the to-do list: a goal, what counts as done, a size, aims and steps
pub fn plan(b: &mut dyn Brain, question: &str, cancel: &Arc<AtomicBool>) -> Result<(Todo, Reply), String> {
    let sch = schema(&format!(
        r#"{{"type":"object","properties":{{"goal":{{"type":"string"}},"done_when":{{"type":"string"}},"size":{{"type":"string","enum":["quick","normal","deep"]}},"aims":{{"type":"array","items":{{"type":"string"}}}},"steps":{{"type":"array","items":{}}}}},"required":["goal","done_when","size","aims","steps"]}}"#,
        step_schema(true)
    ));
    let r = b.ask("plan", SYSTEM, &head(question, "", "").task(PLAN), &sch, cancel)?;
    let v = &r.value;
    let steps = v.get("steps").and_then(Json::as_arr).unwrap_or(&[]).iter().map(new_step).collect();
    let t = Todo::new(&s(v, "goal"), &s(v, "done_when"), Size::named(&s(v, "size")), strs(v, "aims"), steps);
    Ok((t, r))
}

// after each step: what it found, and the list changed to fit
pub fn review(b: &mut dyn Brain, head: &Head, ran: &str, gave: &str, cancel: &Arc<AtomicBool>) -> Result<(Review, Reply), String> {
    let mut add = step_schema(false);
    add.insert_str(add.find(r#""do":"#).unwrap(), r#""under":{"type":"string"},"#);
    let sch = schema(&format!(
        r#"{{"type":"object","properties":{{"result":{{"type":"string"}},"done":{{"type":"boolean"}},"keywords":{{"type":"array","items":{{"type":"string"}}}},"add":{{"type":"array","items":{}}},"drop":{{"type":"array","items":{{"type":"string"}}}},"next":{{"type":"string"}},"answer_now":{{"type":"boolean"}},"size":{{"type":"string","enum":["","normal","deep"]}},"why":{{"type":"string"}},"notice":{{"type":"string"}}}},"required":["result","done","keywords","add","drop","next","answer_now"]}}"#,
        add
    ));
    let user = format!("{}\nSTEP THAT RAN: {}\nWHAT IT GAVE:\n{}\n", head.task(REVIEW).trim_end(), ran.trim(), gave.trim_end());
    let r = b.ask("review", SYSTEM, &user, &sch, cancel)?;
    let v = &r.value;
    // ids may come as numbers: 2 for "2"
    let id = |x: &Json| -> Option<String> {
        match x {
            Json::Str(t) => Some(t.trim().to_string()),
            Json::Num(n) => Some(format!("{}", n)),
            _ => None,
        }
    };
    let rv = Review {
        result: s(v, "result"),
        done: flag(v, "done"),
        keywords: strs(v, "keywords"),
        add: v.get("add").and_then(Json::as_arr).unwrap_or(&[]).iter().map(|x| (x.get("under").and_then(id).unwrap_or_default(), new_step(x))).collect(),
        drop: v.get("drop").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(id).collect(),
        next: v.get("next").and_then(id).unwrap_or_default(),
        answer_now: flag(v, "answer_now"),
        size: Size::named(&s(v, "size")),
        why: s(v, "why"),
        notice: s(v, "notice"),
    };
    Ok((rv, r))
}

pub struct Candidate<'a> {
    pub url: &'a str,
    pub title: &'a str,
    pub snippet: &'a str,
}

// a score from 0 to 10 for each candidate, in their order; missing ones get 0
pub fn rank(b: &mut dyn Brain, head: &Head, cands: &[Candidate], cancel: &Arc<AtomicBool>) -> Result<(Vec<u8>, Reply), String> {
    let sch = schema(r#"{"type":"object","properties":{"scores":{"type":"array","items":{"type":"object","properties":{"n":{"type":"integer"},"score":{"type":"integer"}},"required":["n","score"]}}},"required":["scores"]}"#);
    let mut list = String::new();
    for (i, c) in cands.iter().enumerate() {
        list.push_str(&format!("{}. {} | {} | {}\n", i + 1, c.title.trim(), c.url, c.snippet.chars().take(240).collect::<String>().trim()));
    }
    let r = b.ask("rank", SYSTEM, &format!("{}\nCANDIDATES:\n{}", head.task(RANK), list), &sch, cancel)?;
    let mut out = vec![0u8; cands.len()];
    for it in r.value.get("scores").and_then(Json::as_arr).unwrap_or(&[]) {
        let n = it.get("n").and_then(Json::as_f64).unwrap_or(0.0) as usize;
        let sc = it.get("score").and_then(Json::as_f64).unwrap_or(0.0).clamp(0.0, 10.0) as u8;
        if n >= 1 && n <= cands.len() {
            out[n - 1] = sc;
        }
    }
    Ok((out, r))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    Read,
    Section(usize), // from 1, as shown in the map
    Grep(Vec<String>),
    Leave,
}

pub fn choose(b: &mut dyn Brain, head: &Head, title: &str, map: &str, cancel: &Arc<AtomicBool>) -> Result<(Choice, Reply), String> {
    let sch = schema(r#"{"type":"object","properties":{"action":{"type":"string","enum":["section","grep","read","leave"]},"n":{"type":"integer"},"words":{"type":"array","items":{"type":"string"}}},"required":["action"]}"#);
    let r = b.ask("choose", SYSTEM, &format!("{}\nSOURCE: {}\nMAP:\n{}", head.task(CHOOSE), title, map), &sch, cancel)?;
    let v = &r.value;
    let c = match s(v, "action").as_str() {
        "section" => match v.get("n").and_then(Json::as_f64) {
            Some(n) if n >= 1.0 => Choice::Section(n as usize),
            _ => Choice::Read,
        },
        "grep" => {
            let w = strs(v, "words");
            if w.is_empty() {
                Choice::Read
            } else {
                Choice::Grep(w)
            }
        }
        "leave" => Choice::Leave,
        _ => Choice::Read,
    };
    Ok((c, r))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub quote: String,
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extract {
    pub facts: Vec<Fact>,
    pub links: Vec<usize>, // from 1, as listed
    pub keep_reading: bool,
}

pub fn extract(b: &mut dyn Brain, head: &Head, source: &str, place: &str, piece: &str, links: &[String], cancel: &Arc<AtomicBool>) -> Result<(Extract, Reply), String> {
    let sch = schema(r#"{"type":"object","properties":{"facts":{"type":"array","items":{"type":"object","properties":{"quote":{"type":"string"},"note":{"type":"string"}},"required":["quote","note"]}},"links":{"type":"array","items":{"type":"integer"}},"keep_reading":{"type":"boolean"}},"required":["facts","links","keep_reading"]}"#);
    let mut l = String::new();
    for (i, x) in links.iter().enumerate() {
        l.push_str(&format!("{}. {}\n", i + 1, x));
    }
    if l.is_empty() {
        l.push_str("(none)\n");
    }
    let user = format!("{}\nSOURCE: {} ({})\nPIECE:\n<<<\n{}\n>>>\nLINKS IN THIS PIECE:\n{}", head.task(EXTRACT), source, place, piece, l);
    let r = b.ask("extract", SYSTEM, &user, &sch, cancel)?;
    let v = &r.value;
    let facts = v
        .get("facts")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .map(|f| Fact { quote: s(f, "quote"), note: s(f, "note") })
        .filter(|f| !f.quote.is_empty())
        .collect();
    let e = Extract { facts, links: nums(v, "links").into_iter().filter(|n| *n >= 1 && *n <= links.len()).collect(), keep_reading: flag(v, "keep_reading") };
    Ok((e, r))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub found: bool,
    pub answer: String,
    pub cites: Vec<usize>,
    pub missing: String,
}

pub fn answer(b: &mut dyn Brain, head: &Head, cancel: &Arc<AtomicBool>) -> Result<(Draft, Reply), String> {
    let sch = schema(r#"{"type":"object","properties":{"found":{"type":"boolean"},"answer":{"type":"string"},"cites":{"type":"array","items":{"type":"integer"}},"missing":{"type":"string"}},"required":["found","answer","cites","missing"]}"#);
    let r = b.ask("answer", SYSTEM, &head.task(ANSWER), &sch, cancel)?;
    let v = &r.value;
    Ok((Draft { found: flag(v, "found"), answer: s(v, "answer"), cites: nums(v, "cites"), missing: s(v, "missing") }, r))
}

// a separate look with nothing but the question, the answer and the quotes it cites
pub fn verify(b: &mut dyn Brain, question: &str, answer: &str, quotes: &str, cancel: &Arc<AtomicBool>) -> Result<((bool, String), Reply), String> {
    let sch = schema(r#"{"type":"object","properties":{"supported":{"type":"boolean"},"problem":{"type":"string"}},"required":["supported","problem"]}"#);
    // the question first, as every other step starts, so at least that much is cached
    let user = format!("QUESTION:\n{}\n\nTASK:\n{}\nANSWER:\n{}\n\nQUOTES:\n{}", question.trim(), VERIFY, answer.trim(), quotes);
    let r = b.ask("verify", SYSTEM, &user, &sch, cancel)?;
    let ok = flag(&r.value, "supported");
    let p = s(&r.value, "problem");
    Ok(((ok, p), r))
}

pub fn queries(b: &mut dyn Brain, head: &Head, tried: &[String], cancel: &Arc<AtomicBool>) -> Result<(Vec<Query>, Reply), String> {
    let sch = schema(&format!(r#"{{"type":"object","properties":{{"queries":{{"type":"array","items":{}}}}},"required":["queries"]}}"#, QUERY_ITEM));
    let r = b.ask("queries", SYSTEM, &format!("{}\nTRIED:\n{}\n", head.task(QUERIES), tried.join("\n")), &sch, cancel)?;
    let q = queries_of(&r.value);
    Ok((q, r))
}

pub fn compact(b: &mut dyn Brain, head: &Head, cancel: &Arc<AtomicBool>) -> Result<(String, Reply), String> {
    let sch = schema(r#"{"type":"object","properties":{"notes":{"type":"string"}},"required":["notes"]}"#);
    let r = b.ask("compact", SYSTEM, &head.task(COMPACT), &sch, cancel)?;
    let n = s(&r.value, "notes");
    Ok((n, r))
}

// a quote counts only if it is in the source text word for word (spaces and line breaks aside)
pub fn quote_in(text: &str, quote: &str) -> bool {
    let q: Vec<&str> = quote.split_whitespace().collect();
    if q.join(" ").chars().count() < 8 || quote.contains("...") || quote.contains('…') {
        return false;
    }
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    norm(text).contains(&q.join(" "))
}

// A brain whose every step also gets the project's notes (project::notes_block) after its system
// message: research and topic learning see notes.md, not AGENTS.md.
pub struct WithNotes<B: Brain> {
    pub inner: B,
    pub notes: String,
}

impl<B: Brain> Brain for WithNotes<B> {
    fn ask(&mut self, name: &str, system: &str, user: &str, schema: &Json, cancel: &Arc<AtomicBool>) -> Result<Reply, String> {
        if self.notes.trim().is_empty() {
            return self.inner.ask(name, system, user, schema, cancel);
        }
        let sys = format!("{}\n\n{}", system.trim_end(), self.notes.trim());
        self.inner.ask(name, &sys, user, schema, cancel)
    }
}
