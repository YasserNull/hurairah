use hurairah::api::Delta;
use hurairah::json::{self, Json};
use hurairah::research::fetch::{FetchError, Fetched};
use hurairah::research::run::Web;
use hurairah::research::search::{Backend, Hit};
use hurairah::settings::{CommandMode, Switches};
use hurairah::tools::{self, command, search, todo, Call, Calls, Format, Mode, TextCalls};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

fn all_on() -> Switches {
    Switches::default()
}

#[test]
fn format_from_template() {
    // the same answers as BadPolyStrata's serve/toolformat.py
    let xml = "{% if tools %}<tool_call>\n<function=x>\n<parameter=y>{% endif %}";
    assert_eq!(tools::tool_format(xml), Format::Xml);
    let js = "{% if tools %}{{ tools | tojson }}<tool_call>{\"name\": ...}</tool_call>{% endif %}";
    assert_eq!(tools::tool_format(js), Format::Json);
    assert_eq!(tools::tool_format("<｜DSML｜invoke>"), Format::Dsml);
    assert_eq!(tools::tool_format("{{ '<tool_calls{}>'.format(s) }}"), Format::Hy4);
    assert_eq!(tools::tool_format("{{ messages }}<|im_start|>"), Format::None);
    assert_eq!(tools::tool_format(""), Format::None);
    assert_eq!(tools::tool_format("{% if tools %}[AVAILABLE_TOOLS]{% endif %}"), Format::Other);
    assert_eq!(tools::mode_for(None), Mode::Native);
    assert_eq!(tools::mode_for(Some("{{ messages }}")), Mode::Text);
    assert_eq!(tools::mode_for(Some(xml)), Mode::Native);
}

#[test]
fn only_tools_that_are_on() {
    let mut sw = all_on();
    let names = |sw: &Switches| -> Vec<String> {
        tools::defs(sw).as_arr().unwrap().iter().map(|t| t.get("function").unwrap().get("name").unwrap().as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names(&sw), ["search", "command", "job", "edit", "write", "research", "todo", "expert", "skill"]);
    sw.search = false;
    sw.command = CommandMode::Off;
    assert_eq!(names(&sw), ["research", "todo", "expert", "skill"]);
    let note = tools::system_note(&sw, Mode::Native);
    assert!(note.contains("search (/search on)"), "{}", note);
    assert!(note.contains("command (/command on)"), "{}", note);
    assert!(!note.contains("CALL"));
    // text mode explains how to call
    let t = tools::system_note(&all_on(), Mode::Text);
    assert!(t.contains("CALL <tool> <JSON arguments>") && t.contains("- search {\"query\": string}"), "{}", t);
    // every tool off: no tools list, only how to turn them on
    let off = Switches { search: false, command: CommandMode::Off, research: false, todo: false, experts: false, skills: false, ..Switches::default() };
    assert_eq!(tools::defs(&off), Json::Arr(vec![]));
    assert!(tools::system_note(&off, Mode::Native).starts_with("These tools exist"));
}

#[test]
fn mentions_are_hints() {
    // the doubled @search from the user's example counts once
    let line = "run @command time --help , and @search @search what the time and compare";
    assert_eq!(tools::mentioned(line), ["command", "search"]);
    let n = tools::mention_note(line, &all_on()).unwrap();
    assert!(n.contains("the command tool and the search tool"), "{}", n);
    let mut sw = all_on();
    sw.search = false;
    let n = tools::mention_note(line, &sw).unwrap();
    assert!(n.contains("@search, but the search tool is off") && n.contains("/search on"), "{}", n);
    assert_eq!(tools::mention_note("no tools here, mail me @ home", &all_on()), None);
    assert_eq!(tools::mentioned("@research: what is llm?"), ["research"]);
}

fn run_text(mode: Mode, pieces: &[&str]) -> (String, Vec<(String, String)>, TextCalls) {
    let mut tc = TextCalls::new(mode);
    let mut out = vec![];
    for p in pieces {
        if tc.stop {
            break;
        }
        out.extend(tc.feed(Delta::Content(p.to_string())));
    }
    tc.flush(&mut out);
    let mut text = String::new();
    let mut calls = vec![];
    for d in out {
        match d {
            Delta::Content(t) => text.push_str(&t),
            Delta::ToolCall { name, args, .. } => calls.push((name.unwrap(), args)),
            _ => {}
        }
    }
    (text, calls, tc)
}

#[test]
fn call_lines_in_text_mode() {
    let (text, calls, tc) = run_text(Mode::Text, &["Let me check.\nCA", "LL search {\"query\": ", "\"llm\"}\nmore junk"]);
    assert_eq!(text, "Let me check.\n");
    assert_eq!(calls, vec![("search".to_string(), "{\"query\": \"llm\"}".to_string())]);
    assert!(tc.stop, "the answer stops at the end of the CALL line");
    // a call with no newline after it, at the very end
    let (_, calls, _) = run_text(Mode::Text, &["CALL command {\"cmd\": \"date\"}"]);
    assert_eq!(calls[0].0, "command");
    // a line that only starts like CALL is text
    let (text, calls, _) = run_text(Mode::Text, &["CALLED it\n"]);
    assert_eq!((text.as_str(), calls.len()), ("CALLED it\n", 0));
    // in native mode CALL lines are just text
    let (text, calls, _) = run_text(Mode::Native, &["CALL search {}\n"]);
    assert_eq!((text.as_str(), calls.len()), ("CALL search {}\n", 0));
}

#[test]
fn raw_markup_left_by_the_server() {
    // JSON form (Qwen3, Hermes)
    let (text, calls, tc) = run_text(Mode::Native, &["ok <tool_", "call>\n{\"name\": \"search\", \"arguments\": {\"query\": \"x\"}}\n</tool_call>"]);
    assert_eq!(text, "ok ");
    assert_eq!(calls, vec![("search".to_string(), "{\"query\":\"x\"}".to_string())]);
    assert!(tc.raw);
    // XML form (Qwen3.6)
    let (_, calls, _) = run_text(Mode::Native, &["<tool_call>\n<function=command>\n<parameter=cmd>\ntime --help\n</parameter>\n</function>\n</tool_call>"]);
    let args = json::parse(&calls[0].1).unwrap();
    assert_eq!((calls[0].0.as_str(), args.get("cmd").unwrap().as_str()), ("command", Some("time --help")));
    assert!(tools::has_raw_markup("x <function=a>"));
    assert!(!tools::has_raw_markup("plain text"));
}

#[test]
fn native_call_pieces() {
    let mut c = Calls::default();
    c.add(0, Some("a".into()), Some("search".into()), "{\"qu");
    c.add(1, None, Some("todo".into()), "{}");
    c.add(0, None, None, "ery\":\"x\"}");
    let mut n = 0;
    let v = c.done(&mut n);
    assert_eq!(v[0], Call { id: "a".into(), name: "search".into(), args: "{\"query\":\"x\"}".into() });
    assert_eq!(v[1].id, "call_2");
    assert_eq!(v[0].arg("query").as_deref(), Some("x"));
    // the only argument under another name still works
    let c = Call { id: "b".into(), name: "search".into(), args: "{\"q\":\"y\"}".into() };
    assert_eq!(c.arg("query").as_deref(), Some("y"));
    let bad = Call { id: "b".into(), name: "search".into(), args: "{oops".into() };
    assert_eq!(bad.json(), None);
}

#[test]
fn chat_in_text_form() {
    let m = |r: &str, c: &str| Json::obj(vec![("role", Json::str(r)), ("content", Json::str(c))]);
    let call = Call { id: "c1".into(), name: "search".into(), args: "{\"query\":\"x\"}".into() };
    let call2 = Call { id: "c2".into(), name: "command".into(), args: "{\"cmd\":\"date\"}".into() };
    let chat = vec![m("system", "base"), m("user", "hi"), tools::assistant("", &[call.clone(), call2.clone()]), tools::result(&call, "found it"), tools::result(&call2, "Mon")];
    let native = tools::wire(&chat, "NOTE", Mode::Native, false);
    assert_eq!(native[0].get("content").unwrap().as_str(), Some("base\n\nNOTE"));
    assert_eq!(native[3].get("role").unwrap().as_str(), Some("tool"));
    let text = tools::wire(&chat, "NOTE", Mode::Text, false);
    assert_eq!(text.len(), 4, "the two results become one message");
    assert_eq!(text[2].get("content").unwrap().as_str(), Some("CALL search {\"query\":\"x\"}\nCALL command {\"cmd\":\"date\"}"));
    assert_eq!(text[3].get("content").unwrap().as_str(), Some("RESULT search:\nfound it\n\nRESULT command:\nMon"));
    assert!(text.iter().all(|x| x.get("tool_calls").is_none()));
    // nearly full: older results are cut, the last two stay
    let long = (0..20).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    let c3 = Call { id: "c3".into(), name: "search".into(), args: "{\"query\":\"y\"}".into() };
    let mut chat2 = chat.clone();
    chat2[3] = tools::result(&call, &long);
    chat2.push(tools::assistant("", std::slice::from_ref(&c3)));
    chat2.push(tools::result(&c3, "last"));
    let cut = tools::wire(&chat2, "", Mode::Native, true);
    let first = cut[3].get("content").unwrap().as_str().unwrap();
    assert!(first.contains("line 4") && !first.contains("line 5") && first.contains("cut"), "{}", first);
    assert_eq!(cut[4].get("content").unwrap().as_str(), Some("Mon"));
}

#[test]
fn todo_list() {
    let a = json::parse(r#"{"items":[{"text":"search","done":true},{"text":"compare"},"answer"]}"#).unwrap();
    let items = todo::parse(&a).unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(todo::lines(&items), ["To-do (1/3 done)", "  ✓ search", "  ✱ compare", "  ○ answer"]);
    assert_eq!(todo::result(&items), "to-do list saved: 3 steps, 2 still open");
    assert!(todo::parse(&json::parse("{}").unwrap()).is_err());
}

#[test]
fn command_runs() {
    let no = AtomicBool::new(false);
    let r = command::run("echo hi; echo err >&2; exit 3", Duration::from_secs(10), &no).unwrap();
    assert_eq!(r.output, "hi\nerr\n");
    assert_eq!(r.code, Some(3));
    assert!(r.summary().starts_with("exit 3 · "));
    assert!(r.text().starts_with("exit code 3 after"));
    // long output: first and last 4 KB
    let r = command::run("seq 1 100000", Duration::from_secs(20), &no).unwrap();
    assert!(r.output.starts_with("1\n2\n") && r.output.ends_with("100000\n") && r.output.contains("bytes left out"));
    assert!(r.output.len() < 9000);
    // the time limit stops it and what it started
    let r = command::run("sleep 30 & sleep 30", Duration::from_millis(300), &no).unwrap();
    assert_eq!(r.code, None);
    assert!(r.stopped.as_deref().unwrap().starts_with("took over"));
    assert!(r.secs < 5.0);
    // Ctrl+C
    let yes = AtomicBool::new(true);
    let r = command::run("sleep 30", Duration::from_secs(60), &yes).unwrap();
    assert_eq!(r.stopped.as_deref(), Some("stopped by the user"));
    // nothing comes from stdin
    let r = command::run("cat; echo done", Duration::from_secs(5), &no).unwrap();
    assert_eq!(r.output, "done\n");
}

struct Fake;

impl Web for Fake {
    fn search(&mut self, _b: &Backend, _q: &str, _t: &Path, _c: &AtomicBool) -> Result<Vec<Hit>, String> {
        let h = |u: &str, t: &str| Hit { url: u.into(), title: t.into(), snippet: format!("about {}", t), from: "web" };
        Ok(vec![h("http://a/1", "One"), h("http://a/2", "Two"), h("http://a/3", "Three")])
    }
    fn fetch(&mut self, url: &str, dest: &Path, _m: u64, _c: &AtomicBool) -> Result<Fetched, FetchError> {
        let filler = "Nothing to see in this part of the page. ".repeat(60);
        let body = format!("<html><body><p>{}</p><p>A large language model (LLM) is a model trained on text.</p><p>{}</p></body></html>", filler, filler);
        fs::write(dest, body).unwrap();
        Ok(Fetched { status: 200, ctype: "text/html".into(), url: url.into(), path: dest.to_path_buf(), size: 0 })
    }
    fn clone_repo(&mut self, _u: &str, _d: &Path, _c: &AtomicBool) -> Result<(), String> {
        Err("no".into())
    }
}

#[test]
fn search_reads_best_parts() {
    let tmp = std::env::temp_dir().join(format!("hurairah-search-{}", std::process::id()));
    let f = search::run(&mut Fake, "what is a large language model", None, &tmp, &AtomicBool::new(false)).unwrap();
    assert_eq!((f.hits, f.read), (3, 2));
    assert!(f.text.starts_with("Results:\n1. One <http://a/1>"));
    assert!(f.text.contains("trained on text"), "{}", f.text);
    assert!(f.text.len() <= search::MAX + 500);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn head_and_tail() {
    assert_eq!(tools::head_tail("short", 10), "short");
    let s = "a".repeat(50) + &"b".repeat(50);
    let t = tools::head_tail(&s, 10);
    assert!(t.starts_with("aaaaaaaaaa\n[... 80 bytes") && t.ends_with("bbbbbbbbbb"));
}

#[test]
fn reasoning_stays_here() {
    use hurairah::repl::with_reasoning;
    let m = |r: &str, c: &str| Json::obj(vec![("role", Json::str(r)), ("content", Json::str(c))]);
    let a = with_reasoning(m("assistant", "use aa"), "\nthe user has GTK\n", "use aa");
    assert_eq!(a.get("reasoning").and_then(Json::as_str), Some("the user has GTK"));
    // no thinking, or thinking that became the answer: nothing added
    assert!(with_reasoning(m("assistant", "x"), "  ", "x").get("reasoning").is_none());
    assert!(with_reasoning(m("assistant", "x"), "x", "x").get("reasoning").is_none());
    // saved with the chat, never sent
    let chat = vec![m("system", "s"), m("user", "q"), a.clone()];
    for mode in [Mode::Native, Mode::Text] {
        let w = tools::wire(&chat, "", mode, false);
        assert!(w.iter().all(|x| x.get("reasoning").is_none()), "{:?}", mode);
        assert_eq!(w[2].get("content").and_then(Json::as_str), Some("use aa"));
    }
    let cut = tools::wire(&chat, "", Mode::Native, true);
    assert!(cut[2].get("reasoning").is_none());
}

#[test]
fn the_expert_tool_is_one_switch_and_names_its_experts() {
    use hurairah::settings::Switches;
    let mut sw = all_on();
    sw.experts = true;
    let names: Vec<String> = hurairah::tools::defs(&sw).as_arr().unwrap().iter().map(|d| d.get("function").and_then(|f| f.get("name")).and_then(|n| n.as_str()).unwrap().to_string()).collect();
    assert!(names.contains(&"expert".to_string()), "{:?}", names);
    sw.experts = false;
    assert!(!hurairah::tools::is_on(&sw, "expert"));
    // off: the model is told /experts turns it on (not /expert on)
    let note = hurairah::tools::system_note(&sw, hurairah::tools::Mode::Native);
    assert!(note.contains("/experts on") && !note.contains("/expert on"), "{}", note);
    let _: Switches = sw;
}

#[test]
fn a_mention_of_an_expert_is_a_hint_with_or_without_a_tool_word() {
    use hurairah::settings::Switches;
    let mut sw = Switches::default();
    sw.experts = true;
    let h = hurairah::tools::mention_note("@experts/programmer write a parser", &sw).unwrap();
    assert!(h.contains("call the expert tool with name programmer"), "{}", h);
    sw.experts = false;
    let h = hurairah::tools::mention_note("@experts/programmer write a parser", &sw).unwrap();
    assert!(h.contains("the experts are off") && h.contains("/experts on"), "{}", h);
    // a message with no mention gets no note
    assert!(hurairah::tools::mention_note("just a question", &sw).is_none());
}

#[test]
fn the_at_menu_lists_the_experts() {
    let m = hurairah::repl::mention_menu("@exp").unwrap();
    let names: Vec<&str> = m.iter().map(|i| i.text.as_str()).collect();
    assert_eq!(names, ["@experts/programmer", "@experts/planner"]);
}

#[test]
fn a_call_written_in_the_thinking_is_found() {
    let t = "Empty directory. Let's build the game.<tool_call>\n<function=expert>\n<parameter=name>\nprogrammer\n</parameter>\n</function>\n</tool_call>";
    let c = hurairah::tools::raw_calls_in(t);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].0, "expert");
    assert!(c[0].1.contains("programmer"), "{}", c[0].1);
    assert!(hurairah::tools::raw_calls_in("no call here").is_empty());
}

#[test]
fn a_call_is_drawn_as_its_values_while_it_streams() {
    use hurairah::tools::ArgView;
    let json = r#"{"cmd": "cat > a.html <<'EOF'\n<p class=\"x\">hi \u00e9</p>\nEOF"}"#;
    // in any pieces, the same text
    let whole = ArgView::default().feed(json);
    assert_eq!(whole, "cat > a.html <<'EOF'\n<p class=\"x\">hi é</p>\nEOF");
    let mut v = ArgView::default();
    let parts: String = json.chars().collect::<Vec<_>>().chunks(3).map(|c| v.feed(&c.iter().collect::<String>())).collect();
    assert_eq!(parts, whole);
    // keys are not drawn; each value on its own line; numbers and booleans left out
    let todo = r#"{"items": [{"text": "draw the bird", "done": true}, {"text": "pipes", "done": false}]}"#;
    assert_eq!(ArgView::default().feed(todo), "draw the bird\npipes");
    assert_eq!(ArgView::default().feed(r#"{"action": "load", "name": "x"}"#), "load\nx");
    assert_eq!(ArgView::default().feed("{}"), "");
}

#[test]
fn a_call_written_as_text_says_it_is_being_written() {
    use hurairah::tools::{Mode, TextCalls};
    let mut tc = TextCalls::new(Mode::Native);
    let mut out = vec![];
    for p in ["Sure.\n<tool_call>", "{\"name\": \"command\", ", "\"arguments\": {\"cmd\": \"ls\"}}", "</tool_call>"] {
        out.extend(tc.feed(Delta::Content(p.to_string())));
    }
    let held = out.iter().filter(|d| matches!(d, Delta::CallText(_))).count();
    // the pieces while the block is open, not the plain text and not the closing piece
    assert_eq!(held, 3, "{:?}", out);
    assert!(out.iter().any(|d| matches!(d, Delta::ToolCall { name: Some(n), .. } if n == "command")));
    // plain text says nothing
    let out = TextCalls::new(Mode::Text).feed(Delta::Content("just an answer\n".into()));
    assert!(!out.iter().any(|d| matches!(d, Delta::CallText(_))));
}

#[test]
fn the_map_tool_is_there_only_with_an_index() {
    let mut sw = Switches::default();
    assert!(!tools::defs(&sw).dump().contains("\"name\":\"map\""));
    // no index is not a tool turned off
    assert!(!tools::system_note(&sw, Mode::Native).contains("map (/init)"));
    sw.map_here = true;
    let d = tools::defs(&sw).dump();
    assert!(d.contains("\"name\":\"map\"") && d.contains("instead of reading files"), "{}", d);
}

#[test]
fn a_command_never_keeps_the_chat_waiting() {
    let no = AtomicBool::new(false);
    // output with no end: the time limit stops it, with what it wrote kept short
    let r = command::run("yes", Duration::from_millis(500), &no).unwrap();
    assert!(r.stopped.as_deref().unwrap().starts_with("took over"), "{:?}", r.stopped);
    assert!(r.secs < 5.0, "{}", r.secs);
    assert!(r.output.starts_with("y\ny\n") && r.output.contains("bytes left out") && r.output.len() < 9000);
    // a server left in the background: the command ends when its own part does, and the server is stopped
    let mark = std::env::temp_dir().join(format!("hz-bg-{}", std::process::id()));
    let _ = std::fs::remove_file(&mark);
    let cmd = format!("(sleep 2; touch {}) & echo started", mark.display());
    let t = std::time::Instant::now();
    let r = command::run(&cmd, Duration::from_secs(30), &no).unwrap();
    assert!(t.elapsed().as_secs_f64() < 2.0, "{:?}", t.elapsed());
    assert_eq!(r.code, Some(0));
    assert!(r.output.starts_with("started\n") && r.output.contains("left running in the background were stopped"), "{}", r.output);
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!mark.exists(), "the background job went on");
    // a program that leaves the group still cannot hold the chat: a short wait, then the output so far
    if std::process::Command::new("setsid").arg("--version").output().is_ok() {
        let t = std::time::Instant::now();
        let r = command::run("setsid sleep 30 & echo off", Duration::from_secs(30), &no).unwrap();
        assert!(t.elapsed().as_secs_f64() < 6.0, "{:?}", t.elapsed());
        assert!(r.output.starts_with("off"), "{}", r.output);
    }
}

#[test]
fn a_server_runs_as_a_job_until_it_is_stopped() {
    use hurairah::tools::jobs::Jobs;
    let mut jobs = Jobs::default();
    // a command with no end: it runs on, and its first output comes back
    let (id, first) = jobs.start("echo up; while true; do echo tick; sleep 0.2; done").unwrap();
    assert_eq!(id, 1);
    assert!(first.contains("job 1 started") && first.contains("running for") && first.contains("up\n"), "{}", first);
    std::thread::sleep(Duration::from_millis(500));
    let r = jobs.read(1);
    assert!(r.contains("running") && r.contains("tick"), "{}", r);
    // a read gives only what is new
    let r2 = jobs.read(1);
    assert!(!r2.contains("up\n"), "{}", r2);
    assert!(jobs.list_text().contains("job 1:"));
    let s = jobs.stop(1);
    assert!(s.contains("job 1 stopped"), "{}", s);
    assert!(jobs.read(1).contains("there is no job 1"));
    // one that ends by itself is not waited on for long, and shows its exit code
    let t = std::time::Instant::now();
    let (_, first) = jobs.start("echo done; exit 4").unwrap();
    assert!(t.elapsed() < Duration::from_secs(2) && first.contains("exit code 4"), "{}", first);
    // stop_all stops what still runs, and says which
    jobs.start("sleep 30").unwrap();
    assert_eq!(jobs.stop_all(), vec!["sleep 30".to_string()]);
    assert!(jobs.list.is_empty());
}

#[test]
fn a_long_file_written_in_one_command_gets_a_note_to_write_parts() {
    let body: String = (0..250).map(|i| format!("line {}\n", i)).collect();
    let heredoc = format!("cat > out.txt << 'EOF'\n{}EOF", body);
    let n = command::parts_note(&heredoc).expect("a note");
    assert!(n.contains("252 lines") && n.contains("append true") && n.contains("150 lines") && n.contains("edit tool"), "{}", n);
    // short, or long but writing no file: no note
    assert_eq!(command::parts_note("cat > a.txt << 'EOF'\nhi\nEOF"), None);
    let script: String = (0..250).map(|i| format!("echo {}\n", i)).collect();
    assert_eq!(command::parts_note(&script), None);
}

#[test]
fn a_commands_exit_code_is_the_programs_own_when_the_program_comes_last() {
    for c in ["python3 calc.py", "cd x && printf '1+1\\nquit\\n' | python3 calc.py", "mkdir -p b; ./b/app", "python3 - <<'EOF'\nimport calc\nprint(calc.f() | 1)\nEOF"] {
        assert!(command::ends_in_run(c), "{}", c);
    }
    for c in ["python3 calc.py | tail -1", "python3 calc.py; echo done", "python3 calc.py || true", "python3 calc.py &", "ls calc.py", "cat calc.py", "python3 -m py_compile calc.py", ""] {
        assert!(!command::ends_in_run(c), "{}", c);
    }
}

#[test]
fn the_write_tool_asks_for_files_in_parts_and_commands_point_to_it() {
    let d = tools::defs(&all_on()).dump();
    assert!(d.contains("A longer one goes in parts of about that size") && d.contains("append true"), "{}", d);
    assert!(d.contains("Do not write files with commands") && d.contains("changed with the edit tool"), "{}", d);
}

#[test]
fn a_call_with_none_of_the_arguments_its_tool_needs_is_bare_and_is_not_sent_back() {
    for (n, a) in [("command", "{}"), ("command", ""), ("write", " {} "), ("search", "{}")] {
        assert!(tools::bare(n, a), "{} {:?}", n, a);
    }
    for (n, a) in [("command", "{\"cmd\": \"ls\"}"), ("command", "{\"background\": true}"), ("command", "{"), ("no_such_tool", "{}")] {
        assert!(!tools::bare(n, a), "{} {:?}", n, a);
    }
    let c = |id: &str, args: &str| Call { id: id.into(), name: "command".into(), args: args.into() };
    let (good, bad) = (c("1", "{\"cmd\": \"ls\"}"), c("2", "{}"));
    let user = Json::obj(vec![("role", Json::str("user")), ("content", Json::str("go"))]);
    let chat = vec![
        user,
        tools::assistant("", &[good.clone()]),
        tools::result(&good, "a.txt"),
        tools::assistant("", &[bad.clone()]),
        tools::result(&bad, "no command"),
        tools::assistant("I look again.", &[bad.clone()]),
        tools::result(&bad, "no command"),
    ];
    for mode in [Mode::Native, Mode::Text] {
        let sent = tools::wire(&chat, "", mode, false);
        // the answer with words of its own stays, with its call's result
        assert_eq!(sent.len(), 5, "{:?}", mode);
        assert!(sent[2].dump().contains("a.txt") && sent[3].dump().contains("I look again."), "{:?}", mode);
    }
}

// the forms a small model really wrote: the opening tag of the tool's one argument left out, the closing one too
#[test]
fn a_call_whose_argument_lost_its_tags_keeps_it() {
    let ok = |inner: &str, args: &str| {
        let whole = format!("<tool_call>\n{}\n</tool_call>", inner);
        assert_eq!(tools::parse_text_call(inner).map(|c| c.1).as_deref(), Some(args), "{}", inner);
        for mode in [Mode::Native, Mode::Text] {
            let (_, calls, _) = run_text(mode, &[&whole]);
            assert_eq!(calls, vec![("command".to_string(), args.to_string())], "{:?} {}", mode, inner);
        }
    };
    let cmd = |c: &str| Json::obj(vec![("cmd", Json::str(c))]).dump();
    ok("<function=command>\ncd /x && ls; echo \"exit $?\"\n</parameter>\n</function>", &cmd("cd /x && ls; echo \"exit $?\""));
    ok("<function=command>\ncd /x &&\nmake < in\n</function>", &cmd("cd /x &&\nmake < in"));
    ok("<function=command>\n{\"cmd\": \"ls\"}\n</function>", &cmd("ls"));
    ok("<function=command>\n<parameter=cmd>\nls\n</parameter>\n</function>", &cmd("ls"));
    ok("<function=command>\n./srv\n</parameter>\n<parameter=background>\ntrue\n</parameter>\n</function>", "{\"cmd\":\"./srv\",\"background\":true}");
    // nothing there, or a tool with two needed arguments: which one it is cannot be told
    ok("<function=command>\n</function>", "{}");
    assert_eq!(tools::parse_text_call("<function=write>\na.txt\n</parameter>\n</function>").unwrap().1, "{}");
    // a call that was cut runs nothing
    let (text, calls, _) = run_text(Mode::Text, &["<tool_call>\n<function=command>\nrm -rf build"]);
    assert!(calls.iter().all(|c| c.1 == "{}"), "{} {:?}", text, calls);
}
