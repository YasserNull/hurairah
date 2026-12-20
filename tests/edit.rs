// The edit tool: a part of a file that exists is changed (old text -> new text, or a range of lines), and the
// model gets back a short diff and the new lines around the change.
use hurairah::json;
use hurairah::tools::edit::{self, Form};
use std::fs;

fn text(old: &str, new: &str) -> Form {
    Form::Text { old: old.into(), new: new.into() }
}

fn lines(start: usize, end: usize, new: &str) -> Form {
    Form::Lines { start, end, new: new.into() }
}

const FILE: &str = "fn a() {\n    one();\n}\n\nfn b() {\n    one();\n    two();\n}\n";

#[test]
fn old_text_must_match_exactly_once() {
    let e = edit::apply(FILE, &text("    two();\n", "    three();\n")).unwrap();
    assert_eq!(e.text, FILE.replace("two", "three"));
    assert_eq!((e.start, e.removed.clone(), e.added.clone()), (7, vec!["    two();".to_string()], vec!["    three();".to_string()]));
    assert_eq!((e.before, e.after, e.changed()), (8, 8, 1));
    // twice: an error with the count and where
    let err = edit::apply(FILE, &text("one();", "x();")).unwrap_err();
    assert!(err.contains("found 2 times") && err.contains("lines 2, 6"), "{}", err);
    // more of the lines around it makes it match once
    let e = edit::apply(FILE, &text("fn b() {\n    one();", "fn b() {\n    zero();")).unwrap();
    assert_eq!(e.start, 6);
    assert!(e.text.contains("fn a() {\n    one();") && e.text.contains("zero()"));
    // not there
    let err = edit::apply(FILE, &text("missing", "x")).unwrap_err();
    assert!(err.contains("found 0 times"), "{}", err);
}

#[test]
fn a_range_of_lines_is_replaced() {
    // lines 6-7 become one line
    let e = edit::apply(FILE, &lines(6, 7, "    both();")).unwrap();
    assert_eq!(e.text, "fn a() {\n    one();\n}\n\nfn b() {\n    both();\n}\n");
    assert_eq!((e.start, e.removed.len(), e.added.len(), e.after), (6, 2, 1, 7));
    // end = start - 1 puts lines in before start
    let e = edit::apply(FILE, &lines(5, 4, "// b")).unwrap();
    assert!(e.text.contains("\n// b\nfn b()"), "{}", e.text);
    assert!(e.removed.is_empty() && e.added == vec!["// b".to_string()]);
    // an empty new takes them out; the last newline is kept
    let e = edit::apply(FILE, &lines(4, 8, "")).unwrap();
    assert_eq!(e.text, "fn a() {\n    one();\n}\n");
    // past the end: an error that gives the file's length
    let err = edit::apply(FILE, &lines(9, 12, "x")).unwrap_err();
    assert!(err.contains("has 8 lines"), "{}", err);
    // a file with Windows line ends keeps them
    let e = edit::apply("a\r\nb\r\n", &lines(2, 2, "c")).unwrap();
    assert_eq!(e.text, "a\r\nc\r\n");
}

#[test]
fn the_report_is_a_short_diff_with_the_new_line_numbers() {
    let e = edit::apply(FILE, &lines(6, 7, "    both();")).unwrap();
    let r = edit::report("src/x.rs", &e);
    assert!(r.starts_with("edited src/x.rs: lines 6-7 replaced by 1 line(s) (the file has 7 lines now)"), "{}", r);
    assert!(r.contains("-6     one();\n-7     two();\n+6     both();"), "{}", r);
    // the lines around it, numbered as they are now
    assert!(r.contains("around the change now:") && r.contains("    5 | fn b() {") && r.contains("    6 |     both();") && r.contains("    7 | }"), "{}", r);
}

#[test]
fn arguments_paths_and_files() {
    let a = json::parse(r#"{"path": "x", "old": "a", "new": "b"}"#).unwrap();
    assert_eq!(edit::form(&a).unwrap(), text("a", "b"));
    let a = json::parse(r#"{"path": "x", "start": 3, "end": "4", "new": "b"}"#).unwrap();
    assert_eq!(edit::form(&a).unwrap(), lines(3, 4, "b"));
    assert!(edit::form(&json::parse(r#"{"path": "x", "new": "b"}"#).unwrap()).is_err());
    assert!(edit::form(&json::parse(r#"{"path": "x", "old": "", "new": "b"}"#).unwrap()).unwrap_err().contains("empty"));

    let dir = std::env::temp_dir().join(format!("hurairah-edit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    // a path may not leave the folder
    assert!(edit::resolve(&dir, "../x").unwrap_err().contains("outside"));
    assert!(edit::resolve(&dir, "/etc/passwd").is_err());
    assert_eq!(edit::resolve(&dir, "src/../src/x.rs").unwrap(), dir.join("src/x.rs"));

    fs::write(dir.join("src/x.rs"), FILE).unwrap();
    let a = json::parse(r#"{"path": "src/x.rs", "old": "    two();\n", "new": "    three();\n"}"#).unwrap();
    let (r, e) = edit::run(&dir, &a).unwrap();
    assert!(r.starts_with("edited src/x.rs: lines 7-7"), "{}", r);
    assert_eq!(e.changed(), 1);
    assert_eq!(fs::read_to_string(dir.join("src/x.rs")).unwrap(), FILE.replace("two", "three"));
    // a file that is not there is not made by edit
    let a = json::parse(r#"{"path": "src/new.rs", "start": 1, "end": 0, "new": "x"}"#).unwrap();
    assert!(edit::run(&dir, &a).unwrap_err().contains("does not exist"));
    // an error writes nothing
    let a = json::parse(r#"{"path": "src/x.rs", "old": "nothing like this", "new": "y"}"#).unwrap();
    assert!(edit::run(&dir, &a).is_err());
    assert_eq!(fs::read_to_string(dir.join("src/x.rs")).unwrap(), FILE.replace("two", "three"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn edits_that_change_most_of_a_file_are_a_rewrite() {
    // more than half of the file and more than 40 lines
    assert!(edit::too_big(100, 0, 51));
    assert!(!edit::too_big(100, 0, 50));
    assert!(!edit::too_big(100, 0, 10));
    // added up over a step's edits
    assert!(edit::too_big(100, 40, 11));
    assert!(!edit::too_big(100, 30, 10));
    // a small file may be changed whole
    assert!(!edit::too_big(40, 0, 40));
    // 41 changed lines of 60
    assert!(edit::too_big(60, 0, 41));
    assert!(!edit::too_big(60, 0, 31), "31 lines is not over 40");
    let n = edit::too_big_note("src/a.rs", 100, 40, 11);
    assert!(n.contains("replace or remove 11 of the 100 lines of src/a.rs") && n.contains("with the 40 lines this step's edits replaced before, 51") && n.contains("smaller edits"), "{}", n);
}
