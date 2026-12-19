// /init in the REPL: the run on its own thread, the review of AGENTS.md and notes, and the questions
// the code could not answer. The work itself is in src/init/.

use super::*;
use crate::init::{self, probe, scan, steps, InitArg, Wrote};
use crate::research::steps::CANCELLED;

// what the /init thread sends back
pub(super) struct InitDone {
    pub root: PathBuf,
    pub files: Vec<scan::FileInfo>,
    pub old: Option<(String, String)>, // the AGENTS.md (or CLAUDE.md) already there: name, text
    pub res: Result<steps::Draft, String>,
}

// a draft waiting for y, e or n, then the questions one by one
pub(super) struct InitPending {
    pub done: InitDone,
    pub draft: steps::Draft,
    pub q: usize,
    pub answers: Vec<(String, String)>,
    pub drafts_only: bool, // "e": answers go to notes.draft.md
    pub checks: Vec<steps::Cmd>, // build and test commands to run before the review
    pub ci: usize,               // the next one
    pub checked: Vec<String>,    // their result lines, for the notes
    pub run_all: bool,           // "a": the rest run without asking
}

// what the project-lessons thread sends back: the probes tried, and the drafts of the wrong answers
pub(super) struct ProbeDone {
    pub root: PathBuf,
    pub model: String,
    pub total: usize, // probes written
    pub tried: Vec<probe::Tried>,
    pub stopped: bool,
    pub error: Option<String>, // the probes could not be written
    pub topic: bool,           // a topic's quiz (its lessons may be general), not /init's probes
}

// what the probes are written from: the root, AGENTS.md and the notes as saved (with the answers)
pub(super) struct ProbeInput {
    root: PathBuf,
    agents: String,
    notes: String,
}

fn probe_input(p: &InitPending) -> ProbeInput {
    ProbeInput { root: p.done.root.clone(), agents: p.draft.agents.clone(), notes: init::add_answers(&p.draft.notes, &p.answers) }
}

pub(super) const UNCHANGED: &str = "unchanged";

impl Repl {
    // a chat with no question yet starts again, so a change to the project shows at once
    pub(super) fn project_now(&mut self) -> &'static str {
        if session::worth_keeping(&self.messages) {
            "new chats use them (/new)"
        } else {
            self.reset();
            "this chat uses them now"
        }
    }

    pub(super) fn init_command(&mut self, a: InitArg, tx: &Sender<Ev>) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        match a {
            InitArg::Bad(s) => out(&format!("{}unknown /init {}: /init, /init again, /init status, /init apply, /init on|off{}\n", d, s, r)),
            InitArg::On(b) => {
                self.sw.project = b;
                self.save_switches();
                let when = if session::worth_keeping(&self.messages) { "from the next chat (/new)" } else { "from this chat" };
                let _ = self.project_now();
                let what = if b { "on: chats start with the project's AGENTS.md and notes" } else { "off: chats start without them" };
                out(&format!("{}project context {}, {}{}\n", d, what, when, r));
            }
            InitArg::Status => match &self.project {
                None => out(&format!("{}no project here: hurairah was started in $HOME or /{}\n", d, r)),
                Some(p) => {
                    let root = p.root.clone();
                    let map = scan::load_map(&init::map_file(&root));
                    let when = init::last_done(&root).map(|t| session::ago(t, now_secs())).unwrap_or_else(|| "never".into());
                    out(&format!("{}{}{}\n", d, super::project_line(p), r));
                    out(&format!("{}last /init: {} · {} files in the map · project context {}{}\n", d, when, map.len(), if self.sw.project { "on" } else { "off" }, r));
                    if !map.is_empty() {
                        let now = scan::scan(&root, &map);
                        let (changed, gone) = scan::changes(&map, &now.files);
                        out(&format!("{}since then: {} changed or new, {} gone{}\n", d, changed.len(), gone.len(), r));
                    }
                    if init::draft_file(&root).exists() {
                        out(&format!("{}a draft is waiting in .hurairah/AGENTS.draft.md: /init apply writes it{}\n", d, r));
                    }
                }
            },
            InitArg::Apply => match &self.project {
                None => out(&format!("{}no project here{}\n", d, r)),
                Some(p) => match init::apply_drafts(&p.root.clone()) {
                    Ok(_) => {
                        init::log(&p.root, "saved", vec![("from", Json::str("drafts"))]);
                        let when = self.project_now();
                        out(&format!("{}wrote AGENTS.md and .hurairah/notes.md from the drafts; {}{}\n", d, when, r));
                    }
                    Err(e) => out(&format!("{}{}{}\n", red, e, r)),
                },
            },
            InitArg::Run | InitArg::Again => return self.init_start(a == InitArg::Again, tx),
        }
        Step::Idle
    }

    pub(super) fn init_start(&mut self, again: bool, tx: &Sender<Ev>) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        let root = match &self.project {
            Some(p) => p.root.clone(),
            None => {
                out(&format!("{}/init needs a project folder: start hurairah inside one (not $HOME or /){}\n", d, r));
                return Step::Idle;
            }
        };
        if let Err(e) = project::ensure(&root) {
            out(&format!("{}could not make {}: {}{}\n", red, project::dir(&root).display(), e, r));
            return Step::Idle;
        }
        if again {
            let _ = std::fs::remove_file(init::knowledge_file(&root));
            let _ = std::fs::remove_file(init::map_file(&root));
        }
        let old = ["AGENTS.md", "CLAUDE.md"].iter().find_map(|n| {
            let t = std::fs::read_to_string(root.join(n)).ok()?;
            if t.trim().is_empty() {
                None
            } else {
                Some((n.to_string(), init::without_marker(&t)))
            }
        });
        out(&format!("{}learning {} · ctrl+c stops and keeps what was learned{}\n", d, root.display(), r));
        let cancel = Arc::new(AtomicBool::new(false));
        let (ep, model, effort, c2, tx) = (self.ep.clone(), self.model.id.clone(), self.effort.clone(), cancel.clone(), tx.clone());
        thread::spawn(move || {
            let t2 = tx.clone();
            let root2 = root.clone();
            let old2 = old.clone();
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _ = t2.send(Ev::InitSay("looking at the files".into()));
                let map = scan::load_map(&init::map_file(&root2));
                let s = scan::scan(&root2, &map);
                let (changed, gone) = scan::changes(&map, &s.files);
                let k = steps::Knowledge::load(&init::knowledge_file(&root2));
                if !map.is_empty() && changed.is_empty() && gone.is_empty() && old2.is_some() {
                    return (s.files, Err(UNCHANGED.to_string()));
                }
                let mut brain = Engine { ep, model, effort, tap: None };
                let mut on = |e: steps::Event| match e {
                    steps::Event::Say(t) => {
                        let _ = t2.send(Ev::InitSay(t));
                    }
                };
                let name = root2.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let mut run = steps::Init {
                    root: &root2,
                    name,
                    brain: &mut brain,
                    on: &mut on,
                    cancel: c2,
                    knowledge_file: Some(init::knowledge_file(&root2)),
                    old_agents: old2.map(|(_, t)| t),
                };
                let (_, res) = run.run(&s, k);
                (s.files, res)
            }))
            .unwrap_or_else(|_| (vec![], Err("/init crashed".into())));
            let _ = tx.send(Ev::InitEnd(Box::new(InitDone { root, files: res.0, old, res: res.1 })));
        });
        Step::Initing(Learning { cancel, started: Instant::now(), phase: String::new() })
    }

    pub(super) fn init_done(&mut self, l: Learning, done: InitDone, tx: &Sender<Ev>) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        if self.tty && !l.phase.is_empty() {
            out("\n");
        }
        if self.init_then.is_some() {
            return self.init_done_auto(l, done, tx);
        }
        let draft = match &done.res {
            Ok(dr) => dr.clone(),
            Err(e) if e == UNCHANGED => {
                out(&format!("{}nothing changed since the last /init ({} files); /init again reads everything{}\n\n", d, done.files.len(), r));
                return Step::Idle;
            }
            Err(e) if e == CANCELLED => {
                init::log(&done.root, "stopped", vec![]);
                out(&format!("{}/init stopped; what it learned is kept in .hurairah/knowledge.json and /init goes on from there{}\n\n", d, r));
                return Step::Idle;
            }
            Err(e) => {
                init::log(&done.root, "failed", vec![("error", Json::str(e))]);
                out(&format!("{}/init: {}{}\n{}what it learned so far is kept; /init tries again from there{}\n\n", red, e, r, d, r));
                return Step::Idle;
            }
        };
        init::log(&done.root, "drafted", vec![("files", Json::Num(done.files.len() as f64))]);
        let checks = init::checks(&draft.commands);
        let p = InitPending { done, draft, q: 0, answers: vec![], drafts_only: false, checks, ci: 0, checked: vec![], run_all: false };
        self.init_next_check(Box::new(p), tx)
    }

    // an automatic /init (the first message in a project with no index): the draft is saved as it is, with no
    // questions, no review and no checks, and the message that was waiting goes. Whatever happens, the index
    // is kept, so the next message does not start /init again.
    fn init_done_auto(&mut self, l: Learning, done: InitDone, tx: &Sender<Ev>) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        let keep_index = |done: &InitDone| {
            if !init::map_file(&done.root).exists() {
                let _ = scan::save_map(&init::map_file(&done.root), &done.files);
            }
        };
        match &done.res {
            Ok(draft) => match init::apply(&done.root, draft, &done.files) {
                Ok(w) => {
                    init::log(&done.root, "saved", vec![("from", Json::str("auto"))]);
                    let what = match w {
                        Wrote::Agents => "wrote AGENTS.md and .hurairah/notes.md",
                        Wrote::Draft(_) => "kept your AGENTS.md (the draft is in .hurairah/AGENTS.draft.md) and wrote .hurairah/notes.md",
                    };
                    let when = self.project_now();
                    out(&format!("{}· learned the project ({} files): {}; {}{}\n", d, done.files.len(), what, when, r));
                }
                Err(e) => {
                    keep_index(&done);
                    out(&format!("{}· /init could not write: {}{}\n", red, e, r));
                }
            },
            Err(e) if e == CANCELLED || l.cancel.load(Ordering::Relaxed) => {
                keep_index(&done);
                init::log(&done.root, "stopped", vec![]);
                out(&format!("{}· /init stopped; the index is kept, /init goes on from what it learned{}\n", d, r));
                return self.after_auto_init(false, tx);
            }
            Err(e) => {
                keep_index(&done);
                init::log(&done.root, "failed", vec![("error", Json::str(e))]);
                out(&format!("{}· /init: {} (the index is kept; /init tries again){}\n", red, e, r));
            }
        }
        let _ = self.refresh_index();
        self.after_auto_init(true, tx)
    }

    // the build and test commands the draft names, by the /command rules, then the review
    pub(super) fn init_next_check(&mut self, mut p: Box<InitPending>, tx: &Sender<Ev>) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        if p.ci >= p.checks.len() || self.sw.command == CommandMode::Off {
            if self.sw.command == CommandMode::Off && !p.checks.is_empty() && p.ci == 0 {
                let list: Vec<String> = p.checks.iter().map(|c| format!("`{}`", c.cmd)).collect();
                out(&format!("{}running commands is off, so /init did not check {} (/command on lets it){}\n", d, list.join(", "), r));
            }
            let lines = std::mem::take(&mut p.checked);
            p.draft.notes = init::add_checks(&p.draft.notes, &lines);
            return self.init_review(p);
        }
        let c = p.checks[p.ci].clone();
        if self.asks() && !p.run_all && !self.commands_ok {
            let why = if c.why.is_empty() { String::new() } else { format!(" · {}", c.why) };
            if self.tty {
                self.show_choice(&format!("{}check?{} {}  {}({}{}){}", b, r, c.cmd, d, c.kind, why, r), &CHECK_CHOICES);
            } else {
                out(&format!("{}check?{} {}  {}({}{}) [enter yes · n no · a yes for all]{}\n", b, r, c.cmd, d, c.kind, why, r));
            }
            return Step::InitCheck(p);
        }
        self.init_run_check(p, tx)
    }

    fn init_run_check(&mut self, p: Box<InitPending>, tx: &Sender<Ev>) -> Step {
        let c = p.checks[p.ci].clone();
        let cmd = init::in_root(&p.done.root, &c.cmd);
        let cancel = Arc::new(AtomicBool::new(false));
        let (c2, tx) = (cancel.clone(), tx.clone());
        let mut l = Learning { cancel, started: Instant::now(), phase: String::new() };
        self.learn_say(&mut l, &format!("checking {}", c.cmd));
        thread::spawn(move || {
            let line = match tools::command::run(&cmd, Duration::from_secs(300), &c2) {
                Ok(ran) => init::check_line(&c.cmd, ran.code, ran.secs, ran.stopped.as_deref(), &ran.output),
                Err(e) => format!("`{}` could not start: {}", c.cmd, e),
            };
            let _ = tx.send(Ev::InitRan(p, line));
        });
        Step::Initing(l)
    }

    pub(super) fn init_ran(&mut self, l: Learning, mut p: Box<InitPending>, line: String, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        if self.tty && !l.phase.is_empty() {
            out("\n");
        }
        out(&format!("{}· {}{}\n", d, line, r));
        init::log(&p.done.root, "checked", vec![("result", Json::str(&line))]);
        p.checked.push(line);
        p.ci += 1;
        if l.cancel.load(Ordering::Relaxed) {
            p.ci = p.checks.len(); // Ctrl+C: no more checks
        }
        self.init_next_check(p, tx)
    }

    // the answer to "check?": Enter or y runs it, a runs the rest too, n skips it, Ctrl+C skips them all
    pub(super) fn init_check_line(&mut self, mut p: Box<InitPending>, ans: &str, tx: &Sender<Ev>) -> Step {
        match ans.trim().to_lowercase().as_str() {
            "" | "y" | "yes" => self.init_run_check(p, tx),
            "a" => {
                p.run_all = true;
                self.init_run_check(p, tx)
            }
            "stop" => {
                p.ci = p.checks.len();
                self.init_next_check(p, tx)
            }
            _ => {
                p.ci += 1;
                self.init_next_check(p, tx)
            }
        }
    }

    fn init_review(&mut self, p: Box<InitPending>) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        let (done, draft) = (&p.done, &p.draft);
        let foreign = done.old.as_ref().map(|(n, _)| n == "AGENTS.md").unwrap_or(false)
            && std::fs::read_to_string(done.root.join("AGENTS.md")).map(|t| !init::is_ours(&t)).unwrap_or(false);
        let title = match (&done.old, foreign) {
            (_, true) => "AGENTS.md (yours stays as it is; this draft goes to .hurairah/AGENTS.draft.md)".to_string(),
            (Some((n, _)), false) if n == "AGENTS.md" => "AGENTS.md (changes)".to_string(),
            _ => "AGENTS.md (new)".to_string(),
        };
        out(&format!("\n{}{}{}\n", b, title, r));
        let lines = match &done.old {
            Some((_, old)) => init::diff_view(&init::diff(old, &draft.agents)),
            None => draft.agents.lines().map(|l| format!("  {}", l)).collect(),
        };
        let max = 60;
        for l in lines.iter().take(max) {
            let color = if l.starts_with("+ ") { self.c("\x1b[32m") } else if l.starts_with("- ") { self.c(RED) } else { "" };
            out(&format!("{}{}{}\n", color, cut(l, self.cols.saturating_sub(1).max(20)), if color.is_empty() { "" } else { r }));
        }
        if lines.len() > max {
            out(&format!("{}  … {} more lines{}\n", d, lines.len() - max, r));
        }
        out(&format!("{}notes.md{} {}(for the model, ~{} tokens){}\n", b, r, d, (draft.notes.chars().count() + 3) / 4, r));
        for l in draft.notes.lines() {
            out(&format!("{}  {}{}\n", d, l, r));
        }
        if !draft.questions.is_empty() {
            out(&format!("{}then {} question{} about what the code could not tell{}\n", d, draft.questions.len(), if draft.questions.len() == 1 { "" } else { "s" }, r));
        }
        out(&format!("{}Save AGENTS.md and notes? [Y/e/n]{} {}(e keeps them as drafts in .hurairah/ to edit, then /init apply){} ", b, r, d, r));
        if !self.tty {
            out("\n");
        }
        Step::InitReview(p)
    }

    fn init_ask(&self, p: &InitPending) {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        out(&format!("{}question {}/{}:{} {}\n{}(type an answer and Enter; Enter alone skips it, ctrl+c stops asking){}\n", b, p.q + 1, p.draft.questions.len(), r, p.draft.questions[p.q], d, r));
    }

    // the answer to the review, or to a question
    pub(super) fn init_line(&mut self, s: Step, line: &str, tx: &Sender<Ev>) -> Step {
        let (d, b, red, r) = (self.c(DIM), self.c(BOLD), self.c(RED), self.c(RESET));
        match s {
            Step::InitReview(mut p) => {
                match line.trim().to_lowercase().as_str() {
                    "" | "y" | "yes" => match init::apply(&p.done.root, &p.draft, &p.done.files) {
                        Ok(w) => {
                            init::log(&p.done.root, "saved", vec![]);
                            let what = match w {
                                Wrote::Agents => "wrote AGENTS.md and .hurairah/notes.md".to_string(),
                                Wrote::Draft(_) => "kept your AGENTS.md, put the draft in .hurairah/AGENTS.draft.md, wrote .hurairah/notes.md".to_string(),
                            };
                            let when = if p.draft.questions.is_empty() { self.project_now() } else { "" };
                            out(&format!("{}{}{}{}{}\n", d, what, if when.is_empty() { "" } else { "; " }, when, r));
                        }
                        Err(e) => {
                            out(&format!("{}could not write: {}{}\n\n", red, e, r));
                            return Step::Idle;
                        }
                    },
                    "n" | "no" => {
                        init::log(&p.done.root, "declined", vec![]);
                        out(&format!("{}nothing written; what was learned stays in .hurairah/knowledge.json{}\n\n", d, r));
                        return Step::Idle;
                    }
                    "e" | "edit" => match init::keep_drafts(&p.done.root, &p.draft, &p.done.files) {
                        Ok(()) => {
                            p.drafts_only = true;
                            init::log(&p.done.root, "drafts kept", vec![]);
                            out(&format!("{}drafts in .hurairah/AGENTS.draft.md and .hurairah/notes.draft.md: edit them, then /init apply{}\n", d, r));
                        }
                        Err(e) => {
                            out(&format!("{}could not write: {}{}\n\n", red, e, r));
                            return Step::Idle;
                        }
                    },
                    _ => {
                        out(&format!("{}Save AGENTS.md and notes? [Y/e/n]{} ", b, r));
                        if !self.tty {
                            out("\n");
                        }
                        return Step::InitReview(p);
                    }
                }
                if p.draft.questions.is_empty() {
                    out("\n");
                    return self.probe_start(probe_input(&p), tx);
                }
                self.init_ask(&p);
                Step::InitAsk(p)
            }
            Step::InitAsk(mut p) => {
                let q = p.draft.questions[p.q].clone();
                p.answers.push((q, line.trim().to_string()));
                p.q += 1;
                if p.q < p.draft.questions.len() {
                    self.init_ask(&p);
                    return Step::InitAsk(p);
                }
                let what = probe_input(&p);
                self.init_answers(*p);
                self.probe_start(what, tx)
            }
            other => other,
        }
    }

    // the answers given so far go into the notes
    pub(super) fn init_answers(&mut self, p: InitPending) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        let n = p.answers.iter().filter(|(_, a)| !a.is_empty()).count();
        if n > 0 {
            let res = if p.drafts_only {
                let f = init::notes_draft_file(&p.done.root);
                let old = std::fs::read_to_string(&f).unwrap_or_default();
                project::write_atomic(&f, &(init::add_answers(&old, &p.answers) + "\n"))
            } else {
                let old = std::fs::read_to_string(project::dir(&p.done.root).join("notes.md")).unwrap_or_default();
                project::save_notes(&p.done.root, &init::add_answers(&old, &p.answers))
            };
            match res {
                Ok(()) => out(&format!("{}{} answer{} added to the notes{}\n", d, n, if n == 1 { "" } else { "s" }, r)),
                Err(e) => out(&format!("{}could not add the answers: {}{}\n\n", red, e, r)),
            }
        }
        if !p.drafts_only {
            let when = self.project_now();
            out(&format!("{}{}{}\n", d, when, r));
        }
        out("\n");
        Step::Idle
    }

    // ---- project lessons from /init's questions ----

    // With /learn on: probes written from AGENTS.md and the notes, each asked as a chat request
    // without AGENTS.md (the chat's thinking level), judged against its fact with thinking off; each
    // wrong answer goes through @learn's flow as a correction (feedback = the fact, kept for the project)
    pub(super) fn probe_start(&mut self, what: ProbeInput, tx: &Sender<Ev>) -> Step {
        if !self.sw.learn {
            return Step::Idle;
        }
        let (d, r) = (self.c(DIM), self.c(RESET));
        out(&format!("{}project lessons: asking what the model knows without AGENTS.md · ctrl+c stops and keeps what is done{}\n", d, r));
        let name = what.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| what.root.display().to_string());
        // the chat's system message for this project, without AGENTS.md: the root and the notes
        let (notes, notes_cut) = project::cut(&what.notes, project::NOTES_MAX);
        let bare = Project { root: what.root.clone(), id: String::new(), agents: None, agents_cut: false, notes: notes.trim().to_string(), notes_cut };
        let system = system_text(SYSTEM, &bare.block());
        let judge_effort = if self.model.efforts.iter().any(|e| e == "none") { Some("none".to_string()) } else { None };
        let cancel = Arc::new(AtomicBool::new(false));
        let base = flow::Input {
            ep: self.ep.clone(),
            model: self.model.id.clone(),
            judge_effort,
            effort: self.effort.clone(),
            req: Json::Null,
            question: String::new(),
            thinking: String::new(),
            answer: String::new(),
            feedback: String::new(),
            both: false,
            jasosa: self.jasosa.clone(),
            notes_on: self.sw.learn_notes,
            text_on: self.sw.learn_text,
            saved: self.lessons_all(),
            note: None,
            project: Some(name.clone()),
            scope: Some(true),
            chat: None,
            targets: vec![],
            target: None,
            cancel: cancel.clone(),
        };
        let tx = tx.clone();
        thread::spawn(move || {
            let t2 = tx.clone();
            let (root, model) = (what.root.clone(), base.model.clone());
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let say = |s: &str| {
                    let _ = t2.send(Ev::InitSay(s.to_string()));
                };
                say("writing questions from AGENTS.md and the notes");
                let mut brain = Engine { ep: base.ep.clone(), model: base.model.clone(), effort: base.effort.clone(), tap: None };
                let probes = match probe::write(&mut brain, &name, &what.agents, &what.notes, &base.cancel) {
                    Ok(p) => p,
                    Err(e) if e == CANCELLED => return (0, vec![], true, None),
                    Err(e) => return (0, vec![], false, Some(e)),
                };
                let req_for = |p: &probe::Probe| probe::answer_request(&base.model, &system, &p.q, base.effort.as_deref());
                let (tried, stopped) = probe::run(
                    &probes,
                    &base.cancel,
                    say,
                    |p| {
                        let r = learn::server::ask(&base.ep, &req_for(p), None, base.cancel.clone())?;
                        Ok(probe::Asked { thinking: r.reasoning, answer: r.content })
                    },
                    |p, a| {
                        let shown = if a.answer.trim().is_empty() { &a.thinking } else { &a.answer };
                        let req = api::chat_request(&base.model, &probe::judge_request(&p.q, &p.fact, shown), base.judge_effort.as_deref());
                        let v = learn::server::ask(&base.ep, &req, None, base.cancel.clone())?;
                        probe::verdict(if v.content.trim().is_empty() { &v.reasoning } else { &v.content })
                    },
                    |i, p, a| {
                        let mut inp = base.clone();
                        inp.req = req_for(p);
                        inp.question = p.q.clone();
                        inp.thinking = a.thinking.clone();
                        inp.answer = a.answer.clone();
                        inp.feedback = p.fact.clone();
                        flow::run(&inp, |s| say(&format!("question {} · {}", i + 1, s)))
                    },
                );
                (probes.len(), tried, stopped, None)
            }))
            .unwrap_or_else(|_| (0, vec![], false, Some("the project lessons crashed".into())));
            let _ = tx.send(Ev::ProbeEnd(Box::new(ProbeDone { root, model, total: res.0, tried: res.1, stopped: res.2, error: res.3, topic: false })));
        });
        Step::Probing(Learning { cancel, started: Instant::now(), phase: String::new() })
    }

    pub(super) fn probe_done(&mut self, l: Learning, done: ProbeDone) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        if self.tty && !l.phase.is_empty() {
            out("\n");
        }
        if let Some(e) = &done.error {
            init::log(&done.root, "probes failed", vec![("error", Json::str(e))]);
            out(&format!("{}project lessons: {}{}\n\n", red, e, r));
            return Step::Idle;
        }
        let wrong = done.tried.iter().filter(|t| matches!(t.verdict, probe::Verdict::Fail(_))).count();
        let drafts = probe::savable(&done.tried);
        init::log(
            &done.root,
            "probed",
            vec![("questions", Json::Num(done.total as f64)), ("asked", Json::Num(done.tried.len() as f64)), ("wrong", Json::Num(wrong as f64)), ("drafts", Json::Num(drafts.len() as f64)), ("stopped", Json::Bool(done.stopped))],
        );
        if done.total == 0 {
            let why = if done.stopped { "stopped before any question" } else { "the model wrote no questions" };
            out(&format!("{}project lessons: {}{}\n\n", d, why, r));
            return Step::Idle;
        }
        self.probe_review(done)
    }

    fn question_of(done: &ProbeDone) -> &'static str {
        if done.topic {
            probe::TOPIC_QUESTION
        } else {
            probe::QUESTION
        }
    }

    // the drafts and the question; nothing to save: nothing asked
    pub(super) fn probe_review(&mut self, done: ProbeDone) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        let drafts = probe::savable(&done.tried);
        let lines = if done.topic {
            probe::review_lines_as("Lessons from the quiz", "without the topic's notes", &done.tried, done.total, done.stopped)
        } else {
            probe::review_lines(&done.tried, done.total, done.stopped)
        };
        for (i, line) in lines.iter().enumerate() {
            if i == 0 {
                out(&format!("{}{}{}\n", b, line, r));
            } else {
                out(&format!("{}\n", line));
            }
        }
        if drafts.is_empty() {
            out(&format!("{}no lesson to save{}\n\n", d, r));
            return Step::Idle;
        }
        out(&format!("{}{}{}\n", b, Self::question_of(&done), r));
        Step::ProbeReview(Box::new(done))
    }

    // the answer to the review: all, some by number, or none
    pub(super) fn probe_line(&mut self, done: Box<ProbeDone>, line: &str) -> Step {
        let (d, b, red, r) = (self.c(DIM), self.c(BOLD), self.c(RED), self.c(RESET));
        let drafts = probe::savable(&done.tried);
        let chosen = match probe::pick(line, drafts.len()) {
            Some(v) => v,
            None => {
                out(&format!("{}{}{}\n", b, Self::question_of(&done), r));
                return Step::ProbeReview(done);
            }
        };
        if chosen.is_empty() {
            out(&format!("{}no {}lesson saved{}\n\n", d, if done.topic { "" } else { "project " }, r));
            return Step::Idle;
        }
        for k in chosen {
            let t = &done.tried[drafts[k]];
            if let Some(Ok(dr)) = &t.lesson {
                match flow::keep(&self.ep, dr, &t.probe.q, &t.probe.fact, &done.model, Some(&done.root)) {
                    Ok(kept) => self.kept_line(&kept, &dr.note),
                    Err(e) => out(&format!("{}{}: {}{}\n", red, k + 1, e, r)),
                }
            }
        }
        out("\n");
        Step::Idle
    }
}
