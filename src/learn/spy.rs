// @jasosa: the model fixes its own answer with note records, and nothing else. The user gives a question and
// its right answer; the model, through the jasosa tool:
//   ask   runs itself fresh on the question (no chat, no saved lessons) and gets its answer, whether it is
//         right, and its thinking by step (the trace)
//   note  puts a short note into that thinking at a step (a note record, not saved), runs again with it
//         and sees the new answer; as many times as it takes, at other steps or with other notes
//   save  keeps the candidate that made the answer right as a lesson (the user says yes first)
// A note may not give the answer away: one that holds it, or that a judge says names it in any wording,
// is refused, so the record teaches how to think and not what to say. Nothing here changes the engine:
// these are its own routes (trace, record, a chat request with the candidate, check, lessons/save).

use super::check::{self, Layer, Regress, NOTES};
use super::flow::{self, Draft, Outcome, THRESHOLD};
use super::locate::{How, Place};
use super::server::{self, Trace};
use super::{clean_keywords, record_ok, MAX_NOTE_TOKENS, MIN_KEYWORDS};
use crate::api;
use crate::http::Endpoint;
use crate::json::Json;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub const MAX_CALLS: usize = 24; // jasosa calls for one message of the user (apart from the other tools')
const MAX_RUNS: usize = 20; // runs and candidates kept for the chat; the oldest go
const STEPS_CHARS: usize = 6000; // the thinking shown by step, at most

pub struct Ctx {
    pub ep: Endpoint,
    pub model: String,
    pub jasosa: String, // the server's model id for note records
    pub effort: Option<String>,
    pub judge_effort: Option<String>,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone)]
pub struct Run {
    pub trace: String,
    pub req: Json,
    pub prompt: String,
    pub expected: String,
    pub think_end: Option<u64>,
    pub last: u64, // the last step of the thinking a note can go in
}

#[derive(Debug, Clone)]
pub struct Cand {
    pub id: String,
    pub trace: String,
    pub step: u64,
    pub note: String,
    pub note_tokens: Option<u64>,
    pub answer: String,
    pub right: bool,
}

#[derive(Default)]
pub struct Spy {
    pub runs: Vec<Run>,
    pub cands: Vec<Cand>,
}

fn keep_last<T>(v: &mut Vec<T>) {
    let n = v.len().saturating_sub(MAX_RUNS);
    v.drain(..n);
}

// folded for matching: lower case, white space as one space
fn fold(s: &str) -> String {
    s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

// whether the answer has the right one in it (any case, spaces folded)
pub fn right(answer: &str, expected: &str) -> bool {
    let e = fold(expected);
    !e.is_empty() && fold(answer).contains(&e)
}

// The thinking by step, one line per sentence, each with the step it starts at: where a note can go.
pub fn steps_text(tr: &Trace) -> String {
    let think: Vec<_> = tr.steps.iter().filter(|s| s.think && tr.think_end.map(|e| s.step < e).unwrap_or(true)).collect();
    let mut lines: Vec<(u64, String)> = Vec::new();
    let mut fresh = true;
    for s in think {
        if fresh || lines.is_empty() {
            lines.push((s.step, String::new()));
        }
        lines.last_mut().unwrap().1.push_str(&s.text);
        let t = s.text.trim_end_matches(' ');
        fresh = t.ends_with(['.', '!', '?', '\n', ':']) || s.text.contains('\n');
    }
    let mut out = String::new();
    let mut shown = 0;
    for (i, (step, text)) in lines.iter().enumerate() {
        let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.is_empty() {
            continue;
        }
        let l = format!("[{}] {}\n", step, t);
        if out.len() + l.len() > STEPS_CHARS {
            out.push_str(&format!("[...] {} more lines not shown\n", lines.len() - i));
            break;
        }
        out.push_str(&l);
        shown += 1;
    }
    if shown == 0 {
        return "(no thinking)\n".into();
    }
    if let Some(e) = tr.think_end {
        out.push_str(&format!("[{}] (the end of the thinking: a note here goes in just before the answer)\n", e));
    }
    out
}

pub fn leak_request(note: &str, expected: &str) -> Vec<Json> {
    let u = format!(
        "A note is meant to help someone reach the right answer by thinking better, without giving the answer away.\n\nThe right answer: {}\nThe note: {}\n\nDoes the note state the answer, name it in any language, spelling or translation, or point at it so plainly that no thinking is left? Answer YES or NO on the first line.",
        expected, note
    );
    vec![Json::obj(vec![("role", Json::str("user")), ("content", Json::str(&u))])]
}

// YES (it gives the answer away) is the only answer that refuses; anything else lets it through
pub fn parse_leak(text: &str) -> bool {
    let first = text.trim().lines().next().unwrap_or("").trim().trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    first.starts_with("yes")
}

fn arg_text(a: &Option<String>, name: &str) -> Result<String, String> {
    match a {
        Some(s) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        _ => Err(format!("no {} given", name)),
    }
}

// ask: a fresh run on the question. Ok((result for the model, the line shown)).
pub fn ask(spy: &Mutex<Spy>, c: &Ctx, prompt: &Option<String>, expected: &Option<String>) -> Result<(String, String), String> {
    let prompt = arg_text(prompt, "prompt (the question)")?;
    let expected = arg_text(expected, "answer (the right answer the user gave)")?;
    let req = api::chat_request(&c.model, &[Json::obj(vec![("role", Json::str("user")), ("content", Json::str(&prompt))])], c.effort.as_deref());
    let r = server::ask(&c.ep, &req, None, c.cancel.clone())?;
    let ok = right(&r.content, &expected);
    let mut out = format!("answer: {}\nright: {}\n", r.content.trim(), if ok { "yes, the right answer is in it" } else { "no, the right answer is not in it" });
    if r.reasoning.trim().is_empty() {
        out.push_str("This run had no thinking, so there is nowhere to put a note.\n");
        return Ok((out, format!("Jasosa ask · {} · no thinking", if ok { "right" } else { "wrong" })));
    }
    let tr = server::trace(&c.ep, &req, &r.reasoning, &r.content, c.cancel.clone())?;
    let last = tr.steps.iter().filter(|s| s.think).map(|s| s.step).max().unwrap_or(0);
    out.push_str(&format!("trace: {}\nYour thinking by step (a note goes in at the step a line starts):\n{}", tr.id, steps_text(&tr)));
    if !ok {
        out.push_str("\nFind where the thinking went wrong and call jasosa with action \"note\", this trace, that step and a note: a short hint in plain English on how to think there, not the answer.\n");
    }
    let mut s = spy.lock().unwrap();
    s.runs.push(Run { trace: tr.id.clone(), req, prompt, expected, think_end: tr.think_end, last });
    keep_last(&mut s.runs);
    Ok((out, format!("Jasosa ask · {} · trace {} · {} steps", if ok { "right" } else { "wrong" }, tr.id, tr.steps.len())))
}

// note: a note record at a step of a run, and the run again with it
pub fn note(spy: &Mutex<Spy>, c: &Ctx, trace: &Option<String>, step: Option<u64>, note: &Option<String>) -> Result<(String, String), String> {
    let trace = arg_text(trace, "trace (from ask)")?;
    let note = arg_text(note, "note")?;
    let run = spy.lock().unwrap().runs.iter().find(|r| r.trace == trace).cloned().ok_or(format!("no run with trace {}: call ask first", trace))?;
    let step = step.ok_or("no step given")?;
    let end = run.think_end.unwrap_or(run.last);
    if step > end {
        return Err(format!("step {} is past the thinking, which ends at step {}", step, end));
    }
    if !record_ok(&note) {
        return Err("a note must be plain English (ASCII only), one short line".into());
    }
    if right(&note, &run.expected) {
        return Err("the note has the answer in it: write how to think, not what to answer".into());
    }
    let judge = api::chat_request(&c.model, &leak_request(&note, &run.expected), c.judge_effort.as_deref());
    let j = server::ask(&c.ep, &judge, None, c.cancel.clone())?;
    if parse_leak(if j.content.trim().is_empty() { &j.reasoning } else { &j.content }) {
        return Err("the note gives the answer away (a judge read it): write how to think, not what to answer".into());
    }
    let cand = server::record(&c.ep, &trace, step, &note, false, THRESHOLD)?;
    if cand.note_tokens.map(|n| n > MAX_NOTE_TOKENS).unwrap_or(false) {
        return Err(format!("the note is {} tokens; at most {}: make it shorter", cand.note_tokens.unwrap_or(0), MAX_NOTE_TOKENS));
    }
    let j = Json::obj(vec![("lessons", Json::Arr(vec![])), ("candidate", Json::str(&cand.id)), ("notes", Json::str(NOTES))]);
    let r = server::ask(&c.ep, &run.req, Some(j), c.cancel.clone())?;
    let fired = r.fired.iter().any(|(id, _)| id == &cand.id);
    let ok = right(&r.content, &run.expected);
    let mut out = format!(
        "candidate: {}\nthe note went into the thinking: {}\nnew answer: {}\nright: {}\n",
        cand.id,
        if fired { "yes" } else { "no (the run did not come to that step the same way; try another step)" },
        r.content.trim(),
        if ok { "yes" } else { "no" }
    );
    out.push_str(if ok {
        "It works. Call jasosa with action \"save\", this candidate and 2 to 6 keywords to keep it (the user is asked first).\n"
    } else {
        "Not yet: try another step, or another note.\n"
    });
    let mut s = spy.lock().unwrap();
    s.cands.push(Cand { id: cand.id.clone(), trace, step, note, note_tokens: cand.note_tokens, answer: r.content.trim().to_string(), right: ok });
    keep_last(&mut s.cands);
    Ok((out, format!("Jasosa note at step {} · {} · {}", step, if fired { "went in" } else { "did not go in" }, if ok { "right" } else { "still wrong" })))
}

// the candidate a save names, if it made the answer right; checked before the user is asked
pub fn savable(spy: &Mutex<Spy>, candidate: &Option<String>) -> Result<Cand, String> {
    let id = arg_text(candidate, "candidate (from note)")?;
    let c = spy.lock().unwrap().cands.iter().find(|c| c.id == id).cloned().ok_or(format!("no candidate {} in this chat", id))?;
    if !c.right {
        return Err(format!("candidate {} did not make the answer right; only one that did can be saved", id));
    }
    Ok(c)
}

// save: the regression set first (the server's, then the saved lessons' questions); a changed answer
// keeps it out. Then the record on the server and the lesson in lessons.json.
pub fn save(spy: &Mutex<Spy>, c: &Ctx, candidate: &Option<String>, keywords: &Option<String>, saved: &[(String, String)]) -> Result<(String, String), String> {
    let cand = savable(spy, candidate)?;
    let run = spy.lock().unwrap().runs.iter().find(|r| r.trace == cand.trace).cloned().ok_or("its run is gone")?;
    let words: Vec<String> = keywords.as_deref().unwrap_or("").split([',', ' ']).map(|s| s.to_string()).collect();
    let keywords = clean_keywords(&words);
    if keywords.len() < MIN_KEYWORDS {
        return Err(format!("give at least {} keywords (comma separated) for the kind of question", MIN_KEYWORDS));
    }
    let ctx = check::Ctx { ep: &c.ep, model: &c.model, judge_effort: c.judge_effort.as_deref(), cancel: c.cancel.clone() };
    let reg: Regress = check::regress(&ctx, &cand.id, saved, c.effort.as_deref(), |_, _| {})?;
    if !reg.changed.is_empty() {
        let first = reg.first.as_ref().map(|(id, b, a)| format!(" ({}: \"{}\" became \"{}\")", id, crate::learn::rewrite::head(b, 120), crate::learn::rewrite::head(a, 120))).unwrap_or_default();
        return Err(format!("not saved: it changed {} of {} answers of the regression set{}", reg.changed.len(), reg.total, first));
    }
    let d = Draft {
        note: cand.note.clone(),
        keywords,
        quote: None,
        place: Some(Place { step: cand.step, how: How::Quote, before: String::new(), at: String::new() }),
        exact: true,
        candidate: Some(cand.id.clone()),
        note_tokens: cand.note_tokens,
        record: Outcome::Done(Layer { pass: true, fired: true, reason: "the answer became right".into(), answer: cand.answer.clone() }),
        text: Outcome::Skipped("@jasosa makes note records only".into()),
        regress: Outcome::Done(reg.clone()),
        both: false,
        jasosa: Some(c.jasosa.clone()),
        target: 0,
        project: None,
        scope_project: false,
    };
    let k = flow::keep(&c.ep, &d, &run.prompt, &format!("the right answer: {}", run.expected), &c.model, None)?;
    Ok((format!("saved as lesson {} (note record); the regression set: {}/{} answers the same", k.id, reg.total, reg.total), format!("Jasosa saved {} · regression {}/{} the same", k.id, reg.total, reg.total)))
}
