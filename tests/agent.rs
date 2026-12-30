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
    // these tests were written when the advisor, auto approval and fission were off by default; every switch is on by
    // default now, so they start with those three off (a test turns one on itself)
    {
        let h: &std::path::Path = home.as_ref();
        let _ = std::fs::create_dir_all(h);
        if !h.join("settings").exists() {
            let _ = std::fs::write(h.join("settings"), "advisor off\napproval off\nfission off\n");
        }
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_hurairah"))
        .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
        .env("HURAIRAH_HOME", &home)
        // a folder of its own: never the repository the tests run in (the first message sets up a project there)
        .current_dir({
            let w = home.join("work");
            std::fs::create_dir_all(&w).unwrap();
            w
        })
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
fn a_turn_that_reaches_the_call_limit_goes_on_in_a_new_turn() {
    // a model that keeps calling: after N calls (/calls) the tools are no longer offered and it says where it is;
    // the work goes on in one new turn where the limit starts again, then the message ends
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if body.contains(r#""tools":["#) {
            let call = format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"c{}","type":"function","function":{{"name":"todo","arguments":"{{\"items\": [\"step {}\"]}}"}}}}]}}}}]}}"#, n, n);
            sse(&[call, done("tool_calls")])
        } else {
            sse(&[content(&format!("final answer {}", n)), done("stop")])
        }
    }));
    // /steps off: only the call limit is tested here, not the steps that follow
    let out = run(port, "/steps off\n/calls 8\ngo\n");
    assert!(out.contains("final answer"), "{}", out);
    assert_eq!(out.matches("going on in a new turn").count(), 1, "{}", out);
    let got = got.lock().unwrap();
    // 8 calls, the answer, the new turn's 8 calls, its answer
    assert_eq!(got.len(), 18, "{}", got.len());
    assert!(!got[8].contains(r#""tools":["#), "{}", got[8]);
    assert!(got[8].contains("limit of 8 tool calls for this turn is reached"), "{}", got[8]);
    assert!(got[9].contains(r#""tools":["#) && got[9].contains("The last turn reached the limit of 8 tool calls"), "{}", got[9]);
    assert!(!got[9].contains("for this turn is reached"), "{}", got[9]);
}

#[test]
fn the_call_limit_is_24_by_default() {
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if body.contains(r#""tools":["#) && !body.contains("The last turn reached") {
            let call = format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"c{}","type":"function","function":{{"name":"todo","arguments":"{{\"items\": [\"step {}\"]}}"}}}}]}}}}]}}"#, n, n);
            sse(&[call, done("tool_calls")])
        } else {
            sse(&[content(&format!("final answer {}", n)), done("stop")])
        }
    }));
    let out = run(port, "/steps off\n/calls\ngo\n");
    assert!(out.contains("calls 24: tool calls for one turn"), "{}", out);
    let got = got.lock().unwrap();
    // 24 calls, the answer the limit asks for, then the new turn answers at once
    assert_eq!(got.len(), 26, "{}", got.len());
    assert!(got[24].contains("limit of 24 tool calls for this turn is reached"), "{}", got[24]);
}

#[test]
fn a_model_that_calls_past_the_limit_ends_the_message() {
    // the model calls a tool even when no tools are offered: one refusal that says plainly that no tool runs
    // again, then the turn ends; the work goes on in one new turn, and the same again there ends the message
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if n > 40 {
            return sse(&[content("runaway"), done("stop")]);
        }
        let call = format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"c{}","type":"function","function":{{"name":"todo","arguments":"{{\"items\": [\"step {}\"]}}"}}}}]}}}}]}}"#, n, n);
        sse(&[call, done("tool_calls")])
    }));
    let out = run(port, "/steps off\n/calls 8\ngo\n");
    assert_eq!(out.matches("going on in a new turn").count(), 1, "{}", out);
    assert!(out.contains("this message ends here"), "{}", out);
    assert!(!out.contains("runaway"), "{}", out);
    let got = got.lock().unwrap();
    // each turn: 8 calls run, the 9th answer's call is refused, the 10th answer's call ends the turn
    assert_eq!(got.len(), 20, "{}", got.len());
    assert!(!got[8].contains(r#""tools":["#), "{}", got[8]);
    assert!(got[8].contains("limit of 8 tool calls for this turn is reached"), "{}", got[8]);
    assert!(got[9].contains("limit of 8 tool calls for this turn is reached"), "{}", got[9]);
    assert!(!got[7].contains("limit of 8 tool calls"), "{}", got[7]);
    assert!(got[10].contains(r#""tools":["#) && got[10].contains("The last turn reached the limit"), "{}", got[10]);
}

fn command_call(n: usize, command: &str) -> String {
    let args = hurairah::json::Json::str(&format!(r#"{{"command": "{}"}}"#, command)).dump();
    format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"c{}","type":"function","function":{{"name":"command","arguments":{}}}}}]}}}}]}}"#, n, args)
}

#[test]
fn the_same_command_again_gets_its_earlier_result_back() {
    // the model runs a command, then writes the same call again (it did not take the output in): hurairah does not
    // run it, gives it the earlier output with a line saying so, and the model goes on
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if body.contains("Not run again") {
            return sse(&[content("The folders are there."), done("stop")]);
        }
        sse(&[content("Let me just do one command at a time."), command_call(n, "echo repeat-me"), done("tool_calls")])
    }));
    let out = run(port, "/steps off\n/command auto\ngo\n");
    assert!(out.contains("repeat caught · tool call: command with the same arguments as call 1"), "{}", out);
    assert!(out.contains("the details of each repeat go to") && out.contains("loop.md"), "{}", out);
    assert!(out.contains("The folders are there."), "{}", out);
    assert!(!out.contains("this message ends here"), "{}", out);
    assert_eq!(out.matches("Ran echo repeat-me").count(), 1, "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 3, "{}", got.len());
    // the repeated call stays in the chat with its result: the earlier output, said to be call 1's
    assert!(got[2].contains("same arguments as call 1") && got[2].contains("Its result was:"), "{}", got[2]);
    assert_eq!(got[2].matches(r#""tool_calls""#).count(), 2, "{}", got[2]);
    assert!(got[2].matches("repeat-me\\n").count() >= 2, "{}", got[2]);
}

// a model that writes the same call whatever it gets back: asked to go on once, then for its answer with no
// tools; a call in place of that answer ends the turn
#[test]
fn a_model_that_only_repeats_a_call_ends_its_turn() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if n > 20 {
            return sse(&[content("runaway"), done("stop")]);
        }
        sse(&[command_call(n, "echo stuck"), done("tool_calls")])
    }));
    let out = run(port, "/steps off\n/command auto\ngo\n");
    assert_eq!(out.matches("taken out of the chat, asked to go on").count(), 1, "{}", out);
    assert!(out.contains("asked for its final answer, with no tools") && out.contains("in place of the final answer: this message ends here"), "{}", out);
    assert!(!out.contains("runaway"), "{}", out);
    assert_eq!(out.matches("Ran echo stuck").count(), 1, "{}", out);
    // the call, then 3 repeats twice, then the one in place of the answer
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 8);
    assert!(got[6].contains(r#""tools":[{"#) && !got[7].contains(r#""tools":[{"#), "{}", got[7]);
}

// the repeated calls are gone from the chat, the call they repeat stays with its result, and the turn goes on to
// new work and its answer
#[test]
fn a_turn_that_repeats_a_call_goes_on_and_answers() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1..=4 => sse(&[command_call(n, "echo first-check"), done("tool_calls")]),
            5 => sse(&[command_call(n, "echo second-check"), done("tool_calls")]),
            _ => sse(&[content("Both checks passed."), done("stop")]),
        }
    }));
    let out = run(port, "/steps off\n/command auto\ngo\n");
    assert!(out.contains("Ran echo second-check") && out.contains("Both checks passed."), "{}", out);
    assert!(!out.contains("this message ends here"), "{}", out);
    let got = got.lock().unwrap();
    assert!(!got[4].contains("Not run again:") && got[4].contains("first-check\\n") && got[4].contains("You made the same call 3 times in a row"), "{}", got[4]);
    assert_eq!(got[4].matches(r#""tool_calls""#).count(), 1, "{}", got[4]);
}

// a model that keeps repeating while it has tools still gives its answer once it has none
#[test]
fn a_turn_that_keeps_repeating_a_call_still_gives_its_answer() {
    let (port, _got) = server(Box::new(|path, body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if body.contains(r#""tools":[{"#) {
            return sse(&[command_call(n, "echo stuck"), done("tool_calls")]);
        }
        sse(&[content("The check passed; nothing else was checked."), done("stop")])
    }));
    let out = run(port, "/steps off\n/command auto\ngo\n");
    assert!(out.contains("The check passed; nothing else was checked."), "{}", out);
    assert!(!out.contains("this message ends here"), "{}", out);
}

#[test]
fn a_repeated_call_beside_a_new_one_is_not_run() {
    // one answer with a repeated call and a new one: the new one runs, the repeat gets a result that points back
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[command_call(1, "echo first-one"), done("tool_calls")]),
            2 => {
                let a = command_call(2, "echo first-one");
                let b = command_call(3, "echo second-one").replace(r#""index":0"#, r#""index":1"#);
                sse(&[a, b, done("tool_calls")])
            }
            _ => sse(&[content("all done"), done("stop")]),
        }
    }));
    let out = run(port, "/steps off\n/command auto\ngo\n");
    assert!(out.contains("all done"), "{}", out);
    assert!(out.contains("repeat caught · tool call: command with the same arguments as call 1"), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 3);
    assert!(got[2].contains("second-one\\n") && got[2].contains("Not run again"), "{}", got[2]);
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
    // /command off: no check can run, so none is asked for (that is tested below)
    let out = run(port, "/command off\nmake the thing\n");
    for l in ["· step 1/3: part one", "· step done: part one", "· step 2/3: part two", "· step 3/3: part three", "Wrote part three."] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    // the request's line at its end: all its turns and steps
    assert!(out.contains("· done in ") && out.contains(" · 6 turns · 2 tool calls · 3 steps · read "), "{}", out);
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

#[test]
fn a_step_answered_word_for_word_as_the_last_one_is_asked_again() {
    // greedy decoding can give a step the same answer as the step before: hurairah goes back once with a note
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[todo_call("t1", r#"[{"text": "part one"}, {"text": "part two"}]"#), done("tool_calls")]),
            2 => sse(&[content("The plan is ready."), done("stop")]),
            _ if body.contains("same answer, word for word") => sse(&[content("Wrote part two."), done("stop")]),
            _ => sse(&[content("Wrote a part."), done("stop")]),
        }
    }));
    // /command off: no check turns between the steps (those are tested on their own)
    let out = run(port, "/command off\nmake the thing\n");
    assert!(out.contains("the same answer word for word as earlier in this request: went back"), "{}", out);
    assert!(out.contains("Wrote part two."), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 5, "{}", got.len());
    // the repeated answer is not in the request that is asked again
    assert_eq!(got[4].matches("Wrote a part.").count(), 1, "{}", got[4]);
}

#[test]
fn the_first_message_in_an_empty_folder_sets_up_the_project() {
    let (port, got) = server(Box::new(|path, _body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        sse(&[content("ok"), done("stop")])
    }));
    let out = run(port, "build a small tool\n/init status\nanother message\n");
    assert!(out.contains("· empty project: made .hurairah/ and AGENTS.md from this request"), "{}", out);
    assert_eq!(out.matches("· empty project").count(), 1, "{}", out);
    // the chat started again with the new AGENTS.md: the request reaches the model with it
    let got = got.lock().unwrap();
    assert!(got[0].contains("This project starts from this request") && got[0].contains("build a small tool"), "{}", got[0]);
}

#[test]
fn a_step_that_ran_no_check_is_asked_for_it_once() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[todo_call("t1", r#"[{"text": "part one"}]"#), done("tool_calls")]),
            2 => sse(&[content("The plan is ready."), done("stop")]),
            3 => sse(&[content("Wrote part one."), done("stop")]), // no check run
            4 => {
                let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"cmd\": \"echo check-ok\"}"}}]}}]}"#;
                sse(&[call.to_string(), done("tool_calls")])
            }
            _ => sse(&[content("The check passed."), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\nmake the thing\n");
    for l in ["· step 1/1: part one", "· step 1/1: no check ran, asking for it", "The check passed.", "· step done: part one"] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 5, "{}", got.len());
    assert!(got[2].contains("run its check with the command tool") && got[2].contains("search before you guess"), "{}", got[2]);
    assert!(got[3].contains("ran no check. Run its check now"), "{}", got[3]);
}

#[test]
fn a_request_that_changed_files_ends_with_a_testing_turn() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => {
                let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"cmd\": \"echo 'print(1)' > app.py; echo note > Notes.md\"}"}}]}}]}"#;
                sse(&[call.to_string(), done("tool_calls")])
            }
            2 => sse(&[content("Wrote app.py."), done("stop")]),
            3 => sse(&[content("Tested: it prints 1."), done("stop")]),
            _ => sse(&[content("Ran it with python3 app.py: it printed 1.\nResult: works"), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\n/experts off\nwrite the app\n");
    for l in ["· tests: 1 file changed, testing them", "Tested: it prints 1."] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    let got = got.lock().unwrap();
    // the testing turn ran nothing: one more turn asks it to run the program; it says it did and ran nothing again, so
    // the request goes on once (4), is asked for a run (5), and ends as not shown to work: nothing changed
    assert_eq!(got.len(), 6, "{}", got.len());
    assert!(got[4].contains("so the request is not over") && got[4].contains("no command ran the program"), "{}", got[4]);
    assert!(out.contains("· this work is not shown to work: not shown - no command ran the program"), "{}", out);
    // notes are not what tests are for
    assert!(got[2].contains("You changed these files in this request: app.py."), "{}", got[2]);
    assert!(got[2].contains("write no test file") && got[2].contains("shows nothing of this"), "{}", got[2]);
    assert!(got[3].contains("Your testing only looked at the files or built them"), "{}", got[3]);
}

#[test]
fn a_testing_turn_that_only_looks_at_the_binary_is_asked_to_run_it() {
    // the testing turn ran `ls` and `file` on the binary and called it working: that shows it exists, not that it
    // works, so one turn asks for a run; a run in that turn ends it
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[cmd_call("c1", r#"{"cmd": "printf 'echo started' > app.sh; chmod +x app.sh"}"#), done("tool_calls")]),
            2 => sse(&[content("Wrote app.sh."), done("stop")]),
            3 => sse(&[cmd_call("c2", r#"{"cmd": "ls -l app.sh && file app.sh"}"#), done("tool_calls")]),
            4 => sse(&[content("It runs successfully."), done("stop")]),
            5 => sse(&[cmd_call("c3", r#"{"cmd": "timeout 10 sh ./app.sh; echo exit $?"}"#), done("tool_calls")]),
            _ => sse(&[content("Ran it: it printed started, exit 0.\n**Result: works**"), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\n/experts off\nwrite the app\n");
    assert!(out.contains("· tests: the program was only looked at or built, not run: asking for a run"), "{}", out);
    assert!(!out.contains("not known to work"), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 6, "{}", got.len());
    assert!(got[4].contains("Your testing only looked at the files or built them"), "{}", got[4]);
}

#[test]
fn a_testing_turn_that_runs_the_program_is_not_asked_again_and_one_that_never_does_is_reported() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[cmd_call("c1", r#"{"cmd": "printf 'echo started' > app.sh"}"#), done("tool_calls")]),
            2 => sse(&[content("Wrote app.sh."), done("stop")]),
            3 => sse(&[cmd_call("c2", r#"{"cmd": "file app.sh"}"#), done("tool_calls")]),
            4 => sse(&[content("Looks fine."), done("stop")]),
            5 => sse(&[cmd_call("c3", r#"{"cmd": "ls app.sh"}"#), done("tool_calls")]),
            _ => sse(&[content("It is there."), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\n/experts off\nwrite the app\n");
    assert!(out.contains("· tests: no command ran the program, so it is not known to work"), "{}", out);
    assert!(out.contains("· this work is not shown to work"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 8);
}

// writes app.sh, then `step` answers request n (3 on: the testing turn)
fn tested_server(step: fn(usize, &str) -> String) -> (u16, Arc<Mutex<Vec<String>>>) {
    server(Box::new(move |path, body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[cmd_call("c1", r#"{"cmd": "printf 'exit 5' > app.sh"}"#), done("tool_calls")]),
            2 => sse(&[content("Wrote app.sh."), done("stop")]),
            _ if n > 40 => sse(&[content("runaway"), done("stop")]),
            _ => step(n, body),
        }
    }))
}

const TESTED: &str = "/command auto\n/code-reviewer off\n/experts off\nwrite the app\n";

#[test]
fn a_test_that_does_not_show_the_work_working_does_not_end_the_request() {
    // a real run ended with "never verified. Next turn, to actually finish it: ..." and the user had to say continue
    let (port, got) = tested_server(|n, _| match n {
        3 => sse(&[cmd_call("c3", r#"{"cmd": "sh app.sh"}"#), done("tool_calls")]),
        4 => sse(&[content("Nothing came out. Next turn, to finish it: look why.\nResult: not shown - it prints nothing"), done("stop")]),
        5 => sse(&[named_call("c5", "edit", r#"{"path": "app.sh", "old": "exit 5", "new": "echo hi"}"#), done("tool_calls")]),
        6 => sse(&[cmd_call("c6", r#"{"cmd": "sh app.sh; echo ran"}"#), done("tool_calls")]),
        _ => sse(&[content("It prints hi now.\nResult: works"), done("stop")]),
    });
    let out = run(port, TESTED);
    assert!(out.contains("· tests: the work is not shown to work (not shown - it prints nothing): going on with it (1 of 2)"), "{}", out);
    assert!(!out.contains("· this work is not shown to work") && out.contains("It prints hi now."), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 7, "{}", out);
    assert!(got[4].contains("Suspect the work first") && got[4].contains("there is none"), "{}", got[4]);
}

#[test]
fn a_failed_test_counts_when_the_reviewer_reads_the_testing_turns_changes() {
    // a real run's test ended with "Result: fails", the reviewer read what the testing turn had changed, and the request
    // ended as done, with no word of the failed test. The same when the review itself could not be made.
    for fails in [false, true] {
        let (port, _got) = server(Box::new(move |path, body, n| {
            if let Some(r) = models_and_props(path, NATIVE) {
                return r;
            }
            if body.contains("You are the code reviewer") {
                return if fails && n > 3 { http("400 Bad Request", "text/plain", "too long") } else { http("200 OK", "application/json", r#"{"choices":[{"message":{"role":"assistant","content":"OK"},"finish_reason":"stop"}]}"#) };
            }
            match n {
                1 => sse(&[cmd_call("c1", r#"{"cmd": "printf 'exit 5' > app.sh"}"#), done("tool_calls")]),
                2 => sse(&[content("Wrote app.sh."), done("stop")]),
                4 => sse(&[cmd_call("c4", r#"{"cmd": "echo '# x' >> app.sh; sh app.sh"}"#), done("tool_calls")]),
                5 => sse(&[content("It fails.\nResult: fails - exit 5"), done("stop")]),
                _ if n > 40 => sse(&[content("runaway"), done("stop")]),
                _ if n % 2 == 1 => sse(&[cmd_call(&format!("c{}", n), &format!(r#"{{"cmd": "sh app.sh; echo {}"}}"#, n)), done("tool_calls")]),
                _ => sse(&[content(&format!("Try {}.\nResult: fails - exit 5", n)), done("stop")]),
            }
        }));
        let out = run(port, "/command auto\n/experts off\nwrite the app\n");
        assert_eq!(out.contains("· code review failed ("), fails, "{}", out);
        assert_eq!(out.matches("· code review: reading what this part changed").count(), 2, "{}", out);
        assert!(out.contains("(fails - exit 5): going on with it (1 of 2)") && out.contains("· this work is not shown to work: fails - exit 5"), "{}", out);
        assert!(!out.contains("runaway"), "{}", out);
    }
}

#[test]
fn a_request_goes_on_twice_at_most_and_then_says_that_its_work_is_not_shown() {
    // each round runs something and changes a file, and it still fails
    let (port, got) = tested_server(|n, _| match n % 2 {
        1 => sse(&[cmd_call(&format!("c{}", n), &format!(r#"{{"cmd": "echo '# {}' >> app.sh; sh app.sh"}}"#, n)), done("tool_calls")]),
        _ => sse(&[content(&format!("Try {}.\nResult: fails - exit 5", n)), done("stop")]),
    });
    let out = run(port, TESTED);
    assert!(out.contains("(1 of 2)") && out.contains("(2 of 2)") && out.contains("· this work is not shown to work: fails - exit 5"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 8, "{}", out);
    // the same result with no file changed: once is enough
    let (port, got) = tested_server(|n, _| match n % 2 {
        1 => sse(&[cmd_call(&format!("c{}", n), &format!(r#"{{"cmd": "sh app.sh; echo {}"}}"#, n)), done("tool_calls")]),
        _ => sse(&[content(&format!("Try {}.\nResult: fails - exit 5", n)), done("stop")]),
    });
    let out = run(port, TESTED);
    assert!(!out.contains("(2 of 2)") && out.contains("· this work is not shown to work: fails - exit 5"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 6, "{}", out);
}

#[test]
fn a_missing_result_line_is_asked_for_and_a_blank_picture_is_not_works() {
    let (port, got) = tested_server(|n, body| match n {
        3 => sse(&[cmd_call("c3", r#"{"cmd": "sh app.sh; printf 'x\npicture: a.png, 9x9, 1 colours\nNOTHING IS DRAWN: one colour\n'"}"#), done("tool_calls")]),
        4 => sse(&[content("I ran it and it is fine."), done("stop")]),
        5 if body.contains("Your answer has no result line") => sse(&[content("Result: works"), done("stop")]),
        6 => sse(&[cmd_call("c6", r#"{"cmd": "sh app.sh; printf 'x\npicture: a.png, 9x9, 812 colours\n'"}"#), done("tool_calls")]),
        _ => sse(&[content("Seen.\nResult: works"), done("stop")]),
    });
    let out = run(port, TESTED);
    assert!(out.contains("the answer has no result line: asking for it"), "{}", out);
    assert!(out.contains("(fails - the last picture taken of it is blank: nothing is drawn): going on with it (1 of 2)"), "{}", out);
    assert!(!out.contains("· this work is not shown to work") && !out.contains("runaway"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 7, "{}", out);
}

#[test]
fn a_testing_turn_that_only_repeats_itself_does_not_end_as_done() {
    let (port, _got) = tested_server(|n, _| sse(&[cmd_call(&format!("c{}", n), r#"{"cmd": "sh app.sh"}"#), done("tool_calls")]));
    let out = run(port, TESTED);
    assert!(out.contains("· this work is not shown to work: not shown - the testing turn stopped before it was over") && !out.contains("runaway"), "{}", out);
}

#[test]
fn tests_off_or_no_change_means_no_testing_turn() {
    let (port, got) = server(Box::new(|path, _body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        sse(&[content("Just an answer."), done("stop")])
    }));
    let out = run(port, "/command auto\nwhat is rust?\n");
    assert!(!out.contains("· tests:"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 1);
}

fn cmd_call(id: &str, args: &str) -> String {
    let a = hurairah::json::Json::str(args).dump();
    format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"{}","type":"function","function":{{"name":"command","arguments":{}}}}}]}}}}]}}"#, id, a)
}

#[test]
fn a_dev_server_runs_as_a_job_and_is_stopped_when_the_answer_ends() {
    if std::process::Command::new("php").arg("-v").output().is_err() || std::process::Command::new("curl").arg("--version").output().is_err() {
        return; // needs php and curl on this machine
    }
    let web = { std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() };
    let (port, got) = server(Box::new(move |path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[cmd_call("c1", r#"{"cmd": "printf '<?php echo \"hi-from-php\";' > index.php"}"#), done("tool_calls")]),
            2 => sse(&[cmd_call("c2", &format!(r#"{{"cmd": "php -S 127.0.0.1:{}", "background": true}}"#, web)), done("tool_calls")]),
            3 => sse(&[cmd_call("c3", &format!(r#"{{"cmd": "curl -s http://127.0.0.1:{}/index.php"}}"#, web)), done("tool_calls")]),
            4 => {
                let call = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c4","type":"function","function":{"name":"job","arguments":"{\"action\": \"read\", \"id\": 1}"}}]}}]}"#;
                sse(&[call.to_string(), done("tool_calls")])
            }
            _ => sse(&[content("The page says hi-from-php."), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/tests off\n/code-reviewer off\nmake a php page and try it\n");
    for l in ["Started job 1 · php -S", "Job 1 · read", "The page says hi-from-php.", "· stopped the job left running: php -S"] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 5, "{}", got.len());
    assert!(got[2].contains("job 1 started") && got[2].contains("running for"), "{}", got[2]);
    assert!(got[3].contains("hi-from-php"), "{}", got[3]);
    // the server's own log came back through the job
    assert!(got[4].contains("index.php"), "{}", got[4]);
    // and the server is gone
    assert!(std::net::TcpStream::connect(("127.0.0.1", web)).is_err(), "the server still runs");
}

#[test]
fn waiting_for_a_job_is_not_a_repeat() {
    // a real run's step was ended for reading a job three times while its command still ran
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        let read = |n: usize| {
            let a = hurairah::json::Json::str(r#"{"action": "read", "id": 1}"#).dump();
            format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"r{}","type":"function","function":{{"name":"job","arguments":{}}}}}]}}}}]}}"#, n, a)
        };
        match n {
            1 => sse(&[cmd_call("c1", r#"{"cmd": "for i in 1 2 3 4 5; do sleep 0.8; echo part $i; done; echo finished; exit 3", "background": true}"#), done("tool_calls")]),
            // reads until the job is over, then three more
            _ if n < 30 && !_body.contains("ended with exit code 3") => sse(&[read(n), done("tool_calls")]),
            _ if !_body.contains("Not run again:") => sse(&[read(n), done("tool_calls")]),
            _ => sse(&[content("The job is over."), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/tests off\n/code-reviewer off\nrun the long thing\n");
    assert!(out.contains("The job is over.") && !out.contains("in a row repeated earlier ones"), "{}", out);
    let got = got.lock().unwrap();
    let last = got.last().unwrap();
    assert!(last.contains("part 5") && last.contains("finished") && last.contains("ended with exit code 3"), "{}", last);
    // each read waited for something new, so few were needed; one after the end is a repeat
    assert!(got.len() <= 10, "{}", got.len());
    assert_eq!(out.matches("repeat caught · tool call").count(), 1, "{}", out);
}

// a to-do list of two parts, then whatever `step` gives for request n (3 on)
fn two_step_server(step: fn(usize) -> String) -> (u16, Arc<Mutex<Vec<String>>>) {
    server(Box::new(move |path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[todo_call("t1", r#"[{"text": "part one"}, {"text": "part two"}]"#), done("tool_calls")]),
            2 => sse(&[content("The plan is ready."), done("stop")]),
            _ if n > 20 => sse(&[content("runaway"), done("stop")]),
            _ => step(n),
        }
    }))
}

#[test]
fn a_step_cut_short_by_repeats_goes_on_in_a_turn_of_its_own() {
    // step 1's turn ends after three repeated calls: the step is not dropped, it gets one more turn, then step 2
    let (port, got) = two_step_server(|n| match n {
        3..=6 => sse(&[command_call(n, "echo stuck"), done("tool_calls")]),
        7 => sse(&[content("Wrote part one."), done("stop")]),
        _ => sse(&[content("Wrote part two."), done("stop")]),
    });
    let out = run(port, "/command auto\nmake the thing\n");
    for l in ["this turn ends here", "· step 1/2: its turn stopped before it was done, going on with it", "Wrote part one.", "· step 2/2: part two", "Wrote part two."] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    assert!(!out.contains("this message ends here") && !out.contains("runaway"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[6].contains("stopped before it was done") && got[6].contains("do not run again what already ran"), "{}", got[6]);
    // the repeats are out of the chat (the model copies them), the call they repeat is named, with its result above
    assert!(!got[6].contains("Not run again:") && got[6].contains("this same call came again and again") && got[6].contains(": echo stuck"), "{}", got[6]);
}

#[test]
fn a_step_cut_short_twice_stops_the_steps_and_stays_open() {
    let (port, got) = two_step_server(|n| sse(&[command_call(n, "echo stuck"), done("tool_calls")]));
    let out = run(port, "/command auto\nmake the thing\n");
    assert!(out.contains("· step 1/2 stopped again before it was done: the steps stop here"), "{}", out);
    assert!(!out.contains("step done: part one") && !out.contains("step 2/2") && !out.contains("runaway"), "{}", out);
    // 3 runs it, 4-6 repeat it, 7 is the step's second turn, 7-9 repeat it again
    assert_eq!(got.lock().unwrap().len(), 9);
}

#[test]
fn a_repeat_the_server_caught_is_named_on_screen() {
    let (port, _got) = server(Box::new(|path, _body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        let last = r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"strata_repeat":[{"guard":"exact","kind":"answer","at":90,"repeated":"same words","action":"went back to where the repeat began (40 tokens not sent) and changed its first token (rewind 1 of 3)","period":20,"banned_text":"x"}]}"#;
        sse(&[content("An answer."), last.to_string()])
    }));
    let out = run(port, "/steps off\nhi\n");
    assert!(out.contains("repeat caught by the server · text in the answer: went back to where the repeat began"), "{}", out);
    assert!(out.contains("the details of each repeat go to"), "{}", out);
}


#[test]
fn a_repeat_the_engine_caught_is_named_on_screen() {
    let (port, _got) = server(Box::new(|path, _body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        let last = r#"{"choices":[{"delta":{},"finish_reason":"stop"}],"strata_repeat":[{"guard":"engine","kind":"thinking","at":300,"repeated":"same thought","action":"went back 40 tokens, to before the loop, and barred the token that began it there","period":20,"semantic":false}]}"#;
        sse(&[content("An answer."), last.to_string()])
    }));
    let out = run(port, "/steps off\nhi\n");
    assert!(out.contains("repeat caught by the server · text in the thinking (engine): went back 40 tokens"), "{}", out);
}

fn expert_call(id: &str, name: &str) -> String {
    let args = hurairah::json::Json::str(&format!("{{\"name\": \"{}\"}}", name)).dump();
    format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"{}","type":"function","function":{{"name":"expert","arguments":{}}}}}]}}}}]}}"#, id, args)
}

// The model brings in the planner, then writes everything in one answer with no to-do list (seen on a real
// model): one turn asks for the list, and the steps then go one at a time.
#[test]
fn the_planner_used_with_no_to_do_list_gets_a_turn_that_asks_for_it() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[expert_call("e1", "planner"), done("tool_calls")]),
            2 => sse(&[content("Here is the whole thing at once."), done("stop")]),
            3 => sse(&[todo_call("t1", r#"[{"text": "unit one"}, {"text": "unit two"}]"#), done("tool_calls")]),
            4 => sse(&[content("The list is written."), done("stop")]),
            _ => sse(&[content("Did the step."), done("stop")]),
        }
    }));
    let out = run(port, "/command off\nmake the thing\n");
    assert!(out.contains("the planner was used but no to-do list was written: asking for it"), "{}", out);
    assert!(out.contains("· step 1/2: unit one") && out.contains("· step 2/2: unit two"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[2].contains("no to-do list was written") && got[2].contains("as few as the work needs"), "{}", got[2]);
    assert_eq!(out.matches("asking for it, so the work").count(), 1, "asked once");
}

// No planner: no such turn (a question, a small change)
#[test]
fn no_planner_no_turn_for_a_to_do_list() {
    let (port, got) = server(Box::new(|path, _body, _n| models_and_props(path, NATIVE).unwrap_or_else(|| sse(&[content("An answer."), done("stop")]))));
    let out = run(port, "/command off\nwhat is it\n");
    assert!(!out.contains("no to-do list was written"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 1);
}

#[test]
fn a_new_session_and_new_clear_the_servers_prompt_cache() {
    // the start of hurairah and every /new or /clear ask the server to drop its cached conversations
    let paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let p = paths.clone();
    let (port, _got) = server(Box::new(move |path, _body, _n| {
        p.lock().unwrap().push(path.to_string());
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if path.starts_with("/slots/0?action=erase") {
            return http("200 OK", "application/json", r#"{"id_slot":0,"n_erased":42}"#);
        }
        sse(&[content("hello"), done("stop")])
    }));
    let out = run(port, "/new\n/clear\n");
    let paths = paths.lock().unwrap();
    let erased = paths.iter().filter(|p| p.as_str() == "/slots/0?action=erase").count();
    assert_eq!(erased, 3, "{:?}", paths);
    assert!(out.contains("the server's prompt cache is cleared"), "{}", out);
}

#[test]
fn a_server_without_erase_is_not_a_problem() {
    // a server that has no /slots answers 404: the new chat starts all the same, and nothing is said of it
    let (port, _got) = server(Box::new(|path, _body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if path.starts_with("/slots/") {
            return http("404 Not Found", "application/json", r#"{"error":{"message":"not found"}}"#);
        }
        sse(&[content("hello"), done("stop")])
    }));
    let out = run(port, "/new\n");
    assert!(out.contains("new chat (the last one is in /resume)"), "{}", out);
    assert!(!out.contains("prompt cache"), "{}", out);
}

// The model loads the programmer alone (seen on a real model): the planner's instructions come with it, and
// the request counts as planned (a to-do list is then asked for if none comes)
#[test]
fn the_programmer_alone_brings_the_planner() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[expert_call("e1", "programmer"), done("tool_calls")]),
            2 => sse(&[content("All written at once."), done("stop")]),
            3 => sse(&[todo_call("t1", r#"[{"text": "unit one"}]"#), done("tool_calls")]),
            4 => sse(&[content("The list is written."), done("stop")]),
            _ => sse(&[content("Did the step."), done("stop")]),
        }
    }));
    let out = run(port, "/command off\nmake the thing\n");
    assert!(out.contains("Expert programmer · its instructions, with the planner's"), "{}", out);
    assert!(out.contains("no to-do list was written: asking for it") && out.contains("· step 1/1: unit one"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[1].contains("planner on this request") && got[1].contains("The programmer expert's instructions"), "the planner's text is in the result");
}

// After its to-do list, outside a step, the model goes on to write the code (seen on a real model: it wrote the
// list again and tried the same file over and over until its repeats ended the message). The planning answer's
// last request offers no tools; a call in it is not run, and the steps start at once.
#[test]
fn the_turn_that_writes_the_list_only_plans() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[todo_call("t1", r#"[{"text": "unit one"}, {"text": "unit two"}]"#), done("tool_calls")]),
            2 => sse(&[command_call(2, "echo writing everything > all.txt"), done("tool_calls")]),
            3 => sse(&[command_call(3, "echo unit one"), done("tool_calls")]),
            4 => sse(&[content("Did step one."), done("stop")]),
            n => sse(&[content(&format!("Did turn {}.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\nmake the thing\n");
    assert!(out.contains("· the plan is saved: the calls in this answer wait for their steps"), "{}", out);
    assert!(out.contains("· step 1/2: unit one") && out.contains("· step 2/2: unit two"), "{}", out);
    assert!(!out.contains("repeat caught · tool call"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[0].contains(r#""tools":[{"#), "the first request has tools");
    // the planning answer's last request: no tools, and a note that says why
    assert!(got[1].contains("Finish this planning answer now in text only") && !got[1].contains(r#""tools":[{"#), "{}", &got[1][got[1].len().saturating_sub(600)..]);
    assert!(got[1].contains("finish this answer in text, and step 1 of 2"), "the list's result says so too");
    // the call it wrote anyway was not run, and the step has its tools and runs its own command
    assert!(!got[2].contains("all.txt") && got[2].contains("Step 1 of 2") && got[2].contains(r#""tools":[{"#), "{}", got[2]);
    assert!(got[3].contains("unit one\\n") && got[3].contains("exit code 0"), "the step's command ran");
}

// In step 1's turn the model marks every step done at once (seen on a real model): the others stay open and
// each still comes as its own turn
#[test]
fn a_step_cannot_mark_the_others_done() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[todo_call("t1", r#"[{"text": "unit one"}, {"text": "unit two"}, {"text": "unit three"}]"#), done("tool_calls")]),
            2 => sse(&[content("The plan."), done("stop")]),
            3 => sse(&[todo_call("t2", r#"[{"text": "unit one", "done": true}, {"text": "unit two", "done": true}, {"text": "unit three", "done": true}]"#), done("tool_calls")]),
            n => sse(&[content(&format!("Did turn {}.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command off\nmake the thing\n");
    assert!(out.contains("· kept open (each is done in its own step): unit two, unit three"), "{}", out);
    assert!(out.contains("· step 2/3: unit two") && out.contains("· step 3/3: unit three"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[3].contains("Not marked done, still open: unit two; unit three"), "the model is told");
}

// No plan yet for this request (the advisor passed the prompt, no planner was named): a write of more code
// than a small program has is not run and the model is told to plan first; after the planner and the list, the steps write the code
#[test]
fn much_code_waits_for_a_plan() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        let long = format!("cat > main.c << 'EOF'\\n{}EOF", "int x;\\n".repeat(400));
        match n {
            1 => sse(&[command_call(1, &long), done("tool_calls")]),
            2 => sse(&[expert_call("e1", "planner"), done("tool_calls")]),
            3 => sse(&[todo_call("t1", r#"[{"text": "unit one"}]"#), done("tool_calls")]),
            4 => sse(&[content("Planned."), done("stop")]),
            5 => sse(&[command_call(5, "echo 'int main(void){return 0;}' > main.c && cat main.c"), done("tool_calls")]),
            n => sse(&[content(&format!("Did turn {}.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\n/tests off\nmake it\n");
    assert!(out.contains("it writes main.c, over 250 lines of code: plan first (the planner, then the steps)"), "{}", out);
    assert!(out.contains("· step 1/1: unit one") && out.contains("· Ran echo"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[1].contains("starts with a plan: call the expert tool with name planner"), "the model is told");
    // a command that writes no code file is not held back
    drop(got);
    let (port, _) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[command_call(1, "ls"), done("tool_calls")]),
            _ => sse(&[content("Listed."), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\nlook around\n");
    assert!(!out.contains("plan first") && out.contains("· Ran ls"), "{}", out);
}

// The model writes the same piece again and again, one level deeper each time (seen on a real model: a
// function nested in itself for thousands of tokens): the exact text never repeats, but spaces aside it does,
// so hurairah stops the answer, drops it and asks again with a note
#[test]
fn a_piece_written_again_and_again_deeper_each_time_is_stopped() {
    let (port, got) = server(Box::new(|path, body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if body.contains("kept writing the same piece again and again") {
            return sse(&[content("Written once, without the repeat."), done("stop")]);
        }
        let piece = ["button = new_button(\"Click Me\");", "on_click(button, callback main(char **argv) {", "    Widget *window, *button;", "    init(&argc, &argv);"];
        let mut events = vec![content("Here it is:\n")];
        for depth in 0..40 {
            for l in piece {
                events.push(content(&format!("{}{}\n", " ".repeat(depth * 4), l)));
            }
        }
        events.push(done("stop"));
        sse(&events)
    }));
    let out = run(port, "/advisor off\nwrite it\n");
    assert!(out.contains("repeat caught · text: the same piece written again and again (spaces aside), so the answer was stopped: went back"), "{}", out);
    assert!(out.contains("Written once, without the repeat."), "{}", out);
    let got = got.lock().unwrap();
    // the stopped answer is not in the chat that is asked again
    assert!(!got[1].contains("Here it is:"), "the stopped answer was dropped");
}

// A request that had the planner, a list and its steps, then the testing turn: no turn asks for a list again
// (the testing turn sets the list's flag back; a real run said "no to-do list was written" at the end)
#[test]
fn a_list_that_was_gone_through_is_not_asked_for_again() {
    let (port, _got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[expert_call("e1", "planner"), done("tool_calls")]),
            2 => sse(&[todo_call("t1", r#"[{"text": "unit one"}]"#), done("tool_calls")]),
            3 => sse(&[content("Planned."), done("stop")]),
            4 => sse(&[command_call(4, "echo 'x = 1' > a.py && python3 -c 1"), done("tool_calls")]),
            n => sse(&[content(&format!("Did turn {}.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\nmake it\n");
    assert!(out.contains("· step 1/1: unit one") && out.contains("· tests:"), "{}", out);
    assert!(!out.contains("no to-do list was written"), "{}", out);
}

// A real run wrote a small page whole in its first answer; it was dropped for a plan, the plan was refused nine times for
// "steps that do too much", and an hour went by with nothing done. Small code is written with no plan, all of a
// request's parts counted together, and it is not asked for a list after.
#[test]
fn a_small_program_is_written_with_no_plan() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        let write = |id: &str, lines: usize, append: bool| named_call(id, "write", &format!(r#"{{"path": "calc.py", "content": "{}", "append": {}}}"#, "x = 1\\n".repeat(lines), append));
        match n {
            1 => sse(&[expert_call("e1", "planner"), done("tool_calls")]),
            2 => sse(&[write("w1", 101, false), done("tool_calls")]),
            n => sse(&[content(&format!("Written, turn {}.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\n/tests off\nmake it\n");
    assert!(out.contains("Wrote calc.py · 101 lines") && !out.contains("plan first"), "{}", out);
    assert!(!out.contains("no to-do list was written") && !out.contains("· step 1"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 3);
    // the parts of a request count together
    let (port, _) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        let write = |id: &str, lines: usize, append: bool| named_call(id, "write", &format!(r#"{{"path": "calc.py", "content": "{}", "append": {}}}"#, "x = 1\\n".repeat(lines), append));
        match n {
            1 => sse(&[write("w1", 200, false), done("tool_calls")]),
            2 => sse(&[write("w2", 151, true), done("tool_calls")]),
            n => sse(&[content(&format!("Written, turn {}.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\n/tests off\nmake it\n");
    assert!(out.contains("Wrote calc.py · 200 lines") && out.contains("write · not run: over 250 lines of code, plan first"), "{}", out);
}

// A plan of many small steps is sent back once for its size, and the same list sent again is its answer: saved, and no
// repeat (a real plan was refused until its calls were over). A step marked done later is not checked again.
#[test]
fn a_plan_is_sent_back_for_its_size_once_and_then_saved() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        let steps = |done: bool| format!("[{}]", (0..5).map(|i| format!(r#"{{"text": "part {} of page.js", "done": {}}}"#, i, done && i == 0)).collect::<Vec<_>>().join(","));
        match n {
            1 => sse(&[todo_call("t1", &steps(false)), done("tool_calls")]),
            2 => sse(&[todo_call("t2", &steps(false)), done("tool_calls")]),
            3 => sse(&[content("Planned."), done("stop")]),
            4 => sse(&[todo_call("t3", &steps(true)), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command off\n/code-reviewer off\n/tests off\n/experts off\nmake it\n");
    assert_eq!(out.matches("todo · not saved: 5 steps is a lot for this work, asked once").count(), 1, "{}", out);
    assert!(!out.contains("repeat caught") && out.contains("· step 1/5: part 0 of page.js"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[1].contains("5 steps for one file (page.js)") && got[1].contains("at most 3 steps"), "{}", &got[1][got[1].len().saturating_sub(800)..]);
}

// The planner called alone brings the programmer's instructions (a real
// run called only the planner and planned the whole game as one step)
#[test]
fn the_planner_brings_the_programmer() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[expert_call("e1", "planner"), done("tool_calls")]),
            2 => sse(&[todo_call("t1", r#"[{"text": "unit one"}]"#), done("tool_calls")]),
            3 => sse(&[content("Planned."), done("stop")]),
            _ => sse(&[content("Did the step."), done("stop")]),
        }
    }));
    let out = run(port, "/command off\nmake the thing\n");
    assert!(out.contains("Expert planner · its instructions, with the programmer's"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[1].contains("planner on this request") && got[1].contains("careful programmer"), "the programmer's text is in the result");
}

fn named_call(id: &str, name: &str, args: &str) -> String {
    let a = hurairah::json::Json::str(args).dump();
    format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"{}","type":"function","function":{{"name":"{}","arguments":{}}}}}]}}}}]}}"#, id, name, a)
}

// A real run named @experts/planner, @experts/programmer and a skill not saved yet; the model loaded the skill, got
// "no skill", called no expert and wrote the code. What the request names comes first: the missing skill's load says
// to make it, and code waits for the named experts and the skill (naming the planner is not calling it)
#[test]
fn named_experts_and_a_missing_skill_come_before_any_code() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[named_call("s1", "skill", r#"{"action": "load", "name": "area-craft"}"#), done("tool_calls")]),
            2 => sse(&[named_call("w1", "write", r#"{"path": "main.c", "content": "int main(void){return 0;}\n"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Stopped at turn {}.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\n/tests off\nmake it @experts/planner @experts/programmer @skill/area-craft\n");
    assert!(out.contains("Skill area-craft · not saved yet: it is made first"), "{}", out);
    assert!(out.contains("write · not run: first the planner expert, the programmer expert, the skill area-craft"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[1].contains("This request asks for it, so make it before the work"), "{}", &got[1][got[1].len().saturating_sub(600)..]);
    assert!(got[2].contains("Not done: this request named what comes before any code"), "{}", &got[2][got[2].len().saturating_sub(600)..]);
}

// A real run named the planner and wrote the whole program as code blocks in its answer, with no plan and no write
// tool: that answer is dropped once and asked again for the plan
#[test]
fn an_answer_that_writes_the_program_as_text_before_a_plan_is_asked_again() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => {
                let code: String = (0..20).map(|i| format!("int v{} = {};\n", i, i)).collect();
                sse(&[content(&format!("First, the main file:\n\n```cpp\n{}```\n", code)), done("stop")])
            }
            n => sse(&[content(&format!("Plain answer {}.", n)), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/code-reviewer off\n/tests off\nmake it @experts/planner\n");
    assert!(out.contains("· the answer wrote 20 lines of code as text before any plan: dropped, asked for the plan first"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[1].contains("Your last answer wrote the program as code in the text") && !got[1].contains("int v19"), "{}", &got[1][got[1].len().saturating_sub(600)..]);
}

// a call that came without its arguments runs nothing: it is dropped, and the answer is asked for once more with
// its calls as text; the chat goes on with native calls
#[test]
fn a_call_without_its_arguments_is_asked_for_again_as_text() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[cmd_call("c1", r#"{"cmd": "echo first"}"#), done("tool_calls")]),
            2 => sse(&[cmd_call("c2", "{}"), done("tool_calls")]),
            3 => sse(&[content("CALL command {\"cmd\": \"echo second\"}\n"), done("stop")]),
            4 => sse(&[cmd_call("c4", r#"{"cmd": "echo third"}"#), done("tool_calls")]),
            _ => sse(&[content("All three ran."), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/experts off\nrun three commands\n");
    assert!(out.contains("· the tool call came without its arguments: dropped, asked again with the call as text"), "{}", out);
    assert!(out.contains("Ran echo first") && out.contains("Ran echo second") && out.contains("Ran echo third"), "{}", out);
    assert!(out.contains("All three ran.") && !out.contains("no command given"), "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 5, "{}", out);
    // the one request as text: no tools field, how to write a call, and no trace of the call that came empty
    assert!(got[2].contains("CALL <tool> <JSON arguments>") && !got[2].contains(r#""tools":[{"#), "{}", got[2]);
    assert!(got[2].contains("RESULT") && !got[2].contains("CALL command {}"), "{}", got[2]);
    // native again after it
    assert!(got[3].contains(r#""tools":[{"#) && !got[3].contains("CALL <tool>"), "{}", got[3]);
    assert!(got[3].contains("echo second") && !got[3].contains(r#""arguments":"{}""#), "{}", got[3]);
}

// a model that writes no arguments as text either still meets the end of the turn
#[test]
fn a_model_that_only_sends_empty_calls_ends_its_turn() {
    let (port, got) = server(Box::new(|path, body, _n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if body.contains("CALL <tool>") {
            return sse(&[content("CALL command {}\n"), done("stop")]);
        }
        sse(&[cmd_call("c1", "{}"), done("tool_calls")])
    }));
    let out = run(port, "/command auto\n/experts off\nrun it\n");
    assert!(out.contains("calls in a row repeated earlier ones"), "{}", out);
    assert!(got.lock().unwrap().len() <= 40, "{}", got.lock().unwrap().len());
}

fn think_piece(t: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{"reasoning_content":{}}}}}]}}"#, hurairah::json::Json::str(t).dump())
}

// one call written in the thinking, on a server that reads this model's calls: the chat stays native
#[test]
fn one_call_left_in_the_thinking_does_not_turn_native_calls_off() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => sse(&[cmd_call("c1", r#"{"cmd": "echo first"}"#), done("tool_calls")]),
            2 => sse(&[think_piece("I look.<tool_call>\n<function=command>\necho second\n</parameter>\n</function>\n</tool_call>"), done("stop")]),
            3 => sse(&[cmd_call("c3", r#"{"cmd": "echo third"}"#), done("tool_calls")]),
            _ => sse(&[content("All three ran."), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/experts off\nrun three commands\n");
    assert!(out.contains("Ran echo first") && out.contains("Ran echo second") && out.contains("Ran echo third"), "{}", out);
    assert!(!out.contains("writes them as text from now on"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[2].contains(r#""tools":[{"#) && got[3].contains(r#""tools":[{"#), "{}", got[2]);
}

// a chat whose calls are text (the server reads none): empty calls are dropped there too, and the second time
// the model is told in a message of its own, which the chat does not keep
#[test]
fn empty_calls_in_a_text_chat_are_asked_for_again_with_a_reminder() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        let empty = "<tool_call>\n<function=command>\n</function>\n</tool_call>";
        match n {
            1 => sse(&[content("<tool_call>\n<function=command>\n<parameter=cmd>\necho first\n</parameter>\n</function>\n</tool_call>"), done("stop")]),
            2 | 3 => sse(&[content(empty), done("stop")]),
            4 => sse(&[content("CALL command {\"cmd\": \"echo second\"}\n"), done("stop")]),
            _ => sse(&[content("Both ran."), done("stop")]),
        }
    }));
    let out = run(port, "/command auto\n/experts off\nrun two commands\n");
    assert!(out.contains("writes them as text from now on"), "{}", out);
    assert!(out.contains("Ran echo first") && out.contains("Ran echo second") && out.contains("Both ran."), "{}", out);
    assert!(!out.contains("calls in a row repeated"), "{}", out);
    let got = got.lock().unwrap();
    let note = "Your last call of the command tool came without its arguments";
    assert!(got[2].contains(note) && got[3].contains(note) && got[3].contains("CALL command {\\\"cmd\\\": ...}"), "{}", got[3]);
    assert!(!got[4].contains(note), "{}", got[4]);
}

#[test]
fn a_test_that_shows_the_work_working_at_the_limit_of_calls_is_not_done_again() {
    let (port, got) = tested_server(|n, _| match n {
        3..=6 => sse(&[cmd_call(&format!("c{}", n), &format!(r#"{{"cmd": "sh app.sh; echo {}"}}"#, n)), done("tool_calls")]),
        7 => sse(&[content("Seen.\nResult: works"), done("stop")]),
        _ => sse(&[content(&format!("Again {}.\nResult: works", n)), done("stop")]),
    });
    let out = run(port, &TESTED.replace("write the app", "/calls 4\nwrite the app"));
    assert_eq!(got.lock().unwrap().len(), 7, "{}", out);
    assert!(out.contains("Seen.") && !out.contains("going on in a new turn") && !out.contains("not shown to work"), "{}", out);
}

#[test]
fn a_test_that_fails_at_the_limit_of_calls_goes_on_with_what_failed_and_stops_when_nothing_is_changed() {
    // a real run's test failed at the limit, was told only to go on, and measured for twelve minutes with scripts of its
    // own in a hidden folder; it changed nothing of the work, and its words were other ones each time
    let (port, got) = tested_server(|n, _| match n {
        3..=6 => sse(&[cmd_call(&format!("c{}", n), &format!(r#"{{"cmd": "sh app.sh; echo {}"}}"#, n)), done("tool_calls")]),
        7 => sse(&[content("Seen.\nResult: fails - exit 5"), done("stop")]),
        8..=11 => sse(&[cmd_call(&format!("c{}", n), &format!(r#"{{"cmd": "mkdir -p .probe; echo {} > .probe/m.sh; sh app.sh; echo {}"}}"#, n, n)), done("tool_calls")]),
        12 => sse(&[content("Measured.\nResult: fails - it still ends with 5"), done("stop")]),
        n => sse(&[content(&format!("runaway {}.\nResult: fails - x", n)), done("stop")]),
    });
    let out = run(port, &TESTED.replace("write the app", "/calls 4\nwrite the app"));
    let got = got.lock().unwrap();
    assert!(got[7].contains("Suspect the work first") && got[7].contains("fails - exit 5"), "{}", out);
    assert!(!out.contains("going on in a new turn") && !out.contains("runaway"), "{}", out);
    assert!(out.contains("· this work is not shown to work: fails - it still ends with 5"), "{}", out);
    assert_eq!(got.len(), 12, "{}", out);
}

#[test]
fn a_request_for_an_empty_interface_says_that_it_is_a_window() {
    let noted = |asked: &str| {
        let (port, got) = server(Box::new(|path, _body, _n| match models_and_props(path, "") {
            Some(r) => r,
            None => sse(&[content("ok"), done("stop")]),
        }));
        run(port, &format!("{}\n", asked));
        let got = got.lock().unwrap();
        got.iter().any(|b| b.contains("An empty interface is a window"))
    };
    assert!(noted("تطبيق بلغة c واجهة فارغة"));
    assert!(!noted("fix the blank window"));
}

// one call of a tool, with its arguments
fn one(id: usize, name: &str, args: &str) -> String {
    let a = hurairah::json::Json::str(args).dump();
    sse(&[format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"c{}","type":"function","function":{{"name":"{}","arguments":{}}}}}]}}}}]}}"#, id, name, a), done("tool_calls")])
}

#[test]
fn a_fourth_look_at_the_same_page_waits_for_a_change() {
    let (port, _) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => one(n, "command", r#"{"cmd":"echo 'echo seen-$2' > look.sh; echo hi > a.html"}"#),
            // (the fifth look: a script changed the page, so it runs)
            6 => one(n, "command", r#"{"cmd":"python3 -c \"open('a.html','a').write('more')\""}"#),
            2..=7 => one(n, "command", &format!(r#"{{"cmd":"sh look.sh p.png {} a.html"}}"#, n)),
            _ => sse(&[content("that is it"), done("stop")]),
        }
    }));
    let out = run(port, "/tests off\n/code-reviewer off\n/command auto\nlook at the page\n");
    assert_eq!(out.matches("Ran sh look.sh").count(), 4, "{}", out);
    assert_eq!(out.matches("look not run · 3 looks at the same thing").count(), 1, "{}", out);
    assert!(out.contains("that is it"), "{}", out);
}

#[test]
fn much_that_is_read_is_done_in_batches_and_goes_on_past_the_limit() {
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        if !body.contains(r#""tools":["#) {
            return sse(&[content(&format!("so far {}", n)), done("stop")]);
        }
        match n {
            1..=5 => one(n, "command", &format!(r#"{{"cmd":"head -c 9000 /dev/zero | tr '\\0' {}"}}"#, n)),
            6..=35 if n % 2 == 0 => one(n, "write", &format!(r#"{{"path":"out.txt","append":true,"content":"batch {}\n"}}"#, n)),
            _ => one(n, "command", &format!(r#"{{"cmd":"echo next {}"}}"#, n)),
        }
    }));
    let out = run(port, "/tests off\n/code-reviewer off\n/steps off\n/command auto\n/calls 8\ntranslate it all\n");
    let got = got.lock().unwrap();
    let told = got.iter().position(|b| b.contains("print at most 100 items")).unwrap_or(99);
    assert_eq!(told, 4, "{}", out);
    // each turn that wrote is followed by another; one that wrote nothing gets the one new turn of any work, and it ends
    let turns = out.matches("going on in a new turn").count();
    assert!((4..=6).contains(&turns), "{} turns: {}", turns, out);
}

#[test]
fn a_new_shell_script_is_to_be_run_once_it_is_written() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => one(n, "write", r##"{"path":"todo.sh","content":"#!/bin/sh\necho hi\n"}"##),
            _ => sse(&[content("done"), done("stop")]),
        }
    }));
    let out = run(port, "/tests off\n/code-reviewer off\n/command auto\na small tool\n");
    assert!(got.lock().unwrap()[1].contains("Run it now, in one command"), "{}", out);
}

#[test]
fn long_thinking_about_small_work_is_stopped_and_acted_on() {
    let long = |n: usize| (0..n).map(|i| format!(r#"{{"choices":[{{"delta":{{"reasoning_content":"thought {} of many, and then some more of it. "}}}}]}}"#, i)).collect::<Vec<_>>();
    let (port, got) = server(Box::new(move |path, _body, n| {
        if path.starts_with("/v1/models") {
            return http("200 OK", "application/json", r#"{"object":"list","data":[{"id":"m","object":"model","supported_reasoning_efforts":["none","low","medium","high"]}]}"#);
        }
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            // before any call the thinking is the user's own matter
            1 => {
                let mut e = long(600);
                e.push(format!("{}", r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"command","arguments":"{\"cmd\":\"echo hi\"}"}}]}}]}"#));
                e.push(done("tool_calls"));
                sse(&e)
            }
            2 => {
                let mut e = long(600);
                e.extend([content("too late"), done("stop")]);
                sse(&e)
            }
            _ => sse(&[content("changed it"), done("stop")]),
        }
    }));
    let out = run(port, "/effort high\n/tests off\n/code-reviewer off\n/command auto\nchange it\n");
    let got = got.lock().unwrap();
    assert_eq!(out.matches("thought about small work for long").count(), 1, "{}", out);
    assert_eq!(got.len(), 3, "{}", out);
    assert!(got[1].contains(r#""reasoning_effort":"high""#) && got[2].contains(r#""reasoning_effort":"low""#), "{}", out);
    assert!(got[2].contains("Act on it now") && got[2].contains("thought 3") && !got[2].contains("thought 1 of"), "{}", got[2]);
    assert!(out.contains("changed it"), "{}", out);
}

#[test]
fn a_batch_goes_to_the_end_of_a_file_that_was_there() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = models_and_props(path, NATIVE) {
            return r;
        }
        match n {
            1 => one(n, "command", r#"{"cmd":"printf 'a=1\nb=2' > out.lang"}"#),
            2..=6 => one(n, "command", &format!(r#"{{"cmd":"head -c 9000 /dev/zero | tr '\\0' {}"}}"#, n)),
            7 | 8 => one(n, "write", &format!(r#"{{"path":"out.lang","content":"c{}=3"}}"#, n)),
            9 => one(n, "command", r#"{"cmd":"tr '\\n' '+' < out.lang"}"#),
            _ => sse(&[content("done"), done("stop")]),
        }
    }));
    let out = run(port, "/tests off\n/code-reviewer off\n/steps off\n/command auto\ntranslate it all\n");
    assert!(got.lock().unwrap().last().unwrap().contains("a=1+b=2+c7=3+c8=3+"), "{}", out);
}
