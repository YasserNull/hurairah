use hurairah::json::Json;
use hurairah::learn::{self, clean_keywords, clean_note, Lesson, Record};

fn lesson(id: &str, note: &str, kw: &[&str], created: u64) -> Lesson {
    Lesson {
        id: id.into(),
        created,
        note: note.into(),
        keywords: kw.iter().map(|s| s.to_string()).collect(),
        prompt: "write a GTK window".into(),
        feedback: "ask my version".into(),
        model: "spark".into(),
        record: None,
        text_ok: true,
        fact: false,
    }
}

#[test]
fn notes_are_checked() {
    assert_eq!(clean_note("  Ask the  GTK\nversion first. ").unwrap(), "Ask the GTK version first.");
    assert_eq!(clean_note("\"quoted\"").unwrap(), "quoted");
    assert!(clean_note("   ").is_err());
    assert!(clean_note(&"x".repeat(241)).is_err());
    assert!(clean_note("stop </think> now").is_err());
    assert!(clean_note("a <|im_end|> b").is_err());
    assert!(learn::record_ok("Use aa, not xx."));
    assert!(!learn::record_ok("استخدم aa"));
}

#[test]
fn keywords_are_cleaned() {
    let k = clean_keywords(&["GTK".into(), "gtk, version".into(), "C++".into(), "a/b".into(), "x".repeat(33), "1.0".into(), "one".into(), "two".into(), "three".into()]);
    assert_eq!(k, vec!["gtk", "version", "c++", "1.0", "one", "two"]);
}

#[test]
fn store_round_trip_and_log() {
    let dir = std::env::temp_dir().join(format!("hurairah-lessons-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(learn::load(&dir).is_empty());
    let mut a = lesson("L1", "Ask the GTK version first.", &["gtk", "version"], 100);
    a.record = Some(Record { id: "L1".into(), model: "0x00000000000000ab".into(), step: 41, action: "note".into() });
    let b = lesson("L7", "Use aa, not xx.", &["gtk"], 200);
    learn::save(&dir, &[a.clone(), b.clone()]).unwrap();
    let back = learn::load(&dir);
    assert_eq!(back, vec![a.clone(), b]);
    assert_eq!(learn::next_id(&back), "L8");
    assert_eq!(learn::find(&back, "l1").map(|l| l.id.as_str()), Some("L1"));
    // a bad entry is dropped, the rest stay
    std::fs::write(dir.join("lessons.json"), r#"{"lessons":[{"id":"../x","note":"n"},{"id":"L2","note":"ok","keywords":["Gtk"],"record":{"id":"a b"}}]}"#).unwrap();
    let back = learn::load(&dir);
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].keywords, vec!["gtk"]);
    assert_eq!(back[0].record, None);
    learn::log(&dir, "saved", vec![("id", Json::str("L1"))]);
    learn::log(&dir, "removed", vec![("id", Json::str("L1"))]);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 2);
    assert!(log.contains("\"event\":\"removed\""));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn text_lessons_match_whole_keywords() {
    let ls = vec![
        lesson("L1", "Ask the GTK version first.", &["gtk", "version"], 100),
        lesson("L2", "Prefer meson.", &["meson"], 300),
        lesson("L3", "Use aa, not xx.", &["gtk"], 200),
        lesson("L4", "Not checked.", &["gtk"], 400),
    ];
    let mut ls = ls;
    ls[3].text_ok = false;
    let p = learn::pick(&ls, "Write me a GTK window and tell the version");
    let ids: Vec<&str> = p.iter().map(|(l, _)| l.id.as_str()).collect();
    assert_eq!(ids, vec!["L1", "L3"], "most keywords first, then newest; unchecked left out");
    assert_eq!(p[0].1, vec!["gtk", "version"]);
    assert!(learn::pick(&ls, "gtk-rs").iter().any(|(l, _)| l.id == "L1"), "a dash is not part of a word");
    assert!(learn::pick(&ls, "libgtkmm").is_empty(), "part of a word is no match");
    assert!(learn::text_block(&p).contains("- Use aa, not xx.\n"));
    // at most 3, and 600 characters of notes
    let many: Vec<Lesson> = (0..5).map(|i| lesson(&format!("L{}", i), &"n".repeat(250), &["gtk"], i)).collect();
    assert_eq!(learn::pick(&many, "gtk").len(), 2);
    let small: Vec<Lesson> = (0..5).map(|i| lesson(&format!("L{}", i), "short", &["gtk"], i)).collect();
    assert_eq!(learn::pick(&small, "gtk").len(), 3);
}

#[test]
fn rewrite_lines() {
    use hurairah::learn::rewrite;
    let r = rewrite::parse("Sure.\n**NOTE:** Ask the GTK version first; GTK 1.0 has no xx, use aa.\n- KEYWORDS: GTK, Version, gui\nQUOTE: \"I'll call xx() to make the window.\"\n").unwrap();
    assert_eq!(r.note, "Ask the GTK version first; GTK 1.0 has no xx, use aa.");
    assert_eq!(r.keywords, vec!["gtk", "version", "gui"]);
    assert_eq!(r.quote.as_deref(), Some("I'll call xx() to make the window."));
    assert!(rewrite::parse("NOTE: x\nKEYWORDS: gtk").is_err(), "two keywords at least");
    assert!(rewrite::parse("KEYWORDS: a, b").is_err());
    assert_eq!(rewrite::parse("NOTE: n\nKEYWORDS: a b\n").unwrap().quote, None);
    assert!(rewrite::parse("ملاحظة: x").is_err());
    assert_eq!(rewrite::parse_note("NOTE: shorter one").unwrap(), "shorter one");
    // a reply that does not fit is asked once more, with what was wrong
    let mut n = 0;
    let r = rewrite::run_in(None, "you should have asked", |m| {
        n += 1;
        if n == 1 {
            // one temporary message: the user's words, the thinking, and what to answer
            assert_eq!(m.len(), 1);
            let u = m[0].get("content").and_then(Json::as_str).unwrap();
            assert!(u.contains("The user says:\nyou should have asked") && u.contains("QUOTE:") && !u.contains("temporary"), "{}", u);
            assert!(!u.contains("SCOPE:"));
            Ok("I think you mean...".into())
        } else if n == 2 {
            assert_eq!(m.len(), 3);
            Ok("NOTE: Ask first.\nKEYWORDS: gtk, version\nQUOTE: x".into())
        } else {
            // the second look: the user's words and the note, and SAME keeps the note
            let u = m[0].get("content").and_then(Json::as_str).unwrap();
            assert!(u.contains("you should have asked") && u.contains("Your note:\nAsk first.") && u.contains("Keywords: gtk, version"), "{}", u);
            Ok("SAME".into())
        }
    })
    .unwrap();
    assert_eq!((n, r.note.as_str()), (3, "Ask first."));
    // in a project the message also asks for the scope
    let m = rewrite::request_in(Some("demo"), "f");
    assert!(m[0].get("content").and_then(Json::as_str).unwrap().contains("This chat is in the project demo") && m[0].get("content").and_then(Json::as_str).unwrap().contains("SCOPE: project if"));
    // the second look can widen the note and its keywords; an answer that is no note leaves it as it was
    let ask = |third: &'static str| {
        let mut n = 0;
        move |_m: Vec<Json>| {
            n += 1;
            Ok(if n == 1 { "NOTE: Search for Root Winlator tips.\nKEYWORDS: root, winlator\nQUOTE: q".to_string() } else { third.to_string() })
        }
    };
    let r = rewrite::run_in(None, "f", ask("NOTE: Keep every word of the request in the search.\nKEYWORDS: search, request, words")).unwrap();
    assert_eq!((r.note.as_str(), r.keywords.join(",").as_str(), r.quote.as_deref()), ("Keep every word of the request in the search.", "search,request,words", Some("q")));
    for bad in ["same", "Same.", "I do not know", "NOTE: only a note", "NOTE: x\nKEYWORDS: one"] {
        let r = rewrite::run_in(None, "f", ask(bad)).unwrap();
        assert_eq!(r.note, "Search for Root Winlator tips.", "{}", bad);
    }
    let e = rewrite::run_in(None, "f", |_| Ok("no".into())).unwrap_err();
    assert!(e.contains("usable note"), "{}", e);
    // the reply the quote is from: the latest that has it, in its thinking or its text; else the last
    let places = [("I will search for a year.", "Answer one."), ("Let me think.", "Answer two."), ("other", "other")];
    assert_eq!(rewrite::pick_target(Some("i will  SEARCH for a year."), &places), 0);
    assert_eq!(rewrite::pick_target(Some("answer two."), &places), 1);
    assert_eq!(rewrite::pick_target(Some("not in any"), &places), 2);
    assert_eq!(rewrite::pick_target(None, &places), 2);
    assert_eq!(rewrite::pick_target(Some("x"), &[("x", "x"), ("x", "")]), 1);
    assert!(rewrite::parse_general("SAME").is_none() && rewrite::parse_general("NOTE: a rule\nKEYWORDS: aa, bb").is_some());
}

fn trace_of(pieces: &[&str]) -> hurairah::learn::server::Trace {
    let steps: Vec<String> = pieces
        .iter()
        .enumerate()
        .map(|(i, p)| format!(r#"{{"step":{},"part":"x","offset":0,"text":{}}}"#, i, Json::str(p).dump()))
        .collect();
    let end = pieces.iter().position(|p| *p == "</think>");
    let te = end.map(|e| e.to_string()).unwrap_or("null".into());
    let v = hurairah::json::parse(&format!(r#"{{"trace":"t1","exact":true,"think_end":{},"steps":[{}]}}"#, te, steps.join(","))).unwrap();
    hurairah::learn::server::parse_trace(&v).unwrap()
}

#[test]
fn quote_to_step() {
    use hurairah::learn::locate::{locate, How};
    let pieces = ["The", " user", " wants", " GTK", ".", " I'll", " use", "  xx()", " for", " the", " window", ".", "\n", "</think>", "Use", " xx()", " here", "."];
    let tr = trace_of(&pieces);
    assert_eq!(tr.steps[3].offset, 14, "offsets are bytes of the joined text");
    // as written, spaces folded, any case: the step where the sentence starts
    let p = locate(&tr, Some("i'll USE xx() for the\nwindow.")).unwrap();
    assert_eq!((p.step, p.how), (5, How::Quote));
    assert!(p.at.starts_with(" I'll use") && p.before.ends_with("GTK."), "{:?}", p);
    // a quote with a few words changed: the run that shares 80% of its words
    let p = locate(&tr, Some("I'll use xx() for the main window.")).unwrap();
    assert_eq!((p.step, p.how), (5, How::Overlap));
    // in the answer, or not found: the end of the thinking
    assert_eq!(locate(&tr, Some("Use xx() here.")).unwrap().how, How::ThinkEnd);
    let p = locate(&tr, Some("something else entirely was said")).unwrap();
    assert_eq!((p.step, p.how), (13, How::ThinkEnd));
    assert_eq!(locate(&tr, None).unwrap().step, 13);
    // no thinking: no record
    assert_eq!(locate(&trace_of(&["Use", " xx()"]), Some("Use xx()")), None);
    // other letters do not upset the offsets
    let tr = trace_of(&["مرحبا", " ok", " we", " call", " aa", " now", "</think>", "x"]);
    assert_eq!(locate(&tr, Some("we call aa now")).unwrap().step, 2);
}

use hurairah::learn::ui::{learn_arg, learn_mention, LearnArg};

#[test]
fn learn_arguments() {
    assert_eq!(learn_arg(""), LearnArg::Status);
    assert_eq!(learn_arg("off"), LearnArg::Set(false));
    assert_eq!(learn_arg("text off"), LearnArg::Text(false));
    assert_eq!(learn_arg("notes on"), LearnArg::Notes(true));
    assert_eq!(learn_arg("list"), LearnArg::List);
    assert_eq!(learn_arg("remove L3"), LearnArg::Remove("L3".into()));
    assert!(matches!(learn_arg("remove"), LearnArg::Bad(_)));
    assert!(matches!(learn_arg("maybe"), LearnArg::Bad(_)));
}

#[test]
fn the_correction_after_learn() {
    assert_eq!(learn_mention("hello"), None);
    assert_eq!(learn_mention("@learn: ask my GTK version"), Some(("ask my GTK version".into(), false)));
    assert_eq!(learn_mention("you were wrong @learn +penalty use aa"), Some(("you were wrong use aa".into(), true)));
    assert_eq!(learn_mention("mail@learn.com is mine"), None);
}

#[test]
fn checks_turn_tools_off() {
    use hurairah::json::{parse, Json};
    use hurairah::learn::check::words_only;
    let with = parse(r#"{"model":"m","messages":[],"tools":[{"type":"function"}],"tool_choice":"auto"}"#).unwrap();
    let w = words_only(&with);
    assert_eq!(w.get("tool_choice").and_then(Json::as_str), Some("none"));
    assert_eq!(w.dump().matches("tool_choice").count(), 1);
    assert!(w.get("tools").is_some()); // the tools stay listed: the server drops them for "none"
    let without = parse(r#"{"model":"m","messages":[],"tools":[]}"#).unwrap();
    assert!(words_only(&without).get("tool_choice").is_none());
}

#[test]
fn project_lessons_have_their_own_names() {
    use hurairah::learn::{is_project_id, next_id_with, record_ids, record_name};
    assert!(is_project_id("P1") && is_project_id("p12"));
    assert!(!is_project_id("L1") && !is_project_id("P") && !is_project_id("Px"));
    assert_eq!(record_name(Some("a1b2c3d4"), "P3"), "a1b2c3d4-P3");
    assert_eq!(record_name(Some("a1b2c3d4"), "L3"), "L3"); // a general lesson keeps its name
    assert_eq!(record_name(None, "P3"), "P3");
    assert!(learn::check_id(&record_name(Some("a1b2c3d4"), "P999")).is_ok()); // the server's names: at most 32
    let mut l = learn::Lesson { id: "P1".into(), created: 0, note: "n".into(), keywords: vec![], prompt: String::new(), feedback: String::new(), model: String::new(), record: None, text_ok: true, fact: false };
    assert_eq!(next_id_with(&[l.clone()], 'P'), "P2");
    assert_eq!(next_id_with(&[l.clone()], 'L'), "L1");
    l.record = Some(Record { id: "a1b2c3d4-P1".into(), model: "ab".into(), step: 1, action: "note".into() });
    let mut g = l.clone();
    g.id = "L1".into();
    g.record = Some(Record { id: "L1".into(), model: "cd".into(), step: 1, action: "note".into() });
    assert_eq!(record_ids(&[g.clone(), l.clone()], "ab"), vec!["a1b2c3d4-P1".to_string()]); // only the loaded model's
    assert_eq!(record_ids(&[g, l], "cd"), vec!["L1".to_string()]);
    let root = std::path::Path::new("/code/x");
    assert_eq!(learn::dir_of("P1", Some(root)), root.join(".hurairah").join("lessons"));
    assert_eq!(learn::dir_of("L1", Some(root)), learn::dir());
}

#[test]
fn in_a_project_the_rewrite_asks_for_the_scope() {
    use hurairah::learn::rewrite;
    let m = rewrite::request_in(Some("app"), "f");
    let all = format!("{:?}", m);
    assert!(all.contains("SCOPE: project if") && all.contains("in the project app"), "{}", all);
    let plain = format!("{:?}", rewrite::request_in(None, "f"));
    assert!(!plain.contains("SCOPE:"), "{}", plain);
    let r = rewrite::parse("NOTE: n\nKEYWORDS: a, b\nSCOPE: project\n").unwrap();
    assert_eq!(r.project, Some(true));
    assert_eq!(rewrite::parse("NOTE: n\nKEYWORDS: a, b\nSCOPE: General.").unwrap().project, Some(false));
    assert_eq!(rewrite::parse("NOTE: n\nKEYWORDS: a, b\nSCOPE: maybe").unwrap().project, None);
    assert_eq!(rewrite::parse("NOTE: n\nKEYWORDS: a, b").unwrap().project, None);
}

#[test]
fn correction_or_topic_rules() {
    use hurairah::learn::kind::{self, Kind};
    assert_eq!(kind::flag("+topic GTK 4 drawing"), ("GTK 4 drawing".to_string(), Some(Kind::Topic)));
    assert_eq!(kind::flag("use aa +fix"), ("use aa".to_string(), Some(Kind::Fix)));
    assert_eq!(kind::flag("use a+fix"), ("use a+fix".to_string(), None));
    assert_eq!(kind::parse(r#"{"kind":"topic","sure":true}"#), Some((Kind::Topic, true)));
    assert_eq!(kind::parse("```json\n{\"kind\":\"fix\"}\n```"), Some((Kind::Fix, false)));
    assert_eq!(kind::parse(r#"{"kind":"maybe","sure":true}"#), None);
    assert_eq!(kind::parse("fix"), None);
    assert_eq!(kind::key("T"), Some(Kind::Topic));
    assert_eq!(kind::key("c"), Some(Kind::Fix));
    assert_eq!(kind::key("n"), None);
    let long = "x".repeat(5000);
    let m = kind::request(&long, &long, "learn tokio");
    let u = m[1].get("content").and_then(hurairah::json::Json::as_str).unwrap();
    assert!(u.chars().count() < 2600, "{}", u.chars().count());
    assert!(u.contains("The @learn text:\nlearn tokio"));
}

#[test]
fn facts_are_kept_beside_lessons() {
    let mut f = lesson("F1", "Zorvex Quill makes lamps in Oran.", &[], 7);
    f.fact = true;
    f.keywords = learn::clean_phrases(&["Zorvex  Quill".into(), "زورفكس كويل".into(), "zorvex quill".into(), "".into()]);
    assert_eq!(f.keywords, vec!["zorvex quill".to_string(), "زورفكس كويل".to_string()]);
    f.record = Some(Record { id: "F1".into(), model: "00ab".into(), step: 0, action: "fact".into() });
    let back = Lesson::from_json(&f.to_json()).unwrap();
    assert_eq!(back, f);
    // an old file has no kind: a lesson, as before
    let mut l = lesson("L1", "Ask the GTK version first.", &["gtk"], 3);
    let mut v = l.to_json();
    if let Json::Obj(kv) = &mut v {
        kv.retain(|(k, _)| k != "kind");
    }
    assert_eq!(Lesson::from_json(&v).unwrap(), l);
    assert_eq!(learn::next_id_with(&[l.clone(), f.clone()], 'F'), "F2");
    // the subject's whole name, in any script, picks the fact; one of its words alone does not
    let all = vec![l.clone(), f.clone()];
    assert_eq!(learn::pick(&all, "who is Zorvex Quill?").len(), 1);
    assert_eq!(learn::pick(&all, "هل تعرف زورفكس كويل؟").len(), 1);
    assert!(learn::pick(&all, "who is Zorvex?").is_empty());
    l.keywords = vec!["window".into()];
    let all = vec![l.clone(), f.clone()];
    let p = learn::pick(&all, "a GTK window for Zorvex Quill");
    let block = learn::text_block(&p);
    let (a, b) = (block.find("Lessons from").unwrap(), block.find("Facts you learned earlier").unwrap());
    assert!(a < b && block.contains("- Zorvex Quill makes lamps in Oran.\n") && block.contains("- Ask the GTK version first.\n"));
    assert!(!learn::text_block(&learn::pick(&[f.clone()], "Zorvex Quill")).contains("Lessons from"));
}
