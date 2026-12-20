// the advisor's pure parts: the questions the model writes, and the answers
use hurairah::advisor::*;

#[test]
fn questions_are_read_in_the_form_and_bad_ones_dropped() {
    let t = "Q: Which language?\nA: Rust\nB) Python\nC. Go\n\n**Q: Who reads it?**\nA: me\nB: a team\nD: skipped letter\n\nQ: one option only\nA: x";
    let qs = parse_questions(t);
    assert_eq!(qs.len(), 3, "{:?}", qs);
    assert_eq!((qs[0].text.as_str(), qs[0].options.clone()), ("Which language?", vec!["Rust".to_string(), "Python".into(), "Go".into()]));
    assert_eq!(qs[1].options, vec!["me", "a team"]); // D is not the next letter
    assert_eq!(qs[2].options, vec!["x"]); // the model decides how many options, one too
    assert!(parse_questions("NONE").is_empty());
    assert!(parse_questions("just words").is_empty());
    // an open question has no options: only "Your answer"
    let open = parse_questions("Q: What is the project called?\n\nQ: Which OS?\nA: Linux\nB: Android (Termux)");
    assert_eq!((open.len(), open[0].options.len(), open[1].options.len()), (2, 0, 2));
    // the model picks the counts; the limits only stop a broken reply
    let many: String = (0..20).map(|i| format!("Q: q{}\n{}\n", i, (0..14).map(|j| format!("{}: o{}\n", (b'A' + j) as char, j)).collect::<String>())).collect();
    let qs = parse_questions(&many);
    assert_eq!((qs.len(), qs[0].options.len()), (MAX_QUESTIONS, MAX_OPTIONS));
    assert_eq!((MAX_QUESTIONS, MAX_OPTIONS), (12, 10));
}

#[test]
fn requests_hold_the_prompt_the_chat_end_and_the_answers() {
    let r = format!("{:?}", areas_request("make a tool", Some(("earlier q", "earlier a")), &[]));
    assert!(r.contains("make a tool") && r.contains("User: earlier q") && r.contains("answer only: NONE"), "{}", r);
    // greetings get no questions, and no count is fixed for the model
    assert!(r.contains("a greeting, thanks") && r.contains("(hi, hello") && r.contains("AREA: the area's short name") && r.contains("Do not stop because the list is getting long"), "{}", r);
    assert!(!r.contains("at most"), "{}", r);
    assert!(!format!("{:?}", areas_request("x", None, &[])).contains("The chat so far"));
    let r = format!("{:?}", rewrite_request("make a tool", &[("Which language?".into(), "Rust".into())], &[]));
    assert!(r.contains("You are the prompt expert") && r.contains("Which language? -> Rust") && r.contains("@word of the original") && r.contains("Add nothing the user did not say") && r.contains("new prompt only"), "{}", r);
    // with /experts off no expert is offered
    assert!(!r.contains("@experts/programmer") && !r.contains("Experts the assistant"), "{}", r);
    // with it on, the experts and what each is for
    let ex = [("programmer", "software"), ("planner", "a plan first")];
    let r = format!("{:?}", rewrite_request("make a tool", &[], &ex));
    assert!(r.contains("- programmer: software") && r.contains("- planner: a plan first") && r.contains("@experts/planner for every request to make"), "{}", r);
}

#[test]
fn the_rewrite_is_cleaned_and_a_letter_picks_an_option() {
    assert_eq!(clean_prompt("  \"Write it in Rust.\"  ").as_deref(), Some("Write it in Rust."));
    assert_eq!(clean_prompt("```\nWrite it.\n```").as_deref(), Some("Write it."));
    assert_eq!(clean_prompt("  "), None);
    let q = Question { text: "q".into(), options: vec!["Rust".into(), "Python".into()], recommended: None };
    assert_eq!(answer_of(&q, " b "), "Python");
    assert_eq!(answer_of(&q, "A"), "Rust");
    assert_eq!(answer_of(&q, "c"), "c"); // no option C: it is the user's own
    assert_eq!(answer_of(&q, "Go please"), "Go please");
}

#[test]
fn your_answer_is_typed_on_its_row() {
    use hurairah::term::Key;
    let (mut own, mut pasting) = (String::new(), false);
    // Enter with nothing typed does nothing
    assert_eq!(own_key(&mut own, &mut pasting, Key::Cr), OwnEdit::Nothing);
    for c in "a webb".chars() {
        assert_eq!(own_key(&mut own, &mut pasting, Key::Char(c)), OwnEdit::Changed);
    }
    assert_eq!(own_key(&mut own, &mut pasting, Key::Backspace), OwnEdit::Changed);
    assert_eq!(own, "a web");
    // a paste keeps to one line; Enter after it sends
    own_key(&mut own, &mut pasting, Key::PasteStart);
    for k in [Key::Char(' '), Key::Char('x'), Key::Lf, Key::Char('y')] {
        own_key(&mut own, &mut pasting, k);
    }
    own_key(&mut own, &mut pasting, Key::PasteEnd);
    assert_eq!(own, "a web x y");
    assert_eq!(own_key(&mut own, &mut pasting, Key::CtrlW), OwnEdit::Changed);
    assert_eq!(own, "a web x ");
    assert_eq!(own_key(&mut own, &mut pasting, Key::Cr), OwnEdit::Submit);
    // the arrows and Ctrl+C belong to the picker
    assert_eq!(own_key(&mut own, &mut pasting, Key::Up), OwnEdit::Pass);
    assert_eq!(own_key(&mut own, &mut pasting, Key::CtrlC), OwnEdit::Pass);
    // a long answer shows its end
    assert_eq!(own_shown("short", 10), "short");
    assert_eq!(own_shown("abcdefghij", 5), "…ghij");
}

#[test]
fn only_known_experts_stay_in_the_new_prompt() {
    let names = ["programmer", "planner", "skills"];
    let fixed = "Build a Flappy Bird clone in Rust.\n@experts/planner @experts/designer @experts/programmer";
    assert_eq!(keep_known_experts(fixed, "flappy bird", &names), "Build a Flappy Bird clone in Rust.\n@experts/planner @experts/programmer");
    // the user's own word stays, even for an expert there is not
    assert_eq!(keep_known_experts("Do it @experts/designer", "do it @experts/designer", &names), "Do it @experts/designer");
    // with /experts off, an expert the advisor added goes
    assert_eq!(keep_known_experts("Fix the bug. @experts/programmer", "fix the bug", &[]), "Fix the bug.");
    assert_eq!(keep_known_experts("Plain prompt.", "plain", &names), "Plain prompt.");
}

#[test]
fn the_advisor_picks_experts_even_with_no_questions() {
    let ex = [("programmer", "code"), ("planner", "plans"), ("skills", "skills")];
    let r = format!("{:?}", areas_request("make a tool", None, &ex));
    assert!(r.contains("EXPERTS: none") && r.contains("planner: for every request to make") && r.contains("- programmer: code"), "{}", r);
    assert!(!format!("{:?}", areas_request("make a tool", None, &[])).contains("EXPERTS"));
    let names = ["programmer", "planner", "skills"];
    let t = "EXPERTS: planner, programmer, designer\nNONE";
    assert_eq!(parse_experts(t, &names), vec!["planner", "programmer"]);
    assert!(parse_questions(t).is_empty());
    assert_eq!(parse_experts("**EXPERTS:** @experts/planner\n\nQ: Which OS?\nA: Linux\nB: Android", &names), vec!["planner"]);
    assert!(parse_experts("EXPERTS: none\nNONE", &names).is_empty());
    assert!(parse_experts("NONE", &names).is_empty());
    // the chosen experts go at the end, once
    let chosen = vec!["planner".to_string(), "programmer".to_string()];
    assert_eq!(with_experts("build it", &chosen), "build it\n@experts/planner @experts/programmer");
    assert_eq!(with_experts("build it @experts/planner", &chosen), "build it @experts/planner\n@experts/programmer");
    assert_eq!(with_experts("hi", &[]), "hi");
}

#[test]
fn the_skills_expert_names_the_skills_and_where_new_ones_go() {
    // the first step no longer names skills: that is the skills expert's
    assert!(!format!("{:?}", areas_request("x", None, &[])).contains("SKILLS"));
    let answers = vec![("Which OS?".to_string(), "Linux".to_string())];
    let r = format!("{:?}", skills_request("make a tool", &answers, "- shell-scripts: writing sh\n"));
    assert!(r.contains("You are the skills expert") && r.contains("- shell-scripts: writing sh") && r.contains("Which OS? -> Linux") && r.contains("SKILL: name | project") && r.contains("SKILLS: none"), "{}", r);
    assert!(format!("{:?}", skills_request("x", &[], "")).contains("(none)"));
    let t = "SKILL: area-one | project\n- SKILL: Area-Two | global\nSKILL: shell-scripts | saved\nSKILL: bad name! | project\nSKILL: area-one | global";
    let got = parse_skills(t);
    let pairs: Vec<(&str, bool)> = got.iter().map(|s| (s.name.as_str(), s.project)).collect();
    assert_eq!(pairs, vec![("area-one", true), ("area-two", false), ("shell-scripts", false), ("bad", true)]);
    assert!(parse_skills("SKILLS: none").is_empty());
    // the old one-line form still reads, as every project
    let got = parse_skills("SKILLS: a-one, b-two");
    assert_eq!(got.iter().map(|s| (s.name.as_str(), s.project)).collect::<Vec<_>>(), vec![("a-one", false), ("b-two", false)]);
    let names = vec!["area-one".to_string()];
    assert_eq!(with_skills("build it", &names), "build it\n@skill/area-one");
    assert_eq!(with_skills("build it @skill/area-one", &names), "build it @skill/area-one");
}

#[test]
fn a_later_round_asks_only_what_is_new() {
    let r = format!("{:?}", more_areas_request("make a tool", &["system: which OS".to_string()], &[("Which OS?".into(), "Linux".into())], 2, &[]));
    assert!(r.contains("round 2 of at most 3") && r.contains("- system: which OS") && r.contains("Which OS? -> Linux") && r.contains("answer only: ENOUGH") && r.contains("never one the answers already settle") && r.contains("You are the questions expert"), "{}", r);
    assert!(parse_questions("ENOUGH").is_empty());
    let asked = vec![Question { text: "Which OS?".into(), options: vec![], recommended: None }];
    let got = parse_questions("Q: which  os?\nA: x\n\nQ: Which shell?\nA: bash\nB: zsh\n\nQ: Which shell?\nA: sh");
    let new = new_questions(&asked, got);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].text, "Which shell?");
    // the first round works out the field first
    let r = format!("{:?}", areas_request("make a tool", None, &[]));
    assert!(r.contains("which field it belongs to") && r.contains("not from a fixed list"), "{}", r);
}

#[test]
fn the_areas_are_read_and_turned_into_a_questions_request() {
    let t = "EXPERTS: planner\nAREA: layout: where each part lives\n**AREA:** libraries: which ones\narea: layout: where each part lives\nAREA:\nnot an area";
    assert_eq!(parse_areas(t), vec!["layout: where each part lives", "libraries: which ones"]);
    assert!(parse_areas("NONE").is_empty());
    let many: String = (0..30).map(|i| format!("AREA: a{}: x\n", i)).collect();
    assert_eq!(parse_areas(&many).len(), MAX_AREAS);
    // the advisor's request holds the message and every area; a later one also what was asked and answered
    let areas = vec!["layout: where each part lives".to_string()];
    let r = format!("{:?}", area_questions_request("make a tool", &areas, &[], &[]));
    assert!(r.contains("make a tool") && r.contains("- layout: where each part lives") && r.contains("Q: the question") && !r.contains("Asked already"), "{}", r);
    // no count of options is shown or implied: it follows the question, combinations included
    assert!(r.contains("The number of options follows the question") && r.contains("combinations") && !r.contains("C: third option"), "{}", r);
    // an optional feature is its own yes/no question, never bundled into an option
    assert!(r.contains("Never put two features, parts or extras together in one option") && r.contains("one per feature, with exactly two options, yes and no"), "{}", r);
    let r = format!("{:?}", area_questions_request("make a tool", &areas, &[("Which OS?".into(), "Linux".into())], &[]));
    assert!(r.contains("Asked already") && r.contains("Which OS? -> Linux") && r.contains("never ask one of these again"), "{}", r);
}

#[test]
fn the_recommended_option_is_marked_read_and_taken_by_an_empty_line() {
    let qs = parse_questions("Q: Which input?\nA: touch\nB: keyboard and mouse (Recommended)\nC: gamepad (recommended)\n\nQ: Sound?\nA: Yes [Recommended]\nB: No\n\nQ: Name?");
    assert_eq!(qs[0].options, vec!["touch", "keyboard and mouse", "gamepad"]);
    assert_eq!(qs[0].recommended, Some(1)); // only the first mark counts
    assert_eq!((qs[1].options[0].as_str(), qs[1].recommended), ("Yes", Some(0)));
    assert_eq!(qs[2].recommended, None);
    assert_eq!(answer_of(&qs[0], ""), "keyboard and mouse");
    assert_eq!(answer_of(&qs[0], "a"), "touch");
    assert_eq!(answer_of(&qs[2], ""), "");
    // a word that only looks like it stays
    assert_eq!(parse_questions("Q: x\nA: not recommended here")[0].options, vec!["not recommended here"]);
    let r = format!("{:?}", area_questions_request("make a tool", &["a: b".to_string()], &[], &[]));
    assert!(r.contains("end that option with (Recommended)") && r.contains("at most one per question"), "{}", r);
}

#[test]
fn a_rewrite_without_the_answers_is_caught_and_the_answers_kept() {
    let a = vec![("Which language?".to_string(), "Rust".to_string())];
    assert!(answers_left_out("make a tool\n\nExperts: @experts/planner @experts/programmer\n@skill/x", "make a tool", &a));
    assert!(answers_left_out("Make a tool.", "make a tool", &a));
    assert!(!answers_left_out("Make a command line tool written in Rust for my own use.", "make a tool", &a));
    assert!(!answers_left_out("make a tool", "make a tool", &[])); // no answers: nothing to lose
    assert_eq!(with_answers("make a tool ", &a), "make a tool\n\nMy answers to the advisor's questions:\n- Which language? Rust");
    // the prompt expert is told every answer counts, the recommended ones too
    assert!(hurairah::experts::ADVISOR_PROMPT.contains("took the one marked as recommended") && !hurairah::experts::ADVISOR_PROMPT.contains("as short as it can be"));
}

#[test]
fn the_layers_have_their_own_requests_and_none_is_told_apart() {
    let r = format!("{:?}", areas_request("make a page in html", None, &[]));
    assert!(r.contains("builder's layer") && r.contains("naming a format or a platform does not settle the languages, libraries or layout") && r.contains("LAYER: none") && r.contains("answer only: NONE"), "{}", r);
    let r = format!("{:?}", use_areas_request("make a page", &[("Which language?".into(), "JavaScript".into())], &[]));
    assert!(r.contains("areas of the user's layer") && r.contains("Which language? -> JavaScript") && !r.contains("answer only: NONE"), "{}", r);
    assert!(says_none("NONE") && says_none("EXPERTS: none\nNONE") && says_none("**NONE**"));
    assert!(!says_none("LAYER: none") && !says_none("AREA: a: b") && !says_none("NONE\nAREA: a: b"));
}

#[test]
fn what_the_message_settles_is_never_asked_again_and_what_goes_with_it_is() {
    let r = format!("{:?}", areas_request("make a page in a markup language", None, &[]));
    assert!(r.contains("SETTLED: one thing the message already fixes") && r.contains("WITH: the short name of something that must be chosen together") && r.contains("settling one part leaves the parts that go with it open"), "{}", r);
    let t = "EXPERTS: planner\nSETTLED: the markup language named\nSETTLED: none\nWITH: styling: which styling language goes with it\nAREA: layout: files and folders\nWITH: none";
    assert_eq!(parse_settled(t), vec!["the markup language named"]);
    // a WITH line is an area, first
    assert_eq!(parse_areas(t), vec!["styling: which styling language goes with it", "layout: files and folders"]);
    let settled = vec!["the markup language named".to_string()];
    let r = format!("{:?}", area_questions_request("x", &["layout: files".to_string()], &[], &settled));
    assert!(r.contains("Already settled by the message itself") && r.contains("- the markup language named") && r.contains("never offer an option that puts something else in their place"), "{}", r);
    assert!(!format!("{:?}", area_questions_request("x", &[], &[], &[])).contains("Already settled"));
    assert!(format!("{:?}", use_areas_request("x", &[], &settled)).contains("- the markup language named"));
    assert!(format!("{:?}", more_areas_request("x", &[], &[], 2, &settled)).contains("- the markup language named"));
}

#[test]
fn the_programmer_never_comes_without_the_planner() {
    let names = ["programmer", "planner", "skills"];
    assert_eq!(parse_experts("EXPERTS: programmer\nNONE", &names), vec!["planner", "programmer"]);
    assert_eq!(parse_experts("EXPERTS: programmer, planner", &names), vec!["programmer", "planner"]);
    assert_eq!(parse_experts("EXPERTS: programmer", &["programmer"]), vec!["programmer"]); // no planner offered
    assert!(parse_experts("EXPERTS: none", &names).is_empty());
}

#[test]
fn the_gate_leans_to_asking() {
    let r = format!("{:?}", areas_request("make a thing", None, &[]));
    assert!(r.contains("When you are unsure, it is not clear") && r.contains("every choice the work needs is made in the message itself"), "{}", r);
    let r = format!("{:?}", recheck_request("make a thing", &[]));
    assert!(r.contains("A first reading said") && r.contains("answer only: CLEAR") && !r.contains("answer only: NONE") && r.contains("builder's layer"), "{}", r);
    assert!(says_clear("CLEAR") && says_clear("EXPERTS: none\nCLEAR.") && !says_clear("NONE") && !says_clear("CLEAR\nAREA: a: b"));
}
