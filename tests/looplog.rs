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
