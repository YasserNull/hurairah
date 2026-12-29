// /fission through the whole program against a fake server: each step of /steps runs as a worker with messages
// of its own (the shared prefix and its task), and the main chat gets only a report of each step.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

type Route = Box<dyn Fn(&str, &str, usize) -> String + Send>;

// a fake server: route(path, body, n) gives the reply, n counts the chat requests (the reviewer's too)
fn server(route: Route) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut buf = Vec::new();
            let mut b = [0u8; 65536];
            let (path, body) = loop {
                let n = s.read(&mut b).unwrap_or(0);
                buf.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = t.find("\r\n\r\n") {
                    let len: usize = t.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        break (t.split_whitespace().nth(1).unwrap_or("").to_string(), t[i + 4..].to_string());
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

fn http(ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", ctype, body.len(), body)
}

fn sse(events: &[String]) -> String {
    let mut body = String::new();
    for e in events {
        body.push_str(&format!("data: {}\n\n", e));
    }
    body.push_str("data: [DONE]\n\n");
    http("text/event-stream", &body)
}

fn content(t: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{"content":{}}}}}]}}"#, hurairah::json::Json::str(t).dump())
}

fn done(why: &str) -> String {
    format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{}"}}]}}"#, why)
}

// the reviewer's answer: a request of its own, not streamed
#[allow(dead_code)]
fn reviewed(t: &str) -> String {
    http("application/json", &format!(r#"{{"choices":[{{"message":{{"content":{}}},"finish_reason":"stop"}}]}}"#, hurairah::json::Json::str(t).dump()))
}

fn call(id: &str, name: &str, args: &str) -> String {
    call_at(0, id, name, args)
}

// a second call in the same answer has its own index
fn call_at(i: usize, id: &str, name: &str, args: &str) -> String {
    let a = hurairah::json::Json::str(args).dump();
    format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":{},"id":"{}","type":"function","function":{{"name":"{}","arguments":{}}}}}]}}}}]}}"#, i, id, name, a)
}

const NATIVE: &str = "{% if tools %}{{ tools | tojson }}<tool_call>{\"name\": ...}</tool_call>{% endif %}";

fn base(path: &str) -> Option<String> {
    if path.starts_with("/v1/models") {
        return Some(http("application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#));
    }
    if path.starts_with("/props") {
        return Some(http("application/json", &format!(r#"{{"chat_template":{}}}"#, hurairah::json::Json::str(NATIVE).dump())));
    }
    None
}


// runs hurairah in a folder of its own; gives what it printed and the files asked for, as they are at the end
fn run(port: u16, lines: &str, read: &[&str]) -> (String, Vec<String>) {
    run_looking(port, lines, read, false)
}

// a stand-in for include/look.sh: the file it opens says what is seen ("drawn", else one colour; "broken": an error)
const LOOK: &str = r#"f=$3; echo "$f" >> "$(dirname "$0")/looks"
[ -f "$f" ] || { echo "look: there is no program $f"; exit 1; }
if grep -q unseen "$f"; then echo "look: no picture was taken"; exit 1; fi
echo "the program was still running after $2 seconds"
if grep -q drawn "$f"; then echo "picture: $1, 9x9, 700 colours"; else echo "picture: $1, 9x9, 1 colours"; echo "NOTHING IS DRAWN: the whole picture is one colour."; fi
if grep -q broken "$f"; then echo "the page said:"; echo "error: broken is not defined"; elif grep -q waits "$f"; then echo "the page said:"; echo "error: there is no file /p/late.txt"; else echo "the page said nothing: no error, no console line"; fi
grep -q drawn "$f"
"#;

// look: the looks after each step are taken with the stand-in (in the output's last line: what it opened)
fn run_looking(port: u16, lines: &str, read: &[&str], look: bool) -> (String, Vec<String>) {
    let home = std::env::temp_dir().join(format!("hurairah-fission-agent-{}-{}", std::process::id(), port));
    let _ = std::fs::remove_dir_all(&home);
    let work = home.join("work");
    std::fs::create_dir_all(&work).unwrap();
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
        .env("HURAIRAH_LOOK", if look { std::fs::write(home.join("fake.sh"), LOOK).unwrap(); home.join("fake.sh") } else { "".into() })
        .current_dir(&work)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    let files = read.iter().map(|p| std::fs::read_to_string(work.join(p)).unwrap_or_default()).collect();
    let looks = std::fs::read_to_string(home.join("looks")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&home);
    (format!("{}{}\nlooks: {}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr), looks.replace('\n', ",")), files)
}

// the last user message of a request
#[allow(dead_code)]
fn asked(body: &str) -> String {
    let v = hurairah::json::parse(body).unwrap();
    let m = v.get("messages").and_then(|m| m.as_arr()).unwrap();
    let last = m.iter().rev().find(|x| x.get("role").and_then(|r| r.as_str()) == Some("user")).unwrap();
    last.get("content").and_then(|c| c.as_str()).unwrap_or("").to_string()
}


fn msgs(body: &str) -> Vec<hurairah::json::Json> {
    let v = hurairah::json::parse(body).unwrap();
    v.get("messages").and_then(|m| m.as_arr()).unwrap().to_vec()
}

fn system_of(body: &str) -> String {
    msgs(body)[0].get("content").and_then(|c| c.as_str()).unwrap_or("").to_string()
}

fn tools_of(body: &str) -> String {
    hurairah::json::parse(body).unwrap().get("tools").map(|t| t.dump()).unwrap_or_default()
}

const PLAN: &str = r#"{"items": [{"text": "write one", "context": "a.txt holds the word one"}, {"text": "read one back"}]}"#;

#[test]
fn each_step_is_a_worker_and_the_main_chat_gets_reports() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", PLAN), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            // worker 1
            3 => sse(&[call("c1", "command", r#"{"cmd": "echo one > a.txt && cat a.txt"}"#), done("tool_calls")]),
            4 => sse(&[content("WORKER ONE SAYS: wrote a.txt"), done("stop")]),
            // worker 2
            5 => sse(&[call("c2", "command", r#"{"cmd": "cat a.txt"}"#), done("tool_calls")]),
            6 => sse(&[content("read it"), done("stop")]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\nand now?\n", &["a.txt", ".hurairah/Fission.md"]);
    assert_eq!(files[0], "one\n", "{}", out);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 7, "{}", out);
    // a worker starts with the shared prefix and its task alone
    let w1 = msgs(&got[2]);
    assert_eq!(w1.len(), 2, "{}", got[2]);
    assert!(system_of(&got[2]).contains("working as a worker on one step"), "{}", got[2]);
    let task1 = w1[1].get("content").and_then(|c| c.as_str()).unwrap();
    assert!(task1.starts_with("Your step, 1 of 2: write one") && task1.contains("a.txt holds the word one") && task1.contains("make it"), "{}", task1);
    // no to-do list and no experts in its tools
    assert!(!tools_of(&got[2]).contains("\"todo\"") && !tools_of(&got[2]).contains("\"expert\""), "{}", tools_of(&got[2]));
    // the second worker: the same prefix to the byte, nothing of the first worker's chat, its report only
    assert_eq!(system_of(&got[4]), system_of(&got[2]));
    assert_eq!(tools_of(&got[4]), tools_of(&got[2]));
    assert_eq!(msgs(&got[4]).len(), 2, "{}", got[4]);
    assert!(!got[4].contains("WORKER ONE SAYS"), "{}", got[4]);
    // its report is what hurairah saw: the file the step changed and its check
    assert!(got[4].contains("Step 1/2 Completed: write one · files: a.txt · check `echo one > a.txt && cat a.txt` exit 0"), "{}", got[4]);
    // the main chat comes back: the plan, then the two reports, and none of the workers' turns
    let main = &got[6];
    assert!(!system_of(main).contains("working as a worker"), "{}", main);
    assert!(main.contains("Step 1/2 Completed: write one") && main.contains("Step 2/2 Completed: read one back") && main.contains("and now?"), "{}", main);
    // the worker's own answer comes as its claim, apart from the facts; its tool calls do not come at all
    assert!(main.contains("The worker's own answer (its claim, not checked):\\nWORKER ONE SAYS"), "{}", main);
    assert!(!main.contains("\"c1\"") && !main.contains("\"c2\""), "{}", main);
    assert!(out.contains("· fission: Step 1/2 Completed: write one"), "{}", out);
    // Fission.md: one heading for the request, a task per step
    let log = &files[1];
    assert!(log.starts_with("# Fission Execution Log") && log.contains("UTC · make it\n") && log.contains("### Task 001: write one") && log.contains("### Task 002: read one back"), "{}", log);
    assert!(log.contains("- Files: a.txt") && log.contains("- Check: `cat a.txt` exit 0") && log.contains("- Handoff (from the plan): a.txt holds the word one"), "{}", log);
}

#[test]
fn a_step_whose_check_fails_is_reported_failed() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[call("c1", "command", r#"{"cmd": "echo broken; exit 3"}"#), done("tool_calls")]),
            4 => sse(&[content("Done, it all works."), done("stop")]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[".hurairah/Fission.md"]);
    let _ = got;
    // the worker said it works; hurairah saw the check fail
    assert!(out.contains("· fission: Step 1/1 Failed (check `echo broken; exit 3` exited 3): only step"), "{}", out);
    assert!(files[0].contains("- Status: Failed (check `echo broken; exit 3` exited 3)") && files[0].contains("broken"), "{}", files[0]);
}

#[test]
fn with_fission_off_the_steps_share_the_chat() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", PLAN), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[call("c1", "command", r#"{"cmd": "echo one > a.txt && cat a.txt"}"#), done("tool_calls")]),
            4 => sse(&[content("WORKER ONE SAYS: wrote a.txt"), done("stop")]),
            5 => sse(&[call("c2", "command", r#"{"cmd": "cat a.txt"}"#), done("tool_calls")]),
            6 => sse(&[content("read it"), done("stop")]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 6, "{}", out);
    assert!(got[4].contains("WORKER ONE SAYS") && got[4].contains("Step 2 of 2 on the to-do list"), "{}", got[4]);
    assert!(!out.contains("· fission:"), "{}", out);
}

#[test]
fn a_failed_step_goes_to_the_main_agent_and_is_tried_again() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[call("c1", "command", r#"{"cmd": "exit 3"}"#), done("tool_calls")]),
            4 => sse(&[content("done"), done("stop")]),
            // the main agent decides: try again
            5 => sse(&[content("Retry it as it is."), done("stop")]),
            6 => sse(&[call("c2", "command", r#"{"cmd": "true"}"#), done("tool_calls")]),
            7 => sse(&[content("works now"), done("stop")]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 7, "{}", out);
    let m = msgs(&got[4]);
    let last = m.last().unwrap().get("content").and_then(|c| c.as_str()).unwrap();
    assert!(last.contains("Decide what to do with it") && last.ends_with("1 of 3 tries."), "{}", last);
    assert!(!system_of(&got[4]).contains("working as a worker"));
    // the new worker starts clean, and the step is done this time
    assert_eq!(msgs(&got[5]).len(), 2, "{}", got[5]);
    assert!(got[5].contains("Step 1/1 Failed (check `exit 3` exited 3): only step"), "{}", got[5]);
    assert!(out.contains("· fission: Step 1/1 Completed: only step"), "{}", out);
}

#[test]
fn the_main_agent_may_skip_a_failed_step() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[call("c1", "command", r#"{"cmd": "exit 3"}"#), done("tool_calls")]),
            4 => sse(&[content("done"), done("stop")]),
            5 => sse(&[call("t2", "todo", r#"{"items": [{"text": "only step", "done": true}]}"#), done("tool_calls")]),
            6 => sse(&[content("Skipped: not needed."), done("stop")]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 6, "{}", out);
    assert!(!out.contains("kept open"), "{}", out);
}

#[test]
fn after_some_steps_the_main_agent_checks_that_the_parts_fit() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": ["s1", "s2", "s3", "s4"]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            // three workers, then the main agent's check, then the fourth worker
            3 | 5 | 7 | 10 => sse(&[call(&format!("c{}", n), "command", r#"{"cmd": "true"}"#), done("tool_calls")]),
            9 => sse(&[content("They fit."), done("stop")]),
            _ => sse(&[content(&format!("step answer {}", n)), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 11, "{}", out);
    let m = msgs(&got[8]);
    let last = m.last().unwrap().get("content").and_then(|c| c.as_str()).unwrap();
    assert!(last.starts_with("[Fission check") && !system_of(&got[8]).contains("working as a worker"), "{}", last);
    // the fourth step is a worker again, and its task lists the three before it
    assert!(got[9].contains("Your step, 4 of 4: s4") && got[9].contains("Step 3/4 Completed: s3"), "{}", got[9]);
    assert!(out.contains("the main agent checks that the parts fit"), "{}", out);
}

#[test]
fn on_badpolystrata_the_prefix_is_pinned_once_and_the_main_chat_is_held_once() {
    let (port, got) = server(Box::new(|path, body, n| {
        if path.starts_with("/props") {
            return http("application/json", &format!(r#"{{"build_info":"PolyStrata 0.1.70","chat_template":{}}}"#, hurairah::json::Json::str(NATIVE).dump()));
        }
        if let Some(r) = base(path) {
            return r;
        }
        if body.contains("\"strata_pin\"") {
            return http("application/json", r#"{"choices":[{"index":0,"message":{"role":"assistant","content":""},"finish_reason":"stop"}],"usage":{"prompt_tokens":1234},"strata_pin":{"name":"x","tokens":1234}}"#);
        }
        match n {
            1 | 6 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            2 | 7 => sse(&[content("Planned."), done("stop")]),
            4 | 8 => sse(&[call("c1", "command", r#"{"cmd": "true"}"#), done("tool_calls")]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\nagain\n", &[]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 9, "{}", out);
    let pins: Vec<&String> = got.iter().filter(|b| b.contains("\"strata_pin\"")).collect();
    assert_eq!(pins.len(), 1, "{}", out);
    let pin = hurairah::json::parse(pins[0]).unwrap();
    assert_eq!(pin.get("strata_pin").and_then(|p| p.get("prefill_only")), Some(&hurairah::json::Json::Bool(true)));
    assert_eq!(pin.get("stream"), Some(&hurairah::json::Json::Bool(false)));
    // the pin reads the same system message and tools the workers start with
    assert_eq!(system_of(pins[0]), system_of(&got[3]));
    assert_eq!(tools_of(pins[0]), tools_of(&got[3]));
    assert!(out.contains("workers' prefix pinned (1234 tokens"), "{}", out);
    // a worker's first request holds the main chat; its next ones go on from its own chat, which a side request's
    // end would throw away, and the main chat's are its own
    for i in [3, 7] {
        assert!(got[i].contains("\"strata_side\":true"), "{}: {}", i, got[i]);
    }
    for i in [0, 1, 4, 5, 6, 8] {
        assert!(!got[i].contains("strata_side"), "{}: {}", i, got[i]);
    }
}

// the last chunk with the server's usage: the prompt and what it had cached of it
fn done_usage(why: &str, prompt: u64, cached: u64) -> String {
    format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{}"}}],"usage":{{"prompt_tokens":{},"completion_tokens":5,"prompt_tokens_details":{{"cached_tokens":{}}}}}}}"#, why, prompt, cached)
}

#[test]
fn a_prefix_or_main_chat_read_again_is_said_and_the_work_goes_on() {
    let (port, got) = server(Box::new(|path, body, n| {
        if path.starts_with("/props") {
            return http("application/json", &format!(r#"{{"build_info":"PolyStrata 0.1.70","chat_template":{}}}"#, hurairah::json::Json::str(NATIVE).dump()));
        }
        if let Some(r) = base(path) {
            return r;
        }
        if body.contains("\"strata_pin\"") {
            return http("application/json", r#"{"choices":[],"strata_pin":{"tokens":1234}}"#);
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done_usage("tool_calls", 5000, 0)]),
            2 => sse(&[content("Planned."), done_usage("stop", 5100, 5000)]),
            // the worker's first request: the server had none of the pinned prefix
            4 => sse(&[call("c1", "command", r#"{"cmd": "true"}"#), done_usage("tool_calls", 1500, 0)]),
            5 => sse(&[content("ok"), done_usage("stop", 1600, 1500)]),
            // the main chat again: read again from the start
            6 => sse(&[content("fine"), done_usage("stop", 5300, 10)]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\nand now?\n", &[]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 6, "{}", out);
    assert!(out.contains("· fission: the workers' prefix was read again (cached 0 of 1234 tokens)"), "{}", out);
    assert!(out.contains("· fission: the main chat was read again after the workers (cached 10 of ~"), "{}", out);
    assert!(out.contains("· fission: Step 1/1 Completed: only step"), "{}", out);
}

#[test]
fn a_worker_the_server_failed_goes_to_the_main_agent_with_what_the_server_said() {
    // a real run: step 2's worker failed on the server and the whole request stopped there, with a report that only
    // said "the server failed". Now the report carries the server's words and the main agent decides, as for any
    // step that did not end well
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: 47\r\nConnection: close\r\n\r\n{\"error\":{\"message\":\"the context is too long\"}}".to_string(),
            // the main agent decides: try again
            4 => sse(&[content("Retry it as it is."), done("stop")]),
            5 => sse(&[call("c2", "command", r#"{"cmd": "true"}"#), done("tool_calls")]),
            6 => sse(&[content("works now"), done("stop")]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[".hurairah/fission/step-1.json", ".hurairah/fission/step-1-try-2.json"]);
    let got = got.lock().unwrap();
    assert!(out.contains("Failed (the server failed: ") && out.contains("the context is too long"), "{}", out);
    // each worker's own chat is kept, with how it ended
    assert!(out.contains("· fission: the worker's own chat is in .hurairah/fission/step-1.json"), "{}", out);
    let first = hurairah::json::parse(&files[0]).expect("the first worker's chat");
    assert!(first.get("status").and_then(|s| s.as_str()).unwrap_or("").starts_with("Failed (the server failed"), "{}", files[0]);
    assert!(files[0].contains("working as a worker") && files[0].contains("only step"), "{}", files[0]);
    let second = hurairah::json::parse(&files[1]).expect("the second worker's chat");
    assert_eq!(second.get("status").and_then(|s| s.as_str()), Some("Completed"));
    assert!(files[1].contains("works now"), "{}", files[1]);
    assert!(out.contains("· fission: the main agent decides about the step (try 1 of 3)"), "{}", out);
    assert!(got.len() >= 6, "{}", out);
    assert!(got[3].contains("Decide what to do with it"), "{}", got[3]);
    assert!(out.contains("· fission: Step 1/1 Completed: only step"), "{}", out);
}

#[test]
fn a_git_commit_is_not_a_check_and_a_step_does_not_throw_work_away_unasked() {
    // a real run: step 1's worker ran `git add && git commit` and the report called that its check (exit 0)
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            // a commit runs (the programmer's rule) but is no check; a reset is refused
            3 => sse(&[call("c1", "command", r#"{"cmd": "git init -q . && echo one > a.txt && git add a.txt && git -c user.email=t@t -c user.name=t commit -qm step"}"#), done("tool_calls")]),
            4 => sse(&[call("c2", "command", r#"{"cmd": "git reset --hard"}"#), done("tool_calls")]),
            5 => sse(&[content("Committed, step done."), done("stop")]),
            _ => sse(&[content("ok"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert!(out.contains("git reset in a step: not asked for"), "{}", out);
    assert!(got[4].contains("not run: git reset throws work away"), "{}", got[4]);
    // no check ran: the step did not end well, and the main agent decides
    assert!(out.contains("Step 1/1 Failed (no check ran)"), "{}", out);
    // the worker is told not to commit
    assert!(got[2].contains("you do not push or throw work away with git"), "{}", got[2]);
}

// a fake server that answers each connection on its own thread, so one answer can hang while others go on:
// `hang(n)` true: the reply's head and first piece go out, then nothing for 30 s with the connection open
fn hanging_server(route: Route, hang: fn(usize) -> bool) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    let route = Arc::new(Mutex::new(route));
    thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let (g, route) = (g.clone(), route.clone());
            thread::spawn(move || {
                let mut buf = Vec::new();
                let mut b = [0u8; 65536];
                let (path, body) = loop {
                    let n = s.read(&mut b).unwrap_or(0);
                    buf.extend_from_slice(&b[..n]);
                    let t = String::from_utf8_lossy(&buf).to_string();
                    if let Some(i) = t.find("\r\n\r\n") {
                        let len: usize = t.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                        if buf.len() >= i + 4 + len {
                            break (t.split_whitespace().nth(1).unwrap_or("").to_string(), t[i + 4..].to_string());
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
                if n > 0 && hang(n) {
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                    let _ = s.write_all(format!("{}data: {}\n\n", head, r#"{"choices":[{"delta":{"content":"Writing it all now"}}]}"#).as_bytes());
                    thread::sleep(std::time::Duration::from_secs(30));
                    return;
                }
                let r = route.lock().unwrap()(&path, &body, n);
                let _ = s.write_all(r.as_bytes());
            });
        }
    });
    (port, got)
}

#[test]
fn a_worker_the_server_goes_silent_on_is_stopped_and_goes_to_the_main_agent() {
    // a real run: a worker waited 846 s for an engine that said nothing. With /stall 5, five seconds of nothing
    // stops the answer as the server failing, and the main agent decides (it is told to split the step)
    let (port, got) = hanging_server(
        Box::new(|path, _body, n| {
            if let Some(r) = base(path) {
                return r;
            }
            match n {
                1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
                2 => sse(&[content("Planned."), done("stop")]),
                4 => sse(&[call("t2", "todo", r#"{"items": [{"text": "only step", "done": true}]}"#), done("tool_calls")]),
                _ => sse(&[content("Skipped it."), done("stop")]),
            }
        }),
        |n| n == 3,
    );
    let t = std::time::Instant::now();
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\n/stall 5\nmake it\n", &[]);
    assert!(t.elapsed().as_secs() < 25, "it waited for the server: {:?}", t.elapsed());
    assert!(out.contains("Failed (the server failed: the server sent nothing for 5 s"), "{}", out);
    assert!(out.contains("· fission: the main agent decides about the step (try 1 of 3)"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[3].contains("the server failed or went silent"), "{}", got[3]);
}

// /auto-compact in a worker: the server says the worker's chat is past 75% of a 10000-token context, so its next
// request is a summary of the worker's own chat, and the worker goes on from it; the main chat is not touched
#[test]
fn a_worker_near_the_end_of_the_context_is_compacted_and_goes_on() {
    let (port, got) = server(Box::new(|path, body, _n| {
        if path.starts_with("/v1/models") {
            return http("application/json", r#"{"object":"list","data":[{"id":"m","object":"model","context_length":10000}]}"#);
        }
        if let Some(r) = base(path) {
            return r;
        }
        if body.contains("The context of this chat is nearly full") {
            return http("application/json", &format!(r#"{{"choices":[{{"message":{{"content":{}}},"finish_reason":"stop"}}]}}"#, hurairah::json::Json::str("Goal: the step. Done: ran true.").dump()));
        }
        if hurairah::json::parse(body).ok().and_then(|v| v.get("messages").cloned()).is_none() {
            return sse(&[content("ok"), done("stop")]);
        }
        let worker = system_of(body).contains("working as a worker");
        let has_result = msgs(body).iter().any(|m| m.get("role").and_then(|r| r.as_str()) == Some("tool"));
        let used = |p: u64| format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{}"}}],"usage":{{"prompt_tokens":{},"completion_tokens":100}}}}"#, if has_result { "stop" } else { "tool_calls" }, p);
        if worker {
            if !has_result && !body.contains("Goal: the step.") {
                return sse(&[call("c1", "command", r#"{"cmd": "true"}"#), used(7700)]);
            }
            return sse(&[content("WORKER FINISHED"), used(2000)]);
        }
        if body.contains("Step 1/1") {
            return sse(&[content("fine"), done("stop")]);
        }
        if has_result {
            return sse(&[content("Planned."), done("stop")]);
        }
        sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")])
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\nand now?\n", &[".hurairah/fission/step-1.json"]);
    let got = got.lock().unwrap();
    let sums: Vec<&String> = got.iter().filter(|b| b.contains("The context of this chat is nearly full")).collect();
    assert_eq!(sums.len(), 1, "{}", out);
    // the summary request is the worker's chat, with its own system message
    assert!(system_of(sums[0]).contains("working as a worker"), "{}", sums[0]);
    // the worker's request after it: the summary, then its task with the note that work on it had started
    let after = got.iter().find(|b| b.contains("Goal: the step.") && !b.contains("The context of this chat is nearly full")).expect("a request after the summary");
    let m = msgs(after);
    assert_eq!(m.len(), 4, "{}", after);
    assert!(system_of(after).contains("working as a worker"));
    let task = m[3].get("content").and_then(|c| c.as_str()).unwrap();
    assert!(task.starts_with("Your step, 1 of 1: only step") && task.ends_with(hurairah::compact::CONTINUE_NOTE), "{}", task);
    assert!(m[1].get("content").and_then(|c| c.as_str()).unwrap().contains("--- command ---"), "{}", after);
    // the main chat gets the step's report as usual, and its own messages are whole
    assert!(out.contains("· fission: Step 1/1 Completed: only step"), "{}", out);
    let main = got.iter().find(|b| b.contains("Step 1/1")).unwrap();
    assert!(msgs(main).iter().all(|x| !hurairah::compact::is_summary(x)) && !main.contains("Goal: the step."), "{}", main);
    // the worker's file keeps its whole chat: the part before the compaction too
    assert!(files[0].contains("\"c1\"") && files[0].contains("WORKER FINISHED"), "{}", files[0]);
}

#[test]
fn a_worker_cut_short_twice_by_repeats_goes_to_the_main_agent() {
    // a real run: step 1's worker repeated itself, and the whole request stopped. A worker whose turns are cut short
    // twice now goes to the main agent like any step that did not end well
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            // the main agent's turn: skip the step
            _ if body.contains("Decide what to do with it") && !body.contains("Skipped") => sse(&[call("t2", "todo", r#"{"items": [{"text": "only step", "done": true}]}"#), done("tool_calls")]),
            _ if body.contains("Decide what to do with it") => sse(&[content("Skipped: it loops."), done("stop")]),
            n if n < 40 => sse(&[call(&format!("c{}", n), "command", r#"{"cmd": "echo stuck"}"#), done("tool_calls")]),
            _ => sse(&[content("runaway"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    assert!(out.contains("· step 1/1: its worker was cut short twice: the main agent decides about it"), "{}", out);
    assert!(out.contains("Failed (its worker's turns were cut short twice"), "{}", out);
    assert!(out.contains("· fission: the main agent decides about the step (try 1 of 3)"), "{}", out);
    assert!(!out.contains("runaway"), "{}", out);
    let _ = got;
}

#[test]
fn a_worker_that_only_reads_until_its_calls_are_over_is_not_done() {
    // a real run: a step's worker read files for all its calls, said that nothing was written yet, said it again in its
    // second turn, and the step was reported Completed on a `sed` that exited 0
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if body.contains("working as a worker on one step") {
            // the second turn, and the limit's request with no tools: words only
            if body.contains("stopped before it was done") || !body.contains("\"tools\"") {
                return sse(&[content("I reached the limit, nothing is written yet."), done("stop")]);
            }
            return sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "ls -d / 2>/dev/null; sed -n '{}p' /etc/hostname"}}"#, n)), done("tool_calls")]);
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            _ if body.contains("Decide what to do with it") && !body.contains("Skipped") => sse(&[call("t2", "todo", r#"{"items": [{"text": "only step", "done": true}]}"#), done("tool_calls")]),
            _ if n > 60 => sse(&[content("runaway"), done("stop")]),
            _ => sse(&[content("Skipped."), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/calls 8\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    assert!(out.contains("Failed (its worker's turns were cut short twice (repeats or the call limit), and it wrote no file)"), "{}", out);
    assert!(!out.contains("Step 1/1 Completed") && !out.contains("runaway"), "{}", out);
    let got = got.lock().unwrap();
    // told at half of its calls, once, and again when it goes on
    assert!(got.iter().any(|b| b.contains("4 of this turn's 8 tool calls are used and this step has written no file yet")), "{}", out);
    let last = got.iter().filter(|b| b.contains("stopped before it was done")).last().unwrap();
    assert_eq!(last.matches("tool calls are used and this step").count(), 1, "{}", last);
    assert!(last.contains("No file was written in this step so far"), "{}", last);
}

#[test]
fn a_look_at_a_file_does_not_take_back_a_failed_build() {
    let (port, _got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if body.contains("working as a worker on one step") {
            return match msgs(body).len() {
                2 => sse(&[call("w1", "write", r#"{"path": "a.sh", "content": "exit 4"}"#), done("tool_calls")]),
                4 => sse(&[call("w2", "command", r#"{"cmd": "sh a.sh"}"#), done("tool_calls")]),
                6 => sse(&[call("w3", "command", r#"{"cmd": "sed -n '1p' a.sh"}"#), done("tool_calls")]),
                _ => sse(&[content("All done."), done("stop")]),
            };
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            _ if body.contains("Decide what to do with it") && !body.contains("Skipped") => sse(&[call("t2", "todo", r#"{"items": [{"text": "only step", "done": true}]}"#), done("tool_calls")]),
            _ => sse(&[content("Skipped."), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    assert!(out.contains("Failed (check `sh a.sh` exited 4)") && !out.contains("Step 1/1 Completed"), "{}", out);
}

#[test]
fn a_step_that_leaves_a_table_of_zeros_is_told_and_not_completed() {
    // a real run's step wrote its font data as all zeros: the write says so at once, and the step is not completed
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let zeros = format!("const unsigned char font[] = {{ {} }};\n", vec!["0x00"; 64].join(", "));
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "write font.h"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[call("w1", "write", &hurairah::json::Json::obj(vec![("path", hurairah::json::Json::str("font.h")), ("content", hurairah::json::Json::str(&zeros))]).dump()), done("tool_calls")]),
            4 => sse(&[call("c1", "command", r#"{"cmd": "cat font.h"}"#), done("tool_calls")]),
            _ if body.contains("Decide what to do with it") && !body.contains("t9") => sse(&[call("t9", "todo", r#"{"items": [{"text": "write font.h", "done": true}]}"#), done("tool_calls")]),
            _ => sse(&[content("ok then"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert!(got[3].contains("64 zero values in a row") && got[3].contains("it is a placeholder"), "{}", &got[3][got[3].len().saturating_sub(500)..]);
    assert!(out.contains("Failed (font.h holds 64 zero values in a row: placeholder data"), "{}", out);
}

#[test]
fn each_worker_thinks_at_its_steps_level_with_medium_by_default() {
    // a worker got no thinking level at all (the plan's effort lines were in the main chat) and thought at the
    // server's default; now each step's turn sends the level its list item has, medium when it has none
    let (port, got) = server(Box::new(|path, _body, n| {
        if path.starts_with("/v1/models") {
            return http("application/json", r#"{"object":"list","data":[{"id":"m","object":"model","supported_reasoning_efforts":["none","low","medium","high"]}]}"#);
        }
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "first", "effort": "low"}, {"text": "second"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 | 5 => sse(&[call(&format!("c{}", n), "command", r#"{"cmd": "true"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("done {}", n)), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert!(got[2].contains(r#""reasoning_effort":"low""#), "{}", out);
    assert!(got[4].contains(r#""reasoning_effort":"medium""#), "{}", &got[4][..300.min(got[4].len())]);
}

#[test]
fn a_done_step_said_in_other_words_gets_no_second_worker() {
    // a real run's main agent sent its list again with the done steps in other words, and each went to a worker again
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": ["reader part 1: split the lines", "reader part 2: make the records", "writer: put the records out", "run it all"]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 | 5 | 7 | 11 => sse(&[call(&format!("c{}", n), "command", r#"{"cmd": "true"}"#), done("tool_calls")]),
            // the check after three steps: the list again, the done steps shorter
            9 => sse(&[call("t2", "todo", r#"{"items": [{"text": "reader part 1: lines", "done": true}, {"text": "reader part 2: records", "done": true}, {"text": "writer: records out", "done": true}, {"text": "run it all"}]}"#), done("tool_calls")]),
            _ => sse(&[content(&format!("step answer {}", n)), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 12, "{}", out);
    assert!(got[10].contains("Your step, 4 of 4: run it all"), "{}", got[10]);
    assert!(!out.contains("kept open"), "{}", out);
}

#[test]
fn a_step_reworded_in_its_own_turn_is_closed_once() {
    // with the steps in the chat: the model changes the text of the step it is on and leaves it open
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": ["write the reader", "run it all"]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[call("t2", "todo", r#"{"items": ["write the reader with its error", "run it all"]}"#), call_at(1, "c1", "command", r#"{"cmd": "true"}"#), done("tool_calls")]),
            5 => sse(&[call("c2", "command", r#"{"cmd": "test -d ."}"#), done("tool_calls")]),
            _ => sse(&[content(&format!("step answer {}", n)), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\nmake it\n", &[]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 6, "{}", out);
    assert!(asked(&got[4]).starts_with("Step 2 of 2 on the to-do list: run it all"), "{}", asked(&got[4]));
}

#[test]
fn a_step_that_never_ends_well_has_three_workers_however_it_is_said() {
    // a real run's main agent wrote a failing step anew after each worker, or split it, and its tries began again
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if n == 0 {
            return http("application/json", "{}");
        }
        let planned = |items: &str| sse(&[call(&format!("t{}", n), "todo", &format!(r#"{{"items": [{}]}}"#, items)), done("tool_calls")]);
        if body.contains("working as a worker on one step") {
            return match msgs(body).len() {
                2 => sse(&[call(&format!("c{}", n), "command", r#"{"cmd": "exit 3"}"#), done("tool_calls")]),
                _ => sse(&[content(&format!("worker answer {}", n)), done("stop")]),
            };
        }
        let last = msgs(body).last().unwrap().dump();
        match n {
            1 => planned(r#""write the reader of the lines", "run it all""#),
            // said in other words, then split in two with other names
            _ if last.contains("1 of 3 tries") => planned(r#""write the reader of the lines again, smaller", "run it all""#),
            _ if last.contains("2 of 3 tries") => planned(r#""first half", "second half", "run it all""#),
            _ => sse(&[content(&format!("answer {}", n)), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    let workers = got.iter().filter(|b| b.contains("working as a worker on one step") && msgs(b).len() == 2).count();
    assert_eq!(workers, 3, "{}", out);
    assert!(out.contains("the step had 3 workers and still did not end well: the steps stop here"), "{}", out);
}

#[test]
fn a_step_out_of_tries_is_passed_over_and_the_steps_go_on() {
    // a real run spent hours on how one part looked, against a check that expected a wrong value, and the parts after
    // it were never written
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if n == 0 {
            return http("application/json", "{}");
        }
        if body.contains("working as a worker on one step") {
            let cmd = if body.contains("Your step, 1 of 2") { "exit 3" } else { "echo pass > b.py && cat b.py" };
            return match msgs(body).len() {
                2 => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "{}"}}"#, cmd)), done("tool_calls")]),
                _ => sse(&[content(&format!("worker answer {}", n)), done("stop")]),
            };
        }
        if n == 1 {
            return sse(&[call("t1", "todo", r#"{"items": ["how it looks", "the part that works"]}"#), done("tool_calls")]);
        }
        if msgs(body).last().unwrap().dump().contains("[Fission: a step had all its tries") {
            return sse(&[call("t2", "todo", r#"{"items": [{"text": "how it looks", "done": true}, {"text": "the part that works"}]}"#), done("tool_calls")]);
        }
        sse(&[content(&format!("answer {}", n)), done("stop")])
    }));
    let (out, files) = run(port, "/command auto\n/code-reviewer off\n/fission on\nmake it\n", &[".hurairah/Fission.md"]);
    let got = got.lock().unwrap();
    let tasks: Vec<String> = got.iter().filter(|b| b.contains("working as a worker on one step") && msgs(b).len() == 2).map(|b| asked(b)).collect();
    assert_eq!(tasks.len(), 4, "{}", out);
    assert!(tasks[3].starts_with("Your step, 2 of 2: the part that works"), "{}", tasks[3]);
    // the check is doubted from the third worker on, in its task: the prefix stays the same to the byte
    let doubted: Vec<bool> = tasks.iter().map(|t| t.contains("The check may be what is wrong")).collect();
    assert_eq!(doubted, vec![false, false, true, false]);
    let systems: std::collections::HashSet<String> = got.iter().filter(|b| b.contains("working as a worker on one step")).map(|b| system_of(b)).collect();
    assert_eq!(systems.len(), 1);
    // the main agent is told so too, after the second one
    let main: Vec<String> = got.iter().filter(|b| !b.contains("working as a worker on one step")).map(|b| asked(b)).collect();
    assert!(main.iter().any(|m| m.contains("1 of 3 tries") && !m.contains("whether its check is wrong")), "{:?}", main);
    assert!(main.iter().any(|m| m.contains("2 of 3 tries") && m.contains("whether its check is wrong")), "{:?}", main);
    // it is never shown as completed: said when it is passed over, at the end, and to the testing turn
    assert!(out.contains("passed over, not completed (its last worker did not end well): how it looks"), "{}", out);
    assert!(out.contains("· not completed, passed over: how it looks"), "{}", out);
    assert!(main.iter().any(|m| m.contains("not completed, so say plainly in your answer that they are not done: how it looks.")), "{:?}", main);
    assert!(!files[0].contains("how it looks\n\n- Step: 1 of 2\n- Status: Completed"), "{}", files[0]);
}

#[test]
fn a_step_passed_over_and_opened_again_does_not_stop_the_steps() {
    // the check after three steps sends the list again with the step passed over open, in other words
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if n == 0 {
            return http("application/json", "{}");
        }
        if body.contains("working as a worker on one step") {
            let cmd = if body.contains("Your step, 1 of 5") { "exit 3" } else { "true" };
            return match msgs(body).len() {
                2 => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "{}"}}"#, cmd)), done("tool_calls")]),
                _ => sse(&[content(&format!("worker answer {}", n)), done("stop")]),
            };
        }
        let last = msgs(body).last().unwrap().dump();
        let list = |first: &str, d: bool, rest: bool| sse(&[call(&format!("t{}", n), "todo", &format!(r#"{{"items": [{{"text": "{}", "done": {}}}, {{"text": "s2", "done": {}}}, {{"text": "s3", "done": {}}}, {{"text": "s4", "done": {}}}, "s5"]}}"#, first, d, rest, rest, rest)), done("tool_calls")]);
        if n == 1 {
            return list("how the first part looks", false, false);
        }
        if last.contains("[Fission: a step had all its tries") {
            return list("how the first part looks", true, false);
        }
        if last.contains("[Fission check") {
            return list("the first part looks right", false, true);
        }
        sse(&[content(&format!("answer {}", n)), done("stop")])
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    let tasks: Vec<String> = got.iter().filter(|b| b.contains("working as a worker on one step") && msgs(b).len() == 2).map(|b| asked(b)).collect();
    assert_eq!(tasks.len(), 7, "{}", out);
    assert!(tasks[6].starts_with("Your step, 5 of 5: s5"), "{}", tasks[6]);
    assert!(!out.contains("the steps stop here"), "{}", out);
    assert!(out.contains("· not completed, passed over: the first part looks right"), "{}", out);
}

#[test]
fn on_badpolystrata_a_worker_right_after_another_does_not_take_the_held_chats_place() {
    // the engine holds one chat at a time: a second side request would hold the first worker's and drop the main one
    let (port, got) = server(Box::new(|path, body, n| {
        if path.starts_with("/props") {
            return http("application/json", &format!(r#"{{"build_info":"PolyStrata 0.1.70","chat_template":{}}}"#, hurairah::json::Json::str(NATIVE).dump()));
        }
        if let Some(r) = base(path) {
            return r;
        }
        if body.contains("\"strata_pin\"") {
            return http("application/json", r#"{"choices":[],"strata_pin":{"tokens":1234}}"#);
        }
        if n == 1 {
            return sse(&[call("t1", "todo", r#"{"items": ["s1", "s2", "s3", "s4"]}"#), done("tool_calls")]);
        }
        if body.contains("working as a worker on one step") && msgs(body).len() == 2 {
            return sse(&[call(&format!("c{}", n), "command", r#"{"cmd": "true"}"#), done("tool_calls")]);
        }
        sse(&[content(&format!("answer {}", n)), done("stop")])
    }));
    let (out, _) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    // three workers, the main agent's check, the fourth worker: the main chat is held before the first and the fourth
    let side: Vec<bool> = got.iter().filter(|b| b.contains("working as a worker on one step") && !b.contains("\"strata_pin\"")).map(|b| b.contains("\"strata_side\":true")).collect();
    assert_eq!(side, vec![true, false, false, false, false, false, true, false], "{}", out);
}

// a worker that writes a program, runs `check` on it, and then asks for the same listing again and again
fn looping_after(check: &'static str) -> (String, Vec<String>, String) {
    let (port, got) = server(Box::new(move |path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if n == 0 {
            return http("application/json", "{}");
        }
        if body.contains("working as a worker on one step") {
            return match msgs(body).len() {
                2 => sse(&[call(&format!("w{}", n), "write", r#"{"path": "a.sh", "content": "echo works"}"#), done("tool_calls")]),
                4 => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "{}"}}"#, check)), done("tool_calls")]),
                _ => sse(&[call(&format!("g{}", n), "command", r#"{"cmd": "git status"}"#), done("tool_calls")]),
            };
        }
        if n == 1 {
            return sse(&[call("t1", "todo", r#"{"items": ["only step"]}"#), done("tool_calls")]);
        }
        sse(&[content(&format!("answer {}", n)), done("stop")])
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[".hurairah/Fission.md"]);
    let got = got.lock().unwrap().clone();
    (out, got, files[0].clone())
}

#[test]
fn a_worker_that_repeats_itself_after_its_check_passed_is_done() {
    let (out, got, log) = looping_after("sh a.sh");
    assert!(out.contains("its check passed and it repeats itself: asking it to end"), "{}", out);
    assert!(got.iter().any(|b| b.contains("its last check passed (`sh a.sh` exited 0)")), "{}", out);
    assert!(out.contains("· fission: Step 1/1 Completed: only step"), "{}", out);
    assert!(log.contains("- Status: Completed") && !log.contains("Failed"), "{}", log);
}

#[test]
fn a_worker_that_repeats_itself_with_no_proof_is_not_done() {
    // it failed, its exit code is hidden, or it only looked at the file
    for check in ["sh a.sh && exit 3", "sh a.sh; echo $?", "cat a.sh"] {
        let (out, _, log) = looping_after(check);
        assert!(!out.contains("asking it to end"), "{}: {}", check, out);
        assert!(log.contains("Failed (its worker's turns were cut short twice") && !log.contains("- Status: Completed"), "{}: {}", check, log);
    }
}

// a testing turn that finds a fault adds a step for it: `more` tells whether every test does, or the first alone
fn tests_that_add_steps(more: bool) -> (String, usize) {
    let (port, got) = server(Box::new(move |path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if n == 0 || n > 60 {
            return sse(&[content("runaway"), done("stop")]);
        }
        let last = msgs(body).last().map(|m| m.dump()).unwrap_or_default();
        let worker = system_of(body).contains("working as a worker on one step");
        let tests = body.matches("Now test the work before you call it done").count();
        match n {
            1 => return sse(&[call("t1", "todo", r#"{"items": [{"text": "write it"}]}"#), done("tool_calls")]),
            2 => return sse(&[content("Planned."), done("stop")]),
            _ => {}
        }
        let answers_a_tool = msgs(body).last().and_then(|m| m.get("role").and_then(|r| r.as_str()).map(|r| r == "tool")).unwrap_or(false);
        if worker {
            return match answers_a_tool {
                false => sse(&[call(&format!("w{}", n), "command", &format!(r#"{{"cmd": "echo 'echo {}' >> app.sh; sh app.sh"}}"#, n)), done("tool_calls")]),
                true => sse(&[content(&format!("Step done {}.", n)), done("stop")]),
            };
        }
        if last.contains("Now test the work before you call it done") && !answers_a_tool {
            return sse(&[call(&format!("r{}", n), "command", &format!(r#"{{"cmd": "sh app.sh; echo test {}"}}"#, n)), done("tool_calls")]);
        }
        if answers_a_tool && (more || tests == 1) && !msgs(body).iter().rev().take(2).any(|m| m.dump().contains("fix fault")) {
            return sse(&[call(&format!("a{}", n), "todo", &format!(r#"{{"items": [{{"text": "write it", "done": true}}, {{"text": "fix fault {}"}}]}}"#, n)), done("tool_calls")]);
        }
        if more || tests == 1 {
            return sse(&[content(&format!("Fault {}.\nResult: fails - fault", n)), done("stop")]);
        }
        sse(&[content("All seen.\nResult: works"), done("stop")])
    }));
    let (out, _) = run(port, "/command auto\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let n = got.lock().unwrap().len();
    (out, n)
}

#[test]
fn steps_a_test_adds_are_tested_again_and_a_test_that_shows_them_working_ends_the_request() {
    let (out, n) = tests_that_add_steps(false);
    assert_eq!(out.matches("testing them").count(), 2, "{}", out);
    assert!(out.contains("Completed: fix fault") && out.contains("All seen.") && !out.contains("not shown to work"), "{} {}", n, out);
}

#[test]
fn tests_that_add_a_step_each_time_do_not_go_on_for_ever() {
    let (out, n) = tests_that_add_steps(true);
    assert!(!out.contains("runaway") && n < 40, "{} {}", n, out);
    assert_eq!(out.matches("testing them").count(), 3, "{}", out);
    assert!(out.contains("· this work is not shown to work: fails - fault (the last test's result; the steps after it were not tested)"), "{}", out);
}

#[test]
fn a_testing_turn_after_the_last_step_was_marked_done_keeps_its_tools() {
    // a real run: the main agent marked the last step done, the "finish this planning answer in text only, no tool runs"
    // of that turn stayed on, and the testing turns could run nothing: "Plan, to run next turn: ..." ended the request
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let testing = n > 0 && msgs(body).iter().any(|m| m.dump().contains("Now test the work before you call it done"));
        let ran = n > 0 && msgs(body).iter().filter(|m| m.get("role").and_then(|r| r.as_str()) == Some("tool")).any(|m| m.dump().contains("seen working"));
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "only step"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[call("c1", "command", r#"{"cmd": "echo 'echo seen working' > app.sh; exit 3"}"#), done("tool_calls")]),
            4 => sse(&[content("Done."), done("stop")]),
            5 => sse(&[call("t2", "todo", r#"{"items": [{"text": "only step", "done": true}]}"#), done("tool_calls")]),
            6 => sse(&[content("Marked done: it is there."), done("stop")]),
            // the testing turn puts the list in order first, then runs the program
            7 if testing => sse(&[call("t3", "todo", r#"{"items": [{"text": "only step", "done": true}, {"text": "tested", "done": true}]}"#), done("tool_calls")]),
            8 if testing => sse(&[call("c2", "command", r#"{"cmd": "sh app.sh"}"#), done("tool_calls")]),
            _ if ran => sse(&[content("Seen.\nResult: works"), done("stop")]),
            _ => sse(&[content(&format!("Plan, to run next turn {}.", n)), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    for b in got.iter().filter(|b| b.contains("Now test the work before you call it done")) {
        assert!(!b.contains("Finish this planning answer now in text only") && tools_of(b).contains("\"command\""), "{}\n{}", b, out);
    }
    // the line it added as done is what it did, not a step for a worker
    assert!(!out.contains("kept open") && !out.contains("step 2/2"), "{}", out);
    assert!(got.len() >= 9 && !out.contains("not shown to work") && !out.contains("next turn"), "{} {}", got.len(), out);
}

#[test]
fn the_result_is_opened_after_each_step_and_a_fault_goes_back_to_the_step_that_made_it() {
    // a real run's page never drew anything: its steps were looked at through a server of their own or not at all, and
    // the fault of the first one was found after hours
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let steps = r#""items": [{"text": "the values in v.txt"}, {"text": "the page in page.html", "shows": "a red disc in the middle"}, {"text": "the notes in n.txt"}]"#;
        match n {
            1 => sse(&[call("t1", "todo", &format!("{{{}}}", steps)), done("tool_calls")]),
            2 => sse(&[call("t2", "todo", &format!("{{{}, \"open\": \"open page.html in the browser\"}}", steps)), done("tool_calls")]),
            3 => sse(&[content("Planned."), done("stop")]),
            // nothing to open yet, and nothing it was to show: this step ends on its check
            4 => sse(&[call("w1", "write", r#"{"path": "v.txt", "content": "1\n"}"#), done("tool_calls")]),
            5 => sse(&[call("c1", "command", r#"{"cmd": "sh -c 'test -f v.txt'"}"#), done("tool_calls")]),
            // it opens the page its own way, which is no look at what the user opens
            7 => sse(&[call("w2", "write", r#"{"path": "page.html", "content": "broken\n"}"#), done("tool_calls")]),
            8 => sse(&[call("c2", "command", r#"{"cmd": "sh -c 'echo looked at http://localhost:1/page.html'"}"#), done("tool_calls")]),
            10 => sse(&[call("e1", "edit", r#"{"path": "page.html", "old": "broken", "new": "drawn"}"#), done("tool_calls")]),
            12 => sse(&[call("w3", "write", r#"{"path": "n.txt", "content": "n\n"}"#), done("tool_calls")]),
            13 => sse(&[call("c3", "command", r#"{"cmd": "sh -c 'test -f n.txt'"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, files) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &["page.html"], true);
    let got = got.lock().unwrap();
    assert!(asked(&got[1]).contains("exactly as the user will open it") || got[1].contains("exactly as the user will open it"), "{}", out);
    assert!(out.contains("· opened after each step, as the user does: page.html"), "{}", out);
    assert!(asked(&got[6]).contains("What must be seen when this step is done: a red disc in the middle."), "{}", asked(&got[6]));
    assert!(out.contains("· step 2/3: opened page.html: broken is not defined"), "{}", out);
    let fix = asked(&got[9]);
    assert!(fix.contains("it does not work: broken is not defined") && fix.contains("NOTHING IS DRAWN") && fix.contains("What must be seen now: a red disc"), "{}", fix);
    assert!(out.contains("· step 2/3: opened page.html: it shows something and reports no error"), "{}", out);
    assert!(out.contains("Step 1/3 Completed") && out.contains("Step 2/3 Completed") && out.contains("Step 3/3 Completed"), "{}", out);
    assert!(out.ends_with("looks: page.html,page.html,page.html,"), "{}", out);
    assert_eq!(files[0], "drawn\n");
}

#[test]
fn a_picture_that_is_right_is_compared_once_with_what_the_step_was_to_show() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "the page", "shows": "a red disc"}], "open": "page.html"}"#), done("tool_calls")]),
            3 => sse(&[call("w1", "write", r#"{"path": "page.html", "content": "drawn\n"}"#), done("tool_calls")]),
            4 => sse(&[call("c1", "command", r#"{"cmd": "sh -c 'test -f page.html'"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    let got = got.lock().unwrap();
    assert!(asked(&got[5]).contains("Compare the two") && asked(&got[5]).contains("a red disc"), "{}", out);
    assert!(out.contains("Step 1/1 Completed") && out.ends_with("looks: page.html,"), "{}", out);
    assert_eq!(got.iter().filter(|b| asked(b).contains("Compare the two")).count(), 1);
}

#[test]
fn the_last_steps_picture_is_left_to_the_testing_turn() {
    // the testing turn opens the result again and goes through the request: the comparison just before it was the same
    // work twice. A step with others after it is compared as before
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "the page", "shows": "a red disc"}, {"text": "the frame", "shows": "a blue frame"}], "open": "page.html"}"#), done("tool_calls")]),
            3 => sse(&[call("w1", "write", r#"{"path": "page.html", "content": "drawn\n"}"#), done("tool_calls")]),
            4 | 8 => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "sh -c 'test {} -gt 0'"}}"#, n)), done("tool_calls")]),
            7 => sse(&[call("e1", "edit", r#"{"path": "page.html", "old": "drawn", "new": "drawn framed"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {}.\nResult: works", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/code-reviewer off\n/experts off\n/fission on\nmake it\n", &[], true);
    let got = got.lock().unwrap();
    assert!(out.contains("Step 2/2 Completed") && out.contains("· tests: "), "{}", out);
    let compared: Vec<&String> = got.iter().filter(|b| asked(b).contains("Compare the two")).collect();
    assert!(compared.len() == 1 && asked(compared[0]).contains("a red disc"), "{} compared\n{}", compared.len(), out);
}

#[test]
fn a_step_whose_result_never_works_does_not_end_well_and_the_request_ends() {
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if n == 0 || n > 60 {
            return sse(&[content("runaway"), done("stop")]);
        }
        let tool = msgs(body).last().and_then(|m| m.get("role").and_then(|r| r.as_str()).map(|r| r == "tool")).unwrap_or(false);
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "the page", "shows": "a disc"}, {"text": "the rest"}], "open": "page.html"}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            _ if system_of(body).contains("working as a worker on one step") && !tool => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "sh -c 'echo {} >> page.html'"}}"#, n)), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    let n = got.lock().unwrap().len();
    assert!(out.contains("nothing is drawn: the whole picture is one colour") && out.contains("Step 1/2 Failed"), "{}", out);
    // three workers of a turn and two to fix it each, and the main agent's turns between them
    assert!(n < 45 && !out.contains("runaway"), "{} requests\n{}", n, out);
    assert!(!out.contains("Step 1/2 Completed"), "{}", out);
}

#[test]
fn a_check_that_was_cut_off_runs_once_more_and_a_passed_test_is_not_followed_by_not_completed() {
    // a real run ended with "Result: works" and then, in red, "not completed" for a step whose work was right: its check
    // had been stopped by a signal
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if n == 0 || n > 60 {
            return sse(&[content("runaway"), done("stop")]);
        }
        let tool = msgs(body).last().and_then(|m| m.get("role").and_then(|r| r.as_str()).map(|r| r == "tool")).unwrap_or(false);
        let ask = asked(body);
        if body.contains("working as a worker on one step") {
            // the first step's check is always stopped; the second one's ends when it is asked to
            let ends = ask.contains("Run a check that ends by itself") && ask.contains("the second");
            let cmd = if ends { format!("sh -c 'echo {} >> b.sh'", n) } else { format!("sh -c 'echo {} >> b.sh; kill -9 $PPID'", n) };
            return if tool { sse(&[content(&format!("Turn {} done.", n)), done("stop")]) } else { sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "{}"}}"#, cmd)), done("tool_calls")]) };
        }
        if n == 1 {
            return sse(&[call("t1", "todo", r#"{"items": ["the first", "the second"]}"#), done("tool_calls")]);
        }
        if !tool && ask.contains("[Fission: a step had all its tries") {
            return sse(&[call("t2", "todo", r#"{"items": [{"text": "the first", "done": true}, {"text": "the second"}]}"#), done("tool_calls")]);
        }
        if !tool && ask.contains("Now test the work") {
            return sse(&[call("r1", "command", r#"{"cmd": "sh -c 'test -s b.sh'"}"#), done("tool_calls")]);
        }
        sse(&[content(&format!("All seen, {}.\nResult: works", n)), done("stop")])
    }));
    let (out, _) = run(port, "/command auto\n/code-reviewer off\n/fission on\nmake it\n", &[]);
    let got = got.lock().unwrap();
    // once for each worker: three of the first step, one of the second
    assert_eq!(out.matches("its check did not finish, asking for one that ends").count(), 4, "{}", out);
    assert!(got.iter().any(|b| asked(b).contains("Run a check that ends by itself")), "{}", out);
    assert!(out.contains("Step 2/2 Completed") && !out.contains("Step 1/2 Completed"), "{}", out);
    assert!(out.contains("· passed over, their own check never passed: the first (the last test says the work works)"), "{}", out);
    assert!(!out.contains("· not completed, passed over"), "{}", out);
}

#[test]
fn a_blank_picture_before_a_later_step_draws_is_passed_on_and_told_to_it() {
    // a real plan named too early what is seen: the first step may stay blank after its turns to fix it, the last not
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if n == 0 || n > 60 {
            return sse(&[content("runaway"), done("stop")]);
        }
        let tool = msgs(body).last().and_then(|m| m.get("role").and_then(|r| r.as_str()).map(|r| r == "tool")).unwrap_or(false);
        let word = if body.contains("Your step, 2 of 2") { "drawn" } else { "empty" };
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "the frame", "shows": "a grey frame"}, {"text": "the disc", "shows": "a red disc"}], "open": "page.html"}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            _ if body.contains("working as a worker on one step") && !tool => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "sh -c 'echo {} {} >> page.html'"}}"#, word, n)), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    let got = got.lock().unwrap();
    assert!(out.contains("Step 1/2 Completed") && out.contains("Step 2/2 Completed"), "{}", out);
    assert_eq!(out.matches("nothing is drawn: the whole picture is one colour").count(), 3, "{}", out);
    assert!(got.iter().any(|b| asked(b).starts_with("Your step, 2 of 2") && asked(b).contains("Nothing has been drawn there so far")), "{}", out);
}

#[test]
fn a_page_the_user_opens_from_disk_is_never_looked_at_through_a_server() {
    // a real plan said "start a server, then http://localhost:8000/index.html" for a request that opens the page from
    // disk; the page could not load from there, and no look would have shown it
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let list = |open: &str, id: usize| sse(&[call(&format!("t{}", id), "todo", &format!(r#"{{"items": [{{"text": "the page, try {}", "shows": "a red disc"}}], "open": "{}"}}"#, id, open)), done("tool_calls")]);
        match n {
            1 => list("python3 -m http.server, then http://localhost:8000/page.html", 1),
            // the same again: saved, and opened from disk all the same
            2 => list("http://localhost:8000/page.html", 2),
            4 => sse(&[call("w1", "write", r#"{"path": "page.html", "content": "drawn\n"}"#), done("tool_calls")]),
            5 => sse(&[call("c1", "command", r#"{"cmd": "sh -c 'test -f page.html'"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake page.html, opened from disk\n", &[], true);
    let got = got.lock().unwrap();
    assert!(got[1].contains("the user opens page.html itself, from disk"), "{}", out);
    assert!(out.contains("· opened after each step, as the user does: page.html"), "{}", out);
    assert!(out.contains("Step 1/1 Completed") && out.ends_with("looks: page.html,"), "{}", out);
}

#[test]
fn a_steps_own_look_at_a_page_that_waits_for_a_later_file_is_no_failed_check() {
    // a real step looked at the page as it was told to; the page was blank, for a file that the next step writes, and
    // the look's exit code 1 failed the step three times
    let (port, _got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "the page", "shows": "a red disc"}, {"text": "the rest in late.txt"}], "open": "page.html"}"#), done("tool_calls")]),
            3 => sse(&[call("w1", "write", r#"{"path": "page.html", "content": "waits\n"}"#), done("tool_calls")]),
            4 => {
                let look = asked(body).split("with `").nth(1).unwrap().split('`').next().unwrap().to_string();
                sse(&[call("c1", "command", &format!(r#"{{"cmd": {}}}"#, hurairah::json::Json::str(&look).dump())), done("tool_calls")])
            }
            6 => sse(&[call("c2", "command", r#"{"cmd": "sh -c 'echo drawn > page.html'"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    assert!(out.contains("exit 1") && out.contains("Step 1/2 Completed") && out.contains("Step 2/2 Completed"), "{}", out);
    // the step's own look was enough, the second one is hurairah's
    assert!(out.ends_with("looks: page.html,page.html,"), "{}", out);
}

#[test]
fn a_plan_that_leaves_module_files_in_a_page_opened_from_disk_is_sent_back() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("c0", "command", r#"{"cmd": "echo '<script type=module src=a.js></script>' > page.html"}"#), done("tool_calls")]),
            2 => sse(&[call("t1", "todo", r#"{"items": [{"text": "a.js: the disc (module script)", "shows": "a red disc"}], "open": "page.html"}"#), done("tool_calls")]),
            3 => sse(&[call("t2", "todo", r#"{"items": [{"text": "a.js as a plain script, the disc", "shows": "a red disc"}], "open": "page.html"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\n/fission on\nfinish page.html, opened by double click\n", &[], true);
    let got = got.lock().unwrap();
    assert!(out.contains("todo · not saved: the page is opened from disk, and it loads module files"), "{}", out);
    assert!(got[2].contains("Make the first step change that") && out.contains("· step 1/1: a.js as a plain script"), "{}", out);
}

#[test]
fn a_step_whose_check_the_plan_leaves_to_a_later_step_is_not_sent_back_for_a_blank_page() {
    // a real plan said this of two steps, and the blank page before the third sent them back four times
    let (port, _got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "page.html, unit 1", "shows": "no separate check; verified by the render in unit 2"}, {"text": "page.html, unit 2", "shows": "a red disc"}], "open": "page.html"}"#), done("tool_calls")]),
            3 => sse(&[call("w1", "write", r#"{"path": "page.html", "content": "plain\n"}"#), done("tool_calls")]),
            4 | 7 => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "sh -c 'test {} -gt 0'"}}"#, n)), done("tool_calls")]),
            6 => sse(&[call("w2", "command", r#"{"cmd": "sh -c 'echo drawn > page.html'"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    assert!(out.contains("step 1/2: opened page.html: no error, nothing drawn yet") && !out.contains("nothing is drawn"), "{}", out);
    assert!(out.contains("Step 2/2 Completed") && out.contains("step 2/2: opened page.html: it shows something"), "{}", out);
}

#[test]
fn the_planning_installs_nothing_and_knows_how_a_page_is_looked_at() {
    // a real planner downloaded two browsers to see a page that the look script shows without them
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("x1", "expert", r#"{"name": "planner"}"#), done("tool_calls")]),
            2 => sse(&[call("c1", "command", r#"{"cmd": "cd /tmp && npm install nosuch-package-here"}"#), done("tool_calls")]),
            3 => sse(&[call("t1", "todo", r#"{"items": [{"text": "the one part"}]}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    let got = got.lock().unwrap();
    assert!(got[1].contains("To see what a window or a page shows here, run"), "{}", out);
    assert!(out.contains("Did not run cd /tmp && npm install nosuch-package-here · npm installs, and this is the planning"), "{}", out);
    assert!(got[2].contains("installing it is the user's choice"), "{}", out);
}

#[test]
fn the_planning_looks_around_only_so_much_and_then_plans() {
    // a real planning made 38 calls that only looked, filled the context three times and never planned
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("x1", "expert", r#"{"name": "planner"}"#), done("tool_calls")]),
            2..=16 => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "echo look {}"}}"#, n)), done("tool_calls")]),
            17 => sse(&[call("t1", "todo", r#"{"items": [{"text": "the one part"}]}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    let got = got.lock().unwrap();
    // eight looks, then the word that the plan is due; the fifteenth does not run
    assert!(!got[8].contains("calls went into looking around") && got[9].contains("8 calls went into looking around"), "{}", out);
    assert!(out.contains("command not run · 14 looks for one plan is the most: asking for the plan") && !out.contains("Ran echo look 16"), "{}", out);
    assert!(got[16].contains("Call the to-do tool now with the steps") && out.contains("· step 1/1: the one part"), "{}", out);
}

const FAILS: &str = "raise SystemExit('no such name')";

// a step that writes `page`, runs a check script of its own and repeats it until its turn is ended
fn own_script(page: &'static str, script: &'static str, again: bool) -> (String, Vec<String>) {
    let (port, got) = server(Box::new(move |path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let script = |n: usize| sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "python3 -c \"\n{}\n\""}}"#, script)), done("tool_calls")]);
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "the page", "shows": "a red disc"}], "open": "page.html"}"#), done("tool_calls")]),
            3 => sse(&[call("w1", "write", &format!(r#"{{"path": "page.html", "content": "{}\n"}}"#, page)), done("tool_calls")]),
            4..=7 => script(n),
            8..=10 if again => script(n),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    let got = got.lock().unwrap().iter().map(|b| b.to_string()).collect();
    (out, got)
}

#[test]
fn a_check_script_with_a_mistake_of_its_own_does_not_fail_the_step() {
    // a real worker wrote its part, ran a script that failed for its own mistake three times over, and the part was
    // reported failed and done again
    let (out, got) = own_script("drawn", FAILS, false);
    assert!(out.contains("it repeats a check script of its own that fails: opening the result instead") && out.contains("Step 1/1 Completed"), "{}", out);
    assert!(got[7].contains("the check script written into your command failed again and again") && got[7].contains("no such name"), "{}", out);
    // once more the same: the result was right and no file changed since, so it ends there
    let (out, _) = own_script("drawn", FAILS, true);
    assert!(out.contains("its check passed and it repeats itself: asking it to end") && out.contains("Step 1/1 Completed"), "{}", out);
}

#[test]
fn a_check_script_that_fails_counts_when_the_result_shows_nothing() {
    let (out, got) = own_script("waits", FAILS, true);
    assert!(out.contains("opening the result instead") && !out.contains("Step 1/1 Completed"), "{}", out);
    assert!(!got[7].contains("it shows something and reports no error"), "{}", out);
}

#[test]
fn a_check_script_that_passes_and_is_run_for_ever_does_not_fail_the_step() {
    // two steps of a real run failed so: the part was written, the script passed, and it was run until the turns were cut
    for again in [false, true] {
        let (out, got) = own_script("drawn", "print('fine')", again);
        assert!(out.contains("it repeats a check script of its own: opening the result instead") && out.contains("Step 1/1 Completed"), "{}", out);
        assert!(got[7].contains("passed, and you ran it again and again") && !got[7].contains("tells of a real fault"), "{}", out);
    }
}

#[test]
fn a_step_after_which_the_plan_says_nothing_is_seen_yet_is_not_sent_back() {
    // a real plan said "still blank" of two steps, and each was sent back three times: for a file the next step writes
    // (this step names it too), and for an empty picture after one that was not
    let (port, _got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[
                call("t1", "todo", r#"{"items": [{"text": "page.html loads late.txt as a plain file", "shows": "Page still blank; sh -n passes"}, {"text": "page.html: the disc, from late.txt", "shows": "a red disc"}, {"text": "page.html in two parts, the disc waits", "shows": "The page is still blank (no loop yet)"}, {"text": "page.html: the loop, with late.txt", "shows": "a red disc"}], "open": "page.html", "keep": true}"#),
                done("tool_calls"),
            ]),
            3 => sse(&[call("w1", "write", r#"{"path": "page.html", "content": "waits\n"}"#), done("tool_calls")]),
            4 | 7 | 11 | 15 => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "sh -c 'test {} -gt 0'"}}"#, n)), done("tool_calls")]),
            6 => sse(&[call("w2", "command", r#"{"cmd": "sh -c 'echo drawn > page.html'"}"#), done("tool_calls")]),
            10 => sse(&[call("w3", "command", r#"{"cmd": "sh -c 'echo plain > page.html'"}"#), done("tool_calls")]),
            14 => sse(&[call("w4", "command", r#"{"cmd": "sh -c 'echo drawn > page.html'"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/tests off\n/code-reviewer off\n/fission on\nmake it\n", &[], true);
    assert!(out.contains("Step 4/4 Completed") && !out.contains("nothing is drawn") && !out.contains("there is no file"), "{}", out);
    assert!(out.contains("step 1/4: opened page.html: no error, nothing drawn yet") && out.contains("step 3/4: opened page.html: no error, nothing drawn yet"), "{}", out);
}

// A request with no plan: a page is written, tested, and the answer says that it works. `test` gives the calls and answers
// after the write; the page is opened with the stand-in.
fn page_tested(first: &'static str, test: impl Fn(usize, &str) -> String + Send + 'static) -> (String, Vec<String>, String) {
    let (port, got) = server(Box::new(move |path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            0 | 1 => sse(&[call("w1", "write", &format!(r#"{{"path": "index.html", "content": "<p>{}</p>\n"}}"#, first)), done("tool_calls")]),
            2 => sse(&[content("Written."), done("stop")]),
            n => test(n - 2, body),
        }
    }));
    let (out, files) = run_looking(port, "/command auto\n/code-reviewer off\n/experts off\n/steps off\n/fission off\nmake it\n", &["index.html"], true);
    let bodies = got.lock().unwrap().iter().map(|b| asked(b)).collect();
    (out, bodies, files[0].clone())
}

#[test]
fn an_answer_that_says_it_works_is_believed_once_the_result_was_opened() {
    // a real run: its last look showed the error, the files were changed after it, nothing was opened again, "works"
    let (out, asked, file) = page_tested("drawn broken", |n, _| match n {
        1 => sse(&[call("e1", "edit", r#"{"path": "index.html", "old": "<p>", "new": "<p class=a>"}"#), done("tool_calls")]),
        2 => sse(&[content("Fixed.\nResult: works"), done("stop")]),
        3 => sse(&[call("e2", "edit", r#"{"path": "index.html", "old": " broken", "new": ""}"#), done("tool_calls")]),
        _ => sse(&[content("Fixed it now.\nResult: works"), done("stop")]),
    });
    assert!(out.contains("· tests: opened index.html: broken is not defined"), "{}", out);
    assert!(out.contains("(fails - index.html was opened as the user does, after the last change: broken is not defined): going on with it (1 of 2)"), "{}", out);
    assert!(out.contains("· tests: opened index.html: it shows something and reports no error"), "{}", out);
    assert!(!out.contains("not shown to work: ") && out.ends_with("looks: index.html,index.html,"), "{}", out);
    assert!(asked.iter().any(|a| a.contains("The report of that look:") && a.contains("error: broken is not defined")), "{:?}", asked);
    assert_eq!(file, "<p class=a>drawn</p>\n");
}

#[test]
fn clicks_that_nothing_here_can_send_are_left_to_the_user() {
    // a real run went on for an hour for this result, with a program of its own that sends clicks
    let why = "Result: not shown - the drawing is shown by runs, but no run showed a button press or key reaching the app";
    let test = move |n: usize, _: &str| match n {
        1 => sse(&[call("c1", "command", r#"{"cmd": "sh -c 'cat index.html; exit 0'"}"#), done("tool_calls")]),
        2 => sse(&[content(why), done("stop")]),
        3 => sse(&[call("e2", "edit", r#"{"path": "index.html", "old": " broken", "new": ""}"#), done("tool_calls")]),
        _ => sse(&[content(why), done("stop")]),
    };
    if hurairah::tools::look::sends_input() {
        return; // here they can be sent, and the request goes on for it
    }
    let (out, _, _) = page_tested("drawn", test);
    assert!(out.contains("· try the clicks and keys yourself, nothing here can send them: the drawing is shown by runs, but"), "{}", out);
    assert!(out.contains("· tests: opened index.html: it shows something and reports no error") && !out.contains("going on with it") && !out.contains("not shown to work"), "{}", out);
    // the page itself is broken: that is gone on with first
    let (out, _, file) = page_tested("drawn broken", test);
    assert!(out.contains("broken is not defined): going on with it (1 of 2)") && !out.contains("(2 of 2)"), "{}", out);
    assert!(out.contains("· try the clicks and keys yourself") && file == "<p>drawn</p>\n", "{}", out);
}

#[test]
fn a_result_that_never_opens_well_does_not_end_as_done() {
    let (out, _, _) = page_tested("drawn broken", |n, _| match n % 2 {
        1 => sse(&[call(&format!("e{}", n), "command", &format!(r#"{{"cmd": "echo '<!-- {} -->' >> index.html"}}"#, n)), done("tool_calls")]),
        _ => sse(&[content(&format!("Seen {}.\nResult: works", n)), done("stop")]),
    });
    assert!(out.contains("(2 of 2)") && out.contains("· this work is not shown to work: fails - index.html was opened as the user does"), "{}", out);
}

#[test]
fn a_result_that_was_opened_after_the_last_change_is_not_opened_again() {
    let (out, _, _) = page_tested("drawn", |n, body| match n {
        1 => {
            // the script's place, as the testing turn's own text gives it
            let end = body.find("/fake.sh").unwrap();
            let start = body[..end].rfind([' ', '`', '"', '\'']).unwrap() + 1;
            sse(&[call("c1", "command", &format!(r#"{{"cmd": "echo opened file://$PWD/index.html in x; sh {}/fake.sh a.png 1 index.html"}}"#, &body[start..end])), done("tool_calls")])
        }
        _ => sse(&[content("Seen.\nResult: works"), done("stop")]),
    });
    assert!(out.ends_with("looks: index.html,") && !out.contains("· tests: opened"), "{}", out);
}

#[test]
fn the_error_of_the_last_look_stays_when_the_chat_is_compacted() {
    // a real run: the second summary left out the error that kept the page black, and nothing spoke of it again
    let (port, got) = server(Box::new(|path, body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        if body.contains("The context of this chat is nearly full") {
            return http("application/json", r#"{"choices":[{"message":{"role":"assistant","content":"A page was made."}}]}"#);
        }
        match n {
            0 | 1 => sse(&[call("w1", "write", r#"{"path": "index.html", "content": "<p>drawn broken</p>\n"}"#), done("tool_calls")]),
            _ => sse(&[content(&format!("Seen {}.\nResult: works", n)), done("stop")]),
        }
    }));
    let (out, _) = run_looking(port, "/command auto\n/code-reviewer off\n/experts off\n/steps off\n/fission off\nmake it\n/compact\ngo on\n", &[], true);
    assert!(out.contains("· compacted:"), "{}", out);
    let got = got.lock().unwrap();
    let last = got.iter().rev().find(|b| asked(b).starts_with("go on")).unwrap();
    assert!(last.contains("A page was made.") && last.contains("no look since has shown it right:\\nindex.html: broken is not defined"), "{}", last);
}

#[test]
fn a_blank_picture_stands_when_the_result_could_not_be_opened_after_it() {
    let (out, _, _) = page_tested("unseen", |n, _| match n % 2 {
        1 => sse(&[call(&format!("c{}", n), "command", &format!(r#"{{"cmd": "sh -c 'echo {}; echo picture: a.png, 9x9, 1 colours; echo NOTHING IS DRAWN: one colour'"}}"#, n)), done("tool_calls")]),
        _ => sse(&[content(&format!("Seen {}.\nResult: works", n)), done("stop")]),
    });
    assert!(out.contains("no look was taken (no picture was taken)"), "{}", out);
    assert!(out.contains("this work is not shown to work: fails - the last picture taken of it is blank"), "{}", out);
}

// Three messages: a page is made (by a command: nothing is looked up), something is added to it, and it is said to be
// broken. Gives the output, the looks and the last prompt of the third message as the model got it.
fn said_to_be_broken(page: &str, before: &str) -> (String, String) {
    let make = format!(
        "mkdir -p node_modules/lib && echo '{{}}' > node_modules/lib/package.json && printf 'export class Mesh {{\\n\\tconstructor( geometry = 1, material = 2 ) {{\\n\\t}}\\n}}\\n' > node_modules/lib/index.js && echo \"const {{ Mesh }} = require('lib'); const m = new Mesh(new PlainMaterial(), new BoxGeometry());\" > main.js && echo '{}<script src=\"main.js\"></script>' > index.html",
        page
    );
    let args = hurairah::json::Json::obj(vec![("cmd", hurairah::json::Json::str(&make))]).dump();
    let (port, got) = server(Box::new(move |path, body, _| {
        if let Some(r) = base(path) {
            return r;
        }
        if !path.starts_with("/v1/chat") {
            return http("application/json", "{}");
        }
        let tool = msgs(body).last().and_then(|m| m.get("role").and_then(|r| r.as_str()).map(|r| r == "tool")).unwrap_or(false);
        if asked(body).starts_with("make it") && !tool {
            return sse(&[call("c1", "command", &args), done("tool_calls")]);
        }
        sse(&[content(&format!("Done with {} messages.", msgs(body).len())), done("stop")])
    }));
    let (out, _) = run_looking(port, &format!("/command auto\n/code-reviewer off\n/experts off\n/steps off\n/fission off\n/tests off\nmake it\nadd a footer\n{}the page shows nothing, find why\n", before), &[], true);
    let got = got.lock().unwrap();
    let last = got.iter().map(|b| asked(b)).rfind(|a| a.contains("the page shows nothing")).unwrap_or_default();
    assert!(!got.iter().map(|b| asked(b)).any(|a| a.contains("add a footer") && a.contains("What hurairah saw")), "{}", out);
    (out, last)
}

#[test]
fn a_message_that_speaks_of_a_fault_goes_with_what_the_page_shows_and_the_calls_that_are_wrong() {
    // two real turns of 48 calls searched a library's minified file for the cause of a black page: one never opened it, and
    // neither saw the one call that was wrong
    let (out, last) = said_to_be_broken("drawn broken", "");
    assert!(out.contains("· opened index.html before the work: broken is not defined"), "{}", out);
    assert!(out.contains("· checked the calls in the files: 1 against the library's own definition") && out.ends_with("looks: index.html,"), "{}", out);
    assert!(last.contains("the page said:\nerror: broken is not defined") && last.contains("argument 1 is a PlainMaterial, which belongs at place 2 (`material`)") && last.contains("(in main.js)"), "{}", last);
    // how to look again, where the readable source is, and the message itself at the end, as it was written
    assert!(last.contains("/fake.sh") && last.contains("Readable source of the libraries") && last.ends_with("the page shows nothing, find why"), "{}", last);
}

#[test]
fn a_page_that_needs_a_server_or_commands_that_are_off_leave_only_the_check_of_the_calls() {
    for (page, before) in [("<script>fetch(1)</script>drawn broken", ""), ("drawn broken", "/command off\n")] {
        let (out, last) = said_to_be_broken(page, before);
        assert!(!out.contains("before the work") && out.ends_with("looks: "), "{}", out);
        assert!(last.contains("argument 1 is a PlainMaterial") && !last.contains("The report of that look") && !last.contains("/fake.sh"), "{}", last);
    }
}
