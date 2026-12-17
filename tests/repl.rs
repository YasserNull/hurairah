use hurairah::api::{Delta, Stats};
use hurairah::repl::{menu_with, resume_menu, selected, command, live_line, menu, stats_line, status_line, Clock, ModelLive, pick_resume, research_arg, Command, Edit, Editor, Item, ResearchArg};
use std::path::PathBuf;
use hurairah::term::Key;

fn levels() -> Vec<String> {
    ["none", "low", "medium", "high"].iter().map(|s| s.to_string()).collect()
}

fn texts(v: &[Item]) -> Vec<&str> {
    v.iter().map(|i| i.text.as_str()).collect()
}

#[test]
fn menu_lists_commands() {
    assert_eq!(texts(&menu("/", &levels(), None, true)), vec!["/effort", "/thinking", "/auto-scroll", "/research", "/resume", "/clear", "/new", "/exit"]);
    // no levels: /effort is still listed, but grey and cannot be taken
    let m = menu("/", &[], None, true);
    assert_eq!(texts(&m), vec!["/effort", "/thinking", "/auto-scroll", "/research", "/resume", "/clear", "/new", "/exit"]);
    assert!(!m[0].enabled && m[1].enabled);
    assert_eq!(texts(&menu("/e", &levels(), None, true)), vec!["/effort", "/exit"]);
    assert_eq!(texts(&menu("/ex", &levels(), None, true)), vec!["/exit"]);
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
    assert_eq!(texts(&m), vec!["/effort none", "/effort low", "/effort medium", "/effort high"]);
    assert_eq!(m[3].desc, "current");
    assert_eq!(texts(&menu("/effort m", &levels(), None, true)), vec!["/effort medium"]);
    assert!(menu("/effort ", &[], None, true).is_empty());
    // the old name still completes
    assert_eq!(texts(&menu("/think m", &levels(), None, true)), vec!["/think medium"]);
    assert_eq!(texts(&menu("/thinking o", &levels(), None, true)), vec!["/thinking on", "/thinking off"]);
}

#[test]
fn commands() {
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
    assert_eq!(ed.sel, 7);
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
    let ask = |q: &str| Some(Command::Research(ResearchArg::Ask(q.into())));
    assert_eq!(command("/research  how does  the borrow checker work? "), ask("how does  the borrow checker work?"));
    assert_eq!(command("/research كيف يعمل المترجم"), ask("كيف يعمل المترجم"));
    assert_eq!(command("/research"), Some(Command::Research(ResearchArg::Help)));
    assert_eq!(command("/research list"), Some(Command::Research(ResearchArg::List)));
    assert_eq!(command("/research resume"), Some(Command::Research(ResearchArg::Resume(None))));
    assert_eq!(command("/research resume 2"), Some(Command::Research(ResearchArg::Resume(Some(2)))));
    // anything longer is a question, even when it starts with a command word
    assert_eq!(command("/research list of rust web frameworks"), ask("list of rust web frameworks"));
    assert_eq!(command("/research resume writing tips"), ask("resume writing tips"));
    assert_eq!(research_arg("resume 0"), ResearchArg::Ask("resume 0".into()));
    assert_eq!(texts(&menu("/re", &[], None, true)), vec!["/research", "/resume"]);
    assert!(!menu("/re", &[], None, true)[0].submit); // taking it leaves room for the question
    // "continue" is the word now; "resume" still works
    assert_eq!(command("/research continue"), Some(Command::Research(ResearchArg::Resume(None))));
    assert_eq!(command("/research continue 3"), Some(Command::Research(ResearchArg::Resume(Some(3)))));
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
fn research_resume_pick() {
    let e = |s: &str| (PathBuf::from("x"), "q".to_string(), s.to_string());
    let list = vec![e("found"), e("stopped"), e("ended")];
    assert_eq!(pick_resume(&list, None), Ok(1)); // newest that did not find its answer
    assert_eq!(pick_resume(&list, Some(1)), Ok(0)); // a found one can still be continued by number
    assert_eq!(pick_resume(&list, Some(3)), Ok(2));
    assert!(pick_resume(&list, Some(4)).is_err());
    assert!(pick_resume(&[e("found")], None).is_err());
    assert!(pick_resume(&[], None).is_err());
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
    let st = Stats { prompt: Some(3200), cached: Some(200), prompt_ms: Some(1500.0), read_per_s: Some(2000.0), tokens: Some(22), write_ms: Some(1100.0), write_per_s: Some(20.0) };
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
    assert_eq!(selected(&m, ed.sel), Some(7));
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
