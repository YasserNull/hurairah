use hurairah::api::{healthy, resume_fields, resume_id_ok, Resumed, chat_request, chat_request_tools, chat_stream, chat_stream_ctl, parse_chunk, reply_text, Split, parse_erase, parse_models, parse_props, parse_stats, pick_model, Props, Delta, Model, Stats, StreamError};
use hurairah::http::Endpoint;
use hurairah::json::{self, Json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;

#[test]
fn models_polystrata_and_llama() {
    // PolyStrata: the loaded model, its alias, and its thinking levels
    let ps = r#"{"object":"list","data":[{"id":"qwen4","object":"model","supported_reasoning_efforts":["none","low","medium","high","xhigh"]},{"id":"q","alias_of":"qwen4","supported_reasoning_efforts":["none","low"]}]}"#;
    let m = parse_models(ps).unwrap();
    assert_eq!(m[0], Model { id: "qwen4".into(), efforts: vec!["none".into(), "low".into(), "medium".into(), "high".into(), "xhigh".into()], loaded: true, alias: false, ctx: None, vision: false });
    assert!(m[1].alias);
    assert_eq!(m.len(), 2);
    // llama-server: no levels
    let ll = r#"{"models":[{"name":"x.gguf"}],"object":"list","data":[{"id":"x.gguf","object":"model","owned_by":"llamacpp","meta":{"n_ctx_train":4096}}]}"#;
    assert_eq!(parse_models(ll).unwrap(), vec![Model { id: "x.gguf".into(), efforts: vec![], loaded: true, alias: false, ctx: None, vision: false }]);
    assert!(parse_models("{}").is_err());
}

#[test]
fn request_body() {
    let msgs = vec![Json::obj(vec![("role", Json::str("user")), ("content", Json::str("hi"))])];
    assert_eq!(
        chat_request("m", &msgs, Some("high")).dump(),
        r#"{"model":"m","messages":[{"role":"user","content":"hi"}],"stream":true,"return_progress":true,"reasoning_effort":"high"}"#
    );
    assert!(!chat_request("m", &msgs, None).dump().contains("reasoning_effort"));
}

#[test]
fn chunks() {
    assert_eq!(parse_chunk(r#"{"choices":[{"index":0,"delta":{"role":"assistant","content":""}}]}"#).unwrap(), vec![]);
    assert_eq!(parse_chunk(r#"{"choices":[{"delta":{"reasoning_content":"hmm"},"finish_reason":null}]}"#).unwrap(), vec![Delta::Reasoning("hmm".into())]);
    assert_eq!(parse_chunk(r#"{"choices":[{"delta":{"reasoning":"r"}}]}"#).unwrap(), vec![Delta::Reasoning("r".into())]);
    assert_eq!(parse_chunk(r#"{"choices":[{"delta":{"content":"ok"}}]}"#).unwrap(), vec![Delta::Content("ok".into())]);
    // PolyStrata's last chunk: usage and llama.cpp-style timings ride on the finish chunk
    assert_eq!(
        parse_chunk(r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"completion_tokens":12},"timings":{"predicted_per_second":55.5}}"#).unwrap(),
        vec![Delta::Done { finish: Some("stop".into()), stats: Stats { tokens: Some(12), write_per_s: Some(55.5), ..Default::default() } }]
    );
    assert_eq!(
        parse_chunk(r#"{"choices":[{"delta":{},"finish_reason":"length"}],"usage":{"prompt_tokens":30,"completion_tokens":5}}"#).unwrap(),
        vec![Delta::Done { finish: Some("length".into()), stats: Stats { prompt: Some(30), tokens: Some(5), ..Default::default() } }]
    );
    // llama-server without stream_options: timings only
    assert_eq!(
        parse_chunk(r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"timings":{"cache_n":100,"prompt_n":20,"predicted_n":7,"predicted_per_second":40.0}}"#).unwrap(),
        vec![Delta::Done { finish: Some("stop".into()), stats: Stats { prompt: Some(120), cached: Some(100), tokens: Some(7), write_per_s: Some(40.0), ..Default::default() } }]
    );
    // PolyStrata's whole finish chunk: usage with cached_tokens, timings in llama.cpp's names
    let polystrata = r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":1200,"completion_tokens":300,"total_tokens":1500,"prompt_tokens_details":{"cached_tokens":200}},"timings":{"cache_n":200,"prompt_n":1000,"prompt_ms":1250.0,"prompt_per_second":800.0,"predicted_n":300,"predicted_ms":7500.0,"predicted_per_second":40.0}}"#;
    let s = Stats { prompt: Some(1200), cached: Some(200), prompt_ms: Some(1250.0), read_per_s: Some(800.0), tokens: Some(300), write_ms: Some(7500.0), write_per_s: Some(40.0), ..Default::default() };
    assert_eq!(s.read(), Some(1000));
    assert_eq!(parse_chunk(polystrata).unwrap(), vec![Delta::Done { finish: Some("stop".into()), stats: s }]);
    // usage alone: the cached part comes from prompt_tokens_details; a null speed is no speed
    assert_eq!(
        parse_stats(&json::parse(r#"{"usage":{"prompt_tokens":50,"prompt_tokens_details":{"cached_tokens":40}},"timings":{"prompt_per_second":null}}"#).unwrap()),
        Stats { prompt: Some(50), cached: Some(40), ..Default::default() }
    );
    // prompt progress, as both servers send it when asked; an empty one is nothing
    assert_eq!(
        parse_chunk(r#"{"choices":[{"delta":{}}],"prompt_progress":{"total":4000,"cache":1000,"processed":2500,"time_ms":900}}"#).unwrap(),
        vec![Delta::Progress { processed: 2500, total: 4000, cache: 1000, ms: 900 }]
    );
    assert_eq!(parse_chunk(r#"{"choices":[],"prompt_progress":{"processed":10}}"#).unwrap(), vec![]);
    assert!(parse_chunk(r#"{"error":{"message":"context full"}}"#).unwrap_err().contains("context full"));
}

fn fake(reply: &'static str) -> (Endpoint, thread::JoinHandle<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut got = Vec::new();
        let mut b = [0u8; 65536];
        loop {
            let n = s.read(&mut b).unwrap();
            got.extend_from_slice(&b[..n]);
            let t = String::from_utf8_lossy(&got).to_string();
            if let Some(i) = t.find("\r\n\r\n") {
                let len: usize = t.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map(|v| v.parse().unwrap()).unwrap_or(0);
                if got.len() >= i + 4 + len { break; }
            }
            if n == 0 { break; }
        }
        s.write_all(reply.as_bytes()).unwrap();
        String::from_utf8_lossy(&got).to_string()
    });
    (Endpoint { ip: "127.0.0.1".into(), port, key: None }, h)
}

#[test]
fn stream_end_to_end_chunked() {
    let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n: ping\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"هريرة\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let reply: &'static str = Box::leak(format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
        sse.len(), sse
    ).into_boxed_str());
    let (ep, h) = fake(reply);
    let req = chat_request("m", &[], Some("low"));
    let mut got = vec![];
    chat_stream(&ep, &req, Arc::new(AtomicBool::new(false)), |d| got.push(d)).unwrap();
    assert_eq!(got, vec![
        Delta::Reasoning("think".into()),
        Delta::Content("هريرة".into()),
        Delta::Done { finish: Some("stop".into()), stats: Stats::default() },
    ]);
    let sent = h.join().unwrap();
    let body = &sent[sent.find("\r\n\r\n").unwrap() + 4..];
    assert_eq!(json::parse(body).unwrap(), req);
}

#[test]
fn stream_http_error_and_missing_finish() {
    let (ep, _h) = fake("HTTP/1.1 400 Bad Request\r\nContent-Length: 39\r\n\r\n{\"error\":{\"message\":\"model not found\"}}");
    let e = chat_stream(&ep, &chat_request("m", &[], None), Arc::new(AtomicBool::new(false)), |_| {}).unwrap_err();
    assert_eq!(e, StreamError::Failed("server answered 400: model not found".into()));

    let (ep, _h) = fake("HTTP/1.1 200 OK\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n");
    let mut got = vec![];
    chat_stream(&ep, &chat_request("m", &[], None), Arc::new(AtomicBool::new(false)), |d| got.push(d)).unwrap();
    assert_eq!(got.last(), Some(&Delta::Done { finish: None, stats: Stats::default() }));
}

#[test]
fn cancelled_before_start() {
    let (ep, _h) = fake("HTTP/1.1 200 OK\r\n\r\n");
    let e = chat_stream(&ep, &chat_request("m", &[], None), Arc::new(AtomicBool::new(true)), |_| {}).unwrap_err();
    assert_eq!(e, StreamError::Cancelled);
}

#[test]
fn props_both_servers() {
    // llama-server
    let p = r#"{"default_generation_settings":{"n_ctx":8192,"params":{}},"modalities":{"vision":false},"build_info":"b9000-abc","chat_template_caps":{"supports_tools":true,"reasoning_effort_levels":["low","medium","high"],"reasoning_effort_rejected":[]}}"#;
    assert_eq!(parse_props(p), Props { levels: vec!["none".into(), "low".into(), "medium".into(), "high".into()], ctx: Some(8192), vision: false, build: Some("b9000-abc".into()), template: None, jasosa: None });
    assert_eq!(parse_props(r#"{"chat_template_caps":{"reasoning_effort_levels":["none","high"]}}"#).levels, vec!["none", "high"]);
    // PolyStrata: capability flags only, no levels
    let p = r#"{"default_generation_settings":{"n_ctx":32768},"chat_template_caps":{"supports_tools":true},"modalities":{"vision":true},"build_info":"PolyStrata 0.1.66"}"#;
    assert_eq!(parse_props(p), Props { levels: vec![], ctx: Some(32768), vision: true, build: Some("PolyStrata 0.1.66".into()), template: None, jasosa: None });
    assert!(parse_props(r#"{"chat_template_caps":{"reasoning_effort_levels":[]}}"#).levels.is_empty());
    // BadPolyStrata with jasosa names the model its note records are for
    assert_eq!(parse_props(r#"{"strata_jasosa":{"model":"00000000deadbeef"}}"#).jasosa.as_deref(), Some("00000000deadbeef"));
    assert_eq!(parse_props(r#"{"strata_jasosa":{"model":"../x"}}"#).jasosa, None);
    assert_eq!(parse_props("not json"), Props::default());
}

#[test]
fn model_context_and_vision() {
    let ps = r#"{"data":[{"id":"spark","context_length":32768,"max_model_len":32768,"architecture":{"input_modalities":["text","image"]}}]}"#;
    let m = &parse_models(ps).unwrap()[0];
    assert_eq!((m.ctx, m.vision), (Some(32768), true));
    let ll = r#"{"data":[{"id":"x","meta":{"n_ctx":4096,"n_ctx_train":131072}}]}"#;
    assert_eq!(parse_models(ll).unwrap()[0].ctx, Some(4096));
}

#[test]
fn picks_the_loaded_model() {
    // PolyStrata with switch_on_request: an unloaded preset first, then the loaded model and its alias
    let list = r#"{"data":[{"id":"q","alias_of":"spark","status":{"value":"loaded"}},{"id":"other","status":{"value":"unloaded"}},{"id":"spark","status":{"value":"loaded"}}]}"#;
    let m = parse_models(list).unwrap();
    assert_eq!(pick_model(&m, None).unwrap().id, "spark");
    assert_eq!(pick_model(&m, Some("other")).unwrap().id, "other");
    let custom = pick_model(&m, Some("not-listed")).unwrap();
    assert_eq!((custom.id.as_str(), custom.efforts.len()), ("not-listed", 0));
    // nothing loaded: the first real model, which loads on use
    let m = parse_models(r#"{"data":[{"id":"a","status":{"value":"unloaded"}},{"id":"b","status":{"value":"unloaded"}}]}"#).unwrap();
    assert_eq!(pick_model(&m, None).unwrap().id, "a");
    assert!(pick_model(&[], None).is_none());
}

#[test]
fn props_template() {
    let p = parse_props(r#"{"chat_template":"{% for m in messages %}<tool_call>{% endfor %}"}"#);
    assert_eq!(p.template.as_deref(), Some("{% for m in messages %}<tool_call>{% endfor %}"));
    assert_eq!(parse_props(r#"{"chat_template":""}"#).template, None);
}

#[test]
fn tools_in_the_request() {
    let tools = Json::Arr(vec![json::parse(r#"{"type":"function","function":{"name":"search","parameters":{"type":"object"}}}"#).unwrap()]);
    let r = chat_request_tools("m", &[], None, Some(&tools));
    assert_eq!(r.get("tools"), Some(&tools));
    // no tools, or an empty list: no "tools" key, so a server without tool support is not upset
    assert!(chat_request_tools("m", &[], None, None).get("tools").is_none());
    assert!(chat_request_tools("m", &[], None, Some(&Json::Arr(vec![]))).get("tools").is_none());
    assert_eq!(chat_request("m", &[], None), chat_request_tools("m", &[], None, None));
}

#[test]
fn streamed_tool_calls() {
    // the first piece names the call, the rest add to its arguments (llama-server and PolyStrata both stream this way)
    let a = parse_chunk(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"search","arguments":""}}]}}]}"#).unwrap();
    assert_eq!(a, vec![Delta::ToolCall { index: 0, id: Some("call_1".into()), name: Some("search".into()), args: "".into() }]);
    let b = parse_chunk(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"query\":"}}]}}]}"#).unwrap();
    assert_eq!(b, vec![Delta::ToolCall { index: 0, id: None, name: None, args: "{\"query\":".into() }]);
    let c = parse_chunk(r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"call_2","function":{"name":"command","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#).unwrap();
    assert_eq!(c[0], Delta::ToolCall { index: 1, id: Some("call_2".into()), name: Some("command".into()), args: "{}".into() });
    assert!(matches!(&c[1], Delta::Done { finish: Some(f), .. } if f == "tool_calls"));
}

#[test]
fn stream_stops_early() {
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let reply: &'static str = Box::leak(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{}", sse.len(), sse).into_boxed_str());
    let (ep, h) = fake(reply);
    let mut got = vec![];
    // false after the first piece: nothing more comes, and no Done is made up
    chat_stream_ctl(&ep, &chat_request("m", &[], None), Arc::new(AtomicBool::new(false)), |d| {
        got.push(d);
        false
    })
    .unwrap();
    assert_eq!(got, vec![Delta::Content("a".into())]);
    h.join().unwrap();
}

// joins what a run of pieces turns into: reasoning text, answer text
fn split_all(pieces: Vec<Delta>) -> (String, String) {
    let mut s = Split::default();
    let mut out = vec![];
    for p in pieces {
        out.extend(s.feed(p));
    }
    s.flush(&mut out);
    let (mut think, mut text) = (String::new(), String::new());
    for d in out {
        match d {
            Delta::Reasoning(t) => think.push_str(&t),
            Delta::Content(t) => text.push_str(&t),
            _ => {}
        }
    }
    (think, text)
}

#[test]
fn answer_inside_reasoning_is_moved_out() {
    // the bug: the server's parser missed the end of thinking, so the answer came as reasoning (shown grey)
    let r = |s: &str| Delta::Reasoning(s.into());
    let (think, text) = split_all(vec![r("let me see"), r(" </th"), r("ink>\n\nParis is"), r(" the capital.")]);
    assert_eq!(think, "let me see ");
    assert_eq!(text, "Paris is the capital.");
    // a plain reply is left alone, even with a "<" in it
    let (think, text) = split_all(vec![r("a < b"), Delta::Content("yes".into())]);
    assert_eq!((think.as_str(), text.as_str()), ("a < b", "yes"));
}

#[test]
fn thinking_inside_content_is_moved_out() {
    // no reasoning parser on the server: the thinking comes in content between tags
    let c = |s: &str| Delta::Content(s.into());
    let (think, text) = split_all(vec![c("<thi"), c("nk>\nhmm"), c("</think>\n"), c("Hello")]);
    assert_eq!((think.as_str(), text.as_str()), ("hmm", "Hello"));
    // content that only starts like a tag
    let (think, text) = split_all(vec![c("<b>bold</b>")]);
    assert_eq!((think.as_str(), text.as_str()), ("", "<b>bold</b>"));
    // held text comes out before the end of the answer
    let mut s = Split::default();
    assert!(s.feed(c("<th")).is_empty());
    let out = s.feed(Delta::Done { finish: Some("stop".into()), stats: Stats::default() });
    assert_eq!(out[0], Delta::Content("<th".into()));
    assert!(matches!(out[1], Delta::Done { .. }));
}

#[test]
fn thinking_only_reply_is_the_answer() {
    assert_eq!(reply_text("", "The answer is 4.", Some("stop")), "The answer is 4.");
    assert_eq!(reply_text("4", "thinking", Some("stop")), "4");
    // cut by the length limit in the middle of thinking: no answer
    assert_eq!(reply_text("", "still thinking", Some("length")), "");
}

#[test]
fn stream_moves_answer_out_of_reasoning() {
    let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"ok</think>\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Hi there\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let reply: &'static str = Box::leak(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{}", sse.len(), sse).into_boxed_str());
    let (ep, h) = fake(reply);
    let mut got = vec![];
    chat_stream(&ep, &chat_request("m", &[], None), Arc::new(AtomicBool::new(false)), |d| got.push(d)).unwrap();
    assert_eq!(got[0], Delta::Reasoning("ok".into()));
    assert_eq!(got[1], Delta::Content("Hi there".into()));
    h.join().unwrap();
}

#[test]
fn strata_repeat_on_the_last_chunk_is_read() {
    let v = hurairah::json::parse(r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"strata_repeat":[
        {"guard":"exact","kind":"answer","at":812,"repeated":"The quick fox.","action":"went back","period":74,"banned":32,"banned_text":" "},
        {"guard":"idea","kind":"thinking","at":1500,"repeated":"maybe the cache","action":"took the thinking back"},
        {"guard":"exact"}]}"#).unwrap();
    let s = hurairah::api::parse_stats(&v);
    assert_eq!(s.repeats.len(), 2);
    assert_eq!(s.repeats[0].label(), "text in the answer");
    assert_eq!((s.repeats[0].at, s.repeats[0].period, s.repeats[0].banned.as_deref()), (812, Some(74), Some(" ")));
    assert_eq!(s.repeats[1].label(), "idea in the thinking");
    assert_eq!(s.repeats[1].period, None);
    // other servers send none
    let none = hurairah::json::parse(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#).unwrap();
    assert!(hurairah::api::parse_stats(&none).repeats.is_empty());
}


#[test]
fn the_engines_own_loop_guard_is_named_apart() {
    let v = hurairah::json::parse(r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"strata_repeat":[
        {"guard":"engine","kind":"answer","at":40,"repeated":"again","action":"went back 7 tokens","period":4,"semantic":false},
        {"guard":"engine","kind":"thinking","at":90,"repeated":"x","action":"barred","period":64,"semantic":true}]}"#).unwrap();
    let s = hurairah::api::parse_stats(&v);
    assert_eq!(s.repeats[0].label(), "text in the answer (engine)");
    assert_eq!(s.repeats[1].label(), "idea in the thinking (engine)");
}

#[test]
fn erase_answer_like_llama_server() {
    // llama-server and BadPolyStrata answer POST /slots/0?action=erase the same way
    assert_eq!(parse_erase(r#"{"id_slot":0,"n_erased":12002}"#), Ok(12002));
    assert_eq!(parse_erase(r#"{"id_slot":0,"n_erased":0,"n_bytes":0}"#), Ok(0));
    assert!(parse_erase(r#"{"error":{"message":"no"}}"#).is_err());
    assert!(parse_erase("not json").is_err());
}

#[test]
fn a_pin_answer_says_how_many_tokens_were_pinned() {
    use hurairah::api::{parse_pin, pin_request};
    use hurairah::json::Json;
    assert_eq!(parse_pin(r#"{"strata_pin":{"tokens":900},"usage":{"prompt_tokens":901}}"#), Ok(900));
    assert_eq!(parse_pin(r#"{"usage":{"prompt_tokens":901}}"#), Ok(901));
    assert!(parse_pin(r#"{"usage":{"prompt_tokens":0}}"#).is_err());
    assert!(parse_pin("not json").is_err());
    let r = pin_request("m", &[], &Json::Arr(vec![]), "p");
    assert_eq!(r.get("stream"), Some(&Json::Bool(false)));
    assert_eq!(r.get("max_tokens").and_then(|n| n.as_f64()), Some(0.0));
    assert!(r.get("return_progress").is_none());
    assert_eq!(r.get("strata_pin").and_then(|p| p.get("name")).and_then(|n| n.as_str()), Some("p"));
}

#[test]
fn resume_chunks() {
    // BadPolyStrata's first chunk names the request; a resumed answer's says what the server went on from
    let c = parse_chunk(r#"{"choices":[{"delta":{"role":"assistant","content":""}}],"strata_resume_id":"ab12cd"}"#).unwrap();
    assert_eq!(c, vec![Delta::ResumeId("ab12cd".into())]);
    let c = parse_chunk(r#"{"choices":[{"delta":{"reasoning_content":"so"}}],"strata_resume":{"ok":true,"record":true,"checkpoint_tokens":900,"read_again":12}}"#).unwrap();
    assert_eq!(c, vec![Delta::Resumed(Resumed { ok: true, record: true, checkpoint: 900, read_again: 12 }), Delta::Reasoning("so".into())]);
    assert_eq!(parse_chunk(r#"{"strata_resume":{"ok":false,"record":false,"checkpoint_tokens":0,"read_again":0}}"#).unwrap(), vec![Delta::Resumed(Resumed::default())]);
    // an id that is not the server's kind is not taken
    assert!(parse_chunk(r#"{"strata_resume_id":"../x"}"#).unwrap().is_empty());
    assert!(resume_id_ok("0f9a_B-1") && !resume_id_ok("") && !resume_id_ok("a b") && !resume_id_ok(&"a".repeat(65)));
}

#[test]
fn resume_request_fields() {
    let mut req = chat_request("m", &[], None);
    resume_fields(&mut req, Some("ab12"), "thinking so far", "text");
    resume_fields(&mut req, Some("cd34"), "thinking so far, more", "text and more");
    let r = req.get("strata_resume").unwrap();
    assert_eq!(r.get("id").and_then(|x| x.as_str()), Some("cd34"));
    assert_eq!(r.get("reasoning").and_then(|x| x.as_str()), Some("thinking so far, more"));
    assert_eq!(r.get("content").and_then(|x| x.as_str()), Some("text and more"));
    assert_eq!(req.dump().matches("strata_resume").count(), 1);
    // no id from the server: it goes on from the text alone
    resume_fields(&mut req, None, "", "x");
    assert_eq!(req.get("strata_resume").and_then(|r| r.get("id")).and_then(|x| x.as_str()), Some("none"));
}

#[test]
fn lost_server() {
    // nothing listens: the server is gone, not an answer it gave
    let port = { TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() };
    let ep = Endpoint { ip: "127.0.0.1".into(), port, key: None };
    let e = chat_stream(&ep, &chat_request("m", &[], None), Arc::new(AtomicBool::new(false)), |_| {}).unwrap_err();
    assert!(matches!(e, StreamError::Lost(ref t) if t.starts_with("cannot reach")), "{:?}", e);
    assert!(!healthy(&ep));
}

#[test]
fn health_check() {
    let (ep, _h) = fake("HTTP/1.1 200 OK\r\nContent-Length: 29\r\n\r\n{\"status\":\"ok\",\"loaded\":true}");
    assert!(healthy(&ep));
    // the model still loading
    let (ep, _h) = fake("HTTP/1.1 200 OK\r\nContent-Length: 30\r\n\r\n{\"status\":\"ok\",\"loaded\":false}");
    assert!(!healthy(&ep));
    let (ep, _h) = fake("HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\n\r\n{}");
    assert!(!healthy(&ep));
}
