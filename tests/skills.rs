use hurairah::skills;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

// HURAIRAH_HOME is process-wide, so these tests take turns
static LOCK: Mutex<()> = Mutex::new(());

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hz-skills-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn names() {
    for ok in ["a", "stardew-translate", "x1", "a-b-c"] {
        assert!(skills::valid_name(ok), "{}", ok);
    }
    for bad in ["", "-a", "a-", "a--b", "A", "a b", "a/b", "..", &"x".repeat(41)] {
        assert!(!skills::valid_name(bad), "{}", bad);
    }
}

#[test]
fn parse_and_render_round_trip() {
    let t = skills::render("demo", "use when demoing", "# Steps\n1. go\n");
    let (n, d, b) = skills::parse(&t).unwrap();
    assert_eq!((n.as_str(), d.as_str()), ("demo", "use when demoing"));
    assert_eq!(b.trim(), "# Steps\n1. go");
    assert!(skills::parse("no frontmatter").is_none());
    assert!(skills::parse("---\ndescription: x\n---\nbody").is_none());
}

#[test]
fn save_list_load_and_override() {
    let _g = LOCK.lock().unwrap();
    let home = tmp("home");
    let root = tmp("root");
    std::env::set_var("HURAIRAH_HOME", &home);
    assert_eq!(skills::index(Some(&root)), "");
    skills::save(Some(&root), "alpha", "global one", "body A", false).unwrap();
    skills::save(Some(&root), "beta", "project one", "body B", true).unwrap();
    assert!(root.join(".hurairah/skills/beta/SKILL.md").exists());
    assert!(home.join("skills/alpha/SKILL.md").exists());
    let idx = skills::index(Some(&root));
    assert!(idx.contains("- alpha: global one\n") && idx.contains("- beta: project one\n"), "{}", idx);
    // project first
    assert!(idx.find("beta").unwrap() < idx.find("alpha").unwrap());
    // no project: only the global one
    assert_eq!(skills::list(None).len(), 1);
    // a project skill hides a global one of the same name
    fs::create_dir_all(root.join(".hurairah/skills/alpha")).unwrap();
    fs::write(root.join(".hurairah/skills/alpha/SKILL.md"), skills::render("alpha", "project wins", "P")).unwrap();
    assert!(skills::index(Some(&root)).contains("- alpha: project wins"));
    assert_eq!(skills::list(Some(&root)).len(), 2);
    // load names the other files
    fs::write(root.join(".hurairah/skills/beta/notes.txt"), "x").unwrap();
    let t = skills::load(Some(&root), "beta").unwrap();
    assert!(t.contains("body B") && t.contains("notes.txt"), "{}", t);
    assert!(skills::load(Some(&root), "nope").is_err());
}

#[test]
fn save_refuses_bad_drafts() {
    let _g = LOCK.lock().unwrap();
    let home = tmp("home2");
    let root = tmp("root2");
    std::env::set_var("HURAIRAH_HOME", &home);
    let e = |r: Result<PathBuf, String>| r.unwrap_err();
    assert!(e(skills::save(Some(&root), "Bad Name", "d", "b", false)).contains("name"));
    assert!(e(skills::save(Some(&root), "ok", "", "b", false)).contains("description"));
    assert!(e(skills::save(Some(&root), "ok", "two\nlines", "b", false)).contains("description"));
    assert!(e(skills::save(Some(&root), "ok", "d", "  ", false)).contains("empty"));
    assert!(e(skills::save(Some(&root), "ok", "d", &"x".repeat(skills::MAX_BODY + 1), false)).contains("most"));
    assert!(e(skills::save(Some(&root), "ok", "d", "---\nx", false)).contains("---"));
    assert!(e(skills::save(None, "ok", "d", "b", true)).contains("no project"));
    skills::save(Some(&root), "ok", "d", "b", false).unwrap();
    assert!(e(skills::save(Some(&root), "ok", "d", "b", false)).contains("already exists"));
    // nothing half-written for the refused ones
    assert_eq!(skills::list(Some(&root)).len(), 1);
}

#[test]
fn folder_name_must_match() {
    let _g = LOCK.lock().unwrap();
    let home = tmp("home3");
    std::env::set_var("HURAIRAH_HOME", &home);
    fs::create_dir_all(home.join("skills/one")).unwrap();
    fs::write(home.join("skills/one/SKILL.md"), skills::render("two", "d", "b")).unwrap();
    assert!(skills::list(None).is_empty());
}

#[test]
fn skills_named_in_a_message_are_loaded_or_made() {
    let _g = LOCK.lock().unwrap();
    let home = tmp("mention-home");
    let root = tmp("mention-root");
    std::env::set_var("HURAIRAH_HOME", &home);
    skills::save(Some(&root), "saved-one", "there", "body", false).unwrap();
    let line = "do the work\n@skill/saved-one @skill/new-one @skill/new-one";
    assert_eq!(skills::mentioned(line), vec!["saved-one", "new-one"]);
    assert_eq!(skills::missing(Some(&root), &skills::mentioned(line)), vec!["new-one"]);
    let n = skills::mention_note(line, Some(&root), &[]).unwrap();
    assert!(n.contains("not saved yet: new-one (scope global)") && n.contains("expert tool with name skills"), "{}", n);
    // the skills expert said this one is saved in the project
    let n = skills::mention_note(line, Some(&root), &["new-one".to_string()]).unwrap();
    assert!(n.contains("new-one (scope project)"), "{}", n);
    // no project: every project, whatever was said
    let n = skills::mention_note(line, None, &["new-one".to_string()]).unwrap();
    assert!(n.contains("new-one (scope global)"), "{}", n);
    assert!(n.contains("Load the saved skills saved-one"), "{}", n);
    assert!(skills::mention_note("no skills here", Some(&root), &[]).is_none());
    // only saved ones: nothing to make
    let n = skills::mention_note("@skill/saved-one", Some(&root), &[]).unwrap();
    assert!(!n.contains("not saved yet"), "{}", n);
}
