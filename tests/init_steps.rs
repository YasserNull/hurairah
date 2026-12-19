use hurairah::init::scan::{self, scan};
use hurairah::init::steps::{self, batches, pick_full, Event, Init, Knowledge};
use hurairah::json::{self, Json};
use hurairah::research::steps::{Brain, Reply, CANCELLED};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

// answers by step name; records what was asked
struct Fake {
    asked: Vec<(String, String)>,
    stop_after: Option<(usize, Arc<AtomicBool>)>,
}

impl Brain for Fake {
    fn ask(&mut self, name: &str, system: &str, user: &str, _schema: &Json, _c: &Arc<AtomicBool>) -> Result<Reply, String> {
        assert!(system.starts_with("You are learning a software project"));
        self.asked.push((name.to_string(), user.to_string()));
        if let Some((n, c)) = &self.stop_after {
            if self.asked.len() >= *n {
                c.store(true, Ordering::SeqCst);
            }
        }
        let r = match name {
            "init outlines" => r#"{"parts":[{"path":"src/main.rs","role":"entry point"},{"path":"nope.rs","role":"x"}],"facts":["main calls run()","Main calls run()"],"read":["src/main.rs","not/listed.rs"],"unknowns":["why no tests?"]}"#,
            "init read" => r#"{"summary":"the file","facts":["uses no crates"],"commands":[{"cmd":"cargo test","kind":"test","why":"tests"},{"cmd":"rm -rf /\nx","kind":"run"}],"unknowns":[]}"#,
            "init draft" => r##"{"agents_md":"# X\n\nBuild: `cargo build`","notes":"main.rs starts it","questions":["a?","b?","c?","d?","e?","f?"],"commands":[{"cmd":"cargo build","kind":"build","why":"build"}]}"##,
            _ => panic!("unknown step {}", name),
        };
        Ok(Reply { value: json::parse(r).unwrap(), prompt_tokens: Some(10), cached: None, bytes: user.len() })
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-isteps-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("src")).unwrap();
    fs::create_dir_all(d.join(".hurairah")).unwrap();
    fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    fs::write(d.join("README.md"), "# X\n").unwrap();
    fs::write(d.join("src/main.rs"), "fn main() {\n    run();\n}\nfn run() {}\n").unwrap();
    d
}

fn run(d: &PathBuf, brain: &mut Fake, k: Knowledge, cancel: Arc<AtomicBool>) -> (Knowledge, Result<steps::Draft, String>, Vec<String>) {
    let s = scan(d, &[]);
    let mut said = vec![];
    let mut on = |e: Event| match e {
        Event::Say(t) => said.push(t),
    };
    let mut init = Init { root: d, name: "x".into(), brain, on: &mut on, cancel, knowledge_file: Some(d.join(".hurairah/knowledge.json")), old_agents: None };
    let (k, r) = init.run(&s, k);
    (k, r, said)
}

#[test]
fn a_whole_init_on_a_fake_model() {
    let d = tmp("whole");
    let mut b = Fake { asked: vec![], stop_after: None };
    let (k, r, said) = run(&d, &mut b, Knowledge::default(), Arc::new(AtomicBool::new(false)));
    let draft = r.unwrap();
    let names: Vec<&str> = b.asked.iter().map(|(n, _)| n.as_str()).collect();
    // one batch, README + Cargo.toml + src/main.rs read whole, then the draft
    assert_eq!(names, vec!["init outlines", "init read", "init read", "init read", "init draft"]);
    assert_eq!(said[0], "reading outlines 1/1");
    assert!(said.iter().any(|s| s == "reading README.md (1/3)"));
    // the shared head comes first in every step
    for (_, u) in &b.asked {
        assert!(u.starts_with("PROJECT: x\nFiles: 3\n"));
    }
    assert_eq!(k.facts, vec!["main calls run()", "uses no crates"]); // the same fact twice is kept once
    assert_eq!(k.commands.len(), 1); // the command with a newline is dropped
    assert_eq!(k.read.len(), 3);
    assert_eq!(draft.questions.len(), 5);
    assert_eq!(draft.notes, "main.rs starts it");
    assert!(b.asked[4].1.contains("why no tests?"));
    // kept on disk
    assert_eq!(Knowledge::load(&d.join(".hurairah/knowledge.json")), k);
}

#[test]
fn ctrl_c_keeps_what_was_learned_and_the_next_run_goes_on() {
    let d = tmp("stop");
    let cancel = Arc::new(AtomicBool::new(false));
    let mut b = Fake { asked: vec![], stop_after: Some((2, cancel.clone())) };
    let (k, r, _) = run(&d, &mut b, Knowledge::default(), cancel);
    assert_eq!(r.unwrap_err(), CANCELLED);
    assert_eq!(k.read.len(), 1);
    let saved = Knowledge::load(&d.join(".hurairah/knowledge.json"));
    assert_eq!(saved, k);
    // again: the batch and the file already read are skipped
    let mut b2 = Fake { asked: vec![], stop_after: None };
    let (_, r, _) = run(&d, &mut b2, saved, Arc::new(AtomicBool::new(false)));
    assert!(r.is_ok());
    let names: Vec<&str> = b2.asked.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec!["init read", "init read", "init draft"]);
}

#[test]
fn a_changed_file_is_read_again() {
    let d = tmp("changed");
    let mut b = Fake { asked: vec![], stop_after: None };
    let (k, _, _) = run(&d, &mut b, Knowledge::default(), Arc::new(AtomicBool::new(false)));
    fs::write(d.join("src/main.rs"), "fn main() {}\n").unwrap();
    let s = scan(&d, &[]);
    let groups = batches(&s.files, &{
        let mut k2 = k.clone();
        k2.forget_changed(&s.files);
        k2
    });
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].len(), 1);
    assert_eq!(groups[0][0].path, "src/main.rs");
}

#[test]
fn whole_files_readme_and_build_files_first() {
    let mk = |p: &str| scan::FileInfo { path: p.into(), lang: String::new(), lines: 1, bytes: 1, hash: "h".into(), outline: vec![], imports: None };
    let files = vec![mk("Cargo.toml"), mk("README.md"), mk("src/a.rs"), mk("src/b.rs"), mk("sub/Cargo.toml")];
    let wanted: Vec<String> = vec!["src/a.rs".into(), "src/b.rs".into(), "src/b.rs".into(), "nope".into()];
    let p = pick_full(&files, &wanted, &Knowledge::default());
    let paths: Vec<&str> = p.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["README.md", "Cargo.toml", "src/b.rs", "src/a.rs"]);
    let many: Vec<scan::FileInfo> = (0..50).map(|i| mk(&format!("f{}.rs", i))).collect();
    let w: Vec<String> = many.iter().map(|f| f.path.clone()).collect();
    assert_eq!(pick_full(&many, &w, &Knowledge::default()).len(), steps::MAX_FULL);
}

#[test]
fn batches_stay_under_the_size() {
    let mk = |i: usize| scan::FileInfo { path: format!("f{}.rs", i), lang: "rust".into(), lines: 1, bytes: 1, hash: "h".into(), outline: vec!["1: fn x()".repeat(30); 10], imports: None };
    let files: Vec<scan::FileInfo> = (0..40).map(mk).collect();
    let g = batches(&files, &Knowledge::default());
    assert!(g.len() > 1);
    assert_eq!(g.iter().map(|x| x.len()).sum::<usize>(), 40);
}
