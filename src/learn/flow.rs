// @learn from start to the review: rewrite the correction into a note, find where the reply went wrong,
// make the note record, and check each layer. Nothing is saved here; the REPL shows the draft and saves
// only on the user's yes, and only the layers that passed.

use super::check::{self, Ctx, Layer, Regress};
use super::locate::{self, Place};
use super::rewrite::{self, Rewrite};
use super::server;
use super::{clean_keywords, record_ok, text_block, Lesson, MAX_NOTE_TOKENS};
use crate::api;
use crate::http::Endpoint;
use crate::json::Json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const THRESHOLD: f64 = 0.9;

// One reply of the chat a lesson may be about: what it answered, its thinking, and the request it answered.
// @learn offers the last few; the one the model's quote is in is the one the lesson is checked on.
#[derive(Debug, Clone)]
pub struct Target {
    pub question: String,
    pub thinking: String,
    pub answer: String,
    pub req: Json,
}

// what @learn starts from
#[derive(Debug, Clone)]
pub struct Input {
    pub ep: Endpoint,
    pub model: String,
    pub judge_effort: Option<String>, // "none" where the model takes it
    pub effort: Option<String>,       // the chat's thinking level, for the regression set
    pub req: Json,                    // the request of the reply, as sent
    pub question: String,
    pub thinking: String,
    pub answer: String,
    pub feedback: String,
    pub both: bool,                   // @learn +penalty: the record also penalizes the token
    pub jasosa: Option<String>,       // the server's model id for note records; None: no records here
    pub notes_on: bool,               // /learn notes
    pub text_on: bool,                // /learn text
    pub saved: Vec<Lesson>,           // the saved lessons: their questions join the regression set
    pub note: Option<(String, Vec<String>)>, // an edited note and its keywords: no rewrite
    pub project: Option<String>,      // the project's name when the chat is in one: the lesson may be its own
    pub scope: Option<bool>,          // the scope picked in the review (kept when the note is edited)
    pub chat: Option<Json>,           // the whole chat as its next request would be sent: the start of what @learn asks
    pub targets: Vec<Target>,         // the replies the lesson may be about, oldest first; empty: the one in question/answer
    pub target: Option<usize>,        // the one picked (kept when the note is edited); None: the quote picks it
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome<T> {
    Done(T),
    Skipped(String), // why this layer was not tried
    Failed(String),  // it was tried and broke (not the same as a judged FAIL)
}

impl<T> Outcome<T> {
    pub fn done(&self) -> Option<&T> {
        match self {
            Outcome::Done(t) => Some(t),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub note: String,
    pub keywords: Vec<String>,
    pub quote: Option<String>,
    pub place: Option<Place>,
    pub exact: bool,               // the trace had the reply's own tokens
    pub candidate: Option<String>, // the record on the server, not saved yet
    pub note_tokens: Option<u64>,
    pub record: Outcome<Layer>,
    pub text: Outcome<Layer>,
    pub regress: Outcome<Regress>,
    pub both: bool,
    pub jasosa: Option<String>,
    pub target: usize,           // which of the input's targets it is about
    pub project: Option<String>, // the project it can be kept for; None: not in a project
    pub scope_project: bool,     // kept for that project only (P1...), else for every project (L1...)
}

impl Draft {
    pub fn record_ok(&self) -> bool {
        self.record.done().map(|l| l.pass).unwrap_or(false) && self.candidate.is_some()
    }
    pub fn text_ok(&self) -> bool {
        self.text.done().map(|l| l.pass).unwrap_or(false)
    }
    // a regression answer changed (or the check did not run to the end): saving is not the default
    pub fn regress_clean(&self) -> bool {
        match &self.regress {
            Outcome::Done(r) => r.changed.is_empty(),
            Outcome::Skipped(_) => true,
            Outcome::Failed(_) => false,
        }
    }
}

fn stopped(c: &Arc<AtomicBool>) -> Result<(), String> {
    if c.load(Ordering::Relaxed) {
        Err("stopped".into())
    } else {
        Ok(())
    }
}

// the model's answer to a short request of our own (thinking off where it can be)
fn ask_text(inp: &Input, messages: Vec<Json>) -> Result<String, String> {
    let req = api::chat_request(&inp.model, &messages, inp.judge_effort.as_deref());
    let r = server::ask(&inp.ep, &req, None, inp.cancel.clone())?;
    Ok(if r.content.trim().is_empty() { r.reasoning } else { r.content })
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

// the chat the question is asked in: the chat itself, else the one request and its answer
fn chat_of(inp: &Input) -> Json {
    if let Some(c) = &inp.chat {
        return c.clone();
    }
    let mut ms: Vec<Json> = inp.req.get("messages").and_then(Json::as_arr).unwrap_or(&[]).to_vec();
    ms.push(msg("assistant", &inp.answer));
    check::with_messages(&inp.req, ms)
}

// The temporary message goes after the chat, as a message the user sent; its answer is read and nothing
// is kept. Same request as the chat's (so the server's cache holds), tools off, thinking as in the chat.
fn ask_in_chat(inp: &Input, chat: &Json, tail: Vec<Json>) -> Result<String, String> {
    let mut ms: Vec<Json> = chat.get("messages").and_then(Json::as_arr).unwrap_or(&[]).to_vec();
    ms.extend(tail);
    let req = check::words_only(&check::with_messages(chat, ms));
    let r = server::ask(&inp.ep, &req, None, inp.cancel.clone())?;
    Ok(if r.content.trim().is_empty() { r.reasoning } else { r.content })
}

fn targets_of(inp: &Input) -> Vec<Target> {
    if inp.targets.is_empty() {
        vec![Target { question: inp.question.clone(), thinking: inp.thinking.clone(), answer: inp.answer.clone(), req: inp.req.clone() }]
    } else {
        inp.targets.clone()
    }
}

pub fn run(inp: &Input, mut say: impl FnMut(&str)) -> Result<Draft, String> {
    // 1. the note, asked inside the whole chat; the reply its quote is from is the one checked
    let targets = targets_of(inp);
    let last = targets.len() - 1;
    let (rw, idx) = match &inp.note {
        Some((n, k)) => (Rewrite { note: super::clean_note(n)?, keywords: clean_keywords(k), quote: None, project: inp.scope }, inp.target.unwrap_or(last).min(last)),
        None => {
            say("writing the note");
            let chat = chat_of(inp);
            let thinks: Vec<String> = targets.iter().enumerate().filter(|(_, t)| !t.thinking.trim().is_empty()).map(|(i, t)| format!("[reply {}] {}", i + 1, rewrite::head(t.thinking.trim(), 2500))).collect();
            let thinks: Vec<String> = thinks.into_iter().rev().take(3).rev().collect();
            let rw = rewrite::run_in(inp.project.as_deref(), &inp.feedback, &thinks, |tail| ask_in_chat(inp, &chat, tail))?;
            let places: Vec<(&str, &str)> = targets.iter().map(|t| (t.thinking.as_str(), t.answer.as_str())).collect();
            let idx = rewrite::pick_target(rw.quote.as_deref(), &places);
            (rw, idx)
        }
    };
    let picked = {
        let t = &targets[idx];
        let mut i2 = inp.clone();
        i2.question = t.question.clone();
        i2.thinking = t.thinking.clone();
        i2.answer = t.answer.clone();
        i2.req = t.req.clone();
        i2
    };
    let inp = &picked;
    // the scope: what the review picked, else what the model said; general when it said nothing
    let scope_project = inp.project.is_some() && inp.scope.or(rw.project).unwrap_or(false);
    stopped(&inp.cancel)?;
    let mut d = Draft {
        note: rw.note.clone(),
        keywords: rw.keywords.clone(),
        quote: rw.quote.clone(),
        place: None,
        exact: false,
        candidate: None,
        note_tokens: None,
        record: Outcome::Skipped(String::new()),
        text: Outcome::Skipped(String::new()),
        regress: Outcome::Skipped("the record did not pass".into()),
        both: inp.both,
        jasosa: inp.jasosa.clone(),
        target: idx,
        project: inp.project.clone(),
        scope_project,
    };
    let ctx = Ctx { ep: &inp.ep, model: &inp.model, judge_effort: inp.judge_effort.as_deref(), cancel: inp.cancel.clone() };

    // 2. the note record: only on a server that takes them, for a reply that thought
    d.record = if !inp.notes_on {
        Outcome::Skipped("/learn notes is off".into())
    } else if inp.jasosa.is_none() {
        Outcome::Skipped("this server takes no note records".into())
    } else if inp.thinking.trim().is_empty() {
        Outcome::Skipped("the reply had no thinking to put a note in".into())
    } else {
        match record_layer(inp, &ctx, &mut d, &mut say) {
            Ok(o) => o,
            Err(e) if e == "stopped" => return Err(e),
            Err(e) => Outcome::Failed(e),
        }
    };
    stopped(&inp.cancel)?;

    // 3. the regression set, only for a record that passed
    d.regress = Outcome::Skipped(
        match &d.record {
            Outcome::Skipped(_) => "no note record to run it with",
            Outcome::Failed(_) => "the note record could not be checked",
            Outcome::Done(_) => "the note record did not pass",
        }
        .into(),
    );
    if d.record_ok() {
        let cand = d.candidate.clone().unwrap_or_default();
        let prompts: Vec<(String, String)> = inp.saved.iter().filter(|l| !l.prompt.trim().is_empty()).map(|l| (l.id.clone(), l.prompt.clone())).collect();
        say("checking the regression set");
        d.regress = match check::regress(&ctx, &cand, &prompts, inp.effort.as_deref(), |n, t| say(&format!("checking the regression set {}/{}", n, t))) {
            Ok(r) => Outcome::Done(r),
            Err(e) if e == "stopped" => return Err(e),
            Err(e) => Outcome::Failed(e),
        };
    }
    stopped(&inp.cancel)?;

    // 4. the text lesson, alone
    d.text = if !inp.text_on {
        Outcome::Skipped("/learn text is off".into())
    } else {
        say("checking the text lesson");
        let l = Lesson { id: "L0".into(), created: 0, note: d.note.clone(), keywords: d.keywords.clone(), prompt: String::new(), feedback: String::new(), model: String::new(), record: None, text_ok: true };
        match check::text(&ctx, &inp.req, &text_block(&[(&l, vec![])]), &inp.question, &inp.feedback) {
            Ok(l) => Outcome::Done(l),
            Err(e) if e == "stopped" => return Err(e),
            Err(e) => Outcome::Failed(e),
        }
    };
    Ok(d)
}

fn record_layer(inp: &Input, ctx: &Ctx, d: &mut Draft, say: &mut impl FnMut(&str)) -> Result<Outcome<Layer>, String> {
    if !record_ok(&d.note) {
        return Ok(Outcome::Skipped("a note record takes plain ASCII text only".into()));
    }
    say("tracing the reply");
    let tr = server::trace(&inp.ep, &inp.req, &inp.thinking, &inp.answer, inp.cancel.clone())?;
    d.exact = tr.exact;
    let place = match locate::locate(&tr, d.quote.as_deref()) {
        Some(p) => p,
        None => return Ok(Outcome::Skipped("the trace has no thinking to put a note in".into())),
    };
    d.place = Some(place.clone());
    stopped(&inp.cancel)?;
    say(&format!("making the note record at step {}", place.step));
    let mut cand = server::record(&inp.ep, &tr.id, place.step, &d.note, inp.both, THRESHOLD)?;
    // too long for the model to read in one go: asked once to be shorter
    if cand.note_tokens.map(|n| n > MAX_NOTE_TOKENS).unwrap_or(false) {
        say("the note is long; asking for a shorter one");
        let n = rewrite::parse_note(&ask_text(inp, rewrite::shorter(&d.note, cand.note_tokens.unwrap_or(0)))?)?;
        if !record_ok(&n) {
            return Ok(Outcome::Skipped("the shorter note is not plain ASCII".into()));
        }
        d.note = n;
        cand = server::record(&inp.ep, &tr.id, place.step, &d.note, inp.both, THRESHOLD)?;
        if cand.note_tokens.map(|n| n > MAX_NOTE_TOKENS).unwrap_or(false) {
            d.note_tokens = cand.note_tokens;
            return Ok(Outcome::Skipped(format!("the note is {} tokens even shortened; at most {}", cand.note_tokens.unwrap_or(0), MAX_NOTE_TOKENS)));
        }
    }
    d.note_tokens = cand.note_tokens;
    d.candidate = Some(cand.id.clone());
    stopped(&inp.cancel)?;
    say("checking the note record");
    Ok(Outcome::Done(check::record(ctx, &inp.req, &cand.id, &inp.question, &inp.feedback)?))
}

// ---- saving ----

#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub id: String,
    pub layers: &'static str,    // "note record + text", "note record" or "text"
    pub project: bool,           // kept for the project only (P1...)
    pub warning: Option<String>, // the record failed but the text lesson was saved
}

// Saves the layers of a draft that passed: the record on the server, the lesson in lessons.json.
// A project lesson (scope_project, with the project's root) goes to <project>/.hurairah/lessons as
// P1..., named on the server with the project's id so it never meets another project's P1. @learn's
// review and /init's project lessons both save here.
pub fn keep(ep: &Endpoint, d: &Draft, question: &str, feedback: &str, model: &str, root: Option<&std::path::Path>) -> Result<Kept, String> {
    let here = if d.scope_project { root } else { None };
    let (dir, pid) = match here {
        Some(r) => match crate::project::ensure(r) {
            Ok(pid) => (super::project_dir(r), Some(pid)),
            Err(e) => return Err(format!("could not make {}: {}", crate::project::dir(r).display(), e)),
        },
        None => (super::dir(), None),
    };
    let mut lessons = super::load(&dir);
    if lessons.len() >= super::MAX_LESSONS {
        return Err(format!("there are {} lessons already, the most kept; /learn remove one first", lessons.len()));
    }
    let id = super::next_id_with(&lessons, if pid.is_some() { 'P' } else { 'L' });
    let rec_id = super::record_name(pid.as_deref(), &id);
    let mut record = None;
    let mut warning = None;
    let text_ok = d.text_ok();
    if d.record_ok() {
        let (cand, jas) = (d.candidate.clone().unwrap_or_default(), d.jasosa.clone().unwrap_or_default());
        let step = d.place.as_ref().map(|p| p.step).unwrap_or(0);
        match server::save(ep, &cand, &rec_id) {
            Ok(()) => record = Some(super::Record { id: rec_id.clone(), model: jas, step, action: if d.both { "both".into() } else { "note".into() } }),
            Err(e) => {
                if !text_ok {
                    super::log(&dir, "failed", vec![("error", Json::str(&e))]);
                    return Err(format!("the server did not save the note record: {}; nothing saved", e));
                }
                warning = Some(format!("the server did not save the note record: {}", e));
            }
        }
    }
    if record.is_none() && !text_ok {
        return Err("no check passed; nothing saved".into());
    }
    lessons.push(Lesson {
        id: id.clone(),
        created: crate::research::store::now_secs(),
        note: d.note.clone(),
        keywords: d.keywords.clone(),
        prompt: question.chars().take(super::MAX_PROMPT).collect(),
        feedback: feedback.chars().take(super::MAX_FEEDBACK).collect(),
        model: model.to_string(),
        record: record.clone(),
        text_ok,
    });
    super::save(&dir, &lessons).map_err(|e| format!("could not write {}: {}", dir.join("lessons.json").display(), e))?;
    let layers = match (record.is_some(), text_ok) {
        (true, true) => "note record + text",
        (true, false) => "note record",
        _ => "text",
    };
    super::log(
        &dir,
        "saved",
        vec![("id", Json::str(&id)), ("note", Json::str(&d.note)), ("layers", Json::str(layers)), ("step", record.as_ref().map(|x| Json::Num(x.step as f64)).unwrap_or(Json::Null))],
    );
    Ok(Kept { id, layers, project: pid.is_some(), warning })
}
