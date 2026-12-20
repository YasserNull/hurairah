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
    pub notes: Vec<String>,        // BadPolyStrata: the saved lessons whose note went into the thinking
    pub note_steps: Vec<Option<u64>>, // the step each of them went in at, in the same order as `notes`
    pub repeats: Vec<ServerRepeat>, // BadPolyStrata: what its repeat guards caught in this answer (strata_repeat)
}

// One repeat the server's guards caught: which guard (exact: the same tokens again; idea: the same passages again
// in the thinking; engine: the engine's own loop guard, semantic when its output rows found it), where (thinking, answer, tool call), at which output token, one copy of what was repeated,
// what was done, and for an exact repeat its length in tokens and the token that was changed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ServerRepeat {
    pub guard: String,
    pub kind: String,
    pub at: u64,
    pub repeated: String,
    pub action: String,
    pub period: Option<u64>,
    pub banned: Option<String>,
    pub semantic: bool,
}

impl ServerRepeat {
    // the kind of repeat in words, for the screen and loop.md
    pub fn label(&self) -> String {
        let place = match self.kind.as_str() {
            "thinking" => "the thinking",
            "answer" => "the answer",
            "tool call" => "a tool call",
            k => k,
        };
        match (self.guard.as_str(), self.semantic) {
            ("idea", _) => format!("idea in {}", place),
            ("engine", true) => format!("idea in {} (engine)", place),
            ("engine", false) => format!("text in {} (engine)", place),
            _ => format!("text in {}", place),
        }
    }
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
    // text that went into a tool call the model writes as text, held until the call is whole (only to show
    // that writing goes on; the call itself comes as a ToolCall when it is done)
    CallText(String),
    // the end of the answer: why it stopped and the numbers the server reports
    Done { finish: Option<String>, stats: Stats },
    // BadPolyStrata's resume store: this request's id, on the reply's first chunk (strata_resume_id). An answer the
    // server stopped in is resumed with it (resume_fields), and the server reads only what came after its last
    // checkpoint.
    ResumeId(String),
    // a resumed answer (strata_resume): what the server went on from. It sends the text already written again first.
    Resumed(Resumed),
}

// strata_resume on a resumed answer's chunk: ok, the answer goes on (false: it starts again); record, the server had
// the conversation on disk; checkpoint, the tokens it took from there; read_again, the tokens of the client's text
// it read again (what came after the last checkpoint, or all of it with no record)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Resumed {
    pub ok: bool,
    pub record: bool,
    pub checkpoint: u64,
    pub read_again: u64,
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

/// llama-server's POST /slots/0?action=erase: a new chat asks the server to reuse nothing of the earlier ones
/// (BadPolyStrata drops its cached conversations; named pins stay). -> the tokens it let go.
pub fn erase_cache(ep: &Endpoint) -> Result<u64, String> {
    let r = http::request(ep, "POST", "/slots/0?action=erase", Some("{}"), Arc::new(AtomicBool::new(false)))
        .map_err(|e| format!("cannot reach {}: {}", ep.host(), e))?;
    let status = r.status;
    let body = r.text().map_err(|e| format!("reading the erase answer: {}", e))?;
    if status != 200 {
        return Err(error_text(status, &body));
    }
    parse_erase(&body)
}

/// BadPolyStrata's strata_pin with prefill_only: the server reads the system message and the tools of `messages`
/// once and keeps them under `name`, so a later request that starts with the same tokens goes on from there and
/// does not read them again. Nothing is written. (A name used again is pinned again.)
pub fn pin_request(model: &str, messages: &[Json], tools: &Json, name: &str) -> Json {
    let mut req = chat_request_tools(model, messages, None, Some(tools));
    if let Json::Obj(kv) = &mut req {
        for (k, v) in kv.iter_mut() {
            if k == "stream" {
                *v = Json::Bool(false);
            }
        }
        kv.retain(|(k, _)| k != "return_progress");
        kv.push(("max_tokens".into(), Json::Num(0.0)));
        kv.push(("strata_pin".into(), Json::obj(vec![("name", Json::str(name)), ("prefill_only", Json::Bool(true)), ("resident", Json::str("ram"))])));
    }
    req
}

/// sends a pin_request -> the tokens pinned
pub fn pin(ep: &Endpoint, req: &Json) -> Result<u64, String> {
    let r = http::request(ep, "POST", "/v1/chat/completions", Some(&req.dump()), Arc::new(AtomicBool::new(false)))
        .map_err(|e| format!("cannot reach {}: {}", ep.host(), e))?;
    let status = r.status;
    let body = r.text().map_err(|e| format!("reading the pin answer: {}", e))?;
    if status != 200 {
        return Err(error_text(status, &body));
    }
    parse_pin(&body)
}

// the tokens pinned: strata_pin.tokens, else the prompt the pin read (usage.prompt_tokens)
pub fn parse_pin(body: &str) -> Result<u64, String> {
    let v = json::parse(body).map_err(|e| format!("pin: {}", e))?;
    let n = v.get("strata_pin").and_then(|p| p.get("tokens")).or_else(|| v.get("usage").and_then(|u| u.get("prompt_tokens"))).and_then(|n| n.as_f64());
    n.filter(|n| *n > 0.0).map(|n| n as u64).ok_or_else(|| "pin: the answer says nothing was pinned".to_string())
}

pub fn parse_erase(body: &str) -> Result<u64, String> {
    let v = json::parse(body).map_err(|e| format!("erase: {}", e))?;
    v.get("n_erased").and_then(|n| n.as_f64()).map(|n| n.max(0.0) as u64).ok_or_else(|| "erase: no n_erased".to_string())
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
    pub jasosa: Option<String>,   // BadPolyStrata with jasosa: the loaded model's id for note records (/learn)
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
    let jasosa = v
        .get("strata_jasosa")
        .and_then(|j| j.get("model"))
        .and_then(|m| m.as_str())
        .filter(|m| m.len() == 16 && m.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|m| m.to_string());
    Props { levels, ctx, vision, build, template, jasosa }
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
    if let Some(id) = v.get("strata_resume_id").and_then(|x| x.as_str()).filter(|x| resume_id_ok(x)) {
        out.push(Delta::ResumeId(id.to_string()));
    }
    if let Some(r) = v.get("strata_resume").filter(|r| r.get("ok").is_some()) {
        let flag = |k: &str| matches!(r.get(k), Some(Json::Bool(true)));
        out.push(Delta::Resumed(Resumed {
            ok: flag("ok"),
            record: flag("record"),
            checkpoint: num(Some(r), "checkpoint_tokens").unwrap_or(0.0) as u64,
            read_again: num(Some(r), "read_again").unwrap_or(0.0) as u64,
        }));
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
        notes: jasosa_notes(&v).into_iter().map(|(id, _)| id).collect(),
        note_steps: jasosa_notes(&v).into_iter().map(|(_, step)| step).collect(),
        repeats: server_repeats(v),
    }
}

// strata_repeat on the last chunk: what BadPolyStrata's repeat guards did (none from other servers)
fn server_repeats(v: &Json) -> Vec<ServerRepeat> {
    let text = |e: &Json, k: &str| e.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let num = |e: &Json, k: &str| e.get(k).and_then(|x| x.as_f64()).filter(|n| *n >= 0.0).map(|n| n as u64);
    v.get("strata_repeat")
        .and_then(|r| r.as_arr())
        .map(|a| {
            a.iter()
                .filter(|e| e.get("action").is_some())
                .map(|e| ServerRepeat {
                    guard: text(e, "guard"),
                    kind: text(e, "kind"),
                    at: num(e, "at").unwrap_or(0),
                    repeated: text(e, "repeated"),
                    action: text(e, "action"),
                    period: num(e, "period"),
                    banned: e.get("banned_text").and_then(|x| x.as_str()).map(|x| x.to_string()),
                    semantic: matches!(e.get("semantic"), Some(Json::Bool(true))),
                })
                .collect()
        })
        .unwrap_or_default()
}

// the saved lessons whose note went into the thinking on this reply: (lesson id, step)
fn jasosa_notes(v: &Json) -> Vec<(String, Option<u64>)> {
    v.get("strata_jasosa")
        .and_then(|j| j.get("notes"))
        .and_then(|n| n.as_arr())
        .map(|a| {
            a.iter()
                .filter_map(|n| {
                    let id = n.get("lesson").and_then(|x| x.as_str())?.to_string();
                    let step = n.get("step").and_then(|x| x.as_f64()).filter(|s| *s >= 0.0).map(|s| s as u64);
                    Some((id, step))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamError {
    Cancelled,
    Failed(String),
    // the server could not be reached, or the stream broke before the answer's end: the server stopped or went away,
    // not an answer it gave (an error it answered is Failed)
    Lost(String),
}

// the id strata_resume takes: what the server makes (hex), at most 64 letters, digits, - or _
pub fn resume_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

// The fields a request gets to go on with an answer the server stopped in: strata_resume with the id of the request
// that began it (None: the server gave none; "none" makes the server go on from the text alone) and the thinking and
// text already written. The server sends that text again first, then the rest. Any server but BadPolyStrata ignores
// the field and answers from the start.
pub fn resume_fields(req: &mut Json, id: Option<&str>, think: &str, content: &str) {
    if let Json::Obj(kv) = req {
        kv.retain(|(k, _)| k != "strata_resume");
        let id = id.filter(|i| resume_id_ok(i)).unwrap_or("none");
        kv.push(("strata_resume".to_string(), Json::obj(vec![("id", Json::str(id)), ("reasoning", Json::str(think)), ("content", Json::str(content))])));
    }
}

// The server answers again: GET /health says 200 (and BadPolyStrata's "loaded" is not false: the model is in memory).
// A server with no /health (404) is up when /v1/models answers.
pub fn healthy(ep: &Endpoint) -> bool {
    let get = |path: &str| -> Option<(u16, String)> {
        let r = http::request(ep, "GET", path, None, Arc::new(AtomicBool::new(false))).ok()?;
        let status = r.status;
        Some((status, r.text().unwrap_or_default()))
    };
    match get("/health") {
        Some((200, body)) => !matches!(json::parse(&body).ok().and_then(|v| v.get("loaded").cloned()), Some(Json::Bool(false))),
        Some((404, _)) => matches!(get("/v1/models"), Some((200, _))),
        _ => false,
    }
}

// Thinking that reached the wrong field. Servers split a reply into reasoning_content and content
// with a parser picked from the chat template; when the parser does not know the model's markers:
// - the closing marker shows up inside reasoning_content and the answer keeps coming there,
//   so the answer would be shown as thinking (grey)
// - or nothing is split and the thinking comes in content, wrapped in <think>...</think>.
// Split moves the text back where it belongs. A marker can be cut between two pieces, so a tail
// that could be the start of one is held until the next piece.
const OPEN: [&str; 4] = ["<think>", "<thinking>", "<seed:think>", "\u{25c1}think\u{25b7}"];
const CLOSE: [&str; 4] = ["</think>", "</thinking>", "</seed:think>", "\u{25c1}/think\u{25b7}"];

#[derive(Default)]
pub struct Split {
    closed: bool,      // a closing marker was seen: what follows is answer
    held: String,      // thinking held back: it may end with the start of a closing marker
    start: String,     // the first content, held while it may still begin with an opening marker
    started: bool,     // content is passing through
    in_tag: bool,      // content opened with an opening marker: thinking until its closing marker
    after_close: bool, // just after a closing marker: drop the line breaks that follow it
}

// the first closing marker in s: where it starts and where it ends
fn find_close(s: &str) -> Option<(usize, usize)> {
    CLOSE.iter().filter_map(|m| s.find(m).map(|i| (i, i + m.len()))).min()
}

// how many bytes at the end of s could be the start of a closing marker
fn tail_len(s: &str) -> usize {
    let mut best = 0;
    for m in CLOSE {
        for n in 1..m.len() {
            if m.is_char_boundary(n) && s.ends_with(&m[..n]) {
                best = best.max(n);
            }
        }
    }
    best
}

impl Split {
    pub fn feed(&mut self, d: Delta) -> Vec<Delta> {
        let mut out = Vec::new();
        match d {
            Delta::Reasoning(t) if self.closed => self.answer(t, &mut out),
            Delta::Reasoning(t) => {
                self.held.push_str(&t);
                self.think(&mut out);
            }
            Delta::Content(t) if self.in_tag => {
                self.held.push_str(&t);
                self.think(&mut out);
            }
            Delta::Content(t) if self.started => self.answer(t, &mut out),
            Delta::Content(t) => {
                self.start.push_str(&t);
                let lead = self.start.trim_start();
                if let Some(m) = OPEN.iter().find(|m| lead.starts_with(**m)) {
                    // thinking written in the answer: it goes to reasoning until it closes
                    let rest = lead[m.len()..].trim_start_matches(['\n', '\r']).to_string();
                    self.start.clear();
                    self.in_tag = true;
                    self.held.push_str(&rest);
                    self.think(&mut out);
                } else if lead.is_empty() || OPEN.iter().any(|m| m.starts_with(lead)) {
                    // it can still turn out to be an opening marker
                } else {
                    let t = std::mem::take(&mut self.start);
                    self.started = true;
                    self.answer(t, &mut out);
                }
            }
            other => {
                self.flush(&mut out);
                out.push(other);
            }
        }
        out
    }

    // what is still held, as what it was: at the end of the answer or before a tool call
    pub fn flush(&mut self, out: &mut Vec<Delta>) {
        if !self.held.is_empty() {
            let t = std::mem::take(&mut self.held);
            if self.closed {
                self.answer(t, out);
            } else {
                out.push(Delta::Reasoning(t));
            }
        }
        if !self.start.is_empty() {
            let t = std::mem::take(&mut self.start);
            self.started = true;
            self.answer(t, out);
        }
    }

    fn think(&mut self, out: &mut Vec<Delta>) {
        if let Some((a, b)) = find_close(&self.held) {
            let before = self.held[..a].to_string();
            let after = self.held[b..].to_string();
            self.held.clear();
            if !before.is_empty() {
                out.push(Delta::Reasoning(before));
            }
            self.closed = true;
            self.in_tag = false;
            self.started = true;
            self.after_close = true;
            self.answer(after, out);
            return;
        }
        let cut = self.held.len() - tail_len(&self.held);
        if cut > 0 {
            let t: String = self.held.drain(..cut).collect();
            out.push(Delta::Reasoning(t));
        }
    }

    fn answer(&mut self, t: String, out: &mut Vec<Delta>) {
        let t = if self.after_close { t.trim_start_matches(['\n', '\r']).to_string() } else { t };
        if t.is_empty() {
            return;
        }
        self.after_close = false;
        out.push(Delta::Content(t));
    }
}

// The answer of a reply. Some servers send the whole reply as thinking when the template's markers
// are not what the model writes, and content stays empty: then the thinking is the answer. Not when
// the reply was cut by the length limit, where it really stopped in the middle of thinking.
pub fn reply_text(content: &str, think: &str, finish: Option<&str>) -> String {
    if content.trim().is_empty() && !think.trim().is_empty() && finish != Some("length") {
        return think.trim().to_string();
    }
    content.to_string()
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
        Err(e) => return Err(Lost(format!("cannot reach {}: {}", ep.host(), e))),
    };
    if r.status != 200 {
        let status = r.status;
        let text = r.text().unwrap_or_default();
        return Err(Failed(error_text(status, &text)));
    }
    let mut finished = false;
    let mut split = Split::default();
    loop {
        let ev = match http::next_event(&mut r.body) {
            Ok(Some(ev)) => ev,
            Ok(None) => break,
            Err(e) if http::is_cancelled(&e) => return Err(Cancelled),
            Err(e) => return Err(Lost(format!("stream broke: {}", e))),
        };
        if ev.trim() == "[DONE]" {
            break;
        }
        for d in parse_chunk(&ev).map_err(Failed)?.into_iter().flat_map(|d| split.feed(d)) {
            if matches!(d, Delta::Done { .. }) {
                finished = true;
            }
            if !on(d) {
                return Ok(());
            }
        }
    }
    let mut rest = Vec::new();
    split.flush(&mut rest);
    for d in rest {
        if !on(d) {
            return Ok(());
        }
    }
    if !finished {
        // the stream ended without a finish reason: still close the answer for the caller
        on(Delta::Done { finish: None, stats: Stats::default() });
    }
    Ok(())
}
