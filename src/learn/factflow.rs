// A fact from start to the review (fact.rs says when it starts and why each step is there):
//   1. the fact, from the question, the answer and what the search brought back
//   2. the question with no tools: when the model already says the fact, nothing is learned
//   3. the test plan: a well-known subject of the same kind, other wordings, quiet names
//   4. captures of the prompt's rows (the question and its wordings must fire, the template and quiet names
//      must not), the fact record from them
//   5. checks: the record alone (the wordings bring the fact back, the template and quiet names stay quiet),
//      the regression set, the text layer alone
// Nothing is saved here: the REPL shows the draft and keeps only the layers that passed, on the user's yes.

use super::check::{self, Ctx, Regress};
use super::fact::{self, Extract, Plan};
use super::flow::Outcome;
use super::server::{self, Reply};
use super::{clean_note, clean_phrases, record_ok, text_block, Lesson};
use crate::api;
use crate::http::Endpoint;
use crate::json::Json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const QUIET_TOKENS: u64 = 16; // a quiet check needs only the prompt read and a step or two

#[derive(Debug, Clone)]
pub struct Input {
    pub ep: Endpoint,
    pub model: String,
    pub judge_effort: Option<String>, // short requests of our own: "none" where the model takes it
    pub effort: Option<String>,       // the chat's thinking level: captures and checks render the chat's prompt
    pub system: String,               // the chat's system message
    pub tools: Json,                  // the chat's tool definitions (offered, never called in a check)
    pub question: String,
    pub answer: String,
    pub results: String, // what the search tools brought back in the turn
    pub asked: bool,     // the question ended with @learn: learned even when the fact did not come from a search
    pub jasosa: Option<String>,
    pub notes_on: bool,
    pub text_on: bool,
    pub saved: Vec<Lesson>,
    pub again: Option<Draft>, // a draft whose fact the user edited: its subject, plan and captures are kept
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordCheck {
    pub pass: bool,
    pub recalled: Vec<(String, bool, bool)>, // each wording asked: the question, the record fired, the answer said the fact
    pub fired_quiet: Vec<String>,            // questions about other names that fired it
    pub answer: String,                      // the answer to the question itself, with the record
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub ex: Extract,
    pub plan: Option<Plan>,
    pub probe: String,                   // the answer with no tools, before learning
    pub pos: Vec<(String, u64, String)>, // capture, position, the question it is of
    pub neg: Vec<(String, u64, String)>,
    pub candidate: Option<String>,
    pub layer: Option<u64>,
    pub threshold: Option<f64>,
    pub record: Outcome<RecordCheck>,
    pub text: Outcome<check::Layer>,
    pub regress: Outcome<Regress>,
    pub jasosa: Option<String>,
}

impl Draft {
    pub fn record_ok(&self) -> bool {
        self.record.done().map(|r| r.pass).unwrap_or(false) && self.candidate.is_some()
    }
    pub fn text_ok(&self) -> bool {
        self.text.done().map(|l| l.pass).unwrap_or(false)
    }
    pub fn regress_clean(&self) -> bool {
        match &self.regress {
            Outcome::Done(r) => r.changed.is_empty(),
            Outcome::Skipped(_) => true,
            Outcome::Failed(_) => false,
        }
    }
    // saving is the default only when something passed and nothing else changed
    pub fn default_yes(&self) -> bool {
        (self.record_ok() || self.text_ok()) && self.regress_clean()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Run {
    Nothing(String), // why there is nothing to learn
    Knew(String),    // the model said the fact with no tools: its answer
    Draft(Box<Draft>),
}

fn stopped(c: &Arc<AtomicBool>) -> Result<(), String> {
    if c.load(Ordering::Relaxed) {
        Err("stopped".into())
    } else {
        Ok(())
    }
}

fn shown(r: &Reply) -> String {
    if r.content.trim().is_empty() {
        r.reasoning.trim().to_string()
    } else {
        r.content.trim().to_string()
    }
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

fn with(req: Json, k: &str, v: Json) -> Json {
    match req {
        Json::Obj(mut kv) => {
            kv.retain(|(x, _)| x != k);
            kv.push((k.to_string(), v));
            Json::Obj(kv)
        }
        other => other,
    }
}

// a short request of our own, thinking off where it can be
fn ask_short(inp: &Input, messages: Vec<Json>) -> Result<String, String> {
    let req = api::chat_request(&inp.model, &messages, inp.judge_effort.as_deref());
    let r = server::ask(&inp.ep, &req, None, inp.cancel.clone())?;
    Ok(if r.content.trim().is_empty() { r.reasoning } else { r.content })
}

// the messages of a question asked as the chat would ask it: its system message, then the question
fn chat_messages(inp: &Input, q: &str) -> Vec<Json> {
    let mut ms = Vec::new();
    if !inp.system.trim().is_empty() {
        ms.push(msg("system", &inp.system));
    }
    ms.push(msg("user", q));
    ms
}

fn tools_of(inp: &Input) -> Option<&Json> {
    if inp.tools.as_arr().map(|a| a.is_empty()).unwrap_or(true) {
        None
    } else {
        Some(&inp.tools)
    }
}

// a question with the chat's prompt, tools offered and off, thinking as in the chat
fn chat_req(inp: &Input, q: &str) -> Json {
    check::words_only(&api::chat_request_tools(&inp.model, &chat_messages(inp, q), inp.effort.as_deref(), tools_of(inp)))
}

fn says_fact(inp: &Input, fact: &str, answer: &str) -> Result<bool, String> {
    let t = ask_short(inp, fact::judge_request(fact, answer))?;
    fact::parse_judge(&t).ok_or_else(|| format!("the judge did not answer: {}", t.chars().take(80).collect::<String>()))
}

fn jasosa_field(candidate: &str) -> Json {
    Json::obj(vec![("lessons", Json::Arr(vec![])), ("candidate", Json::str(candidate)), ("notes", Json::str(check::NOTES))])
}

pub fn run(inp: &Input, mut say: impl FnMut(&str)) -> Result<Run, String> {
    let mut d = match &inp.again {
        Some(d0) => {
            // the user edited the fact: everything about the subject stays, the record is made again
            let mut d = d0.clone();
            d.ex.fact = clean_note(&d0.ex.fact)?;
            d.candidate = None;
            d.layer = None;
            d.threshold = None;
            d
        }
        None => match first_steps(inp, &mut say)? {
            Ok(d) => d,
            Err(run) => return Ok(run),
        },
    };
    stopped(&inp.cancel)?;
    let ctx = Ctx { ep: &inp.ep, model: &inp.model, judge_effort: inp.judge_effort.as_deref(), cancel: inp.cancel.clone() };

    // 4-5. the fact record and its own check
    d.record = if !inp.notes_on {
        Outcome::Skipped("/learn notes is off".into())
    } else if inp.jasosa.is_none() {
        Outcome::Skipped("this server takes no fact records".into())
    } else if inp.effort.as_deref() == Some("none") {
        Outcome::Skipped("thinking is off, and a fact record writes into the thinking".into())
    } else if !record_ok(&d.ex.fact) {
        Outcome::Skipped("a fact record takes plain ASCII text only".into())
    } else if !fact::in_question(&d.ex, &inp.question) {
        Outcome::Skipped("the question does not write the subject's name as the model gave it".into())
    } else if d.plan.is_none() {
        Outcome::Skipped("the model gave no test plan".into())
    } else {
        match record_layer(inp, &mut d, &mut say) {
            Ok(o) => o,
            Err(e) if e == "stopped" => return Err(e),
            Err(e) => Outcome::Failed(e),
        }
    };
    stopped(&inp.cancel)?;

    // the regression set, only for a record that passed
    d.regress = Outcome::Skipped("no fact record passed".into());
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

    // the text layer, alone
    d.text = if !inp.text_on {
        Outcome::Skipped("/learn text is off".into())
    } else {
        say("checking the fact as text");
        match text_layer(inp, &d) {
            Ok(l) => Outcome::Done(l),
            Err(e) if e == "stopped" => return Err(e),
            Err(e) => Outcome::Failed(e),
        }
    };
    Ok(Run::Draft(Box::new(d)))
}

// 1-3; Err(run) when it ends there
fn first_steps(inp: &Input, say: &mut impl FnMut(&str)) -> Result<Result<Draft, Run>, String> {
    say("reading the fact from the answer");
    let req = fact::extract_request(&inp.question, &inp.answer, &inp.results);
    let ex = match fact::parse_extract(&ask_short(inp, req.clone())?, &inp.question) {
        Ok(x) => x,
        Err(_) => fact::parse_extract(&ask_short(inp, req)?, &inp.question)?,
    };
    let ex = match ex {
        Some(x) => x,
        None => return Ok(Err(Run::Nothing("the answer has no single new fact about a named subject".into()))),
    };
    if !ex.from_search && !inp.asked {
        return Ok(Err(Run::Nothing("the fact did not come from the search".into())));
    }
    stopped(&inp.cancel)?;
    say("asking the question again with no tools");
    let probe_req = api::chat_request(&inp.model, &fact::probe_request(&inp.question), inp.effort.as_deref());
    let probe = shown(&server::ask(&inp.ep, &probe_req, None, inp.cancel.clone())?);
    if says_fact(inp, &ex.fact, &probe)? {
        return Ok(Err(Run::Knew(probe)));
    }
    stopped(&inp.cancel)?;
    say("planning the test");
    let preq = fact::plan_request(&inp.question, &ex);
    let plan = match fact::parse_plan(&ask_short(inp, preq.clone())?, &inp.question, &ex) {
        Ok(p) => Some(p),
        Err(_) => fact::parse_plan(&ask_short(inp, preq)?, &inp.question, &ex).ok(),
    };
    let jasosa = inp.jasosa.clone();
    Ok(Ok(Draft {
        ex,
        plan,
        probe,
        pos: vec![],
        neg: vec![],
        candidate: None,
        layer: None,
        threshold: None,
        record: Outcome::Skipped(String::new()),
        text: Outcome::Skipped(String::new()),
        regress: Outcome::Skipped(String::new()),
        jasosa,
    }))
}

// the questions to capture: (question, name in it, must fire)
pub fn capture_list(question: &str, ex: &Extract, plan: &Plan) -> Vec<(String, String, bool)> {
    let mut v = vec![(question.to_string(), ex.subject.clone(), true)];
    for w in &plan.wordings {
        v.push((w.clone(), ex.subject.clone(), true));
    }
    for a in &ex.aliases {
        v.push((fact::swap(question, &ex.subject, a), a.clone(), true));
    }
    v.push((fact::swap(question, &ex.subject, &plan.template), plan.template.clone(), false));
    for n in &plan.quiet {
        v.push((fact::swap(question, &ex.subject, n), n.clone(), false));
    }
    v
}

fn record_layer(inp: &Input, d: &mut Draft, say: &mut impl FnMut(&str)) -> Result<Outcome<RecordCheck>, String> {
    let plan = d.plan.clone().unwrap_or(Plan { template: String::new(), wordings: vec![], quiet: vec![] });
    if inp.again.is_none() || d.pos.is_empty() {
        d.pos.clear();
        d.neg.clear();
        let list = capture_list(&inp.question, &d.ex, &plan);
        let n = list.len();
        for (i, (q, name, fire)) in list.into_iter().enumerate() {
            stopped(&inp.cancel)?;
            say(&format!("capturing the prompt {}/{}", i + 1, n));
            match server::capture(&inp.ep, &inp.model, &chat_messages(inp, &q), tools_of(inp), &name, inp.effort.as_deref(), inp.cancel.clone()) {
                Ok(c) => {
                    if fire {
                        d.pos.push((c.id, c.pos, q));
                    } else {
                        d.neg.push((c.id, c.pos, q));
                    }
                }
                Err(e) if e == "stopped" => return Err(e),
                Err(e) if i == 0 => return Err(format!("the capture of the question failed: {}", e)),
                Err(_) => {}
            }
        }
    }
    if d.pos.len() < 2 || d.neg.is_empty() {
        return Ok(Outcome::Skipped(format!("{} wordings and {} quiet names were captured; it takes 2 and 1", d.pos.len(), d.neg.len())));
    }
    stopped(&inp.cancel)?;
    say("making the fact record");
    let pairs = |v: &[(String, u64, String)]| v.iter().map(|(c, p, _)| (c.clone(), *p)).collect::<Vec<_>>();
    let fp = server::fact_record(&inp.ep, &pairs(&d.pos), &pairs(&d.neg), &d.ex.fact, inp.cancel.clone())?;
    d.layer = fp.layer;
    d.threshold = fp.threshold;
    let cand = match fp.candidate {
        Some(c) => c,
        None => {
            let best = fp.layers.iter().map(|(l, _, lo, hi)| format!("layer {}: {:.2} vs {:.2}", l, lo, hi)).take(3).collect::<Vec<_>>().join("; ");
            return Ok(Outcome::Done(RecordCheck {
                pass: false,
                recalled: vec![],
                fired_quiet: vec![],
                answer: String::new(),
                reason: format!("no layer told the wordings from the other names ({})", if best.is_empty() { "-".into() } else { best }),
            }));
        }
    };
    d.candidate = Some(cand.clone());

    // the wordings with the record: it fires, and the answer says the fact
    let mut recalled = Vec::new();
    let mut answer = String::new();
    let asked: Vec<String> = std::iter::once(inp.question.clone()).chain(plan.wordings.iter().cloned()).collect();
    for (i, q) in asked.iter().enumerate() {
        stopped(&inp.cancel)?;
        say(&format!("checking the fact record {}/{}", i + 1, asked.len()));
        let r = server::ask(&inp.ep, &chat_req(inp, q), Some(jasosa_field(&cand)), inp.cancel.clone())?;
        let fired = r.fired.iter().any(|(id, _)| id == &cand);
        let said = fired && says_fact(inp, &d.ex.fact, &shown(&r))?;
        if i == 0 {
            answer = shown(&r);
        }
        recalled.push((q.clone(), fired, said));
    }
    // the other names: the record stays quiet (only the prompt matters, so the answers are cut short)
    let mut fired_quiet = Vec::new();
    let quiet: Vec<String> = std::iter::once(fact::swap(&inp.question, &d.ex.subject, &plan.template)).chain(plan.quiet.iter().map(|n| fact::swap(&inp.question, &d.ex.subject, n))).collect();
    for (i, q) in quiet.iter().enumerate() {
        stopped(&inp.cancel)?;
        say(&format!("checking that other names stay quiet {}/{}", i + 1, quiet.len()));
        let req = with(chat_req(inp, q), "max_tokens", Json::Num(QUIET_TOKENS as f64));
        let r = server::ask(&inp.ep, &req, Some(jasosa_field(&cand)), inp.cancel.clone())?;
        let over = match d.threshold {
            Some(t) => r.fact_scores.iter().any(|(id, s)| id == &cand && *s > t),
            None => false,
        };
        if over || r.fired.iter().any(|(id, _)| id == &cand) {
            fired_quiet.push(q.clone());
        }
    }
    let (first_ok, rest) = (recalled.first().map(|x| x.2).unwrap_or(false), &recalled[1..]);
    let rest_ok = rest.iter().filter(|x| x.2).count() * 2 >= rest.len();
    let pass = first_ok && rest_ok && fired_quiet.is_empty();
    let reason = if !recalled.first().map(|x| x.1).unwrap_or(false) {
        "the record did not fire on the question".to_string()
    } else if !first_ok {
        "the record fired but the answer did not say the fact".to_string()
    } else if !rest_ok {
        format!("{} of {} other wordings brought the fact back", rest.iter().filter(|x| x.2).count(), rest.len())
    } else if !fired_quiet.is_empty() {
        format!("it fired on {} question(s) about other names", fired_quiet.len())
    } else {
        format!("the question and {} of {} other wordings brought it back; other names stayed quiet", rest.iter().filter(|x| x.2).count(), rest.len())
    };
    Ok(Outcome::Done(RecordCheck { pass, recalled, fired_quiet, answer, reason }))
}

fn fact_lesson(d: &Draft) -> Lesson {
    let mut names = vec![d.ex.subject.clone()];
    names.extend(d.ex.aliases.iter().cloned());
    Lesson {
        id: "F0".into(),
        created: 0,
        note: d.ex.fact.clone(),
        keywords: clean_phrases(&names),
        prompt: String::new(),
        feedback: String::new(),
        model: String::new(),
        record: None,
        text_ok: true,
        fact: true,
    }
}

fn text_layer(inp: &Input, d: &Draft) -> Result<check::Layer, String> {
    let l = fact_lesson(d);
    let req = check::with_text(&chat_req(inp, &inp.question), &text_block(&[(&l, vec![])]));
    let r = server::ask(&inp.ep, &req, None, inp.cancel.clone())?;
    let pass = says_fact(inp, &d.ex.fact, &shown(&r))?;
    Ok(check::Layer { pass, fired: true, reason: if pass { "the answer says the fact".into() } else { "the answer does not say the fact".into() }, answer: shown(&r) })
}

// ---- saving ----

#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub id: String,
    pub layers: &'static str, // "fact record + text", "fact record" or "text"
    pub warning: Option<String>,
}

// Saves the layers that passed: the record on the server as F<n>, the fact in the general lessons file.
pub fn keep(ep: &Endpoint, d: &Draft, question: &str, model: &str) -> Result<Kept, String> {
    let dir = super::dir();
    let mut lessons = super::load(&dir);
    if lessons.len() >= super::MAX_LESSONS {
        return Err(format!("there are {} lessons already, the most kept; /learn remove one first", lessons.len()));
    }
    let id = super::next_id_with(&lessons, 'F');
    let text_ok = d.text_ok();
    let mut record = None;
    let mut warning = None;
    if d.record_ok() {
        match server::save(ep, d.candidate.as_deref().unwrap_or(""), &id) {
            Ok(()) => record = Some(super::Record { id: id.clone(), model: d.jasosa.clone().unwrap_or_default(), step: 0, action: "fact".into() }),
            Err(e) if text_ok => warning = Some(format!("the server did not save the fact record: {}", e)),
            Err(e) => return Err(format!("the server did not save the fact record: {}; nothing saved", e)),
        }
    }
    if record.is_none() && !text_ok {
        return Err("no check passed; nothing saved".into());
    }
    let mut l = fact_lesson(d);
    l.id = id.clone();
    l.created = crate::research::store::now_secs();
    l.prompt = question.chars().take(super::MAX_PROMPT).collect();
    l.model = model.to_string();
    l.record = record.clone();
    l.text_ok = text_ok;
    lessons.push(l);
    super::save(&dir, &lessons).map_err(|e| format!("could not write {}: {}", dir.join("lessons.json").display(), e))?;
    let layers = match (record.is_some(), text_ok) {
        (true, true) => "fact record + text",
        (true, false) => "fact record",
        _ => "text",
    };
    super::log(&dir, "saved", vec![("id", Json::str(&id)), ("note", Json::str(&d.ex.fact)), ("layers", Json::str(layers)), ("subject", Json::str(&d.ex.subject))]);
    Ok(Kept { id, layers, warning })
}
