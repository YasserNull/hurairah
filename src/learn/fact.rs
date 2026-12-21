// Facts: what a search taught the model, kept so the next time it answers without searching. The weights
// never change: the engine keeps a fact record (BadPolyStrata jasosa, engine/src/jasosa/FACTS.md) that
// listens to the rows of the prompt at the subject's last token and writes the fact into the thinking.
//
// When it starts (with /learn on and /learn facts on):
//   - a turn used the search or research tool, or
//   - the question ends with @learn and nothing after it (asked as any question, then learned from)
// Then, each step a short request of our own (thinking off where the model takes it):
//   1. the model reads the question, its answer and what the tools brought back, and writes the subject,
//      its kind, other spellings and the fact in one English sentence (this file)
//   2. the question again with no tools and no results: a judge says whether that answer already holds the
//      fact. If it does, the model knew, and nothing is learned (this file)
//   3. a well-known subject of the same kind, other wordings of the question, names of the same kind that
//      do not exist (this file; the question about it is the same question with that name where the subject is)
//   4. captures, the record, its checks, the review (flow and REPL)
// Nothing about any subject is written here: the model names all of it each time.
// Pure, tested; the requests are made by the caller.

use super::clean_note;
use crate::json::Json;

pub const MAX_SUBJECT: usize = 80;
pub const MAX_KIND: usize = 40;
pub const MAX_ALIASES: usize = 4;
pub const Q_CHARS: usize = 1200;
pub const A_CHARS: usize = 2400;
pub const R_CHARS: usize = 6000;
// the tools whose answers count as "it searched"
pub const SEARCH_TOOLS: [&str; 2] = ["search", "research"];

fn msg(role: &str, content: &str) -> Json {
    Json::obj(vec![("role", Json::str(role)), ("content", Json::str(content))])
}

fn cut(s: &str, n: usize) -> String {
    let c: Vec<char> = s.trim().chars().collect();
    if c.len() <= n {
        c.into_iter().collect()
    } else {
        c[..n].iter().collect::<String>() + "\n[...]"
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---- when it starts ----

// A question to answer and learn from: @learn is the last word, with words before it and no + flag
// (+fix, +topic, +penalty say what @learn is for). The question without @learn.
pub fn fact_question(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let (last, before) = words.split_last()?;
    if last.trim_end_matches(['.', '!', '?', '\u{061f}']) != "@learn" || before.is_empty() {
        return None;
    }
    if before.iter().any(|w| w.trim_end_matches([',', ':', '.']) == "@learn" || w.starts_with('+')) {
        return None;
    }
    Some(before.join(" "))
}

fn role(m: &Json) -> &str {
    m.get("role").and_then(Json::as_str).unwrap_or("")
}

fn content(m: &Json) -> String {
    match m.get("content") {
        Some(Json::Arr(parts)) => parts.iter().filter_map(|p| p.get("text").and_then(Json::as_str)).collect::<Vec<_>>().join("\n"),
        Some(c) => c.as_str().unwrap_or("").to_string(),
        None => String::new(),
    }
}

// The messages of the last turn: from the last message the user wrote (not a tool result) to the end.
pub fn last_turn(messages: &[Json]) -> &[Json] {
    let from = messages.iter().rposition(|m| role(m) == "user" && !content(m).starts_with("RESULT ")).unwrap_or(0);
    &messages[from..]
}

// What the search tools brought back in a turn, oldest first, cut to R_CHARS in all; empty when the turn
// called none. The chat keeps tool calls in one form (assistant tool_calls, then tool messages) whatever
// the wire mode, so this reads that form.
pub fn search_results(turn: &[Json]) -> String {
    let mut ids: Vec<String> = Vec::new();
    for m in turn {
        for c in m.get("tool_calls").and_then(Json::as_arr).unwrap_or(&[]) {
            let name = c.get("function").and_then(|f| f.get("name")).and_then(Json::as_str).unwrap_or("");
            if SEARCH_TOOLS.contains(&name) {
                ids.push(c.get("id").and_then(Json::as_str).unwrap_or("").to_string());
            }
        }
    }
    let mut out = String::new();
    for m in turn {
        if role(m) != "tool" {
            continue;
        }
        let id = m.get("tool_call_id").and_then(Json::as_str).unwrap_or("");
        if ids.iter().any(|x| x == id) {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(content(m).trim());
        }
    }
    cut(&out, R_CHARS)
}

pub fn used_search(turn: &[Json]) -> bool {
    turn.iter().flat_map(|m| m.get("tool_calls").and_then(Json::as_arr).unwrap_or(&[]).iter()).any(|c| {
        let name = c.get("function").and_then(|f| f.get("name")).and_then(Json::as_str).unwrap_or("");
        SEARCH_TOOLS.contains(&name)
    })
}

// ---- 1. the fact ----

#[derive(Debug, Clone, PartialEq)]
pub struct Extract {
    pub subject: String,      // as the question writes it (the capture finds it there)
    pub kind: String,         // what sort of thing it is, in a few words
    pub aliases: Vec<String>, // other ways to write it
    pub fact: String,         // one sentence, English, printable ASCII: the note
    pub from_search: bool,    // the fact came from what the tools brought back
}

const EXTRACT: &str = "Below are a question, your answer to it, and what your tools brought back while you answered. \
Decide whether the answer gave one new fact about one named subject (a person, place, project, product, organization, \
work or the like) that the tool results taught you.\n\
Reply with only this JSON:\n\
{\"learnable\": true or false, \"subject\": \"the name exactly as the question writes it, same letters and case\", \
\"kind\": \"what sort of thing it is, 1 to 4 words\", \"aliases\": [\"other ways to write the name, at most 4\"], \
\"fact\": \"one sentence in plain English (ASCII only, under 40 words) that starts with the name and says the main fact the answer gave\", \
\"from_search\": true or false}\n\
learnable is false when there is no single named subject, when the answer is not a fact about it, or when the answer \
says nothing was found. from_search is true only when the tool results say what the fact says.";

pub fn extract_request(question: &str, answer: &str, results: &str) -> Vec<Json> {
    let r = if results.trim().is_empty() { "(none)".to_string() } else { cut(results, R_CHARS) };
    let u = format!("Question:\n{}\n\nYour answer:\n{}\n\nTool results:\n{}\n\n{}", cut(question, Q_CHARS), cut(answer, A_CHARS), r, EXTRACT);
    vec![msg("system", "You read one exchange and answer only with JSON."), msg("user", &u)]
}

fn str_field(v: &Json, k: &str) -> String {
    v.get(k).and_then(Json::as_str).map(one_line).unwrap_or_default()
}

// None: nothing to learn (the model said so). Err: the answer is not usable.
pub fn parse_extract(text: &str, question: &str) -> Result<Option<Extract>, String> {
    let v = crate::research::steps::find_json(text).ok_or("no JSON in the answer")?;
    if v.get("learnable") == Some(&Json::Bool(false)) {
        return Ok(None);
    }
    let subject = str_field(&v, "subject").trim_matches(|c: char| c == '"' || c == '\'' || c == '`').to_string();
    if subject.is_empty() || subject.chars().count() > MAX_SUBJECT {
        return Err("no subject".into());
    }
    let kind: String = str_field(&v, "kind").chars().take(MAX_KIND).collect();
    let fact = clean_note(&str_field(&v, "fact")).map_err(|e| format!("the fact: {}", e))?;
    if !super::record_ok(&fact) {
        return Err("the fact is not in plain ASCII".into());
    }
    let mut aliases: Vec<String> = Vec::new();
    for a in v.get("aliases").and_then(Json::as_arr).unwrap_or(&[]) {
        let a = a.as_str().map(one_line).unwrap_or_default();
        let a = a.trim_matches(|c: char| c == '"' || c == '\'' || c == '`').to_string();
        if a.is_empty() || a.chars().count() > MAX_SUBJECT || a.to_lowercase() == subject.to_lowercase() || aliases.iter().any(|x| x.to_lowercase() == a.to_lowercase()) {
            continue;
        }
        aliases.push(a);
        if aliases.len() == MAX_ALIASES {
            break;
        }
    }
    // the subject as the question writes it: else an alias that is in the question takes its place
    let mut ex = Extract { subject, kind, aliases, fact, from_search: v.get("from_search") == Some(&Json::Bool(true)) };
    if !question.contains(&ex.subject) {
        if let Some(i) = ex.aliases.iter().position(|a| question.contains(a.as_str())) {
            let a = ex.aliases.remove(i);
            ex.aliases.insert(0, std::mem::replace(&mut ex.subject, a));
        }
    }
    Ok(Some(ex))
}

// the subject is written in the question as it is: the capture can find its last token
pub fn in_question(ex: &Extract, question: &str) -> bool {
    question.contains(&ex.subject)
}

// ---- 2. did it know? ----

// The question alone, as a new chat: no tools, no results, no earlier turns.
pub fn probe_request(question: &str) -> Vec<Json> {
    vec![
        msg("system", "Answer from what you already know. You have no tools. If you do not know, say so plainly."),
        msg("user", question.trim()),
    ]
}

const JUDGE: &str = "A fact and an answer are below. Does the answer already state the fact (the same main point, in any \
words or language)? An answer that says it does not know, guesses something else, or stays vague does not.\n\
Reply with only this JSON: {\"knew\": true or false}";

pub fn judge_request(fact: &str, answer: &str) -> Vec<Json> {
    let u = format!("Fact:\n{}\n\nAnswer:\n{}\n\n{}", fact, cut(answer, A_CHARS), JUDGE);
    vec![msg("system", "You compare two texts and answer only with JSON."), msg("user", &u)]
}

pub fn parse_judge(text: &str) -> Option<bool> {
    let v = crate::research::steps::find_json(text)?;
    match v.get("knew") {
        Some(Json::Bool(b)) => Some(*b),
        _ => None,
    }
}

// ---- 3. the template, other wordings, names that must stay quiet ----

pub const MAX_WORDINGS: usize = 4;
pub const MAX_QUIET: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub template: String,      // a well-known subject of the same kind: the question asked about it must not change
    pub wordings: Vec<String>, // the question in other words, each with the subject written as in the question
    pub quiet: Vec<String>,    // names of the same kind that do not exist, and one close to the subject's
}

const PLAN: &str = "A fact about a subject is to be kept so that you recall it later without searching. To test it, \
reply with only this JSON:\n\
{\"template\": \"one very well-known subject of the same kind that you surely know\", \
\"wordings\": [\"the same question asked in other words, 3 or 4 of them, each writing the subject exactly as below\"], \
\"quiet\": [\"3 or 4 names of the same kind that you are sure do not exist, and one name that looks close to the subject's but is a different one\"]}\n\
Write the wordings in the language of the question. The names in quiet must not be other ways to write the subject.";

pub fn plan_request(question: &str, ex: &Extract) -> Vec<Json> {
    let u = format!(
        "Question:\n{}\n\nSubject (as the question writes it): {}\nKind: {}\nOther spellings: {}\nFact: {}\n\n{}",
        cut(question, Q_CHARS),
        ex.subject,
        if ex.kind.is_empty() { "-" } else { &ex.kind },
        if ex.aliases.is_empty() { "-".to_string() } else { ex.aliases.join(", ") },
        ex.fact,
        PLAN
    );
    vec![msg("system", "You plan a test and answer only with JSON."), msg("user", &u)]
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().trim_end_matches(['?', '.', '!', '\u{061f}']).to_string()
}

fn strings(v: &Json, k: &str) -> Vec<String> {
    v.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|x| x.as_str()).map(one_line).filter(|s| !s.is_empty()).collect()
}

// The plan as kept: wordings that write the subject as the question does, none the same as the question
// or each other; quiet names that are not the subject, an alias or the template, none that is a whole-word
// part of the subject or holds it (a close name, one letter off, is kept: it is the test for namesakes). A plan with no template is not usable; no wordings or no quiet names is (the
// record is then calibrated on fewer).
pub fn parse_plan(text: &str, question: &str, ex: &Extract) -> Result<Plan, String> {
    let v = crate::research::steps::find_json(text).ok_or("no JSON in the answer")?;
    let template = str_field(&v, "template").trim_matches(|c: char| c == '"' || c == '\'' || c == '`').to_string();
    let low = |s: &str| s.to_lowercase();
    let same_as_subject = |n: &str| low(n) == low(&ex.subject) || ex.aliases.iter().any(|a| low(a) == low(n));
    if template.is_empty() || template.chars().count() > MAX_SUBJECT || same_as_subject(&template) || low(&template).contains(&low(&ex.subject)) {
        return Err("no template subject".into());
    }
    let mut seen = vec![norm(question)];
    let mut wordings = Vec::new();
    for w in strings(&v, "wordings") {
        if !w.contains(&ex.subject) || w.chars().count() > Q_CHARS || seen.contains(&norm(&w)) {
            continue;
        }
        seen.push(norm(&w));
        wordings.push(w);
        if wordings.len() == MAX_WORDINGS {
            break;
        }
    }
    let mut quiet: Vec<String> = Vec::new();
    for n in strings(&v, "quiet") {
        let n = n.trim_matches(|c: char| c == '"' || c == '\'' || c == '`').to_string();
        let (ln, ls) = (low(&n), low(&ex.subject));
        if n.is_empty() || n.chars().count() > MAX_SUBJECT || same_as_subject(&n) || ln == low(&template) || super::has_word(&ln, &ls) || super::has_word(&ls, &ln) || quiet.iter().any(|q| low(q) == ln) {
            continue;
        }
        quiet.push(n);
        if quiet.len() == MAX_QUIET {
            break;
        }
    }
    Ok(Plan { template, wordings, quiet })
}

// The question with another name where the subject is (its last place in it): the same question about
// the template subject, an alias or a quiet name.
pub fn swap(question: &str, subject: &str, name: &str) -> String {
    match question.rfind(subject) {
        Some(i) => format!("{}{}{}", &question[..i], name, &question[i + subject.len()..]),
        None => question.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    fn j(s: &str) -> Json {
        json::parse(s).unwrap()
    }

    #[test]
    fn question_ends_with_learn() {
        assert_eq!(fact_question("who is Zorvex Quill @learn"), Some("who is Zorvex Quill".into()));
        assert_eq!(fact_question("  who is Zorvex   @learn?  "), Some("who is Zorvex".into()));
        assert_eq!(fact_question("@learn"), None);
        assert_eq!(fact_question("@learn you should ask first"), None);
        assert_eq!(fact_question("who is Zorvex @learn more"), None);
        assert_eq!(fact_question("+fix wrong @learn"), None);
        assert_eq!(fact_question("@learn about @learn"), None);
        assert_eq!(fact_question("who is Zorvex"), None);
    }

    fn turn() -> Vec<Json> {
        vec![
            j(r#"{"role":"user","content":"old"}"#),
            j(r#"{"role":"assistant","content":"x","tool_calls":[{"id":"a","type":"function","function":{"name":"search","arguments":"{}"}}]}"#),
            j(r#"{"role":"tool","tool_call_id":"a","content":"old result"}"#),
            j(r#"{"role":"user","content":"who is Zorvex?"}"#),
            j(r#"{"role":"assistant","content":"","tool_calls":[{"id":"b","type":"function","function":{"name":"command","arguments":"{}"}},{"id":"c","type":"function","function":{"name":"search","arguments":"{}"}}]}"#),
            j(r#"{"role":"tool","tool_call_id":"b","content":"ls output"}"#),
            j(r#"{"role":"tool","tool_call_id":"c","content":"Zorvex is a lamp maker."}"#),
            j(r#"{"role":"assistant","content":"Zorvex makes lamps."}"#),
        ]
    }

    #[test]
    fn the_last_turn_and_its_results() {
        let all = turn();
        let t = last_turn(&all);
        assert_eq!(t.len(), 5);
        assert!(used_search(t));
        assert_eq!(search_results(t), "Zorvex is a lamp maker.");
        let none = vec![j(r#"{"role":"user","content":"hi"}"#), j(r#"{"role":"assistant","content":"hello"}"#)];
        assert!(!used_search(last_turn(&none)));
        assert_eq!(search_results(last_turn(&none)), "");
        // a text-mode RESULT message is not the user's
        let text = vec![j(r#"{"role":"user","content":"q"}"#), j(r#"{"role":"user","content":"RESULT search:\nx"}"#)];
        assert_eq!(last_turn(&text).len(), 2);
    }

    #[test]
    fn extract_reads_the_json() {
        let q = "who is Zorvex Quill?";
        let t = r#"{"learnable": true, "subject": "Zorvex Quill", "kind": "person", "aliases": ["Z. Quill", "zorvex quill", "Z. Quill"], "fact": "Zorvex Quill is a lamp maker from Oran.", "from_search": true}"#;
        let ex = parse_extract(t, q).unwrap().unwrap();
        assert_eq!(ex.subject, "Zorvex Quill");
        assert_eq!(ex.aliases, vec!["Z. Quill".to_string()]);
        assert!(ex.from_search);
        assert!(in_question(&ex, q));
        assert_eq!(parse_extract(r#"{"learnable": false}"#, q).unwrap(), None);
        assert!(parse_extract("no json", q).is_err());
        assert!(parse_extract(r#"{"learnable": true, "subject": "Zorvex", "fact": "Zorvex est un fabricant de lampes à Oran."}"#, q).is_err());
        assert!(parse_extract(r#"{"learnable": true, "subject": "", "fact": "x"}"#, q).is_err());
    }

    #[test]
    fn an_alias_in_the_question_takes_the_subjects_place() {
        let q = "do you know Z. Quill";
        let t = r#"{"learnable": true, "subject": "Zorvex Quill", "kind": "person", "aliases": ["Z. Quill"], "fact": "Zorvex Quill is a lamp maker.", "from_search": true}"#;
        let ex = parse_extract(t, q).unwrap().unwrap();
        assert_eq!(ex.subject, "Z. Quill");
        assert_eq!(ex.aliases, vec!["Zorvex Quill".to_string()]);
        assert!(in_question(&ex, q));
    }

    #[test]
    fn the_judge() {
        assert_eq!(parse_judge(r#"{"knew": true}"#), Some(true));
        assert_eq!(parse_judge("<think>hm</think>{\"knew\": false}"), Some(false));
        assert_eq!(parse_judge("yes"), None);
        let r = probe_request(" who is Zorvex? ");
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].get("content").and_then(Json::as_str), Some("who is Zorvex?"));
        assert!(judge_request("F", "A").last().unwrap().get("content").and_then(Json::as_str).unwrap().contains("Fact:\nF"));
    }

    fn ex() -> Extract {
        Extract { subject: "Zorvex Quill".into(), kind: "person".into(), aliases: vec!["Z. Quill".into()], fact: "Zorvex Quill makes lamps.".into(), from_search: true }
    }

    #[test]
    fn the_plan_keeps_what_it_can_use() {
        let q = "do you know Zorvex Quill?";
        let t = r#"{"template": "Ada Lovelace",
            "wordings": ["Who is Zorvex Quill?", "do you know zorvex quill", "Do you know Zorvex Quill", "Tell me about Zorvex Quill.", "Who is Zorvex Quill?"],
            "quiet": ["Mirel Hask", "Z. Quill", "Zorvex Quill", "Ada Lovelace", "Zorvex", "Tavin Orrel", "Zorvex Quil", "mirel hask"]}"#;
        let p = parse_plan(t, q, &ex()).unwrap();
        assert_eq!(p.template, "Ada Lovelace");
        assert_eq!(p.wordings, vec!["Who is Zorvex Quill?".to_string(), "Tell me about Zorvex Quill.".to_string()]);
        assert_eq!(p.quiet, vec!["Mirel Hask".to_string(), "Tavin Orrel".to_string(), "Zorvex Quil".to_string()]);
        assert!(parse_plan(r#"{"template": "Zorvex Quill"}"#, q, &ex()).is_err());
        assert!(parse_plan(r#"{"template": "Z. Quill"}"#, q, &ex()).is_err());
        assert!(parse_plan(r#"{"wordings": []}"#, q, &ex()).is_err());
        let bare = parse_plan(r#"{"template": "Ada Lovelace"}"#, q, &ex()).unwrap();
        assert!(bare.wordings.is_empty() && bare.quiet.is_empty());
        assert!(plan_request(q, &ex())[1].get("content").and_then(Json::as_str).unwrap().contains("Subject (as the question writes it): Zorvex Quill"));
    }

    #[test]
    fn swap_puts_a_name_where_the_subject_is() {
        assert_eq!(swap("do you know Zorvex Quill?", "Zorvex Quill", "Ada Lovelace"), "do you know Ada Lovelace?");
        assert_eq!(swap("Zorvex and Zorvex", "Zorvex", "Ada"), "Zorvex and Ada");
        assert_eq!(swap("هل تعرف Zorvex", "Zorvex", "Ada"), "هل تعرف Ada");
        assert_eq!(swap("no subject", "Zorvex", "Ada"), "no subject");
    }
}
