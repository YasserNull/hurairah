// The whole program against a fake server: the model asks for a tool, hurairah runs it and sends
// the result back, and the model answers. Lines are piped in, so there is no terminal.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

type Route = Box<dyn Fn(&str, &str, usize) -> String + Send>;

// a fake server: route(path, body, n) gives the reply, n counts the chat requests; keeps chat bodies
fn server(route: Route) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let mut s = match s {
                Ok(s) => s,
                Err(_) => return,
            };
            let mut buf = Vec::new();
            let mut b = [0u8; 65536];
            let (path, body) = loop {
                let n = s.read(&mut b).unwrap_or(0);
                buf.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = t.find("\r\n\r\n") {
                    let len: usize = t.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        let path = t.split_whitespace().nth(1).unwrap_or("").to_string();
                        break (path, t[i + 4..].to_string());
                    }
                }
                if n == 0 {
                    break (String::new(), String::new());
                }
            };
            let n = if path.starts_with("/v1/chat") {
                let mut g = g.lock().unwrap();
                g.push(body.clone());
                g.len()
            } else {
                0
            };
            let _ = s.write_all(route(&path, &body, n).as_bytes());
        }
    });
    (port, got)
}

fn http(status: &str, ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", status, ctype, body.len(), body)
}

fn sse(events: &[String]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {}\n\n", e));
    }
    body.push_str("data: [DONE]\n\n");
    http("200 OK", "text/event-stream", &body)
}

fn content(t: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{"content":{}}}}}]}}"#, hurairah::json::Json::str(t).dump())
}

fn done(why: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{}"}}]}}"#, why)
}

fn models_and_props(path: &str, template: &str) -> Option<String> {
    if path.starts_with("/v1/models") {
        return Some(http("200 OK", "application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#));
    }
    if path.starts_with("/props") {
        let p = format!(r#"{{"chat_template":{}}}"#, hurairah::json::Json::str(template).dump());
        return Some(http("200 OK", "application/json", &p));
    }
    None
}

// runs hurairah with these lines on stdin; gives what it printed
fn run(port: u16, lines: &str) -> String {
    let home = std::env::temp_dir().join(format!("hurairah-agent-{}-{}", std::process::id(), port));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_hurairah"))
        .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
        .env("HURAIRAH_HOME", &home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&home);
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

const NATIVE: &str = "{% if tools %}{{ tools | tojson }}<tool_call>{\"name\": ...}</tool_call>{% endif %}";

#[test]
fn the_model_runs_a_command_by_itself() {
    // the user does not say "@command": the model decides, gets the output, then answers
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if n == 1 {
            let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"command\": \"echo hello-from-sh\"}"}}]}}]}"#;
            sse(&[call.to_string(), done("tool_calls")])
        } else {
            sse(&[content("The command printed hello-from-sh."), done("stop")])
        }
    }));
    let out = run(port, "/command auto\nwhat does echo print here?\n");
    assert!(out.contains("The command printed hello-from-sh."), "{}", out);
    assert!(out.contains("echo hello-from-sh"), "{}", out); // the line that shows the tool ran
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "{:?}", got);
    // the first request offers the tools and tells the model to use them
    assert!(got[0].contains(r#""tools":["#) && got[0].contains(r#""name":"command""#), "{}", got[0]);
    assert!(got[0].contains("call them yourself") || got[0].contains("yourself"), "{}", got[0]);
    // the second one carries the call and its output back
    assert!(got[1].contains(r#""role":"tool""#) && got[1].contains("hello-from-sh"), "{}", got[1]);
    assert!(got[1].contains(r#""tool_call_id":"c1""#), "{}", got[1]);
}

#[test]
fn a_model_without_tool_support_writes_call_lines() {
    // a template with no tools: the tools are described in the system note, the model writes a
    // CALL line, and the result comes back as a user message
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, "{{ messages }}<|im_start|>") {
            return r;
        }
        if n == 1 {
            sse(&[content("Let me check.\nCALL command {\"command\": \"echo text-mode-ok\"}\n"), done("stop")])
        } else {
            sse(&[content("It printed text-mode-ok."), done("stop")])
        }
    }));
    let out = run(port, "/command auto\nrun echo text-mode-ok\n");
    assert!(out.contains("It printed text-mode-ok."), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "{:?}", got);
    assert!(!got[0].contains(r#""tools":["#), "{}", got[0]);
    assert!(got[0].contains("CALL"), "{}", got[0]);
    assert!(got[1].contains("RESULT command") && got[1].contains("text-mode-ok"), "{}", got[1]);
}

#[test]
fn a_server_that_refuses_tools_falls_back_to_call_lines() {
    // llama-server without --jinja answers 500 when the request has tools
    let (port, got) = server(Box::new(|path, body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if body.contains(r#""tools":["#) {
            return http("500 Internal Server Error", "application/json", r#"{"error":{"message":"tools param requires --jinja flag"}}"#);
        }
        sse(&[content("Answered without tools."), done("stop")])
    }));
    let out = run(port, "hello\n");
    assert!(out.contains("Answered without tools."), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "{:?}", got);
    assert!(got[1].contains("CALL"), "{}", got[1]); // the retry describes the tools in text
}

#[test]
fn raw_tool_markup_from_the_server_still_runs() {
    // the server's parser missed the call and sent the model's markup as plain content
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if n == 1 {
            sse(&[content("<tool_call>\n{\"name\": \"command\", \"arguments\": {\"command\": \"echo raw-ok\"}}\n</tool_call>"), done("stop")])
        } else {
            sse(&[content("Raw markup worked."), done("stop")])
        }
    }));
    let out = run(port, "/command auto\ntry it\n");
    assert!(out.contains("Raw markup worked."), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 2, "{:?}", got);
    assert!(got[1].contains("raw-ok"), "{}", got[1]);
}

#[test]
fn an_off_tool_is_named_and_not_offered() {
    let (port, got) = server(Box::new(|path, _body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        sse(&[content("Search is off; /search on turns it on."), done("stop")])
    }));
    let out = run(port, "/search off\n@search what is llm\n");
    assert!(out.contains("Search is off"), "{}", out);
    let got = got.lock().unwrap();
    assert!(!got[0].contains(r#""name":"search""#), "{}", got[0]);
    assert!(got[0].contains("/search on"), "{}", got[0]);
}

#[test]
fn commands_are_declined_when_no_one_can_answer() {
    // piped input cannot answer "run?": the command is declined and the model is told so
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if n == 1 {
            let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"command\": \"echo should-not-run\"}"}}]}}]}"#;
            sse(&[call.to_string(), done("tool_calls")])
        } else {
            sse(&[content("ok, not run"), done("stop")])
        }
    }));
    let out = run(port, "/command on\nrun it\n");
    assert!(out.contains("ok, not run"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[1].contains("did not run") && got[1].contains("/command auto"), "{}", got[1]);
    assert!(!got[1].contains("should-not-run\\n"), "{}", got[1]);
}

#[test]
fn at_most_eight_tool_calls_per_message() {
    // a model that keeps calling: after 8 calls the tools are no longer offered and it must answer
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if body.contains(r#""tools":["#) {
            let call = format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"c{}","type":"function","function":{{"name":"todo","arguments":"{{\"items\": [\"step\"]}}"}}}}]}}}}]}}"#, n);
            sse(&[call, done("tool_calls")])
        } else {
            sse(&[content("final answer"), done("stop")])
        }
    }));
    // /steps off: only the call limit is tested here, not the steps that follow
    let out = run(port, "/steps off\ngo\n");
    assert!(out.contains("final answer"), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 9, "{}", got.len());
}

#[test]
fn a_model_that_calls_past_the_limit_ends_the_message() {
    // the model calls a tool even when no tools are offered: one refusal that says plainly that no tool runs
    // again, then the message ends (before, the refusal brought the same call back with no end)
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if n > 20 {
            return sse(&[content("runaway"), done("stop")]);
        }
        let call = format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"c{}","type":"function","function":{{"name":"todo","arguments":"{{\"items\": [\"step\"]}}"}}}}]}}}}]}}"#, n);
        sse(&[call, done("tool_calls")])
    }));
    let out = run(port, "/steps off\ngo\n");
    assert!(out.contains("this message ends here"), "{}", out);
    assert!(!out.contains("runaway"), "{}", out);
    let got = got.lock().unwrap();
    // 8 calls run, the 9th answer's call is refused, the 10th answer's call ends the message
    assert_eq!(got.len(), 10, "{}", got.len());
    assert!(!got[8].contains(r#""tools":["#), "{}", got[8]);
    assert!(got[8].contains("limit of 8 tool calls for this message is reached"), "{}", got[8]);
    assert!(got[9].contains("limit of 8 tool calls for this message is reached"), "{}", got[9]);
    assert!(!got[7].contains("limit of 8 tool calls"), "{}", got[7]);
}

#[test]
fn auto_approval_runs_commands_without_asking_and_off_asks_again() {
    let mk = || {
        server(Box::new(|path, _body, n| {
            if let Some(r) = models_and_props(path, NATIVE) {
                return r;
            }
            if n == 1 {
                let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"command\": \"echo approved-run\"}"}}]}}]}"#;
                sse(&[call.to_string(), done("tool_calls")])
            } else {
                sse(&[content("done"), done("stop")])
            }
        }))
    };
    // /command stays on (ask), /approval on: it runs with no question
    let (port, got) = mk();
    let out = run(port, "/approval on\nrun it\n");
    assert!(out.contains("auto approval on"), "{}", out);
    assert!(out.contains("Ran echo approved-run") || out.contains("echo approved-run"), "{}", out);
    assert!(got.lock().unwrap()[1].contains("approved-run\\n"), "{}", got.lock().unwrap()[1]);
    // off again: piped input cannot answer, so it is declined
    let (port, got) = mk();
    let out = run(port, "/approval on\n/approval off\nrun it\n");
    assert!(out.contains("auto approval off"), "{}", out);
    assert!(got.lock().unwrap()[1].contains("did not run"), "{}", got.lock().unwrap()[1]);
    // /command off still takes the tool away
    let (port, got) = mk();
    let _ = run(port, "/approval on\n/command off\nrun it\n");
    assert!(!got.lock().unwrap()[0].contains(r#""name":"command""#));
}

#[test]
fn jasosa_is_grey_where_the_engine_has_no_note_records() {
    // this server has no strata_jasosa: /jasosa says why, and the tool is neither offered nor named as off
    let (port, got) = server(Box::new(|path, _body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        sse(&[content("hi"), done("stop")])
    }));
    let out = run(port, "/jasosa on\nhello\n");
    assert!(out.contains("takes no note records"), "{}", out);
    let got = got.lock().unwrap();
    assert!(!got[0].contains("jasosa"), "{}", got[0]);
}

fn todo_call(id: &str, items: &str) -> String {
    let args = hurairah::json::Json::str(&format!("{{\"items\": {}}}", items)).dump();
    format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"{}","type":"function","function":{{"name":"todo","arguments":{}}}}}]}}}}]}}"#, id, args)
}

// the model writes a to-do list and a plan; then each open step goes to it as a turn of its own
fn steps_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[todo_call("t1", r#"[{"text": "part one"}, {"text": "part two"}, {"text": "part three"}]"#), done("tool_calls")]),
            2 => sse(&[content("The plan is ready."), done("stop")]),
            3 => sse(&[content("Wrote part one."), done("stop")]), // not marked done by the model
            4 => sse(&[todo_call("t2", r#"[{"text": "part one", "done": true}, {"text": "part two", "done": true}, {"text": "part three"}]"#), done("tool_calls")]),
            5 => sse(&[content("Wrote part two."), done("stop")]),
            _ => sse(&[content("Wrote part three."), done("stop")]),
        }
    }))
}

#[test]
fn steps_go_to_the_model_one_at_a_time() {
    let (port, got) = steps_server();
    let out = run(port, "make the thing\n");
    for l in ["· step 1/3: part one", "· step done: part one", "· step 2/3: part two", "· step 3/3: part three", "Wrote part three."] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    // part two was marked done by the model: hurairah does not say it closed it
    assert!(!out.contains("· step done: part two"), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 6, "{:?}", got.len());
    assert!(got[2].contains("Step 1 of 3 on the to-do list: part one") && got[2].contains("Do this step only"), "{}", got[2]);
    assert!(got[4].contains("Step 2 of 3"), "{}", got[4]);
    assert!(got[5].contains("Step 3 of 3"), "{}", got[5]);
}

#[test]
fn steps_off_leaves_the_list_to_the_model() {
    let (port, got) = steps_server();
    let out = run(port, "/steps off\nmake the thing\n");
    assert!(out.contains("The plan is ready.") && !out.contains("· step 1/3"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 2);
}
