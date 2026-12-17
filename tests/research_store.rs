use hurairah::json::Json;
use hurairah::research::store::{self, Store};
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-test-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn slug_keeps_words_of_any_script() {
    assert_eq!(store::slug("How does Rust's TLS work?"), "how-does-rust-s-tls-work");
    assert_eq!(store::slug("كيف يشتغل الكاش"), "كيف-يشتغل-الكاش");
    assert_eq!(store::slug("???"), "research");
    assert!(store::slug(&"word ".repeat(40)).chars().count() <= 40);
}

#[test]
fn stamp_is_utc_civil_time() {
    assert_eq!(store::stamp(0), "19700101-0000");
    assert_eq!(store::stamp(1_797_500_000), "20261217-0933"); // 2026-12-17 09:33:20 UTC
    assert_eq!(store::stamp(951_782_400), "20000229-0000"); // leap day
}

#[test]
fn folder_files_and_jsonl() {
    let root = tmp("store");
    let s = Store::create(&root, "what is a frontier").unwrap();
    assert!(s.dir.join("sources").is_dir());
    s.write("task.json", "{}").unwrap();
    assert_eq!(s.read("task.json").unwrap(), "{}");
    // a second research with the same question in the same minute gets its own folder
    let s2 = Store::create(&root, "what is a frontier").unwrap();
    assert_ne!(s.dir, s2.dir);

    s.append_json("notes.jsonl", &Json::obj(vec![("n", Json::Num(1.0))])).unwrap();
    s.append("notes.jsonl", "{\"n\": 2, \"cut").unwrap(); // a line cut by a crash
    let v = s.read_jsonl("notes.jsonl");
    assert_eq!(v.len(), 1);
    s.write_jsonl("frontier.jsonl", &[Json::Num(1.0), Json::Num(2.0)]).unwrap();
    assert_eq!(s.read_jsonl("frontier.jsonl").len(), 2);
    assert_eq!(s.source_dir(7), s.dir.join("sources").join("007"));
    assert!(s.size() > 0);

    // only folders with a task.json are listed
    assert_eq!(store::list(&root), vec![s.dir.clone()]);
    assert!(Store::open(&s2.dir).is_err());
    assert!(Store::open(&s.dir).is_ok());
    let _ = std::fs::remove_dir_all(root);
}
