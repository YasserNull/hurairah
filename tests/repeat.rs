use hurairah::repeat::{key, Log};

#[test]
fn the_same_call_written_another_way_is_the_same_call() {
    assert_eq!(key("todo", r#"{"b": 1, "a": [1, {"y": 2, "x": 1}]}"#), key("todo", r#"{"a":[1,{"x":1,"y":2}],"b":1}"#));
    assert_ne!(key("todo", r#"{"a": 1}"#), key("search", r#"{"a": 1}"#));
    assert_eq!(key("todo", ""), key("todo", "{}"));
}

#[test]
fn a_call_repeats_only_when_nothing_that_changes_ran_since() {
    let mut l = Log::default();
    l.add("command", r#"{"command": "git status"}"#);
    // the same command right after: a repeat of call 1
    assert_eq!(l.earlier("command", r#"{"command":"git status"}"#), Some(1));
    l.add("search", r#"{"query": "x"}"#);
    // a search reads only: still a repeat
    assert_eq!(l.earlier("command", r#"{"command":"git status"}"#), Some(1));
    assert_eq!(l.earlier("search", r#"{"query":"x"}"#), Some(2));
    // another command may have changed what git status prints: not a repeat
    l.add("command", r#"{"command": "touch f"}"#);
    assert_eq!(l.earlier("command", r#"{"command":"git status"}"#), None);
    assert_eq!(l.earlier("search", r#"{"query":"x"}"#), None);
    // the command just run, again: a repeat of call 3
    assert_eq!(l.earlier("command", r#"{"command":"touch f"}"#), Some(3));
    assert_eq!(l.earlier("todo", r#"{"items":["a"]}"#), None);
}

#[test]
fn an_edit_or_a_write_changes_files_so_the_check_after_it_runs_again() {
    for tool in ["edit", "write"] {
        let mut l = Log::default();
        l.add("command", r#"{"cmd": "make test"}"#);
        l.add(tool, r#"{"path": "a.c", "old": "x", "new": "y"}"#);
        assert_eq!(l.earlier("command", r#"{"cmd": "make test"}"#), None, "{}", tool);
    }
}

#[test]
fn jasosa_runs_again_on_purpose_and_clear_forgets() {
    let mut l = Log::default();
    l.add("jasosa", r#"{"action":"run"}"#);
    assert_eq!(l.earlier("jasosa", r#"{"action":"run"}"#), None);
    l.add("todo", r#"{"items":["a"]}"#);
    l.add_answer("  done  ");
    assert!(l.answer_repeats("done"));
    assert!(!l.answer_repeats("done!"));
    assert!(!l.answer_repeats("   "));
    l.clear();
    assert_eq!(l.earlier("todo", r#"{"items":["a"]}"#), None);
    assert!(!l.answer_repeats("done"));
}

#[test]
fn a_call_keeps_its_first_result_and_a_repeat_gets_it_back() {
    let mut l = Log::default();
    l.add_call("c1", "command", r#"{"command": "ls"}"#);
    l.result("c1", "a\nb\n");
    l.result("c1", "later text for the same id is not kept");
    assert_eq!(l.result_of(1), Some("a\nb\n"));
    assert_eq!(l.result_of(2), None);
    let t = hurairah::repeat::result_text(1, l.result_of(1));
    assert!(t.contains("call 1") && t.contains("a\nb\n") && t.contains("do not make this call again"), "{}", t);
    let long = "x".repeat(hurairah::repeat::RESULT_CHARS + 10);
    assert!(hurairah::repeat::result_text(1, Some(&long)).contains("[... 10 more characters]"));
}
