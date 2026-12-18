// /init, part three: project lessons from what /init learned. The model writes short questions that
// AGENTS.md and the notes answer, each with the fact that answers it. Each one is asked as a normal
// chat request without AGENTS.md, and the same model (thinking off) judges the answer against the fact.
// A wrong answer goes through @learn's flow as if the user had corrected it with the fact, so what is
// offered is a lesson draft that passed the same checks. Nothing is saved here: the REPL shows the
// drafts and saves the ones the user picks.
//
// The network is behind closures, so the run is tested with fakes.

use crate::json::{self, Json};
use crate::learn::check;
use crate::learn::flow::Draft;
use crate::research::steps::{Brain, CANCELLED};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const PROBE: &str = include_str!("../../include/init/probe.txt");

pub const MAX_PROBES: usize = 8;
pub const Q_CHARS: usize = 300;
pub const FACT_CHARS: usize = 400;
pub const QUESTION: &str = "Save as this project's lessons? [Y all · numbers like 1 3 · n none]";
pub const TOPIC_QUESTION: &str = "Save as lessons? [Y all · numbers like 1 3 · n none]";

#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub q: String,
    pub fact: String,
}

fn one_line(s: &str, n: usize) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(n).collect()
}

pub fn schema() -> Json {
    json::parse(r#"{"type":"object","properties":{"probes":{"type":"array","items":{"type":"object","properties":{"q":{"type":"string"},"fact":{"type":"string"}},"required":["q","fact"]}}},"required":["probes"]}"#).expect("schema in code")
}

// the probes in the model's answer: both parts on one line each, no empty or repeated question, at most MAX_PROBES
pub fn parse(v: &Json) -> Vec<Probe> {
    let mut out: Vec<Probe> = Vec::new();
    for p in v.get("probes").and_then(Json::as_arr).unwrap_or(&[]) {
        let q = one_line(p.get("q").and_then(Json::as_str).unwrap_or(""), Q_CHARS);
        let fact = one_line(p.get("fact").and_then(Json::as_str).unwrap_or(""), FACT_CHARS);
        if q.is_empty() || fact.is_empty() || out.iter().any(|o| o.q.eq_ignore_ascii_case(&q)) {
            continue;
        }
        out.push(Probe { q, fact });
        if out.len() == MAX_PROBES {
            break;
        }
    }
    out
}

pub fn user_text(name: &str, agents: &str, notes: &str) -> String {
    format!("PROJECT: {}\n\nAGENTS.md:\n{}\n\nNOTES:\n{}\n\n{}", name, agents.trim(), notes.trim(), PROBE.trim())
}

// the model writes the probes (with the same system message as the rest of /init)
pub fn write(b: &mut dyn Brain, name: &str, agents: &str, notes: &str, cancel: &Arc<AtomicBool>) -> Result<Vec<Probe>, String> {
    let r = b.ask("init probes", super::steps::SYSTEM.trim(), &user_text(name, agents, notes), &schema(), cancel)?;
    Ok(parse(&r.value))
}

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

// the chat request a probe is asked with: the chat's system message (here without AGENTS.md), the question
pub fn answer_request(model: &str, system: &str, q: &str, effort: Option<&str>) -> Json {
    let mut ms = Vec::new();
    if !system.trim().is_empty() {
        ms.push(msg("system", system));
    }
    ms.push(msg("user", q));
    crate::api::chat_request(model, &ms, effort)
}

pub fn judge_request(q: &str, fact: &str, answer: &str) -> Vec<Json> {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    let u = format!(
        "A question about a software project, the fact that answers it, and an answer given without the project's documents. \
Does the answer agree with the fact? PASS if it states the fact or clearly gives the same answer. FAIL if it contradicts it, \
guesses something else, or says it does not know.\n\nQuestion:\n{}\n\nFact:\n{}\n\nAnswer:\n{}\n\n\
Answer with PASS or FAIL on the first line, then one short sentence why.",
        cut(q, Q_CHARS),
        cut(fact, FACT_CHARS),
        cut(answer, 6000)
    );
    vec![msg("system", "You check an answer against a known fact. You answer only PASS or FAIL and one short reason."), msg("user", &u)]
}

pub fn verdict(text: &str) -> Result<(bool, String), String> {
    check::parse_verdict(text).ok_or_else(|| format!("the judge did not say PASS or FAIL: {}", text.chars().take(80).collect::<String>()))
}

// what a probe's chat request got back
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Asked {
    pub thinking: String,
    pub answer: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Pass(String),
    Fail(String),
    Failed(String), // could not ask or judge
}

#[derive(Debug, Clone)]
pub struct Tried {
    pub probe: Probe,
    pub asked: Asked,
    pub verdict: Verdict,
    pub lesson: Option<Result<Draft, String>>, // a wrong answer's draft, or why there is none
}

fn is_stop(e: &str) -> bool {
    e == "stopped" || e == CANCELLED
}

// Asks, judges and learns, one probe at a time. Ctrl+C (cancel) ends it and keeps what is done:
// the probes tried so far come back, with true for stopped.
pub fn run(
    probes: &[Probe],
    cancel: &AtomicBool,
    mut say: impl FnMut(&str),
    mut ask: impl FnMut(&Probe) -> Result<Asked, String>,
    mut judge: impl FnMut(&Probe, &Asked) -> Result<(bool, String), String>,
    mut learn: impl FnMut(usize, &Probe, &Asked) -> Result<Draft, String>,
) -> (Vec<Tried>, bool) {
    let mut out = Vec::new();
    let n = probes.len();
    for (i, p) in probes.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return (out, true);
        }
        say(&format!("asking {}/{}", i + 1, n));
        let asked = match ask(p) {
            Ok(a) => a,
            Err(e) if is_stop(&e) => return (out, true),
            Err(e) => {
                out.push(Tried { probe: p.clone(), asked: Asked::default(), verdict: Verdict::Failed(e), lesson: None });
                continue;
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return (out, true);
        }
        say(&format!("judging {}/{}", i + 1, n));
        let verdict = match judge(p, &asked) {
            Ok((true, why)) => Verdict::Pass(why),
            Ok((false, why)) => Verdict::Fail(why),
            Err(e) if is_stop(&e) => return (out, true),
            Err(e) => Verdict::Failed(e),
        };
        let mut t = Tried { probe: p.clone(), asked, verdict, lesson: None };
        if matches!(t.verdict, Verdict::Fail(_)) {
            match learn(i, p, &t.asked) {
                Err(e) if is_stop(&e) => {
                    out.push(t);
                    return (out, true);
                }
                r => t.lesson = Some(r),
            }
        }
        out.push(t);
    }
    (out, cancel.load(Ordering::Relaxed))
}

// a draft that can be saved: one of its layers passed
fn savable_draft(t: &Tried) -> Option<&Draft> {
    match &t.lesson {
        Some(Ok(d)) if d.record_ok() || d.text_ok() => Some(d),
        _ => None,
    }
}

// the tried probes whose drafts can be saved, in order: the review numbers them from 1
pub fn savable(tried: &[Tried]) -> Vec<usize> {
    tried.iter().enumerate().filter(|(_, t)| savable_draft(t).is_some()).map(|(i, _)| i).collect()
}

// the review: how many were answered right, then each draft that can be saved, then the rest
pub fn review_lines(tried: &[Tried], total: usize, stopped: bool) -> Vec<String> {
    review_lines_as("Project lessons from /init", "without AGENTS.md", tried, total, stopped)
}

// the same with its own title, and what the answers were given without
pub fn review_lines_as(title: &str, without: &str, tried: &[Tried], total: usize, stopped: bool) -> Vec<String> {
    let right = tried.iter().filter(|t| matches!(t.verdict, Verdict::Pass(_))).count();
    let wrong = tried.iter().filter(|t| matches!(t.verdict, Verdict::Fail(_))).count();
    let mut v = vec![title.to_string()];
    let mut head = format!("  {} question{}: {} answered right {}, {} wrong", total, if total == 1 { "" } else { "s" }, right, without, wrong);
    if stopped && tried.len() < total {
        head.push_str(&format!(" · stopped, {} not asked", total - tried.len()));
    }
    v.push(head);
    for (n, i) in savable(tried).iter().enumerate() {
        let t = &tried[*i];
        if let Some(d) = savable_draft(t) {
            v.push(format!("  {}. {}", n + 1, d.note));
            v.push(format!("     keywords: {}", d.keywords.join(", ")));
            v.push(format!("     question: {} · fact: {}", t.probe.q, t.probe.fact));
            for l in crate::learn::ui::check_lines(d) {
                v.push(format!("   {}", l));
            }
        }
    }
    for t in tried {
        if savable_draft(t).is_some() {
            continue;
        }
        let why = match (&t.verdict, &t.lesson) {
            (Verdict::Failed(e), _) => format!("could not check: {}", e),
            (Verdict::Fail(_), Some(Err(e))) => format!("wrong, and no lesson: {}", e),
            (Verdict::Fail(_), _) => "wrong, and no check of its lesson passed".to_string(),
            (Verdict::Pass(_), _) => continue,
        };
        v.push(format!("  - {} · {}", t.probe.q, why));
    }
    v
}

// The answer to the review: Enter, y or a for all, n for none, else numbers from 1 to n (spaces or
// commas between). None: not an answer, ask again. The positions come back from 0, in order, once each.
pub fn pick(line: &str, n: usize) -> Option<Vec<usize>> {
    let t = line.trim().to_lowercase();
    match t.as_str() {
        "" | "y" | "yes" | "a" | "all" => return Some((0..n).collect()),
        "n" | "no" | "none" => return Some(vec![]),
        _ => {}
    }
    let mut v = Vec::new();
    for w in t.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let k: usize = w.parse().ok()?;
        if k == 0 || k > n {
            return None;
        }
        if !v.contains(&(k - 1)) {
            v.push(k - 1);
        }
    }
    if v.is_empty() {
        return None;
    }
    v.sort();
    Some(v)
}
