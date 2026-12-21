use hurairah::project::{self, cut, find_root, load, AGENTS_MAX, NOTES_MAX};
use std::fs;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-project-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn root_is_the_nearest_git_folder() {
    let d = tmp("root");
    fs::create_dir_all(d.join("repo/.git")).unwrap();
    fs::create_dir_all(d.join("repo/src/deep")).unwrap();
    assert_eq!(find_root(&d.join("repo/src/deep"), None), Some(d.join("repo")));
    // no .git above: the folder itself
    fs::create_dir_all(d.join("plain/x")).unwrap();
    let r = find_root(&d.join("plain/x"), None).unwrap();
    assert!(r.ends_with("plain/x") || r.join(".git").exists());
}

#[test]
fn home_and_slash_are_not_projects() {
    let d = tmp("home");
    assert_eq!(find_root(&d, Some(&d)), None);
    assert_eq!(find_root(std::path::Path::new("/"), None), None);
}

#[test]
fn ensure_makes_the_folder_once() {
    let d = tmp("ensure");
    let id = project::ensure(&d).unwrap();
    assert_eq!(id.len(), 8);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(fs::read_to_string(d.join(".hurairah/.gitignore")).unwrap(), "*\n");
    assert_eq!(project::ensure(&d).unwrap(), id);
    assert_eq!(load(&d).id, id);
}

#[test]
fn agents_then_claude_then_nothing() {
    let d = tmp("agents");
    let p = load(&d);
    assert!(p.agents.is_none());
    assert!(!p.has_context());
    assert!(p.block().starts_with("# Project\nRoot: "));
    fs::write(d.join("CLAUDE.md"), "use tabs").unwrap();
    assert_eq!(load(&d).agents, Some(("CLAUDE.md".into(), "use tabs".into())));
    fs::write(d.join("AGENTS.md"), "build: cargo build").unwrap();
    let p = load(&d);
    assert_eq!(p.agents.as_ref().unwrap().0, "AGENTS.md");
    assert!(p.block().contains("## AGENTS.md"));
    assert!(p.block().contains("cargo build"));
}

#[test]
fn long_files_are_cut() {
    let d = tmp("cut");
    let line = "x".repeat(99) + "\n";
    fs::write(d.join("AGENTS.md"), line.repeat(100)).unwrap();
    let p = load(&d);
    let text = &p.agents.as_ref().unwrap().1;
    assert!(p.agents_cut);
    assert!(text.chars().count() <= AGENTS_MAX);
    assert!(text.ends_with('x'));
    assert!(p.block().contains("cut here"));
    project::save_notes(&d, &"n".repeat(5000)).unwrap();
    let p = load(&d);
    assert!(p.notes.chars().count() <= NOTES_MAX);
    assert!(p.block().contains("## Notes"));
    // notes from an earlier request say when they were written, and the request now comes first where they differ
    let b = p.block();
    assert!(b.contains("written by /init on 20") && b.contains(" UTC") && b.contains("where they differ from the user's request now, the request is right"), "{}", &b[..300]);
    assert!(p.notes_block().starts_with("Project notes"));
}

#[test]
fn cut_keeps_short_text() {
    assert_eq!(cut("  hi \n", 10), ("hi".into(), false));
    let (t, c) = cut("aaaa\nbbbb\ncccc", 12);
    assert!(c);
    assert_eq!(t, "aaaa\nbbbb");
}
