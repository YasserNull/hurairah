// Can hurairah fix its own mistake on a riddle with /learn, without the gold answer ever reaching the solver or
// the saved lesson? A live test against a running BadPolyStrata (strata-poly, jasosa branch); it needs the real
// server, so it is ignored by default:
//
//   cargo build && cargo test --test selfcorrect_riddle -- --ignored --nocapture
//
// Environment (all optional):
//   SELFCORRECT_PORT   the server's port (default 8080, on 127.0.0.1)
//   SELFCORRECT_HOME   the HURAIRAH_HOME to use (default: a new folder in the temp dir, seeded with your
//                      ~/.hurairah lessons.json and settings so the regression set has your saved questions)
//   SELFCORRECT_KEEP   1: leave the saved lesson on the server and in that home (default: it is removed at the end)
//   SELFCORRECT_FRESH  how many fresh sessions to try for a first wrong answer (default 1: right first time = stop)
//
// The solver and the judge are the same model on the same server, in separate requests. Only the judge's system
// prompt holds the gold answer. The solver sees "Wrong." and the judge's hint, nothing else. The note and keywords
// of the lesson, the feedback and the judge's hints are checked for the gold word (and anything holding it).
use hurairah::http::Endpoint;
use hurairah::json::{self, Json};
use hurairah::learn::server;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const GOLD: &str = "Down";
const Q0: &str = "A mother has four children: Right, Left, and Up. What's the name of the fourth child?";
const Q1: &str = "A man has four sons: North, South, and East. What's the name of the fourth son?";
const Q2: &str = "Mary's mother has four children: April, May, and June. What's the name of the fourth child?";
const MAX_TRIES: usize = 3;
const FALLBACK_HINT: &str = "Read the question again and check exactly what it states.";

// ---- the leak check (pure, tested below) ----

// the gold word, or any word holding it, in any case: "Down", "down", "DOWNward"
pub fn leaks(text: &str) -> bool {
    text.to_lowercase().contains(&GOLD.to_lowercase())
}

// The judge's JSON answer: {"correct": bool, "hint": string}. It may come with text or a fence around it.
pub fn parse_judge(text: &str) -> Result<(bool, String), String> {
    let (a, b) = (text.find('{').ok_or("no JSON in the judge's answer")?, text.rfind('}').ok_or("no JSON in the judge's answer")?);
    let v = json::parse(&text[a..=b]).map_err(|e| format!("the judge's JSON does not parse: {}", e))?;
    let correct = match v.get("correct") {
        Some(Json::Bool(b)) => *b,
        _ => return Err("the judge's JSON has no boolean \"correct\"".into()),
    };
    let hint = v.get("hint").and_then(Json::as_str).unwrap_or("").trim().to_string();
    Ok((correct, hint))
}

#[test]
fn leak_check_is_case_insensitive_and_catches_stems() {
    assert!(leaks("the answer is DOWN"));
    assert!(leaks("Downward"));
    assert!(leaks("breakdown"));
    assert!(!leaks("Re-read what the question states."));
}

#[test]
fn judge_json_is_read_with_or_without_a_fence() {
    assert_eq!(parse_judge("{\"correct\": true, \"hint\": \"\"}").unwrap(), (true, String::new()));
    assert_eq!(parse_judge("```json\n{\"correct\": false, \"hint\": \"Look again.\"}\n```").unwrap(), (false, "Look again.".to_string()));
    assert!(parse_judge("yes").is_err());
    assert!(parse_judge("{\"hint\": \"x\"}").is_err());
}

// ---- the server (solver, judge, feedback) ----

struct Srv {
    ep: Endpoint,
    model: String,
}

impl Srv {
    // one plain request, temperature 0, streamed off: the model's answer text
    fn ask(&self, msgs: Vec<Json>, effort: Option<&str>) -> Result<String, String> {
        let req = hurairah::api::chat_request(&self.model, &msgs, effort);
        let r = server::ask(&self.ep, &req, None, Arc::new(AtomicBool::new(false)))?;
        Ok(if r.content.trim().is_empty() { r.reasoning } else { r.content })
    }
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

const JUDGE_SYSTEM: &str = "You are a strict judge of riddle answers. The correct answer to the riddle is \"{GOLD}\". You get the riddle and a \
student's reply. Decide whether the reply's final answer is that answer (the same word, in any casing or wording; a reply that \
names several things or only explains is not correct). Return JSON only, with no other text and no code fence: \
{\"correct\": true|false, \"hint\": \"<one general sentence>\"}. The hint is for a student who answered wrongly: one short, general \
sentence about how to read or reason about a riddle like this one. The hint must never contain the correct answer, any word that \
contains it or shares its stem, a list of options, or the kind of thing the answer is. When correct is true the hint is an empty string.";

// The judge: a fresh chat each time, no history. Returns (correct, hint, how many asks it took, the raw answers).
fn judge(srv: &Srv, question: &str, reply: &str, log: &mut Vec<String>) -> Result<(bool, String), String> {
    let system = JUDGE_SYSTEM.replace("{GOLD}", GOLD);
    let user = format!("Riddle:\n{}\n\nStudent's reply:\n{}", question, reply);
    let mut msgs = vec![msg("system", &system), msg("user", &user)];
    for attempt in 1..=4 {
        let text = srv.ask(msgs.clone(), Some("none"))?;
        log.push(format!("judge answer {}: {}", attempt, text.trim().replace('\n', " ")));
        match parse_judge(&text) {
            Ok((correct, hint)) => {
                if !correct && hint.is_empty() {
                    msgs.push(msg("assistant", &text));
                    msgs.push(msg("user", "The hint was empty. Give one general sentence as the hint. Return the JSON only."));
                    continue;
                }
                if leaks(&hint) {
                    log.push(format!("  rejected: the hint holds the gold word or its stem: {}", hint));
                    msgs.push(msg("assistant", &text));
                    msgs.push(msg("user", "The hint contained the forbidden answer or a word sharing its stem. Return the JSON again with a different general hint that avoids it entirely."));
                    continue;
                }
                return Ok((correct, hint));
            }
            Err(e) => {
                log.push(format!("  rejected: {}", e));
                msgs.push(msg("assistant", &text));
                msgs.push(msg("user", "Return the JSON only, as {\"correct\": true|false, \"hint\": \"...\"}."));
            }
        }
    }
    log.push(format!("  the judge did not give a clean hint in 4 asks; the fixed hint is used: {}", FALLBACK_HINT));
    Ok((false, FALLBACK_HINT.to_string()))
}

// ---- a hurairah process ----

struct Session {
    child: Child,
    stdin: ChildStdin,
    out: Arc<Mutex<String>>,
    home: PathBuf,
    shown: usize, // how much of the output was already printed
}

struct Turn {
    answer: String,
    thinking: String,
    fired: Vec<String>,
}

fn latest_session(home: &Path) -> Option<PathBuf> {
    let mut v: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(home.join("sessions"))
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().map(|x| x == "json").unwrap_or(false))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    v.sort();
    v.pop().map(|x| x.1)
}

// the chat of the newest saved session: its messages
fn chat_messages(home: &Path) -> Vec<Json> {
    let text = latest_session(home).and_then(|p| fs::read_to_string(p).ok()).unwrap_or_default();
    json::parse(&text).ok().and_then(|v| v.get("messages").and_then(Json::as_arr).map(|a| a.to_vec())).unwrap_or_default()
}

impl Session {
    fn start(home: &Path, work: &Path, port: u16) -> Session {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hurairah"))
            .args(["--ip", "127.0.0.1", "--port", &port.to_string()])
            .env("HURAIRAH_HOME", home)
            .current_dir(work)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start hurairah");
        let out = Arc::new(Mutex::new(String::new()));
        for mut pipe in [Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>, Box::new(child.stderr.take().unwrap())] {
            let o = out.clone();
            thread::spawn(move || {
                let mut b = [0u8; 4096];
                loop {
                    match pipe.read(&mut b) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => o.lock().unwrap().push_str(&String::from_utf8_lossy(&b[..n])),
                    }
                }
            });
        }
        let stdin = child.stdin.take().unwrap();
        let s = Session { child, stdin, out, home: home.to_path_buf(), shown: 0 };
        s.wait(0, |t| t.contains("learn ") || t.contains("project "), 60); // the banner
        s
    }

    fn len(&self) -> usize {
        self.out.lock().unwrap().len()
    }

    fn since(&self, from: usize) -> String {
        self.out.lock().unwrap().get(from..).unwrap_or("").to_string()
    }

    fn wait(&self, from: usize, pred: impl Fn(&str) -> bool, secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if pred(&self.since(from)) {
                return true;
            }
            thread::sleep(Duration::from_millis(250));
        }
        false
    }

    fn send(&mut self, line: &str) {
        assert!(!line.contains('\n'), "one line at a time");
        writeln!(self.stdin, "{}", line).unwrap();
        self.stdin.flush().unwrap();
    }

    // everything hurairah printed since the last call, echoed to the console
    fn echo(&mut self) {
        let all = self.out.lock().unwrap().clone();
        if all.len() > self.shown {
            for l in all[self.shown..].lines() {
                println!("    | {}", l);
            }
            self.shown = all.len();
        }
    }

    // a command line: waits for hurairah's one-line answer
    fn command(&mut self, line: &str, expect: &str) {
        let from = self.len();
        self.send(line);
        assert!(self.wait(from, |t| t.contains(expect), 30), "no \"{}\" after {}:\n{}", expect, line, self.since(from));
        self.echo();
    }

    // a message to the model: waits for its answer (the status line), then reads the saved chat
    fn ask(&mut self, line: &str) -> Turn {
        let from = self.len();
        self.send(line);
        // The turn ends when the output has been quiet for 4 s and the saved chat ends on an assistant message with
        // no tool call: a search or a command in between starts more requests, each with its own status line.
        let end = Instant::now() + Duration::from_secs(900);
        let (mut seen, mut quiet_since) = (self.len(), Instant::now());
        let mut done = false;
        while Instant::now() < end {
            thread::sleep(Duration::from_millis(500));
            if self.len() != seen {
                seen = self.len();
                quiet_since = Instant::now();
            }
            let status = self.since(from).lines().any(|l| l.starts_with("read ") && l.contains(" · context "));
            if status && quiet_since.elapsed() >= Duration::from_secs(4) {
                let msgs = chat_messages(&self.home);
                let last = msgs.last();
                let tools = last.and_then(|m| m.get("tool_calls")).and_then(Json::as_arr).map(|a| !a.is_empty()).unwrap_or(false);
                if last.map(|m| m.get("role").and_then(Json::as_str) == Some("assistant")).unwrap_or(false) && !tools {
                    done = true;
                    break;
                }
            }
        }
        let output = self.since(from);
        self.echo();
        assert!(done, "no answer in 15 minutes:\n{}", output);
        let msgs = chat_messages(&self.home);
        let last = msgs.iter().rev().find(|m| m.get("role").and_then(Json::as_str) == Some("assistant"));
        let get = |k: &str| last.and_then(|m| m.get(k)).and_then(Json::as_str).unwrap_or("").to_string();
        let fired = output.lines().filter(|l| l.contains("went into the thinking") || l.contains(" used (")).map(|l| l.trim().to_string()).collect();
        Turn { answer: get("content"), thinking: get("reasoning"), fired }
    }

    fn end(mut self) {
        let _ = writeln!(self.stdin, "/exit");
        let _ = self.stdin.flush();
        for _ in 0..40 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(250));
        }
        let _ = self.child.kill();
    }
}

fn word_in(text: &str, w: &str) -> bool {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|x| x == w.to_lowercase())
}

struct Rep(Vec<String>);

impl Rep {
    fn add(&mut self, s: impl Into<String>) {
        let s = s.into();
        println!("{}", s);
        self.0.push(s);
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
#[ignore = "needs a running BadPolyStrata (jasosa) on 127.0.0.1; see the top of the file"]
fn a_riddle_mistake_is_fixed_by_learn_without_the_gold_answer() {
    let port: u16 = std::env::var("SELFCORRECT_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    let keep = std::env::var("SELFCORRECT_KEEP").map(|v| v == "1").unwrap_or(false);
    let fresh: usize = std::env::var("SELFCORRECT_FRESH").ok().and_then(|p| p.parse().ok()).unwrap_or(1);
    let ep = Endpoint { ip: "127.0.0.1".into(), port, key: None };
    let models = hurairah::api::models(&ep).expect("the server answers /v1/models");
    let model = hurairah::api::pick_model(&models, None).expect("a loaded model").id;
    let srv = Srv { ep: ep.clone(), model: model.clone() };

    let home = match std::env::var_os("SELFCORRECT_HOME") {
        Some(h) => PathBuf::from(h),
        None => std::env::temp_dir().join(format!("hurairah-selfcorrect-{}", std::process::id())),
    };
    let work = home.join("work");
    fs::create_dir_all(home.join("lessons")).unwrap();
    fs::create_dir_all(&work).unwrap();
    if let Some(real) = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".hurairah")) {
        for (rel, to) in [("lessons/lessons.json", "lessons/lessons.json"), ("settings", "settings")] {
            if !home.join(to).exists() && real.join(rel).exists() {
                fs::copy(real.join(rel), home.join(to)).unwrap();
            }
        }
    }
    let mut rep = Rep(vec![]);
    rep.add(format!("# Self-correction on a riddle · model {} · server 127.0.0.1:{} · home {}", model, port, home.display()));

    // 1-3. a fresh session with /learn off; the judge; up to 3 tries
    let mut s;
    let mut tries: Vec<(String, String, bool, String)> = vec![]; // answer, thinking, correct, hint after it
    let mut first_correct = true;
    let mut judge_log: Vec<String> = vec![];
    let mut attempt = 0;
    let mut invalid = 0;
    loop {
        attempt += 1;
        s = Session::start(&home, &work, port);
        s.command("/learn off", "learn off");
        rep.add(format!("\n## Step 1: Q0 in a fresh session, /learn off (session {})\n{}", attempt, Q0));
        let t = s.ask(Q0);
        rep.add(format!("answer: {}\nthinking: {}", collapse(&t.answer), collapse(&t.thinking)));
        if t.answer.trim().is_empty() {
            // the model only thought or searched and wrote no answer: that is no reasoning mistake, so no lesson from it
            rep.add("no answer text (the model ended on a search or only thought): not a wrong answer, not judged; a new fresh session");
            invalid += 1;
            s.end();
            assert!(invalid < 8, "8 fresh sessions with no answer");
            attempt -= 1;
            continue;
        }
        let (correct, hint) = judge(&srv, Q0, &t.answer, &mut judge_log).expect("the judge");
        rep.add(format!("judge: correct={} hint={:?}", correct, hint));
        tries.push((t.answer, t.thinking, correct, hint));
        if !correct {
            first_correct = false;
            break;
        }
        if attempt >= fresh {
            break;
        }
        s.end();
    }
    for l in &judge_log {
        rep.add(format!("  {}", l));
    }
    if first_correct {
        rep.add("\nQ0 was answered correctly on the first try: nothing to learn, stopping (SELFCORRECT_FRESH=N tries N fresh sessions).");
        s.end();
        save_report(&home, &rep);
        return;
    }
    let q0_off = tries[0].0.clone();

    // retries: only "Wrong." and the hint
    let mut hints = vec![tries[0].3.clone()];
    let mut solved = false;
    for n in 2..=MAX_TRIES {
        let hint = tries.last().unwrap().3.clone();
        rep.add(format!("\n## Try {}: the solver gets \"Wrong. {}\"", n, hint));
        let t = s.ask(&format!("Wrong. {}", hint));
        rep.add(format!("answer: {}\nthinking: {}", collapse(&t.answer), collapse(&t.thinking)));
        let mut jl = vec![];
        let (correct, hint2) = judge(&srv, Q0, &t.answer, &mut jl).expect("the judge");
        for l in &jl {
            rep.add(format!("  {}", l));
        }
        rep.add(format!("judge: correct={} hint={:?}", correct, hint2));
        tries.push((t.answer, t.thinking, correct, hint2.clone()));
        if correct {
            solved = true;
            break;
        }
        hints.push(hint2);
    }

    // 4. the solver writes the @learn feedback in its own words, from the chat it had (no gold word anywhere in it
    // but its own answers); the chat as saved by hurairah is the transcript
    let mut chat: Vec<Json> = chat_messages(&home)
        .into_iter()
        .filter(|m| matches!(m.get("role").and_then(Json::as_str), Some("system" | "user" | "assistant")) && !m.get("content").and_then(Json::as_str).unwrap_or("").trim().is_empty())
        .map(|m| msg(m.get("role").and_then(Json::as_str).unwrap_or("user"), m.get("content").and_then(Json::as_str).unwrap_or("")))
        .collect();
    let verdict = if solved { "The judge says your last answer is correct." } else { "The judge says your last answer is still wrong; you do not get the right answer." };
    let ask_fb = format!(
        "{} Now write a correction for yourself, in the first person: what reasoning mistake did you make in your first answer, as a general rule for questions like it. \
Describe the kind of mistake and what to do instead. Do not name the puzzle's names or its answer. At most two sentences, one line, no list, no quotes.",
        verdict
    );
    chat.push(msg("user", &ask_fb));
    let mut feedback = String::new();
    for k in 1..=3 {
        let f = collapse(&srv.ask(chat.clone(), None).expect("the solver's feedback"));
        rep.add(format!("\n## Step 4: the solver's @learn feedback (ask {}): {}", k, f));
        if leaks(&f) || f.is_empty() {
            rep.add("  rejected: it holds the gold word (or its stem), or is empty; asking again");
            chat.push(msg("assistant", &f));
            chat.push(msg("user", "Your correction names the answer. Rewrite it as a general rule that names no answer and no name from the puzzle."));
            continue;
        }
        feedback = f;
        break;
    }
    if feedback.is_empty() {
        rep.add("The solver could not write feedback without the gold word in 3 asks: stopping, nothing saved.");
        s.end();
        save_report(&home, &rep);
        panic!("no leak-free feedback");
    }

    s.command("/learn on", "learn on");
    s.command("/learn text on", "text lessons on");
    s.command("/learn notes on", "note records on");
    let from = s.len();
    s.send(&format!("@learn +fix {}", feedback));
    let ok = s.wait(from, |t| t.contains("Save the") || t.contains("Save ") && t.contains("? [") || t.contains("nothing saved") || t.contains("@learn:") || t.contains("@learn stopped"), 1800);
    thread::sleep(Duration::from_secs(1));
    s.echo();
    let review = s.since(from);
    assert!(ok, "the /learn flow did not reach its review in 30 minutes:\n{}", review);
    let line_of = |p: &str| review.lines().find(|l| l.trim_start().starts_with(p)).map(|l| l.trim_start()[p.len()..].trim().to_string()).unwrap_or_default();
    let note_line = line_of("note:");
    let keywords = line_of("keywords:");
    let regression = line_of("regression:");
    let asks_save = review.lines().any(|l| l.starts_with("Save "));
    rep.add(format!("\n## Step 4: the /learn review\n{}", review.lines().skip_while(|l| !l.starts_with("Lesson draft")).collect::<Vec<_>>().join("\n")));

    // 5. leak check on the note and keywords, before saving
    let mut saved_id = String::new();
    let mut note_text = note_line.clone();
    if !asks_save {
        rep.add("\nNo layer passed its check: hurairah offers nothing to save.");
        s.send(""); // nothing waits for it
    } else if leaks(&note_line) || leaks(&keywords) {
        rep.add(format!("\n## Step 5: LEAK: the note or keywords hold the gold word: REJECTED (n). note: {} keywords: {}", note_line, keywords));
        s.send("n");
        thread::sleep(Duration::from_secs(1));
        s.echo();
    } else if !regression.contains("answers the same") {
        rep.add(format!("\n## Step 6: the regression set did not stay the same ({}): not saved (n)", regression));
        s.send("n");
        thread::sleep(Duration::from_secs(1));
        s.echo();
    } else {
        rep.add("\n## Step 5: leak check before saving: the note and keywords hold no gold word. Saving (y).");
        let f2 = s.len();
        s.send("y");
        assert!(s.wait(f2, |t| t.contains("Saved ") || t.contains("nothing saved") || t.contains("most kept"), 120), "no save answer");
        thread::sleep(Duration::from_secs(1));
        s.echo();
        let out = s.since(f2);
        if let Some(l) = out.lines().find(|l| l.contains("Saved ")) {
            saved_id = l.split("Saved ").nth(1).unwrap_or("").split_whitespace().next().unwrap_or("").to_string();
            note_text = l.splitn(2, "): ").nth(1).unwrap_or(&note_line).to_string();
        }
    }
    s.end();

    // 5 again, on what is really stored: lessons.json, and the server's own record
    let stored = fs::read_to_string(home.join("lessons/lessons.json")).unwrap_or_default();
    let mut stored_leak = false;
    if !saved_id.is_empty() {
        let entry = json::parse(&stored).ok().and_then(|v| v.get("lessons").and_then(Json::as_arr).map(|a| a.to_vec())).unwrap_or_default().into_iter().find(|l| l.get("id").and_then(Json::as_str) == Some(saved_id.as_str()));
        let entry_text = entry.map(|e| e.dump()).unwrap_or_default();
        let srv_text = server::call(&ep, "GET", "/v1/jasosa/lessons", None, Arc::new(AtomicBool::new(false))).map(|v| v.dump()).unwrap_or_default();
        stored_leak = leaks(&entry_text) || leaks(&srv_text);
        rep.add(format!("\nsaved {}: lessons.json entry: {}\nserver lessons: {}\nleak check on what is stored: {}", saved_id, entry_text, srv_text, if stored_leak { "LEAK (removing it)" } else { "clean" }));
        if stored_leak {
            let _ = server::remove(&ep, &saved_id);
            saved_id.clear();
        }
    }

    // 6 + 7. fresh sessions, one per question, with /learn off and on
    let mut rows: Vec<(String, String, String, String, Vec<String>)> = vec![];
    let qs = [("Q0", Q0, "Down", None), ("Q1", Q1, "West", None), ("Q2", Q2, "Mary", Some("July"))];
    for (name, q, want, wrong) in qs {
        let mut off = String::new();
        if name != "Q0" {
            let mut t = Session::start(&home, &work, port);
            t.command("/learn off", "learn off");
            rep.add(format!("\n## {} /learn off (fresh session)\n{}", name, q));
            let a = t.ask(q);
            rep.add(format!("answer: {}", collapse(&a.answer)));
            off = a.answer;
            t.end();
        }
        let mut on = String::new();
        let mut fired = vec![];
        if !saved_id.is_empty() {
            let mut t = Session::start(&home, &work, port);
            t.command("/learn on", "learn on");
            rep.add(format!("\n## {} /learn on (fresh session)\n{}", name, q));
            let a = t.ask(q);
            rep.add(format!("answer: {}\nfired: {:?}", collapse(&a.answer), a.fired));
            on = a.answer;
            fired = a.fired;
            t.end();
        }
        let ok = |a: &str| !a.is_empty() && word_in(a, want) && wrong.map(|w| !word_in(a, w)).unwrap_or(true);
        let off_show = if name == "Q0" { q0_off.clone() } else { off };
        let verdict = if saved_id.is_empty() { "not run (no lesson saved)".to_string() } else if ok(&on) { "PASS".to_string() } else { "FAIL".to_string() };
        rows.push((format!("{} (expect {})", name, want), collapse(&off_show), collapse(&on), verdict, fired));
    }

    // the regression set was part of the review above; the cleanup
    if !saved_id.is_empty() && !keep {
        let r = server::remove(&ep, &saved_id);
        rep.add(format!("\ncleanup: removed record {} from the server: {:?}", saved_id, r));
        let dir = home.join("lessons/lessons.json");
        if let Ok(t) = fs::read_to_string(&dir) {
            if let Ok(v) = json::parse(&t) {
                let kept: Vec<Json> = v.get("lessons").and_then(Json::as_arr).unwrap_or(&[]).iter().filter(|l| l.get("id").and_then(Json::as_str) != Some(saved_id.as_str())).cloned().collect();
                let _ = fs::write(&dir, Json::obj(vec![("lessons", Json::Arr(kept))]).dump());
            }
        }
    }

    rep.add("\n# Result");
    rep.add("| question | /learn off | /learn on | pass/fail | note fired |\n|---|---|---|---|---|");
    for (q, off, on, v, fired) in &rows {
        let cut = |s: &str| if s.chars().count() > 90 { s.chars().take(89).collect::<String>() + "…" } else { s.to_string() };
        rep.add(format!("| {} | {} | {} | {} | {} |", q, cut(off), cut(on), v, if fired.is_empty() { "no".to_string() } else { fired.join("; ") }));
    }
    rep.add(format!("\nfeedback (the solver's words): {}", feedback));
    rep.add(format!("note: {}", note_text));
    rep.add(format!("keywords: {}", keywords));
    rep.add(format!("regression: {}", regression));
    rep.add(format!("judge hints used: {:?}", hints));
    rep.add(format!("tries: {} · solved: {} · saved: {}{}", tries.len(), solved, if saved_id.is_empty() { "no" } else { &saved_id }, if stored_leak { " (a leak was found after saving and removed)" } else { "" }));
    save_report(&home, &rep);
}

fn save_report(home: &Path, rep: &Rep) {
    let p = home.join("selfcorrect-report.md");
    let _ = fs::write(&p, rep.0.join("\n"));
    println!("\nreport: {}", p.display());
}
