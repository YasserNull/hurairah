use hurairah::api::{chat_request, chat_stream, parse_chunk, parse_models, parse_props, pick_model, Props, Delta, Model, StreamError};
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
        r#"{"model":"m","messages":[{"role":"user","content":"hi"}],"stream":true,"reasoning_effort":"high"}"#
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
        vec![Delta::Done { finish: Some("stop".into()), prompt: None, tokens: Some(12), tok_per_s: Some(55.5) }]
    );
    assert_eq!(
        parse_chunk(r#"{"choices":[{"delta":{},"finish_reason":"length"}],"usage":{"prompt_tokens":30,"completion_tokens":5}}"#).unwrap(),
        vec![Delta::Done { finish: Some("length".into()), prompt: Some(30), tokens: Some(5), tok_per_s: None }]
    );
    // llama-server without stream_options: timings only
    assert_eq!(
        parse_chunk(r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"timings":{"cache_n":100,"prompt_n":20,"predicted_n":7,"predicted_per_second":40.0}}"#).unwrap(),
        vec![Delta::Done { finish: Some("stop".into()), prompt: Some(120), tokens: Some(7), tok_per_s: Some(40.0) }]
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
        Delta::Done { finish: Some("stop".into()), prompt: None, tokens: None, tok_per_s: None },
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
    assert_eq!(got.last(), Some(&Delta::Done { finish: None, prompt: None, tokens: None, tok_per_s: None }));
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
    assert_eq!(parse_props(p), Props { levels: vec!["none".into(), "low".into(), "medium".into(), "high".into()], ctx: Some(8192), vision: false, build: Some("b9000-abc".into()) });
    assert_eq!(parse_props(r#"{"chat_template_caps":{"reasoning_effort_levels":["none","high"]}}"#).levels, vec!["none", "high"]);
    // PolyStrata: capability flags only, no levels
    let p = r#"{"default_generation_settings":{"n_ctx":32768},"chat_template_caps":{"supports_tools":true},"modalities":{"vision":true},"build_info":"PolyStrata 0.1.66"}"#;
    assert_eq!(parse_props(p), Props { levels: vec![], ctx: Some(32768), vision: true, build: Some("PolyStrata 0.1.66".into()) });
    assert!(parse_props(r#"{"chat_template_caps":{"reasoning_effort_levels":[]}}"#).levels.is_empty());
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
