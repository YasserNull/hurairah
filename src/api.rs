// The engine's API: OpenAI-style chat completions, as served by PolyStrata / Strata (terminal/serve/server.py)
// and llama-server. Only what both serve:
//   GET  /v1/models            -> data[].id, and PolyStrata's data[].supported_reasoning_efforts
//   GET  /props                -> both: default_generation_settings.n_ctx, modalities, build_info;
//                                 llama-server: chat_template_caps.reasoning_effort_levels
//   POST /v1/chat/completions  -> SSE chunks: choices[0].delta.{content, reasoning_content}, then data: [DONE].
//                                 The last chunk has usage and llama.cpp's timings (both servers). With
//                                 "return_progress": true both send prompt_progress chunks while the prompt is read.
//                                 With "tools", calls stream as delta.tool_calls (index, id, function name,
//                                 arguments in pieces) and the finish reason is "tool_calls".
// The thinking level is sent as top-level "reasoning_effort" (PolyStrata reads it; "none" turns thinking off).
// /props also gives the chat template's text (both servers), which says how the model writes tool calls.

use crate::http::{self, Endpoint};
use crate::json::{self, Json};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    pub id: String,
    pub efforts: Vec<String>, // empty: the server did not say, so we do not offer a thinking level
    pub loaded: bool,         // false: listed but not in memory (PolyStrata / llama-server router load on use)
    pub alias: bool,          // PolyStrata lists each alias of the loaded model as its own entry
    pub ctx: Option<u64>,     // context length in tokens, as the server runs it
    pub vision: bool,         // takes images
}

// What the server says about one answer's work, each part only when it says it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stats {
    pub prompt: Option<u64>,       // the whole prompt, in tokens
    pub cached: Option<u64>,       // the part of it the server already had (not read again)
    pub prompt_ms: Option<f64>,    // time spent reading the rest
    pub read_per_s: Option<f64>,   // prompt reading speed, tokens per second
    pub tokens: Option<u64>,       // tokens written (thinking included)
    pub write_ms: Option<f64>,     // time spent writing them
    pub write_per_s: Option<f64>,  // writing speed, tokens per second
}

impl Stats {
    // the prompt tokens that were really read: all of it less what was cached
    pub fn read(&self) -> Option<u64> {
        Some(self.prompt?.saturating_sub(self.cached.unwrap_or(0)))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    // the prompt is being read: processed counts from token 0, cache of them were reused (llama.cpp's prompt_progress)
    Progress { processed: u64, total: u64, cache: u64, ms: u64 },
    Reasoning(String),
    Content(String),
    // a piece of a tool call (OpenAI streaming): the first piece of a call has its id and name, the
    // rest add to its arguments, a JSON text that comes in parts
    ToolCall { index: usize, id: Option<String>, name: Option<String>, args: String },
    // the end of the answer: why it stopped and the numbers the server reports
    Done { finish: Option<String>, stats: Stats },
}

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

pub fn models(ep: &Endpoint) -> Result<Vec<Model>, String> {
    let r = http::request(ep, "GET", "/v1/models", None, Arc::new(AtomicBool::new(false)))
        .map_err(|e| format!("cannot reach {}: {}", ep.host(), e))?;
    let status = r.status;
    let body = r.text().map_err(|e| format!("reading /v1/models: {}", e))?;
    if status != 200 {
        return Err(error_text(status, &body));
    }
    parse_models(&body)
}

pub fn parse_models(body: &str) -> Result<Vec<Model>, String> {
    let v = json::parse(body).map_err(|e| format!("/v1/models: {}", e))?;
    let data = v.get("data").and_then(|d| d.as_arr()).ok_or("/v1/models: no data list")?;
    let mut out = Vec::new();
    for m in data {
        let id = match m.get("id").and_then(|x| x.as_str()) {
            Some(id) => id.to_string(),
            None => continue,
        };
        let efforts = m
            .get("supported_reasoning_efforts")
            .and_then(|e| e.as_arr())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();
        // no "status" (older servers, plain llama-server): the one listed model is the loaded one
        let loaded = match m.get("status").and_then(|st| st.get("value")).and_then(|v| v.as_str()) {
            Some(v) => v == "loaded",
            None => true,
        };
        let alias = m.get("alias_of").is_some();
        // PolyStrata: context_length (and max_model_len); llama-server: meta.n_ctx (the running context, not n_ctx_train)
        let ctx = [m.get("context_length"), m.get("max_model_len"), m.get("meta").and_then(|x| x.get("n_ctx"))]
            .into_iter()
            .flatten()
            .find_map(|x| x.as_f64())
            .filter(|&n| n > 0.0)
            .map(|n| n as u64);
        let vision = m
            .get("architecture")
            .and_then(|a| a.get("input_modalities"))
            .and_then(|x| x.as_arr())
            .map(|a| a.iter().any(|x| x.as_str() == Some("image")))
            .unwrap_or(false);
        out.push(Model { id, efforts, loaded, alias, ctx, vision });
    }
    Ok(out)
}

// The model to talk to: the one asked for, else the loaded one (its real name, not an alias),
// else the first listed (the server loads it on use).
pub fn pick_model(models: &[Model], wanted: Option<&str>) -> Option<Model> {
    if let Some(name) = wanted {
        // a name the server does not list is still sent as given (llama-server serves one model under any name)
        return Some(models.iter().find(|m| m.id == name).cloned().unwrap_or(Model {
            id: name.to_string(),
            ..Default::default()
        }));
    }
    models
        .iter()
        .find(|m| m.loaded && !m.alias)
        .or_else(|| models.iter().find(|m| !m.alias))
        .or(models.first())
        .cloned()
}

// What /props says about the server and its model. Both servers answer it; an old or other server may not.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Props {
    pub levels: Vec<String>, // llama-server's thinking levels (PolyStrata gives them in /v1/models instead)
    pub ctx: Option<u64>,
    pub vision: bool,
    pub build: Option<String>,
    pub template: Option<String>, // the chat template's text: it says how the model writes tool calls
}

pub fn props(ep: &Endpoint) -> Props {
    let r = match http::request(ep, "GET", "/props", None, Arc::new(AtomicBool::new(false))) {
        Ok(r) if r.status == 200 => r,
        _ => return Props::default(),
    };
    r.text().map(|b| parse_props(&b)).unwrap_or_default()
}

pub fn parse_props(body: &str) -> Props {
    let v = match json::parse(body) {
        Ok(v) => v,
        Err(_) => return Props::default(),
    };
    // llama-server probes the chat template for the levels it honors. "none" is always accepted there
    // (it turns thinking off), so it is offered first when the list lacks it. No list: no levels.
    let mut levels: Vec<String> = v
        .get("chat_template_caps")
        .and_then(|c| c.get("reasoning_effort_levels"))
        .and_then(|a| a.as_arr())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if !levels.is_empty() && !levels.iter().any(|l| l == "none") {
        levels.insert(0, "none".into());
    }
    let ctx = v
        .get("default_generation_settings")
        .and_then(|d| d.get("n_ctx"))
        .and_then(|n| n.as_f64())
        .filter(|&n| n > 0.0)
        .map(|n| n as u64);
    let vision = v.get("modalities").and_then(|m| m.get("vision")) == Some(&Json::Bool(true));
    let build = v.get("build_info").and_then(|b| b.as_str()).filter(|b| !b.is_empty()).map(|b| b.to_string());
    let template = v.get("chat_template").and_then(|t| t.as_str()).filter(|t| !t.is_empty()).map(|t| t.to_string());
    Props { levels, ctx, vision, build, template }
}

pub fn chat_request(model: &str, messages: &[Json], effort: Option<&str>) -> Json {
    chat_request_tools(model, messages, effort, None)
}

// the same with OpenAI tool definitions; the server answers with tool_calls when the model calls one
pub fn chat_request_tools(model: &str, messages: &[Json], effort: Option<&str>, tools: Option<&Json>) -> Json {
    let mut kv = vec![
        ("model", Json::str(model)),
        ("messages", Json::Arr(messages.to_vec())),
        ("stream", Json::Bool(true)),
        // llama.cpp's flag, which PolyStrata reads too: prompt_progress chunks while the prompt is read,
        // so a long prompt does not look like a hang. Other servers ignore it.
        ("return_progress", Json::Bool(true)),
    ];
    if let Some(e) = effort {
        kv.push(("reasoning_effort", Json::str(e)));
    }
    if let Some(t) = tools {
        if t.as_arr().map(|a| !a.is_empty()).unwrap_or(false) {
            kv.push(("tools", t.clone()));
        }
    }
    Json::obj(kv)
}

// Turns one SSE event's data into deltas. Chunks with no choices (prompt progress, MCP notes) give nothing.
pub fn parse_chunk(data: &str) -> Result<Vec<Delta>, String> {
    let v = json::parse(data).map_err(|e| format!("bad chunk: {}", e))?;
    if let Some(e) = v.get("error") {
        let msg = e.get("message").and_then(|m| m.as_str()).or(e.as_str()).unwrap_or("unknown error");
        return Err(format!("server error: {}", msg));
    }
    let mut out = Vec::new();
    let num = |o: Option<&Json>, k: &str| o.and_then(|x| x.get(k)).and_then(|n| n.as_f64()).filter(|n| *n >= 0.0);
    if let Some(p) = v.get("prompt_progress") {
        let n = |k: &str| num(Some(p), k).unwrap_or(0.0) as u64;
        if n("total") > 0 {
            out.push(Delta::Progress { processed: n("processed"), total: n("total"), cache: n("cache"), ms: n("time_ms") });
        }
    }
    let choice = v.get("choices").and_then(|c| c.at(0));
    if let Some(d) = choice.and_then(|c| c.get("delta")) {
        // "reasoning" is the newer name some servers use for the same thing
        for key in ["reasoning_content", "reasoning"] {
            if let Some(s) = d.get(key).and_then(|x| x.as_str()) {
                if !s.is_empty() {
                    out.push(Delta::Reasoning(s.to_string()));
                }
                break;
            }
        }
        if let Some(s) = d.get("content").and_then(|x| x.as_str()) {
            if !s.is_empty() {
                out.push(Delta::Content(s.to_string()));
            }
        }
        for (k, c) in d.get("tool_calls").and_then(|t| t.as_arr()).unwrap_or(&[]).iter().enumerate() {
            let f = c.get("function");
            let text = |o: Option<&Json>, key: &str| o.and_then(|x| x.get(key)).and_then(|x| x.as_str()).map(|x| x.to_string());
            out.push(Delta::ToolCall {
                index: c.get("index").and_then(|i| i.as_f64()).map(|i| i as usize).unwrap_or(k),
                id: text(Some(c), "id").filter(|x| !x.is_empty()),
                name: text(f, "name").filter(|x| !x.is_empty()),
                args: text(f, "arguments").unwrap_or_default(),
            });
        }
    }
    let finish = choice.and_then(|c| c.get("finish_reason")).and_then(|f| f.as_str()).map(|s| s.to_string());
    if finish.is_some() {
        out.push(Delta::Done { finish, stats: parse_stats(&v) });
    }
    Ok(out)
}

// PolyStrata puts usage and timings on the last chunk. llama-server sends usage only when asked (stream_options),
// but its timings are there: prompt_n counts only the tokens it had to read, cache_n the ones it reused.
pub fn parse_stats(v: &Json) -> Stats {
    let num = |o: Option<&Json>, k: &str| o.and_then(|x| x.get(k)).and_then(|n| n.as_f64()).filter(|n| *n >= 0.0);
    let (u, t) = (v.get("usage"), v.get("timings"));
    let cached = num(t, "cache_n").or_else(|| num(u.and_then(|u| u.get("prompt_tokens_details")), "cached_tokens"));
    let prompt = num(u, "prompt_tokens").or_else(|| Some(num(t, "prompt_n")? + cached.unwrap_or(0.0)));
    Stats {
        prompt: prompt.map(|n| n as u64),
        cached: cached.map(|n| n as u64),
        prompt_ms: num(t, "prompt_ms"),
        read_per_s: num(t, "prompt_per_second").filter(|n| *n > 0.0),
        tokens: num(u, "completion_tokens").or_else(|| num(t, "predicted_n")).map(|n| n as u64),
        write_ms: num(t, "predicted_ms"),
        write_per_s: num(t, "predicted_per_second").filter(|n| *n > 0.0),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamError {
    Cancelled,
    Failed(String),
}

// Streams one answer, calling `on` for every delta.
pub fn chat_stream(ep: &Endpoint, req: &Json, cancel: Arc<AtomicBool>, mut on: impl FnMut(Delta)) -> Result<(), StreamError> {
    chat_stream_ctl(ep, req, cancel, |d| {
        on(d);
        true
    })
}

// The same, but `on` can end the answer early by returning false (a tool call written as text is
// complete): the connection is closed, which stops the server writing, and Ok comes back without a Done.
pub fn chat_stream_ctl(
    ep: &Endpoint,
    req: &Json,
    cancel: Arc<AtomicBool>,
    mut on: impl FnMut(Delta) -> bool,
) -> Result<(), StreamError> {
    use StreamError::*;
    let body = req.dump();
    let mut r = match http::request(ep, "POST", "/v1/chat/completions", Some(&body), cancel) {
        Ok(r) => r,
        Err(e) if http::is_cancelled(&e) => return Err(Cancelled),
        Err(e) => return Err(Failed(format!("cannot reach {}: {}", ep.host(), e))),
    };
    if r.status != 200 {
        let status = r.status;
        let text = r.text().unwrap_or_default();
        return Err(Failed(error_text(status, &text)));
    }
    let mut finished = false;
    loop {
        let ev = match http::next_event(&mut r.body) {
            Ok(Some(ev)) => ev,
            Ok(None) => break,
            Err(e) if http::is_cancelled(&e) => return Err(Cancelled),
            Err(e) => return Err(Failed(format!("stream broke: {}", e))),
        };
        if ev.trim() == "[DONE]" {
            break;
        }
        for d in parse_chunk(&ev).map_err(Failed)? {
            if matches!(d, Delta::Done { .. }) {
                finished = true;
            }
            if !on(d) {
                return Ok(());
            }
        }
    }
    if !finished {
        // the stream ended without a finish reason: still close the answer for the caller
        on(Delta::Done { finish: None, stats: Stats::default() });
    }
    Ok(())
}
