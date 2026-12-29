// The file tools through the whole program, against a fake server: an existing file is changed with the edit
// tool (only the lines it needs), and the edit is asked about like a command.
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

fn call(id: &str, name: &str, args: &str) -> String {
    let a = hurairah::json::Json::str(args).dump();
    format!(r#"{{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"{}","type":"function","function":{{"name":"{}","arguments":{}}}}}]}}}}]}}"#, id, name, a)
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
    let home = std::env::temp_dir().join(format!("hurairah-edit-agent-{}-{}", std::process::id(), port));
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

#[test]
fn an_existing_file_is_changed_by_the_edit_tool() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("c1", "command", r#"{"cmd": "printf 'def f():\n    return 1\n\ndef g():\n    return 1\n' > calc.py"}"#), done("tool_calls")]),
            // matches twice: the count comes back and nothing is written
            2 => sse(&[call("e1", "edit", r#"{"path": "calc.py", "old": "    return 1\n", "new": "    return 2\n"}"#), done("tool_calls")]),
            // more lines around it: once
            3 => sse(&[call("e2", "edit", r#"{"path": "calc.py", "old": "def g():\n    return 1\n", "new": "def g():\n    return 2\n"}"#), done("tool_calls")]),
            // a range of lines
            4 => sse(&[call("e3", "edit", r#"{"path": "calc.py", "start": 2, "end": 2, "new": "    return 0"}"#), done("tool_calls")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/steps off\nchange g\n", &["calc.py"]);
    assert_eq!(files[0], "def f():\n    return 0\n\ndef g():\n    return 2\n", "{}", out);
    assert!(out.contains("· Edited calc.py · lines 5-5 → 1 lines") && out.contains("· Edited calc.py · lines 2-2 → 1 lines"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[2].contains("found 2 times") && got[2].contains("lines 2, 5"), "{}", got[2]);
    assert!(got[3].contains("edited calc.py: lines 5-5 replaced by 1 line(s)") && got[3].contains("+5     return 2"), "{}", got[3]);
}

#[test]
fn an_edit_is_asked_about_like_a_command() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("c1", "command", r#"{"cmd": "printf 'x = 1\n' > calc.py"}"#), done("tool_calls")]),
            3 => sse(&[call("e1", "edit", r#"{"path": "calc.py", "start": 1, "end": 1, "new": "x = 2"}"#), done("tool_calls")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    // /command ask with no terminal: nobody can say yes, so nothing is written
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\nmake it\n/command on\nchange it\n", &["calc.py"]);
    assert!(out.contains("Did not edit calc.py · no terminal to ask in"), "{}", out);
    assert_eq!(files[0], "x = 1\n");
    assert!(got.lock().unwrap()[3].contains("could not be asked"));
}

#[test]
fn a_file_that_exists_is_not_written_again_whole() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            // a new file in two parts
            1 => sse(&[call("w1", "write", r#"{"path": "src/calc.py", "content": "def f():\n    return 1\n"}"#), done("tool_calls")]),
            2 => sse(&[call("w2", "write", r#"{"path": "src/calc.py", "content": "def g():\n    return 1\n", "append": true}"#), done("tool_calls")]),
            // the whole file again: refused, with the write tool and with a command
            3 => sse(&[call("w3", "write", r#"{"path": "src/calc.py", "content": "def f():\n    return 2\n"}"#), done("tool_calls")]),
            4 => sse(&[call("c1", "command", r#"{"cmd": "cat > src/calc.py <<'EOF'\ndef f():\n    return 3\nEOF"}"#), done("tool_calls")]),
            // a log and output pointed at another output are not code: they run
            5 => sse(&[call("c2", "command", r#"{"cmd": "echo built > build.log 2>&1 && echo again > build.log"}"#), done("tool_calls")]),
            6 => sse(&[call("e1", "edit", r#"{"path": "src/calc.py", "start": 2, "end": 2, "new": "    return 2"}"#), done("tool_calls")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/steps off\nmake calc\n", &["src/calc.py", "build.log"]);
    assert_eq!(files[0], "def f():\n    return 2\ndef g():\n    return 1\n", "{}", out);
    assert_eq!(files[1], "again\n");
    assert!(out.contains("· Wrote src/calc.py · 2 lines"), "{}", out);
    assert!(out.contains("it writes src/calc.py again whole: use edit (/edit-only off allows it)"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[3].contains("not written: src/calc.py exists and has 4 lines") && got[3].contains("edit tool"), "{}", got[3]);
    assert!(got[4].contains("not run: src/calc.py exists and has 4 lines"), "{}", got[4]);
}

#[test]
fn edit_only_off_lets_a_file_be_written_again() {
    let (port, _got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("w1", "write", r#"{"path": "calc.py", "content": "x = 1\n"}"#), done("tool_calls")]),
            2 => sse(&[call("w2", "write", r#"{"path": "calc.py", "content": "x = 2\n"}"#), done("tool_calls")]),
            3 => sse(&[call("c1", "command", r#"{"cmd": "printf 'x = 3\n' >> calc.py && printf 'x = 4\n' > calc.py"}"#), done("tool_calls")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/steps off\n/edit-only off\nmake calc\n", &["calc.py"]);
    assert!(out.contains("edit-only off: files that exist may be written again whole"), "{}", out);
    assert_eq!(files[0], "x = 4\n", "{}", out);
}

// a file of n lines, one function per line, written by the first command
fn lines_file(n: usize) -> String {
    let body: String = (1..=n).map(|i| format!("v{} = {}\\n", i, i)).collect();
    format!(r#"{{"cmd": "printf '{}' > calc.py"}}"#, body)
}

fn replacement(n: usize) -> String {
    (0..n).map(|i| format!("w{} = 0", i)).collect::<Vec<_>>().join("\n")
}

#[test]
fn an_edit_that_rewrites_most_of_a_file_is_refused() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let edit = |start: usize, end: usize| {
            let a = hurairah::json::Json::obj(vec![("path", hurairah::json::Json::str("calc.py")), ("start", hurairah::json::Json::Num(start as f64)), ("end", hurairah::json::Json::Num(end as f64)), ("new", hurairah::json::Json::str(&replacement(end - start + 1)))]);
            call(&format!("e{}", n), "edit", &a.dump())
        };
        match n {
            1 => sse(&[call("c1", "command", &lines_file(100)), done("tool_calls")]),
            // 60 of 100 lines in one edit: refused
            2 => sse(&[edit(1, 60), done("tool_calls")]),
            // 30 lines: fine; then 30 more: 60 in all, refused
            3 => sse(&[edit(1, 30), done("tool_calls")]),
            4 => sse(&[edit(31, 60), done("tool_calls")]),
            // a small edit still goes
            5 => sse(&[edit(90, 91), done("tool_calls")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/steps off\nchange calc\n", &["calc.py"]);
    let got = got.lock().unwrap();
    assert!(got[2].contains("not edited: this edit would replace or remove 60 of the 100 lines of calc.py") && got[2].contains("smaller edits"), "{}", got[2]);
    assert!(got[3].contains("edited calc.py: lines 1-30"), "{}", got[3]);
    assert!(got[4].contains("would replace or remove 30 of the 100 lines") && got[4].contains("before, 60"), "{}", got[4]);
    assert!(got[5].contains("edited calc.py: lines 90-91"), "{}", got[5]);
    let f = &files[0];
    assert!(f.starts_with("w0 = 0\n") && f.contains("w29 = 0\nv31 = 31\n") && f.contains("v60 = 60\n") && f.contains("w1 = 0\nv92 = 92"), "{}\n{}", f, out);
}

#[test]
fn a_small_file_or_one_this_request_wrote_may_be_changed_whole() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let body: String = (1..=80).map(|i| format!("v{} = {}\n", i, i)).collect();
        match n {
            1 => sse(&[call("c1", "command", &lines_file(30)), done("tool_calls")]),
            2 => sse(&[call("e1", "edit", &format!(r#"{{"path": "calc.py", "start": 1, "end": 30, "new": {}}}"#, hurairah::json::Json::str(&replacement(30)).dump())), done("tool_calls")]),
            3 => sse(&[call("w1", "write", &format!(r#"{{"path": "new.py", "content": {}}}"#, hurairah::json::Json::str(&body).dump())), done("tool_calls")]),
            4 => sse(&[call("e2", "edit", &format!(r#"{{"path": "new.py", "start": 1, "end": 80, "new": {}}}"#, hurairah::json::Json::str(&replacement(80)).dump())), done("tool_calls")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (_out, _files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/steps off\nchange calc\n", &[]);
    let got = got.lock().unwrap();
    assert!(got[2].contains("edited calc.py: lines 1-30"), "{}", got[2]);
    assert!(got[4].contains("edited new.py: lines 1-80"), "{}", got[4]);
}

#[test]
fn putting_in_new_lines_is_not_a_rewrite() {
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let a = |start: usize, end: usize, new: &str| {
            let a = hurairah::json::Json::obj(vec![("path", hurairah::json::Json::str("calc.py")), ("start", hurairah::json::Json::Num(start as f64)), ("end", hurairah::json::Json::Num(end as f64)), ("new", hurairah::json::Json::str(new))]);
            call(&format!("e{}", n), "edit", &a.dump())
        };
        match n {
            1 => sse(&[call("c1", "command", &lines_file(100)), done("tool_calls")]),
            // 60 new lines put in after line 50: nothing of the file is replaced
            2 => sse(&[a(51, 50, &replacement(60)), done("tool_calls")]),
            // replacing 60 of its lines is still a rewrite
            3 => sse(&[a(1, 60, &replacement(60)), done("tool_calls")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/steps off\nadd to calc\n", &["calc.py"]);
    let got = got.lock().unwrap();
    assert!(got[2].contains("edited calc.py: 60 line(s) put in at line 51 (the file has 160 lines now)"), "{}", got[2]);
    assert!(got[3].contains("would replace or remove 60 of the 100 lines"), "{}", got[3]);
    assert!(files[0].starts_with("v1 = 1\n") && files[0].contains("v50 = 50\nw0 = 0\n") && files[0].contains("w59 = 0\nv51 = 51\n"), "{}\n{}", files[0], out);
}

#[test]
fn a_step_does_not_create_a_later_steps_file() {
    // a real run: the worker for step 1 (the build file) also wrote main.c, step 2's file. Creating a file that a
    // later step names and this step does not is refused, with the write tool and with a command; the later step
    // then writes it
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let todo = r#"{"items": [{"text": "Write build.sh that compiles the app"}, {"text": "Write main.c with the main loop"}]}"#;
        match n {
            1 => sse(&[call("t1", "todo", todo), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            // step 1: its own file, then step 2's file twice (refused), then its check
            3 => sse(&[call("w1", "write", r#"{"path": "build.sh", "content": "cc main.c -o app\n"}"#), done("tool_calls")]),
            4 => sse(&[call("w2", "write", r#"{"path": "main.c", "content": "int main(void){return 0;}\n"}"#), done("tool_calls")]),
            5 => sse(&[call("c1", "command", r#"{"cmd": "cat > main.c <<'EOF'\nint main(void){return 1;}\nEOF"}"#), done("tool_calls")]),
            6 => sse(&[call("c2", "command", r#"{"cmd": "sh -n build.sh"}"#), done("tool_calls")]),
            7 => sse(&[content("Step one is done."), done("stop")]),
            // step 2: its own file
            8 => sse(&[call("w3", "write", r#"{"path": "main.c", "content": "int main(void){return 2;}\n"}"#), done("tool_calls")]),
            9 => sse(&[call("c3", "command", r#"{"cmd": "test -s main.c"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\n/fission off\nmake the app\n", &["main.c"]);
    assert_eq!(files[0], "int main(void){return 2;}\n", "{}", out);
    assert!(out.contains("write main.c · not run: a later step's file"), "{}", out);
    assert!(out.contains("it creates main.c: a later step's file"), "{}", out);
    let got = got.lock().unwrap();
    // step 1's message names the file it leaves to step 2
    assert!(got[2].contains("Files that later steps create (leave them to those steps") && got[2].contains("main.c"), "{}", got[2]);
    assert!(got[4].contains("not written: main.c is the work of step 2"), "{}", got[4]);
    assert!(got[5].contains("not written: main.c is the work of step 2"), "{}", got[5]);
}

#[test]
fn a_fission_worker_does_not_create_a_later_steps_file() {
    // a real run: the worker for step 1 (the build file) also wrote main.c, step 2's file. Creating a file that a
    // later step names and this step does not is refused, with the write tool and with a command; the later step
    // then writes it
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let todo = r#"{"items": [{"text": "Write build.sh that compiles the app"}, {"text": "Write main.c with the main loop"}]}"#;
        match n {
            1 => sse(&[call("t1", "todo", todo), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            // step 1: its own file, then step 2's file twice (refused), then its check
            3 => sse(&[call("w1", "write", r#"{"path": "build.sh", "content": "cc main.c -o app\n"}"#), done("tool_calls")]),
            4 => sse(&[call("w2", "write", r#"{"path": "main.c", "content": "int main(void){return 0;}\n"}"#), done("tool_calls")]),
            5 => sse(&[call("c1", "command", r#"{"cmd": "cat > main.c <<'EOF'\nint main(void){return 1;}\nEOF"}"#), done("tool_calls")]),
            6 => sse(&[call("c2", "command", r#"{"cmd": "sh -n build.sh"}"#), done("tool_calls")]),
            7 => sse(&[content("Step one is done."), done("stop")]),
            // step 2: its own file
            8 => sse(&[call("w3", "write", r#"{"path": "main.c", "content": "int main(void){return 2;}\n"}"#), done("tool_calls")]),
            9 => sse(&[call("c3", "command", r#"{"cmd": "test -s main.c"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\n/fission on\nmake the app\n", &["main.c"]);
    assert_eq!(files[0], "int main(void){return 2;}\n", "{}", out);
    assert!(out.contains("write main.c · not run: a later step's file"), "{}", out);
    assert!(out.contains("it creates main.c: a later step's file"), "{}", out);
    assert!(got.lock().unwrap().iter().any(|b| b.contains("Files that later steps create")));
}

#[test]
fn a_step_writes_at_most_150_lines_at_a_time_and_checks_them_before_more() {
    // a real run's workers still wrote large parts: the note came after the write. In a step's turn a write over
    // 150 lines is refused before anything is written; so is a part that would leave more than 150 lines unchecked
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        let lines = |k: usize, from: usize| (from..from + k).map(|i| format!("x{} = {}", i, i)).collect::<Vec<_>>().join("\n") + "\n";
        let w = |id: &str, content: String, append: bool| {
            let a = hurairah::json::Json::obj(vec![("path", hurairah::json::Json::str("big.py")), ("content", hurairah::json::Json::str(&content)), ("append", hurairah::json::Json::Bool(append))]).dump();
            call(id, "write", &a)
        };
        match n {
            1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "write big.py"}]}"#), done("tool_calls")]),
            2 => sse(&[content("Planned."), done("stop")]),
            3 => sse(&[w("w1", lines(200, 0), false), done("tool_calls")]),
            4 => sse(&[w("w2", lines(110, 0), false), done("tool_calls")]),
            5 => sse(&[w("w3", lines(50, 110), true), done("tool_calls")]),
            // reading the file back is no check
            6 => sse(&[call("c0", "command", r#"{"cmd": "cat big.py | wc -l"}"#), done("tool_calls")]),
            7 => sse(&[w("w4", lines(50, 110), true), done("tool_calls")]),
            8 => sse(&[call("c1", "command", r#"{"cmd": "python3 big.py"}"#), done("tool_calls")]),
            9 => sse(&[w("w5", lines(50, 110), true), done("tool_calls")]),
            10 => sse(&[call("c2", "command", r#"{"cmd": "python3 big.py && echo again"}"#), done("tool_calls")]),
            n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\n/fission off\nmake it\n", &["big.py"]);
    assert!(out.contains("write big.py · not run: 200 lines at once (at most 150 in a step)"), "{}", out);
    assert_eq!(out.matches("write big.py · not run: 110 lines not checked yet, a check comes first").count(), 2, "{}", out);
    assert_eq!(files[0].lines().count(), 160, "{}", out);
    let got = got.lock().unwrap();
    assert!(got[5].contains("this step has written 110 lines of code since its last check, and this part has 50 more"), "{}", out);
    assert!(got[3].contains("not done: that write holds 200 lines") && got[3].contains("Nothing was written"), "{}", &got[3][got[3].len().saturating_sub(500)..]);
}

#[test]
fn the_calls_just_written_are_looked_up_in_the_librarys_own_source() {
    // a real run gave a library's method two arguments that takes one: nothing said so, and nothing was drawn. The
    // write's own result says what the source has, before the step goes on
    let (port, got) = server(Box::new(|path, _body, n| {
        if let Some(r) = base(path) {
            return r;
        }
        match n {
            1 => sse(&[call("c1", "command", r#"{"cmd": "mkdir -p node_modules/vec && printf 'export class V {\n\tcross( v ) {\n\t\treturn this.crossOf( this, v );\n\t}\n\tcrossOf( a, b ) {\n\t\treturn 1;\n\t}\n}\n' > node_modules/vec/index.js; echo '{}' > node_modules/vec/package.json"}"#), done("tool_calls")]),
            2 => sse(&[call("w1", "write", r#"{"path": "main.js", "content": "import { V } from 'vec';\nconst r = new V();\nr.cross(a, b);\n"}"#), done("tool_calls")]),
            3 => sse(&[call("e1", "edit", r#"{"path": "main.js", "old": "r.cross(a, b);", "new": "r.crossOf(a, b);"}"#), done("tool_calls")]),
            4 => sse(&[call("w2", "write", r#"{"path": "notes.md", "content": "call r.cross(a, b)\n"}"#), done("tool_calls")]),
            _ => sse(&[content("Done."), done("stop")]),
        }
    }));
    let (out, files) = run(port, "/command auto\n/tests off\n/code-reviewer off\n/experts off\n/steps off\nmake it\n", &["main.js"]);
    assert!(files[0].contains("r.crossOf(a, b);"), "{}", out);
    assert!(out.contains("Wrote main.js · 3 lines · looked up 1 function, 1 called wrongly"), "{}", out);
    assert!(out.contains("Edited main.js") && out.contains("looked up 1 function\n") && out.contains("Wrote notes.md · 1 lines\n"), "{}", out);
    let got = got.lock().unwrap();
    assert!(got[2].contains("`r.cross(a, b)` gives 2 arguments, and it takes 1 there: V.cross(v)") && got[2].contains("There is also V.crossOf(a, b)"), "{}", &got[2][got[2].len().saturating_sub(900)..]);
}

#[test]
fn a_turn_that_leaves_a_call_that_is_surely_wrong_is_sent_back_to_fix_it() {
    // a real run gave a constructor its two arguments in each other's places, was shown the right definition with the
    // write's own result, and went on: nothing was ever drawn
    for steps in [false, true] {
        let (port, got) = server(Box::new(move |path, _body, n| {
            if let Some(r) = base(path) {
                return r;
            }
            // with a plan there are two answers before the write
            let n = if steps { n } else { n + 2 };
            match n {
                1 => sse(&[call("t1", "todo", r#"{"items": [{"text": "main.js"}]}"#), done("tool_calls")]),
                2 => sse(&[content("Planned."), done("stop")]),
                3 => sse(&[call("c1", "command", r#"{"cmd": "mkdir -p node_modules/lib && printf 'export class Mesh {\n\tconstructor( geometry = 1, material = 2 ) {\n\t}\n}\n' > node_modules/lib/index.js; echo '{}' > node_modules/lib/package.json"}"#), done("tool_calls")]),
                4 => sse(&[call("w1", "write", r#"{"path": "main.js", "content": "import { Mesh } from 'lib';\nconst m = new Mesh(new PlainMaterial(), new BoxGeometry());\n"}"#), done("tool_calls")]),
                5 => sse(&[call("c2", "command", r#"{"cmd": "sh -c 'test -f main.js'"}"#), done("tool_calls")]),
                6 => sse(&[content("Written and checked."), done("stop")]),
                7 => sse(&[call("e1", "edit", r#"{"path": "main.js", "old": "new PlainMaterial(), new BoxGeometry()", "new": "new BoxGeometry(), new PlainMaterial()"}"#), done("tool_calls")]),
                n => sse(&[content(&format!("Turn {} done.", n)), done("stop")]),
            }
        }));
        let (out, files) = run(port, &format!("/command auto\n/tests off\n/code-reviewer off\n/experts off\n/fission off\n/steps {}\nmake it\n", if steps { "on" } else { "off" }), &["main.js"]);
        assert!(files[0].contains("new Mesh(new BoxGeometry(), new PlainMaterial())"), "{}", out);
        assert_eq!(out.matches("1 call against the library's own definition still in the files: asking for the fix").count(), 1, "{}", out);
        let got = got.lock().unwrap();
        let at = if steps { 6 } else { 4 };
        assert!(got[at].contains("are wrong by the library's own definition") && got[at].contains("argument 1 is a PlainMaterial, which belongs at place 2 (`material`)") && got[at].contains("(in main.js)") && got[at].contains("every other call in that file that is wrong in the same way"), "{}", out);
        assert_eq!(got.len(), at + 2, "{}", out);
    }
}
