// Learn mode for topics (src/research/topic.rs) with a fake model and a fake outside world: rounds,
// claim marks, test programs under the /command rules, compare.md, the quiz, the files, and topics.
use hurairah::init::probe::{Asked, Probe, Tried, Verdict};
use hurairah::json::{self, Json};
use hurairah::learn::check::Layer;
use hurairah::learn::flow::{Draft, Outcome};
use hurairah::research::steps::{Brain, Reply};
use hurairah::research::topic::{self, Claim, Found, Io, Learner, Src, Status, Test, Topic};
use hurairah::settings::CommandMode;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-topic-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn src(url: &str, q: &str) -> Src {
    Src { url: url.into(), quote: q.into(), place: String::new() }
}

fn claim(text: &str, srcs: Vec<Src>) -> Claim {
    Claim { id: String::new(), sub: "basics".into(), text: text.into(), sources: srcs, contradicted: false, code: false, test: None, round: 1 }
}

#[test]
fn claims_are_marked_by_their_sources_and_tests() {
    let a = claim("x", vec![src("https://docs.rs/a", "q1"), src("https://www.github.com/b/c", "q2")]);
    assert_eq!(a.status(), Status::Verified);
    let b = claim("x", vec![src("https://docs.rs/a", "q1"), src("https://docs.rs/b", "q2")]);
    assert_eq!(b.status(), Status::Sourced);
    let c = claim("x", vec![src("https://docs.rs/a", "q1")]);
    assert_eq!(c.status(), Status::Single);
    let mut d = c.clone();
    d.test = Some(Test { dir: "code/01".into(), pass: true });
    assert_eq!(d.status(), Status::Verified);
    d.test = Some(Test { dir: "code/01".into(), pass: false });
    assert_eq!(d.status(), Status::Contradicted);
    let mut e = a.clone();
    e.contradicted = true;
    assert_eq!(e.status(), Status::Contradicted);
    assert_eq!(topic::host("https://www.Example.com:443/x?y"), "example.com:443");
    // a claim with the same words adds its sources, it is not new
    let mut all = vec![];
    assert_eq!(topic::add_claims(&mut all, vec![c.clone(), claim("Y z", vec![src("https://a.org", "q")])]), 2);
    assert_eq!(topic::add_claims(&mut all, vec![claim("x.", vec![src("https://b.org/", "q9")])]), 0);
    assert_eq!(all[0].id, "C1");
    assert_eq!(all[0].sources.len(), 2);
    assert_eq!(all[0].status(), Status::Verified);
    assert_eq!(all[1].id, "C2");
    let back = Claim::from_json(&json::parse(&all[0].to_json().dump()).unwrap()).unwrap();
    assert_eq!(back, all[0]);
}

#[test]
fn the_guide_and_its_summary_keep_verified_lines() {
    let t = Topic { id: "T1".into(), name: "tokio".into(), slug: "tokio".into(), created: 0, keywords: vec![], rounds: 2 };
    let mut v = claim("spawn runs a task", vec![src("https://docs.rs/tokio", "a"), src("https://tokio.rs/x", "b")]);
    v.id = "C1".into();
    let mut s = claim("select! waits on many", vec![src("https://docs.rs/tokio", "a"), src("https://docs.rs/tokio/2", "b")]);
    s.id = "C2".into();
    let mut one = claim("one source only", vec![src("https://blog.x", "c")]);
    one.id = "C3".into();
    one.sub = "other".into();
    let claims = vec![v, s, one];
    let g = topic::guide_md(&t, &claims);
    assert!(g.contains("## basics\n- [verified] spawn runs a task\n- [sourced] select! waits on many"), "{}", g);
    assert!(!g.contains("one source only"));
    assert!(!g.contains("## other"));
    let k = topic::knowledge_md(&t, &claims);
    assert!(k.contains("3 claims: 1 verified, 1 sourced, 1 single, 0 contradicted"), "{}", k);
    assert!(k.contains("- C3 [single] one source only\n  > c\n  — https://blog.x"), "{}", k);
    assert_eq!(topic::summary(&g, 1500), "basics:\n- spawn runs a task\n");
    // at most the limit
    let mut long = String::from("## a\n");
    for i in 0..100 {
        long.push_str(&format!("- [verified] fact number {} is here and long enough\n", i));
    }
    let sm = topic::summary(&long, topic::SUMMARY_CHARS);
    assert!(sm.chars().count() <= topic::SUMMARY_CHARS && sm.lines().count() > 10);
}

#[test]
fn programs_stay_in_their_folder() {
    assert!(topic::safe_path("main.rs") && topic::safe_path("src/lib.rs"));
    for bad in ["/etc/x", "../x", "a/../b", "~/x", "", "a//b", "./x"] {
        assert!(!topic::safe_path(bad), "{}", bad);
    }
    assert!(topic::safe_command("rustc main.rs -o t && ./t").is_ok());
    assert!(topic::safe_command("python3 test.py").is_ok());
    for bad in ["cat /etc/passwd", "cd .. && ls", "rm -rf x", "curl http://x", "sudo make", "echo $HOME", "a\nb", "ls ~", "python3 x.py > /tmp/y"] {
        assert!(topic::safe_command(bad).is_err(), "{}", bad);
    }
    assert_eq!(topic::repo_of("https://github.com/tokio-rs/tokio/blob/master/README.md"), Some("https://github.com/tokio-rs/tokio".into()));
    assert_eq!(topic::repo_of("https://gitlab.com/a/b.git"), Some("https://gitlab.com/a/b".into()));
    assert_eq!(topic::repo_of("https://github.com/tokio-rs"), None);
    assert_eq!(topic::repo_of("https://docs.rs/tokio"), None);
}

#[test]
fn topics_have_ids_folders_and_keywords() {
    let d = tmp("store");
    let t1 = topic::new_topic(&[], "Tokio  async runtime");
    assert_eq!(t1.id, "T1");
    assert_eq!(t1.slug, "tokio-async-runtime");
    assert_eq!(t1.keywords, vec!["tokio", "async", "runtime"]);
    let t2 = topic::new_topic(&[t1.clone()], "tokio async runtime!");
    assert_eq!((t2.id.as_str(), t2.slug.as_str()), ("T2", "tokio-async-runtime-2"));
    topic::save(&d, &[t1.clone()]).unwrap();
    let back = topic::load(&d);
    assert_eq!(back, vec![t1.clone()]);
    assert!(topic::find_named(&back, "TOKIO async-runtime").is_some());
    assert!(topic::find_named(&back, "tokio").is_none());
    assert_eq!(topic::find(&back, "t1").map(|t| t.id.as_str()), Some("T1"));
    assert!(topic::is_topic_id("T12") && !topic::is_topic_id("L1") && !topic::is_topic_id("T"));
    let (t, words) = topic::pick(&back, "how do I spawn in Tokio?").unwrap();
    assert_eq!((t.id.as_str(), words), ("T1", vec!["tokio".to_string()]));
    assert!(topic::pick(&back, "tokios are not here").is_none());
    assert_eq!(topic::dir(Some(Path::new("/p"))), Path::new("/p/.hurairah/learn"));
}

// ---- the run ----

struct FakeBrain {
    steps: Vec<(String, String, String)>, // name, system, user
    plans: usize,
    dry_after: usize, // plan rounds that find new things; then the same claims again
    fix_ok: bool,
}

fn reply(v: &str) -> Result<Reply, String> {
    Ok(Reply { value: json::parse(v).unwrap(), prompt_tokens: None, cached: None, bytes: 0 })
}

impl Brain for FakeBrain {
    fn ask(&mut self, name: &str, system: &str, user: &str, _s: &Json, _c: &Arc<AtomicBool>) -> Result<Reply, String> {
        self.steps.push((name.into(), system.into(), user.into()));
        match name {
            "topic plan" => {
                self.plans += 1;
                if self.plans > 8 {
                    return reply(r#"{"subtopics":[]}"#);
                }
                reply(r#"{"subtopics":[{"name":"well known","known":9,"question":"q9"},{"name":"spawning","known":1,"question":"how does spawn work"},{"name":"timers","known":3,"question":"how do timers work"},{"name":"io","known":2,"question":"how does io work"}],"keywords":["tokio","Spawn"]}"#)
            }
            "topic claims" => {
                let r = self.plans;
                let fresh = if r <= self.dry_after { format!(r#",{{"text":"new fact {} in {}","notes":[2]}}"#, r, user.lines().find(|l| l.starts_with("SUBTOPIC")).unwrap_or("")) } else { String::new() };
                reply(&format!(r#"{{"claims":[{{"text":"spawn returns a JoinHandle","notes":[1,2],"code":true}},{{"text":"no notes","notes":[]}},{{"text":"bad note","notes":[99]}}{}]}}"#, fresh))
            }
            "topic code" => reply(r#"{"programs":[{"claims":["C1"],"files":[{"path":"t.sh","content":"exit 1"}],"run":"sh t.sh","expect":"ok"},{"claims":["C1"],"files":[{"path":"/etc/x","content":""}],"run":"sh x"}]}"#),
            "topic fix" => {
                if self.fix_ok {
                    reply(r#"{"files":[{"path":"t.sh","content":"exit 0"}],"run":"sh t.sh"}"#)
                } else {
                    reply(r#"{"files":[{"path":"t.sh","content":"exit 1"}],"run":"sh t.sh"}"#)
                }
            }
            "topic compare" => reply(r#"{"markdown":"| repo | note |\n|---|---|\n| a | b |"}"#),
            "topic quiz" => reply(r#"{"probes":[{"q":"What does spawn return?","fact":"spawn returns a JoinHandle"},{"q":"q2?","fact":"f2"}]}"#),
            _ => panic!("unknown step {}", name),
        }
    }
}

struct FakeIo {
    said: Vec<String>,
    researched: Vec<(String, PathBuf)>,
    approvals: Vec<String>,
    approve: bool,
    ran: Vec<(String, PathBuf)>,
    keep_going: Vec<bool>,
    asked_keep: usize,
    quizzed: Vec<Vec<Probe>>,
    cancel: Option<(String, Arc<AtomicBool>)>, // set the flag when a line containing this is said
}

impl FakeIo {
    fn new() -> FakeIo {
        FakeIo { said: vec![], researched: vec![], approvals: vec![], approve: true, ran: vec![], keep_going: vec![], asked_keep: 0, quizzed: vec![], cancel: None }
    }
}

fn draft() -> Draft {
    Draft {
        note: "spawn gives a JoinHandle".into(),
        keywords: vec!["tokio".into(), "spawn".into()],
        quote: None,
        target: 0,
        place: None,
        exact: false,
        candidate: None,
        note_tokens: None,
        record: Outcome::Skipped("no records".into()),
        text: Outcome::Done(Layer { pass: true, fired: true, reason: "ok".into(), answer: "JoinHandle".into() }),
        regress: Outcome::Skipped("".into()),
        both: false,
        jasosa: None,
        project: None,
        scope_project: false,
    }
}

impl Io for FakeIo {
    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
        if let Some((w, c)) = &self.cancel {
            if line.contains(w.as_str()) {
                c.store(true, Ordering::Relaxed);
            }
        }
    }
    fn research(&mut self, q: &str, into: &Path) -> Result<Vec<Found>, String> {
        self.researched.push((q.into(), into.into()));
        let f = |url: &str, quote: &str| Found { url: url.into(), quote: quote.into(), note: "n".into(), place: String::new() };
        Ok(vec![f("https://docs.rs/tokio/spawn", "spawn returns JoinHandle"), f("https://github.com/tokio-rs/tokio/blob/x.rs", "JoinHandle<T>"), f("https://github.com/smol-rs/smol", "smol spawn")])
    }
    fn approve(&mut self, q: &str) -> bool {
        self.approvals.push(q.into());
        self.approve
    }
    fn run(&mut self, cmd: &str, dir: &Path) -> Result<(Option<i32>, String), String> {
        self.ran.push((cmd.into(), dir.into()));
        let o = std::process::Command::new("sh").arg("-c").arg(cmd).current_dir(dir).output().map_err(|e| e.to_string())?;
        Ok((o.status.code(), String::from_utf8_lossy(&o.stdout).to_string()))
    }
    fn quiz(&mut self, probes: &[Probe]) -> (Vec<Tried>, bool) {
        self.quizzed.push(probes.to_vec());
        let t = probes
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if i == 0 {
                    Tried { probe: p.clone(), asked: Asked { thinking: String::new(), answer: "a Future".into() }, verdict: Verdict::Fail("wrong".into()), lesson: Some(Ok(draft())) }
                } else {
                    Tried { probe: p.clone(), asked: Asked::default(), verdict: Verdict::Pass("ok".into()), lesson: None }
                }
            })
            .collect();
        (t, false)
    }
    fn keep_going(&mut self) -> bool {
        self.asked_keep += 1;
        if self.keep_going.is_empty() {
            false
        } else {
            self.keep_going.remove(0)
        }
    }
}

fn learner_topic() -> Topic {
    topic::new_topic(&[], "tokio")
}

#[test]
fn a_round_plans_gathers_marks_tests_compares_and_quizzes() {
    let d = tmp("round");
    let mut brain = FakeBrain { steps: vec![], plans: 0, dry_after: 1, fix_ok: true };
    let mut io = FakeIo::new();
    let cancel = Arc::new(AtomicBool::new(false));
    let done = {
        let mut l = Learner { dir: d.clone(), topic: learner_topic(), brain: &mut brain, io: &mut io, command: CommandMode::Ask, notes: "Project notes (/p):\nuse tokio 1.x\n".into(), cancel };
        l.run()
    };
    // least known first, 3 a round, each researched into research/
    assert_eq!(io.researched[0], ("tokio: how does spawn work".to_string(), d.join("research")));
    assert_eq!(io.researched[1].0, "tokio: how does io work");
    assert_eq!(io.researched[2].0, "tokio: how do timers work");
    assert!(!io.researched.iter().any(|(q, _)| q.contains("q9")));
    // every step gets the notes in its system message, and the topic
    assert!(brain.steps.iter().all(|(_, s, u)| s.contains("use tokio 1.x") && u.starts_with("TOPIC: tokio")));
    // the claims: one backed by two sites, claims with no real note dropped
    let claims = Learner::load_claims(&d);
    assert_eq!(claims[0].text, "spawn returns a JoinHandle");
    assert!(!claims.iter().any(|c| c.text == "no notes" || c.text == "bad note"));
    // the program: asked first, failed, fixed, passed: the claim is verified by its test
    assert_eq!(io.approvals[0], "run `sh t.sh` in code/01?");
    assert_eq!(io.ran[0].1, d.join("code/01"));
    assert_eq!(claims[0].test, Some(Test { dir: "code/01".into(), pass: true }));
    assert_eq!(fs::read_to_string(d.join("code/01/t.sh")).unwrap(), "exit 0");
    assert!(io.said.iter().any(|s| s.contains("left out: not a path inside")), "{:?}", io.said);
    assert_eq!(done.tests, (1, 1));
    // compare.md from the two repositories found
    let cmp = fs::read_to_string(d.join("compare.md")).unwrap();
    assert!(cmp.contains("https://github.com/tokio-rs/tokio") && cmp.contains("https://github.com/smol-rs/smol") && cmp.contains("| repo | note |"), "{}", cmp);
    assert_eq!(brain.steps.iter().filter(|s| s.0 == "topic compare").count(), 1);
    // the quiz: wrong answers became drafts, and the files say so
    assert!(fs::read_to_string(d.join("quiz.jsonl")).unwrap().contains("\"verdict\":\"fail\""));
    let drafts = fs::read_to_string(d.join("drafts.jsonl")).unwrap();
    assert!(drafts.contains("spawn gives a JoinHandle") && drafts.contains("\"passed\":true"), "{}", drafts);
    assert!(!done.quiz.is_empty());
    assert!(fs::read_to_string(d.join("guide.md")).unwrap().contains("- [verified] spawn returns a JoinHandle"));
    assert!(fs::read_to_string(d.join("knowledge.md")).unwrap().contains("test: code/01 passed"));
    // after 3 rounds with nothing new it asks, and no ends the run
    assert_eq!(io.asked_keep, 1);
    assert_eq!(done.rounds, 4);
    assert!(done.reason.contains("3 rounds in a row found nothing new"), "{}", done.reason);
    assert_eq!(done.topic.keywords, vec!["tokio", "spawn"]);
    let lines = topic::done_lines(&done, &d).join("\n");
    assert!(lines.contains("test programs: 1 run, 1 passed") && lines.contains("quiz: 1 right, 1 wrong"), "{}", lines);
}

#[test]
fn command_rules_ctrl_c_and_going_on_later() {
    // off: no program runs; ask and no: not run
    let d = tmp("off");
    let mut brain = FakeBrain { steps: vec![], plans: 0, dry_after: 0, fix_ok: true };
    let mut io = FakeIo::new();
    let c = Arc::new(AtomicBool::new(false));
    io.cancel = Some(("claims about".into(), c.clone()));
    let done = Learner { dir: d.clone(), topic: learner_topic(), brain: &mut brain, io: &mut io, command: CommandMode::Off, notes: String::new(), cancel: c.clone() }.run();
    assert!(done.stopped && done.reason.contains("Ctrl+C"), "{:?}", done.reason);
    assert!(io.ran.is_empty());
    assert_eq!(io.researched.len(), 1);
    // the claims so far are kept
    assert!(!Learner::load_claims(&d).is_empty());
    assert!(d.join("knowledge.md").exists());

    let d = tmp("no");
    let mut brain = FakeBrain { steps: vec![], plans: 0, dry_after: 0, fix_ok: false };
    let mut io = FakeIo::new();
    io.approve = false;
    io.keep_going = vec![true];
    let done = Learner { dir: d.clone(), topic: learner_topic(), brain: &mut brain, io: &mut io, command: CommandMode::Ask, notes: String::new(), cancel: Arc::new(AtomicBool::new(false)) }.run();
    assert!(io.ran.is_empty() && !io.approvals.is_empty());
    assert!(io.said.iter().any(|s| s == "code/01 not run"), "{:?}", io.said);
    // yes once: three more rounds, then asked again
    assert_eq!(io.asked_keep, 2);
    assert_eq!(done.rounds, 7); // round 1 found claims, 2-4 none, yes, 5-7 none
    // auto, and the fix never passes: 1 run + 3 fixes, then contradicted
    let d = tmp("auto");
    let mut brain = FakeBrain { steps: vec![], plans: 0, dry_after: 0, fix_ok: false };
    let mut io = FakeIo::new();
    let _ = Learner { dir: d.clone(), topic: learner_topic(), brain: &mut brain, io: &mut io, command: CommandMode::Auto, notes: String::new(), cancel: Arc::new(AtomicBool::new(false)) }.run();
    assert!(io.approvals.is_empty());
    assert_eq!(io.ran.len(), 4);
    assert_eq!(Learner::load_claims(&d)[0].status(), Status::Contradicted);
    // the same topic later goes on in its folder
    let mut brain = FakeBrain { steps: vec![], plans: 7, dry_after: 0, fix_ok: false };
    let mut io = FakeIo::new();
    let done = Learner { dir: d.clone(), topic: learner_topic(), brain: &mut brain, io: &mut io, command: CommandMode::Off, notes: String::new(), cancel: Arc::new(AtomicBool::new(false)) }.run();
    assert!(io.said[0].starts_with("going on from round 4"), "{:?}", io.said);
    assert!(brain.steps[0].2.contains("- spawning: "), "{}", brain.steps[0].2);
    assert_eq!(done.topic.rounds, 5);
    assert!(done.reason.contains("nothing left to learn"), "{}", done.reason);
}
