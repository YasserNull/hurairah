// /compact and /auto-compact in the REPL (see compact.rs). Before each request of the main chat (or of a /fission
// worker) the next prompt's size is guessed: the server's count for the last prompt and its answer, and what was
// added since. At /auto-compact's percent of the context the model first writes a summary, at the end of the chat
// as it is (the same start as the last request, so the server reads only the summary request), then the chat goes
// on from the summary. With too little room left for a summary, or when it fails, the chat goes on from what is kept
// word for word. A request the server refuses as too long for the context is compacted that way and sent once more.

use super::*;
use crate::compact;

// what goes on once the chat is compacted
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Then {
    Idle,   // /compact: nothing
    Ask,    // a turn is under way: its request
    Review, // the code review, which had no room at the end of the chat
}

impl Repl {
    // the next prompt's size in tokens, as near as this side can tell
    pub(super) fn next_prompt(&self) -> u64 {
        let from = self.used_len.min(self.messages.len());
        let base = if self.prompt_used > 0 { self.prompt_used } else { (self.system_text(self.mode).len() / 3) as u64 };
        let added = if self.prompt_used > 0 { compact::estimate(&self.messages[from..]) } else { compact::estimate(&self.messages) };
        base + added
    }

    // the old way, kept for /auto-compact off: near the end of the context older tool results are cut
    pub(super) fn cut_old(&self) -> bool {
        self.sw.compact == 0 && self.model.ctx.map(|c| self.prompt_used * 10 > c * 8).unwrap_or(false)
    }

    // something new since the last compaction (a compacted chat that is still large is not compacted again and again)
    pub(super) fn grew(&self) -> bool {
        let real = self.messages.iter().filter(|m| !compact::is_summary(m) && m.get("role").and_then(Json::as_str) != Some("system")).count();
        real >= 2 && self.compacted_at.map(|n| self.messages.len() > n).unwrap_or(true)
    }

    fn compact_due(&self) -> bool {
        match self.model.ctx {
            Some(ctx) => self.grew() && compact::due(self.next_prompt(), ctx, self.sw.compact),
            None => false,
        }
    }

    // every request of the chat goes through here: compacted first when it is time
    pub(super) fn request(&mut self, tx: &Sender<Ev>) -> Step {
        if self.compact_due() {
            return self.compact_start(Then::Ask, tx);
        }
        Step::Answering(self.ask(tx.clone()))
    }

    // /compact (between turns), /auto-compact before a request, or before a review that does not fit
    pub(super) fn compact_start(&mut self, then: Then, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        let used = self.next_prompt();
        let of = match self.model.ctx {
            Some(c) => format!(" ({} of {} tokens, {}%)", used, c, used * 100 / c.max(1)),
            None => format!(" (~{} tokens)", used),
        };
        let room = self.model.ctx.map(|c| compact::budget(used, c)).unwrap_or(Some(compact::MIN_ROOM * 4));
        let Some(max) = room else {
            out(&format!("{}· compacting{}: no room left for a summary, so the chat goes on from what is kept word for word{}\n", d, of, r));
            return self.compact_apply(then, String::new(), tx);
        };
        out(&format!("{}· compacting{}: the model writes a summary of the chat{}\n", d, of, r));
        let cancel = Arc::new(AtomicBool::new(false));
        let (sys, worker_defs) = self.chat_parts();
        let chat = tools::wire(&self.messages, &sys, self.mode, self.cut_old());
        // the same tools as the chat's requests, so the start the server holds is the same
        let defs = match worker_defs {
            Some(d) => d,
            None if self.mode == Mode::Native => tools::defs(&self.sw),
            None => Json::Arr(vec![]),
        };
        let ask = vec![msg("user", compact::PROMPT)];
        let mut req = api::chat_request_tools(&self.model.id, &crate::advisor::in_chat_with(chat, ask, compact::NOTE), self.judge_effort().as_deref(), Some(&defs));
        if let Json::Obj(kv) = &mut req {
            kv.push(("max_tokens".to_string(), Json::Num(max as f64)));
        }
        crate::debuglog::log("compact start", vec![("used", Json::Num(used as f64)), ("max", Json::Num(max as f64)), ("then", Json::str(&format!("{:?}", then)))]);
        let (ep, c2, tx) = (self.ep.clone(), cancel.clone(), tx.clone());
        thread::spawn(move || {
            // only the summary's text: thinking is not a summary
            let res = learn::server::ask(&ep, &req, None, c2).map(|v| v.content);
            let _ = tx.send(Ev::CompactEnd(then, res));
        });
        Step::Learning(Learning { cancel, started: Instant::now(), phase: String::new() })
    }

    pub(super) fn compact_done(&mut self, l: Learning, then: Then, res: Result<String, String>, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        let summary = match res {
            Err(e) if e == "stopped" || l.cancel.load(Ordering::Relaxed) => {
                out(&format!("{}compacting stopped: the chat is as it was{}\n\n", d, r));
                if then != Then::Idle {
                    self.stopped_request = true;
                    self.drive = None;
                    if then == Then::Review {
                        self.part = None;
                    }
                    self.end_jobs();
                }
                return Step::Idle;
            }
            Err(e) => {
                out(&format!("{}· the summary failed ({}): the chat goes on from what is kept word for word{}\n", d, cut(&e, 100), r));
                String::new()
            }
            Ok(t) => {
                let s = compact::clean(&t);
                if s.is_empty() {
                    out(&format!("{}· the summary came back empty: the chat goes on from what is kept word for word{}\n", d, r));
                }
                s
            }
        };
        self.compact_apply(then, summary, tx)
    }

    fn compact_apply(&mut self, then: Then, summary: String, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        let before = self.next_prompt();
        let mut todo = if self.todo.is_empty() { vec![] } else { todo::lines(&self.todo) };
        // the summary is the model's own: one left out the error that kept the page black, and nobody spoke of it again
        if let Some(f) = &self.fault {
            todo.push(format!("The last look at the page showed an error, and no look since has shown it right:\n{}", f));
        }
        // the chat as it was, kept: the main chat's in its session file (/resume), a worker's in its own file
        let old = Json::Arr(self.messages.clone());
        if self.fission.as_ref().map(|f| f.working()).unwrap_or(false) {
            self.worker_archive.push(old);
        } else {
            self.archive.push(old);
        }
        self.messages = match then {
            Then::Review => compact::rebuild_answered(&self.messages, &summary, &todo),
            _ => compact::rebuild(&self.messages, &summary, &todo, then == Then::Ask),
        };
        self.prompt_used = 0;
        self.used_len = 0;
        self.compacted_at = Some(self.messages.len());
        self.batch.compacted();
        let after = self.next_prompt();
        crate::debuglog::log("compact", vec![("before", Json::Num(before as f64)), ("after", Json::Num(after as f64)), ("summary_chars", Json::Num(summary.chars().count() as f64))]);
        out(&format!("{}· compacted: ~{} tokens → ~{}{}\n", d, before, after, r));
        self.save();
        match then {
            Then::Ask => Step::Answering(self.ask(tx.clone())),
            Then::Review => self.review_again(tx),
            Then::Idle => {
                out("\n");
                Step::Idle
            }
        }
    }

    // /compact
    pub(super) fn compact_now(&mut self, tx: &Sender<Ev>) -> Step {
        if !self.grew() {
            out(&format!("{}nothing to compact yet{}\n", self.c(DIM), self.c(RESET)));
            return Step::Idle;
        }
        self.compact_start(Then::Idle, tx)
    }
}

// the server refused the request as longer than its context (BadPolyStrata, llama-server)
pub fn too_long(e: &str) -> bool {
    let e = e.to_lowercase();
    e.contains("exceed") && e.contains("context")
}
