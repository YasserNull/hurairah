// Skills: a folder per skill with a SKILL.md (frontmatter `name` and `description`, then the body).
// Two places: the global one (<home>/skills) and the project's (<root>/.hurairah/skills). A project skill
// hides a global one with the same name. The model sees only the index (name: description) and loads a
// skill's body when it needs it. Saving a skill is checked here (name, sizes, no overwriting).

use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_NAME: usize = 40;
pub const MAX_DESC: usize = 200;
pub const MAX_BODY: usize = 20_000;
pub const MAX_INDEX: usize = 60; // skills named in the index

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    pub project: bool,
}

pub fn global_dir() -> PathBuf {
    crate::session::home().join("skills")
}

pub fn project_dir(root: &Path) -> PathBuf {
    root.join(".hurairah").join("skills")
}

// lowercase letters, digits and single hyphens inside; 1..=MAX_NAME
pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= MAX_NAME
        && !n.starts_with('-')
        && !n.ends_with('-')
        && !n.contains("--")
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

// (name, description, body) of a SKILL.md; None when the frontmatter is missing or has no name
pub fn parse(text: &str) -> Option<(String, String, String)> {
    let t = text.trim_start_matches('\u{feff}');
    let rest = t.strip_prefix("---")?.trim_start_matches(['\r', '\n']);
    let end = rest.find("\n---")?;
    let (head, tail) = rest.split_at(end);
    let body = tail[4..].trim_start_matches(['\r', '\n']).to_string();
    let (mut name, mut desc) = (String::new(), String::new());
    for l in head.lines() {
        if let Some((k, v)) = l.split_once(':') {
            let v = v.trim().trim_matches(['"', '\'']).to_string();
            match k.trim() {
                "name" => name = v,
                "description" => desc = v,
                _ => {}
            }
        }
    }
    if name.is_empty() {
        return None;
    }
    Some((name, desc, body))
}

pub fn render(name: &str, description: &str, body: &str) -> String {
    format!("---\nname: {}\ndescription: {}\n---\n\n{}\n", name, description, body.trim_end())
}

fn scan(dir: &Path, project: bool, out: &mut Vec<Skill>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut found: Vec<Skill> = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let Ok(text) = fs::read_to_string(p.join("SKILL.md")) else { continue };
        let Some((name, description, _)) = parse(&text) else { continue };
        // the folder's name is the skill's name; a SKILL.md that says another is skipped
        if p.file_name().map(|f| f.to_string_lossy() != name.as_str()).unwrap_or(true) || !valid_name(&name) {
            continue;
        }
        found.push(Skill { name, description, dir: p, project });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    out.extend(found);
}

// every skill, the project's first; a global one with a project skill's name is left out
pub fn list(root: Option<&Path>) -> Vec<Skill> {
    let mut v: Vec<Skill> = Vec::new();
    if let Some(r) = root {
        scan(&project_dir(r), true, &mut v);
    }
    let mut g: Vec<Skill> = Vec::new();
    scan(&global_dir(), false, &mut g);
    for s in g {
        if !v.iter().any(|x| x.name == s.name) {
            v.push(s);
        }
    }
    v
}

pub fn find(root: Option<&Path>, name: &str) -> Option<Skill> {
    list(root).into_iter().find(|s| s.name == name)
}

// the index the model is given: one line per skill, capped; "" when there are none
pub fn index(root: Option<&Path>) -> String {
    let v = list(root);
    if v.is_empty() {
        return String::new();
    }
    let mut s = String::new();
    for k in v.iter().take(MAX_INDEX) {
        let d: String = k.description.chars().take(MAX_DESC).collect();
        s.push_str(&format!("- {}: {}\n", k.name, d));
    }
    if v.len() > MAX_INDEX {
        s.push_str(&format!("- (+{} more: /skills list)\n", v.len() - MAX_INDEX));
    }
    s
}

// the skill's text for the model: SKILL.md and the names of the other files beside it
pub fn load(root: Option<&Path>, name: &str) -> Result<String, String> {
    let sk = find(root, name).ok_or_else(|| format!("there is no skill named \"{}\"", name))?;
    let mut text = fs::read_to_string(sk.dir.join("SKILL.md")).map_err(|e| e.to_string())?;
    if text.len() > MAX_BODY + 1000 {
        let mut cut = MAX_BODY + 1000;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n(cut: the skill is longer)\n");
    }
    let mut others: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir(&sk.dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n != "SKILL.md" {
                others.push(n);
            }
        }
    }
    others.sort();
    if !others.is_empty() {
        text.push_str(&format!("\nOther files in {}: {}\n", sk.dir.display(), others.join(", ")));
    }
    Ok(text)
}

// checks a draft; Err names what is wrong
pub fn check(root: Option<&Path>, name: &str, description: &str, body: &str, project: bool) -> Result<(), String> {
    if !valid_name(name) {
        return Err(format!("the name must be lowercase letters, digits and single hyphens, 1 to {} characters (got \"{}\")", MAX_NAME, name));
    }
    let d = description.trim();
    if d.is_empty() || d.chars().count() > MAX_DESC || d.contains('\n') {
        return Err(format!("the description must be one line of 1 to {} characters saying when to use the skill", MAX_DESC));
    }
    if body.trim().is_empty() {
        return Err("the body is empty".to_string());
    }
    if body.len() > MAX_BODY {
        return Err(format!("the body is {} bytes; the most is {}", body.len(), MAX_BODY));
    }
    if body.trim_start().starts_with("---") {
        return Err("the body must not start with ---".to_string());
    }
    if project && root.is_none() {
        return Err("there is no project here; use scope global".to_string());
    }
    if find(root, name).is_some() {
        return Err(format!("a skill named \"{}\" already exists; pick another name", name));
    }
    Ok(())
}

// writes the skill after check(); returns the SKILL.md path
pub fn save(root: Option<&Path>, name: &str, description: &str, body: &str, project: bool) -> Result<PathBuf, String> {
    check(root, name, description, body, project)?;
    let base = match (project, root) {
        (true, Some(r)) => project_dir(r),
        _ => global_dir(),
    };
    let dir = base.join(name);
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    let file = dir.join("SKILL.md");
    fs::write(&file, render(name, description.trim(), body)).map_err(|e| format!("{}: {}", file.display(), e))?;
    Ok(file)
}

// the skills named in a message with @skill/<name>, each once, in order
pub fn mentioned(line: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for w in line.split_whitespace() {
        let w = w.trim_end_matches([':', ',', '.', ';', '!', '?']);
        if let Some(n) = w.strip_prefix("@skill/").filter(|n| valid_name(n)) {
            if !v.iter().any(|x| x == n) {
                v.push(n.to_string());
            }
        }
    }
    v
}

// the named skills there are not yet
pub fn missing(root: Option<&Path>, names: &[String]) -> Vec<String> {
    names.iter().filter(|n| find(root, n).is_none()).cloned().collect()
}

// the note added to a message that names skills with @skill/<name>: load the saved ones, make the others first;
// `in_project`: the new ones the skills expert said are saved in this project (the rest go to every project)
pub fn mention_note(line: &str, root: Option<&Path>, in_project: &[String]) -> Option<String> {
    let names = mentioned(line);
    if names.is_empty() {
        return None;
    }
    let miss = missing(root, &names);
    let have: Vec<&String> = names.iter().filter(|n| !miss.contains(n)).collect();
    let mut parts = Vec::new();
    if !miss.is_empty() {
        let named: Vec<String> = miss.iter().map(|n| format!("{} (scope {})", n, if root.is_some() && in_project.contains(n) { "project" } else { "global" })).collect();
        parts.push(format!(
            "The work needs skills that are not saved yet: {}. Before the work, make each one: call the expert tool with name skills, research the area (search, research, docs, this machine), write the skill and save it with the skill tool in the scope named (project: this project only; global: every project). Keep each skill general: it holds the craft (how to use the tool or library, build, test, avoid its known mistakes), not this request's own choices (its names, titles, sizes, colors, files, features), which stay in the prompt and the project's AGENTS.md. Then load it.",
            named.join(", ")
        ));
    }
    if !have.is_empty() {
        let l: Vec<&str> = have.iter().map(|s| s.as_str()).collect();
        parts.push(format!("Load the saved skills {} with the skill tool before the work and follow them.", l.join(", ")));
    }
    Some(format!("({})", parts.join(" ")))
}

// The details of one request that a skill for every project must not carry: what the request quotes ("my app",
// `notes.db`), sizes (1280x720) and numbers of 3 digits or more. A skill the advisor named for every project that
// holds them was written from this request, not as a craft (a GTK skill saved with the app's name and window size).
pub fn request_details(request: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mut add = |w: String| {
        if !w.trim().is_empty() && !v.contains(&w) {
            v.push(w);
        }
    };
    // quoted names
    for q in ['"', '\'', '`'] {
        let parts: Vec<&str> = request.split(q).collect();
        for (i, part) in parts.iter().enumerate() {
            if i % 2 == 1 && i + 1 < parts.len() && part.chars().count() >= 2 && part.chars().count() <= 40 && !part.contains('\n') {
                add(format!("{}{}{}", q, part, q));
            }
        }
    }
    // sizes and numbers
    for w in request.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')) {
        let w = w.trim_matches('.');
        let is_size = w.split_once(['x', 'X']).is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && a.chars().all(|c| c.is_ascii_digit()) && b.chars().all(|c| c.is_ascii_digit()));
        if is_size || (w.len() >= 3 && w.chars().all(|c| c.is_ascii_digit())) {
            add(w.to_string());
        }
    }
    v
}

// which of those details the skill holds: a quoted name quoted in the skill too (in any quotes), a size or number
// as a word of its own (1280 in `set_default_size(w, 1280, 720)`)
pub fn holds_details(text: &str, details: &[String]) -> Vec<String> {
    let words: Vec<&str> = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')).map(|w| w.trim_matches('.')).collect();
    details
        .iter()
        .filter(|d| {
            let first = d.chars().next().unwrap_or(' ');
            if matches!(first, '"' | '\'' | '`') {
                let inner = &d[1..d.len() - 1];
                ['"', '\'', '`'].iter().any(|q| text.contains(&format!("{}{}{}", q, inner, q)))
            } else {
                words.contains(&d.as_str())
            }
        })
        .cloned()
        .collect()
}

// what the model gets back when such a skill is not saved
pub fn details_note(found: &[String]) -> String {
    format!("not saved: this skill is for every project, but it holds details of this request: {}. A skill keeps the craft (how to use the tool or library, build, test, avoid its mistakes) in a general form; this project's names, sizes and choices belong in the prompt and AGENTS.md. Take them out (use a placeholder where an example needs one) and save it again.", found.join(", "))
}

#[cfg(test)]
mod detail_tests {
    use super::*;

    #[test]
    fn a_skill_for_every_project_does_not_carry_the_requests_details() {
        let req = "Make a C GTK3 app called \"test\" with a 1280x720 window and a counter starting at 100.";
        let d = request_details(req);
        assert_eq!(d, vec!["\"test\"", "1280x720", "100"]);
        let body = "Create the window:\n\n    gtk_window_set_title(GTK_WINDOW(w), \"test\");\n    gtk_window_set_default_size(GTK_WINDOW(w), 1280, 720); // 1280x720\n\nTest the build with pkg-config.";
        assert_eq!(holds_details(body, &d), vec!["\"test\"", "1280x720"]);
        // the plain word test, another size, a placeholder: general
        let general = "Test the build. gtk_window_set_title(GTK_WINDOW(w), \"<title>\"); gtk_window_set_default_size(GTK_WINDOW(w), 800, 600);";
        assert!(holds_details(general, &d).is_empty());
        assert!(details_note(&["\"test\"".into()]).contains("AGENTS.md"));
    }
}
