// /advisor through the whole program against a fake server: the questions, the answers (an option and a typed
// one), the new prompt and the choice between it and the original. Lines are piped in, so there is no terminal.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

fn http(ctype: &str, body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", ctype, body.len(), body)
}

fn j(s: &str) -> String {
    hurairah::json::Json::str(s).dump()
}

// advisor: the model's text for the questions request (the questions expert names two areas first when it is
// questions; anything else is its whole answer); the rewrite is always the same text
fn fake(questions: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let got = Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    thread::spawn(move || {
        for s in l.incoming() {
            let mut s = match s {
                Ok(s) => s,
                Err(_) => return,
            };
            let mut buf = Vec::new();
            let mut b = [0u8; 65536];
            let (path, body) = loop {
                let n = s.read(&mut b).unwrap_or(0);
                buf.extend_from_slice(&b[..n]);
                let t = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = t.find("\r\n\r\n") {
                    let len: usize = t.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        break (t.split_whitespace().nth(1).unwrap_or("").to_string(), t[i + 4..].to_string());
                    }
                }
                if n == 0 {
                    break (String::new(), String::new());
                }
            };
            let r = if path.starts_with("/v1/models") {
                http("application/json", r#"{"object":"list","data":[{"id":"m","object":"model"}]}"#)
            } else if path.starts_with("/slots/") {
                // the cache erase at the start and at /new: a server without it
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
            } else if path.starts_with("/props") {
                http("application/json", "{}")
            } else if body.contains(r#""stream":true"#) {
                g.lock().unwrap().push(body.clone());
                let c = format!(r#"data: {{"choices":[{{"delta":{{"content":"ANSWERED"}}}}]}}{}data: {{"choices":[{{"delta":{{}},"finish_reason":"stop"}}]}}{}data: [DONE]{}"#, "\n\n", "\n\n", "\n\n");
                http("text/event-stream", &c)
            } else {
                g.lock().unwrap().push(format!("ADVISOR {}", body));
                // a later round: ENOUGH, but a prompt with "more please" gets one new question in round 2 (and one
                // already asked, which is dropped)
                let text = if body.contains("You are the prompt expert") && body.contains("echo me") {
                    // a model that copies the message back with only the experts: the answers would be lost
                    "echo me\n\nExperts: @experts/planner @experts/programmer"
                } else if body.contains("You are the prompt expert") {
                    "Make a CLI tool in Rust; the user wants: my own words."
                } else if body.contains("A first reading said") {
                    // the second look after NONE: a prompt with "unclear" in it has areas after all
                    if body.contains("unclear") { "EXPERTS: planner\nAREA: language: which one it is written in" } else { "CLEAR" }
                } else if body.contains("Turn the areas into questions") && body.contains("unclear") {
                    "Q: Which language?\nA: Rust\nB: Go (Recommended)"
                } else if body.contains("areas of the user's layer") {
                    // the second layer: areas only for a prompt that asks for them
                    if body.contains("layered") { "AREA: looks: the colors" } else { "LAYER: none" }
                } else if body.contains("Turn the areas into questions") && body.contains("- looks: the colors") {
                    "Q: Which colors?\nA: dark\nB: light (Recommended)"
                } else if body.contains("You are the skills expert") {
                    if body.contains("skilled") { "SKILL: area-one | project\nSKILL: area-two | global" } else { "SKILLS: none" }
                } else if body.contains("is the message now enough") {
                    if body.contains("more please") && body.contains("round 2 of") { "AREA: style: how it looks" } else { "ENOUGH" }
                } else if body.contains("Turn the areas into questions") && body.contains("Asked already") {
                    "Q: Which style?\nA: plain\nB: fancy\n\nQ: Which language?\nA: Rust\nB: Go"
                } else if body.contains("Turn the areas into questions") {
                    questions
                } else if questions.starts_with("Q:") && body.contains("settled tool") {
                    "SETTLED: the tool kind named\nWITH: language: which language goes with it\nAREA: users: who uses it"
                } else if questions.starts_with("Q:") {
                    // the questions expert: the areas the questions are written for
                    "AREA: language: which one it is written in\nAREA: users: who uses it"
                } else {
                    questions
                };
                http("application/json", &format!(r#"{{"choices":[{{"message":{{"role":"assistant","content":{}}}}}]}}"#, j(text)))
            };
            let _ = s.write_all(r.as_bytes());
        }
    });
    (port, got)
}

fn run(port: u16, lines: &str) -> String {
    let home = std::env::temp_dir().join(format!("hurairah-advisor-{}-{}", std::process::id(), port));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // these tests were written when the advisor, auto approval and fission were off by default; every switch is on by
    // default now, so they start with those three off (a test turns one on itself)
    {
        let h: &std::path::Path = home.as_ref();
        let _ = std::fs::create_dir_all(h);
        if !h.join("settings").exists() {
            let _ = std::fs::write(h.join("settings"), "advisor off\napproval off\nfission off\n");
        }
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_hurairah"))
        .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
        .env("HURAIRAH_HOME", &home)
        // a folder of its own: never the repository the tests run in (the first message sets up a project there)
        .current_dir({
            let w = home.join("work");
            std::fs::create_dir_all(&w).unwrap();
            w
        })
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&home);
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

const QS: &str = "Q: Which language?\nA: Rust\nB: Python\n\nQ: Who uses it?\nA: only me\nB: a team";

#[test]
fn questions_then_the_new_prompt_is_sent() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool\na\nmy own words\ny\n");
    assert!(out.contains("Which language? (1/2)") && out.contains("  A Rust") && out.contains("  Your answer"), "{}", out);
    assert!(out.contains("Who uses it? (2/2)"), "{}", out);
    assert!(out.contains("new prompt:\nMake a CLI tool in Rust; the user wants: my own words."), "{}", out);
    assert!(out.contains("ANSWERED"), "{}", out);
    let g = got.lock().unwrap();
    // the rewrite got the original and both answers: the option's text, and the typed one
    let rw = g.iter().find(|b| b.contains("You are the prompt expert")).unwrap();
    assert!(rw.contains("make a tool") && rw.contains("Which language? -> Rust") && rw.contains("Who uses it? -> my own words"), "{}", rw);
    // the chat has only the new prompt: no advisor message in it
    let chat: Vec<_> = g.iter().filter(|b| !b.starts_with("ADVISOR")).collect();
    assert_eq!(chat.len(), 1, "{:?}", chat);
    assert!(chat[0].contains("Make a CLI tool in Rust") && !chat[0].contains(r#""content":"make a tool""#) && !chat[0].contains("Which language"), "{}", chat[0]);
}

#[test]
fn no_sends_the_prompt_as_it_was_typed() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool\nb\nb\nn\n");
    assert!(out.contains("ANSWERED"), "{}", out);
    let g = got.lock().unwrap();
    let chat: Vec<_> = g.iter().filter(|b| !b.starts_with("ADVISOR")).collect();
    assert_eq!(chat.len(), 1);
    assert!(chat[0].contains(r#""content":"make a tool""#) && !chat[0].contains("CLI tool in Rust"), "{}", chat[0]);
}

#[test]
fn a_clear_prompt_goes_as_it_is_and_off_asks_nothing() {
    let (port, got) = fake("NONE");
    let out = run(port, "/advisor on\nwhat is 2+2\n");
    assert!(out.contains("the prompt is clear, sent as it is") && out.contains("ANSWERED"), "{}", out);
    // NONE gets a second look (CLEAR here), and no questions request
    assert!(out.contains("a second look before it goes as it is"), "{}", out);
    assert_eq!(got.lock().unwrap().iter().filter(|b| b.starts_with("ADVISOR")).count(), 2);
    // off (the default): the model is asked nothing but the chat
    let (port, got) = fake(QS);
    run(port, "what is 2+2\n/advisor on\n/advisor off\nand 3+3\n");
    assert!(got.lock().unwrap().iter().all(|b| !b.starts_with("ADVISOR")));
}

#[test]
fn a_failed_advisor_still_sends_the_prompt() {
    // text that is not in the form: no questions, the prompt goes as it is
    let (port, got) = fake("I think you should ask about the language.");
    let out = run(port, "/advisor on\nmake a tool\n");
    assert!(out.contains("ANSWERED"), "{}", out);
    assert!(got.lock().unwrap().iter().any(|b| !b.starts_with("ADVISOR") && b.contains(r#""content":"make a tool""#)));
}

// The advisor asks at the end of the chat as the next main request sends it: the same messages and tools before
// its own message, so the server takes the chat up from its cache for the advisor and again for the main request.
#[test]
fn the_advisor_asks_at_the_end_of_the_chat_with_the_main_requests_start() {
    use hurairah::json::{self, Json};
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool\na\na\ny\nnow add tests\nb\nb\ny\n");
    assert_eq!(out.matches("ANSWERED").count(), 2, "{}", out);
    let g = got.lock().unwrap();
    let parse = |b: &str| json::parse(b.strip_prefix("ADVISOR ").unwrap_or(b)).unwrap();
    let msgs = |v: &Json| v.get("messages").and_then(Json::as_arr).unwrap().to_vec();
    let mains: Vec<Json> = g.iter().filter(|b| !b.starts_with("ADVISOR")).map(|b| parse(b)).collect();
    let advs: Vec<Json> = g.iter().filter(|b| b.starts_with("ADVISOR")).map(|b| parse(b)).collect();
    assert_eq!((mains.len(), advs.len()), (2, 12), "{} {}", mains.len(), advs.len());
    // the second prompt's six advisor requests (builder's areas, questions, user's areas, is it enough, skills,
    // rewrite) and the main request after them
    let main = msgs(&mains[1]);
    for a in &advs[6..] {
        let am = msgs(a);
        assert_eq!(am.len(), main.len(), "the chat and one advisor message");
        assert_eq!(am[..am.len() - 1], main[..main.len() - 1], "the same chat before it");
        let last = am.last().unwrap();
        assert_eq!(last.get("role").and_then(Json::as_str), Some("user"));
        assert!(last.get("content").and_then(Json::as_str).unwrap().starts_with(hurairah::advisor::ADVISOR_NOTE));
        assert_eq!(a.get("tools").map(|t| t.dump()), mains[1].get("tools").map(|t| t.dump()), "the same tools");
    }
    // the chat itself holds no advisor message
    assert!(main.iter().all(|m| !m.get("content").and_then(Json::as_str).unwrap_or("").contains(hurairah::advisor::ADVISOR_NOTE)));
}

// After a round is answered, the advisor checks whether the prompt is enough: a new round asks only what the
// answers opened (nothing asked twice), and it stops at ENOUGH or after the last round.
#[test]
fn answers_can_open_a_new_round_of_questions() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool, more please\na\nb\nb\ny\n");
    assert!(out.contains("is the prompt enough now? (round 2 of at most 3)"), "{}", out);
    assert!(out.contains("round 2: 1 more question") && out.contains("Which style? (3/3)"), "{}", out);
    assert!(out.contains("is the prompt enough now? (round 3 of at most 3)") && out.contains("the prompt is enough now"), "{}", out);
    assert!(out.contains("ANSWERED"), "{}", out);
    let g = got.lock().unwrap();
    // the check of round 2 saw both answers of round 1; the rewrite got all three
    let check = g.iter().find(|b| b.contains("is the message now enough") && b.contains("round 2 of")).unwrap();
    assert!(check.contains("You are the questions expert") && check.contains("Which language? -> Rust") && check.contains("Who uses it? -> a team") && check.contains("- users: who uses it"), "{}", check);
    // the round's questions were written for the new area with every earlier answer kept
    let qs2 = g.iter().find(|b| b.contains("Turn the areas into questions") && b.contains("Asked already")).unwrap();
    assert!(qs2.contains("- style: how it looks") && qs2.contains("Which language? -> Rust") && qs2.contains("Who uses it? -> a team"), "{}", qs2);
    assert!(out.contains("questions expert · details: 1 area: style"), "{}", out);
    let rw = g.iter().find(|b| b.contains("You are the prompt expert")).unwrap();
    assert!(rw.contains("Which style? -> fancy") && rw.contains("Which language? -> Rust"), "{}", rw);
    assert_eq!(g.iter().filter(|b| b.contains("is the message now enough")).count(), 2);
}

// The questions expert names the areas first; the advisor then writes the questions for them on a request of
// its own, and the user sees which areas it covered.
#[test]
fn the_questions_expert_names_the_areas_and_the_advisor_writes_their_questions() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool\na\na\ny\n");
    assert!(out.contains("questions expert · builder's layer: 2 areas: language, users"), "{}", out);
    assert!(out.contains("Which language? (1/2)") && out.contains("ANSWERED"), "{}", out);
    let g = got.lock().unwrap();
    let first = g.iter().find(|b| b.starts_with("ADVISOR")).unwrap();
    assert!(first.contains("You are the questions expert") && first.contains("AREA: the area"), "{}", first);
    let qs = g.iter().find(|b| b.contains("Turn the areas into questions")).unwrap();
    assert!(qs.contains("- language: which one it is written in") && qs.contains("- users: who uses it") && qs.contains("make a tool"), "{}", qs);
}

// The skills expert names the skills after the answers, and says for each new one where it is saved; the
// review shows that, a yes sends the prompt with @skill/<name>, and the note tells the model each one's scope.
#[test]
fn the_skills_expert_names_the_skills_and_where_each_new_one_is_saved() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a skilled tool\na\na\ny\n");
    assert!(out.contains("skills expert: area-one (new, this project), area-two (new, every project)"), "{}", out);
    assert!(out.contains("skills to make first (researched, then saved): area-one (this project), area-two (every project)"), "{}", out);
    assert!(out.contains("@skill/area-one @skill/area-two"), "{}", out);
    let g = got.lock().unwrap();
    let sk = g.iter().find(|b| b.contains("You are the skills expert")).unwrap();
    assert!(sk.contains("Which language? -> Rust") && sk.contains("make a skilled tool"), "{}", &sk[..200]);
    let main = g.iter().find(|b| !b.starts_with("ADVISOR")).unwrap();
    assert!(main.contains("area-one (scope project)") && main.contains("area-two (scope global)"), "no scopes in the main request");
    // the skills are written general: this request's own choices stay in the prompt and AGENTS.md
    assert!(main.contains("Keep each skill general") && main.contains("AGENTS.md"), "no note to keep skills general");
    // with no skills needed, the expert says so and nothing is added
    drop(g);
    let (port, _) = fake(QS);
    let out = run(port, "/advisor on\nmake a tool\na\na\ny\n");
    assert!(out.contains("skills expert: none needed") && !out.contains("@skill/"), "{}", out);
}

// The option the model recommends shows with its mark and is picked; an empty line (Enter) takes it, and the
// answer the prompt expert gets has no mark.
#[test]
fn the_recommended_option_is_taken_by_enter() {
    let (port, got) = fake("Q: Which language?\nA: Rust\nB: Python (Recommended)\n\nQ: Who uses it?\nA: only me\nB: a team");
    let out = run(port, "/advisor on\nmake a tool\n\na\ny\n");
    assert!(out.contains("  B Python (Recommended)"), "{}", out);
    assert!(out.contains("ANSWERED"), "{}", out);
    let g = got.lock().unwrap();
    let rw = g.iter().find(|b| b.contains("You are the prompt expert")).unwrap();
    assert!(rw.contains("Which language? -> Python\\n") && !rw.contains("Python (Recommended)"), "{}", &rw[rw.find("answered").unwrap_or(0)..][..300.min(rw.len())]);
}

// The prompt expert copied the message back without the answers (seen on a real model): the answers are not
// lost, they go as a list under the prompt, and the user is told.
#[test]
fn answers_are_never_lost_when_the_prompt_expert_copies_the_message_back() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\necho me\nb\nmy own words\ny\n");
    assert!(out.contains("the prompt expert left your answers out"), "{}", out);
    assert!(out.contains("My answers to the advisor's questions:\n- Which language? Python\n- Who uses it? my own words"), "{}", out);
    let g = got.lock().unwrap();
    let main = g.iter().find(|b| !b.starts_with("ADVISOR")).unwrap();
    assert!(main.contains("Which language? Python") && main.contains("Who uses it? my own words"), "the answers are not in the sent prompt");
}

// The questions go in two layers, each asked of the questions expert on its own: the builder's layer first
// (how it is made), then the user's layer (what it does, how it looks), which knows the first layer's answers.
#[test]
fn the_builders_layer_is_asked_before_the_users_layer() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a layered tool\na\na\n\ny\n");
    let b = out.find("builder's layer: 2 areas").expect(&out);
    let u = out.find("user's layer: 1 area: looks").expect(&out);
    assert!(b < u, "{}", out);
    assert!(out.find("Who uses it? (2/2)").unwrap() < u && out.contains("Which colors? (3/3)"), "{}", out);
    let g = got.lock().unwrap();
    let first = g.iter().find(|b| b.starts_with("ADVISOR")).unwrap();
    assert!(first.contains("the builder's layer") && first.contains("the libraries, frameworks or engines") && first.contains("LAYER: none"), "builder's layer request");
    let second = g.iter().find(|b| b.contains("areas of the user's layer")).unwrap();
    assert!(second.contains("Which language? -> Rust") && second.contains("Who uses it? -> only me"), "the user's layer knows the first answers");
    let rw = g.iter().find(|b| b.contains("You are the prompt expert")).unwrap();
    assert!(rw.contains("Which colors? -> light"), "the recommended answer was taken by the empty line");
}

// What the message already settles is shown, never asked again (every later request is told), and what must
// be chosen with it becomes an area of its own
#[test]
fn what_the_message_settles_is_shown_and_passed_on() {
    let (port, got) = fake(QS);
    let out = run(port, "/advisor on\nmake a settled tool\na\na\ny\n");
    assert!(out.contains("settled by your message (not asked again): the tool kind named"), "{}", out);
    assert!(out.contains("builder's layer: 2 areas: language, users"), "{}", out);
    let g = got.lock().unwrap();
    let qs = g.iter().find(|b| b.contains("Turn the areas into questions")).unwrap();
    assert!(qs.contains("Already settled by the message itself") && qs.contains("- the tool kind named") && qs.contains("- language: which language goes with it"), "settled not passed to the questions");
    let user = g.iter().find(|b| b.contains("areas of the user's layer")).unwrap();
    assert!(user.contains("- the tool kind named"), "settled not passed to the user's layer");
}

// The first reading said NONE for a request that leaves choices open (seen on a real model): the second look
// names its areas, and the questions are asked after all
#[test]
fn none_gets_a_second_look_and_an_unclear_request_is_asked_about() {
    let (port, got) = fake("NONE");
    let out = run(port, "/advisor on\nmake an unclear thing\n\ny\n");
    assert!(out.contains("a second look before it goes as it is"), "{}", out);
    assert!(out.contains("builder's layer: 1 area: language") && out.contains("Which language? (1/1)"), "{}", out);
    assert!(!out.contains("the prompt is clear, sent as it is"), "{}", out);
    let g = got.lock().unwrap();
    let second = g.iter().find(|b| b.contains("A first reading said")).unwrap();
    assert!(second.contains("When you are unsure, it is not clear") && second.contains("answer only: CLEAR") && !second.contains("answer only: NONE"), "the second look has no NONE");
    let rw = g.iter().find(|b| b.contains("You are the prompt expert")).unwrap();
    assert!(rw.contains("Which language? -> Go"), "the recommended answer was taken");
}
