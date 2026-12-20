// /advisor: after each prompt the advisor works with its own experts (include/experts/advisor), each on a
// request of its own. The questions expert reads the prompt and, only when it holds a real request with
// something open in it, names the areas the questions should cover (AREA: lines); greetings, thanks and clear
// requests get NONE. The advisor turns the areas into questions (options A, B, C... and a last "Your answer"),
// and after each round of answers the questions expert looks again for the details the answers opened. The
// model decides how many areas, questions and options; the limits here only keep a broken reply from filling
// the screen. The user sees the new prompt and picks which one is sent. Every request is asked at the end of
// the chat as it stands (in_chat()), so the server takes the chat up from its cache and, once the advisor is
// done, the main request goes on from there too; the chat itself keeps only the prompt that was sent.

use crate::json::Json;
use crate::term::Key;

pub const MAX_QUESTIONS: usize = 12;
pub const MAX_OPTIONS: usize = 10;
pub const MIN_OPTIONS: usize = 0; // an open question (a name, a path) has only "Your answer"
pub const YOURS: &str = "Your answer";
pub const MAX_ROUNDS: usize = 3; // rounds of questions: after each, the advisor checks whether the prompt is enough

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub text: String,
    pub options: Vec<String>, // A, B, C... (YOURS is added by the screen, never here)
    pub recommended: Option<usize>, // the option the model marked (Recommended): picked when the question shows
}

pub const RECOMMENDED: &str = "(Recommended)";

// an option's text without a "(Recommended)" mark at its end, and whether it had one
fn strip_recommended(t: &str) -> (String, bool) {
    let l = t.trim_end().trim_end_matches(['*', '.']).trim_end();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(body) = l.strip_suffix(close) {
            if let Some(i) = body.rfind(open) {
                if body[i + 1..].trim().eq_ignore_ascii_case("recommended") {
                    let rest = body[..i].trim_end().trim_end_matches(['-', '—', ',', ':']).trim_end();
                    return (rest.to_string(), true);
                }
            }
        }
    }
    (t.to_string(), false)
}

fn msg(c: &str) -> Vec<Json> {
    vec![Json::obj(vec![("role", Json::str("user")), ("content", Json::str(c))])]
}

fn head(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if t.len() < s.len() { t + " [...]" } else { t }
}

// The advisor's request at the end of the chat: `chat` exactly as the main request sends it (the same system
// prompt, tools and messages), then the advisor's message. The start is the main request's to the token, so the
// server reads only the advisor's message, and the chat's next turn goes on from the same place: a request of
// its own with only the advisor's message would push the chat out of the engine and the whole chat would be
// read again. The model is told that the message is the advisor's and that it answers in text.
pub fn in_chat(chat: Vec<Json>, ask: Vec<Json>) -> Vec<Json> {
    in_chat_with(chat, ask, ADVISOR_NOTE)
}

// the same for another helper with its own note (the code reviewer: review::NOTE)
pub fn in_chat_with(chat: Vec<Json>, ask: Vec<Json>, note: &str) -> Vec<Json> {
    let mut v = chat;
    for m in ask {
        let c = m.get("content").and_then(Json::as_str).unwrap_or("").to_string();
        let text = format!("{}\n\n{}", note, c);
        v.push(Json::obj(vec![("role", Json::str("user")), ("content", Json::str(&text))]));
    }
    v
}

pub const ADVISOR_NOTE: &str = "[This message is from the assistant's prompt advisor, not the user, and it is not part of the chat: answer it with text only, in the form it asks for, and call no tool.]";

pub const MAX_AREAS: usize = 16; // areas the questions expert can name in one answer (only stops a broken reply)

fn add_experts_line(u: &mut String, experts: &[(&str, &str)]) {
    if experts.is_empty() {
        return;
    }
    u.push_str("\n\nExperts the assistant can bring in:\n");
    for (name, what) in experts {
        u.push_str(&format!("- {}: {}\n", name, what));
    }
    u.push_str("Before the other lines, write one line, always: EXPERTS: and the names this message needs, comma separated, or EXPERTS: none. planner: for every request to make, build, write, change, fix or design something, small or large; never for a question, an explanation or small talk. programmer: when the work touches code. skills: only when the user asks to make or design a skill. Use only the names above.");
}

// The first step of the advisor: it brings the message to the questions expert, which decides whether it needs
// questions at all (NONE for greetings, thanks, clear requests) and, when it does, names the areas they should
// cover (AREA: lines); the advisor then writes the questions (area_questions_request).
// `before`: the last exchange of the chat as (user, assistant), when there is one: what the prompt may refer to
// `experts`: the experts there are (name, what for), empty when /experts is off; then the first line of the
// answer names the ones the request needs (EXPERTS: ...), areas or not
// (the skills the work needs are the skills expert's: skills_request)
pub fn areas_request(prompt: &str, before: Option<(&str, &str)>, experts: &[(&str, &str)]) -> Vec<Json> {
    let mut u = String::from(crate::experts::ADVISOR_QUESTIONS.trim_end());
    u.push_str("\n\nAnswer only NONE, with nothing else, when the message is:\n- a greeting, thanks, a reaction or small talk (hi, hello, thanks, ok, how are you, nice);\n- a short follow-up that the chat so far already settles;\n- a request that is clear enough to answer well as it is: every choice the work needs is made in the message itself.\nA request to make or change something that leaves a choice open (what it is built with, how it is laid out, what it does) is not clear. When you are unsure, it is not clear: name its areas.\n\n");
    u.push_str(crate::experts::LAYER_BUILD.trim_end());
    u.push('\n');
    if let Some((q, a)) = before {
        u.push_str(&format!("\nThe chat so far ended with:\nUser: {}\nAssistant: {}\n(What the message already settles by that is not an open area.)\n", head(q, 600), head(a, 600)));
    }
    u.push_str(&format!("\nThe message:\n{}\n\n", head(prompt.trim(), 4000)));
    u.push_str("Unless no question is needed, start with what the message already settles, then what goes with it, then the open areas, each on its own line in exactly these forms, in the language of the message, and nothing else:\nSETTLED: one thing the message already fixes (a language, a format, a platform, a tool, a limit), in its own words: never asked again\nWITH: the short name of something that must be chosen together with a settled thing to build the result (the other languages or formats that work with it, its libraries, frameworks, tools, versions): what is open in it\nAREA: the area's short name: what is open in it for this request\nEvery settled thing that needs others to make a whole gets its WITH lines: settling one part leaves the parts that go with it open.\n\nIf the message needs questions but nothing in the builder's layer is open, answer only: LAYER: none\nIf no question is needed at all, answer only: NONE");
    add_experts_line(&mut u, experts);
    msg(&u)
}

// The second layer, once the builder's layer is answered (or had nothing open): the questions expert names
// the areas of the user's layer, fitted to the answers so far.
pub fn use_areas_request(prompt: &str, answers: &[(String, String)], settled: &[String]) -> Vec<Json> {
    let mut u = String::from(crate::experts::ADVISOR_QUESTIONS.trim_end());
    u.push_str("\n\n");
    u.push_str(crate::experts::LAYER_USE.trim_end());
    u.push_str(&format!("\n\nThe message:\n{}\n", head(prompt.trim(), 4000)));
    add_settled(&mut u, settled);
    if !answers.is_empty() {
        u.push_str("\nThe builder's layer, asked and answered:\n");
        for (q, a) in answers {
            u.push_str(&format!("- {} -> {}\n", head(q, 300), head(a, 600)));
        }
    }
    u.push_str("\nWrite each open area of the user's layer on its own line in exactly this form, in the language of the message, and nothing else:\nAREA: the area's short name: what is open in it for this request\n\nIf nothing in the user's layer is open, answer only: LAYER: none");
    msg(&u)
}

// The second look: the questions expert answered NONE (no question at all). Before the message goes as it is,
// it is asked once more, with the builder's layer and without the easy way out: a request to make or change
// something leaves choices open unless the message makes them, and when unsure it asks. Its answer is CLEAR,
// or the same SETTLED, WITH and AREA lines as the first request.
pub fn recheck_request(prompt: &str, experts: &[(&str, &str)]) -> Vec<Json> {
    let mut u = String::from(crate::experts::ADVISOR_QUESTIONS.trim_end());
    u.push_str("\n\nA first reading said this message needs no question at all and can go to the assistant as it is. Read it again before it goes. Answer only CLEAR when the message is a greeting, thanks or small talk, a question that only asks for an answer or an explanation, or a request where every choice the work needs is already made in the message itself. A request to make or change something is not clear while any choice the builder must make is open (what it is built with, the libraries or tools, how it is laid out, what it does and shows): name those areas. When you are unsure, it is not clear.\n\n");
    u.push_str(crate::experts::LAYER_BUILD.trim_end());
    u.push_str(&format!("\n\nThe message:\n{}\n\n", head(prompt.trim(), 4000)));
    u.push_str("If it is not clear, write what it settles, what goes with it, and the open areas of the builder's layer, each on its own line in exactly these forms, in the language of the message, and nothing else:\nSETTLED: one thing the message already fixes\nWITH: the short name of something that must be chosen together with a settled thing: what is open in it\nAREA: the area's short name: what is open in it for this request\nIf it needs questions but nothing in the builder's layer is open, answer only: LAYER: none\nIf it is clear, answer only: CLEAR");
    add_experts_line(&mut u, experts);
    msg(&u)
}

// whether the second look's answer is CLEAR, its EXPERTS: line aside
pub fn says_clear(text: &str) -> bool {
    let rest: Vec<&str> = text
        .lines()
        .map(|l| l.trim().trim_matches('*').trim())
        .filter(|l| !l.is_empty() && !(l.len() >= 8 && l.is_char_boundary(8) && l[..8].eq_ignore_ascii_case("EXPERTS:")))
        .collect();
    rest.len() == 1 && rest[0].trim_end_matches('.').eq_ignore_ascii_case("CLEAR")
}

// whether the questions expert's answer is NONE (no question at all), its EXPERTS: line aside; "LAYER: none"
// is not NONE: only this layer has nothing open
pub fn says_none(text: &str) -> bool {
    let rest: Vec<&str> = text
        .lines()
        .map(|l| l.trim().trim_matches('*').trim())
        .filter(|l| !l.is_empty() && !(l.len() >= 8 && l.is_char_boundary(8) && l[..8].eq_ignore_ascii_case("EXPERTS:")))
        .collect();
    rest.len() == 1 && rest[0].trim_end_matches('.').eq_ignore_ascii_case("NONE")
}

// the areas on the AREA: lines of the questions expert's answer ("name: what is open"), each once; a WITH:
// line (what must be chosen with a settled thing) is an area too, and comes first
pub fn parse_areas(text: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for tag in ["WITH:", "AREA:"] {
        let n = tag.len();
        for line in text.lines() {
            let l = line.trim().trim_start_matches(['*', '-', ' ']).trim();
            if l.len() < n || !l.is_char_boundary(n) || !l[..n].eq_ignore_ascii_case(tag) {
                continue;
            }
            let a = l[n..].trim().trim_matches('*').trim().to_string();
            if !a.is_empty() && !a.eq_ignore_ascii_case("none") && !v.iter().any(|x| x.eq_ignore_ascii_case(&a)) && v.len() < MAX_AREAS {
                v.push(a);
            }
        }
    }
    v
}

// what the message already settles, from the SETTLED: lines: never asked again, and every later request is
// told so (a question that offers something else in its place would ask again what the user already said)
pub fn parse_settled(text: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for line in text.lines() {
        let l = line.trim().trim_start_matches(['*', '-', ' ']).trim();
        if l.len() < 8 || !l.is_char_boundary(8) || !l[..8].eq_ignore_ascii_case("SETTLED:") {
            continue;
        }
        let a = l[8..].trim().trim_matches('*').trim().to_string();
        if !a.is_empty() && !a.eq_ignore_ascii_case("none") && !v.iter().any(|x| x.eq_ignore_ascii_case(&a)) && v.len() < MAX_AREAS {
            v.push(a);
        }
    }
    v
}

fn add_settled(u: &mut String, settled: &[String]) {
    if settled.is_empty() {
        return;
    }
    u.push_str("\nAlready settled by the message itself (never ask about these again, and never offer an option that puts something else in their place):\n");
    for t in settled {
        u.push_str(&format!("- {}\n", head(t, 300)));
    }
}

// The advisor writes the questions for the areas the questions expert named. `asked`: the questions asked
// before, with the user's answers (a later round): none of them is asked again, and the new ones go deeper.
pub fn area_questions_request(prompt: &str, areas: &[String], asked: &[(String, String)], settled: &[String]) -> Vec<Json> {
    let mut u = format!("You are the prompt advisor. A user is about to send this message to an AI assistant:\n{}\n\nThe questions expert named the areas that are still open in it:\n", head(prompt.trim(), 4000));
    for a in areas {
        u.push_str(&format!("- {}\n", head(a, 300)));
    }
    add_settled(&mut u, settled);
    if !asked.is_empty() {
        u.push_str("\nAsked already, with the user's answers (never ask one of these again; go into the details the answers opened):\n");
        for (q, a) in asked {
            u.push_str(&format!("- {} -> {}\n", head(q, 300), head(a, 600)));
        }
    }
    u.push_str(
        "\nTurn the areas into questions for the user. Each area gets every question it needs (one or more): every point in it that is open and would change the result is its own question; do not leave one out because the list is getting long. The most important first, in the language of the message. Give each question every real, different answer worth offering as an option, not only the first few that come to mind, and write each option with enough detail to choose from (a short phrase, or a full sentence when that helps). The number of options follows the question, never a habit: two when there are two answers, many when there are many, and, where the user may well want several of them together, the combinations that make sense as options of their own (two of them together, all of them). Never put two features, parts or extras together in one option: every option is one choice about one thing. Something the work may or may not include (a feature, an extra, an optional part) is never an option of a bigger question: it is a question of its own, one per feature, with exactly two options, yes and no in the language of the message; put these after the main questions. A question that has no sensible options (a name, a path, a number only the user knows) has no option lines: the user types the answer. Where one option is the better choice for this request (from the message and the answers so far), end that option with (Recommended): at most one per question, none where only the user can tell. Use exactly this form, one item per line, a blank line between questions, and nothing else (as many option lines as the question has):\nQ: the question\nA: an option\nB: another option (Recommended)",
    );
    msg(&u)
}

// After a round of answers the advisor brings them to the questions expert: is the prompt enough now? The
// answers often open new points (a choice brings its own details), so it looks again, as someone who knows the
// request's field, and names only the detail areas the answers opened or that are still open, or answers
// ENOUGH. The advisor then writes their questions with every earlier answer kept (area_questions_request).
// `round` is the round about to be asked (2 or more).
pub fn more_areas_request(prompt: &str, areas: &[String], answers: &[(String, String)], round: usize, settled: &[String]) -> Vec<Json> {
    let mut u = String::from(crate::experts::ADVISOR_QUESTIONS.trim_end());
    u.push_str(&format!("\n\nThis is round {} of at most {} of questions.\n\nThe message:\n{}\n\nThe areas covered so far:\n", round, MAX_ROUNDS, head(prompt.trim(), 4000)));
    for a in areas {
        u.push_str(&format!("- {}\n", head(a, 300)));
    }
    add_settled(&mut u, settled);
    u.push_str("\nThe questions asked so far, with the user's answers:\n");
    for (q, a) in answers {
        u.push_str(&format!("- {} -> {}\n", head(q, 300), head(a, 600)));
    }
    u.push_str("\nWith these answers, is the message now enough to do the work right the first time? Answers often open new points: a choice that was made brings details of its own that now matter. If it is enough, answer only: ENOUGH. If not, name only the areas these answers opened or that are still open and would change the result: a new area, or the new details inside an area already covered; never one the answers already settle. Each on its own line in exactly this form, in the language of the message, and nothing else:\nAREA: the area's short name: what is open in it now");
    msg(&u)
}

// the questions of a later round that were not asked already (same text, case and spaces aside)
pub fn new_questions(asked: &[Question], got: Vec<Question>) -> Vec<Question> {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let mut v: Vec<Question> = Vec::new();
    for q in got {
        if !asked.iter().chain(v.iter()).any(|a| norm(&a.text) == norm(&q.text)) {
            v.push(q);
        }
    }
    v
}

// The questions in the model's text; empty for NONE, for no question, or for text that is not in the form.
pub fn parse_questions(text: &str) -> Vec<Question> {
    let mut out: Vec<Question> = Vec::new();
    for line in text.lines() {
        let l = line.trim().trim_start_matches(['*', '-', ' ']).trim_end_matches('*');
        if let Some(q) = l.strip_prefix("Q:").or_else(|| l.strip_prefix("Q.")) {
            let q = q.trim().trim_matches('*').trim();
            if !q.is_empty() {
                out.push(Question { text: q.to_string(), options: vec![], recommended: None });
            }
            continue;
        }
        // "A: text", "A) text", "A. text": the letter that is next in the row
        let mut ch = l.chars();
        let (c, sep) = (ch.next(), ch.next());
        if let (Some(c), Some(sep), Some(q)) = (c, sep, out.last_mut()) {
            let want = (b'A' + q.options.len() as u8) as char;
            if c.to_ascii_uppercase() == want && matches!(sep, ':' | ')' | '.') {
                let t = l[c.len_utf8() + sep.len_utf8()..].trim().trim_matches('*').trim();
                let (t, rec) = strip_recommended(t);
                if !t.is_empty() && q.options.len() < MAX_OPTIONS {
                    if rec && q.recommended.is_none() {
                        q.recommended = Some(q.options.len());
                    }
                    q.options.push(t);
                }
            }
        }
    }
    out.retain(|q| q.options.len() >= MIN_OPTIONS);
    out.truncate(MAX_QUESTIONS);
    out
}

// The last step: the advisor brings the prompt and every answer to the prompt expert, which writes the new
// prompt. `answers`: each question with what the user chose or wrote; `experts`: the experts the assistant can
// be told to bring in (name, what for), empty when /experts is off. The new prompt carries @experts/<name> for
// each one the request needs, so the user sees them before it is sent.
pub fn rewrite_request(prompt: &str, answers: &[(String, String)], experts: &[(&str, &str)]) -> Vec<Json> {
    let mut u = format!("{}\n\nThe user's message:\n{}\n\nWhat the user answered when the advisor asked:\n", crate::experts::ADVISOR_PROMPT.trim_end(), head(prompt.trim(), 4000));
    for (q, a) in answers {
        u.push_str(&format!("- {} -> {}\n", head(q, 300), head(a, 600)));
    }
    if !experts.is_empty() {
        u.push_str("\nExperts the assistant can bring in, each by the word @experts/<name> in the prompt:\n");
        for (name, what) in experts {
            u.push_str(&format!("- {}: {}\n", name, what));
        }
        u.push_str("Put @experts/<name> at the end of the new prompt for each expert this request needs: @experts/planner for every request to make, build, write, change, fix or design something, @experts/programmer when the work touches code. More than one when the request needs more; none when no expert fits (a question, a short text). Use only the names above. If the user asks to make or design a skill, the new prompt must contain @experts/skills; never add it otherwise.\n");
    }
    u.push_str("\nAnswer with the new prompt only: no title, no quotes, no explanation.");
    msg(&u)
}

// the new prompt without an @experts/<name> the advisor added that is not one of `names` (the user's own
// stay as written: the chat tells them when an expert does not exist)
pub fn keep_known_experts(fixed: &str, original: &str, names: &[&str]) -> String {
    let theirs = crate::experts::mentioned(original);
    let added: Vec<String> = crate::experts::mentioned(fixed).into_iter().filter(|n| !names.contains(&n.as_str()) && !theirs.contains(n)).collect();
    if added.is_empty() {
        return fixed.to_string();
    }
    let lines: Vec<String> = fixed
        .lines()
        .map(|l| {
            l.split(' ')
                .filter(|w| {
                    let w = w.trim_end_matches([':', ',', '.', ';', '!', '?']);
                    let n = w.strip_prefix("@experts/").or_else(|| w.strip_prefix("@expert/"));
                    !matches!(n, Some(n) if added.iter().any(|a| a == n))
                })
                .collect::<Vec<_>>()
                .join(" ")
                .trim_end()
                .to_string()
        })
        .collect();
    lines.join("\n").trim().to_string()
}

// the experts named on the EXPERTS: line of the model's answer, each once, only those in `names`; the
// programmer always comes with the planner (code work is work to plan), the planner first
pub fn parse_experts(text: &str, names: &[&str]) -> Vec<String> {
    let mut v = parse_expert_names(text, names);
    if v.iter().any(|n| n == "programmer") && !v.iter().any(|n| n == "planner") && names.contains(&"planner") {
        v.insert(0, "planner".to_string());
    }
    v
}

fn parse_expert_names(text: &str, names: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for line in text.lines() {
        let l = line.trim().trim_matches('*').trim();
        if l.len() < 8 || !l[..8].eq_ignore_ascii_case("EXPERTS:") {
            continue;
        }
        for w in l[8..].split([',', ' ', ';']) {
            let w = w.trim().trim_start_matches("@experts/").trim_matches(['*', '.', '`']).to_lowercase();
            if names.contains(&w.as_str()) && !v.contains(&w) {
                v.push(w);
            }
        }
    }
    v
}

// Before the new prompt is written (or a clear prompt sent with its experts), the advisor asks the skills
// expert which skills the work needs, with the answers so far. `index`: the skills saved so far ("" for none).
// It names each with SKILL: lines, saying for a new one where it is saved: this project, or every project.
pub fn skills_request(prompt: &str, answers: &[(String, String)], index: &str) -> Vec<Json> {
    let mut u = format!("{}\n\nThe user's message:\n{}\n", crate::experts::ADVISOR_SKILLS.trim_end(), head(prompt.trim(), 4000));
    if !answers.is_empty() {
        u.push_str("\nWhat the user answered when the advisor asked:\n");
        for (q, a) in answers {
            u.push_str(&format!("- {} -> {}\n", head(q, 300), head(a, 600)));
        }
    }
    u.push_str("\nSkills saved so far:\n");
    u.push_str(if index.trim().is_empty() { "(none)\n" } else { index.trim_end() });
    u.push_str("\n\nAnswer with one line per skill, in exactly this form, and nothing else:\nSKILL: name | saved\nSKILL: name | project\nSKILL: name | global\nsaved for a skill in the list above; project or global for a new one. The name is lowercase letters, digits and hyphens. If the work needs no skill, answer only: SKILLS: none");
    msg(&u)
}

// A skill the skills expert named: its name, and for a new one whether it is saved in this project (true) or
// for every project (false; also for a saved one, where it does not matter)
#[derive(Debug, Clone, PartialEq)]
pub struct SkillPick {
    pub name: String,
    pub project: bool,
}

// the skills on the SKILL: lines (and a SKILLS: line, scope global) of the answer, each once, only valid names
pub fn parse_skills(text: &str) -> Vec<SkillPick> {
    let mut v: Vec<SkillPick> = Vec::new();
    for line in text.lines() {
        let l = line.trim().trim_start_matches(['*', '-', ' ']).trim();
        let (rest, many) = if l.len() >= 7 && l.is_char_boundary(7) && l[..7].eq_ignore_ascii_case("SKILLS:") {
            (&l[7..], true)
        } else if l.len() >= 6 && l.is_char_boundary(6) && l[..6].eq_ignore_ascii_case("SKILL:") {
            (&l[6..], false)
        } else {
            continue;
        };
        let rest = rest.trim().trim_start_matches('*').trim();
        let (names, scope) = if many { (rest, "") } else { rest.split_once('|').map(|(a, b)| (a, b.trim())).unwrap_or((rest, "")) };
        let project = scope.trim_matches(['*', '.', '`', ' ']).eq_ignore_ascii_case("project");
        for w in names.split([',', ' ', ';']) {
            let w = w.trim().trim_start_matches("@skill/").trim_matches(['*', '.', '`']).to_lowercase();
            if w != "none" && crate::skills::valid_name(&w) && !v.iter().any(|x| x.name == w) {
                v.push(SkillPick { name: w, project });
            }
        }
    }
    v
}

// the prompt with @skill/<name> at its end for each skill it does not name yet
pub fn with_skills(prompt: &str, names: &[String]) -> String {
    let have = crate::skills::mentioned(prompt);
    let add: Vec<String> = names.iter().filter(|n| !have.contains(n)).map(|n| format!("@skill/{}", n)).collect();
    if add.is_empty() {
        return prompt.to_string();
    }
    format!("{}\n{}", prompt.trim_end(), add.join(" "))
}

// the prompt with @experts/<name> at its end for each chosen expert it does not name yet
pub fn with_experts(prompt: &str, chosen: &[String]) -> String {
    let have = crate::experts::mentioned(prompt);
    let add: Vec<String> = chosen.iter().filter(|n| !have.contains(n)).map(|n| format!("@experts/{}", n)).collect();
    if add.is_empty() {
        return prompt.to_string();
    }
    format!("{}\n{}", prompt.trim_end(), add.join(" "))
}

// The prompt expert's text without what is not the prompt's own words (@experts/..., @skill/..., an
// "Experts:" line), spaces collapsed: what is compared with the original
fn body_of(t: &str) -> String {
    t.lines()
        .filter(|l| {
            let l = l.trim().to_lowercase();
            !l.starts_with("experts:") && !l.starts_with("skills:")
        })
        .flat_map(|l| l.split_whitespace())
        .filter(|w| !w.starts_with('@'))
        .collect::<Vec<_>>()
        .join(" ")
}

// Whether the prompt expert left the answers out: there were answers, and its prompt is the original again
// (or no longer than it, a few characters aside). A rewrite with answers in it is always longer; a small model
// can copy the message back with only the experts added, and then every answer would be lost.
pub fn answers_left_out(fixed: &str, original: &str, answers: &[(String, String)]) -> bool {
    if answers.is_empty() {
        return false;
    }
    let (f, o) = (body_of(fixed), body_of(original));
    f.to_lowercase() == o.to_lowercase() || f.chars().count() < o.chars().count() + 10
}

// The prompt with the answers as a list under it, written by hurairah itself: what goes when the prompt expert
// left them out or wrote nothing, so an answer is never lost
pub fn with_answers(original: &str, answers: &[(String, String)]) -> String {
    let mut s = format!("{}\n\nMy answers to the advisor's questions:\n", original.trim_end());
    for (q, a) in answers {
        s.push_str(&format!("- {} {}\n", q.trim(), a.trim()));
    }
    s.trim_end().to_string()
}

// the model's rewrite as the prompt: the text without a code fence or quotes around it; None when empty
pub fn clean_prompt(text: &str) -> Option<String> {
    let mut t = text.trim();
    if let Some(r) = t.strip_prefix("```") {
        t = r.split_once('\n').map(|x| x.1).unwrap_or(r);
        t = t.trim_end().strip_suffix("```").unwrap_or(t).trim();
    }
    let t = t.trim_matches(['"', '“', '”']).trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

// the answer to a question typed in a pipe: a letter picks an option, an empty line the recommended one,
// anything else is the user's own
pub fn answer_of(q: &Question, line: &str) -> String {
    let l = line.trim();
    if l.is_empty() {
        return q.recommended.and_then(|i| q.options.get(i).cloned()).unwrap_or_default();
    }
    let mut ch = l.chars();
    if let (Some(c), None) = (ch.next(), ch.next()) {
        let i = c.to_ascii_uppercase() as i32 - 'A' as i32;
        if i >= 0 && (i as usize) < q.options.len() {
            return q.options[i as usize].clone();
        }
    }
    l.to_string()
}

// The last row of a question, "Your answer:", takes the answer typed right on it: while the pick is on
// that row, keys write there and Enter sends it (no second line to open).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OwnEdit {
    Changed, // the text changed: draw the row again
    Submit,  // Enter with text: it is the answer
    Nothing, // a key that does nothing on the row (Enter with no text)
    Pass,    // not for the row: Up, Down, Ctrl+C... go to the picker
}

pub fn own_key(own: &mut String, pasting: &mut bool, k: Key) -> OwnEdit {
    match k {
        Key::PasteStart => {
            *pasting = true;
            OwnEdit::Nothing
        }
        Key::PasteEnd => {
            *pasting = false;
            OwnEdit::Nothing
        }
        // a newline inside a paste is a space: the answer is one line
        Key::Cr | Key::Lf if *pasting => {
            own.push(' ');
            OwnEdit::Changed
        }
        Key::Cr | Key::Lf if own.trim().is_empty() => OwnEdit::Nothing,
        Key::Cr | Key::Lf => OwnEdit::Submit,
        Key::Char(c) => {
            own.push(c);
            OwnEdit::Changed
        }
        Key::Backspace => {
            if own.pop().is_some() { OwnEdit::Changed } else { OwnEdit::Nothing }
        }
        Key::CtrlU => {
            own.clear();
            OwnEdit::Changed
        }
        Key::CtrlW => {
            let t = own.trim_end().to_string();
            let cut = t.rfind(' ').map(|i| i + 1).unwrap_or(0);
            own.truncate(cut);
            OwnEdit::Changed
        }
        _ => OwnEdit::Pass,
    }
}

// the typed answer as the row shows it in `room` cells: its end when it is longer, so the cursor's side shows
pub fn own_shown(own: &str, room: usize) -> String {
    let n = own.chars().count();
    if n <= room || room < 2 {
        return own.to_string();
    }
    let tail: String = own.chars().skip(n - (room - 1)).collect();
    format!("…{}", tail)
}
