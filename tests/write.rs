// /edit-only: the write tool writes only new or empty files (append adds to one this request started), and a
// command that would write a whole code file over one that exists is found before it runs.
use hurairah::json;
use hurairah::repl::{command, Command};
use hurairah::settings::Switches;
use hurairah::tools::write;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-write-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn write_takes_new_and_empty_files_only() {
    let d = tmp("tool");
    let mut made = HashSet::new();
    let args = |s: &str| json::parse(s).unwrap();
    // a new file, in a new folder
    let w = write::run(&d, &args(r#"{"path": "src/a.rs", "content": "fn a() {}\n"}"#), &made, true).unwrap();
    assert!(w.started && w.lines == 1 && w.text == "wrote 1 lines to src/a.rs", "{}", w.text);
    made.insert(w.path.clone());
    // the next part of the file this request started
    let w = write::run(&d, &args(r#"{"path": "src/a.rs", "content": "fn b() {}\n", "append": true}"#), &made, true).unwrap();
    assert!(!w.started && w.text.contains("added 1 lines to src/a.rs (it has 2 lines now)"), "{}", w.text);
    assert_eq!(fs::read_to_string(d.join("src/a.rs")).unwrap(), "fn a() {}\nfn b() {}\n");
    // written again whole: refused, even this request's own file, and nothing changes
    let e = write::run(&d, &args(r#"{"path": "src/a.rs", "content": "x\n"}"#), &made, true).unwrap_err();
    assert!(e.contains("src/a.rs exists and has 2 lines") && e.contains("edit tool"), "{}", e);
    assert_eq!(fs::read_to_string(d.join("src/a.rs")).unwrap(), "fn a() {}\nfn b() {}\n");
    // a file that was there before: append is refused too
    fs::write(d.join("old.rs"), "fn old() {}\n").unwrap();
    assert!(write::run(&d, &args(r#"{"path": "old.rs", "content": "x\n", "append": true}"#), &made, true).is_err());
    // a short file that a program many times its size takes the place of: written, and its next part can be added
    let long = |k: usize| args(&format!(r#"{{"path": "old.rs", "content": "{}"}}"#, "x();\\n".repeat(k)));
    assert!(write::run(&d, &long(40), &made, true).is_err());
    let w = write::run(&d, &long(41), &made, true).unwrap();
    assert!(w.started && w.text == "wrote 41 lines to old.rs (in the place of the 1 lines it had)", "{}", w.text);
    // a file that is no longer short is not
    assert!(write::run(&d, &long(200), &made, true).is_err());
    fs::write(d.join("old.rs"), "fn old() {}\n").unwrap();
    // an empty file (or only spaces) is written
    fs::write(d.join("empty.rs"), "\n  \n").unwrap();
    assert!(write::run(&d, &args(r#"{"path": "empty.rs", "content": "fn e() {}\n"}"#), &made, true).unwrap().started);
    // with /edit-only off, anything goes
    assert!(write::run(&d, &args(r#"{"path": "old.rs", "content": "fn new() {}\n"}"#), &made, false).is_ok());
    assert_eq!(fs::read_to_string(d.join("old.rs")).unwrap(), "fn new() {}\n");
    // outside the folder
    assert!(write::run(&d, &args(r#"{"path": "../x.rs", "content": "x"}"#), &made, true).unwrap_err().contains("outside"));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_files_a_command_writes_whole() {
    let t = |c: &str| write::targets(c);
    assert_eq!(t("cat > src/a.rs <<'EOF'\nfn a() > b\nx > y.rs\nEOF\necho ok"), ["src/a.rs"]);
    assert_eq!(t("printf 'x' >src/a.rs && cargo build 2>&1 | tail"), ["src/a.rs"]);
    assert_eq!(t("cmd >| a.rs; other &> b.rs"), ["a.rs", "b.rs"]);
    // appends, output pointed at another output, and here-strings write nothing whole
    assert!(t("cat >> a.rs <<EOF\nx\nEOF").is_empty());
    assert!(t("cargo test 2>&1 | head -50").is_empty());
    assert!(t("grep x <<< \"a > b\"").is_empty());
    assert!(t("echo 'a > b' # x > c").is_empty());
    assert_eq!(t("echo x | tee a.rs b.rs"), ["a.rs", "b.rs"]);
    assert!(t("echo x | tee -a a.rs").is_empty());
    assert_eq!(t("dd if=/dev/zero of=a.bin"), ["a.bin"]);
    assert_eq!(t("cp -f new.rs src/a.rs").len(), 1);
}

#[test]
fn only_code_files_that_exist_with_text_are_kept_from_commands() {
    let d = tmp("cmd");
    fs::create_dir_all(d.join("src")).unwrap();
    fs::write(d.join("src/a.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    fs::write(d.join("build.log"), "old log\n").unwrap();
    fs::write(d.join("Notes.md"), "notes\n").unwrap();
    fs::write(d.join("empty.rs"), "").unwrap();
    let o = |c: &str| write::overwrites(c, &d);
    assert_eq!(o("cat > src/a.rs <<EOF\nfn a() {}\nEOF"), Some(write::Overwrite { file: "src/a.rs".into(), lines: 2, in_place: false }));
    assert_eq!(o("cp /tmp/x.rs src/"), None, "a file of another name in the folder");
    fs::write(d.join("x.rs"), "fn x() {}\n").unwrap();
    assert_eq!(o("cp x.rs src/a.rs").map(|x| x.file), Some("src/a.rs".to_string()));
    assert_eq!(o("mv x.rs src").map(|x| x.file), None, "src/x.rs is not there");
    // in place: its own refusal, pointing to the edit tool
    let i = o("sed -i 's/a/b/' src/a.rs").unwrap();
    assert!(i.in_place && i.file == "src/a.rs" && i.refusal().contains("in place, outside the edit tool"), "{:?}", i);
    for c in ["sed -i.bak -e 's/a/b/' src/a.rs", "sed -Ei 's/a/b/' src/a.rs", "sed --in-place 's/a/b/' src/a.rs", "perl -pi -e 's/a/b/' src/a.rs"] {
        assert_eq!(o(c).map(|x| x.in_place), Some(true), "{}", c);
    }
    // reading with sed or perl, and in place on a note: they run
    for c in ["sed -n '1,5p' src/a.rs", "sed 's/a/b/' src/a.rs > /tmp/x", "perl -Mstrict -ne 'print' src/a.rs", "perl -e 'print 1' src/a.rs", "sed -i 's/a/b/' Notes.md"] {
        assert_eq!(o(c), None, "{}", c);
    }
    // new files, empty files, logs, notes, /dev/null, outside the folder, shell-made paths: they run
    for c in ["printf 'x' > src/new.rs", "printf 'x' > empty.rs", "cargo build > build.log 2>&1", "echo n > Notes.md", "make 2>/dev/null", "echo > /tmp/x.rs", "echo > $OUT/a.rs", "cat >> src/a.rs <<EOF\nfn c() {}\nEOF"] {
        assert_eq!(o(c), None, "{}", c);
    }
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_switch() {
    assert!(Switches::default().edit_only);
    assert!(!Switches::parse("edit-only off\n").edit_only);
    assert!(Switches::default().text().contains("edit-only on\n"));
    assert!(matches!(command("/edit-only off"), Some(Command::EditOnly(Some(false)))));
    assert!(matches!(command("/edit-only"), Some(Command::EditOnly(None))));
    assert!(matches!(command("/edit-only maybe"), Some(Command::Unknown(_))));
}

#[test]
fn a_quoted_string_over_several_lines_is_one_word() {
    assert_eq!(write::targets("printf 'a\n  b > c\n' > calc.py && echo ok"), ["calc.py"]);
    assert_eq!(write::targets("echo \"x\ny\" >> a.rs\necho z > b.rs"), ["b.rs"]);
    assert_eq!(write::targets("# a > b\necho > c.rs"), ["c.rs"]);
}
