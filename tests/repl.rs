use hurairah::api::{Delta, Stats};
use hurairah::repl::{choice_key, choice_rows, RUN_CHOICES, CHECK_CHOICES, notes_desc, mention_menu, todo_line, menu_with, resume_menu, selected, command, live_line, menu, stats_line, status_line, Clock, ModelLive, research_arg, switch_desc, Command, Edit, Editor, Item, ResearchArg};
use hurairah::settings::{CommandMode, Switches};
use hurairah::term::Key;

fn levels() -> Vec<String> {
    ["none", "low", "medium", "high"].iter().map(|s| s.to_string()).collect()
}

fn texts(v: &[Item]) -> Vec<&str> {
    v.iter().map(|i| i.text.as_str()).collect()
}

#[test]
fn menu_lists_commands() {
    assert_eq!(texts(&menu("/", &levels(), None, true)), vec!["/effort", "/thinking", "/auto-scroll", "/search", "/command", "/approval", "/research", "/todo", "/steps", "/fission", "/tests", "/code-reviewer", "/edit-only", "/calls", "/continue", "/compact", "/auto-compact", "/web", "/stall", "/raw", "/experts", "/skills", "/advisor", "/jasosa", "/notes", "/learn", "/init", "/resume", "/clear", "/new", "/exit"]);
    // no levels: /effort is still listed, but grey and cannot be taken
    let m = menu("/", &[], None, true);
    assert_eq!(texts(&m), vec!["/effort", "/thinking", "/auto-scroll", "/search", "/command", "/approval", "/research", "/todo", "/steps", "/fission", "/tests", "/code-reviewer", "/edit-only", "/calls", "/continue", "/compact", "/auto-compact", "/web", "/stall", "/raw", "/experts", "/skills", "/advisor", "/jasosa", "/notes", "/learn", "/init", "/resume", "/clear", "/new", "/exit"]);
    assert!(!m[0].enabled && m[1].enabled);
    assert_eq!(texts(&menu("/e", &levels(), None, true)), vec!["/effort", "/edit-only", "/experts", "/exit"]);
    assert_eq!(texts(&menu("/ex", &levels(), None, true)), vec!["/experts", "/exit"]);
    assert!(menu("hello /", &levels(), None, true).is_empty());
    assert!(menu("/new x", &levels(), None, true).is_empty());
    assert!(menu("/zzz", &levels(), None, true).is_empty());
    // /thinking says what Enter will do, and runs at once
    let m = menu("/thinking", &levels(), None, true);
    assert!(m[0].desc.contains("shown") && m[0].submit);
    assert!(menu("/thinking", &levels(), None, false)[0].desc.contains("hidden"));
}

#[test]
fn menu_lists_levels() {
    let m = menu("/effort ", &levels(), Some("high"), true);
    assert_eq!(texts(&m), vec!["/effort none", "/effort low", "/effort medium", "/effort high", "/effort auto"]);
    assert_eq!(m[3].desc, "current");
    assert_eq!(texts(&menu("/effort m", &levels(), None, true)), vec!["/effort medium"]);
    assert!(menu("/effort ", &[], None, true).is_empty());
    // the old name still completes
    assert_eq!(texts(&menu("/think m", &levels(), None, true)), vec!["/think medium"]);
    assert_eq!(texts(&menu("/thinking o", &levels(), None, true)), vec!["/thinking on", "/thinking off"]);
}

#[test]
fn commands() {
    assert_eq!(command("/calls"), Some(Command::Calls(None)));
    assert_eq!(command("/calls 40"), Some(Command::Calls(Some(40))));
    assert_eq!(command("/calls 0"), Some(Command::Unknown("/calls 0".into())));
    assert_eq!(command("/compact"), Some(Command::Compact));
    assert_eq!(command("/compact now"), Some(Command::Unknown("/compact now".into())));
    assert_eq!(command("/auto-compact"), Some(Command::AutoCompact(None)));
    assert_eq!(command("/auto-compact off"), Some(Command::AutoCompact(Some(0))));
    assert_eq!(command("/auto-compact on"), Some(Command::AutoCompact(Some(75))));
    assert_eq!(command("/auto-compact 85"), Some(Command::AutoCompact(Some(85))));
    assert_eq!(command("/auto-compact 5"), Some(Command::Unknown("/auto-compact 5".into())));
    assert_eq!(command("/code-reviewer"), Some(Command::Review(None)));
    assert_eq!(command("/fission"), Some(Command::Fission(None)));
    assert_eq!(command("/fission on"), Some(Command::Fission(Some(true))));
    assert_eq!(command("/fission maybe"), Some(Command::Unknown("/fission maybe".into())));
    assert_eq!(command("/code-reviewer off"), Some(Command::Review(Some(false))));
    assert_eq!(command("/code-reviewer maybe"), Some(Command::Unknown("/code-reviewer maybe".into())));
    assert_eq!(command("/effort high"), Some(Command::Effort(Some("high".into()))));
    assert_eq!(command("/think high"), Some(Command::Effort(Some("high".into()))));
    assert_eq!(command(" /effort "), Some(Command::Effort(None)));
    assert_eq!(command("/thinking"), Some(Command::Thinking(None)));
    assert_eq!(command("/thinking off"), Some(Command::Thinking(Some(false))));
    assert_eq!(command("/thinking show"), Some(Command::Thinking(Some(true))));
    assert_eq!(command("/thinking maybe"), Some(Command::Unknown("/thinking maybe".into())));
    assert_eq!(command("/new"), Some(Command::New));
    assert_eq!(command("/quit"), Some(Command::Exit));
    assert_eq!(command("/x"), Some(Command::Unknown("/x".into())));
    assert_eq!(command("hi /new"), None);
}

fn typed(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.key(Key::Char(c), &[]);
    }
}

#[test]
fn editor_basics() {
    let mut ed = Editor::default();
    typed(&mut ed, "مرحبا يا");
    ed.key(Key::Backspace, &[]);
    assert_eq!(ed.buf, "مرحبا ي");
    ed.key(Key::CtrlW, &[]);
    assert_eq!(ed.buf, "مرحبا ");
    assert_eq!(ed.key(Key::Cr, &[]), Edit::Submit("مرحبا ".into()));
    assert_eq!(ed.buf, "");
    assert_eq!(ed.key(Key::Cr, &[]), Edit::Changed); // empty line: nothing sent
    assert_eq!(ed.key(Key::CtrlC, &[]), Edit::Interrupt);
    typed(&mut ed, "x");
    assert_eq!(ed.key(Key::CtrlD, &[]), Edit::Nothing); // only quits on an empty line
    assert_eq!(ed.key(Key::CtrlC, &[]), Edit::Changed);
    assert_eq!(ed.key(Key::CtrlD, &[]), Edit::Exit);
}

#[test]
fn editor_paste_keeps_newlines() {
    let mut ed = Editor::default();
    ed.key(Key::PasteStart, &[]);
    typed(&mut ed, "a");
    ed.key(Key::Cr, &[]);
    ed.key(Key::Lf, &[]); // \r\n is one newline
    typed(&mut ed, "b");
    ed.key(Key::Lf, &[]);
    ed.key(Key::Lf, &[]);
    ed.key(Key::PasteEnd, &[]);
    assert_eq!(ed.buf, "a\nb\n\n");
    assert_eq!(ed.key(Key::Cr, &[]), Edit::Submit("a\nb\n\n".into()));
}

#[test]
fn editor_menu_pick() {
    let lv = levels();
    let mut ed = Editor::default();
    typed(&mut ed, "/");
    let m = menu(&ed.buf, &lv, None, true);
    assert_eq!(ed.key(Key::Down, &m), Edit::Changed);
    assert_eq!(ed.sel, 1);
    assert_eq!(ed.key(Key::Up, &m), Edit::Changed);
    assert_eq!(ed.key(Key::Up, &m), Edit::Changed); // wraps to the last
    assert_eq!(ed.sel, m.len() - 1);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Submit("/exit".into()));

    // /effort needs a level: Enter fills the line, then the levels show
    typed(&mut ed, "/ef");
    let m = menu(&ed.buf, &lv, None, true);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Changed);
    assert_eq!(ed.buf, "/effort ");
    typed(&mut ed, "h");
    let m = menu(&ed.buf, &lv, None, true);
    assert_eq!(ed.key(Key::Tab, &m), Edit::Changed);
    assert_eq!(ed.buf, "/effort high");
    let m = menu(&ed.buf, &lv, None, true);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Submit("/effort high".into()));

    // /thinking runs at once
    typed(&mut ed, "/thin");
    let m = menu(&ed.buf, &lv, None, true);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Submit("/thinking".into()));
}

#[test]
fn research_command() {
    // /research only turns research on or off; a question after it is kept to show a hint
    assert_eq!(command("/research"), Some(Command::Research(ResearchArg::Set(None))));
    assert_eq!(command("/research on"), Some(Command::Research(ResearchArg::Set(Some(true)))));
    assert_eq!(command("/research off"), Some(Command::Research(ResearchArg::Set(Some(false)))));
    assert_eq!(command("/research  how does  the borrow checker work? "), Some(Command::Research(ResearchArg::Text("how does  the borrow checker work?".into()))));
    assert_eq!(research_arg("  what is llm?  "), ResearchArg::Text("what is llm?".into()));
    assert_eq!(texts(&menu("/re", &[], None, true)), vec!["/research", "/resume"]);
    assert!(menu("/re", &[], None, true)[0].submit); // a switch: Enter runs it
}

#[test]
fn switch_commands() {
    assert_eq!(command("/search"), Some(Command::Search(None)));
    assert_eq!(command("/search on"), Some(Command::Search(Some(true))));
    assert_eq!(command("/search off"), Some(Command::Search(Some(false))));
    assert!(matches!(command("/search maybe"), Some(Command::Unknown(_))));
    assert_eq!(command("/todo off"), Some(Command::Todo(Some(false))));
    assert_eq!(command("/todo"), Some(Command::Todo(None)));
    assert_eq!(command("/command"), Some(Command::Cmd(None)));
    assert_eq!(command("/command on"), Some(Command::Cmd(Some(CommandMode::Ask))));
    assert_eq!(command("/command auto"), Some(Command::Cmd(Some(CommandMode::Auto))));
    assert_eq!(command("/command off"), Some(Command::Cmd(Some(CommandMode::Off))));
    assert!(matches!(command("/command now"), Some(Command::Unknown(_))));
    assert_eq!(command("/experts off"), Some(Command::Experts(Some(false))));
    assert_eq!(command("/advisor on"), Some(Command::Advisor(Some(true))));
    assert_eq!(command("/advisor"), Some(Command::Advisor(None)));
    assert!(matches!(command("/advisor x"), Some(Command::Unknown(_))));
    assert_eq!(command("/jasosa"), Some(Command::Jasosa(None)));
    assert_eq!(command("/jasosa off"), Some(Command::Jasosa(Some(false))));
    assert!(matches!(command("/jasosa maybe"), Some(Command::Unknown(_))));
    assert_eq!(command("/approval"), Some(Command::Approval(None)));
    assert_eq!(command("/approval on"), Some(Command::Approval(Some(true))));
    assert_eq!(command("/approval off"), Some(Command::Approval(Some(false))));
    assert!(matches!(command("/approval auto"), Some(Command::Unknown(_))));
    // each switch's menu line says its state and what Enter does
    let mut sw = Switches::default();
    assert_eq!(switch_desc("/search", &sw).unwrap(), "web search is on, enter turns it off");
    sw.todo = false;
    assert_eq!(switch_desc("/todo", &sw).unwrap(), "the to-do list is off, enter turns it on");
    assert!(switch_desc("/command", &sw).unwrap().contains("asks before each"));
    sw.command = CommandMode::Off;
    assert!(switch_desc("/command", &sw).unwrap().starts_with("running commands is off"));
    assert_eq!(switch_desc("/notes", &sw), None);
}

#[test]
fn switches_file() {
    // defaults: everything on, commands asked
    let d = Switches::parse("");
    assert_eq!(
        d,
        Switches { search: true, command: CommandMode::Ask, research: true, todo: true, learn: true, learn_text: true, learn_notes: true, learn_facts: true, project: true, approval: true, jasosa: true, jasosa_here: false, map_here: false, advisor: true, experts: true, skills: true, raw: false, steps: true, fission: true, tests: true, review: true, edit_only: true, calls: 24, cont: CommandMode::Ask, compact: 75, stall: 180, thinking: true, auto_scroll: true, notes: true, effort: String::new() }
    );
    let s = Switches::parse("search off\ncommand auto\nresearch off\ntodo off\nlearn off\nlearn text off\nlearn notes off\nproject off\napproval on\njasosa off\nadvisor on\nskills off\n");
    assert_eq!(
        s,
        Switches { search: false, command: CommandMode::Auto, research: false, todo: false, learn: false, learn_text: false, learn_notes: false, learn_facts: true, project: false, approval: true, jasosa: false, jasosa_here: false, map_here: false, advisor: true, experts: true, skills: false, raw: false, steps: true, fission: true, tests: true, review: true, edit_only: true, calls: 24, cont: CommandMode::Ask, compact: 75, stall: 180, thinking: true, auto_scroll: true, notes: true, effort: String::new() }
    );
    // the calls for one turn: 1 to 200, anything else keeps the default
    assert_eq!(Switches::parse("calls 50\n").calls, 50);
    assert_eq!(Switches::parse("calls 0\n").calls, 24);
    assert_eq!(Switches::parse("calls 201\n").calls, 24);
    assert_eq!(Switches::parse("calls many\n").calls, 24);
    let c = Switches { calls: 7, ..d.clone() };
    assert_eq!(Switches::parse(&c.text()), c);
    // /continue: ask by default, kept between runs
    assert_eq!(Switches::parse("continue auto\n").cont, CommandMode::Auto);
    assert_eq!(Switches::parse("continue off\n").cont, CommandMode::Off);
    assert_eq!(Switches::parse("continue maybe\n").cont, CommandMode::Ask);
    assert_eq!(Switches::parse(&Switches { cont: CommandMode::Auto, ..d.clone() }.text()).cont, CommandMode::Auto);
    // /auto-compact: 75% by default, off, or 30 to 95, kept between runs
    assert_eq!(d.compact, 75);
    assert_eq!(Switches::parse("auto-compact off\n").compact, 0);
    assert_eq!(Switches::parse("auto-compact 60\n").compact, 60);
    assert_eq!(Switches::parse("auto-compact 99\n").compact, 75);
    for p in [0u8, 80] {
        let ac = Switches { compact: p, ..d.clone() };
        assert_eq!(Switches::parse(&ac.text()), ac);
    }
    // /stall: seconds a silent server may take, 0 (never) or 5 to 3600, kept between runs
    assert_eq!(Switches::parse("stall 0\n").stall, 0);
    assert_eq!(Switches::parse("stall 3\n").stall, 180);
    let st = Switches { stall: 60, ..d.clone() };
    assert_eq!(Switches::parse(&st.text()), st);
    // the code reviewer: on by default, kept between runs
    assert!(!Switches::parse("code-reviewer off\n").review);
    let o = Switches { review: false, ..d.clone() };
    assert_eq!(Switches::parse(&o.text()), o);
    // /thinking, /auto-scroll, /notes and /effort are kept too
    let v = Switches { thinking: false, auto_scroll: false, notes: false, effort: "high".into(), ..d.clone() };
    assert_eq!(Switches::parse(&v.text()), v);
    assert_eq!(Switches::parse("effort default\n").effort, "");
    assert!(d.text().contains("effort default\n"));
    // every switch is on by default (the advisor, auto approval and fission too); /raw is a way of showing, off
    assert!(d.fission && d.advisor && d.approval && !d.raw);
    // a saved off still wins over the default
    assert!(!Switches::parse("fission off\n").fission && !Switches::parse("approval off\n").approval && !Switches::parse("advisor off\n").advisor);
    let f = Switches { fission: false, ..d.clone() };
    assert_eq!(Switches::parse(&f.text()), f);
    // the two learn layers are apart from the main switch
    let l = Switches::parse("learn notes off\n");
    assert!(l.learn && l.learn_text && !l.learn_notes && l.learn_facts);
    let lf = Switches::parse("learn facts off\n");
    assert!(lf.learn && lf.learn_notes && !lf.learn_facts);
    assert_eq!(Switches::parse(&lf.text()), lf);
    assert_eq!(Switches::parse("learn text maybe\nlearn\n"), d);
    assert_eq!(Switches::parse(&s.text()), s);
    // a bad line or value keeps the default
    assert_eq!(Switches::parse("search maybe\nnoise\ncommand\n"), d);
    let dir = std::env::temp_dir().join(format!("hurairah-settings-{}", std::process::id()));
    let f = dir.join("settings");
    assert_eq!(Switches::load(&f), d); // no file
    s.save(&f).unwrap();
    assert_eq!(Switches::load(&f), s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn chat_commands() {
    assert_eq!(command("/clear"), Some(Command::Clear));
    assert_eq!(command("/resume"), Some(Command::Resume(None)));
    assert_eq!(command("/resume 2"), Some(Command::Resume(Some("2".into()))));
    // /resume's menu lists saved chats, not research
    let chats = vec![("rust lifetimes".to_string(), "5m ago".to_string()), ("termux keys".to_string(), "2d ago".to_string())];
    let m = resume_menu("/resume ", &chats).unwrap();
    assert_eq!(texts(&m), vec!["/resume 1", "/resume 2"]);
    assert!(m[1].desc.starts_with("termux keys · 2d ago") && m[1].submit);
    // typing narrows it by number or by words of the title
    assert_eq!(texts(&resume_menu("/resume term", &chats).unwrap()), vec!["/resume 2"]);
    assert_eq!(texts(&resume_menu("/resume 1", &chats).unwrap()), vec!["/resume 1"]);
    assert!(resume_menu("/resum", &chats).is_none());
}

#[test]
fn live_line_while_waiting_and_thinking() {
    assert_eq!(live_line(0.4, false, false, 0, None).unwrap(), "· waiting for the model · 0.4s");
    // progress counts only what is really read: the cached part is left out
    assert_eq!(live_line(1.25, false, false, 0, Some((2500, 4000, 1000))).unwrap(), "· reading the prompt 1500/3000 tokens (50%) · 1.2s");
    assert_eq!(live_line(2.0, false, false, 0, Some((10, 10, 10))).unwrap(), "· waiting for the model · 2.0s");
    // thinking with /thinking off: counted, even after other output
    assert_eq!(live_line(3.0, true, true, 42, None).unwrap(), "· thinking · ~42 tokens · 3.0s");
    // text streaming: the text shows it moving
    assert_eq!(live_line(3.0, true, false, 42, None), None);
}

#[test]
fn stats_line_from_the_server_and_from_the_clock() {
    let ck = Clock { first: Some(1.6), writing: Some(1.2), total: 2.8, chunks: 38, think_chunks: 16 };
    // PolyStrata and llama-server: everything from usage and timings
    let st = Stats { prompt: Some(3200), cached: Some(200), prompt_ms: Some(1500.0), read_per_s: Some(2000.0), tokens: Some(22), write_ms: Some(1100.0), write_per_s: Some(20.0), ..Default::default() };
    assert_eq!(
        stats_line(&st, Some(32768), &ck, Some("stop")),
        "read 3000 tok at 2000 tok/s (+200 cached) · wrote 22 tok at 20.0 tok/s (~16 thinking) · context 3222/32768 (9%) · 2.8s"
    );
    // times without speeds: speed from the times
    let st = Stats { prompt: Some(100), prompt_ms: Some(50.0), tokens: Some(10), write_ms: Some(500.0), ..Default::default() };
    assert_eq!(stats_line(&st, None, &Clock { total: 1.0, ..Default::default() }, Some("length")), "read 100 tok at 2000 tok/s · wrote 10 tok at 20.0 tok/s · context 110 · cut at the token limit · 1.0s");
    // nothing from the server: this side's clock and piece count, marked ~
    assert_eq!(
        stats_line(&Stats::default(), None, &ck, None),
        "wrote ~38 tok at ~31.7 tok/s (~16 thinking) · 2.8s"
    );
    // usage only: read speed from the time to the first piece
    let st = Stats { prompt: Some(800), tokens: Some(12), ..Default::default() };
    assert_eq!(stats_line(&st, Some(1000), &ck, None), "read 800 tok at ~500 tok/s · wrote 12 tok at ~10.0 tok/s (~16 thinking) · context 812/1000 (81%) · 2.8s");
}

#[test]
fn research_model_part_follows_each_step() {
    let mut m = ModelLive::default();
    assert_eq!(m.part(), "");
    m.on("extract", &Delta::Progress { processed: 1200, total: 4200, cache: 200, ms: 500 });
    assert!(m.part().starts_with("model extract: reading 1000/4000 tok · "), "{}", m.part());
    m.on("extract", &Delta::Reasoning("a".into()));
    m.on("extract", &Delta::Reasoning("b".into()));
    assert!(m.part().starts_with("model extract: thinking ~2 tok"), "{}", m.part());
    m.on("extract", &Delta::Content("{".into()));
    assert!(m.part().starts_with("model extract: writing ~1 tok"), "{}", m.part());
    let stats = Stats { prompt: Some(4200), cached: Some(200), read_per_s: Some(2000.0), tokens: Some(30), write_per_s: Some(25.0), ..Default::default() };
    m.on("extract", &Delta::Done { finish: Some("stop".into()), stats });
    // between steps: the last step's speeds
    assert_eq!(m.part(), "read 2000 tok/s · write 25.0 tok/s");
    // a new step starts fresh, totals add up
    m.on("rank", &Delta::Content("x".into()));
    assert!(m.part().starts_with("model rank: writing ~1 tok"));
    m.on("rank", &Delta::Done { finish: None, stats: Stats { prompt: Some(500), tokens: Some(5), ..Default::default() } });
    assert_eq!(m.totals(), "model: 2 steps · read 4500 tok (+200 cached, 4%) · wrote 35 tok");
    assert_eq!(m.part(), "");
}

#[test]
fn status_line_keeps_the_model_part() {
    assert_eq!(status_line("[0:05] reading", "model extract: thinking ~4 tok · 2s", 80), "[0:05] reading │ model extract: thinking ~4 tok · 2s");
    assert_eq!(status_line("[0:05] reading 1/3 · \"a long title\" · notes 2", "model x: waiting · 1s", 40), "[0:05] reading … │ model x: waiting · 1s");
    assert_eq!(status_line("", "model x: waiting · 1s", 40), "model x: waiting · 1s");
    assert_eq!(status_line("abcdef", "", 4), "abc…");
    assert_eq!(status_line("status", "a very long model part here", 20).chars().count(), 20);
}

#[test]
fn model_text_comes_out_a_line_at_a_time() {
    let mut buf = String::from("{\"facts\":[\n  {\"quote\":\"a");
    assert_eq!(hurairah::repl::take_lines(&mut buf, 40), vec!["{\"facts\":["]);
    assert_eq!(buf, "  {\"quote\":\"a"); // the rest waits for its end
    // a long line is cut at a space before the end comes
    let mut buf = String::from("one two three four five six");
    assert_eq!(hurairah::repl::take_lines(&mut buf, 10), vec!["one two", "three", "four five"]);
    assert_eq!(buf, "six");
}

#[test]
fn a_grey_item_cannot_be_chosen() {
    let m = menu("/", &[], None, true);
    let mut ed = Editor::default();
    ed.buf = "/".into();
    // the selection starts on the first item that can be taken
    assert_eq!(selected(&m, ed.sel), Some(1));
    // up from there goes round to the last, passing over /effort
    assert_eq!(ed.key(Key::Up, &m), Edit::Changed);
    assert_eq!(selected(&m, ed.sel), Some(m.len() - 1));
    assert_eq!(ed.key(Key::Down, &m), Edit::Changed);
    assert_eq!(selected(&m, ed.sel), Some(1));
    // only /effort left: Enter runs it, and it says the model has no levels
    let m = menu("/eff", &[], None, true);
    assert_eq!(m.len(), 1);
    assert_eq!(selected(&m, 0), None);
    let mut ed = Editor::default();
    ed.buf = "/eff".into();
    assert_eq!(ed.key(Key::Tab, &m), Edit::Nothing);
    assert_eq!(ed.key(Key::Down, &m), Edit::Nothing);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Submit("/effort".into()));
}

#[test]
fn auto_scroll_command() {
    assert_eq!(command("/auto-scroll"), Some(Command::AutoScroll(None)));
    assert_eq!(command("/auto-scroll off"), Some(Command::AutoScroll(Some(false))));
    assert_eq!(command("/auto-scroll on"), Some(Command::AutoScroll(Some(true))));
    assert_eq!(command("/auto-scroll maybe"), Some(Command::Unknown("/auto-scroll maybe".into())));
    // on by default; the menu says what Enter will do
    assert!(menu("/auto", &[], None, true)[0].desc.contains("is on"));
    assert!(menu_with("/auto", &[], None, true, false)[0].desc.contains("is off"));
    assert_eq!(texts(&menu("/auto-scroll o", &[], None, true)), vec!["/auto-scroll on", "/auto-scroll off"]);
}

#[test]
fn at_menu_lists_mentions() {
    // "@" at the start of a word shows the tools that can be named
    assert_eq!(texts(&menu("@", &levels(), None, true)), vec!["@search", "@command", "@research", "@jasosa", "@learn", "@experts/programmer", "@experts/planner"]);
    assert_eq!(texts(&menu("@s", &levels(), None, true)), vec!["@search"]);
    let m = menu("Hello , @re", &levels(), None, true);
    assert_eq!(texts(&m), vec!["@research"]);
    assert_eq!(m[0].before, "Hello , ");
    assert!(!m[0].submit); // taking it leaves room for the question
    assert!(menu("Hello , @x", &levels(), None, true).is_empty());
    // not inside a word (an address), not once the word is done, not in a command
    assert!(mention_menu("mail me at a@b").is_none());
    assert!(mention_menu("Hello @research ").is_none());
    assert!(menu("/research @", &levels(), None, true).is_empty());
    assert!(mention_menu("hello").is_none());
    assert_eq!(mention_menu("مرحبا @").unwrap()[0].before, "مرحبا ");
}

#[test]
fn taking_a_mention_keeps_the_words_before_it() {
    let lv = levels();
    let mut ed = Editor::default();
    for c in "Hello , @r".chars() {
        ed.key(Key::Char(c), &[]);
    }
    let m = menu(&ed.buf, &lv, None, true);
    assert_eq!(ed.key(Key::Tab, &m), Edit::Changed);
    assert_eq!(ed.buf, "Hello , @research ");
    // Enter does the same, and does not send the line
    let mut ed = Editor::default();
    for c in "@".chars() {
        ed.key(Key::Char(c), &[]);
    }
    let m = menu(&ed.buf, &lv, None, true);
    assert_eq!(ed.key(Key::Cr, &m), Edit::Changed);
    assert_eq!(ed.buf, "@search ");
    for c in "what is llm?".chars() {
        ed.key(Key::Char(c), &[]);
    }
    let m = menu(&ed.buf, &lv, None, true);
    assert!(m.is_empty());
    assert_eq!(ed.key(Key::Cr, &m), Edit::Submit("@search what is llm?".into()));
}

#[test]
fn to_do_lines_in_the_terminal() {
    assert_eq!(todo_line("  ✓ 1.1 collect: names · ModA", false), "  ✓ 1.1 collect: names · ModA");
    assert_eq!(todo_line("To-do (quick): g", true), "\x1b[1mTo-do (quick): g\x1b[0m");
    assert_eq!(todo_line("  ✱ 1.1 collect: names", true), "\x1b[1m  ✱ 1.1 collect: names\x1b[0m");
    assert_eq!(todo_line("✓ 1 search: a · b", true), "\x1b[90m✓ 1 search: a · b\x1b[0m");
    assert_eq!(todo_line("+ 2 search: a", true), "+ 2 search: a");
}

#[test]
fn notes_toggle() {
    assert_eq!(command("/notes"), Some(Command::Notes(None)));
    assert_eq!(command("/notes on"), Some(Command::Notes(Some(true))));
    assert_eq!(command("/notes off"), Some(Command::Notes(Some(false))));
    assert_eq!(command("/notes maybe"), Some(Command::Unknown("/notes maybe".into())));
    let m = menu("/no", &levels(), None, true);
    assert_eq!(texts(&m), vec!["/notes"]);
    assert!(m[0].submit);
    assert_eq!(texts(&menu("/notes o", &levels(), None, true)), vec!["/notes on", "/notes off"]);
    assert!(notes_desc(true).contains("on") && notes_desc(false).contains("off"));
}

#[test]
fn project_block_goes_after_the_system_text() {
    use hurairah::repl::{saved_project_block, system_text};
    assert_eq!(system_text("be short", ""), "be short");
    assert_eq!(system_text("", "# Project\nRoot: /x"), "# Project\nRoot: /x");
    let s = system_text("be short\n", "# Project\nRoot: /x\n\n## Notes\nuse make");
    assert_eq!(s, "be short\n\n# Project\nRoot: /x\n\n## Notes\nuse make");
    assert_eq!(saved_project_block(&s).unwrap(), "# Project\nRoot: /x\n\n## Notes\nuse make");
    assert_eq!(saved_project_block("# Project\nRoot: /y").unwrap(), "# Project\nRoot: /y");
    assert_eq!(saved_project_block("be short"), None);
}

#[test]
fn the_banner_line_says_what_the_project_gave() {
    use hurairah::project::Project;
    use hurairah::repl::project_line;
    let mut p = Project {
        root: "/code/x".into(),
        id: String::new(),
        agents: None,
        agents_cut: false,
        notes: String::new(),
        notes_cut: false,
    };
    assert_eq!(project_line(&p), "project /code/x · no AGENTS.md · /init learns it");
    p.agents = Some(("AGENTS.md".into(), "a".repeat(400)));
    p.notes = "n".repeat(40);
    assert_eq!(project_line(&p), "project /code/x · AGENTS.md ~100 tokens · notes ~10 tokens");
}

#[test]
fn approval_questions_are_lists_like_the_menu() {
    let rows = choice_rows(&RUN_CHOICES, 0, 80);
    assert_eq!(rows[0], ("› Yes      run it".to_string(), true));
    assert_eq!(rows[1], ("  No       do not run it".to_string(), false));
    assert_eq!(rows[2].0, "  Always   yes for the rest of this chat");
    assert_eq!(choice_rows(&CHECK_CHOICES, 2, 80)[2].0, "› All      yes for all the checks");
    // a narrow screen cuts the line, never wraps it
    assert!(choice_rows(&RUN_CHOICES, 0, 12).iter().all(|(l, _)| l.chars().count() <= 11));
    let l = ['y', 'n', 'a'];
    // Up and Down wrap round and give no key; Enter is the picked row's letter; letters pass through
    assert_eq!(choice_key(Key::Down, 2, 3, &l), (0, None));
    assert_eq!(choice_key(Key::Up, 0, 3, &l), (2, None));
    assert_eq!(choice_key(Key::Tab, 0, 3, &l), (1, None));
    assert_eq!(choice_key(Key::Cr, 1, 3, &l), (1, Some(Key::Char('n'))));
    assert_eq!(choice_key(Key::Lf, 2, 3, &l), (2, Some(Key::Char('a'))));
    assert_eq!(choice_key(Key::Char('n'), 0, 3, &l), (0, Some(Key::Char('n'))));
    assert_eq!(choice_key(Key::CtrlC, 0, 3, &l), (0, Some(Key::CtrlC)));
}

#[test]
fn left_and_right_move_the_cursor_to_edit() {
    let mut ed = Editor::default();
    typed(&mut ed, "hexo wrld");
    // back to after "hex": backspace takes the x, and "ll" goes in its place
    for _ in 0..6 {
        assert_eq!(ed.key(Key::Left, &[]), Edit::Changed);
    }
    assert_eq!(ed.key(Key::Backspace, &[]), Edit::Changed);
    typed(&mut ed, "ll");
    assert_eq!(ed.buf, "hello wrld");
    for _ in 0..3 {
        assert_eq!(ed.key(Key::Right, &[]), Edit::Changed);
    }
    typed(&mut ed, "o");
    assert_eq!(ed.buf, "hello world");
    // ctrl+w takes the word before the cursor and keeps what is after
    assert_eq!(ed.key(Key::CtrlW, &[]), Edit::Changed);
    assert_eq!(ed.buf, "hello rld");
    // at the ends the keys do nothing; Arabic moves one letter at a time
    let mut ed = Editor::default();
    assert_eq!(ed.key(Key::Left, &[]), Edit::Nothing);
    typed(&mut ed, "سلم");
    ed.key(Key::Left, &[]);
    typed(&mut ed, "ا");
    assert_eq!(ed.buf, "سلام");
    assert_eq!(ed.key(Key::Right, &[]), Edit::Changed);
    assert_eq!(ed.key(Key::Right, &[]), Edit::Nothing);
    // Enter sends the whole line wherever the cursor is, and the next line starts at the end
    ed.key(Key::Left, &[]);
    assert_eq!(ed.key(Key::Cr, &[]), Edit::Submit("سلام".into()));
    typed(&mut ed, "x");
    assert_eq!((ed.buf.as_str(), ed.back), ("x", 0));
}

#[test]
fn up_and_down_go_through_the_lines_sent_before() {
    let mut ed = Editor::default();
    assert_eq!(ed.key(Key::Up, &[]), Edit::Nothing); // no history yet
    ed.remember("first");
    ed.remember("/learn list");
    ed.remember("/learn list"); // not twice in a row
    ed.remember("third");
    assert_eq!(ed.hist, vec!["first", "/learn list", "third"]);
    typed(&mut ed, "half typ");
    assert_eq!(ed.key(Key::Up, &[]), Edit::Changed);
    assert_eq!(ed.buf, "third");
    // a command from the history shows its menu, but Up goes on through the history
    assert_eq!(ed.key(Key::Up, &[]), Edit::Changed);
    assert_eq!(ed.buf, "/learn list");
    let m = menu(&ed.buf, &levels(), None, true);
    assert_eq!(ed.key(Key::Up, &m), Edit::Changed);
    assert_eq!(ed.buf, "first");
    assert_eq!(ed.key(Key::Up, &[]), Edit::Nothing); // the oldest
    // Down comes back, and past the newest gives back what was being typed
    ed.key(Key::Down, &[]);
    ed.key(Key::Down, &[]);
    assert_eq!(ed.buf, "third");
    assert_eq!(ed.key(Key::Down, &[]), Edit::Changed);
    assert_eq!(ed.buf, "half typ");
    assert_eq!(ed.key(Key::Down, &[]), Edit::Nothing);
    // a recalled line can be edited and sent; the history stays as it was, plus the new line
    ed.key(Key::Up, &[]);
    ed.key(Key::Left, &[]);
    typed(&mut ed, "X");
    assert_eq!(ed.buf, "thirXd");
    // after typing, Up and Down belong to the menu again
    ed.buf = "/".into();
    let m = menu("/", &levels(), None, true);
    ed.key(Key::Down, &m);
    assert_eq!((ed.buf.as_str(), ed.sel), ("/", 1));
    // a fresh line keeps the history
    let ed2 = ed.fresh();
    assert_eq!(ed2.hist.len(), 3);
}

#[test]
fn raw_is_a_switch_and_its_menu_line_says_what_it_does() {
    assert_eq!(command("/raw"), Some(Command::Raw(None)));
    assert_eq!(command("/raw on"), Some(Command::Raw(Some(true))));
    assert_eq!(command("/raw off"), Some(Command::Raw(Some(false))));
    assert_eq!(Switches::default().raw, false);
    assert!(Switches::parse("raw on\n").raw);
    assert!(Switches::parse("raw on\n").text().contains("raw on"));
}

#[test]
fn effort_auto_is_read_from_the_plan_lines() {
    use hurairah::repl::effort_line;
    assert_eq!(effort_line("step one\n- effort: low\nstep two\n- **effort: High**"), Some("high".to_string()));
    assert_eq!(effort_line("no line here"), None);
    assert_eq!(effort_line("effort:"), None);
    // the menu offers auto next to the levels, and says what it does
    let lv = vec!["low".to_string(), "high".to_string()];
    let m = menu("/effort ", &lv, None, true);
    let names = texts(&m);
    assert_eq!(names, vec!["/effort low", "/effort high", "/effort auto"]);
    assert_eq!(texts(&menu("/effort a", &lv, None, true)), vec!["/effort auto"]);
    // no levels: no auto
    assert!(texts(&menu("/effort a", &[], None, true)).is_empty());
}

#[test]
fn the_slash_menu_turns_pages_with_left_and_right() {
    use hurairah::repl::MENU_PAGE;
    let m = menu("/", &levels(), None, true);
    assert!(m.len() > MENU_PAGE);
    let mut ed = Editor::default();
    ed.buf = "/".into();
    assert_eq!(selected(&m, ed.sel), Some(0));
    assert_eq!(ed.key(Key::Right, &m), Edit::Changed);
    let s = selected(&m, ed.sel).unwrap();
    assert_eq!(s / MENU_PAGE, 1, "the second page");
    assert_eq!(ed.key(Key::Left, &m), Edit::Changed);
    assert_eq!(selected(&m, ed.sel), Some(0));
    // no page before the first: the cursor is for the line, and the line is just "/"
    assert_eq!(ed.key(Key::Left, &m), Edit::Nothing);
    // a short menu (a filtered one) keeps Left and Right for the cursor
    let short = menu("/ex", &levels(), None, true);
    let mut ed = Editor::default();
    ed.buf = "/ex".into();
    assert_eq!(ed.key(Key::Left, &short), Edit::Changed);
    assert_eq!(ed.back, 1);
}

#[test]
fn replay_draws_the_whole_chat() {
    use hurairah::json::Json;
    use hurairah::repl::replay;
    let m = |role: &str, c: &str| Json::obj(vec![("role", Json::str(role)), ("content", Json::str(c))]);
    let call = Json::obj(vec![("id", Json::str("1")), ("type", Json::str("function")), ("function", Json::obj(vec![("name", Json::str("search")), ("arguments", Json::str("{\"query\":\"rust\"}"))]))]);
    let with_call = Json::obj(vec![("role", Json::str("assistant")), ("content", Json::str("")), ("tool_calls", Json::Arr(vec![call]))]);
    let thought = Json::obj(vec![("role", Json::str("assistant")), ("content", Json::str("second answer")), ("reasoning", Json::str("let me think"))]);
    let chat = vec![
        m("system", "SYSTEM TEXT"),
        m("user", "first question\n\n(The user named the search tool with @: call it for this request.)"),
        with_call,
        m("tool", "RESULT TEXT"),
        m("assistant", "first answer"),
        m("user", "two\nlines"),
        thought,
    ];
    let t = replay(&chat, false, false, false, 80);
    // every turn, in order; no system prompt, no tool result, no @ note
    let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{:?} not in {:?}", s, t));
    assert!(at("› first question") < at("· search {\"query\":\"rust\"}"));
    assert!(at("· search") < at("first answer"));
    assert!(at("first answer") < at("› two\n  lines"));
    assert!(at("· thought") < at("second answer"));
    for gone in ["SYSTEM TEXT", "RESULT TEXT", "The user named", "let me think", "\x1b["] {
        assert!(!t.contains(gone), "{}", gone);
    }
    // /thinking on: the saved thinking shows
    assert!(replay(&chat, false, false, true, 80).contains("let me think"));
    // markdown on a terminal
    let md = replay(&[m("assistant", "**bold**")], true, true, false, 80);
    assert!(md.contains("\x1b[1m") && !md.contains("**"));
}

#[test]
fn the_live_line_while_a_text_call_is_held() {
    let l = hurairah::repl::call_live_line(120, 4.0);
    assert_eq!(l, "· writing a tool call · ~120 tokens · 30.0 tok/s · 4.0s");
    assert_eq!(hurairah::repl::call_live_line(3, 0.0), "· writing a tool call · ~3 tokens · 0.0s");
}

#[test]
fn changed_files_between_two_looks() {
    use hurairah::repl::changed_files;
    let p = |a: &str, h: &str| (a.to_string(), h.to_string());
    let before = vec![p("a.rs", "1"), p("b.rs", "1"), p("Notes.md", "1")];
    let after = vec![p("a.rs", "2"), p("c.rs", "1"), p("Notes.md", "2")];
    assert_eq!(changed_files(&before, &after), vec!["a.rs", "c.rs", "b.rs"]);
    assert!(changed_files(&before, &before).is_empty());
}

#[test]
fn the_line_at_the_end_of_a_request() {
    use hurairah::api::Stats;
    use hurairah::repl::{summary_line, Summary};
    let mut s = Summary::default();
    let st = |prompt: u64, cached: u64, tokens: u64| Stats { prompt: Some(prompt), cached: Some(cached), tokens: Some(tokens), ..Default::default() };
    let ck = |chunks: u64, think: u64| Clock { chunks, think_chunks: think, ..Default::default() };
    s.add(&st(12000, 2000, 1500), &ck(1500, 600));
    s.add(&st(14000, 13000, 500), &ck(500, 100));
    s.calls = 7;
    s.steps = 3;
    assert_eq!(
        summary_line(&s, 83.4, false),
        "· done in 1m 23s · 2 turns · 7 tool calls · 3 steps · read 11,000 tok (+15,000 cached) · wrote 2,000 tok (~700 thinking)"
    );
    // no server numbers: the stream's count, marked as a guess; a repeat; stopped
    let mut t = Summary::default();
    t.add(&Stats::default(), &ck(42, 0));
    t.repeats = 1;
    assert_eq!(summary_line(&t, 2.04, true), "· stopped in 2.0s · 1 turn · read 0 tok · wrote ~42 tok · 1 repeat caught");
    // the code reviews: how many, the findings sent back to be fixed and what is still open
    let r = Summary { turns: 1, reviews: 3, found: 2, left: 1, ..Summary::default() };
    assert!(summary_line(&r, 1.0, false).ends_with(" · 3 reviews (2 findings to fix, 1 open)"), "{}", summary_line(&r, 1.0, false));
    let ok = Summary { turns: 1, reviews: 1, ..Summary::default() };
    assert!(summary_line(&ok, 1.0, false).ends_with(" · 1 review"));
    assert!(summary_line(&s, 7300.0, false).starts_with("· done in 2h 1m"));
}

#[test]
fn a_choice_of_one_row_does_not_move_the_cursor_up() {
    // a terminal reads ESC[0A as one row up: a question with only "Your answer:" wiped the line above it
    assert_eq!(hurairah::repl::cursor_up(0), "");
    assert_eq!(hurairah::repl::cursor_up(3), "\x1b[3A");
}

#[test]
fn a_save_writes_only_what_this_run_changed() {
    use hurairah::settings::{merge, Switches};
    let d = Switches::default();
    // another run turned fission on meanwhile; this run turns the advisor on: both stay
    let disk = Switches { fission: true, ..d.clone() }.text();
    let now = Switches { advisor: !d.advisor, ..d.clone() };
    let m = Switches::parse(&merge(&disk, &d.text(), &now.text()));
    assert!(m.fission && m.advisor != d.advisor, "{:?}", m);
    // a line this build does not know (a newer one's switch) stays, and nothing is written twice
    let disk = format!("{}someday on\n", d.text());
    let out = merge(&disk, &d.text(), &Switches { calls: 9, ..d.clone() }.text());
    assert!(out.contains("someday on\n") && out.contains("calls 9\n") && out.matches("calls ").count() == 1, "{}", out);
    // the two-word keys are their own: learn text does not replace learn
    let out = merge("learn on\nlearn text on\n", &d.text(), &Switches { learn_text: false, ..d.clone() }.text());
    assert!(out.contains("learn on\n") && out.contains("learn text off\n"), "{}", out);
    // no file yet: what changed is written; an empty change writes nothing new
    assert_eq!(merge("", &d.text(), &d.text()), "");
    assert_eq!(merge("", &d.text(), &Switches { raw: !d.raw, ..d.clone() }.text()).lines().count(), 1);
    // the file's own order is kept, and a line set twice is set once
    let off = Switches { search: false, ..d.clone() };
    let out = merge("search off\nraw on\nsearch off\n", &off.text(), &d.text());
    let s = Switches::parse(&out);
    assert!(s.search && s.raw && out.matches("search").count() == 1 && out.starts_with("search on\nraw on\n"), "{}", out);
}

#[test]
fn save_changes_keeps_another_run_s_switch() {
    use hurairah::settings::Switches;
    let dir = std::env::temp_dir().join(format!("hurairah-settings-merge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let f = dir.join("settings");
    let d = Switches::default();
    // run A loaded the defaults; run B saved fission on after that
    Switches { fission: true, ..d.clone() }.save(&f).unwrap();
    Switches { tests: false, ..d.clone() }.save_changes(&d, &f).unwrap();
    let got = Switches::load(&f);
    assert!(got.fission && !got.tests, "{:?}", got);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn echo_takes_in_what_is_on_screen() {
    use hurairah::repl::{Echo, Take};
    // the thinking comes again in other pieces, then goes past what was shown
    let mut e = Echo::new("Thinking about it", "");
    assert_eq!(e.take(true, "Think"), Take::Seen);
    assert_eq!(e.take(true, "ing about"), Take::Seen);
    assert_eq!(e.take(true, " it and more"), Take::New(" and more".into()));
    // the text went on past the screen, after the thinking came again whole
    let mut e = Echo::new("plan", "Hello, wor");
    assert_eq!(e.take(true, "\nplan"), Take::Seen); // leading space aside: the server trims it
    assert_eq!(e.take(false, "Hello, wor"), Take::Seen);
    assert_eq!(e.take(false, "ld!"), Take::New("ld!".into()));
    assert_eq!(e.got(), ("\nplan", "Hello, world!"));
    // the thinking ended where it was cut: the text starts new
    let mut e = Echo::new("done thinking", "");
    assert_eq!(e.take(true, "done thinking"), Take::Seen);
    assert_eq!(e.take(false, "Answer"), Take::New("Answer".into()));
    // another answer: other words, text before the thinking caught up, or more thinking where text was shown
    assert_eq!(Echo::new("abc", "").take(true, "abd"), Take::Differs);
    assert_eq!(Echo::new("abc", "x").take(false, "x"), Take::Differs);
    let mut e = Echo::new("abc", "x");
    assert_eq!(e.take(true, "abc"), Take::Seen);
    assert_eq!(e.take(true, " more"), Take::Differs);
    // the server ends the thinking with a line break the screen did not have, then the text comes
    let mut e = Echo::new("so it is \n", "Hi");
    assert_eq!(e.take(true, "so it is"), Take::Seen);
    assert_eq!(e.take(true, "\n"), Take::Seen);
    assert_eq!(e.take(false, "Hi"), Take::Seen);
    assert_eq!(e.take(false, " there"), Take::New(" there".into()));
    // spaces past the screen show with the word after them
    let mut e = Echo::new("", "a");
    assert_eq!(e.take(false, "a "), Take::Seen);
    assert_eq!(e.take(false, "b"), Take::New(" b".into()));
}

#[test]
fn the_live_line_while_an_answer_goes_on() {
    use hurairah::repl::echo_live_line;
    assert_eq!(echo_live_line(2.0, None), "· going on from where it stopped · 2.0s");
    assert_eq!(echo_live_line(1.5, Some((600, 1100, 500))), "· going on from where it stopped · reading 100/600 tokens · 1.5s");
}

#[test]
fn replay_draws_a_compaction_as_one_line() {
    use hurairah::json::Json;
    use hurairah::repl::replay;
    let m = |role: &str, c: &str| Json::obj(vec![("role", Json::str(role)), ("content", Json::str(c))]);
    let old = vec![m("system", "s"), m("user", "first question"), m("assistant", "first answer"), m("user", "go on")];
    let new = hurairah::compact::rebuild(&old, "SUMMARY TEXT", &[], true);
    let t = replay(&new, false, false, false, 80);
    assert!(t.contains("· the chat was compacted here"), "{}", t);
    assert!(!t.contains("SUMMARY TEXT") && !t.contains(hurairah::compact::ACK), "{}", t);
    assert!(t.contains("› go on"), "{}", t);
}

#[test]
fn web_command() {
    assert_eq!(command("/web"), Some(Command::Web(None)));
    assert_eq!(command("/web show"), Some(Command::Web(None)));
    assert_eq!(command("/web on"), Some(Command::Web(Some(true))));
    assert_eq!(command("/web off"), Some(Command::Web(Some(false))));
    assert!(matches!(command("/web maybe"), Some(Command::Unknown(_))));
}
