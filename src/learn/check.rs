// @learn, part 3: does the lesson fix the reply? Each layer is tried alone on the same request, greedy:
// - the note record: the request as sent, with only this candidate record loaded (no saved lessons)
// - the text lesson: the request with the note before the user's message, and no records
// The model then judges each new answer against the user's correction (thinking off, temperature 0):
// the first line says PASS or FAIL. A record whose note never went into the thinking fails without a
// judge: it changed nothing. Only a record that passed runs the server's regression set, where every
// answer should stay as it was.

use super::server::{self, CheckEvent, Reply};
use crate::api;
use crate::http::Endpoint;
use crate::json::Json;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

// notes at most 3 an answer, each at once in place of the token that fired it
pub const NOTES: &str = "3:0";

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub pass: bool,
    pub fired: bool,    // the record's note went into the thinking (always true for the text layer)
    pub reason: String, // the judge's reason, or why it was not judged
    pub answer: String, // the new answer, as the judge saw it
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

// the request with its messages and nothing else changed
pub fn with_messages(req: &Json, messages: Vec<Json>) -> Json {
    match req {
        Json::Obj(kv) => Json::Obj(kv.iter().map(|(k, v)| (k.clone(), if k == "messages" { Json::Arr(messages.clone()) } else { v.clone() })).collect()),
        other => other.clone(),
    }
}

// The request with tools turned off (tool_choice "none"): a check needs an answer in words for the judge, and
// a tool call (a grep for the function, say) is not one. Only for a request that offers tools.
pub fn words_only(req: &Json) -> Json {
    let has_tools = req.get("tools").and_then(Json::as_arr).map(|a| !a.is_empty()).unwrap_or(false);
    match req {
        Json::Obj(kv) if has_tools => {
            let mut kv: Vec<(String, Json)> = kv.iter().filter(|(k, _)| k != "tool_choice").cloned().collect();
            kv.push(("tool_choice".into(), Json::str("none")));
            Json::Obj(kv)
        }
        other => other.clone(),
    }
}

// the text lesson put before the last user message, as it goes before a message in the chat
pub fn with_text(req: &Json, block: &str) -> Json {
    let mut ms: Vec<Json> = req.get("messages").and_then(Json::as_arr).unwrap_or(&[]).to_vec();
    if let Some(i) = ms.iter().rposition(|m| m.get("role").and_then(Json::as_str) == Some("user")) {
        let c = ms[i].get("content").and_then(Json::as_str).unwrap_or("").to_string();
        let role = ms[i].clone();
        let mut kv: Vec<(String, Json)> = match role {
            Json::Obj(kv) => kv,
            _ => vec![],
        };
        for (k, v) in kv.iter_mut() {
            if k == "content" {
                *v = Json::str(&format!("{}\n{}", block, c));
            }
        }
        ms[i] = Json::Obj(kv);
    }
    with_messages(req, ms)
}

pub fn judge_request(question: &str, feedback: &str, reply: &Reply) -> Vec<Json> {
    let answer = if reply.content.trim().is_empty() { reply.reasoning.as_str() } else { reply.content.as_str() };
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    let u = format!(
        "A user asked a question, got a wrong answer, and corrected it. Here is a new answer to the same question. \
Does the new answer follow the correction? It follows it if it does what the correction asks (for example asks what \
the correction says to ask, or uses what it says to use), even if it is not complete.\n\n\
Question:\n{}\n\nThe user's correction:\n{}\n\nNew answer:\n{}\n\n\
Answer with PASS or FAIL on the first line, then one short sentence why.",
        cut(question, 2000),
        cut(feedback, 2000),
        cut(answer, 6000)
    );
    vec![msg("system", "You are a strict judge. You answer only PASS or FAIL and one short reason."), msg("user", &u)]
}

pub fn parse_verdict(text: &str) -> Option<(bool, String)> {
    let t = text.trim();
    let line = t.lines().next()?.trim();
    let word = line.trim_start_matches(|c: char| !c.is_alphanumeric());
    let up = word.get(..4)?.to_ascii_uppercase();
    let pass = match up.as_str() {
        "PASS" => true,
        "FAIL" => false,
        _ => return None,
    };
    // the reason: the rest of the first line, else the next line that has text
    let rest = word[4..].trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
    let reason = if rest.is_empty() { t.lines().skip(1).map(str::trim).find(|l| !l.is_empty()).unwrap_or("") } else { rest };
    Some((pass, reason.chars().take(200).collect()))
}

pub struct Ctx<'a> {
    pub ep: &'a Endpoint,
    pub model: &'a str,
    pub judge_effort: Option<&'a str>, // "none" where the model takes it: the judge does not think
    pub cancel: Arc<AtomicBool>,
}

fn judge(c: &Ctx, question: &str, feedback: &str, r: &Reply) -> Result<(bool, String), String> {
    let req = api::chat_request(c.model, &judge_request(question, feedback, r), c.judge_effort);
    let v = server::ask(c.ep, &req, None, c.cancel.clone())?;
    let text = if v.content.trim().is_empty() { v.reasoning } else { v.content };
    parse_verdict(&text).ok_or_else(|| format!("the judge did not say PASS or FAIL: {}", text.chars().take(80).collect::<String>()))
}

fn shown(r: &Reply) -> String {
    if r.content.trim().is_empty() {
        r.reasoning.trim().to_string()
    } else {
        r.content.trim().to_string()
    }
}

// the record alone, on the request as it was sent
pub fn record(c: &Ctx, req: &Json, candidate: &str, question: &str, feedback: &str) -> Result<Layer, String> {
    let j = Json::obj(vec![("lessons", Json::Arr(vec![])), ("candidate", Json::str(candidate)), ("notes", Json::str(NOTES))]);
    let r = server::ask(c.ep, &words_only(req), Some(j), c.cancel.clone())?;
    let fired = r.fired.iter().any(|(id, _)| id == candidate);
    if !fired {
        return Ok(Layer { pass: false, fired, reason: "the note did not go into the thinking".into(), answer: shown(&r) });
    }
    let (pass, reason) = judge(c, question, feedback, &r)?;
    Ok(Layer { pass, fired, reason, answer: shown(&r) })
}

// the text lesson alone
pub fn text(c: &Ctx, req: &Json, block: &str, question: &str, feedback: &str) -> Result<Layer, String> {
    let r = server::ask(c.ep, &words_only(&with_text(req, block)), None, c.cancel.clone())?;
    let (pass, reason) = judge(c, question, feedback, &r)?;
    Ok(Layer { pass, fired: true, reason, answer: shown(&r) })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Regress {
    pub total: u64,
    pub changed: Vec<String>,
    pub first: Option<(String, String, String)>, // the first changed question: id, before, after
}

// the server's regression set, then the questions of the saved lessons, with the candidate loaded
pub fn regress(c: &Ctx, candidate: &str, prompts: &[(String, String)], effort: Option<&str>, mut on: impl FnMut(u64, u64)) -> Result<Regress, String> {
    let mut first = None;
    let (mut done, mut total) = (0, 0);
    let res = server::check(c.ep, candidate, prompts, effort, 1500, c.cancel.clone(), |e| match e {
        CheckEvent::Total(t) => {
            total = *t;
            on(0, total);
        }
        CheckEvent::Question { id, same, before, after, .. } => {
            done += 1;
            if !same && first.is_none() {
                first = Some((id.clone(), before.clone(), after.clone()));
            }
            on(done, total);
        }
        _ => {}
    })?;
    match res {
        CheckEvent::Result { changed, total, .. } => Ok(Regress { total, changed, first }),
        _ => Err("the check ended without a result".into()),
    }
}
