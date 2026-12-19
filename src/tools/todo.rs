// The model's own to-do list for a request with several steps. Each call gives the whole list,
// so it simply replaces the one before.

use crate::json::Json;

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub text: String,
    pub done: bool,
}

// the list from the call's arguments: {"items": [{"text": ..., "done": ...}]}; plain strings count as open steps
pub fn parse(args: &Json) -> Result<Vec<Item>, String> {
    let list = args.get("items").and_then(|v| v.as_arr()).ok_or("todo needs \"items\": a list of {\"text\", \"done\"}")?;
    let mut v = Vec::new();
    for it in list {
        let (text, done) = match it {
            Json::Str(s) => (s.clone(), false),
            _ => (
                it.get("text").or_else(|| it.get("step")).and_then(|t| t.as_str()).unwrap_or("").to_string(),
                matches!(it.get("done"), Some(Json::Bool(true))),
            ),
        };
        if !text.trim().is_empty() {
            v.push(Item { text: text.trim().to_string(), done });
        }
    }
    if v.is_empty() {
        return Err("the to-do list is empty".into());
    }
    Ok(v)
}

// the lines shown, the first open step marked as the one going on
pub fn lines(items: &[Item]) -> Vec<String> {
    let current = items.iter().position(|i| !i.done);
    let mut v = vec![format!("To-do ({}/{} done)", items.iter().filter(|i| i.done).count(), items.len())];
    for (k, i) in items.iter().enumerate() {
        let mark = if i.done { "✓" } else if Some(k) == current { "✱" } else { "○" };
        v.push(format!("  {} {}", mark, i.text));
    }
    v
}

// what the model gets back
pub fn result(items: &[Item]) -> String {
    let open = items.iter().filter(|i| !i.done).count();
    format!("to-do list saved: {} steps, {} still open", items.len(), open)
}

// ---- /steps: the steps one at a time ----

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
        "Step {} of {} on the to-do list: {}\nDo this step only. Think about this step alone and write its part. Then run its check with the command tool (a test you write for it, a build or a run that shows the part works) and fix the part until the check passes. When you do not know how to do something, or meet an error you cannot explain, search before you guess. Then mark the step done with the to-do tool. Do not start the next step: it comes after this one.",
        i + 1,
        total,
        text
    )
}

// the message for a step whose turn ran no check: run it now, fix until it passes
pub fn check_prompt(i: usize, total: usize, text: &str) -> String {
    format!(
        "Step {} of {} ({}) ran no check. Run its check now with the command tool: a test for this part, a build or a run that shows it works. If it fails, fix the part and run the check again until it passes. Then mark the step done with the to-do tool.",
        i + 1,
        total,
        text
    )
}
