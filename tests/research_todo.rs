use hurairah::json;
use hurairah::research::steps::Query;
use hurairah::research::todo::{NewStep, Review, Size, Status, Todo, MAX_OPEN};

fn step(kind: &str, what: &str, priority: u8) -> NewStep {
    NewStep { kind: kind.into(), what: what.into(), priority, ..NewStep::default() }
}

fn ids(t: &Todo) -> Vec<String> {
    t.steps.iter().map(|s| format!("{} {}", s.id, s.kind)).collect()
}

#[test]
fn a_plan_gets_ids_sub_steps_and_an_answer_step() {
    let mut who = step("search", "who the person is", 1);
    who.sub = vec![step("collect", "names of their projects", 1), step("collect", "their full name", 2)];
    let t = Todo::new("g", "d", Some(Size::Deep), vec!["who".into()], vec![who, step("search", "where the name is mentioned", 2), step("bogus", "x", 2)]);
    assert_eq!(ids(&t), ["1 search", "1.1 collect", "1.2 collect", "2 search", "3 search", "4 answer"]);
    assert_eq!(t.size, Size::Deep);
    // the model's own answer step is kept, and stays last
    let t = Todo::new("g", "d", None, vec![], vec![step("answer", "explain", 2), step("search", "a", 1)]);
    assert_eq!(ids(&t), ["1 search", "2 answer"]);
    assert_eq!(t.size, Size::Normal);
}

#[test]
fn next_runs_a_step_then_its_sub_steps_then_by_priority() {
    let mut a = step("search", "a", 1);
    a.sub = vec![step("collect", "a1", 3), step("collect", "a2", 1)];
    let mut t = Todo::new("g", "d", None, vec![], vec![a, step("verify", "b", 1)]);
    // sub-steps wait for their step to run once; 1 and 2 are both high: list order
    assert_eq!(t.steps[t.next("1.2").unwrap()].id, "1");
    t.steps[0].runs = 1;
    // it ran and has open sub-steps: it waits for them; the model's pick wins when it can run
    assert_eq!(t.steps[t.next("").unwrap()].id, "1.2");
    assert_eq!(t.steps[t.next("2").unwrap()].id, "2");
    // but not a step with open sub-steps, an unknown id, or the answer
    assert_eq!(t.steps[t.next("1").unwrap()].id, "1.2");
    assert_eq!(t.steps[t.next("9.9").unwrap()].id, "1.2");
    assert_eq!(t.steps[t.next("3").unwrap()].id, "1.2");
    for id in ["1.1", "1.2"] {
        let i = t.steps.iter().position(|s| s.id == id).unwrap();
        let c = t.apply(i, &Review { done: true, result: format!("{} found", id), ..Review::default() });
        assert!(c.closed.contains(&id.to_string()));
    }
    // both sub-steps done: their step is closed with them
    assert_eq!(t.get("1").unwrap().status, Status::Done);
    assert_eq!(t.get("1").unwrap().result, "1.1 found; 1.2 found");
    assert_eq!(t.steps[t.next("").unwrap()].id, "2");
    let i = t.next("").unwrap();
    t.apply(i, &Review { done: true, ..Review::default() });
    assert!(t.only_answer_left());
    assert_eq!(t.steps[t.next("").unwrap()].kind, "answer");
}

#[test]
fn a_review_adds_drops_keeps_keywords_and_raises_the_size_once() {
    let mut t = Todo::new("g", "d", Some(Size::Quick), vec![], vec![step("search", "who", 1), step("search", "where", 2)]);
    let r = Review {
        result: "a developer with game mods".into(),
        done: true,
        keywords: vec!["ModA".into(), "moda".into(), " ".into(), "Full Name".into()],
        add: vec![
            ("1".into(), NewStep { kind: "search".into(), what: "ModA comments".into(), priority: 1, queries: vec![Query { q: "ModA".into(), source: "web".into() }; 2], ..NewStep::default() }),
            ("".into(), step("compare", "who said what", 2)),
            ("".into(), step("search", "WHERE", 2)), // the same as step 2
        ],
        drop: vec!["2".into(), "4".into(), "nope".into()],
        size: Some(Size::Deep),
        why: "many projects to look through".into(),
        ..Review::default()
    };
    let c = t.apply(0, &r);
    // step 1 got a sub-step, so it waits for it even though the model called it done
    assert!(c.closed.is_empty());
    assert_eq!(t.get("1").unwrap().status, Status::Open);
    assert_eq!(t.get("1").unwrap().result, "a developer with game mods");
    assert_eq!(c.added, ["1.1", "3"]);
    assert_eq!(c.dropped, ["2"]); // 4 was the answer: never dropped
    assert_eq!(c.raised.as_deref(), Some("quick to deep: many projects to look through"));
    assert_eq!(t.keywords, ["ModA", "Full Name"]);
    assert_eq!(t.get("1.1").unwrap().queries.len(), 1);
    assert_eq!(ids(&t), ["1 search", "1.1 search", "2 search", "3 compare", "4 answer"]);
    // its sub-step done: step 1 closes with it
    let i = t.steps.iter().position(|s| s.id == "1.1").unwrap();
    let c = t.apply(i, &Review { done: true, ..Review::default() });
    assert_eq!(c.closed, ["1.1", "1"]);
    assert_eq!(t.get("1").unwrap().result, "a developer with game mods");
    // a sub-step under a closed or dropped step goes to the top
    let i = t.steps.iter().position(|s| s.id == "3").unwrap();
    let c = t.apply(i, &Review { add: vec![("2".into(), step("verify", "a second source", 2))], size: Some(Size::Deep), ..Review::default() });
    assert_eq!(c.added, ["4"]);
    assert_eq!(c.raised, None);
    assert_eq!(t.steps.last().unwrap().kind, "answer");
}

#[test]
fn a_step_that_ran_twice_is_closed_and_open_steps_are_capped() {
    let mut t = Todo::new("g", "d", None, vec![], vec![step("search", "s", 1)]);
    t.steps[0].runs = 1;
    t.apply(0, &Review::default());
    assert_eq!(t.steps[0].status, Status::Open);
    t.steps[0].runs = 2;
    t.apply(0, &Review::default());
    assert_eq!(t.steps[0].status, Status::Done);
    for i in 0..30 {
        t.missing(&format!("thing {}", i));
    }
    assert_eq!(t.open_count(), MAX_OPEN);
    // a second level is the deepest
    let mut t = Todo::new("g", "d", None, vec![], vec![step("search", "s", 1)]);
    t.add("1", step("search", "s1", 1));
    t.add("1.1", step("search", "s2", 1));
    assert_eq!(ids(&t), ["1 search", "1.1 search", "1.2 search", "2 answer"]);
}

#[test]
fn text_folds_old_done_steps_and_survives_task_json() {
    let mut t = Todo::new("find it", "a name", Some(Size::Deep), vec!["aim one".into()], (0..8).map(|i| step("search", &format!("step number {}", i), 2)).collect());
    for i in 0..6 {
        t.apply(i, &Review { done: true, result: "x".repeat(200), ..Review::default() });
    }
    t.steps[7].status = Status::Dropped;
    for i in 0..7 {
        let j = t.steps.iter().position(|s| s.id == "7").unwrap();
        t.apply(j, &Review { notice: format!("lead {}", i), ..Review::default() });
    }
    assert_eq!(t.notices.len(), 7);
    let full = t.text(100_000);
    assert!(full.contains("NOTICED 7: lead 2\n") && full.contains("NOTICED 7: lead 6\n") && !full.contains("lead 1"), "{}", full);
    assert!(full.starts_with("GOAL: find it\nSIZE: deep\nAIM: aim one\n"));
    assert!(full.contains("[1] done search · step number 0 → xxx"));
    assert!(full.contains("[7] open search (normal): step number 6"));
    assert!(!full.contains("step number 7"));
    assert!(full.lines().all(|l| l.chars().count() < 130), "{}", full);
    let small = t.text(300);
    assert!(small.contains("earlier steps done)"), "{}", small);
    assert!(small.contains("step number 6"));
    let back = Todo::from_json(&json::parse(&t.to_json().dump()).unwrap()).unwrap();
    assert_eq!(back, t);
    assert!(t.lines()[0].starts_with("To-do (deep): find it"));
    assert!(t.lines()[1].starts_with("✓ 1 search: step number 0 · xxx"));
    assert!(t.markdown().contains("○ 7 search: step number 6"));
}

#[test]
fn the_fallback_searches_the_question_then_answers() {
    let t = Todo::fallback("what is llm?");
    assert_eq!(ids(&t), ["1 search", "2 answer"]);
    assert_eq!(t.steps[0].queries, [Query { q: "what is llm?".into(), source: "web".into() }]);
}

#[test]
fn steps_one_at_a_time() {
    use hurairah::tools::todo::{close, next_open, step_prompt, Item};
    let mut v = vec![Item { text: "a".into(), done: true, ..Item::default() }, Item { text: "b".into(), ..Item::default() }, Item { text: "c".into(), ..Item::default() }];
    assert_eq!(next_open(&v), Some(1));
    assert!(close(&mut v, "b"));
    assert!(!close(&mut v, "b")); // done already
    assert!(!close(&mut v, "nope"));
    assert_eq!(next_open(&v), Some(2));
    v[2].done = true;
    assert_eq!(next_open(&v), None);
    let p = step_prompt(1, 3, "b");
    assert!(p.starts_with("Step 2 of 3 on the to-do list: b\nDo this step only."), "{}", p);
    // one piece at a time, and a line with a reason the code does not show gets a comment saying it
    assert!(p.contains("this piece, not the next ones") && p.contains("short comment with that reason"), "{}", p);
}

#[test]
fn a_step_keeps_its_context() {
    use hurairah::tools::todo::{keep_context, lines, parse, Item};
    // the context is read with each step; a plain string or a step without one has none
    let v = parse(&json::parse(r#"{"items": [{"text": "a", "context": " src/a.rs: fn a() -> u8 "}, {"text": "b"}, "c"]}"#).unwrap()).unwrap();
    assert_eq!(v[0].context, "src/a.rs: fn a() -> u8");
    assert_eq!(v[1].context, "");
    assert_eq!(v[2].context, "");
    // shown under an open step, not under a done one
    let l = lines(&v);
    assert!(l.iter().any(|x| x.contains("needs: src/a.rs: fn a() -> u8")), "{:?}", l);
    let done = vec![Item { text: "a".into(), done: true, context: "x".into(), effort: String::new(), shows: String::new() }];
    assert!(!lines(&done).iter().any(|x| x.contains("needs:")));
    // the list given again without it keeps the context the step had; a new context wins
    let again = parse(&json::parse(r#"{"items": [{"text": "a", "done": true}, {"text": "b", "context": "new"}]}"#).unwrap()).unwrap();
    let old = vec![Item { text: "a".into(), context: "ctx a".into(), ..Item::default() }, Item { text: "b".into(), context: "old".into(), ..Item::default() }];
    let k = keep_context(&old, again);
    assert_eq!((k[0].context.as_str(), k[1].context.as_str()), ("ctx a", "new"));
}
