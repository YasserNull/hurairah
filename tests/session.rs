use hurairah::json::Json;
use hurairah::session::{self, Session};
use std::fs;

fn m(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

#[test]
fn chats_are_saved_listed_and_loaded() {
    let root = std::env::temp_dir().join(format!("hurairah-sessions-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    assert!(session::list(&root).is_empty()); // no folder yet: no chats
    let msgs = vec![m("system", "be brief"), m("user", "How do\n lifetimes   work?"), m("assistant", "They name how long a borrow lasts.")];
    assert!(session::worth_keeping(&msgs) && !session::worth_keeping(&msgs[..1]));
    assert_eq!(session::title_of(&msgs), "How do lifetimes work?");
    let a = Session { file: session::new_file(&root), title: session::title_of(&msgs), model: "spark".into(), created: 100, updated: 200, messages: msgs.clone() };
    a.save().unwrap();
    // a second chat in the same minute gets its own file
    let b = Session { file: session::new_file(&root), title: "later".into(), model: "spark".into(), created: 300, updated: 400, messages: vec![m("user", "later")] };
    assert_ne!(a.file, b.file);
    b.save().unwrap();
    let list = session::list(&root);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].title, "later"); // the last one used first
    assert_eq!(list[1], a);
    assert_eq!(Session::load(&a.file).unwrap().messages, msgs);
    // saving again replaces the file, no temporary file is left
    let mut a2 = a.clone();
    a2.updated = 500;
    a2.save().unwrap();
    assert_eq!(session::list(&root)[0].file, a.file);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn long_titles_and_times() {
    let long = "word ".repeat(30);
    let t = session::title_of(&[m("user", &long)]);
    assert_eq!(t.chars().count(), 70);
    assert!(t.ends_with('…'));
    assert_eq!(session::ago(1000, 1030), "just now");
    assert_eq!(session::ago(1000, 1000 + 300), "5m ago");
    assert_eq!(session::ago(0, 3 * 3600 + 5), "3h ago");
    assert_eq!(session::ago(0, 2 * 86400), "2d ago");
}

#[test]
fn the_prompt_history_is_kept_and_capped() {
    let d = std::env::temp_dir().join(format!("hurairah-hist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let f = d.join("history");
    assert!(hurairah::session::history_in(&f).is_empty());
    hurairah::session::add_history_in(&f, "one");
    hurairah::session::add_history_in(&f, "two\nlines");
    hurairah::session::add_history_in(&f, "two\nlines");
    hurairah::session::add_history_in(&f, "   ");
    assert_eq!(hurairah::session::history_in(&f), vec!["one", "two\nlines"]);
    let max = hurairah::session::MAX_HISTORY;
    for i in 0..2 * max {
        hurairah::session::add_history_in(&f, &format!("l{}", i));
    }
    let h = hurairah::session::history_in(&f);
    assert_eq!(h.len(), max);
    assert_eq!(h.last().unwrap(), &format!("l{}", 2 * max - 1));
    assert!(std::fs::read_to_string(&f).unwrap().lines().count() < 2 * max);
    let _ = std::fs::remove_dir_all(&d);
}
