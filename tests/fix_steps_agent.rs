// Build and test errors as fix steps, through the whole program against a fake server: a command fails outside
// a step, its errors go to the planner, which makes them fix steps; each step gets only the lines around its
// errors, changes them with the edit tool, runs the command again, and is reviewed.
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
    let home = std::env::temp_dir().join(format!("hurairah-fix-agent-{}-{}", std::process::id(), port));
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
    let _ = std::fs::remove_dir_all(&home);
    (format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), files)
}

// the project's code, and a check that fails while the code still uses the name it never defined
fn write_code() -> String {
    call("w1", "write", r#"{"path": "calc.py", "content": "def f():\n    a = 1\n    return y\n"}"#)
}
fn write_check() -> String {
    write_check_of(4, 400)
}
// `errors`: how many it reports; `lines`: how long the script is (more code than a request writes with no plan, or less)
fn write_check_of(errors: usize, lines: usize) -> String {
    let says: String = ["name y is not defined", "y has no value", "y has no type", "f gives nothing back"].iter().take(errors).map(|e| format!("echo 'calc.py:3:12: error: {}'; ", e)).collect();
    let text = format!("{}if grep -q 'return y' calc.py; then {}exit 1; fi\necho ok\n", "# a check\n".repeat(lines), says);
    call_at(1, "w2", "write", &hurairah::json::Json::obj(vec![("path", hurairah::json::Json::str("check.sh")), ("content", hurairah::json::Json::str(&text))]).dump())
}
fn check(id: &str) -> String {
    call(id, "command", r#"{"cmd": "sh check.sh"}"#)
}
fn fix() -> String {
    call("e1", "edit", r#"{"path": "calc.py", "old": "    return y\n", "new": "    return a\n"}"#)
}

// the last user message of a request
fn asked(body: &str) -> String {
    let v = hurairah::json::parse(body).unwrap();
    let m = v.get("messages").and_then(|m| m.as_arr()).unwrap();
    let last = m.iter().rev().find(|x| x.get("role").and_then(|r| r.as_str()) == Some("user")).unwrap();
    last.get("content").and_then(|c| c.as_str()).unwrap_or("").to_string()
}

#[test]
fn a_failed_build_becomes_fix_steps_that_are_edited_and_reviewed() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[write_code(), done("tool_calls")]),
            2 => sse(&[write_check(), done("tool_calls")]),
            // the build fails: the turn ends here, and the call after it is not run
            3 => sse(&[check("c1"), done("tool_calls")]),
            // the planner's turn
            4 => sse(&[call("t1", "todo", r#"{"items": [{"text": "Fix calc.py:3 (y is not defined)"}]}"#), done("tool_calls")]),
            5 => sse(&[content("The fix step is planned."), done("stop")]),
            // the fix step
            6 => sse(&[fix(), done("tool_calls")]),
            7 => sse(&[check("c2"), done("tool_calls")]),
            8 => sse(&[content("Fixed: f returns a."), done("stop")]),
            9 => reviewed("OK"),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/experts off\nmake f\n", &["calc.py"]);
    assert_eq!(files[0], "def f():\n    a = 1\n    return a\n", "{}", out);
    for l in [
        "· sh check.sh failed with 4 errors (calc.py:3, calc.py:3, calc.py:3, calc.py:3): the planner makes them fix steps",
        "· step 1/1: Fix calc.py:3 (y is not defined)",
        "· Edited calc.py · lines 3-3 → 1 lines",
        "· code review: reading what this part changed (calc.py, check.sh)",
        "· code review: nothing to fix",
        "· step done: Fix calc.py:3 (y is not defined)",
    ] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 9, "{}", out);
    // the planner gets the errors (and its instructions: it had not been used in this request)
    let p = asked(&got[3]);
    assert!(p.contains("`sh check.sh` failed with 4 errors") && p.contains("calc.py:3: name y is not defined") && p.contains("The planner's instructions"), "{}", p);
    // the failing command's result says the turn ends, and the model did not get another go at it
    assert!(got[3].contains("They are not fixed in this turn") && got[3].contains("its errors become fix steps"), "{}", got[3]);
    // the fix step gets its error and the lines around it, and the edit tool and the same command as its check
    let s = asked(&got[5]);
    assert!(s.contains("This step fixes 4 errors that `sh check.sh` gave") && s.contains("    3>|     return y") && s.contains("    1 | def f():"), "{}", s);
    assert!(s.contains("with the edit tool") && s.contains("run `sh check.sh` again"), "{}", s);
    // the reviewer reads the fix
    assert!(got[8].contains("The step: Fix calc.py:3") && got[8].contains("+    return a"), "{}", got[8]);
    // and what the cut turn wrote before the build failed (check.sh, calc.py as new files) is in that review too
    assert!(got[8].contains("=== check.sh (new file)") && got[8].contains("=== calc.py (new file)"), "{}", got[8]);
}

#[test]
fn a_group_the_planner_left_out_gets_a_step_made_from_its_errors() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[write_code(), done("tool_calls")]),
            2 => sse(&[write_check(), done("tool_calls")]),
            3 => sse(&[check("c1"), call_at(1, "c9", "command", r#"{"cmd": "echo never"}"#), done("tool_calls")]),
            // the planner writes no list
            4 => sse(&[content("I would fix y."), done("stop")]),
            5 => sse(&[fix(), done("tool_calls")]),
            6 => sse(&[check("c2"), done("tool_calls")]),
            7 => sse(&[content("Fixed."), done("stop")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\nmake f\n", &["calc.py"]);
    assert_eq!(files[0], "def f():\n    a = 1\n    return a\n", "{}", out);
    assert!(out.contains("· 1 error group had no fix step in the to-do list: added"), "{}", out);
    assert!(out.contains("· step 1/1: Fix calc.py:3") && out.contains("in `def f():`: name y is not defined; y has no value"), "{}", out);
    assert!(!out.contains("Ran echo never"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[3].contains("not run: the command failed, and its errors become fix steps first"), "{}", got[3]);
    assert!(asked(&got[4]).contains("    3>|     return y"), "{}", got[4]);
}

#[test]
fn a_failure_in_the_testing_turn_becomes_fix_steps_too() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[write_code(), done("tool_calls")]),
            2 => sse(&[write_check(), done("tool_calls")]),
            3 => sse(&[content("Wrote f."), done("stop")]),
            // the answer's own review
            4 => reviewed("OK"),
            // the testing turn runs the check: it fails
            5 => sse(&[check("c1"), done("tool_calls")]),
            6 => sse(&[call("t1", "todo", r#"{"items": [{"text": "Fix calc.py:3"}]}"#), done("tool_calls")]),
            7 => sse(&[content("Planned."), done("stop")]),
            8 => sse(&[fix(), done("tool_calls")]),
            9 => sse(&[check("c2"), done("tool_calls")]),
            10 => sse(&[content("Fixed."), done("stop")]),
            11 => reviewed("OK"),
            // the fix step ran after the test, so its work is tested again (the review in between does not end the request)
            12 => sse(&[check("c3"), done("tool_calls")]),
            _ => sse(&[content("It passes.\nResult: works"), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests on\n/experts off\nmake f\n", &["calc.py"]);
    assert_eq!(files[0], "def f():\n    a = 1\n    return a\n", "{}", out);
    for l in ["· tests: 2 files changed, testing them", "· sh check.sh failed with 4 errors (calc.py:3, ", "· step 1/1: Fix calc.py:3", "· code review: reading what this part changed (calc.py)", "· step done: Fix calc.py:3"] {
        assert!(out.contains(l), "{:?} not in {}", l, out);
    }
    let got = got.lock().unwrap();
    assert!(asked(&got[4]).contains("Now test the work") && asked(&got[11]).contains("Now test the work"), "{}", got[4]);
    assert!(!out.contains("not shown to work"), "{}", out);
    assert_eq!(got.len(), 13, "{}", out);
}

#[test]
fn inside_a_step_the_step_fixes_its_own_check() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "write f"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[write_code(), write_check(), done("tool_calls")]),
            4 => sse(&[check("c1"), done("tool_calls")]),
            5 => sse(&[fix(), done("tool_calls")]),
            6 => sse(&[check("c2"), done("tool_calls")]),
            7 => sse(&[content("f works."), done("stop")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\nmake f\n", &["calc.py"]);
    assert_eq!(files[0], "def f():\n    a = 1\n    return a\n", "{}", out);
    assert!(!out.contains("the planner makes them fix steps"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 7, "{}", out);
}

#[test]
fn few_errors_and_a_small_program_are_fixed_in_the_same_turn() {
    // a real run's small program had one wrong case in its own test: it went to the planner for a fix step
    for (errors, lines) in [(1, 400), (4, 5)] {
        let (port, got) = server(Box::new(move |path, _body, n| {
            if let Some(r) = base(path) {
                return r;
            }
            match n {
                1 => sse(&[write_code(), done("tool_calls")]),
                2 => sse(&[write_check_of(errors, lines), done("tool_calls")]),
                3 => sse(&[check("c1"), done("tool_calls")]),
                4 => sse(&[fix(), done("tool_calls")]),
                5 => sse(&[check("c2"), done("tool_calls")]),
                _ => sse(&[content("Done."), done("stop")]),
            }
        }));
        let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\nmake f\n", &["calc.py"]);
        assert_eq!(files[0], "def f():\n    a = 1\n    return a\n", "{}", out);
        assert!(!out.contains("the planner makes them fix steps") && !out.contains("· step 1"), "{}", out);
        assert_eq!(got.lock().unwrap().len(), 6, "{}", out);
    }
}

// A real run's testing turn wrote a tool of its own that sends clicks to the program. The tool was reviewed, its compile
// errors became a plan of four steps, and an hour went by after the program was done.
#[test]
fn what_a_testing_turn_makes_for_the_test_gets_no_review_and_no_steps() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("w1", "write", &format!(r#"{{"path": "app.py", "content": "{}print(1)\n"}}"#, "x = 1\\n".repeat(400))), done("tool_calls")]),
            2 => sse(&[content("Written."), done("stop")]),
            3 => reviewed("OK"),
            // the testing turn: its own tool, which fails with many errors, then is put right
            4 => sse(&[call("w2", "write", r#"{"path": "sender.py", "content": "import nothing\n"}"#), done("tool_calls")]),
            5 => sse(&[call("c1", "command", r#"{"cmd": "for i in 1 2 3 4 5; do echo \"sender.py:$i:1: error: bad $i\"; done; exit 1"}"#), done("tool_calls")]),
            6 => sse(&[call("c2", "command", r#"{"cmd": "python3 app.py"}"#), done("tool_calls")]),
            7 => sse(&[content("Not sure yet.\nResult: not shown - the 1 was not read"), done("stop")]),
            // the turn that goes on takes the tool away again
            8 => sse(&[call("c3", "command", r#"{"cmd": "rm sender.py; python3 app.py; echo read"}"#), done("tool_calls")]),
            _ => sse(&[content("It prints 1.\nResult: works"), done("stop")]),
        }
    }));
    let (out, _) = run(port, "/command auto\n/tests on\n/experts off\nmake f\n", &["app.py"]);
    assert!(!out.contains("the planner makes them fix steps") && !out.contains("(sender.py)") && !out.contains("· step"), "{}", out);
    assert_eq!(out.matches("· code review: reading").count(), 1, "{}", out);
    assert!(!out.contains("· this work is not shown to work"), "{}", out);
    assert_eq!(got.lock().unwrap().len(), 9, "{}", out);
}
