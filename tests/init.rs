use hurairah::init::{self, add_answers, diff, diff_view, init_arg, InitArg, MARKER};

#[test]
fn init_arguments() {
    assert_eq!(init_arg(""), InitArg::Run);
    assert_eq!(init_arg(" again "), InitArg::Again);
    assert_eq!(init_arg("status"), InitArg::Status);
    assert_eq!(init_arg("apply"), InitArg::Apply);
    assert_eq!(init_arg("off"), InitArg::On(false));
    assert_eq!(init_arg("x y"), InitArg::Bad("x y".into()));
}

#[test]
fn line_diff() {
    let d = diff("a\nb\nc\n", "a\nB\nc\nd\n");
    assert_eq!(d, vec!["  a", "- b", "+ B", "  c", "+ d"]);
    assert_eq!(diff("", "x"), vec!["+ x"]);
    assert_eq!(diff("x", ""), vec!["- x"]);
    // long runs of same lines fold into "…"
    let old: String = (0..20).map(|i| format!("l{}\n", i)).collect();
    let new = old.replace("l10\n", "L10\n");
    let v = diff_view(&diff(&old, &new));
    assert_eq!(v, vec!["  …", "  l8", "  l9", "- l10", "+ L10", "  l11", "  l12", "  …"]);
}

#[test]
fn the_marker_says_who_wrote_agents_md() {
    let ours = format!("{}\n# X\n", MARKER);
    assert!(init::is_ours(&ours));
    assert!(!init::is_ours("# X\n"));
    assert_eq!(init::without_marker(&ours), "# X\n");
    assert_eq!(init::without_marker("# Y"), "# Y");
}

#[test]
fn answers_go_at_the_end_of_the_notes() {
    let a = vec![("GUI?".to_string(), "no".to_string()), ("Version?".to_string(), "  ".to_string())];
    assert_eq!(add_answers("main.rs starts it", &a), "main.rs starts it\nFrom the user:\n- GUI? → no");
    assert_eq!(add_answers("n", &[("q".into(), String::new())]), "n");
    let long = add_answers(&"x".repeat(1190), &a);
    assert!(long.chars().count() <= hurairah::project::NOTES_MAX);
}
