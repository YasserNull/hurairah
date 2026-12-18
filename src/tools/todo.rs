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
