// /init: which file uses which. Plain line rules find what a file imports or includes (`imports`, kept as
// written in map.jsonl); `resolve` turns each into a file of the project, against the files there are now,
// so a link to a file added later is found without reading the first file again. An import of something
// outside the project (a library) matches no file and is left out.

use std::collections::BTreeSet;

pub const MAX_IMPORTS: usize = 60; // per file

fn quoted(t: &str) -> Option<String> {
    for q in ['"', '\''] {
        if let Some(i) = t.find(q) {
            if let Some(j) = t[i + 1..].find(q) {
                return Some(t[i + 1..i + 1 + j].to_string());
            }
        }
    }
    None
}

fn word_after<'a>(t: &'a str, p: &str) -> Option<&'a str> {
    let r = t.strip_prefix(p)?;
    let w = r.split(|c: char| c.is_whitespace() || c == ';' || c == '{' || c == ',' || c == '(').next()?;
    (!w.is_empty()).then_some(w)
}

// the imports in a file, as written: a path or a dotted name, by the rules of its language
pub fn imports(lang: &str, text: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mut add = |s: String| {
        let s = s.trim().to_string();
        if !s.is_empty() && !v.contains(&s) && v.len() < MAX_IMPORTS {
            v.push(s);
        }
    };
    for line in text.lines() {
        let t = line.trim();
        match lang {
            "rust" => {
                if let Some(w) = word_after(t, "mod ").or_else(|| word_after(t, "pub mod ")).or_else(|| word_after(t, "pub(crate) mod ")) {
                    if t.trim_end().ends_with(';') {
                        add(format!("mod:{}", w));
                    }
                }
                if let Some(w) = word_after(t, "use crate::").or_else(|| word_after(t, "pub use crate::")) {
                    add(format!("crate:{}", w.trim_end_matches("::")));
                }
            }
            "python" => {
                if let Some(w) = word_after(t, "from ") {
                    add(w.to_string());
                } else if let Some(w) = word_after(t, "import ") {
                    add(w.to_string());
                }
            }
            "javascript" | "typescript" => {
                if t.starts_with("import ") || t.starts_with("export ") || t.contains("require(") || t.contains("import(") {
                    if let Some(q) = quoted(t.rsplit("from").next().unwrap_or(t)).or_else(|| quoted(t)) {
                        add(q);
                    }
                }
            }
            "c" | "cpp" => {
                if t.starts_with("#include") && t.contains('"') {
                    if let Some(q) = quoted(t) {
                        add(q);
                    }
                }
            }
            "java" | "kotlin" => {
                if let Some(w) = word_after(t, "import ") {
                    add(w.trim_end_matches(';').to_string());
                }
            }
            "html" => {
                for key in ["src=", "href="] {
                    let mut rest = t;
                    while let Some(i) = rest.find(key) {
                        rest = &rest[i + key.len()..];
                        if let Some(q) = quoted(rest) {
                            if !q.contains("://") && !q.starts_with('#') && !q.starts_with("data:") && !q.starts_with("mailto:") {
                                add(q);
                            }
                        }
                    }
                }
            }
            "css" => {
                if t.starts_with("@import") {
                    if let Some(q) = quoted(t) {
                        add(q);
                    }
                }
            }
            "shell" => {
                if let Some(w) = word_after(t, "source ").or_else(|| word_after(t, ". ")) {
                    add(w.trim_matches(['"', '\'']).to_string());
                }
            }
            _ => {}
        }
    }
    v
}

fn dir_of(path: &str) -> &str {
    path.rfind('/').map(|i| &path[..i]).unwrap_or("")
}

fn join(dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = if dir.is_empty() { vec![] } else { dir.split('/').collect() };
    for p in rel.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

// the first of `cands` that is a file of the project
fn first(cands: Vec<String>, paths: &BTreeSet<String>) -> Option<String> {
    cands.into_iter().find(|c| paths.contains(c))
}

// one import as written in `from` (of language `lang`) to the project file it names, if there is one
pub fn resolve(from: &str, lang: &str, imp: &str, paths: &BTreeSet<String>) -> Option<String> {
    let dir = dir_of(from);
    match lang {
        "rust" => {
            if let Some(m) = imp.strip_prefix("mod:") {
                // a module of main.rs, lib.rs or mod.rs sits beside it; of any other file, in a folder named after it
                let name = from.rsplit('/').next().unwrap_or(from);
                let base = if ["main.rs", "lib.rs", "mod.rs"].contains(&name) { dir.to_string() } else { from.trim_end_matches(".rs").to_string() };
                let b = if base.is_empty() { String::new() } else { format!("{}/", base) };
                return first(vec![format!("{}{}.rs", b, m), format!("{}{}/mod.rs", b, m)], paths);
            }
            let c = imp.strip_prefix("crate:")?;
            // crate::a::b: under the folder of the crate's root (the src/ the file is in)
            let root = match from.find("src/") {
                Some(i) => &from[..i + 4],
                None => "",
            };
            let segs: Vec<&str> = c.split("::").filter(|s| !s.is_empty() && !s.starts_with('{') && *s != "*").collect();
            // the longest path that is a file: crate::a::b::C may be a/b.rs or a.rs
            for n in (1..=segs.len()).rev() {
                let p = segs[..n].join("/");
                if let Some(f) = first(vec![format!("{}{}.rs", root, p), format!("{}{}/mod.rs", root, p)], paths) {
                    return Some(f);
                }
            }
            None
        }
        "python" => {
            let lead = imp.chars().take_while(|c| *c == '.').count();
            let rest = imp[lead..].replace('.', "/");
            let base = if lead == 0 {
                String::new()
            } else {
                let mut d = dir.to_string();
                for _ in 1..lead {
                    d = dir_of(&d).to_string();
                }
                d
            };
            let p = match (base.is_empty(), rest.is_empty()) {
                (_, true) => base.clone(),
                (true, false) => rest.clone(),
                (false, false) => format!("{}/{}", base, rest),
            };
            let mut c = vec![format!("{}.py", p), format!("{}/__init__.py", p)];
            if lead == 0 && !dir.is_empty() {
                c.push(format!("{}/{}.py", dir, rest));
            }
            first(c, paths)
        }
        "javascript" | "typescript" => {
            if !imp.starts_with('.') && !imp.starts_with('/') {
                return None; // a package
            }
            let p = join(if imp.starts_with('/') { "" } else { dir }, imp)?;
            let mut c = vec![p.clone()];
            for ext in [".js", ".ts", ".jsx", ".tsx", ".mjs", ".cjs", "/index.js", "/index.ts"] {
                c.push(format!("{}{}", p, ext));
            }
            first(c, paths)
        }
        "c" | "cpp" => {
            let p = join(dir, imp)?;
            first(vec![p], paths).or_else(|| paths.iter().find(|x| x.ends_with(&format!("/{}", imp)) || x.as_str() == imp).cloned())
        }
        "java" | "kotlin" => {
            let p = imp.trim_end_matches(".*").replace('.', "/");
            paths.iter().find(|x| x.ends_with(&format!("{}.java", p)) || x.ends_with(&format!("{}.kt", p))).cloned()
        }
        "html" | "css" | "shell" => {
            let clean = imp.split(['?', '#']).next().unwrap_or(imp);
            let p = join(if clean.starts_with('/') { "" } else { dir }, clean)?;
            first(vec![p], paths)
        }
        _ => None,
    }
}

// every link of the project as (file, file it uses), each once, in the map's order
pub fn links(files: &[super::scan::FileInfo]) -> Vec<(String, String)> {
    let paths: BTreeSet<String> = files.iter().map(|f| f.path.clone()).collect();
    let mut v: Vec<(String, String)> = Vec::new();
    for f in files {
        for imp in f.imports.as_deref().unwrap_or(&[]) {
            if let Some(to) = resolve(&f.path, &f.lang, imp, &paths) {
                if to != f.path && !v.iter().any(|(a, b)| *a == f.path && *b == to) {
                    v.push((f.path.clone(), to));
                }
            }
        }
    }
    v
}
