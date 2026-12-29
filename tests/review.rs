use hurairah::review::diff::{self, Seen, Snapshot};
use hurairah::review::{self, Kind};
use std::fs;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-review-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn ok_is_nothing_and_issue_lines_are_findings() {
    assert!(review::parse("OK").is_empty());
    assert!(review::parse("ok, looks fine").is_empty());
    let got = review::parse(
        "Here is what I found:\nISSUE: logic | src/a.rs:12 | the start handler is set but the idle state stays on | pressing start leaves both states active, so input goes to the old one | leave the idle state in start()\n- ISSUE: useless | src/a.rs:30 | `tmp` is never read | it is assigned and dropped | remove it\n",
    );
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].kind, Kind::Logic);
    assert_eq!(got[0].place, "src/a.rs:12");
    assert!(got[0].fix.contains("leave the idle state"));
    assert_eq!(got[1].kind, Kind::Useless);
}

#[test]
fn a_finding_with_no_reason_or_an_unknown_kind_is_not_counted() {
    // no reason: the nitpick the reviewer is told to leave out
    assert!(review::parse("ISSUE: bug | a.rs:1 | could be clearer |  | rename").is_empty());
    assert!(review::parse("ISSUE: bug | a.rs:1 | missing semicolon | none | add ;").is_empty());
    // style is not a kind
    assert!(review::parse("ISSUE: style | a.rs:1 | name too short | readers | rename").is_empty());
    // too few fields
    assert!(review::parse("ISSUE: bug | a.rs:1 | wrong").is_empty());
    // the same finding twice is one
    let two = "ISSUE: bug | a.rs:4 | off by one | the last item is skipped | use <=\nISSUE: bug | a.rs:4 | off by one | the last item is skipped | use <=";
    assert_eq!(review::parse(two).len(), 1);
}

#[test]
fn findings_stop_at_the_most() {
    let many: String = (0..40).map(|i| format!("ISSUE: bug | a.rs:{} | wrong | x fails | fix\n", i)).collect();
    assert_eq!(review::parse(&many).len(), review::MAX_FINDINGS);
}

#[test]
fn a_diff_shows_changed_lines_with_a_few_around_and_where_they_start() {
    let before = (1..=20).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    let after = before.replace("line 10", "line ten").replace("line 18\n", "");
    let d = diff::file_diff(&before, &after);
    assert!(d.contains("-line 10\n+line ten\n"), "{}", d);
    assert!(d.contains("-line 18\n"), "{}", d);
    // context: 3 lines before the change, numbered in the new file
    assert!(d.starts_with("@@ line 7\n line 7\n line 8\n line 9\n-line 10"), "{}", d);
    // lines far from any change are not shown
    assert!(!d.contains("line 2\n"), "{}", d);
    // two changes close together are one hunk, far apart two
    assert_eq!(d.matches("@@").count(), 2, "{}", d);
    assert_eq!(diff::file_diff("a\nb\n", "a\nb\n"), "");
    // a new file is all added
    assert_eq!(diff::file_diff("", "x\ny"), "@@ line 1\n+x\n+y\n");
}

#[test]
fn a_large_change_is_still_written() {
    let a: String = (0..5000).map(|i| format!("a{}\n", i)).collect();
    let b: String = (0..5000).map(|i| format!("b{}\n", i)).collect();
    let d = diff::file_diff(&a, &b);
    assert!(d.contains("-a0\n") && d.contains("+b4999\n"));
}

#[test]
fn what_a_step_changed_from_two_snapshots() {
    let d = tmp("snap");
    fs::write(d.join("keep.txt"), "same\n").unwrap();
    fs::write(d.join("edit.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    fs::write(d.join("gone.rs"), "x\n").unwrap();
    let before = diff::take(&d);
    fs::write(d.join("edit.rs"), "fn a() {}\nfn b() { 1 }\n").unwrap();
    fs::remove_file(d.join("gone.rs")).unwrap();
    fs::write(d.join("new.rs"), "fn c() {}\n").unwrap();
    // prose and tool output are not code: not reviewed
    fs::write(d.join("Todo.md"), "- [ ] step\n").unwrap();
    fs::write(d.join("Cargo.lock"), "x\n").unwrap();
    fs::write(d.join("keep.txt"), "changed\n").unwrap();
    let after = diff::take(&d);
    assert_eq!(diff::paths(&before, &after), ["edit.rs", "gone.rs", "new.rs"]);
    assert!(diff::is_code("src/a.rs") && diff::is_code("shader.glsl") && diff::is_code("Makefile"));
    assert!(!diff::is_code("Notes.md") && !diff::is_code("yarn.lock") && !diff::is_code("notes.txt"));
    let t = diff::text(&before, &after, review::MAX_DIFF);
    assert!(t.contains("=== edit.rs\n") && t.contains("+fn b() { 1 }"), "{}", t);
    assert!(t.contains("=== gone.rs (deleted)") && t.contains("=== new.rs (new file)"), "{}", t);
    assert!(!t.contains("keep.txt") && !t.contains("Todo.md"));
    // nothing changed: nothing to review
    assert_eq!(diff::text(&after, &diff::take(&d), review::MAX_DIFF), "");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_file_too_large_is_named_not_shown() {
    let mut a = Snapshot::default();
    let mut b = Snapshot::default();
    a.files.insert("big.bin".into(), Seen::Big("h1".into()));
    b.files.insert("big.bin".into(), Seen::Big("h2".into()));
    let t = diff::text(&a, &b, review::MAX_DIFF);
    assert!(t.contains("big.bin (changed; too large or not text, not shown)"), "{}", t);
}

#[test]
fn the_request_holds_the_step_and_the_changes_and_names_no_topic() {
    let m = review::request("parse the config file", "=== c.rs\n@@ line 1\n+fn parse() {}\n", 1);
    let c = m[0].get("content").and_then(|c| c.as_str()).unwrap().to_string();
    assert!(c.contains("The step: parse the config file") && c.contains("+fn parse() {}"));
    assert!(c.contains("Do not overdo it") && c.contains("OK"));
    assert!(!c.contains("just fixed"));
    let again = review::request("s", "x", 2);
    assert!(again[0].get("content").and_then(|c| c.as_str()).unwrap().contains("just fixed"));
    let l = review::REVIEWER.to_lowercase();
    for w in ["game", "bird", "button", "menu", "flappy", "python", "react"] {
        assert!(!l.contains(w), "{}", w);
    }
}

#[test]
fn the_fix_turn_lists_the_findings_and_keeps_reasoned_lines() {
    let f = review::parse("ISSUE: useless | a.rs:3 | the retry is never needed | the call cannot fail here | remove it");
    let p = review::fix_prompt("step one", &f, 1);
    assert!(p.contains("1. useless at a.rs:3") && p.contains("write that reason in a short comment"), "{}", p);
    assert!(p.contains("run the part's check again"));
    assert!(!p.contains("last round of fixes"));
    assert!(review::fix_prompt("step one", &f, review::MAX_ROUNDS).contains("last round of fixes"));
    assert_eq!(review::summary(&[]), "nothing to fix");
    assert_eq!(review::summary(&f), "1 finding: 1 useless");
}

#[test]
fn what_is_left_is_written_to_review_md() {
    let d = tmp("log");
    let p = d.join(".hurairah").join("review.md");
    let f = review::parse("ISSUE: bug | a.rs:9 | wrong bound | the last item is skipped | use <=");
    review::log(&p, "2026-12-19 17:00", "step one", &["a.rs".into()], &f).unwrap();
    review::log(&p, "2026-12-19 17:05", "step two", &[], &f).unwrap();
    let t = fs::read_to_string(&p).unwrap();
    assert_eq!(t.matches("# Code review").count(), 1);
    assert!(t.contains("## 2026-12-19 17:00 · step one") && t.contains("files: a.rs") && t.contains("- bug at a.rs:9"), "{}", t);
    assert!(t.contains("## 2026-12-19 17:05 · step two"));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_reviewer_asks_at_the_end_of_the_chat_with_its_own_note() {
    use hurairah::json::Json;
    let chat = vec![Json::obj(vec![("role", Json::str("system")), ("content", Json::str("sys"))])];
    let v = hurairah::advisor::in_chat_with(chat, review::request("s", "x", 1), review::NOTE);
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].get("content").and_then(|c| c.as_str()), Some("sys"));
    let c = v[1].get("content").and_then(|c| c.as_str()).unwrap();
    assert!(c.starts_with(review::NOTE) && c.contains("code reviewer"));
}

#[test]
fn the_reviewer_traces_the_entry_flow() {
    let r = hurairah::review::REVIEWER;
    assert!(r.contains("Trace the flow from the program's entry point") && r.contains("builds but never starts its work"));
}

#[test]
fn a_file_made_while_testing_is_the_tests_own_unless_the_work_names_it() {
    use std::collections::BTreeMap;
    let snap = |v: &[(&str, &str)]| diff::Snapshot { files: v.iter().map(|(p, t)| (p.to_string(), diff::Seen::Text(t.to_string()))).collect::<BTreeMap<_, _>>() };
    let before = ["main.c", "app.py", "Makefile"].iter().map(|s| s.to_string()).collect();
    let made = |v: &[(&str, &str)]| {
        let mut all = vec![("main.c", "#include \"font.h\"\nint xs = 1; /* sender */"), ("app.py", "from calc import f\nimport os"), ("Makefile", "app: main.c\n\tcc main.c")];
        all.extend_from_slice(v);
        diff::made_for_test(&before, &snap(&all))
    };
    // a tool that sends clicks and a test: nothing of the work speaks of them (a word that is the same is no name)
    assert_eq!(made(&[("xs.c", "int main(){}"), ("sender.c", "x"), ("test.js", "require('./app')")]), ["sender.c", "test.js", "xs.c"]);
    // modules the test found missing: named with the end of their name or brought in without it, and what those bring in
    assert!(made(&[("font.h", "int f();"), ("font.c", "#include \"font.h\""), ("calc.py", "import tokens"), ("tokens.py", "")]).is_empty());
    // what only a test's own file names is the test's own
    assert_eq!(made(&[("try.c", "#include \"probe.h\""), ("probe.h", "")]), ["probe.h", "try.c"]);
    // these languages name no file; notes are no code
    assert_eq!(made(&[("b.go", "package main"), ("b_test.go", "package main"), ("notes.md", "x")]), ["b_test.go"]);
}
