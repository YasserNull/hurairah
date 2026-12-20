use hurairah::init::scan::{self, changes, defines, lang_of, outline, scan, tree};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-scan-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn project(d: &PathBuf) {
    fs::create_dir_all(d.join("src/net")).unwrap();
    fs::create_dir_all(d.join("target/debug")).unwrap();
    fs::create_dir_all(d.join("node_modules/x")).unwrap();
    fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    fs::write(d.join("src/main.rs"), "use std::io;\n\nfn main() {\n    run();\n}\n\npub struct Conf {\n    a: u8,\n}\n").unwrap();
    fs::write(d.join("src/net/http.rs"), "pub fn get(url: &str) -> String {\n    String::new()\n}\n").unwrap();
    fs::write(d.join("README.md"), "# X\n\nsome text\n## Build\n").unwrap();
    fs::write(d.join("target/debug/x"), b"\x7fELF\0\0\0").unwrap();
    fs::write(d.join("node_modules/x/i.js"), "function a() {}\n").unwrap();
    fs::write(d.join("logo.png"), b"\x89PNG\0\0").unwrap();
}

#[test]
fn languages_from_names() {
    assert_eq!(lang_of("src/main.rs"), "rust");
    assert_eq!(lang_of("a/Makefile"), "make");
    assert_eq!(lang_of("x.TSX"), "typescript");
    assert_eq!(lang_of(".gitignore"), "");
    assert_eq!(lang_of("LICENSE"), "");
    assert!(scan::is_build_file("app/build.gradle"));
    assert!(!scan::is_build_file("src/lib.rs"));
}

#[test]
fn outlines_find_definitions() {
    assert!(defines("rust", "pub fn new() -> Self {"));
    assert!(defines("rust", "    fn inner(&self) {"));
    assert!(!defines("rust", "    let x = 1;"));
    assert!(defines("python", "class A:"));
    assert!(defines("javascript", "export function a() {"));
    assert!(!defines("javascript", "  const a = 1"));
    assert!(defines("c", "int main(int argc, char **argv) {"));
    assert!(!defines("c", "    if (x) {"));
    assert!(!defines("c", "foo(1);"));
    assert!(defines("markdown", "## Build"));
    assert!(defines("make", "test: build"));
    assert!(!defines("make", "CC := gcc"));
    let o = outline("rust", "use x;\n\nfn main() {\n}\nstruct A {}\n");
    assert_eq!(o, vec!["3: fn main()", "5: struct A {}"]);
    let many = "fn a() {}\n".repeat(100);
    assert_eq!(outline("rust", &many).len(), scan::OUTLINE_MAX);
}

#[test]
fn walk_skips_builds_and_binaries() {
    let d = tmp("walk");
    project(&d);
    let s = scan(&d, &[]);
    let paths: Vec<&str> = s.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["Cargo.toml", "README.md", "src/main.rs", "src/net/http.rs"]);
    assert_eq!(s.skipped, 1); // logo.png
    assert_eq!(s.build_files, vec!["Cargo.toml"]);
    assert_eq!(s.langs[0], ("rust".to_string(), 2));
    let main = s.files.iter().find(|f| f.path == "src/main.rs").unwrap();
    assert_eq!(main.outline, vec!["3: fn main()", "7: pub struct Conf"]);
    assert_eq!(main.lines, 9);
    let t = tree(&s.files);
    assert!(t.contains("Cargo.toml\n"));
    assert!(t.contains("src/ (2 files)"));
    assert!(t.contains("  src/net/ (1 file)"));
}

#[test]
fn git_lists_what_git_knows() {
    let d = tmp("git");
    project(&d);
    let git = |args: &[&str]| Command::new("git").args(args).current_dir(&d).output();
    if git(&["init", "-q"]).is_err() {
        return; // no git here
    }
    fs::write(d.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    fs::create_dir_all(d.join(".hurairah")).unwrap();
    fs::write(d.join(".hurairah/notes.md"), "x").unwrap();
    let files = scan::list(&d);
    assert!(files.contains(&"src/main.rs".to_string()));
    assert!(files.contains(&".gitignore".to_string()));
    assert!(!files.iter().any(|f| f.starts_with("target/") || f.starts_with("node_modules/") || f.starts_with(".hurairah")));
}

#[test]
fn the_map_round_trips_and_shows_changes() {
    let d = tmp("map");
    project(&d);
    let first = scan(&d, &[]);
    fs::create_dir_all(d.join(".hurairah")).unwrap();
    let map = d.join(".hurairah/map.jsonl");
    scan::save_map(&map, &first.files).unwrap();
    let old = scan::load_map(&map);
    assert_eq!(old, first.files);
    fs::write(d.join("src/net/http.rs"), "pub fn post() {}\n").unwrap();
    fs::remove_file(d.join("README.md")).unwrap();
    fs::write(d.join("src/new.rs"), "fn n() {}\n").unwrap();
    let second = scan(&d, &old);
    let (changed, gone) = changes(&old, &second.files);
    assert_eq!(changed, vec!["src/net/http.rs", "src/new.rs"]);
    assert_eq!(gone, vec!["README.md"]);
}

#[test]
fn a_git_project_with_no_ignore_file_leaves_build_output_out() {
    // a git project with no ignore file: a build folder's files are not the project's files (the code reviewer
    // read a build's generated files instead of the code)
    let d = std::env::temp_dir().join(format!("hurairah-scan-gitbuild-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("build/CMakeFiles")).unwrap();
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src/main.c"), "int main(void){return 0;}\n").unwrap();
    std::fs::write(d.join("build/CMakeFiles/gen.c"), "int x;\n").unwrap();
    let ok = std::process::Command::new("git").args(["init", "-q"]).current_dir(&d).status().map(|s| s.success()).unwrap_or(false);
    if ok {
        let files = hurairah::init::scan::list(&d);
        assert!(files.contains(&"src/main.c".to_string()) && !files.iter().any(|f| f.starts_with("build/")), "{:?}", files);
    }
    let _ = std::fs::remove_dir_all(&d);
}
