// Experts: sets of instructions the model follows for a kind of task. The model gets one by calling the
// `expert` tool with its name, or when the user writes @experts/<name> in a message. Each expert is a text
// file under include/experts, built into the binary. Adding one is adding a file and a line here.

pub const PROGRAMMER: &str = include_str!("../include/experts/programmer.txt");

// the experts there are, by name, with what the model reads them for
pub const ALL: [(&str, &str); 1] = [("programmer", "software: code, builds, tests, libraries, bugs, projects")];

// the instructions of an expert by name; None for a name there is no expert for
pub fn text(name: &str) -> Option<&'static str> {
    match name {
        "programmer" => Some(PROGRAMMER),
        _ => None,
    }
}

// the names in a message written with @experts/<name> (or @expert/<name>), each once, in order
pub fn mentioned(line: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for w in line.split_whitespace() {
        let w = w.trim_end_matches([':', ',', '.', ';', '!', '?']);
        let rest = w.strip_prefix("@experts/").or_else(|| w.strip_prefix("@expert/"));
        if let Some(n) = rest.filter(|n| !n.is_empty()) {
            if !v.iter().any(|x| x == n) {
                v.push(n.to_string());
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_texts_agree() {
        for (name, _) in ALL {
            assert!(text(name).is_some(), "{}", name);
        }
        assert!(text("nobody").is_none());
        assert!(text("programmer").unwrap().contains("git"));
    }
}
