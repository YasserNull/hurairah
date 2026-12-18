// /init's project lessons (src/init/probe.rs): the probes the model writes, the run with fakes for the
// model, the review and the answer to it.
use hurairah::init::probe::{self, Asked, Probe, Verdict};
use hurairah::json::{self, Json};
use hurairah::learn::check::Layer;
use hurairah::learn::flow::{Draft, Outcome};
use hurairah::research::steps::{Brain, Reply};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn p(q: &str, fact: &str) -> Probe {
    Probe { q: q.into(), fact: fact.into() }
}

fn draft(note: &str, text_pass: bool) -> Draft {
    Draft {
        note: note.into(),
        keywords: vec!["gui".into(), "terminal".into()],
        quote: None,
        target: 0,
        place: None,
        exact: false,
        candidate: None,
        note_tokens: None,
        record: Outcome::Skipped("this server takes no note records".into()),
        text: Outcome::Done(Layer { pass: text_pass, fired: true, reason: "ok".into(), answer: "There is no GUI.".into() }),
        regress: Outcome::Skipped("no note record to run it with".into()),
        both: false,
        jasosa: None,
        project: Some("demo".into()),
        scope_project: true,
    }
}

#[test]
fn probes_are_cleaned_and_capped() {
    let v = json::parse(r#"{"probes":[{"q":" How do I\n test? ","fact":"cargo test"},{"q":"how do i test?","fact":"again"},{"q":"","fact":"x"},{"q":"y?","fact":" "},
        {"q":"1","fact":"f"},{"q":"2","fact":"f"},{"q":"3","fact":"f"},{"q":"4","fact":"f"},{"q":"5","fact":"f"},{"q":"6","fact":"f"},{"q":"7","fact":"f"},{"q":"8","fact":"f"}]}"#)
    .unwrap();
    let ps = probe::parse(&v);
    assert_eq!(ps.len(), probe::MAX_PROBES);
    assert_eq!(ps[0], p("How do I test?", "cargo test"));
    assert_eq!(ps[1].q, "1");
    assert!(probe::parse(&json::parse("{}").unwrap()).is_empty());
    let long = "x".repeat(1000);
    let ps = probe::parse(&Json::obj(vec![("probes", Json::Arr(vec![Json::obj(vec![("q", Json::str(&long)), ("fact", Json::str(&long))])]))]));
    assert_eq!(ps[0].q.chars().count(), probe::Q_CHARS);
    assert_eq!(ps[0].fact.chars().count(), probe::FACT_CHARS);
}

struct Fake(Vec<String>);
impl Brain for Fake {
    fn ask(&mut self, name: &str, system: &str, user: &str, _s: &Json, _c: &Arc<AtomicBool>) -> Result<Reply, String> {
        assert_eq!(name, "init probes");
        assert!(system.starts_with("You are learning a software project"));
        self.0.push(user.to_string());
        Ok(Reply { value: json::parse(r#"{"probes":[{"q":"Is there a GUI?","fact":"No GUI; terminal only."}]}"#).unwrap(), prompt_tokens: None, cached: None, bytes: 0 })
    }
}

#[test]
fn the_model_writes_them_from_agents_and_notes() {
    let mut f = Fake(vec![]);
    let ps = probe::write(&mut f, "demo", "# Demo\nterminal app", "main.rs starts it", &Arc::new(AtomicBool::new(false))).unwrap();
    assert_eq!(ps, vec![p("Is there a GUI?", "No GUI; terminal only.")]);
    assert!(f.0[0].contains("PROJECT: demo") && f.0[0].contains("# Demo\nterminal app") && f.0[0].contains("main.rs starts it"));
    assert!(f.0[0].contains("up to 8 short questions"));
}

#[test]
fn requests_for_the_answer_and_the_judge() {
    let r = probe::answer_request("m", "You are Hurairah.\n\n# Project\nRoot: /x\n", "Is there a GUI?", Some("high"));
    let ms = r.get("messages").and_then(Json::as_arr).unwrap();
    assert_eq!(ms.len(), 2);
    assert_eq!(ms[1].get("content").and_then(Json::as_str), Some("Is there a GUI?"));
    assert_eq!(r.get("reasoning_effort").and_then(Json::as_str), Some("high"));
    assert!(r.get("tools").is_none());
    let j = probe::judge_request("Is there a GUI?", "No GUI.", "Yes, GTK.");
    let u = j[1].get("content").and_then(Json::as_str).unwrap();
    assert!(u.contains("Fact:\nNo GUI.") && u.contains("Answer:\nYes, GTK."));
    assert_eq!(probe::verdict("FAIL it says GTK").unwrap(), (false, "it says GTK".to_string()));
    assert!(probe::verdict("maybe").is_err());
}

#[test]
fn only_wrong_answers_are_learned_and_errors_do_not_stop_the_rest() {
    let ps = vec![p("a?", "A"), p("b?", "B"), p("c?", "C"), p("d?", "D")];
    let cancel = AtomicBool::new(false);
    let mut says = vec![];
    let mut learned = vec![];
    let (tried, stopped) = probe::run(
        &ps,
        &cancel,
        |s| says.push(s.to_string()),
        |p| if p.q == "c?" { Err("server answered 500: x".into()) } else { Ok(Asked { thinking: "t".into(), answer: format!("ans {}", p.q) }) },
        |p, _| Ok((p.q == "a?", "why".into())),
        |i, p, a| {
            learned.push((i, p.q.clone(), a.answer.clone()));
            if p.q == "d?" {
                Err("the model wrote no NOTE line".into())
            } else {
                Ok(draft("No GUI here.", true))
            }
        },
    );
    assert!(!stopped);
    assert_eq!(tried.len(), 4);
    assert!(matches!(tried[0].verdict, Verdict::Pass(_)) && tried[0].lesson.is_none());
    assert!(matches!(tried[1].verdict, Verdict::Fail(_)));
    assert!(matches!(tried[2].verdict, Verdict::Failed(_)));
    assert_eq!(learned, vec![(1, "b?".to_string(), "ans b?".to_string()), (3, "d?".to_string(), "ans d?".to_string())]);
    assert_eq!(says[0], "asking 1/4");
    assert_eq!(probe::savable(&tried), vec![1]);
    let lines = probe::review_lines(&tried, 4, false).join("\n");
    assert!(lines.contains("4 questions: 1 answered right without AGENTS.md, 2 wrong"), "{}", lines);
    assert!(lines.contains("  1. No GUI here.\n     keywords: gui, terminal\n     question: b? · fact: B"), "{}", lines);
    assert!(lines.contains("text lesson: PASS"), "{}", lines);
    assert!(lines.contains("- c? · could not check: server answered 500"), "{}", lines);
    assert!(lines.contains("- d? · wrong, and no lesson: the model wrote no NOTE line"), "{}", lines);
    assert!(!lines.contains("- a?"));
}

#[test]
fn ctrl_c_keeps_what_is_done() {
    let ps = vec![p("a?", "A"), p("b?", "B"), p("c?", "C")];
    let cancel = AtomicBool::new(false);
    let (tried, stopped) = probe::run(
        &ps,
        &cancel,
        |_| {},
        |_| Ok(Asked::default()),
        |_, _| Ok((false, "wrong".into())),
        |i, _, _| {
            if i == 1 {
                cancel.store(true, Ordering::Relaxed);
                return Err("stopped".into());
            }
            Ok(draft("n", true))
        },
    );
    assert!(stopped);
    assert_eq!(tried.len(), 2);
    assert!(tried[1].lesson.is_none());
    assert_eq!(probe::savable(&tried), vec![0]);
    assert!(probe::review_lines(&tried, 3, true)[1].contains("stopped, 1 not asked"));
    // a draft where nothing passed is listed, not offered
    let (tried, _) = probe::run(&ps[..1], &AtomicBool::new(false), |_| {}, |_| Ok(Asked::default()), |_, _| Ok((false, "".into())), |_, _, _| Ok(draft("n", false)));
    assert!(probe::savable(&tried).is_empty());
    assert!(probe::review_lines(&tried, 1, false).join("\n").contains("- a? · wrong, and no check of its lesson passed"));
}

#[test]
fn the_answer_to_the_review() {
    assert_eq!(probe::pick("", 3), Some(vec![0, 1, 2]));
    assert_eq!(probe::pick("Y", 3), Some(vec![0, 1, 2]));
    assert_eq!(probe::pick("n", 3), Some(vec![]));
    assert_eq!(probe::pick("3 1", 3), Some(vec![0, 2]));
    assert_eq!(probe::pick("1,1, 2", 3), Some(vec![0, 1]));
    assert_eq!(probe::pick("4", 3), None);
    assert_eq!(probe::pick("0", 3), None);
    assert_eq!(probe::pick("maybe", 3), None);
    assert!(probe::QUESTION.contains("[Y all · numbers like 1 3 · n none]"));
}
