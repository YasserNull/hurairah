// @jasosa's pure parts: whether an answer is right, the thinking by step, the judge's answer.
use hurairah::json;
use hurairah::learn::server::parse_trace;
use hurairah::learn::spy;

#[test]
fn right_answers_are_found_in_any_case_and_spacing() {
    assert!(spy::right("His name is  Down.", "down"));
    assert!(spy::right("اسمه تحت", "تحت"));
    assert!(!spy::right("We cannot know.", "Down"));
    assert!(!spy::right("anything", "  "));
}

#[test]
fn thinking_by_step_starts_a_line_at_each_sentence() {
    let v = json::parse(r#"{"trace":"t1","exact":true,"think_end":4,"steps":[
        {"step":0,"part":"think","text":"Four"},{"step":1,"part":"think","text":" sons. "},
        {"step":2,"part":"think","text":"Three names"},{"step":3,"part":"think","text":" given.\n"},
        {"step":4,"part":"think","text":"</think>"},{"step":5,"part":"answer","text":"No."}]}"#).unwrap();
    let t = spy::steps_text(&parse_trace(&v).unwrap());
    assert_eq!(t, "[0] Four sons.\n[2] Three names given.\n[4] (the end of the thinking: a note here goes in just before the answer)\n");
    // no thinking at all
    let v = json::parse(r#"{"trace":"t2","think_end":0,"steps":[{"step":0,"part":"answer","text":"No."}]}"#).unwrap();
    assert_eq!(spy::steps_text(&parse_trace(&v).unwrap()), "(no thinking)\n");
}

#[test]
fn only_yes_from_the_judge_refuses_a_note() {
    assert!(spy::parse_leak("YES, it names it"));
    assert!(spy::parse_leak("**Yes**"));
    assert!(!spy::parse_leak("NO"));
    assert!(!spy::parse_leak("I am not sure"));
    let m = format!("{:?}", spy::leak_request("a hint", "Down"));
    assert!(m.contains("The right answer: Down") && m.contains("The note: a hint"), "{}", m);
}
