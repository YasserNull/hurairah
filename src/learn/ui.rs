// What /learn and @learn show and take (pure, tested): the argument of /learn, the correction after
// @learn, the review of a draft lesson, and the list of saved ones.

use super::check::Layer;
use super::factflow;
use super::flow::{Draft, Outcome};
use super::locate::How;
use super::Lesson;
use crate::research::store::stamp;

#[derive(Debug, Clone, PartialEq)]
pub enum LearnArg {
    Status,             // /learn: the switches and the saved lessons
    Set(bool),          // /learn on|off
    Text(bool),         // /learn text on|off
    Notes(bool),        // /learn notes on|off
    Facts(bool),        // /learn facts on|off
    List,               // /learn list
    Remove(String),     // /learn remove L3
    Bad(String),        // anything else: what to say
}

pub fn learn_arg(rest: &str) -> LearnArg {
    let w: Vec<&str> = rest.split_whitespace().collect();
    let onoff = |s: &str| match s {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    };
    match w.as_slice() {
        [] => LearnArg::Status,
        ["list"] => LearnArg::List,
        [o] if onoff(o).is_some() => LearnArg::Set(onoff(o).unwrap_or(true)),
        ["text", o] if onoff(o).is_some() => LearnArg::Text(onoff(o).unwrap_or(true)),
        ["notes", o] if onoff(o).is_some() => LearnArg::Notes(onoff(o).unwrap_or(true)),
        ["facts", o] if onoff(o).is_some() => LearnArg::Facts(onoff(o).unwrap_or(true)),
        ["remove", id] | ["rm", id] => LearnArg::Remove(id.to_string()),
        ["remove"] => LearnArg::Bad("which lesson? /learn remove L3 (/learn list shows them)".into()),
        _ => LearnArg::Bad("/learn takes on, off, list, remove ID, text on|off, notes on|off, facts on|off; to teach, write @learn and what was wrong".into()),
    }
}

// The correction in a message that has @learn as a word: the message without it, and whether it asks
// for a penalty too (+penalty). None: no @learn.
pub fn learn_mention(line: &str) -> Option<(String, bool)> {
    let words: Vec<&str> = line.split_whitespace().collect();
    if !words.iter().any(|w| w.trim_end_matches([',', ':', '.']) == "@learn") {
        return None;
    }
    let both = words.iter().any(|w| *w == "+penalty");
    let rest: Vec<&str> = words.into_iter().filter(|w| w.trim_end_matches([',', ':', '.']) != "@learn" && *w != "+penalty").collect();
    Some((rest.join(" "), both))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
    }
}

fn tail(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= n {
        s.to_string()
    } else {
        "…".to_string() + &c[c.len() - n + 1..].iter().collect::<String>()
    }
}

fn layer_line(name: &str, o: &Outcome<Layer>) -> Vec<String> {
    match o {
        Outcome::Done(l) => {
            let verdict = if l.pass { "PASS" } else { "FAIL" };
            let mut v = vec![format!("  {}: {} · {}", name, verdict, if l.reason.is_empty() { "-".to_string() } else { one_line(&l.reason) })];
            if !l.answer.trim().is_empty() {
                v.push(format!("    new answer: {}", cut(&one_line(&l.answer), 140)));
            }
            v
        }
        Outcome::Skipped(why) => vec![format!("  {}: not tried · {}", name, why)],
        Outcome::Failed(e) => vec![format!("  {}: could not check · {}", name, e)],
    }
}

// the review: what would be saved, where the note goes, and what each check found
pub fn review_lines(d: &Draft) -> Vec<String> {
    let mut v = vec!["Lesson draft".to_string()];
    let toks = d.note_tokens.map(|n| format!(" ({} tokens)", n)).unwrap_or_default();
    v.push(format!("  note: {}{}", d.note, toks));
    v.push(format!("  keywords: {}", d.keywords.join(", ")));
    if let Some(p) = &d.project {
        if d.scope_project {
            v.push(format!("  kept for: this project only ({}), as P… · p keeps it for every project", p));
        } else {
            v.push(format!("  kept for: every project, as L… · p keeps it for {} only", p));
        }
    }
    if let Some(p) = &d.place {
        let how = match p.how {
            How::Quote => "where the model's quote starts",
            How::Overlap => "where text close to the model's quote starts",
            How::ThinkEnd => "the end of the thinking (the quote was in the answer, or not found)",
        };
        let src = if d.exact { "" } else { "; tokens rebuilt from the text, so a few may differ" };
        v.push(format!("  step: {}, {}{}", p.step, how, src));
        v.push(format!("    {} ▸{}", tail(&one_line(&p.before), 70), cut(&one_line(&p.at), 70)));
    }
    if d.both {
        v.push("  +penalty: the record also pushes the model away from that token".to_string());
    }
    v.extend(check_lines(d));
    v
}

// what each check found: the note record, the regression set, the text lesson
pub fn check_lines(d: &Draft) -> Vec<String> {
    let mut v = Vec::new();
    v.extend(layer_line("note record", &d.record));
    match &d.regress {
        Outcome::Done(r) if r.changed.is_empty() => v.push(format!("  regression: {}/{} answers the same", r.total, r.total)),
        Outcome::Done(r) => {
            v.push(format!("  regression: {} of {} answers changed ({})", r.changed.len(), r.total, r.changed.join(", ")));
            if let Some((id, before, after)) = &r.first {
                v.push(format!("    {} before: {}", id, cut(&one_line(before), 120)));
                v.push(format!("    {} after:  {}", id, cut(&one_line(after), 120)));
            }
        }
        Outcome::Skipped(why) => v.push(format!("  regression: not run · {}", why)),
        Outcome::Failed(e) => v.push(format!("  regression: could not run · {}", e)),
    }
    v.extend(layer_line("text lesson", &d.text));
    v
}

// The question after the review. None: nothing passed, so there is nothing to save.
// The default (Enter) is yes only when every check that ran came out clean.
pub fn save_question(d: &Draft) -> Option<(String, bool)> {
    let what = match (d.record_ok(), d.text_ok()) {
        (true, true) => "the note record and the text lesson",
        (true, false) => "the note record",
        (false, true) => "the text lesson",
        (false, false) => return None,
    };
    let yes = d.regress_clean();
    let p = if d.project.is_some() { " · p scope" } else { "" };
    let keys = if yes { format!("[Y yes · e edit the note{} · n no]", p) } else { format!("[y yes · e edit the note{} · N no]", p) };
    Some((format!("Save {}? {}", what, keys), yes))
}

pub fn list_lines(lessons: &[Lesson]) -> Vec<String> {
    lessons
        .iter()
        .map(|l| {
            let mut layers = vec![];
            if l.record.is_some() {
                layers.push(if l.fact { "fact record" } else { "note record" });
            }
            if l.text_ok {
                layers.push("text");
            }
            format!("{} · {} · {} · {} · {}", l.id, stamp(l.created), l.keywords.join(", "), layers.join(" + "), l.note)
        })
        .collect()
}

// ---- facts (factflow.rs) ----

pub fn fact_review_lines(d: &factflow::Draft) -> Vec<String> {
    let mut v = vec!["Fact learned from a search".to_string()];
    v.push(format!("  fact: {}", d.ex.fact));
    let kind = if d.ex.kind.is_empty() { String::new() } else { format!(" ({})", d.ex.kind) };
    let other = if d.ex.aliases.is_empty() { String::new() } else { format!(" · also written: {}", d.ex.aliases.join(", ")) };
    v.push(format!("  subject: {}{}{}", d.ex.subject, kind, other));
    v.push(format!("  with no tools it said: {}", cut(&one_line(&d.probe), 140)));
    if let Some(p) = &d.plan {
        let q = if p.quiet.is_empty() { String::new() } else { format!(", {}", p.quiet.join(", ")) };
        v.push(format!("  tested against: {}{}", p.template, q));
    }
    match &d.record {
        Outcome::Done(r) => {
            let at = match (d.layer, d.threshold) {
                (Some(l), Some(t)) => format!(" (layer {}, threshold {:.2})", l, t),
                _ => String::new(),
            };
            v.push(format!("  fact record: {}{} · {}", if r.pass { "PASS" } else { "FAIL" }, at, one_line(&r.reason)));
            if !r.answer.trim().is_empty() {
                v.push(format!("    new answer: {}", cut(&one_line(&r.answer), 140)));
            }
            for q in &r.fired_quiet {
                v.push(format!("    fired on: {}", cut(&one_line(q), 100)));
            }
        }
        Outcome::Skipped(why) => v.push(format!("  fact record: not tried · {}", why)),
        Outcome::Failed(e) => v.push(format!("  fact record: could not check · {}", e)),
    }
    match &d.regress {
        Outcome::Done(r) if r.changed.is_empty() => v.push(format!("  regression: {}/{} answers the same", r.total, r.total)),
        Outcome::Done(r) => v.push(format!("  regression: {} of {} answers changed ({})", r.changed.len(), r.total, r.changed.join(", "))),
        Outcome::Skipped(why) => v.push(format!("  regression: not run · {}", why)),
        Outcome::Failed(e) => v.push(format!("  regression: could not run · {}", e)),
    }
    v.extend(layer_line("as text", &d.text));
    v
}

// None: nothing passed. Enter is yes only when something passed and the regression set did not change.
pub fn fact_save_question(d: &factflow::Draft) -> Option<(String, bool)> {
    let what = match (d.record_ok(), d.text_ok()) {
        (true, true) => "the fact record and the fact as text",
        (true, false) => "the fact record",
        (false, true) => "the fact as text",
        (false, false) => return None,
    };
    let yes = d.default_yes();
    let keys = if yes { "[Y yes · e edit the fact · n no]" } else { "[y yes · e edit the fact · N no]" };
    Some((format!("Save {}? {}", what, keys), yes))
}
