// The model's own to-do list for a request with several steps. Each call gives the whole list,
// so it simply replaces the one before.

use crate::json::Json;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Item {
    pub text: String,
    pub done: bool,
    // what the step needs from the steps before it (file paths, names and signatures, data formats); "" when none.
    // /fission gives it to the worker that does the step, which sees nothing of the earlier steps' turns.
    pub context: String,
    // the thinking level for the step's turn ("low", "medium", ...), from the planner; "" when it gave none
    pub effort: String,
    // what must be seen when the step is done, for work that shows something ("" when the step changes nothing seen)
    pub shows: String,
}

// the list from the call's arguments: {"items": [{"text": ..., "done": ..., "context": ...}]}; plain strings count
// as open steps
pub fn parse(args: &Json) -> Result<Vec<Item>, String> {
    let list = args.get("items").and_then(|v| v.as_arr()).ok_or("todo needs \"items\": a list of {\"text\", \"done\"}")?;
    let mut v = Vec::new();
    for it in list {
        let (text, done, context, effort, shows) = match it {
            Json::Str(s) => (s.clone(), false, String::new(), String::new(), String::new()),
            _ => (
                it.get("text").or_else(|| it.get("step")).and_then(|t| t.as_str()).unwrap_or("").to_string(),
                matches!(it.get("done"), Some(Json::Bool(true))),
                it.get("context").and_then(|t| t.as_str()).unwrap_or("").trim().to_string(),
                it.get("effort").and_then(|t| t.as_str()).unwrap_or("").trim().to_lowercase(),
                it.get("shows").and_then(|t| t.as_str()).unwrap_or("").trim().to_string(),
            ),
        };
        if !text.trim().is_empty() {
            v.push(Item { text: text.trim().to_string(), done, context, effort, shows });
        }
    }
    if v.is_empty() {
        return Err("the to-do list is empty".into());
    }
    Ok(v)
}

// A step is marked done only in its own turn. `driving`: the step being driven now (its place and text), None
// outside a step (the turn that plans). A step newly marked done that is not that one goes back to open, and
// is returned: a model that wrote much at once marks the rest done in one go, and those steps would never be
// checked, tested or reviewed. A step that was done already in the list before stays done. `no_code`: the turn
// that plans wrote no code yet in this request, so what it marks done is work with no code to check (the planner's
// research): it stays done, and does not go to a worker of its own (one wrote its research into a file and called
// a grep of it a check).
// `same`: which step of `old` each new one is (same_steps), so a done step said in other words stays done.
pub fn guard(old: &[Item], new: Vec<Item>, driving: Option<(usize, &str)>, no_code: bool, same: &[Option<usize>]) -> (Vec<Item>, Vec<String>) {
    let mut reopened = Vec::new();
    let mut v = new;
    let own = driving.and_then(|(i, _)| place_of(same, i));
    for (k, it) in v.iter_mut().enumerate() {
        if !it.done || old.iter().any(|o| o.done && o.text == it.text) || same[k].map(|i| old[i].done).unwrap_or(false) {
            continue;
        }
        if driving.is_none() && no_code {
            continue;
        }
        if matches!(driving, Some((_, t)) if it.text == t || own == Some(k)) {
            continue;
        }
        it.done = false;
        reopened.push(it.text.clone());
    }
    (v, reopened)
}

// the words of a step's text, to see whether two texts name one step
fn words(t: &str) -> std::collections::BTreeSet<String> {
    t.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '-')))
        .map(|w| w.trim_matches(|c| c == '.' || c == '-').to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

// a word that numbers a step: "2", "1a", "1b-ii" (a number, one letter at most, then single letters or roman numbers);
// "24px", "3x4" and "3-arg" are words like any other
fn numbers_a_step(w: &str) -> bool {
    let mut parts = w.split('-');
    let first = parts.next().unwrap_or("");
    let rest = first.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < first.len()
        && (rest.is_empty() || (rest.len() == 1 && rest.chars().all(|c| c.is_ascii_lowercase())))
        && parts.all(|p| (p.len() == 1 && p.chars().all(|c| c.is_ascii_alphanumeric())) || (!p.is_empty() && p.chars().all(|c| "ivx".contains(c))))
}

// the words two steps share, over the words of the shorter one. 0 when the numbers in them are all different:
// "part 1" and "part 2", or "1a" and "1b", are two steps, however alike the rest is.
fn alike(a: &str, b: &str) -> (usize, f64) {
    let (a, b) = (words(a), words(b));
    let nums = |s: &std::collections::BTreeSet<String>| s.iter().filter(|w| numbers_a_step(w)).cloned().collect::<std::collections::BTreeSet<_>>();
    let (na, nb) = (nums(&a), nums(&b));
    if !na.is_empty() && !nb.is_empty() && na.is_disjoint(&nb) {
        return (0, 0.0);
    }
    let shared = a.intersection(&b).count();
    (shared, shared as f64 / a.len().min(b.len()).max(1) as f64)
}

// Which step of the list there is each step of a new list is (None: a new step). A model that sends its list again
// says the steps in other words, and a step known by its exact text alone was then a new one: done steps were done
// again, and a failing step got its tries anew (a real run lost hours that way). Each old step is taken once: by its
// exact text, then by the most words shared (at least two, and half of the shorter text), done and open steps alike,
// then a step that shares a word and stands between the same two steps. `reworded` false: by exact text only (the
// list there is belongs to an earlier request).
pub fn same_steps(old: &[Item], new: &[Item], reworded: bool) -> Vec<Option<usize>> {
    let mut same: Vec<Option<usize>> = vec![None; new.len()];
    let mut taken = vec![false; old.len()];
    for (k, n) in new.iter().enumerate() {
        if let Some(i) = (0..old.len()).find(|&i| !taken[i] && old[i].text == n.text) {
            same[k] = Some(i);
            taken[i] = true;
        }
    }
    if !reworded {
        return same;
    }
    let mut pairs: Vec<(f64, usize, usize, usize)> = Vec::new();
    for k in (0..new.len()).filter(|&k| same[k].is_none()) {
        for i in (0..old.len()).filter(|&i| !taken[i]) {
            let (shared, part) = alike(&old[i].text, &new[k].text);
            if shared >= 2 && part >= 0.5 {
                pairs.push((part, i.abs_diff(k), k, i));
            }
        }
    }
    // the most alike first; equal ones by the place in the list
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, _, k, i) in pairs {
        if same[k].is_none() && !taken[i] {
            same[k] = Some(i);
            taken[i] = true;
        }
    }
    for k in 0..new.len() {
        if same[k].is_some() {
            continue;
        }
        let i = if k == 0 { 0 } else { same[k - 1].map(|i| i + 1).unwrap_or(old.len()) };
        let next = if k + 1 == new.len() { i + 1 == old.len() } else { same[k + 1] == Some(i + 1) };
        if i < old.len() && !taken[i] && next && alike(&old[i].text, &new[k].text).0 >= 1 {
            same[k] = Some(i);
            taken[i] = true;
        }
    }
    same
}

// where step `i` of the old list is in the new one: the step that is it, else the one in its place when that one
// is no other step
pub fn place_of(same: &[Option<usize>], i: usize) -> Option<usize> {
    same.iter().position(|s| *s == Some(i)).or_else(|| if matches!(same.get(i), Some(None)) { Some(i) } else { None })
}

// The steps that stand where step `i` of the old list was: the step that is it and the new ones next to it, between
// the steps that were around it (a step split into parts, or replaced). With none there, every new step of the list.
pub fn in_place_of(same: &[Option<usize>], i: usize) -> Vec<usize> {
    let from = (0..same.len()).rev().find(|&k| matches!(same[k], Some(o) if o < i)).map(|k| k + 1).unwrap_or(0);
    let to = (0..same.len()).find(|&k| matches!(same[k], Some(o) if o > i)).unwrap_or(same.len());
    let here: Vec<usize> = (from..to.max(from)).filter(|&k| same[k].is_none() || same[k] == Some(i)).collect();
    if here.is_empty() {
        (0..same.len()).filter(|&k| same[k].is_none()).collect()
    } else {
        here
    }
}

// the pieces of work a text lists at its top level: between commas and semicolons outside brackets and quotes. A
// signature, a name in code, an operator or a number is something the step uses, not work of its own (a real plan of
// four small steps was refused for a context that named six functions, and then refused nine times over)
fn listed_parts(t: &str) -> usize {
    let (mut depth, mut quote, mut parts, mut piece) = (0i32, false, 0usize, String::new());
    let work = |p: &str| !p.contains(['(', '`', '=', '_', '.', '{', '[']) && p.split_whitespace().any(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 3);
    for c in t.chars() {
        match c {
            '`' => quote = !quote,
            '(' | '[' | '{' if !quote => depth += 1,
            ')' | ']' | '}' if !quote => depth -= 1,
            _ => {}
        }
        if matches!(c, ',' | ';') && !quote && depth <= 0 {
            parts += usize::from(work(&piece));
            piece.clear();
        } else {
            piece.push(c);
        }
    }
    parts + usize::from(work(&piece))
}

// one step that lists this many pieces of work is asked to be split, once
pub const MAX_PARTS: usize = 10;
// a step is a piece of about this many lines, and a plan of more steps than these is asked to be put together, once
pub const STEP_LINES: usize = 150;
pub const MAX_PLAN: usize = 6;
pub const MAX_ONE_FILE: usize = 3; // a plan that writes one file only

// The size of a new plan, looked at once in a request: what comes after is saved (a plan sent back again and again cost a
// real run more than the work). Too many steps: each one is a worker's turn, a look, a review and a check, so a small page
// planned function by function took hours. Too much in one step: a plan of one or two steps where one lists the parts of
// a large program.
pub fn size_note(items: &[Item]) -> Option<String> {
    let open: Vec<(usize, &Item)> = items.iter().enumerate().filter(|(_, i)| !i.done).collect();
    let mut files: Vec<String> = open.iter().flat_map(|(_, i)| named_files(i)).filter(|f| crate::review::diff::is_code(f)).collect();
    files.sort();
    files.dedup();
    let most = if files.len() == 1 { MAX_ONE_FILE } else { MAX_PLAN };
    if open.len() > most {
        let what = if files.len() == 1 { format!("{} steps for one file ({})", open.len(), files[0]) } else { format!("{} steps", open.len()) };
        return Some(format!("not saved: {} is more than this work needs. Each step is a turn of its own with its own check and review, so many small steps take hours. Put together what is written and checked together: a step is a piece of the work of about {} lines that can be run, not one function; setup, git, notes and a last test are no steps. Send at most {} steps (one, when the whole work is under about {} lines). If the work is truly larger, send the list again as it is and it is saved.", what, STEP_LINES, most, STEP_LINES));
    }
    if open.len() > 2 {
        return None;
    }
    let (k, n) = open.iter().map(|(k, i)| (*k, listed_parts(&i.text).max(listed_parts(&i.context)))).max_by_key(|x| x.1).filter(|x| x.1 >= MAX_PARTS)?;
    Some(format!("not saved: step {} lists {} parts, which is a large program in one go. Split it into pieces of about {} lines that can each be run, {} steps at most, in the order they depend on each other. If it is small, send the list again as it is and it is saved.", k + 1, n, STEP_LINES, MAX_PLAN))
}

// Is this list a new plan, not the list there is given again (to mark a step done, add or change a step)? It is
// new when no step of it is a step of the list there is.
pub fn new_plan(old: &[Item], new: &[Item]) -> bool {
    !new.iter().any(|n| old.iter().any(|o| o.text == n.text))
}

// A plan for work that is looked at says how the user opens it (`open`), and one of its first two steps shows
// something: else the parts are only seen together at the end, with the mistakes of all of them (a real run wrote for
// hours before its page was opened the way the user does, and nothing had ever been drawn). Asked for once.
pub fn open_note(items: &[Item], open: Option<&str>) -> Option<String> {
    let steps: Vec<&Item> = items.iter().filter(|i| !i.done).collect();
    let page = steps.iter().any(|i| named_files(i).iter().any(|f| f.ends_with(".html") || f.ends_with(".htm")));
    if steps.is_empty() || open.is_none() && !page || open.is_some() && steps.iter().take(2).any(|i| crate::tools::look::visible(&i.shows)) {
        return None;
    }
    let what = if open.is_none() { "it does not say how the user opens the result, and " } else { "" };
    Some(format!("not saved: {}none of its first two steps shows something. Give the list again with \"open\" next to \"items\" (the page's file or address, or the command that starts the program, exactly as the user will open it) and with \"shows\" on every step that changes what is seen (what must be seen then, in a few words, that a picture tells from an empty page: a shape and its colour and place; not one colour, not that there is no error). Make the first step the smallest version that opens and shows something, and let each next step add one piece to it. The application opens the result itself after each step.", what))
}

// the plan opens the result through a server, and the user's request opens the page from disk (asked for once)
pub fn against_note(page: &str, said: &str) -> String {
    format!("not saved: the list opens the result with `{}`, but the user's request speaks of no server: the user opens {} itself, from disk. Plan for that: give \"open\" as {}, and make the work run when it is opened so. A page opened from disk may not load module files (a script with type=\"module\" and src, import, an import map) nor fetch its own files; load plain scripts, in order. Where the files there now are written the other way, changing that is part of the first step.", said, page, page)
}

// The page the user opens from disk loads module files now, and no step of the plan changes that: nothing written after
// it could ever run (a real run found this out at its end). Asked for once.
pub fn module_note(items: &[Item], page: &str) -> Option<String> {
    // (a plan that only speaks of modules may keep them: a real one said "module script + importmap" and was saved)
    let known = items.iter().any(|i| {
        let t = format!("{} {}", i.text, i.context).to_lowercase().replace(['`', '"', '\''], "");
        let plain = ["plain script", "classic script", "plain <script", "classic <script", "plain js", "non-module"].iter().any(|w| t.contains(w));
        plain || t.split([',', ';', '.', ':', '(', ')']).any(|c| (c.contains("module") || c.contains("importmap") || c.contains("import map")) && c.split(|x: char| !x.is_alphanumeric()).any(|w| ["no", "not", "without", "instead", "remove", "removes", "drop", "drops", "replace", "replaces"].contains(&w)))
    });
    (!known).then(|| format!("not saved: the user opens {} from disk, and it loads files of the project as modules now (type=\"module\" with a local src, or an import of a local file). A browser refuses those from disk, so nothing of this plan would run. Make the first step change that: plain script tags in the order they depend on each other, and no import or export in the project's own files; a library may still come from the web, with import() of its https address or as a build that sets a global (say so in the context of every step that writes or changes one).", page))
}

// the planning turn does not install anything
pub fn install_note(with: &str) -> String {
    format!("not run: this is the planning, and it installs or downloads nothing (`{}`). Plan with what is on this machine; when the work cannot do without something that is missing, say so in the plan, because installing it is the user's choice. A page or a window is looked at with the script your instructions name, which needs nothing more.", with)
}

// what a step's turn is told of it: how the work is opened, and what must be seen when the step is done
pub fn shows_note(open: &str, shows: &str, look: &str) -> String {
    let see = if shows.is_empty() { "This step was not planned to change what is seen; nothing may break.".to_string() } else { format!("What must be seen when this step is done: {}.", shows.trim_end_matches('.')) };
    format!("\nThe user opens the result this way: {}\n{} Before you end, look at it in exactly this way (not through a server or another program) with `{}`, and compare the picture's report with that. The application opens it itself after your turn: a page that gives an error, or shows nothing where it should, is not done.", open, see, look)
}

// the look hurairah took after the step's turn, for the worker: it does not work (`why`), or it is to be compared
pub fn look_prompt(i: usize, total: usize, text: &str, open: &str, shows: &str, why: Option<&str>, report: &str, look: &str) -> String {
    let must = if shows.is_empty() { String::new() } else { format!("\nWhat must be seen now: {}", shows) };
    match why {
        Some(w) => format!("The application opened {} after step {} of {} ({}), as the user does, and it does not work: {}.{}\n\nThe report:\n{}\n\nFind the cause, starting from the errors in the report; when it gives none, log the values the picture depends on and look again. Fix the cause with the edit tool, look again with `{}` until it is right, and end.", open, i + 1, total, text, w, must, report, look),
        None => format!("The application opened {} after step {} of {} ({}), as the user does.{}\n\nThe report:\n{}\n\nCompare the two. When something is missing, in the wrong place or the wrong size or colour, fix it now with the edit tool and look again with `{}`. When it is all there, answer in one line and change nothing.", open, i + 1, total, text, must, report, look),
    }
}

// A list given again without a step's context (to mark one done, say) keeps the context the step had: the same
// text, and none given now.
pub fn keep_context(old: &[Item], new: Vec<Item>) -> Vec<Item> {
    let mut v = new;
    for it in v.iter_mut() {
        if let Some(o) = old.iter().find(|o| o.text == it.text) {
            if it.context.is_empty() {
                it.context = o.context.clone();
            }
            // and its thinking level
            if it.effort.is_empty() {
                it.effort = o.effort.clone();
            }
            if it.shows.is_empty() {
                it.shows = o.shows.clone();
            }
        }
    }
    v
}

// calls the turn wrote, or left, that do not fit the library's own definition: it was told when it wrote them and went on
// (a real run: nothing was drawn, with the right definition two answers above)
pub fn miscall_prompt(list: &[String]) -> String {
    format!("These calls stand in the files now and are wrong by the library's own definition:\n{}\nFix each of them, and every other call in that file that is wrong in the same way, with the edit tool, only the lines that need it, and look at the result again if it is something that opens. Then end.", list.join("\n"))
}

// what the model is told about the steps guard() kept open
pub fn reopened_note(reopened: &[String]) -> String {
    format!(
        "Not marked done, still open: {}. A step is marked done only in its own turn (when its code is written already, that turn checks, tests and fixes it), so each of these comes to you as its own turn.",
        reopened.join("; ")
    )
}

// the lines shown, the first open step marked as the one going on
pub fn lines(items: &[Item]) -> Vec<String> {
    let current = items.iter().position(|i| !i.done);
    let mut v = vec![format!("To-do ({}/{} done)", items.iter().filter(|i| i.done).count(), items.len())];
    for (k, i) in items.iter().enumerate() {
        let mark = if i.done { "✓" } else if Some(k) == current { "✱" } else { "○" };
        v.push(format!("  {} {}", mark, i.text));
        if !i.done && !i.context.is_empty() {
            v.push(format!("      needs: {}", cut(&i.context, 100)));
        }
    }
    v
}

// at most n characters, with ... when cut (on one line)
fn cut(s: &str, n: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n {
        one
    } else {
        format!("{}...", one.chars().take(n).collect::<String>())
    }
}

// what the model gets back
pub fn result(items: &[Item]) -> String {
    let open = items.iter().filter(|i| !i.done).count();
    format!("to-do list saved: {} steps, {} still open", items.len(), open)
}

// ---- /steps: the steps one at a time ----

// what the model is told once its list is written outside a step, and when it runs a command after that
pub const PLAN_ONLY: &str = "Not run now: the plan is saved, so this planning answer only finishes in text, and each step comes to you as a turn of its own. Do this in its step.";

// what a code write gets back while the request's named experts or skills have not been brought in yet
pub fn named_first_note(first: &[String]) -> String {
    format!("Not done: this request named what comes before any code, and it has not been done yet: {}. Call the expert tool for each named expert (and for a missing skill, the expert tool with name skills, then save and load the skill), follow them, and then write the code in the steps.", first.join("; "))
}

// lines inside fenced code blocks (``` ... ```) in an answer's text
pub fn code_lines(text: &str) -> usize {
    let (mut inside, mut n) = (false, 0);
    for l in text.lines() {
        if l.trim_start().starts_with("```") {
            inside = !inside;
        } else if inside && !l.trim().is_empty() {
            n += 1;
        }
    }
    n
}

// this many lines of code written as text, before any plan, is the program written in the answer
pub const TEXT_CODE_LINES: usize = 15;

// the note for an answer that wrote the program as text before any plan
pub const TEXT_CODE_NOTE: &str = "Your last answer wrote the program as code in the text, before any plan, so it was dropped: code in an answer's text is not written to any file and skips the plan and the steps. Bring in the experts the request named with the expert tool, save the plan with the to-do tool, and the steps then write the code with the write and edit tools, one part per step.";

// Code a request may write with no plan, in lines. A small program or change is written, run and tested at once: a real
// run's whole small page (101 lines, written in under a minute) was dropped for a plan of seven steps
pub const UNPLANNED_LINES: usize = 250;
// what is refused starts here: code that goes a little past what was asked for is written already, and to drop it costs a
// real run's minutes of thinking for nothing (one had its whole program refused four times over before a line was saved)
pub const UNPLANNED_MOST: usize = with_slack(UNPLANNED_LINES);

// lines that may still be added past that: a real run's calculator of 341 lines was written, run and right, and the last
// small fix of it was refused for a plan of four steps
pub const REPAIR_LINES: usize = 40;

pub const fn with_slack(lines: usize) -> usize {
    lines + lines * 2 / 5
}

pub fn plan_first_note() -> String {
    format!("Not done: a request writes at most {} lines of code without a plan, and this goes past that. Nothing was written. Work of this size starts with a plan: call the expert tool with name planner, follow it, and save the steps with the to-do tool; each step then comes to you as its own turn and writes its own part.", UNPLANNED_LINES)
}

// the note at the end of the planning answer's last request (no tools are offered there)
pub const PLAN_CLOSE: &str = "The plan is saved in the to-do list. Finish this planning answer now in text only, in a few lines: no tool runs in it (none is offered), and no code is written here. Step 1 then comes to you as a turn of its own, with your tools.";

// added to the result of the to-do call that saves the plan outside a step: the turn ends after this answer's calls
// (the step named is the first open one: a list saved again after step 1 was done goes on with step 2, not "step 1")
pub fn plan_saved(items: &[Item]) -> String {
    match next_open(items) {
        Some(i) => format!("The plan is saved: finish this answer in text, and step {} of {} ({}) comes next as a turn of its own.", i + 1, items.len(), items[i].text.trim()),
        None => "The plan is saved and every step on it is done: finish this answer in text.".to_string(),
    }
}

// the most turns one request's steps take (a list the model keeps growing stops here)
pub const MAX_STEPS: usize = 40;

// the first step not done
pub fn next_open(items: &[Item]) -> Option<usize> {
    items.iter().position(|i| !i.done)
}

// a step the model was given and did not mark done itself is done once its turn is over
pub fn close(items: &mut [Item], text: &str) -> bool {
    match items.iter_mut().find(|i| !i.done && i.text == text) {
        Some(i) => {
            i.done = true;
            true
        }
        None => false,
    }
}

// the message that gives the model one step (i counts from 0)
pub fn step_prompt(i: usize, total: usize, text: &str) -> String {
    format!(
        "Step {} of {} on the to-do list: {}\nDo this step only. Think about this step alone and write its part (this piece, not the next ones): a new file with the write tool, and a file that exists changed with the edit tool, only in the lines that need it. Where a line is there for a reason the code does not show (a version, a system, a compiler, a bug it works around, a fact you found by testing, something that must not change), put a short comment with that reason above it. Then run its check with the command tool (a test you write for it, a build or a run that shows the part works; a part of logic, with no screen in it, is checked by a test that runs it on real cases without a screen; when the step is about the program starting, running or showing something, its check runs the program with a time limit and reads what it does, since a build, `ls` or `file` do not show that) and fix the part until the check passes; when the project has a way to build it (a build file, or a build command in AGENTS.md), the check builds the project, so a call or a name that does not exist fails here and not later, reading its output and logs (add logs where it fails, take them out once it passes). When you do not know how to do something, or meet an error you cannot explain, search before you guess. Then mark the step done with the to-do tool. A commit is not a check, and do not push or throw work away with git (reset, checkout, restore, stash, clean) unless the user asked for it. Do not start the next step: it comes after this one.",
        i + 1,
        total,
        text
    )
}

// the message for a step whose turn stopped before it was done (the call limit, repeats): go on from there
pub fn continue_prompt(i: usize, total: usize, text: &str) -> String {
    format!(
        "Step {} of {} ({}) stopped before it was done. Go on with this step from where it stopped: what was done and what the tools gave back is above, so do not run again what already ran. Finish the step, run its check, and mark it done with the to-do tool.",
        i + 1,
        total,
        text
    )
}

// Added to it: the call that came again and again (its copies are taken out of the chat, so the model is told), and that
// no file was written yet, which is what a step that reads until its calls are over needs to hear.
pub fn continue_note(repeated: Option<&str>, wrote: bool) -> String {
    let mut s = String::new();
    if let Some(c) = repeated {
        s.push_str(&format!("\nIt stopped because this same call came again and again; its result is above, so do not make it again:\n{}", c));
    }
    if !wrote {
        s.push_str("\nNo file was written in this step so far. If the step writes something, you have read enough: your next call writes it, with the write or the edit tool. If it only checks something, your next call is that check.");
    }
    s
}

// The same, when what came again and again was a check that carries its own script and failed: the fault can be the
// script's. A real run's worker wrote its part, then ran such a script with a mistake in it three times over, and the
// part was reported failed and done again.
pub fn script_note(tail: &str) -> String {
    format!("\nThat call is a check whose script is written into the command, and it failed each time:\n{}\nRead that error first. When it comes from the script itself (a name the script does not have, a pattern or a path that is not right), the script is wrong and not the work: do not run it again as it is; mend it, or check in another way. When it tells of the work, fix the work.", tail)
}

// The result was opened by the application after such a check, and it works: the step ends unless a part is missing.
// fault: the end of what the script printed, when it failed.
pub fn script_prompt(i: usize, total: usize, text: &str, open: &str, shows: &str, fault: Option<&str>, report: &str) -> String {
    let must = if shows.is_empty() { String::new() } else { format!("\nWhat must be seen now: {}", shows) };
    let (how, its) = match fault {
        Some(t) => (format!("failed again and again:\n{}\n", t), "its error tells of a real fault in the work, or "),
        None => ("passed, and you ran it again and again.\n".to_string(), ""),
    };
    format!(
        "Step {} of {} ({}): the check script written into your command {}\nThe application opened {} as the user does, and it shows something and reports no error.{}\n\nThe report:\n{}\n\nDo not run that script again. If {}a part of this step is not written yet, or the report does not show what must be seen, fix that now with the edit tool. If nothing is missing, change nothing and end now in text only, in a few lines, with what you did and the names other steps can use.",
        i + 1, total, text, how, open, must, report, its
    )
}

// added to a result when a step's turn has spent half of its calls and written nothing
pub fn reading_note(used: usize, limit: usize) -> String {
    format!("(hurairah: {} of this turn's {} tool calls are used and this step has written no file yet. If the step writes something, stop reading and write it now, in your next call; what is left to look up can be read after.)", used, limit)
}

// While a request is planned: after this many looks the plan is asked for, and after the most no other look runs. A real
// planning made 38 calls, filled the context three times and ended with no plan and no file.
pub const PLAN_LOOKS: usize = 8;
pub const MAX_PLAN_LOOKS: usize = 14;

pub fn plan_now_note(used: usize) -> String {
    format!("(hurairah: {} calls went into looking around and there is no plan yet. Call the to-do tool now with the steps, from what you know; each step looks up what it needs itself when it is done. {} more calls that look are the most.)", used, MAX_PLAN_LOOKS.saturating_sub(used))
}

pub fn plan_now() -> String {
    format!("not run: {} calls went into looking around for this plan, the most there are. Call the to-do tool now with the steps, from what you know. What is still open goes into the context of the step that needs it: that step looks it up itself.", MAX_PLAN_LOOKS)
}

// the message for a step whose turn repeated itself after its check passed: nothing is known to be left, so it ends
pub fn finish_prompt(i: usize, total: usize, text: &str, check: &str) -> String {
    format!(
        "Step {} of {} ({}): its last check passed (`{}` exited 0), no file was changed after it, and then the same calls came again and again. Do not run them again, and do not check again what passed. If a part of this step is truly not written yet, write it now and run its check once. If not, the step is done: end now in text only, in a few lines, with what you did and the names other steps can use.",
        i + 1,
        total,
        text,
        check
    )
}

// the message for a step whose turn ran no check: run it now, fix until it passes
// The planner was brought in but no to-do list was written: the plan goes into the to-do tool now, so the work
// goes one step at a time; what the answer already did is marked done
pub fn plan_prompt() -> String {
    "The planner's instructions were followed for this request, but no to-do list was written, so the work is not split into steps. Write the plan into the to-do tool now: one item per step, as few as the work needs (each a piece of about 150 lines that can be run, not one function), in the order they depend on each other, each with the check that shows it works. Leave every step open: a step whose code was already written is checked, tested and fixed in its own turn. Only the to-do list in this turn: the steps come after it, one at a time.".to_string()
}

// the message for a step of logic whose only check was a look at the screen
pub fn logic_prompt(i: usize, total: usize, text: &str) -> String {
    format!(
        "Step {} of {} ({}) was checked only by looking at the screen, and a picture says nothing of whether its logic is right. Write a test that runs this step's logic without a screen on real cases (the simplest one, a normal one, an edge such as a hit, a wall, a zero or an end) and checks the values it gives back, run it with the command tool (for a page's script, with node when `command -v node` finds it), fix the part until the test passes, and mark the step done with the to-do tool.",
        i + 1,
        total,
        text
    )
}

pub fn check_prompt(i: usize, total: usize, text: &str) -> String {
    format!(
        "Step {} of {} ({}) ran no check. Run its check now with the command tool: a test for this part, a build or a run that shows it works (when the project has a way to build it, a build file or a build command in AGENTS.md, build it). Read its output and logs; if it fails, add logs where it fails, run it again, fix the part (with the edit tool, only the lines that need it), take out the logs you added, and run the check again until it passes. Then mark the step done with the to-do tool.",
        i + 1,
        total,
        text
    )
}

// the step's check was cut off: it runs once more in a form that ends
pub fn unended_prompt(i: usize, total: usize, text: &str, cmd: &str) -> String {
    format!(
        "The check of step {} of {} ({}) did not finish: `{}` was stopped, which says nothing of whether the work is right. Run a check that ends by itself: give a program that runs on a time limit of its own (`timeout 5 ...; test $? -eq 124` when running on is right), start a server in the background, or test the part alone. If it shows a fault, fix it with the edit tool and check again; then end in one line.",
        i + 1,
        total,
        text,
        cmd
    )
}

// the testing turn ran nothing but commands that look at files or build them (`ls`, `file`, a compiler): one more
// turn asks it to run the program, since a binary that exists and builds can still do nothing when it runs
// `look`: how a window is looked at here (look.rs; "" where it cannot be)
pub fn run_prompt(look: &str) -> String {
    let s = "Your testing only looked at the files or built them (a listing, `file`, a build): that shows the program exists, not that it works. Run it now with the command tool, with a time limit (for example `timeout 10 ./program; echo \"exit $?\"`), and read its output and exit code. A program that keeps running (a window, a server, a loop) passes only with evidence that it does its work: a server answering, its log lines, or for a window a headless display (`xvfb-run`) and a check that the window exists (`xdotool search --name`, `xwininfo -root -tree`) where those are installed. If it exits at once with an error or shows no sign of working, find the cause and fix it, then run it again. If it cannot be verified here, say so plainly instead of saying it works.";
    with_look(&format!("{}{}", s, RESULT_LINE), look)
}

// The file names a step's text and context name (main.c, src/app/view.py, include/x.h): words with a file
// extension, past quotes and punctuation. A version (3.0) or a number is not one: its extension starts with a letter.
pub fn named_files(item: &Item) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for w in item.text.split_whitespace().chain(item.context.split_whitespace()) {
        let w = w.trim_matches(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '/' | '.' | '-' | '+')));
        let w = w.trim_end_matches('.').trim_start_matches("./");
        let Some((stem, ext)) = w.rsplit_once('.') else { continue };
        let name = stem.rsplit('/').next().unwrap_or(stem);
        if name.is_empty() || ext.is_empty() || ext.len() > 8 || !ext.starts_with(|c: char| c.is_ascii_alphabetic()) || !ext.chars().all(|c| c.is_ascii_alphanumeric()) || w.contains("://") {
            continue;
        }
        if !v.iter().any(|x| x == w) {
            v.push(w.to_string());
        }
    }
    v
}

// does a name a step gives stand for this path (relative to the project)? a bare name matches the file of that
// name in any folder (main.c and src/main.c), a path matches itself
fn names(name: &str, rel: &str) -> bool {
    rel == name || (!name.contains('/') && rel.rsplit('/').next() == Some(name)) || rel.ends_with(&format!("/{}", name))
}

// A new file the step being worked on would create that a later open step names and this step does not: it is
// that step's work (a worker for step 1 that wrote main.c, step 2's file, left step 2 nothing to build on and
// mixed two units in one turn). The later step (counted from 0) and its text; None when it is this step's file.
pub fn later_owner(items: &[Item], current: &str, rel: &str) -> Option<(usize, String)> {
    let at = items.iter().position(|i| i.text == current)?;
    if named_files(&items[at]).iter().any(|n| names(n, rel)) {
        return None;
    }
    items.iter().enumerate().skip(at + 1).find(|(_, i)| !i.done && named_files(i).iter().any(|n| names(n, rel))).map(|(j, i)| (j, i.text.clone()))
}

// what the model gets back for such a file
pub fn later_note(rel: &str, j: usize, text: &str) -> String {
    format!("not written: {} is the work of step {} ({}), which comes after this one. Write only this step's own part now; that step creates its file in its own turn. If this step truly needs the file, write what this step needs in a file of its own, or say in your answer why the plan should change.", rel, j + 1, text.trim())
}

// what a step's turn gets back for a git command that changes the repository, which the user did not ask for
pub fn git_note(what: &str) -> String {
    format!("not run: {} throws work away, moves off it or sends it out, and the user did not ask for it. Write and check the step's part only. A commit is not a check; the check runs or builds the code (a test, a build, a run).", what)
}

// The thinking level for a step's turn: the user's own level when they set one (not auto), else the step's level
// from the plan, else DEFAULT_EFFORT; each only when the model has it. A worker had no level at all (the plan's
// effort lines were in the main chat), so it thought at the server's default, often far too long.
pub const DEFAULT_EFFORT: &str = "medium";

pub fn step_effort(user: Option<&str>, step: &str, model_has: &[String]) -> Option<String> {
    let has = |l: &str| model_has.iter().any(|e| e == l);
    if let Some(u) = user.filter(|u| !u.is_empty() && *u != "auto") {
        return Some(u.to_string());
    }
    if !step.is_empty() && has(step) {
        return Some(step.to_string());
    }
    has(DEFAULT_EFFORT).then(|| DEFAULT_EFFORT.to_string())
}

// every file the steps after this one name, also one that this step names itself (it may only say where it is loaded)
pub fn named_later(items: &[Item], current: &str) -> Vec<String> {
    let at = items.iter().position(|i| i.text == current).map(|p| p + 1).unwrap_or(items.len());
    items[at..].iter().filter(|i| !i.done).flat_map(named_files).collect()
}

// the files later steps create, for a step's message: leave them to those steps
pub fn later_files(items: &[Item], current: &str) -> Vec<String> {
    let Some(at) = items.iter().position(|i| i.text == current) else { return vec![] };
    let own = named_files(&items[at]);
    let mut v: Vec<String> = Vec::new();
    for i in items.iter().skip(at + 1).filter(|i| !i.done) {
        for n in named_files(i) {
            if !own.contains(&n) && !v.contains(&n) {
                v.push(n);
            }
        }
    }
    v
}

#[cfg(test)]
mod text_code_tests {
    use super::*;

    #[test]
    fn a_plan_that_only_speaks_of_modules_may_keep_them() {
        let it = |t: &str, c: &str| Item { text: t.into(), context: c.into(), ..Item::default() };
        // a real plan's words
        let kept = [it("a.js unit 3: bootstrap, dynamic import('x') (module script + importmap in index.html)", "index.html loads a.js as type=module.")];
        assert!(module_note(&kept, "index.html").is_some());
        assert!(module_note(&[it("write the module a.js", "")], "p.html").is_some());
        for t in ["a.js as a plain script", "load a.js without type=\"module\"", "Replace the `module` tag by a script tag", "index.html: remove the importmap", "a.js: no module, no import"] {
            assert!(module_note(&[it(t, "")], "p.html").is_none(), "{}", t);
            assert!(module_note(&[it("the part", t)], "p.html").is_none(), "{}", t);
        }
    }

    #[test]
    fn lines_of_code_in_fences() {
        assert_eq!(code_lines("text\n```cpp\nint a;\n\nint b;\n```\nmore\n```\nx\n```"), 3);
        assert_eq!(code_lines("no code here"), 0);
    }
}

#[cfg(test)]
mod plan_check_tests {
    use super::*;

    fn it(t: &str, d: bool) -> Item {
        Item { text: t.into(), done: d, context: String::new(), effort: String::new(), shows: String::new() }
    }

    #[test]
    fn an_update_is_not_a_new_plan() {
        let old = vec![it("a", false), it("b", false)];
        assert!(!new_plan(&old, &[it("a", true), it("b", false)]));
        assert!(new_plan(&old, &[it("c", false)]));
        assert!(new_plan(&[], &[it("a", false)]));
    }
}

#[cfg(test)]
mod effort_tests {
    use super::*;

    #[test]
    fn a_steps_level_comes_from_the_plan_with_medium_by_default() {
        let has: Vec<String> = ["none", "low", "medium", "high"].iter().map(|s| s.to_string()).collect();
        assert_eq!(step_effort(None, "low", &has).as_deref(), Some("low"));
        assert_eq!(step_effort(Some("auto"), "", &has).as_deref(), Some("medium"));
        assert_eq!(step_effort(None, "xhigh", &has).as_deref(), Some("medium"));
        // the user's own level wins
        assert_eq!(step_effort(Some("high"), "low", &has).as_deref(), Some("high"));
        // a model that lists no levels gets none
        assert_eq!(step_effort(None, "low", &[]), None);
        let it = parse(&crate::json::parse(r#"{"items": [{"text": "a", "effort": "Low"}]}"#).unwrap()).unwrap();
        assert_eq!(it[0].effort, "low");
        // given again without its level, the step keeps it
        let again = keep_context(&it, vec![Item { text: "a".into(), done: true, ..Item::default() }]);
        assert_eq!(again[0].effort, "low");
    }
}

#[cfg(test)]
mod logic_tests {
    use super::*;

    #[test]
    fn a_logic_step_checked_by_a_look_is_asked_for_a_test_without_a_screen() {
        let p = logic_prompt(2, 6, "the collision rules");
        assert!(p.starts_with("Step 3 of 6 (the collision rules)") && p.contains("without a screen") && p.contains("node"), "{}", p);
        assert!(step_prompt(0, 1, "x").contains("a part of logic, with no screen in it, is checked by a test that runs it on real cases without a screen"));
    }
}

#[cfg(test)]
mod split_tests {
    use super::*;

    fn it(t: &str, c: &str, d: bool) -> Item {
        Item { text: t.into(), done: d, context: c.into(), effort: String::new(), shows: String::new() }
    }

    #[test]
    fn a_large_program_in_one_step_is_asked_to_be_split() {
        let all = "canvas rendering, bird physics, pipe generation, collision detection, scoring, particles, screen shake, menus, sound effects, saved scores";
        let n = size_note(&[it("Research the parts", "", true), it("Create the complete game", all, false)]).unwrap();
        assert!(n.contains("step 2 lists 10 parts"), "{}", n);
        // in a plan of several steps that is what a step needs, not all of the work
        assert!(size_note(&[it("a", all, false), it("b", "", false), it("c", "", false)]).is_none());
        assert!(size_note(&[it("a calculator with +, -, *, /, %, **, brackets, decimals and errors", "", false)]).is_none());
    }

    #[test]
    fn names_a_step_uses_are_no_parts() {
        // the context of a real plan's fourth step, refused as "6 parts"
        assert_eq!(listed_parts("physics from step 3: flap(), update(), draw(), state, bird, pipes"), 3);
        assert_eq!(listed_parts("f(a, b), g(c), W=400, `x, y`, +, 3.0"), 0);
    }

    #[test]
    fn a_plan_of_many_small_steps_is_asked_to_be_put_together() {
        let one = |n: usize| (0..n).map(|i| it(&format!("add part {} to flappy.html", i), "", false)).collect::<Vec<_>>();
        assert!(size_note(&one(3)).is_none());
        let n = size_note(&one(4)).unwrap();
        assert!(n.contains("4 steps for one file (flappy.html)") && n.contains("at most 3 steps"), "{}", n);
        let many = |n: usize| (0..n).map(|i| it(&format!("write src/part{}.js", i), "", false)).collect::<Vec<_>>();
        assert!(size_note(&many(6)).is_none());
        assert!(size_note(&many(7)).unwrap().contains("at most 6 steps"));
        // steps that are done do not count
        let mut half = many(8);
        half.iter_mut().take(4).for_each(|i| i.done = true);
        assert!(size_note(&half).is_none());
    }
}

#[cfg(test)]
mod plan_saved_tests {
    use super::*;

    #[test]
    fn the_step_that_comes_next_is_the_first_open_one() {
        let it = |t: &str, d: bool| Item { text: t.into(), done: d, context: String::new(), effort: String::new(), shows: String::new() };
        assert!(plan_saved(&[it("a", false), it("b", false)]).contains("step 1 of 2 (a) comes next"));
        // a list saved again after step 1 was done (the main agent's retry): step 2 comes next
        assert!(plan_saved(&[it("a", true), it("b", false)]).contains("step 2 of 2 (b) comes next"));
        assert!(plan_saved(&[it("a", true)]).contains("every step on it is done"));
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    fn it(t: &str, c: &str) -> Item {
        Item { text: t.into(), done: false, context: c.into(), effort: String::new(), shows: String::new() }
    }

    #[test]
    fn files_named_by_steps_and_who_owns_them() {
        let items = vec![
            it("Create CMakeLists.txt that builds the app with gtk+-3.0", ""),
            it("Write src/main.c with the window and the main loop", "uses app.h"),
            it("Add the button handler", "in `main.c`, calls on_click() from app.h"),
        ];
        assert_eq!(named_files(&items[0]), vec!["CMakeLists.txt"]);
        assert_eq!(named_files(&items[1]), vec!["src/main.c", "app.h"]);
        // step 1 writing main.c: step 2's file
        let (j, t) = later_owner(&items, &items[0].text, "src/main.c").unwrap();
        assert_eq!(j, 1);
        assert!(t.contains("main loop"));
        assert!(later_note("src/main.c", j, &t).contains("step 2"));
        // its own file, a file no step names: free
        assert!(later_owner(&items, &items[0].text, "CMakeLists.txt").is_none());
        assert!(later_owner(&items, &items[0].text, "notes.txt").is_none());
        // step 2 names main.c itself: not a later step's
        assert!(later_owner(&items, &items[1].text, "src/main.c").is_none());
        assert_eq!(later_files(&items, &items[0].text), vec!["src/main.c", "app.h", "main.c"]);
    }
}

// How a testing turn ends: hurairah goes by this line, not by the words before it
pub const RESULT_LINE: &str = " End your answer with one line of its own that the application reads: `Result: works` only when your runs showed each thing the request asks for, as its words say it, and nothing you saw speaks against it; `Result: fails - what is wrong` when it does not; `Result: not shown - what is missing` when no run showed it, or when what you saw does not fit what it should be and you did not find out why.";

// a real run had no tool that sends clicks: it wrote one, and that tool took an hour more than the program had
pub const NO_SENDER: &str = " When the user's clicks and keys are all that is left to show, and no tool installed here can send them to the program, do not write a program that sends them: call the functions that handle them from a test, and when that cannot be done, end with `Result: not shown - clicks and keys were not tried`. The user tries them.";

// Is it only the user's own clicks and keys that no run showed? Not when something was seen to be wrong.
pub fn input_only(why: &str) -> bool {
    let low = why.to_lowercase();
    let words: Vec<&str> = low.split(|c: char| !c.is_alphanumeric()).collect();
    let any = |v: &[&str]| words.iter().any(|w| v.contains(w));
    low.starts_with("not shown")
        && (any(&["click", "clicks", "clicked", "press", "presses", "pressed", "keyboard", "keypress", "keystroke", "keystrokes", "hover", "mouse", "pointer", "touch", "tap", "taps", "swipe", "drag", "gesture", "gestures"]) || low.contains("key input") || low.contains("keys were not tried"))
        && !any(&["error", "errors", "fail", "fails", "failed", "wrong", "crash", "crashes", "crashed", "blank", "nothing", "broken"])
}

// the request itself goes with the testing turns: they come long after it, and a real run tested what it had built and
// called it working, which was not what the request had asked for
fn asked_for(request: &str) -> String {
    let request = request.trim();
    if request.is_empty() {
        return String::new();
    }
    let cut: String = request.chars().take(3000).collect();
    format!("\nThe request, word for word:\n<<<\n{}\n>>>\nGo through it before you give the result: for each thing it asks for, say which run showed it. What you built is not the measure, its words are; what it asks for and is not there, or is there in another way, is something to fix now.", cut)
}

// asked when the testing turn's answer had no such line
pub const RESULT_ASK: &str = "Your answer has no result line. From what your runs above showed, and nothing else, answer with that one line only: `Result: works`, `Result: fails - what is wrong` or `Result: not shown - what is missing`.";

// after a test that did not show the work working, the request goes on this many times
pub const MAX_GO_ON: usize = 2;

// The result line of an answer (its last one): None inside for "works", else what is wrong or missing. Read loosely: a
// model writes it in bold, as a list item, or with other words after "works".
pub fn result_of(text: &str) -> Option<Option<String>> {
    let line = text.lines().rev().find_map(|l| {
        let l = l.trim().trim_start_matches(|c: char| !c.is_alphanumeric());
        let rest = l.get(..6).filter(|h| h.eq_ignore_ascii_case("result")).map(|_| &l[6..])?;
        let rest = rest.trim_start_matches(|c: char| c == '*' || c == '`' || c == ' ').strip_prefix(':')?;
        Some(rest.trim_matches(|c: char| c == '*' || c == '`' || c.is_whitespace()).to_string())
    })?;
    let low = line.to_lowercase();
    // "works, but ..." and "works on paper, not shown" are not "works"
    let works = low.starts_with("works") && !["but", "not ", "except", "unverified", "fail"].iter().any(|w| low.contains(w));
    if works {
        return Some(None);
    }
    Some(Some(if line.is_empty() { "no result was given".into() } else { line }))
}

// The test did not show that the work works, and the request is not over with that: the turn that goes on
pub fn go_on_prompt(why: &str, request: &str, look: &str) -> String {
    let s = format!(
        "The test did not show that the work does what the request asks ({}), so the request is not over. Go on with it now; do not end with a list for a next turn, there is none.\n1. Suspect the work first. Follow what happens from how the user opens or starts it to the first thing it shows or does: does each file load that way, does an error come up on the way, which values reach the part that should show it? Print them or log them, and look at the values, not at the code alone.\n2. Then suspect the way you tested: try the same way on something tiny that surely works. If that fails too, the way of testing is wrong, not the machine: use another one.\n3. Fix the cause with the edit tool (only the lines that need it), take out what you added to find it, and test again the way the user uses it.{}{}{}",
        why, NO_SENDER, RESULT_LINE, asked_for(request)
    );
    with_look(&s, look)
}

fn with_look(s: &str, look: &str) -> String {
    if look.is_empty() { s.to_string() } else { format!("{}\n{}", s, look) }
}

// the turn that tests a request's changes: the files it changed, then run the tests, read the logs, fix
// work of at most this many lines (what is written with no plan) gets a short test: a real run of a 34-line script had it right after 23 seconds, tried
// it in seven more commands, wrote 110 lines of tests for it and tried it in seven more, 228 seconds in all
pub const SMALL_LINES: usize = UNPLANNED_MOST;
pub const SMALL_CALLS: usize = 4; // calls of its testing turn after which it is asked for its result

// after the first run that went well in the turn that wrote it: its test comes after the answer
pub const RAN_NOTE: &str = "(That went well. This work is small, and its test is a turn of its own right after your answer, so try no more cases here. If this output shows something wrong, fix that; else give your answer now, in a few lines.)";
// the thinking of hurairah's own turns in small work (its test, the fix of what its review found): at the user's xhigh a
// 47-line script was thought over for a minute before its test ran, and that long again for each fix
pub fn small_effort(user: Option<&str>, levels: &[String]) -> Option<String> {
    (matches!(user, Some("high") | Some("xhigh") | Some("max")) && levels.iter().any(|l| l == "medium")).then(|| "medium".to_string())
}
// after the write of a new small program: a real run went through some thirty inputs of its calculator in its head, for
// nearly two minutes, before it ran it once
pub const RUN_NOTE: &str = "(Run it now, in one command, on a few ordinary inputs, under `timeout 5` (a program that waits for more input, or never ends, is stopped then): what it prints shows a mistake sooner than reading the code again does. Do not go through inputs in your head.)";
// Thinking in one answer of small work (a small project, no plan), in bytes, before anything is written: then it is stopped
// and asked again at low, with the end of what it thought. Nineteen of twenty real answers think less. One thought 38,000
// characters, over six minutes, before it changed a program of 16 lines; another 54,000 in the test of a page.
pub const MOST_THINKING: usize = 14_000;
pub const SMALL_PROJECT: usize = 800; // lines of code it has at most
const THOUGHT_KEPT: usize = 2500; // characters of its end that go back

pub fn thought_note(thinking: &str) -> String {
    let n = thinking.chars().count().saturating_sub(THOUGHT_KEPT);
    let end: String = thinking.chars().skip(n).collect();
    format!("(hurairah: you thought about this for long without writing or running anything, so that was stopped. Do not think it all through again. The end of your thinking was:\n<thinking>\n{}\n</thinking>\nAct on it now, with your next call: make the change, in parts if it is long, or run what answers the question that is open. What comes out shows a mistake sooner. If all is done, give your answer.)", end.trim())
}

pub const ENOUGH_NOTE: &str = "(The work is small, and this is enough testing of it. If something above came out wrong, fix that and run it once more; else give your answer now with its result line, and try no more cases.)";

pub fn small_test_prompt(changed: &[String], request: &str, look: &str) -> String {
    let s = format!(
        "You changed these files in this request: {}.\nNow test the work before you call it done. It is small, so its test is short: write no test file. In one command, with a time limit, run the program itself the way it is used, on up to eight inputs one after the other: ordinary ones, those at the edges (nothing, zero, a negative number, the order of operations, whatever applies here) and a wrong one. For each, say before you run it what must come out, worked out by yourself and not by the program, and compare. A build, `ls` or `file` shows nothing of this. A program that exits at once with an error, or runs with no sign of doing its work, fails the test. When something is wrong, fix it with the edit tool (only the lines that need it) and run the same command again. When nothing is, stop there: the same thing is not shown again in another way, and what the request does not ask for is not added. Remove what you made only for the test. Then say in a line or two what you tested and the result.{}{}{}",
        changed.join(", "),
        // (an empty window has nothing to click)
        if crate::tools::look::asks_empty(request) { "" } else { NO_SENDER },
        RESULT_LINE,
        asked_for(request)
    );
    with_look(&s, look)
}

pub fn test_prompt(changed: &[String], request: &str, look: &str) -> String {
    let mut list: Vec<String> = changed.iter().take(20).cloned().collect();
    if changed.len() > 20 {
        list.push(format!("and {} more", changed.len() - 20));
    }
    let s = format!(
        "You changed these files in this request: {}.\nNow test the work before you call it done, with the command tool: run the project's tests, or write a test for what changed and run it, and run the program itself the way it is used. A build, `ls` or `file` only show that the program exists, not that it works: run it with a time limit (for example `timeout 10 ./program; echo \"exit $?\"`) and read its output and exit code. A program that keeps running (a window, a server, a loop that waits for input) passes only with evidence that it is doing its work: start it as a background job or under the time limit and look for signs of it, such as a server answering on its port, its log lines, or, for a window with no screen here, a headless display (`xvfb-run`) and a check that the window is there (`xdotool search --name` or `xwininfo -root -tree`) where those are installed (`command -v` shows it). A program that exits at once with an error, or runs with no sign of doing its work, fails the test. If you cannot verify that it works, say so plainly; never say it runs when no run showed it. Read the output and the logs. When something fails, add logs where it fails, run it again, find the cause, fix it with the edit tool (only the lines that need it), and take out the logs you added. Go on until it passes. Then say in a line or two what you tested and the result.{}{}{}",
        list.join(", "),
        NO_SENDER,
        RESULT_LINE,
        asked_for(request)
    );
    with_look(&s, look)
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    #[test]
    fn the_result_line_is_read_loosely_and_a_works_with_a_but_is_not_works() {
        for t in ["Tested.\nResult: works", "**Result: works**", "- `Result: works`", "**Result:** works", "result: Works.", "Result: fails - x\nfixed it\nResult: works (exit 0)"] {
            assert_eq!(result_of(t), Some(None), "{}", t);
        }
        assert_eq!(result_of("Result: fails - the page is blank"), Some(Some("fails - the page is blank".into())));
        assert_eq!(result_of("**Result: not shown** - no run"), Some(Some("not shown** - no run".into())));
        for t in ["Result: works but nothing was seen", "Result: works, not verified in a window", "Result:"] {
            assert!(matches!(result_of(t), Some(Some(_))), "{}", t);
        }
        for t in ["It works.", "The result is good", "", "Résult: works"] {
            assert_eq!(result_of(t), None, "{}", t);
        }
    }

    #[test]
    fn only_the_users_own_input_is_left_to_the_user() {
        // the first is a real run's
        for t in ["not shown - the pixel-art drawing and the calculator arithmetic are shown by runs, but no run showed a button press, hover or key reaching the app, so the input path is unverified.", "not shown - clicks and keys were not tried", "not shown** - the keyboard was not tried"] {
            assert!(input_only(t), "{}", t);
        }
        for t in ["not shown - it prints nothing", "fails - a click does nothing", "not shown - after a click the picture is blank", "not shown - the API key is not read", "not shown - no command ran the program", "not shown - not found: road"] {
            assert!(!input_only(t), "{}", t);
        }
        assert!(test_prompt(&[], "", "").contains("The user tries them.") && go_on_prompt("x", "", "").contains("The user tries them."));
    }

    #[test]
    fn going_on_names_no_topic_and_asks_for_the_line_again() {
        let p = go_on_prompt("not shown - x", "draw a line", "LOOK");
        assert!(p.contains("word for word:\n<<<\ndraw a line\n>>>") && !test_prompt(&[], "", "").contains("word for word"), "{}", p);
        assert!(p.contains("(not shown - x)") && p.contains("`Result: works`") && p.ends_with("LOOK"), "{}", p);
        for w in ["game", "webgl", "html", "firefox", "shader"] {
            assert!(!p.to_lowercase().contains(w), "{}", w);
        }
    }

    fn it(t: &str, d: bool) -> Item {
        Item { text: t.into(), done: d, ..Item::default() }
    }

    // the guard as the REPL calls it, on the list of this request given again
    fn guard(old: &[Item], new: Vec<Item>, driving: Option<(usize, &str)>, no_code: bool) -> (Vec<Item>, Vec<String>) {
        let same = same_steps(old, &new, true);
        super::guard(old, new, driving, no_code, &same)
    }

    #[test]
    fn only_the_driven_step_is_marked_done() {
        let old = vec![it("a", true), it("b", false), it("c", false), it("d", false)];
        // in step b's turn the model marks b, c and d done: c and d stay open
        let (v, re) = guard(&old, vec![it("a", true), it("b", true), it("c", true), it("d", true)], Some((1, "b")), false);
        assert_eq!(v.iter().map(|i| i.done).collect::<Vec<_>>(), vec![true, true, false, false]);
        assert_eq!(re, vec!["c", "d"]);
        // the step reworded in place still counts as itself
        let (v, re) = guard(&old, vec![it("a", true), it("b, reworded", true), it("c", false), it("d", false)], Some((1, "b")), false);
        assert!(v[1].done && re.is_empty());
        // the planning turn (no step): nothing is newly done; what was done before stays done
        let (v, re) = guard(&old, vec![it("a", true), it("b", true), it("e", true)], None, false);
        assert_eq!(v.iter().map(|i| i.done).collect::<Vec<_>>(), vec![true, false, false]);
        assert_eq!(re, vec!["b", "e"]);
        assert!(reopened_note(&re).contains("b; e") && reopened_note(&re).contains("its own turn"));
        // the planning turn wrote no code yet: what it marks done (its research) stays done, no worker of its own
        let (v, re) = guard(&[], vec![it("research the parts", true), it("write the game loop", false)], None, true);
        assert_eq!(v.iter().map(|i| i.done).collect::<Vec<_>>(), vec![true, false]);
        assert!(re.is_empty());
    }

    #[test]
    fn a_done_step_said_in_other_words_stays_done() {
        let old = vec![
            it("reader.x: header exposing read(path, out) and its error type", true),
            it("reader.x part 1: split the lines and skip the blank ones", true),
            it("reader.x part 2: turn a line into a record, with its error", false),
            it("run it on the sample", false),
        ];
        let new = vec![
            it("reader.x: read(path, out)", true),
            it("reader.x part 1: line splitting, skip blank lines", true),
            it("reader.x part 2: a line into a record", true),
            it("run it on the sample", false),
        ];
        assert_eq!(same_steps(&old, &new, true), vec![Some(0), Some(1), Some(2), Some(3)]);
        // the two done ones stay done; the open one, reworded too, is not done by saying so
        let (v, re) = guard(&old, new.clone(), None, false);
        assert_eq!(v.iter().map(|i| i.done).collect::<Vec<_>>(), vec![true, true, false, false]);
        assert_eq!(re, vec!["reader.x part 2: a line into a record"]);
        // a list of an earlier request: by exact text only
        assert_eq!(same_steps(&old, &new, false), vec![None, None, None, Some(3)]);
    }

    #[test]
    fn a_done_step_does_not_stand_for_another() {
        // part 1 is gone from the list and part 2 is a new step, however alike the words
        let old = vec![it("reader part 1: the lines of the file", true), it("ship", false)];
        let (v, re) = guard(&old, vec![it("reader part 2: the lines of the file", true), it("ship", false)], None, false);
        assert!(!v[0].done && re.len() == 1);
        // the same with a letter after the number, and a part of a part
        for (was, now) in [("1a", "1b"), ("1b-i", "1b-ii"), ("2", "2a")] {
            let old = vec![it(&format!("reader part {}: the lines of the file", was), true), it("ship", false)];
            let (v, _) = guard(&old, vec![it(&format!("reader part {}: the lines of the file", now), true), it("ship", false)], None, false);
            assert!(!v[0].done, "{} {}", was, now);
        }
        // one done step stands for one step, not for both of the steps like it
        let old = vec![it("write the reader", true), it("ship", false)];
        let (v, _) = guard(&old, vec![it("write the reader", true), it("write the reader tests", true), it("ship", false)], None, false);
        assert_eq!(v.iter().map(|i| i.done).collect::<Vec<_>>(), vec![true, false, false]);
    }

    #[test]
    fn a_step_put_in_before_the_driven_one_does_not_take_its_place() {
        let old = vec![it("a", true), it("write the reader", false), it("ship", false)];
        let new = vec![it("a", true), it("make the folder", true), it("write the reader now", true), it("ship", false)];
        let (v, re) = guard(&old, new, Some((1, "write the reader")), false);
        assert_eq!(v.iter().map(|i| i.done).collect::<Vec<_>>(), vec![true, false, true, false]);
        assert_eq!(re, vec!["make the folder"]);
    }

    #[test]
    fn a_step_with_few_words_left_is_known_by_the_steps_around_it() {
        let old = vec![it("a", true), it("notes.x: undo the first try, delete lines ten to twenty, put the old call back", true), it("c", false)];
        let new = vec![it("a", true), it("notes.x: clean again, one caller, tested", true), it("c", false)];
        assert_eq!(same_steps(&old, &new, true)[1], Some(1));
        // the step was split: its parts stand in its place, a new step further on does not
        let new = vec![it("a", true), it("first half", false), it("second half", false), it("c", false), it("more", false)];
        assert_eq!(in_place_of(&same_steps(&old, &new, true), 1), vec![1, 2]);
        // it is gone and something new is at the end: that one
        let new = vec![it("a", true), it("c", false), it("more", false)];
        assert_eq!(in_place_of(&same_steps(&old, &new, true), 1), vec![2]);
        // nothing in common: a new step
        assert_eq!(same_steps(&old, &[it("a", true), it("other work", true), it("c", false)], true)[1], None);
    }
}

#[cfg(test)]
mod build_check_tests {
    #[test]
    fn a_step_check_builds_the_project_when_it_can() {
        let p = super::step_prompt(0, 2, "unit");
        assert!(p.contains("when the project has a way to build it") && p.contains("fails here and not later"));
        assert!(super::check_prompt(0, 2, "unit").contains("build it"));
    }
}
