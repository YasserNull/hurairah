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
