// BadPolyStrata's routes for note records (terminal/serve/jasosa_api.py on the jasosa branch):
//   POST /v1/jasosa/trace           {model, messages, tools, reasoning_effort, reply: {reasoning, content}}
//                                   -> {trace, exact, think_end, steps: [{step, part, offset, text}]}
//   POST /v1/jasosa/record          {trace, step, note, action: note|both, threshold} -> {candidate, note_tokens, bad}
//   POST /v1/jasosa/check           {candidate, prompts: [{id, prompt}], regress, max_tokens, reasoning_effort}
//                                   (the server's regression set, then these prompts)
//                                   -> SSE: {total}, one {id, fired, same, before?, after?} per question,
//                                      {result: {same, changed, fired, total}}, [DONE]
//   POST /v1/jasosa/lessons/save    {candidate, id} -> {id}
//   GET  /v1/jasosa/lessons         -> {model, lessons: [{id, note, step, action, created}]}
//   DELETE /v1/jasosa/lessons/<id>  -> {removed}
//   POST /v1/jasosa/fact/capture    {messages, subject, layers?, reasoning_effort} (layers left out: the middle)
//                                   -> {capture, pos, token, first, rows, layers}
//   POST /v1/jasosa/fact/record     {pos: [{capture, pos}], neg: [...], note, layers?}
//                                   -> {candidate | null, layer, threshold, layers: [{layer, ok, lowest_fire, highest_quiet}]}
// and on a chat request, "strata_jasosa": {lessons: "all"|[ids], candidate, notes: "MAX:WAIT", trace}, answered
// on the reply with "strata_jasosa": {notes: [{lesson|candidate: id, step}], spy, trace, facts?}; facts (fact
// records only): {rows, missed, scores: [{lesson|candidate: id, score}]}.
// Every call here is a plain request and answer; errors come back as the server's own message.

use crate::api::{Delta, Split};
use crate::http::{self, Endpoint};
use crate::json::{self, Json};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn error_text(status: u16, body: &str) -> String {
    let msg = json::parse(body)
        .ok()
        .and_then(|v| {
            let e = v.get("error")?;
            e.get("message").and_then(|m| m.as_str()).or(e.as_str()).map(|s| s.to_string())
        })
        .unwrap_or_else(|| body.trim().chars().take(300).collect());
    format!("server answered {}: {}", status, msg)
}

pub fn call(ep: &Endpoint, method: &str, path: &str, body: Option<&Json>, cancel: Arc<AtomicBool>) -> Result<Json, String> {
    let text = body.map(|b| b.dump());
    let r = http::request(ep, method, path, text.as_deref(), cancel).map_err(|e| {
        if http::is_cancelled(&e) {
            "stopped".to_string()
        } else {
            format!("cannot reach {}: {}", ep.host(), e)
        }
    })?;
    let status = r.status;
    let body = r.text().map_err(|e| format!("reading {}: {}", path, e))?;
    if status != 200 {
        return Err(error_text(status, &body));
    }
    json::parse(&body).map_err(|e| format!("{}: {}", path, e))
}

fn num(v: &Json, k: &str) -> Option<u64> {
    v.get(k).and_then(Json::as_f64).filter(|n| *n >= 0.0).map(|n| n as u64)
}

fn text(v: &Json, k: &str) -> String {
    v.get(k).and_then(Json::as_str).unwrap_or("").to_string()
}

// ---- trace ----

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub step: u64,
    pub think: bool,  // the token is in the thinking (up to and with </think>)
    pub offset: usize, // where its text starts in the whole reply text, in bytes
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Trace {
    pub id: String,
    pub exact: bool,              // the server had the reply's own tokens; else it made them again from the text
    pub think_end: Option<u64>,   // the step that ends the thinking
    pub steps: Vec<Step>,
}

impl Trace {
    pub fn text(&self) -> String {
        self.steps.iter().map(|s| s.text.as_str()).collect()
    }
}

pub fn parse_trace(v: &Json) -> Result<Trace, String> {
    let id = text(v, "trace");
    if crate::learn::check_id(&id).is_err() {
        return Err("the server's trace has no name".into());
    }
    // offsets are counted here, in bytes of the joined text (the server counts characters)
    let mut steps = Vec::new();
    let mut offset = 0;
    for (i, s) in v.get("steps").and_then(Json::as_arr).unwrap_or(&[]).iter().enumerate() {
        let t = text(s, "text");
        let n = t.len();
        steps.push(Step { step: num(s, "step").unwrap_or(i as u64), think: text(s, "part") == "think", offset, text: t });
        offset += n;
    }
    if steps.is_empty() {
        return Err("the trace has no steps".into());
    }
    Ok(Trace { id, exact: v.get("exact") == Some(&Json::Bool(true)), think_end: num(v, "think_end"), steps })
}

// The request the reply answered, as sent (stream and progress dropped), with the reply.
pub fn trace(ep: &Endpoint, req: &Json, reasoning: &str, content: &str, cancel: Arc<AtomicBool>) -> Result<Trace, String> {
    let mut kv: Vec<(String, Json)> = match req {
        Json::Obj(kv) => kv.iter().filter(|(k, _)| k != "stream" && k != "return_progress").cloned().collect(),
        _ => return Err("no request to trace".into()),
    };
    kv.push(("reply".into(), Json::obj(vec![("reasoning", Json::str(reasoning)), ("content", Json::str(content))])));
    parse_trace(&call(ep, "POST", "/v1/jasosa/trace", Some(&Json::Obj(kv)), cancel)?)
}

// ---- records ----

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub note_tokens: Option<u64>,
}

pub fn record(ep: &Endpoint, trace: &str, step: u64, note: &str, both: bool, threshold: f64) -> Result<Candidate, String> {
    let body = Json::obj(vec![
        ("trace", Json::str(trace)),
        ("step", Json::Num(step as f64)),
        ("note", Json::str(note)),
        ("action", Json::str(if both { "both" } else { "note" })),
        ("threshold", Json::Num(threshold)),
    ]);
    let v = call(ep, "POST", "/v1/jasosa/record", Some(&body), Arc::new(AtomicBool::new(false)))?;
    let id = text(&v, "candidate");
    crate::learn::check_id(&id)?;
    Ok(Candidate { id, note_tokens: num(&v, "note_tokens") })
}

// ---- fact records (engine/src/jasosa/FACTS.md) ----

#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    pub id: String,
    pub pos: u64,      // the prompt position of the subject's last token
    pub token: String, // that token's text
    pub layers: Vec<u64>,
}

// The rows of a prompt whose last user message holds the subject. `messages` and `tools` as a chat request
// sends them, `effort` the chat's thinking level: the prompt is the one the chat renders.
pub fn capture(ep: &Endpoint, model: &str, messages: &[Json], tools: Option<&Json>, subject: &str, effort: Option<&str>, cancel: Arc<AtomicBool>) -> Result<Capture, String> {
    let mut kv = vec![("model", Json::str(model)), ("messages", Json::Arr(messages.to_vec())), ("subject", Json::str(subject))];
    if let Some(t) = tools {
        kv.push(("tools", t.clone()));
    }
    if let Some(e) = effort {
        kv.push(("reasoning_effort", Json::str(e)));
    }
    let v = call(ep, "POST", "/v1/jasosa/fact/capture", Some(&Json::obj(kv)), cancel)?;
    let id = text(&v, "capture");
    crate::learn::check_id(&id)?;
    let pos = num(&v, "pos").ok_or("the capture has no position")?;
    let layers = v.get("layers").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|x| x.as_f64()).map(|x| x as u64).collect();
    Ok(Capture { id, pos, token: text(&v, "token"), layers })
}

#[derive(Debug, Clone, PartialEq)]
pub struct FactPlan {
    pub candidate: Option<String>, // None: no layer told the wordings from the quiet names
    pub layer: Option<u64>,
    pub threshold: Option<f64>,
    pub layers: Vec<(u64, bool, f64, f64)>, // layer, ok, lowest score that must fire, highest that must not
}

pub fn fact_record(ep: &Endpoint, pos: &[(String, u64)], neg: &[(String, u64)], note: &str, cancel: Arc<AtomicBool>) -> Result<FactPlan, String> {
    let list = |v: &[(String, u64)]| Json::Arr(v.iter().map(|(c, p)| Json::obj(vec![("capture", Json::str(c)), ("pos", Json::Num(*p as f64))])).collect());
    let body = Json::obj(vec![("pos", list(pos)), ("neg", list(neg)), ("note", Json::str(note))]);
    let v = call(ep, "POST", "/v1/jasosa/fact/record", Some(&body), cancel)?;
    let candidate = v.get("candidate").and_then(Json::as_str).map(|s| s.to_string());
    if let Some(c) = &candidate {
        crate::learn::check_id(c)?;
    }
    let f = |o: &Json, k: &str| o.get(k).and_then(Json::as_f64).unwrap_or(f64::NAN);
    let layers = v
        .get("layers")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .map(|l| (num(l, "layer").unwrap_or(0), l.get("ok") == Some(&Json::Bool(true)), f(l, "lowest_fire"), f(l, "highest_quiet")))
        .collect();
    Ok(FactPlan { candidate, layer: num(&v, "layer"), threshold: v.get("threshold").and_then(Json::as_f64), layers })
}

pub fn save(ep: &Endpoint, candidate: &str, id: &str) -> Result<(), String> {
    let body = Json::obj(vec![("candidate", Json::str(candidate)), ("id", Json::str(id))]);
    call(ep, "POST", "/v1/jasosa/lessons/save", Some(&body), Arc::new(AtomicBool::new(false))).map(|_| ())
}

pub fn remove(ep: &Endpoint, id: &str) -> Result<(), String> {
    crate::learn::check_id(id)?;
    call(ep, "DELETE", &format!("/v1/jasosa/lessons/{}", id), None, Arc::new(AtomicBool::new(false))).map(|_| ())
}

// the lessons the server keeps for the loaded model: (its model id, lesson ids)
pub fn list(ep: &Endpoint) -> Result<(String, Vec<String>), String> {
    let v = call(ep, "GET", "/v1/jasosa/lessons", None, Arc::new(AtomicBool::new(false)))?;
    let ids = v.get("lessons").and_then(Json::as_arr).unwrap_or(&[]).iter().map(|l| text(l, "id")).filter(|i| !i.is_empty()).collect();
    Ok((text(&v, "model"), ids))
}

// ---- one whole answer ----

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reply {
    pub reasoning: String,
    pub content: String,
    pub fired: Vec<(String, u64)>, // notes that went into the thinking: (lesson or candidate id, step)
    pub acted: bool,               // a record acted (a penalty shows no note)
    pub fact_scores: Vec<(String, f64)>, // fact records: how close the prompt came to each (lesson or candidate id)
}

pub fn parse_reply(v: &Json) -> Result<Reply, String> {
    if let Some(e) = v.get("error") {
        return Err(e.get("message").and_then(Json::as_str).or(e.as_str()).unwrap_or("server error").to_string());
    }
    let m = v.get("choices").and_then(|c| c.at(0)).and_then(|c| c.get("message")).ok_or("the reply has no message")?;
    // the same split as a streamed answer: thinking that came in the wrong field goes back where it belongs
    let mut split = Split::default();
    let mut parts = Vec::new();
    for key in ["reasoning_content", "reasoning"] {
        if let Some(r) = m.get(key).and_then(Json::as_str) {
            parts.extend(split.feed(Delta::Reasoning(r.to_string())));
            break;
        }
    }
    parts.extend(split.feed(Delta::Content(text(m, "content"))));
    split.flush(&mut parts);
    // a tool call is part of what the model did: the judge sees it as a line
    for c in m.get("tool_calls").and_then(Json::as_arr).unwrap_or(&[]) {
        let f = c.get("function");
        let name = f.map(|f| text(f, "name")).unwrap_or_default();
        let args = f.map(|f| text(f, "arguments")).unwrap_or_default();
        parts.push(Delta::Content(format!("\n[calls the tool {} with {}]", name, args)));
    }
    let mut out = Reply::default();
    for d in parts {
        match d {
            Delta::Reasoning(t) => out.reasoning.push_str(&t),
            Delta::Content(t) => out.content.push_str(&t),
            _ => {}
        }
    }
    if let Some(j) = v.get("strata_jasosa") {
        for n in j.get("notes").and_then(Json::as_arr).unwrap_or(&[]) {
            let id = text(n, "lesson") + &text(n, "candidate");
            out.fired.push((id, num(n, "step").unwrap_or(0)));
        }
        for sc in j.get("facts").and_then(|f| f.get("scores")).and_then(Json::as_arr).unwrap_or(&[]) {
            let id = text(sc, "lesson") + &text(sc, "candidate");
            if let Some(x) = sc.get("score").and_then(Json::as_f64) {
                out.fact_scores.push((id, x));
            }
        }
        out.acted = j.get("spy").and_then(|s| s.get("acted")).map(|a| a == &Json::Bool(true) || a.as_f64().map(|n| n > 0.0).unwrap_or(false)).unwrap_or(false);
    }
    Ok(out)
}

// A request, not streamed: for the reruns that check a lesson. `jasosa` is the request's strata_jasosa.
pub fn ask(ep: &Endpoint, req: &Json, jasosa: Option<Json>, cancel: Arc<AtomicBool>) -> Result<Reply, String> {
    let mut kv: Vec<(String, Json)> = match req {
        Json::Obj(kv) => kv.iter().filter(|(k, _)| k != "stream" && k != "return_progress").cloned().collect(),
        _ => return Err("no request".into()),
    };
    kv.push(("stream".into(), Json::Bool(false)));
    kv.push(("temperature".into(), Json::Num(0.0)));
    if let Some(j) = jasosa {
        kv.push(("strata_jasosa".into(), j));
    }
    parse_reply(&call(ep, "POST", "/v1/chat/completions", Some(&Json::Obj(kv)), cancel)?)
}

// ---- the regression check ----

#[derive(Debug, Clone, PartialEq)]
pub enum CheckEvent {
    Total(u64),
    Question { id: String, fired: bool, same: bool, before: String, after: String },
    Result { same: u64, changed: Vec<String>, fired: Vec<String>, total: u64 },
}

pub fn parse_check_event(data: &str) -> Result<Option<CheckEvent>, String> {
    let v = json::parse(data).map_err(|e| format!("bad check event: {}", e))?;
    if let Some(e) = v.get("error") {
        return Err(e.get("message").and_then(Json::as_str).or(e.as_str()).unwrap_or("server error").to_string());
    }
    let ids = |o: &Json, k: &str| o.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect::<Vec<_>>();
    if let Some(t) = num(&v, "total") {
        return Ok(Some(CheckEvent::Total(t)));
    }
    if let Some(r) = v.get("result") {
        return Ok(Some(CheckEvent::Result { same: num(r, "same").unwrap_or(0), changed: ids(r, "changed"), fired: ids(r, "fired"), total: num(r, "total").unwrap_or(0) }));
    }
    if v.get("id").is_some() {
        return Ok(Some(CheckEvent::Question {
            id: text(&v, "id"),
            fired: v.get("fired") == Some(&Json::Bool(true)),
            same: v.get("same") == Some(&Json::Bool(true)),
            before: text(&v, "before"),
            after: text(&v, "after"),
        }));
    }
    Ok(None)
}

// Runs the server's regression set with the candidate; `on` sees every event. The result, or an error
// when the stream ends without one.
pub fn check(
    ep: &Endpoint,
    candidate: &str,
    prompts: &[(String, String)],
    effort: Option<&str>,
    max_tokens: u64,
    cancel: Arc<AtomicBool>,
    mut on: impl FnMut(&CheckEvent),
) -> Result<CheckEvent, String> {
    let qs = prompts.iter().map(|(id, p)| Json::obj(vec![("id", Json::str(id)), ("prompt", Json::str(p))])).collect();
    let mut kv = vec![
        ("candidate", Json::str(candidate)),
        ("prompts", Json::Arr(qs)),
        ("regress", Json::Bool(true)),
        ("max_tokens", Json::Num(max_tokens as f64)),
    ];
    if let Some(e) = effort {
        kv.push(("reasoning_effort", Json::str(e)));
    }
    let body = Json::obj(kv).dump();
    let mut r = http::request(ep, "POST", "/v1/jasosa/check", Some(&body), cancel).map_err(|e| {
        if http::is_cancelled(&e) {
            "stopped".to_string()
        } else {
            format!("cannot reach {}: {}", ep.host(), e)
        }
    })?;
    if r.status != 200 {
        let status = r.status;
        return Err(error_text(status, &r.text().unwrap_or_default()));
    }
    loop {
        let ev = match http::next_event(&mut r.body) {
            Ok(Some(ev)) => ev,
            Ok(None) => break,
            Err(e) if http::is_cancelled(&e) => return Err("stopped".into()),
            Err(e) => return Err(format!("the check broke: {}", e)),
        };
        if ev.trim() == "[DONE]" {
            break;
        }
        if let Some(e) = parse_check_event(&ev)? {
            on(&e);
            if matches!(e, CheckEvent::Result { .. }) {
                return Ok(e);
            }
        }
    }
    Err("the check ended without a result".into())
}

