// Experts: sets of instructions the model follows for a kind of task. The model gets one by calling the
// `expert` tool with its name, or when the user writes @experts/<name> in a message. Each expert is a text
// file under include/experts, built into the binary. Adding one is adding a file and a line here.

pub const PROGRAMMER: &str = include_str!("../include/experts/programmer.txt");
pub const PLANNER: &str = include_str!("../include/experts/planner.txt");
pub const SKILLS: &str = include_str!("../include/experts/skills.txt");

// The advisor's own experts: it calls them on its requests before a prompt is sent, one request each, at the
// end of the chat (the cache stays). They are not offered to the chat's model (not in ALL, not by the tool).
// questions: names the areas the advisor's questions should cover; prompt: writes the new prompt from the
// answers; skills: names the skills the work needs and where each new one is saved (the skills expert above
// writes them later, at the start of the work).
pub const ADVISOR_QUESTIONS: &str = include_str!("../include/experts/advisor/questions.txt");
pub const ADVISOR_PROMPT: &str = include_str!("../include/experts/advisor/prompt.txt");
pub const ADVISOR_SKILLS: &str = include_str!("../include/experts/advisor/skills.txt");
// the two layers of questions, asked in this order, each on a request of its own to the questions expert:
// the builder's (how it is made: languages, libraries, layout, parts, where it runs) and the user's (what it
// does, how it looks and is used)
pub const LAYER_BUILD: &str = include_str!("../include/experts/advisor/layer_build.txt");
pub const LAYER_USE: &str = include_str!("../include/experts/advisor/layer_use.txt");

// the experts there are, by name, with what the model reads them for
pub const ALL: [(&str, &str); 3] = [
    ("programmer", "software: code, builds, tests, libraries, bugs, projects"),
    ("planner", "for work of more than about 150 lines of code or of several parts: what is not known is looked up, then a few steps in order. A small program or change needs no planner"),
    ("skills", "designs a skill (only when the user asks by name, or an advisor says so)"),
];

// the instructions of an expert by name; None for a name there is no expert for
pub fn text(name: &str) -> Option<&'static str> {
    match name {
        "programmer" => Some(PROGRAMMER),
        "planner" => Some(PLANNER),
        "skills" => Some(SKILLS),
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
        assert!(text("planner").unwrap().contains("checklist"));
        assert!(text("skills").unwrap().contains("skill"));
    }

    #[test]
    fn small_work_is_written_at_once_and_larger_work_in_few_steps_with_the_why_commented() {
        assert!(PROGRAMMER.contains("A small program (about 150 lines or less) is written in one go") && PROGRAMMER.contains("what each takes and gives back"));
        assert!(PROGRAMMER.contains("Comment the why") && PROGRAMMER.contains("compiler version"));
        assert!(PLANNER.contains("Judge its size first") && PLANNER.contains("never one function alone") && PLANNER.contains("6 at most"));
        // the size they speak of is the one the to-do list is held to
        assert!(PLANNER.contains(&format!("about {} lines", crate::tools::todo::STEP_LINES)) && crate::tools::todo::MAX_PLAN == 6 && crate::tools::todo::MAX_ONE_FILE == 3);
        for t in [PROGRAMMER, PLANNER] {
            let l = t.to_lowercase();
            for w in ["game", "bird", "button", "menu", "flappy"] {
                assert!(!l.contains(w), "{}", w);
            }
        }
    }

    #[test]
    fn the_advisors_experts_are_its_own_and_name_no_topic() {
        for t in [ADVISOR_QUESTIONS, ADVISOR_PROMPT, ADVISOR_SKILLS, LAYER_BUILD, LAYER_USE] {
            assert!(t.len() > 200);
            let l = t.to_lowercase();
            for w in ["game", "bird", "canvas", "react", "python", "website", "flappy"] {
                assert!(!l.contains(w), "{}: {}", w, &t[..60]);
            }
        }
        assert!(ADVISOR_QUESTIONS.contains("not from a fixed list") && ADVISOR_SKILLS.contains("global"));
        // the foundation (what it is built with, how it is laid out, where it runs) before looks
        assert!(ADVISOR_SKILLS.contains("never the thing this request builds"));
        // a short message leaves the user's layer open; short words can settle the builder's layer
        assert!(LAYER_USE.contains("A short message leaves most of this layer open") && LAYER_BUILD.contains("a single letter, an abbreviation or a lowercase name"));
        // larger code is written in pieces that are run
        assert!(PROGRAMMER.contains("A larger one is written in pieces"));
        assert!(ADVISOR_QUESTIONS.contains("The foundation comes first") && ADVISOR_QUESTIONS.contains("libraries") && ADVISOR_QUESTIONS.contains("how it is laid out"));
        // the chat's model is not offered them
        for n in ["questions", "prompt"] {
            assert!(text(n).is_none() && !ALL.iter().any(|e| e.0 == n));
        }
    }
}
