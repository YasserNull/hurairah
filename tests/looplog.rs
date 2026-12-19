use hurairah::looplog::{format, path, write, Entry};

fn entry(what: &str) -> Entry {
    Entry {
        kind: "tool call".into(),
        by: "hurairah",
        what: what.into(),
        matched: "call 8 of this request".into(),
        action: "not run; the result of call 8 went back to the model (1 repeated call in a row)".into(),
        step: Some("2/5 write the game loop".into()),
    }
}

#[test]
fn an_entry_says_the_kind_what_it_matched_what_was_done_and_the_repeated_call() {
    let s = format(&entry(r#"command {"command": "ls"}"#), 0);
    assert!(s.starts_with("## 19700101-0000 UTC · repeated tool call (hurairah)"), "{}", s);
    for l in ["- step: 2/5 write the game loop", "- same as: call 8 of this request", "- done: not run;", "```\ncommand {\"command\": \"ls\"}\n```"] {
        assert!(s.contains(l), "{:?} not in {}", l, s);
    }
}

#[test]
fn text_with_fences_cannot_close_the_block_and_long_text_is_cut() {
    let s = format(&entry("a ``` b ```` c"), 0);
    assert!(s.contains("`````\na ``` b ```` c\n`````"), "{}", s);
    let long = "x".repeat(hurairah::looplog::WHAT_CHARS + 5);
    assert!(format(&entry(&long), 0).contains("[... 5 more characters]"));
}

#[test]
fn entries_are_added_to_the_project_file_under_a_heading() {
    let dir = std::env::temp_dir().join(format!("hurairah-looplog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let p = path(Some(&dir));
    assert!(p.ends_with(".hurairah/loop.md"), "{}", p.display());
    write(&p, &entry("one"), 0).unwrap();
    write(&p, &entry("two"), 60).unwrap();
    let t = std::fs::read_to_string(&p).unwrap();
    assert_eq!(t.matches("# Repeats caught").count(), 1, "{}", t);
    assert!(t.find("one").unwrap() < t.find("two").unwrap(), "{}", t);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_call_is_written_as_its_tool_and_arguments_with_long_ones_cut() {
    let file = "line\n".repeat(3000);
    let cmd = format!("cat >> game.html << 'EOF'\n{}EOF", file);
    let args = hurairah::json::Json::obj(vec![("cmd", hurairah::json::Json::str(&cmd))]).dump();
    let t = hurairah::looplog::call_text("command", &args);
    assert!(t.starts_with("tool: command\ncmd: cat >> game.html << 'EOF'\nline"), "{}", t);
    assert!(t.contains(&format!("more characters, {} in all]", cmd.chars().count())), "{}", t);
    assert!(t.chars().count() < hurairah::looplog::VALUE_CHARS + 120, "{}", t.chars().count());
    assert_eq!(hurairah::looplog::key_text(r#"todo {"items":["a"]}"#), "tool: todo\nitems: [\"a\"]");
}

#[test]
fn the_call_limit_is_named_as_itself_not_as_a_repeat() {
    let e = Entry {
        kind: "call limit".into(),
        by: "hurairah",
        what: "tool: command\ncmd: make".into(),
        matched: "the model called a tool again after the limit of 24 calls".into(),
        action: "the turn ended".into(),
        step: None,
    };
    let s = format(&e, 0);
    assert!(s.contains("· call limit reached (hurairah)") && !s.contains("repeated"), "{}", s);
    assert!(s.contains("- why: the model called a tool again") && s.contains("- the call it wanted:"), "{}", s);
}
