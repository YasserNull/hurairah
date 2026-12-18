// @learn +topic in the REPL: the topic's entry and folder, the learning run on its own thread
// (research/topic.rs does the work), the questions it asks on the way, the summary and the review of
// the lessons its quiz drafted; /learn list and /learn remove for topics; and the summary of a
// matching topic's guide before a message.

use super::*;
use crate::init::probe;
use crate::research::store::Store;
use crate::research::topic::{self, Found, Topic};

// a topic being learned: the run's line, and the user's answer it waits for (with its default)
pub(super) struct TopicRun {
    pub l: Learning,
    pub ask: Option<(Sender<bool>, bool)>,
}

pub(super) struct TopicDone {
    pub done: topic::Done,
    pub folder: PathBuf,
    pub model: String,
}

// the outside world of a topic run: the research engine, the user (through the REPL), commands, the quiz
struct RealIo {
    tx: Sender<Ev>,
    base: flow::Input, // for the quiz's lesson drafts
    cfg: Config,       // research runs start from it
    notes: String,
    system: String, // the quiz's chat requests: include/system.txt and the notes
    approval: bool, // /approval on: "keep going?" is answered yes
}

impl RealIo {
    fn ask_user(&self, q: &str, default: bool) -> bool {
        let (s, r) = mpsc::channel();
        if self.tx.send(Ev::TopicAsk(q.to_string(), default, s)).is_err() {
            return false;
        }
        r.recv().unwrap_or(false)
    }
}

impl topic::Io for RealIo {
    fn say(&mut self, line: &str) {
        let _ = self.tx.send(Ev::TopicSay(line.to_string()));
    }

    fn research(&mut self, question: &str, into: &std::path::Path) -> Result<Vec<Found>, String> {
        let st = Store::create(into, question).map_err(|e| format!("cannot make a folder in {}: {}", into.display(), e))?;
        let mut cfg = self.cfg.clone();
        cfg.question = question.trim().to_string();
        let engine = Engine { ep: self.base.ep.clone(), model: self.base.model.clone(), effort: self.base.effort.clone(), tap: None };
        let mut brain = crate::research::steps::WithNotes { inner: engine, notes: self.notes.clone() };
        let mut web = RealWeb::default();
        let tx = self.tx.clone();
        let mut on = move |e: Event| {
            if let Event::Tool(l) = e {
                let _ = tx.send(Ev::TopicSay(l));
            }
        };
        let st2 = st.clone();
        Run::new(cfg, st, &mut brain, &mut web, &mut on, self.base.cancel.clone()).run();
        Ok(st2.read_jsonl("notes.jsonl").iter().filter_map(topic::found_from).collect())
    }

    fn approve(&mut self, question: &str) -> bool {
        self.ask_user(question, true)
    }

    fn run(&mut self, cmd: &str, dir: &std::path::Path) -> Result<(Option<i32>, String), String> {
        let ran = tools::command::run(&crate::init::in_root(dir, cmd), topic::RUN_LIMIT, &self.base.cancel)?;
        if self.base.cancel.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        let code = if ran.stopped.is_some() { None } else { ran.code };
        let mut out = ran.output.clone();
        if let Some(w) = &ran.stopped {
            out.push_str(&format!("\n({})", w));
        }
        Ok((code, out))
    }

    fn quiz(&mut self, probes: &[probe::Probe]) -> (Vec<probe::Tried>, bool) {
        let base = &self.base;
        let tx = self.tx.clone();
        let req_for = |p: &probe::Probe| probe::answer_request(&base.model, &self.system, &p.q, base.effort.as_deref());
        probe::run(
            probes,
            &base.cancel,
            |s| {
                let _ = tx.send(Ev::TopicSay(format!("quiz: {}", s)));
            },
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
                flow::run(&inp, |s| {
                    let _ = tx.send(Ev::TopicSay(format!("quiz {} · {}", i + 1, s)));
                })
            },
        )
    }

    fn keep_going(&mut self) -> bool {
        if self.approval {
            self.say("3 rounds found nothing new: keeping going (auto approval; ctrl+c stops)");
            return true;
        }
        self.ask_user("3 rounds found nothing new: keep going? [y/N]", false)
    }
}

impl Repl {
    fn topic_dir(&self) -> PathBuf {
        topic::dir(self.project_root().as_deref())
    }

    // @learn +topic: a topic needs /research on; one learned before goes on in its folder after asking
    pub(super) fn topic_start(&mut self, text: String, tx: &Sender<Ev>) -> Step {
        let (d, b, red, r) = (self.c(DIM), self.c(BOLD), self.c(RED), self.c(RESET));
        if !self.sw.research {
            out(&format!("{}learning a topic needs /research on; it is off, so nothing started{}\n\n", d, r));
            return Step::Idle;
        }
        if !crate::research::proc::have("curl") {
            out(&format!("{}error: learning a topic needs curl (apt install curl, or pkg install curl on Termux){}\n", red, r));
            return Step::Idle;
        }
        let dir = self.topic_dir();
        let topics = topic::load(&dir);
        if let Some(t) = topic::find_named(&topics, &text) {
            out(&format!("{}{} \"{}\" was learned before ({} rounds): go on in its folder? [Y/n]{} ", b, t.id, t.name, t.rounds, r));
            if !self.tty {
                out("\n");
            }
            return Step::TopicAgain(Box::new(t.clone()));
        }
        let t = topic::new_topic(&topics, &text);
        let mut all = topics;
        all.push(t.clone());
        if let Err(e) = topic::save(&dir, &all) {
            out(&format!("{}could not write {}: {}{}\n\n", red, dir.join("topics.json").display(), e, r));
            return Step::Idle;
        }
        self.topic_spawn(t, tx)
    }

    pub(super) fn topic_again_line(&mut self, t: Topic, line: &str, tx: &Sender<Ev>) -> Step {
        match line.trim().to_lowercase().as_str() {
            "" | "y" | "yes" => self.topic_spawn(t, tx),
            _ => {
                out(&format!("{}nothing started{}\n\n", self.c(DIM), self.c(RESET)));
                Step::Idle
            }
        }
    }

    fn topic_spawn(&mut self, t: Topic, tx: &Sender<Ev>) -> Step {
        let d = self.c(DIM);
        let r = self.c(RESET);
        let dir = self.topic_dir();
        let folder = topic::folder(&dir, &t);
        out(&format!("{}learning {} \"{}\" · folder {} · ctrl+c stops, then the summary and the lessons it drafted{}\n", d, t.id, t.name, folder.display(), r));
        let cancel = Arc::new(AtomicBool::new(false));
        let mut cfg = Config::new(&t.name, self.model.ctx);
        // each subtopic is one research run: shorter than a research of its own
        cfg.idle = Duration::from_secs((self.idle_minutes * 60).min(600));
        cfg.searx = self.searx.clone();
        cfg.notes = self.notes;
        cfg.planner = self.sw.todo;
        let notes = self.notes_block();
        let base = flow::Input {
            ep: self.ep.clone(),
            model: self.model.id.clone(),
            judge_effort: self.judge_effort(),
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
            project: self.project_name(),
            scope: None,
            chat: None,
            targets: vec![],
            target: None,
            cancel: cancel.clone(),
        };
        let io = RealIo { tx: tx.clone(), system: system_text(SYSTEM, &notes), base, cfg, notes: notes.clone(), approval: self.sw.approval };
        // auto approval: the test programs run without asking (/command off still runs none)
        let command = if self.sw.approval && self.sw.command != CommandMode::Off { CommandMode::Auto } else { self.sw.command };
        let tx = tx.clone();
        thread::spawn(move || {
            let t2 = tx.clone();
            let (folder2, model, dir2) = (folder.clone(), io.base.model.clone(), dir.clone());
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let mut io = io;
                let mut brain = Engine { ep: io.base.ep.clone(), model: io.base.model.clone(), effort: io.base.effort.clone(), tap: None };
                let cancel = io.base.cancel.clone();
                let mut l = topic::Learner { dir: folder2, topic: t, brain: &mut brain, io: &mut io, command, notes, cancel };
                l.run()
            }));
            match res {
                Ok(done) => {
                    // the entry keeps its keywords and rounds for the next message and the next run
                    let mut all = topic::load(&dir2);
                    if let Some(e) = all.iter_mut().find(|x| x.id == done.topic.id) {
                        *e = done.topic.clone();
                    }
                    let _ = topic::save(&dir2, &all);
                    let _ = t2.send(Ev::TopicEnd(Box::new(TopicDone { done, folder, model })));
                }
                Err(_) => {
                    let _ = t2.send(Ev::TopicSay("the topic run crashed".into()));
                    let done = topic::Done { topic: Topic { id: String::new(), name: String::new(), slug: String::new(), created: 0, keywords: vec![], rounds: 0 }, rounds: 0, new_claims: 0, counts: [0; 4], tests: (0, 0), quiz: vec![], stopped: false, reason: "the topic run crashed".into() };
                    let _ = t2.send(Ev::TopicEnd(Box::new(TopicDone { done, folder, model })));
                }
            }
        });
        Step::Topic(TopicRun { l: Learning { cancel, started: Instant::now(), phase: String::new() }, ask: None })
    }

    // a question from the run: shown, and the answer is sent back when it comes
    pub(super) fn topic_ask(&self, t: &mut TopicRun, q: &str, default: bool, reply: Sender<bool>) {
        let (b, r) = (self.c(BOLD), self.c(RESET));
        if self.tty && !t.l.phase.is_empty() {
            out("\n");
            t.l.phase.clear();
        }
        out(&format!("{}{}{} ", b, q, r));
        if !self.tty {
            out("\n");
        }
        t.ask = Some((reply, default));
    }

    pub(super) fn topic_answer(&self, t: &mut TopicRun, line: &str) {
        if let Some((s, default)) = t.ask.take() {
            let yes = match line.trim().to_lowercase().as_str() {
                "" => default,
                "y" | "yes" => true,
                _ => false,
            };
            let _ = s.send(yes);
        }
    }

    pub(super) fn topic_done(&mut self, l: Learning, td: TopicDone) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        if self.tty && !l.phase.is_empty() {
            out("\n");
        }
        for (i, line) in topic::done_lines(&td.done, &td.folder).iter().enumerate() {
            if i == 0 {
                out(&format!("{}{}{}\n", b, line, r));
            } else {
                out(&format!("{}{}{}\n", d, line, r));
            }
        }
        let total = td.done.quiz.len();
        if probe::savable(&td.done.quiz).is_empty() {
            out("\n");
            return Step::Idle;
        }
        let root = self.project_root().unwrap_or_else(|| td.folder.clone());
        let done = ProbeDone { root, model: td.model, total, tried: td.done.quiz, stopped: false, error: None, topic: true };
        self.probe_review(done)
    }

    // /learn list: the topics of this place (the project's, else the home's)
    pub(super) fn topic_list(&self) {
        let (d, r) = (self.c(DIM), self.c(RESET));
        let topics = topic::load(&self.topic_dir());
        if topics.is_empty() {
            return;
        }
        out(&format!("{}topics:{}\n", d, r));
        for t in topics {
            out(&format!("{} · {} · {} · {} round{} · {}\n", t.id, store::stamp(t.created), t.keywords.join(", "), t.rounds, if t.rounds == 1 { "" } else { "s" }, t.name));
        }
    }

    pub(super) fn topic_remove_ask(&mut self, id: &str) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        let topics = topic::load(&self.topic_dir());
        match topic::find(&topics, id) {
            None => {
                out(&format!("{}no topic {} (/learn list shows them){}\n", d, id, r));
                Step::Idle
            }
            Some(t) => {
                out(&format!("{}Remove {} \"{}\" and its folder? [y/N]{} ", b, t.id, t.name, r));
                if !self.tty {
                    out("\n");
                }
                Step::TopicRemove(Box::new(t.clone()))
            }
        }
    }

    pub(super) fn topic_remove_line(&mut self, t: Topic, line: &str) -> Step {
        let (d, red, r) = (self.c(DIM), self.c(RED), self.c(RESET));
        if !matches!(line.trim().to_lowercase().as_str(), "y" | "yes") {
            out(&format!("{}{} stays{}\n", d, t.id, r));
            return Step::Idle;
        }
        let dir = self.topic_dir();
        let mut topics = topic::load(&dir);
        topics.retain(|x| x.id != t.id);
        if let Err(e) = topic::save(&dir, &topics) {
            out(&format!("{}could not write the topics: {}{}\n", red, e, r));
            return Step::Idle;
        }
        let folder = topic::folder(&dir, &t);
        let _ = std::fs::remove_dir_all(&folder);
        out(&format!("{}removed {}: {}{}\n", d, t.id, t.name, r));
        Step::Idle
    }

    // the guide's verified lines of the topic whose keywords are in the message; None: no topic
    pub(super) fn topic_for(&self, line: &str) -> Option<String> {
        if !self.sw.learn {
            return None;
        }
        let dir = self.topic_dir();
        let topics = topic::load(&dir);
        let (t, _) = topic::pick(&topics, line)?;
        let guide = std::fs::read_to_string(topic::folder(&dir, t).join("guide.md")).ok()?;
        let sum = topic::summary(&guide, topic::SUMMARY_CHARS);
        if sum.trim().is_empty() {
            return None;
        }
        out(&format!("{}· Topic {} used{}\n", self.c(DIM), t.id, self.c(RESET)));
        Some(format!("What was learned about {} (verified claims only):\n{}", t.name, sum))
    }
}
