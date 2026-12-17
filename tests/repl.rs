use hurairah::repl::{command, menu, pick_resume, research_arg, Command, Edit, Editor, Item, ResearchArg};
use std::path::PathBuf;
use hurairah::term::Key;

fn levels() -> Vec<String> {
    ["none", "low", "medium", "high"].iter().map(|s| s.to_string()).collect()
}

fn texts(v: &[Item]) -> Vec<&str> {
    v.iter().map(|i| i.text.as_str()).collect()
}

#[test]
fn menu_lists_commands() {
    assert_eq!(texts(&menu("/", &levels(), None)), vec!["/think", "/research", "/new", "/exit"]);
    assert_eq!(texts(&menu("/", &[], None)), vec!["/research", "/new", "/exit"]); // no levels: no /think
    assert_eq!(texts(&menu("/e", &levels(), None)), vec!["/exit"]);
    assert!(menu("hello /", &levels(), None).is_empty());
    assert!(menu("/new x", &levels(), None).is_empty());
    assert!(menu("/zzz", &levels(), None).is_empty());
}

#[test]
fn menu_lists_levels() {
    let m = menu("/think ", &levels(), Some("high"));
    assert_eq!(texts(&m), vec!["/think none", "/think low", "/think medium", "/think high"]);
    assert_eq!(m[3].desc, "current");
    assert_eq!(texts(&menu("/think m", &levels(), None)), vec!["/think medium"]);
    assert!(menu("/think ", &[], None).is_empty());
}

#[test]
fn commands() {
    assert_eq!(command("/think high"), Some(Command::Think(Some("high".into()))));
    assert_eq!(command(" /think "), Some(Command::Think(None)));
    assert_eq!(command("/new"), Some(Command::New));
    assert_eq!(command("/quit"), Some(Command::Exit));
    assert_eq!(command("/x"), Some(Command::Unknown("/x".into())));
    assert_eq!(command("hi /new"), None);
}

fn typed(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.key(Key::Char(c), &[]);
    }
}

#[test]
fn editor_basics() {
    let mut ed = Editor::default();
    typed(&mut ed, "مرحبا يا");
    ed.key(Key::Backspace, &[]);
    assert_eq!(ed.buf, "مرحبا ي");
    ed.key(Key::CtrlW, &[]);
    assert_eq!(ed.buf, "مرحبا ");
    assert_eq!(ed.key(Key::Cr, &[]), Edit::Submit("مرحبا ".into()));
    assert_eq!(ed.buf, "");
    assert_eq!(ed.key(Key::Cr, &[]), Edit::Changed); // empty line: nothing sent
    assert_eq!(ed.key(Key::CtrlC, &[]), Edit::Interrupt);
    typed(&mut ed, "x");
    assert_eq!(ed.key(Key::CtrlD, &[]), Edit::Nothing); // only quits on an empty line
    assert_eq!(ed.key(Key::CtrlC, &[]), Edit::Changed);
    assert_eq!(ed.key(Key::CtrlD, &[]), Edit::Exit);
}

#[test]
fn editor_paste_keeps_newlines() {
    let mut ed = Editor::default();
    ed.key(Key::PasteStart, &[]);
    typed(&mut ed, "a");
    ed.key(Key::Cr, &[]);
    ed.key(Key::Lf, &[]); // \r\n is one newline
    typed(&mut ed, "b");
    ed.key(Key::Lf, &[]);
    ed.key(Key::Lf, &[]);
    ed.key(Key::PasteEnd, &[]);
    assert_eq!(ed.buf, "a\nb\n\n");
    assert_eq!(ed.key(Key::Cr, &[]), Edit::Submit("a\nb\n\n".into()));
}

#[test]
fn editor_menu_pick() {
    let lv = levels();
    let mut ed = Editor::default();
    typed(&mut ed, "/");
    let m = menu(&ed.buf, &lv, None);
    assert_eq!(ed.key(Key::Down, &m), Edit::Changed);
    assert_eq!(ed.sel, 1);
    assert_eq!(ed.key(Key::Up, &m), Edit::Changed);
    assert_eq!(ed.key(Key::Up, &m), Edit::Changed); // wraps to the last
    assert_eq!(ed.sel, 3);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Submit("/exit".into()));

    // /think needs a level: Enter fills the line, then the levels show
    typed(&mut ed, "/th");
    let m = menu(&ed.buf, &lv, None);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Changed);
    assert_eq!(ed.buf, "/think ");
    typed(&mut ed, "h");
    let m = menu(&ed.buf, &lv, None);
    assert_eq!(ed.key(Key::Tab, &m), Edit::Changed);
    assert_eq!(ed.buf, "/think high");
    let m = menu(&ed.buf, &lv, None);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Submit("/think high".into()));
}

#[test]
fn research_command() {
    let ask = |q: &str| Some(Command::Research(ResearchArg::Ask(q.into())));
    assert_eq!(command("/research  how does  the borrow checker work? "), ask("how does  the borrow checker work?"));
    assert_eq!(command("/research كيف يعمل المترجم"), ask("كيف يعمل المترجم"));
    assert_eq!(command("/research"), Some(Command::Research(ResearchArg::Help)));
    assert_eq!(command("/research list"), Some(Command::Research(ResearchArg::List)));
    assert_eq!(command("/research resume"), Some(Command::Research(ResearchArg::Resume(None))));
    assert_eq!(command("/research resume 2"), Some(Command::Research(ResearchArg::Resume(Some(2)))));
    // anything longer is a question, even when it starts with a command word
    assert_eq!(command("/research list of rust web frameworks"), ask("list of rust web frameworks"));
    assert_eq!(command("/research resume writing tips"), ask("resume writing tips"));
    assert_eq!(research_arg("resume 0"), ResearchArg::Ask("resume 0".into()));
    assert_eq!(texts(&menu("/re", &[], None)), vec!["/research"]);
    assert!(!menu("/re", &[], None)[0].submit); // taking it leaves room for the question
}

#[test]
fn research_resume_pick() {
    let e = |s: &str| (PathBuf::from("x"), "q".to_string(), s.to_string());
    let list = vec![e("found"), e("stopped"), e("ended")];
    assert_eq!(pick_resume(&list, None), Ok(1)); // newest that did not find its answer
    assert_eq!(pick_resume(&list, Some(1)), Ok(0)); // a found one can still be continued by number
    assert_eq!(pick_resume(&list, Some(3)), Ok(2));
    assert!(pick_resume(&list, Some(4)).is_err());
    assert!(pick_resume(&[e("found")], None).is_err());
    assert!(pick_resume(&[], None).is_err());
}
