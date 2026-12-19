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
