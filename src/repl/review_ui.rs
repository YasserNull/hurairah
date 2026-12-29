// /code-reviewer in the REPL: a part starts (a step of /steps, or the user's message when no step drives the
// work) with a snapshot of the project's files; when the part is over (the step's check has run, or the answer
// is done) the reviewer reads what changed, at the end of the chat. Its findings go back to the model as a turn
// that fixes them and runs the check again; after review::MAX_ROUNDS such turns one more review says what is
// still open, which is written to .hurairah/review.md. A part that changed no code is not reviewed.

use super::*;
use super::compact_ui::{too_long, Then};
use crate::review::{self, diff};

pub(super) struct Part {
    pub text: String,         // the step, or the user's message
    pub snap: diff::Snapshot, // the project's files when the part started
    pub round: usize,         // reviews asked so far for this part
}

impl Repl {
    // a helper's request at the end of the chat, on its own thread: the chat exactly as the main request sends
    // it (system prompt, tools, messages), then the helper's message with its note, so the server reads only
    // that message and the chat's next turn goes on from the same cache
    pub(super) fn in_chat_thread(&self, msgs: Vec<Json>, note: &str, done: impl FnOnce(Result<String, String>) + Send + 'static) -> Step {
        let cancel = Arc::new(AtomicBool::new(false));
        let (sys, worker_defs) = self.chat_parts();
        let full = self.cut_old();
        let chat = tools::wire(&self.messages, &sys, self.mode, full);
        // the tools the turn's first request will offer (its count of calls starts again at 0); a worker's are fixed
        let defs = match worker_defs {
            Some(d) => d,
            None if self.mode == Mode::Native => tools::defs(&self.sw),
            None => Json::Arr(vec![]),
        };
        let req = api::chat_request_tools(&self.model.id, &crate::advisor::in_chat_with(chat, msgs, note), self.judge_effort().as_deref(), Some(&defs));
        let (ep, c2) = (self.ep.clone(), cancel.clone());
        thread::spawn(move || done(learn::server::ask(&ep, &req, None, c2).map(|v| if v.content.trim().is_empty() { v.reasoning } else { v.content })));
        Step::Learning(Learning { cancel, started: Instant::now(), phase: String::new() })
    }

    fn review_on(&self) -> bool {
        // the fix turns run the part's check, so commands have to be on
        self.sw.review && self.sw.command.on()
    }

    // a part of the work starts: the files as they are now, to see later what it changed
    pub(super) fn part_start(&mut self, text: &str) {
        self.part = None;
        if !self.review_on() || text.trim().is_empty() {
            return;
        }
        let Some(root) = self.project_root() else { return };
        let t = Instant::now();
        let snap = diff::take(&root);
        crate::debuglog::log("review snapshot", vec![("files", Json::Num(snap.files.len() as f64)), ("ms", Json::Num(t.elapsed().as_millis() as f64))]);
        self.part = Some(Part { text: text.trim().chars().take(600).collect(), snap, round: 0 });
    }

    // the part is over: when it changed code, the reviewer reads it (Some: its request is running)
    pub(super) fn review_part(&mut self, tx: &Sender<Ev>) -> Option<Step> {
        if !self.review_on() {
            self.part = None;
            return None;
        }
        let small = self.small_work();
        // small work is not read again after its fix: its test comes right after
        if small && self.sw.tests && !self.testing && self.part.as_ref().map(|p| p.round > 0).unwrap_or(false) {
            self.part = None;
            return None;
        }
        let Some(root) = self.project_root() else {
            self.part = None;
            return None;
        };
        let p = self.part.as_mut()?;
        let mut after = diff::take(&root);
        // what was made only to test the work is no part of it: a real run's testing turn wrote a tool that sends clicks,
        // and more than an hour went into reviews and fixes of that tool, for a calculator that was done
        if let Some(b) = &self.before_test {
            for f in diff::made_for_test(b, &after) {
                after.files.remove(&f);
                p.snap.files.remove(&f);
            }
            // (and one that was taken away again when the test was over)
            p.snap.files.retain(|f, _| b.contains(f) || after.files.contains_key(f));
        }
        let changes = diff::text(&p.snap, &after, review::MAX_DIFF);
        if changes.trim().is_empty() {
            self.part = None;
            return None;
        }
        let files = diff::paths(&p.snap, &after);
        let round = p.round + 1;
        let msgs = review::request(&if small { format!("{}\n{}", p.text, review::SMALL) } else { p.text.clone() }, &changes, round);
        // no room for it at the end of the chat: a real run's review was refused by the server (32445 tokens of 32036) and
        // the work went on unreviewed. The chat is compacted first, which its next turn needed anyway
        let need = self.next_prompt() + crate::compact::estimate(&msgs) + review::ANSWER_ROOM;
        if self.model.ctx.map(|c| need > c).unwrap_or(false) && self.sw.compact > 0 && self.grew() {
            out(&format!("{}· code review: no room for it at the end of the chat, so the chat is compacted first{}\n", self.c(DIM), self.c(RESET)));
            return Some(self.compact_start(Then::Review, tx));
        }
        if let Some(p) = self.part.as_mut() {
            p.round = round;
        }
        let what = if round == 1 { "reading what this part changed".to_string() } else { format!("reading the part again after the fixes (review {})", round) };
        out(&format!("{}· code review: {} ({}){}\n", self.c(DIM), what, cut(&files.join(", "), 100), self.c(RESET)));
        self.sum.reviews += 1;
        let tx2 = tx.clone();
        Some(self.in_chat_thread(msgs, review::NOTE, move |res| {
            let _ = tx2.send(Ev::ReviewEnd(res));
        }))
    }

    // the chat was compacted to make room for the review: it is asked now
    pub(super) fn review_again(&mut self, tx: &Sender<Ev>) -> Step {
        match self.review_part(tx) {
            Some(s) => s,
            None => self.after_review(tx),
        }
    }

    // the reviewer's answer: nothing to fix (the work goes on), findings (a turn that fixes them), or, after
    // the last round of fixes, what is still open (written down, and the work goes on)
    pub(super) fn review_done(&mut self, l: Learning, res: Result<String, String>, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        let text = match res {
            Err(e) if e == "stopped" || l.cancel.load(Ordering::Relaxed) => {
                out(&format!("{}code review stopped{}\n\n", d, r));
                self.part = None;
                self.drive = None;
                self.stopped_request = true;
                self.end_jobs();
                return Step::Idle;
            }
            // it took more tokens than this side guessed: once more, after a compaction (then nothing is new since the last one)
            Err(e) if too_long(&e) && self.part.is_some() && self.sw.compact > 0 && self.grew() => {
                out(&format!("{}· code review: the server says it is longer than the context ({}): the chat is compacted first{}\n", d, cut(&e, 120), r));
                if let Some(p) = self.part.as_mut() {
                    p.round -= 1;
                }
                self.sum.reviews = self.sum.reviews.saturating_sub(1);
                return self.compact_start(Then::Review, tx);
            }
            Err(e) => {
                out(&format!("{}· code review failed ({}): the work goes on without it{}\n", d, cut(&e, 100), r));
                self.part = None;
                return self.after_review(tx);
            }
            Ok(t) => t,
        };
        let found = review::parse(&text);
        let Some(p) = self.part.as_ref() else { return self.after_review(tx) };
        let (step, round) = (p.text.clone(), p.round);
        crate::debuglog::log("review", vec![("round", Json::Num(round as f64)), ("found", Json::Num(found.len() as f64)), ("answer", crate::debuglog::text(&text))]);
        out(&format!("{}· code review: {}{}\n", d, review::summary(&found), r));
        if found.is_empty() {
            self.part = None;
            return self.after_review(tx);
        }
        for f in &found {
            out(&format!("{}  {}{}\n", d, cut(&f.line(), 200), r));
        }
        if round <= review::MAX_ROUNDS {
            self.sum.found += found.len() as u64;
            out(&format!("{}· fixing what the review found (round {} of {}){}\n", d, round, review::MAX_ROUNDS, r));
            return self.submit_now(&review::fix_prompt(&step, &found, round), tx);
        }
        // the last round of fixes is done and this is still open: written down, not fixed again
        self.sum.left += found.len() as u64;
        let files = self.part.as_ref().zip(self.project_root()).map(|(p, root)| diff::paths(&p.snap, &diff::take(&root))).unwrap_or_default();
        if let Some(root) = self.project_root() {
            let path = crate::project::dir(&root).join("review.md");
            match review::log(&path, &store::stamp(now_secs()), &step, &files, &found) {
                Ok(()) => out(&format!("{}· {} still open after {} rounds of fixes: written to .hurairah/review.md{}\n", d, found.len(), review::MAX_ROUNDS, r)),
                Err(e) => out(&format!("{}· could not write .hurairah/review.md: {}{}\n", d, e, r)),
            }
        }
        self.part = None;
        self.after_review(tx)
    }

    // the review of a part is over: the step is closed and the next one goes, or the request ends as usual
    // (its testing turn, then the jobs and the summary line)
    fn after_review(&mut self, tx: &Sender<Ev>) -> Step {
        if self.drive.is_some() {
            if let Some(s) = self.next_step(tx) {
                return s;
            }
        }
        // (after_answer reviews nothing again: the part is over). A testing turn's result counts after its review too: a
        // real run's test ended with `Result: fails`, its changes were reviewed, and the request ended as done
        self.part = None;
        self.after_answer(tx)
    }
}
