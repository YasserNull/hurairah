// /init in the REPL: the run on its own thread, the review of AGENTS.md and notes, and the questions
// the code could not answer. The work itself is in src/init/.

use super::*;
use crate::init::{self, scan, steps, InitArg, Wrote};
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
}

pub(super) const UNCHANGED: &str = "unchanged";

impl Repl {
    // a chat with no question yet starts again, so a change to the project shows at once
    fn project_now(&mut self) -> &'static str {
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

    fn init_start(&mut self, again: bool, tx: &Sender<Ev>) -> Step {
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

    pub(super) fn init_done(&mut self, l: Learning, done: InitDone) -> Step {
        let (d, b, red, r) = (self.c(DIM), self.c(BOLD), self.c(RED), self.c(RESET));
        if self.tty && !l.phase.is_empty() {
            out("\n");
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
        Step::InitReview(Box::new(InitPending { done, draft, q: 0, answers: vec![], drafts_only: false }))
    }

    fn init_ask(&self, p: &InitPending) {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        out(&format!("{}question {}/{}:{} {}\n{}(type an answer and Enter; Enter alone skips it, ctrl+c stops asking){}\n", b, p.q + 1, p.draft.questions.len(), r, p.draft.questions[p.q], d, r));
    }

    // the answer to the review, or to a question
    pub(super) fn init_line(&mut self, s: Step, line: &str) -> Step {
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
                    return Step::Idle;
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
                self.init_answers(*p)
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
}
