use hurairah::compact;
use hurairah::json::Json;

fn m(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

fn call(id: &str, name: &str, args: &str) -> Json {
    let f = Json::obj(vec![("name", Json::str(name)), ("arguments", Json::str(args))]);
    let c = Json::obj(vec![("id", Json::str(id)), ("type", Json::str("function")), ("function", f)]);
    Json::obj(vec![("role", Json::str("assistant")), ("content", Json::str("")), ("tool_calls", Json::Arr(vec![c]))])
}

fn result(id: &str, text: &str) -> Json {
    Json::obj(vec![("role", Json::str("tool")), ("tool_call_id", Json::str(id)), ("content", Json::str(text))])
}

fn content(m: &Json) -> &str {
    m.get("content").and_then(Json::as_str).unwrap_or("")
}

fn chat() -> Vec<Json> {
    vec![
        m("system", "sys"),
        m("user", "build the parser"),
        call("c1", "write", r#"{"path":"src/a.rs","text":"x"}"#),
        result("c1", "wrote src/a.rs"),
        call("c2", "command", r#"{"command":"cargo build"}"#),
        result("c2", "error: missing ;"),
        call("c3", "edit", r#"{"path":"src/b.rs","old":"a","new":"b"}"#),
        result("c3", "edited src/b.rs"),
        m("assistant", "done"),
        m("user", "now add tests"),
    ]
}

#[test]
fn kept_takes_the_first_request_files_and_last_two_results() {
    let k = compact::kept(&chat());
    assert_eq!(k.first, "build the parser");
    assert_eq!(k.files, vec!["src/a.rs".to_string(), "src/b.rs".to_string()]);
    assert_eq!(k.results, vec![("command".to_string(), "error: missing ;".to_string()), ("edit".to_string(), "edited src/b.rs".to_string())]);
    assert_eq!(k.last_user.as_ref().map(content), Some("now add tests"));
    assert!(!k.worked); // nothing after the last message yet
}

#[test]
fn an_open_turn_keeps_the_last_message_after_the_summary() {
    let mut c = chat();
    c.push(call("c4", "command", r#"{"command":"cargo test"}"#));
    c.push(result("c4", "1 failed"));
    let out = compact::rebuild(&c, "Goal: parser", &["To-do (1/2 done)".to_string()], true);
    assert_eq!(out.len(), 4);
    assert_eq!(content(&out[0]), "sys");
    let s = content(&out[1]);
    assert!(s.contains("build the parser") && s.contains("Goal: parser") && s.contains("To-do (1/2 done)"));
    assert!(s.contains("- src/a.rs") && s.contains("--- command ---\n1 failed"));
    assert!(!s.contains("The user's last message")); // it follows as its own message
    assert!(compact::is_summary(&out[1]));
    assert_eq!(content(&out[2]), compact::ACK);
    assert!(content(&out[3]).starts_with("now add tests") && content(&out[3]).ends_with(compact::CONTINUE_NOTE));
}

#[test]
fn between_turns_the_last_message_goes_into_the_summary() {
    let mut c = chat();
    c.push(m("assistant", "tests added"));
    let out = compact::rebuild(&c, "Goal: parser", &[], false);
    assert_eq!(out.len(), 3);
    assert!(content(&out[1]).contains("The user's last message (answered):\nnow add tests"));
}

#[test]
fn a_new_message_is_not_marked_as_started() {
    let out = compact::rebuild(&chat(), "s", &[], true);
    assert_eq!(content(&out[3]), "now add tests");
}

#[test]
fn a_second_compaction_keeps_the_first_request_and_files() {
    let mut c = chat();
    c.push(call("c4", "command", r#"{"command":"cargo test"}"#));
    c.push(result("c4", "ok"));
    let once = compact::rebuild(&c, "one", &[], true);
    let mut again = once.clone();
    again.push(call("c5", "write", r#"{"path":"tests/t.rs","text":"x"}"#));
    again.push(result("c5", "wrote tests/t.rs"));
    let k = compact::kept(&again);
    assert_eq!(k.first, "build the parser");
    assert_eq!(k.files, vec!["src/a.rs".to_string(), "src/b.rs".to_string(), "tests/t.rs".to_string()]);
    let twice = compact::rebuild(&again, "two", &[], true);
    let last = content(&twice[3]);
    assert_eq!(last.matches(compact::CONTINUE_NOTE).count(), 1); // the note is not added twice
}

#[test]
fn the_summary_key_never_goes_to_the_server() {
    let out = compact::rebuild(&chat(), "s", &[], true);
    let wire = hurairah::tools::wire(&out, "", hurairah::tools::Mode::Native, false);
    assert!(wire.iter().all(|w| w.get(compact::KEY).is_none()));
}

#[test]
fn no_summary_still_keeps_what_is_kept() {
    let out = compact::rebuild(&chat(), "  ", &[], true);
    assert!(content(&out[1]).contains("none could be written") && content(&out[1]).contains("build the parser"));
}

#[test]
fn thinking_left_in_the_summary_is_taken_out() {
    assert_eq!(compact::clean("<think>hmm</think>\nGoal: x"), "Goal: x");
    assert_eq!(compact::clean("half thought</think> Goal: y "), "Goal: y");
    assert_eq!(compact::clean("Goal: z"), "Goal: z");
}

#[test]
fn long_results_keep_their_start_and_end() {
    let long = "a".repeat(5000) + "END";
    let e = compact::ends(&long, 100);
    assert!(e.starts_with("aaaa") && e.ends_with("END") && e.contains("characters left out"));
    assert_eq!(compact::ends("short", 100), "short");
}

#[test]
fn due_budget_and_percent() {
    assert!(compact::due(24576, 32768, 75) && !compact::due(24575, 32768, 75));
    assert!(!compact::due(32000, 32768, 0)); // off
    assert!(!compact::due(100, 0, 75)); // context not known
    assert_eq!(compact::budget(24576, 32768), Some(7936)); // room 7936, a quarter is 8192
    assert_eq!(compact::budget(1000, 32768), Some(8192));
    assert_eq!(compact::budget(32000, 32768), None);
    assert_eq!(compact::percent_named("on"), Some(compact::DEFAULT_PERCENT));
    assert_eq!(compact::percent_named("off"), Some(0));
    assert_eq!(compact::percent_named("80%"), Some(80));
    assert_eq!(compact::percent_named("10"), None);
    assert_eq!(compact::percent_named("x"), None);
}

#[test]
fn the_estimate_counts_text_and_calls() {
    let e = compact::estimate(&chat());
    assert!(e > 20 && e < 200, "{}", e);
}

#[test]
fn a_chat_compacted_for_a_review_keeps_the_last_message_and_its_answer() {
    let mut c = chat();
    c.push(call("c4", "command", r#"{"command":"cargo test"}"#));
    c.push(result("c4", "1 passed"));
    c.push(m("assistant", "tests added\nResult: works"));
    let out = compact::rebuild_answered(&c, "Goal: parser", &[]);
    assert_eq!(out.len(), 5);
    assert!(compact::is_summary(&out[1]) && content(&out[2]) == compact::ACK);
    // answered, so nothing says that work on it goes on
    assert_eq!(content(&out[3]), "now add tests");
    assert_eq!(content(&out[4]), "tests added\nResult: works");
    // a worker's report is its last answer, not the line that takes the summary
    assert_eq!(hurairah::fission::worker_summary(&out), "tests added\nResult: works");
}
