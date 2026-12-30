// /init: which file uses which, by plain line rules, resolved against the files of the project
use hurairah::init::links::{imports, links, resolve};
use hurairah::init::scan::FileInfo;
use std::collections::BTreeSet;

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn imports_are_read_by_language() {
    assert_eq!(imports("rust", "mod a;\npub mod b;\nmod tests {\nuse crate::x::y::Z;\nuse std::fs;\n"), vec!["mod:a", "mod:b", "crate:x::y::Z"]);
    assert_eq!(imports("python", "import os\nfrom .util import f\nfrom pkg.mod import g\n"), vec!["os", ".util", "pkg.mod"]);
    assert_eq!(imports("javascript", "import x from './a.js';\nconst y = require(\"../b\");\nimport 'react';\n"), vec!["./a.js", "../b", "react"]);
    assert_eq!(imports("c", "#include \"util.h\"\n#include <stdio.h>\n"), vec!["util.h"]);
    assert_eq!(imports("html", "<script src=\"js/main.js\"></script><link href=\"style.css\"><a href=\"https://x.org\">"), vec!["js/main.js", "style.css"]);
    assert_eq!(imports("css", "@import 'base.css';"), vec!["base.css"]);
    assert!(imports("markdown", "# title").is_empty());
}

#[test]
fn imports_resolve_to_project_files() {
    let p = set(&["src/main.rs", "src/a.rs", "src/b/mod.rs", "src/x/y.rs", "pkg/mod.py", "pkg/util.py", "web/index.html", "web/js/main.js", "web/style.css", "web/b.ts", "inc/util.h", "src/c.c"]);
    assert_eq!(resolve("src/main.rs", "rust", "mod:a", &p).as_deref(), Some("src/a.rs"));
    assert_eq!(resolve("src/main.rs", "rust", "mod:b", &p).as_deref(), Some("src/b/mod.rs"));
    assert_eq!(resolve("src/a.rs", "rust", "crate:x::y::Z", &p).as_deref(), Some("src/x/y.rs"));
    assert_eq!(resolve("pkg/mod.py", "python", ".util", &p).as_deref(), Some("pkg/util.py"));
    assert_eq!(resolve("main.py", "python", "pkg.util", &p).as_deref(), Some("pkg/util.py"));
    assert_eq!(resolve("web/index.html", "html", "js/main.js", &p).as_deref(), Some("web/js/main.js"));
    assert_eq!(resolve("web/js/main.js", "javascript", "../b", &p).as_deref(), Some("web/b.ts"));
    assert_eq!(resolve("src/c.c", "c", "util.h", &p).as_deref(), Some("inc/util.h"));
    // a library is no file of the project
    assert_eq!(resolve("web/js/main.js", "javascript", "react", &p), None);
    assert_eq!(resolve("main.py", "python", "os", &p), None);
}

#[test]
fn links_of_a_whole_map() {
    let f = |path: &str, lang: &str, imps: &[&str]| FileInfo { path: path.into(), lang: lang.into(), lines: 1, bytes: 1, hash: "h".into(), outline: vec![], imports: Some(imps.iter().map(|s| s.to_string()).collect()) };
    let files = vec![f("index.html", "html", &["app.js", "app.js", "gone.js"]), f("app.js", "javascript", &["./lib"]), f("lib.js", "javascript", &[])];
    assert_eq!(links(&files), vec![("index.html".to_string(), "app.js".to_string()), ("app.js".into(), "lib.js".into())]);
}

#[test]
fn the_index_answers_without_reading_files() {
    use hurairah::init::index::{file_text, find_text, refresh, tree_block};
    let root = std::env::temp_dir().join(format!("hz-index-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "mod util;\nfn main() {\n    util::go();\n}\n").unwrap();
    std::fs::write(root.join("src/util.rs"), "pub fn go() {}\npub struct Thing;\n").unwrap();
    // no map yet: nothing to refresh
    assert!(refresh(&root).is_none());
    let files = hurairah::init::scan::scan(&root, &[]).files;
    std::fs::create_dir_all(root.join(".hurairah")).unwrap();
    hurairah::init::scan::save_map(&hurairah::init::map_file(&root), &files).unwrap();
    let (files, n) = refresh(&root).unwrap();
    assert_eq!(n, 0);
    let t = file_text(&files, "src/util.rs");
    assert!(t.contains("1: pub fn go()") && t.contains("used by: src/main.rs") && t.contains("uses: no project file"), "{}", t);
    assert!(file_text(&files, "src/main.rs").contains("uses: src/util.rs"));
    assert!(file_text(&files, "util").contains("close: src/util.rs"));
    let f = find_text(&files, "Thing");
    assert!(f.contains("src/util.rs:2: pub struct Thing"), "{}", f);
    assert!(find_text(&files, "Thin").contains("no definition")); // whole words only
    assert!(tree_block(&files).contains("src/ (2 files)"));
    // a file changes: the map follows, reading only it
    std::fs::write(root.join("src/util.rs"), "pub fn go() {}\npub fn more() {}\n").unwrap();
    let (files, n) = refresh(&root).unwrap();
    assert_eq!(n, 1);
    assert!(find_text(&files, "more").contains("src/util.rs:2: pub fn more()"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_first_request_sets_up_a_project_with_no_index() {
    use hurairah::init::{auto, map_file, Auto, MARKER};
    let base = std::env::temp_dir().join(format!("hz-auto-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    // an empty folder: .hurairah/, an AGENTS.md from the request, an empty index
    let empty = base.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(auto(&empty, "build a small tool\nin one file").unwrap(), Auto::Empty);
    let a = std::fs::read_to_string(empty.join("AGENTS.md")).unwrap();
    assert!(a.starts_with(MARKER) && a.contains("> build a small tool\n> in one file"), "{}", a);
    assert!(map_file(&empty).exists() && empty.join(".hurairah/project.json").exists());
    // once there: nothing more
    assert_eq!(auto(&empty, "again").unwrap(), Auto::Nothing);
    // files and no index: the index, and no AGENTS.md written
    let full = base.join("full");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("a.py"), "import b\n").unwrap();
    std::fs::write(full.join("b.py"), "def f(): pass\n").unwrap();
    // a few short files: the index alone
    let small = base.join("small");
    std::fs::create_dir_all(&small).unwrap();
    std::fs::write(small.join("a.py"), "def f(): pass\n").unwrap();
    std::fs::write(small.join("en_US.lang"), "a=b\n".repeat(9000)).unwrap();
    assert_eq!(auto(&small, "fix it").unwrap(), Auto::Small(2));
    assert!(!small.join("AGENTS.md").exists() && std::fs::read_to_string(map_file(&small)).unwrap().contains("a.py"));
    assert_eq!(auto(&small, "again").unwrap(), Auto::Nothing);
    std::fs::write(full.join("c.py"), "x = 1\n".repeat(600)).unwrap();
    // files and no index: the whole /init runs (in the REPL); nothing written here
    assert_eq!(auto(&full, "fix it").unwrap(), Auto::Files);
    assert!(!full.join("AGENTS.md").exists() && !map_file(&full).exists());
    let _ = std::fs::remove_dir_all(&base);
}
