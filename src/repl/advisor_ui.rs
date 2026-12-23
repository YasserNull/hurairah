// /advisor in the REPL: the questions (a picker like the / menu: A, B, C... and a last "Your answer:" row
// that is typed on in place), the rewrite, and the choice between the new prompt and the one as typed.

use super::*;
use crate::advisor::{self, Question, SkillPick};

pub(super) struct AdvisePending {
    pub original: String,
    pub areas: Vec<String>,     // the areas the questions expert named, every round so far
    pub qs: Vec<Question>,
    pub idx: usize,
    pub answers: Vec<(String, String)>,
    pub own: String,            // what is typed on the "Your answer:" row of the question being asked
    pub pasting: bool,          // inside a paste on that row (a newline there is a space)
    pub experts: Vec<String>,   // the experts the advisor chose for this prompt (added to it when it is sent)
    pub skills: Vec<SkillPick>, // the skills the skills expert says the work needs (added as @skill/<name>)
    pub round: usize,           // the round of questions being asked (1, 2... advisor::MAX_ROUNDS)
    pub layer: usize,           // round 1 goes in two layers: 1 the builder's (how it is made), 2 the user's (what it does, how it looks)
    pub clear: bool,            // the questions expert said NONE: no question at all
    pub rechecked: bool,        // NONE was looked at a second time (it said CLEAR, or named areas)
    pub settled: Vec<String>,   // what the message itself already fixes: never asked again
    pub fixed: Option<String>,  // the rewrite, while the user picks which prompt is sent
}

impl AdvisePending {
    // the rows of the question being asked: the options as A, B, C... and the last, "Your answer:" with
    // what is typed on it (its end, when it is longer than the row)
    fn rows(&self, cols: usize) -> Vec<(String, String)> {
        let q = &self.qs[self.idx];
        let mut v: Vec<(String, String)> = q
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| (((b'A' + i as u8) as char).to_string(), if q.recommended == Some(i) { format!("{} {}", o, advisor::RECOMMENDED) } else { o.clone() }))
            .collect();
        let name = format!("{}:", advisor::YOURS);
        // choice_rows: the mark and a space, the name, a space, the text, and a cell left free
        let room = cols.saturating_sub(name.chars().count() + 4);
        v.push((name, advisor::own_shown(&self.own, room)));
        v
    }
}

pub(super) const SEND_CHOICES: [(&str, &str); 2] = [("Yes", "send the new prompt"), ("No", "send mine as I wrote it")];

fn as_refs(v: &[(String, String)]) -> Vec<(&str, &str)> {
    v.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect()
}

impl Repl {
    // the advisor's request, on its own thread: at the end of the chat as the main request will send it (the
    // same system prompt, tools and messages), so the server reads only the advisor's message and the chat's
    // next turn is not read again; the model's text comes back through `done`
    fn advise_thread(&self, msgs: Vec<Json>, done: impl FnOnce(Result<String, String>) + Send + 'static) -> Step {
        self.in_chat_thread(msgs, advisor::ADVISOR_NOTE, done)
    }

    pub(super) fn advise_start(&mut self, line: &str, tx: &Sender<Ev>) -> Step {
        out(&format!("{}advisor · reading your prompt with the questions expert (the builder's layer first){}\n", self.c(DIM), self.c(RESET)));
        let offered: Vec<(&str, &str)> = if self.sw.experts { crate::experts::ALL.to_vec() } else { vec![] };
        let names: Vec<&'static str> = offered.iter().map(|e| e.0).collect();
        let msgs = advisor::areas_request(line, None, &offered); // the chat is there before it
        let p = AdvisePending { original: line.to_string(), areas: vec![], qs: vec![], idx: 0, answers: vec![], own: String::new(), pasting: false, experts: vec![], skills: vec![], round: 1, layer: 1, clear: false, rechecked: false, settled: vec![], fixed: None };
        let tx = tx.clone();
        self.advise_thread(msgs, move |r| {
            let mut p = p;
            let res = r.map(|t| {
                p.experts = advisor::parse_experts(&t, &names);
                p.clear = advisor::says_none(&t);
                p.settled = advisor::parse_settled(&t);
                advisor::parse_areas(&t)
            });
            let _ = tx.send(Ev::AdviseAreas(Box::new(p), res));
        })
    }

    // the questions expert said NONE: it reads the message once more, with no NONE to answer, before it goes
    fn advise_recheck(&mut self, p: AdvisePending, tx: &Sender<Ev>) -> Step {
        out(&format!("{}advisor · questions expert: a second look before it goes as it is{}\n", self.c(DIM), self.c(RESET)));
        let offered: Vec<(&str, &str)> = if self.sw.experts { crate::experts::ALL.to_vec() } else { vec![] };
        let names: Vec<&'static str> = offered.iter().map(|e| e.0).collect();
        let msgs = advisor::recheck_request(&p.original, &offered);
        let tx = tx.clone();
        self.advise_thread(msgs, move |r| {
            let mut p = p;
            p.rechecked = true;
            let res = r.map(|t| {
                for e in advisor::parse_experts(&t, &names) {
                    if !p.experts.contains(&e) {
                        p.experts.push(e);
                    }
                }
                p.clear = advisor::says_clear(&t);
                p.settled = advisor::parse_settled(&t);
                advisor::parse_areas(&t)
            });
            let _ = tx.send(Ev::AdviseAreas(Box::new(p), res));
        })
    }

    fn layer_name(p: &AdvisePending) -> &'static str {
        match (p.round, p.layer) {
            (1, 1) => "builder's layer",
            (1, _) => "user's layer",
            _ => "details",
        }
    }

    // the questions expert answered: no areas (a clear prompt, a layer with nothing open, a round that is
    // enough), or areas the advisor now turns into questions with options, on a request of its own
    pub(super) fn advise_areas(&mut self, l: Learning, mut p: AdvisePending, res: Result<Vec<String>, String>, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        let areas = match res {
            Err(e) if e == "stopped" || l.cancel.load(Ordering::Relaxed) => {
                out(&format!("{}advisor stopped, nothing sent{}\n\n", d, r));
                return Step::Idle;
            }
            Err(e) if !p.answers.is_empty() => {
                out(&format!("{}advisor: the questions expert failed ({}), the prompt is written from the answers so far{}\n", d, cut(&e, 80), r));
                return self.advise_rewrite(p, tx);
            }
            Err(e) if p.layer == 1 => return self.advise_qs(l, p, Err(e), tx),
            Err(_) => return self.advise_qs(l, p, Ok(()), tx),
            Ok(a) => a,
        };
        if p.round == 1 && p.layer == 1 && !p.settled.is_empty() {
            out(&format!("{}advisor · settled by your message (not asked again): {}{}\n", d, p.settled.join(", "), r));
        }
        if areas.is_empty() {
            // NONE: a second look before the prompt goes as it is (asking is better than guessing)
            if p.clear && !p.rechecked && p.round == 1 && p.layer == 1 {
                return self.advise_recheck(p, tx);
            }
            if p.clear {
                return self.advise_qs(l, p, Ok(()), tx);
            }
            if p.round == 1 {
                out(&format!("{}advisor · questions expert · {}: nothing open{}\n", d, Self::layer_name(&p), r));
                return self.advise_round_end(p, tx);
            }
            out(&format!("{}advisor: the prompt is enough now{}\n", d, r));
            return self.advise_rewrite(p, tx);
        }
        let short: Vec<String> = areas.iter().map(|a| a.split(':').next().unwrap_or(a).trim().to_string()).collect();
        out(&format!("{}advisor · questions expert · {}: {} area{}: {}{}\n", d, Self::layer_name(&p), areas.len(), if areas.len() == 1 { "" } else { "s" }, short.join(", "), r));
        out(&format!("{}advisor · writing the questions{}\n", d, r));
        let msgs = advisor::area_questions_request(&p.original, &areas, &p.answers, &p.settled);
        p.areas.extend(areas);
        let tx = tx.clone();
        self.advise_thread(msgs, move |r| {
            let mut p = p;
            let res = r.map(|t| {
                let got = advisor::new_questions(&p.qs, advisor::parse_questions(&t));
                p.qs.extend(got);
            });
            let _ = tx.send(Ev::AdviseQs(Box::new(p), res));
        })
    }

    // the questions came: ask the next, or (nothing new) go on with the next layer, the next round or the prompt
    pub(super) fn advise_qs(&mut self, l: Learning, p: AdvisePending, res: Result<(), String>, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        match res {
            Err(e) if e == "stopped" || l.cancel.load(Ordering::Relaxed) => {
                out(&format!("{}advisor stopped, nothing sent{}\n\n", d, r));
                Step::Idle
            }
            Err(e) if !p.answers.is_empty() => {
                out(&format!("{}advisor: the questions failed ({}), the prompt is written from the answers so far{}\n", d, cut(&e, 80), r));
                self.advise_rewrite(p, tx)
            }
            Err(e) => {
                out(&format!("{}advisor failed ({}): sent as it is{}\n", d, cut(&e, 100), r));
                self.submit_now(&p.original, tx)
            }
            Ok(()) if p.idx < p.qs.len() => {
                if p.round > 1 {
                    out(&format!("{}advisor · round {}: {} more question{}{}\n", d, p.round, p.qs.len() - p.idx, if p.qs.len() - p.idx == 1 { "" } else { "s" }, r));
                }
                self.advise_ask(p)
            }
            // nothing was asked at all: a clear prompt, sent as it is or with its experts and skills
            Ok(()) if p.answers.is_empty() && (p.clear || p.layer == 2) => {
                if p.experts.is_empty() {
                    out(&format!("{}advisor: the prompt is clear, sent as it is{}\n", d, r));
                    return self.submit_now(&p.original, tx);
                }
                self.advise_skills(p, tx)
            }
            Ok(()) if p.round > 1 => {
                out(&format!("{}advisor: the prompt is enough now{}\n", d, r));
                self.advise_rewrite(p, tx)
            }
            // this layer brought no question: the next layer, or the next round
            Ok(()) => self.advise_round_end(p, tx),
        }
    }

    // shows the question at p.idx
    fn advise_ask(&mut self, mut p: AdvisePending) -> Step {
        let (b, r) = (self.c(BOLD), self.c(RESET));
        p.own.clear();
        p.pasting = false;
        let q = p.qs[p.idx].text.clone();
        let head = format!("{}{} ({}/{}){}", b, q, p.idx + 1, p.qs.len(), r);
        let rows = p.rows(self.cols.max(20));
        if self.tty {
            // the recommended option is picked when the question shows: Enter takes it
            let at = p.qs[p.idx].recommended.unwrap_or(0);
            self.show_choice_at(&head, &as_refs(&rows), at);
        } else {
            out_term(&format!("{}\n", head));
            for (n, w) in &rows {
                out_term(&format!("  {} {}\n", n, w));
            }
        }
        Step::AdviseAsk(Box::new(p))
    }

    // an answer, picked or typed: the next question, or the end of this layer or round
    fn advise_answered(&mut self, mut p: AdvisePending, answer: String, tx: &Sender<Ev>) -> Step {
        let q = p.qs[p.idx].text.clone();
        // the page's question goes away with its buttons: what was asked and answered stays in its chat
        hub::text(&format!("{}{}{}\n{}\n", BOLD, q, RESET, answer));
        p.answers.push((q, answer));
        p.idx += 1;
        if p.idx < p.qs.len() {
            return self.advise_ask(p);
        }
        self.advise_round_end(p, tx)
    }

    // a layer or a round is over: after the builder's layer comes the user's layer (always asked, on a request
    // of its own, so the questions never stop at how it is made or at how it looks); after that the questions
    // expert checks whether the prompt is enough (the answers can open new points), up to MAX_ROUNDS
    fn advise_round_end(&mut self, mut p: AdvisePending, tx: &Sender<Ev>) -> Step {
        let d = self.c(DIM);
        let r = self.c(RESET);
        if p.round == 1 && p.layer == 1 {
            p.layer = 2;
            out(&format!("{}advisor · questions expert: the user's layer (what it does, how it looks and is used){}\n", d, r));
            let msgs = advisor::use_areas_request(&p.original, &p.answers, &p.settled);
            let tx = tx.clone();
            return self.advise_thread(msgs, move |res| {
                let res = res.map(|t| advisor::parse_areas(&t));
                let _ = tx.send(Ev::AdviseAreas(Box::new(p), res));
            });
        }
        if p.answers.is_empty() {
            // neither layer had anything open
            return self.advise_qs_clear(p, tx);
        }
        if p.round < advisor::MAX_ROUNDS {
            p.round += 1;
            out(&format!("{}advisor · questions expert: is the prompt enough now? (round {} of at most {}){}\n", d, p.round, advisor::MAX_ROUNDS, r));
            let msgs = advisor::more_areas_request(&p.original, &p.areas, &p.answers, p.round, &p.settled);
            let tx = tx.clone();
            return self.advise_thread(msgs, move |res| {
                let res = res.map(|t| advisor::parse_areas(&t));
                let _ = tx.send(Ev::AdviseAreas(Box::new(p), res));
            });
        }
        self.advise_rewrite(p, tx)
    }

    // no question in either layer: the prompt goes as it is, or with its experts and skills
    fn advise_qs_clear(&mut self, p: AdvisePending, tx: &Sender<Ev>) -> Step {
        if p.experts.is_empty() {
            out(&format!("{}advisor: the prompt is clear, sent as it is{}\n", self.c(DIM), self.c(RESET)));
            return self.submit_now(&p.original, tx);
        }
        self.advise_skills(p, tx)
    }

    // every round is answered: the skills expert names the skills, then the prompt expert writes the new prompt
    fn advise_rewrite(&mut self, p: AdvisePending, tx: &Sender<Ev>) -> Step {
        self.advise_skills(p, tx)
    }

    // the skills expert: which skills the work needs (with /skills on, for work: experts chosen or questions
    // answered); a greeting or a plain question never gets here
    fn advise_skills(&mut self, p: AdvisePending, tx: &Sender<Ev>) -> Step {
        if !self.sw.skills || (p.experts.is_empty() && p.answers.is_empty()) {
            return self.advise_after_skills(p, tx);
        }
        out(&format!("{}advisor · skills expert: which skills the work needs{}\n", self.c(DIM), self.c(RESET)));
        let index = crate::skills::index(self.project_root().as_deref());
        let msgs = advisor::skills_request(&p.original, &p.answers, &index);
        let tx = tx.clone();
        self.advise_thread(msgs, move |r| {
            let mut p = p;
            let res = r.map(|t| p.skills = advisor::parse_skills(&t));
            let _ = tx.send(Ev::AdviseSkills(Box::new(p), res));
        })
    }

    // the skills expert answered (a failure only leaves the skills out)
    pub(super) fn advise_skills_done(&mut self, l: Learning, p: AdvisePending, res: Result<(), String>, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        match res {
            Err(e) if e == "stopped" || l.cancel.load(Ordering::Relaxed) => {
                out(&format!("{}advisor stopped, nothing sent{}\n\n", d, r));
                return Step::Idle;
            }
            Err(e) => out(&format!("{}advisor · skills expert failed ({}), no skills named{}\n", d, cut(&e, 80), r)),
            Ok(()) if p.skills.is_empty() => out(&format!("{}advisor · skills expert: none needed{}\n", d, r)),
            Ok(()) => {
                let miss = self.missing_skills(&p);
                let named: Vec<String> = p
                    .skills
                    .iter()
                    .map(|s| {
                        let where_ = if !miss.contains(&s.name) { "saved" } else if s.project && self.project_root().is_some() { "new, this project" } else { "new, every project" };
                        format!("{} ({})", s.name, where_)
                    })
                    .collect();
                out(&format!("{}advisor · skills expert: {}{}\n", d, named.join(", "), r));
            }
        }
        self.advise_after_skills(p, tx)
    }

    // after the skills expert: the prompt expert writes the new prompt from the answers, or a prompt that had
    // no questions goes as it is with its experts and skills
    fn advise_after_skills(&mut self, p: AdvisePending, tx: &Sender<Ev>) -> Step {
        if !p.answers.is_empty() {
            return self.advise_write(p, tx);
        }
        let (d, r) = (self.c(DIM), self.c(RESET));
        let mut what = Vec::new();
        if !p.experts.is_empty() {
            what.push(format!("experts: {}", p.experts.join(", ")));
        }
        if !p.skills.is_empty() {
            what.push(format!("skills: {}", self.skill_names(&p).join(", ")));
        }
        out(&format!("{}advisor: the prompt is clear · {}{}\n", d, what.join(" · "), r));
        let text = self.with_extras(&p, &p.original);
        if self.missing_skills(&p).is_empty() {
            return self.submit_now(&text, tx);
        }
        // skills to make: the user says yes once, for all of them
        self.advise_review(p, text)
    }

    // the prompt expert writes the new prompt from the prompt and all the answers
    fn advise_write(&mut self, p: AdvisePending, tx: &Sender<Ev>) -> Step {
        out(&format!("{}advisor · prompt expert: writing the new prompt{}\n", self.c(DIM), self.c(RESET)));
        // with /experts on, the advisor may name experts in the new prompt
        let experts: Vec<(&str, &str)> = if self.sw.experts { crate::experts::ALL.to_vec() } else { vec![] };
        let msgs = advisor::rewrite_request(&p.original, &p.answers, &experts);
        let tx = tx.clone();
        self.advise_thread(msgs, move |r| {
            let _ = tx.send(Ev::AdviseText(Box::new(p), r));
        })
    }

    // the rewrite came: shown, and the user picks which prompt goes
    pub(super) fn advise_text(&mut self, l: Learning, mut p: AdvisePending, res: Result<String, String>, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        match res {
            Err(e) if e == "stopped" || l.cancel.load(Ordering::Relaxed) => {
                out(&format!("{}advisor stopped, nothing sent{}\n\n", d, r));
                Step::Idle
            }
            Err(e) => {
                out(&format!("{}advisor failed ({}): sent as you wrote it{}\n", d, cut(&e, 100), r));
                self.submit_now(&p.original, tx)
            }
            Ok(t) => {
                let names: Vec<&str> = if self.sw.experts { crate::experts::ALL.iter().map(|e| e.0).collect() } else { vec![] };
                let got = advisor::clean_prompt(&t).filter(|f| !advisor::answers_left_out(f, &p.original, &p.answers));
                match got {
                    // the experts and skills chosen at the start are there, whatever the rewrite did
                    Some(f) => {
                        let fixed = self.with_extras(&p, &advisor::keep_known_experts(&f, &p.original, &names));
                        p.fixed = None;
                        self.advise_review(p, fixed)
                    }
                    None if p.answers.is_empty() => {
                        out(&format!("{}advisor: no new prompt came, sent as you wrote it{}\n", d, r));
                        self.submit_now(&p.original, tx)
                    }
                    // the prompt expert wrote nothing, or your prompt again without your answers: they go as a
                    // list under it, so none is lost
                    None => {
                        out(&format!("{}advisor: the prompt expert left your answers out; they are added under your prompt{}\n", d, r));
                        let fixed = self.with_extras(&p, &advisor::with_answers(&p.original, &p.answers));
                        p.fixed = None;
                        self.advise_review(p, fixed)
                    }
                }
            }
        }
    }

    fn skill_names(&self, p: &AdvisePending) -> Vec<String> {
        p.skills.iter().map(|s| s.name.clone()).collect()
    }

    // the prompt with the advisor's experts and skills at its end
    fn with_extras(&self, p: &AdvisePending, text: &str) -> String {
        advisor::with_skills(&advisor::with_experts(text, &p.experts), &self.skill_names(p))
    }

    // the skills the skills expert named that are not saved yet
    fn missing_skills(&self, p: &AdvisePending) -> Vec<String> {
        crate::skills::missing(self.project_root().as_deref(), &self.skill_names(p))
    }

    // the prompt that would go, and the choice: it, or the one as typed; a yes also lets the missing skills be saved
    fn advise_review(&mut self, mut p: AdvisePending, fixed: String) -> Step {
        let (d, b, r) = (self.c(DIM), self.c(BOLD), self.c(RESET));
        out_term(&format!("{}new prompt:{}\n{}\n", b, r, fixed));
        hub::text(&format!("{}New prompt{}\n", BOLD, RESET));
        hub::md(&format!("{}\n", fixed));
        let miss = self.missing_skills(&p);
        if !miss.is_empty() {
            let named: Vec<String> = miss.iter().map(|n| format!("{} ({})", n, if p.skills.iter().any(|s| &s.name == n && s.project) && self.project_root().is_some() { "this project" } else { "every project" })).collect();
            out(&format!("{}skills to make first (researched, then saved): {}{}\n", d, named.join(", "), r));
        }
        if self.tty {
            self.show_choice(&format!("{}send the new prompt?{}", b, r), &SEND_CHOICES);
        } else {
            out_term("send the new prompt? [Y/n] ");
        }
        p.fixed = Some(fixed);
        Step::AdviseReview(Box::new(p))
    }

    // the new prompt goes: the missing skills it names may be saved without asking again, each where the
    // skills expert said
    fn advise_send_new(&mut self, p: &AdvisePending, tx: &Sender<Ev>) -> Step {
        self.skills_yes = self.missing_skills(p);
        self.skills_project = p.skills.iter().filter(|s| s.project && self.skills_yes.contains(&s.name)).map(|s| s.name.clone()).collect();
        let t = p.fixed.clone().unwrap_or_else(|| p.original.clone());
        self.submit_now(&t, tx)
    }

    // a typed line (a pipe, or "Your answer"), for either step
    pub(super) fn advise_line(&mut self, s: Step, line: &str, tx: &Sender<Ev>) -> Step {
        match s {
            Step::AdviseAsk(p) => {
                let a = advisor::answer_of(&p.qs[p.idx], line);
                if a.trim().is_empty() {
                    return Step::AdviseAsk(p);
                }
                self.advise_answered(*p, a, tx)
            }
            Step::AdviseReview(p) => {
                let send_new = matches!(line.trim().to_lowercase().as_str(), "" | "y" | "yes");
                if send_new {
                    return self.advise_send_new(&p, tx);
                }
                self.submit_now(&p.original, tx)
            }
            other => other,
        }
    }

    // a key while a question or the choice waits; on the "Your answer:" row, keys write the answer there
    pub(super) fn advise_key(&mut self, k: Key, s: Step, tx: &Sender<Ev>) -> Step {
        let (d, r) = (self.c(DIM), self.c(RESET));
        let cols = self.cols.max(20);
        match s {
            Step::AdviseAsk(mut p) => {
                let last = p.qs[p.idx].options.len();
                if self.pick == last {
                    let (mut own, mut pasting) = (std::mem::take(&mut p.own), p.pasting);
                    let e = advisor::own_key(&mut own, &mut pasting, k.clone());
                    p.own = own;
                    p.pasting = pasting;
                    match e {
                        advisor::OwnEdit::Changed => {
                            self.draw_choice(&as_refs(&p.rows(cols)), true);
                            return Step::AdviseAsk(p);
                        }
                        advisor::OwnEdit::Nothing => return Step::AdviseAsk(p),
                        advisor::OwnEdit::Submit => {
                            let a = p.own.trim().to_string();
                            // the row that stays is the answer as typed, whole
                            let mut kept: Vec<(String, String)> = p.rows(cols).iter().map(|(n, w)| (format!("{} {}", n, w), String::new())).collect();
                            kept[last].0 = format!("{}: {}", advisor::YOURS, a);
                            self.end_choice(&as_refs(&kept), last);
                            return self.advise_answered(*p, a, tx);
                        }
                        advisor::OwnEdit::Pass => {}
                    }
                }
                let rows = p.rows(cols);
                let opts = as_refs(&rows);
                let k = match self.move_choice(k, &opts) {
                    Some(k) => k,
                    None => return Step::AdviseAsk(p),
                };
                match k {
                    Key::CtrlC => {
                        self.end_choice(&opts, opts.len() - 1);
                        out(&format!("{}advisor stopped, nothing sent{}\n\n", d, r));
                        Step::Idle
                    }
                    Key::Char(c) => {
                        // a letter picks its option; Y goes to the last row (Your answer), to type there
                        let i = if c.eq_ignore_ascii_case(&'y') { Some(opts.len() - 1) } else { (c.to_ascii_uppercase() as usize).checked_sub('A' as usize).filter(|i| *i < p.qs[p.idx].options.len()) };
                        match i {
                            Some(i) if i + 1 == opts.len() => {
                                self.pick = i;
                                self.draw_choice(&opts, true);
                                Step::AdviseAsk(p)
                            }
                            Some(i) => {
                                let a = p.qs[p.idx].options[i].clone();
                                // the row that stays shows the option's text, not only its letter
                                let kept: Vec<(String, String)> = rows.iter().map(|(n, w)| (format!("{} {}", n, w), String::new())).collect();
                                self.end_choice(&as_refs(&kept), i);
                                self.advise_answered(*p, a, tx)
                            }
                            None => Step::AdviseAsk(p),
                        }
                    }
                    _ => Step::AdviseAsk(p),
                }
            }
            Step::AdviseReview(p) => {
                let k = match self.move_choice(k, &SEND_CHOICES) {
                    Some(k) => k,
                    None => return Step::AdviseReview(p),
                };
                match k {
                    Key::Char('y') | Key::Char('Y') => {
                        self.end_choice(&SEND_CHOICES, 0);
                        self.advise_send_new(&p, tx)
                    }
                    Key::Char('n') | Key::Char('N') => {
                        self.end_choice(&SEND_CHOICES, 1);
                        self.submit_now(&p.original, tx)
                    }
                    Key::CtrlC => {
                        self.end_choice(&SEND_CHOICES, 1);
                        out(&format!("{}advisor stopped, nothing sent{}\n\n", d, r));
                        Step::Idle
                    }
                    _ => Step::AdviseReview(p),
                }
            }
            other => other,
        }
    }
}
