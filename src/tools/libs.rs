// The functions of other people's libraries, as their own source has them. A model writes a call from memory and is
// often wrong (a real run gave a method two arguments that takes one; nothing said so, and the picture stayed empty):
// "look it up before you use it" stood in its instructions, and in 533 commands it looked up nothing. So hurairah
// looks: after a write, the calls in the new text are found in the source of the libraries the project itself names
// (the script addresses in its files, its installed packages, its headers), and their definitions go back with the
// result of the write. Nothing is guessed: a call with no definition found is left out.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::init::scan::lang_of;

// one definition of a function in a library
#[derive(Debug, Clone, PartialEq)]
pub struct Def {
    pub class: String,        // the class it is in, "" for none
    pub params: String,       // as written
    pub most: Option<usize>,  // the most arguments it takes (None: any number, or not known)
    pub gives: String,        // a one-line body that says what it does with them ("return this.x(...)"), "" otherwise
}

// a call in the text just written
#[derive(Debug, Clone, PartialEq)]
pub struct CallAt {
    pub on: String, // what stands before the dot ("" for a plain call), "new" for a constructor
    pub name: String,
    pub args: Option<usize>, // None: a spread, or the call goes on past the text
    pub text: String,        // the call as written, cut
    pub given: Vec<String>,  // of each argument that is made here with `new`: its class ("" for any other)
}

#[derive(Debug, Clone)]
pub struct Lib {
    pub name: String,
    pub file: PathBuf,
    pub std: bool, // the language's own library: only a call that does not fit is said
    pub defs: HashMap<String, Vec<Def>>,
}

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

// the family a file's language belongs to: its calls and its libraries are read in one way
pub fn family(path: &str) -> &'static str {
    match lang_of(path) {
        "javascript" | "typescript" | "html" => "js",
        "python" => "py",
        "rust" => "rs",
        "c" | "cpp" => "c",
        _ => "",
    }
}

// the text with comments and the insides of strings blanked, so that what they say is no call (a template string often
// holds code of another language)
fn bare(text: &str, fam: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut o = String::with_capacity(text.len());
    let mut i = 0;
    let keep = |o: &mut String, x: char| o.push(if x == '\n' { '\n' } else { ' ' });
    while i < c.len() {
        let two = (c[i], c.get(i + 1).copied().unwrap_or(' '));
        if (fam != "py" && two == ('/', '/')) || (fam == "py" && c[i] == '#') {
            while i < c.len() && c[i] != '\n' {
                o.push(' ');
                i += 1;
            }
        } else if fam != "py" && two == ('/', '*') {
            while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) {
                keep(&mut o, c[i]);
                i += 1;
            }
            for _ in 0..2.min(c.len() - i.min(c.len())) {
                o.push(' ');
                i += 1;
            }
        } else if c[i] == '"' || (c[i] == '\'' && fam != "rs") || (c[i] == '`' && fam == "js") {
            let q = c[i];
            let long = fam == "py" && c.get(i + 1) == Some(&q) && c.get(i + 2) == Some(&q);
            let n = if long { 3 } else { 1 };
            for _ in 0..n {
                o.push('"');
                i += 1;
            }
            while i < c.len() && !(c[i] == q && (!long || (c.get(i + 1) == Some(&q) && c.get(i + 2) == Some(&q)))) {
                // a string of one line that was never closed (an apostrophe in a page's text)
                if c[i] == '\n' && !long && q != '`' {
                    break;
                }
                if c[i] == '\\' && i + 1 < c.len() {
                    o.push(' ');
                    i += 1;
                }
                keep(&mut o, c[i]);
                i += 1;
            }
            for _ in 0..n {
                if i < c.len() && c[i] == q {
                    o.push('"');
                    i += 1;
                }
            }
        } else {
            o.push(c[i]);
            i += 1;
        }
    }
    o
}

// from an opening bracket: the text up to its closing one, and the pieces between its top-level commas
fn inside(c: &[char], open: usize) -> Option<(usize, Vec<String>)> {
    let (mut depth, mut parts, mut cur) = (0i32, Vec::new(), String::new());
    for (i, &x) in c.iter().enumerate().skip(open) {
        match x {
            '(' | '[' | '{' => {
                depth += 1;
                if depth > 1 {
                    cur.push(x);
                }
            }
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    if !cur.trim().is_empty() {
                        parts.push(cur.trim().to_string());
                    }
                    return Some((i, parts));
                }
                cur.push(x);
            }
            ',' if depth == 1 => parts.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(x),
        }
    }
    None
}

const WORDS: &[&str] = &[
    "if", "for", "while", "switch", "catch", "return", "function", "typeof", "await", "with", "super", "constructor", "import", "export", "require", "elif", "not", "and", "or", "in", "print", "len", "range", "str", "int", "float",
    "match", "fn", "sizeof", "defined", "assert", "do", "else",
];

// the language's and the browser's own objects and methods: a library may use the same names for something else
const OWN: &[&str] = &["Math", "Array", "Object", "JSON", "console", "document", "window", "Number", "String", "Date", "Promise", "performance", "navigator", "localStorage", "Reflect", "Symbol", "this", "self"];
const COMMON: &[&str] = &[
    "push", "pop", "map", "forEach", "get", "has", "delete", "slice", "splice", "join", "split", "concat", "filter", "reduce", "sort", "find", "includes", "indexOf", "replace", "then", "catch", "call", "apply", "bind", "keys",
    "values", "entries", "toString", "fill", "test", "match", "trim", "addEventListener", "removeEventListener", "getContext", "append", "items", "format", "strip", "encode", "decode", "unwrap", "expect", "clone", "iter", "into", "len",
    "fillRect", "clearRect", "moveTo", "lineTo", "stroke", "beginPath", "closePath", "arc", "save", "restore", "toFixed",
];

// the calls in a piece of code, each name and receiver once, in order
pub fn calls(text: &str, fam: &str) -> Vec<CallAt> {
    let b = bare(text, fam);
    let c: Vec<char> = b.chars().collect();
    let shown: Vec<char> = text.chars().collect();
    let mut v: Vec<CallAt> = Vec::new();
    for i in 0..c.len() {
        if c[i] != '(' || i == 0 || !ident(c[i - 1]) {
            continue;
        }
        let mut s = i;
        while s > 0 && ident(c[s - 1]) {
            s -= 1;
        }
        let name: String = c[s..i].iter().collect();
        if name.chars().count() < 2 || name.starts_with(|x: char| x.is_ascii_digit()) || WORDS.contains(&name.as_str()) || COMMON.contains(&name.as_str()) {
            continue;
        }
        let before: String = c[c[..s].iter().rposition(|&x| x == '\n').map(|p| p + 1).unwrap_or(0)..s].iter().collect();
        let word = before.trim_end().rsplit(|x: char| !ident(x)).next().unwrap_or("").to_string();
        let dotted = before.ends_with('.') || before.ends_with("->") || before.ends_with("::");
        let on = if dotted {
            let t = before.trim_end_matches(['.', '>', '-', ':']);
            let r: String = t.chars().rev().take_while(|&x| ident(x)).collect::<Vec<_>>().into_iter().rev().collect();
            // THREE.Vector3( after new: a constructor
            if t[..t.len() - r.len()].trim_end().ends_with("new") { "new".to_string() } else if r.is_empty() { ")".into() } else { r }
        } else if word == "new" && before.ends_with(' ') {
            "new".into()
        } else {
            String::new()
        };
        if !dotted && matches!(word.as_str(), "function" | "def" | "fn" | "class" | "static" | "async" | "get" | "set") {
            continue;
        }
        if OWN.contains(&on.as_str()) {
            continue;
        }
        let got = inside(&c, i);
        // `name(a, b) {` at the start of a line defines a method
        if let Some((end, _)) = &got {
            let after: String = c[end + 1..].iter().take(3).collect();
            if on.is_empty() && fam != "py" && after.trim_start().starts_with('{') {
                continue;
            }
        }
        let end = got.as_ref().map(|g| g.0 + 1).unwrap_or(c.len());
        let from = if on.is_empty() { s } else { c[..s].iter().rposition(|x| !(ident(*x) || matches!(x, '.' | ':' | '>' | '-'))).map(|p| p + 1).unwrap_or(0) };
        let said: String = shown[from.min(shown.len())..end.min(shown.len())].iter().collect();
        let given: Vec<String> = got.as_ref().map(|g| g.1.iter().map(|a| class_of(a, &b)).collect()).unwrap_or_default();
        let args = got.map(|g| g.1).filter(|a| !a.iter().any(|x| x.starts_with("...") || x.starts_with('*'))).map(|a| a.len());
        if v.iter().any(|x| x.name == name && x.args == args && x.given == given) {
            continue;
        }
        v.push(CallAt { on, name, args, text: cut(&said, 90), given });
    }
    v
}

// The class of an argument: `new LIB.Name(...)`, or a name that the text gives one (`x = new Name(`)
fn class_of(arg: &str, text: &str) -> String {
    let made = |t: &str| -> Option<String> {
        let t = t.trim_start().strip_prefix("new ")?.trim_start();
        let n: String = t.chars().take_while(|&c| ident(c) || c == '.').collect();
        t[n.len()..].starts_with('(').then(|| n.rsplit('.').next().unwrap_or("").to_string())
    };
    let a = arg.trim();
    if let Some(n) = made(a) {
        return n;
    }
    if a.is_empty() || !a.chars().all(ident) {
        return String::new();
    }
    // every place that gives it a value gives the same class, or it is not known
    let mut v: Vec<String> = Vec::new();
    for (i, _) in text.match_indices(a) {
        let after = text[i + a.len()..].trim_start();
        if text[..i].chars().next_back().map(|c| ident(c) || c == '.').unwrap_or(false) || !after.starts_with('=') || after.starts_with("==") || after.starts_with("=>") {
            continue;
        }
        v.push(made(&after[1..]).unwrap_or_default());
    }
    v.sort();
    v.dedup();
    if v.len() == 1 { v.remove(0) } else { String::new() }
}

// the names of a definition's parameters, in order ("a = new B( 1, 2 ), c" gives a, c)
fn names_of(params: &str) -> Vec<String> {
    let (mut v, mut deep, mut now) = (Vec::new(), 0i32, String::new());
    for c in params.chars() {
        match c {
            '(' | '[' | '{' => deep += 1,
            ')' | ']' | '}' => deep -= 1,
            ',' if deep == 0 => {
                v.push(std::mem::take(&mut now));
                continue;
            }
            _ => {}
        }
        now.push(c);
    }
    v.push(now);
    v.iter().map(|p| p.trim().chars().take_while(|&c| ident(c)).collect::<String>().to_lowercase()).collect()
}

// An argument whose class says that it is another parameter's: `new Mesh(material, geometry)`. Its place, the class, and
// the place and name of the parameter it belongs to (from 1).
fn misplaced(given: &[String], params: &str) -> Option<(usize, String, usize, String)> {
    let names = names_of(params);
    given.iter().enumerate().find_map(|(i, g)| {
        let low = g.to_lowercase();
        if g.is_empty() || names.get(i).map(|n| n.is_empty() || low.ends_with(n.as_str())).unwrap_or(true) {
            return None;
        }
        let j = names.iter().enumerate().position(|(j, n)| j != i && n.len() > 3 && low.ends_with(n.as_str()))?;
        Some((i + 1, g.clone(), j + 1, names[j].clone()))
    })
}

fn cut(s: &str, n: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n { one } else { format!("{}...", one.chars().take(n).collect::<String>()) }
}

// the definitions a library's source file holds
pub fn defs(text: &str, fam: &str) -> HashMap<String, Vec<Def>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut m: HashMap<String, Vec<Def>> = HashMap::new();
    let mut class = (String::new(), 0usize);
    for (k, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        // a line of a minified file, a comment
        if line.len() > 400 || t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") || t.starts_with('#') && fam == "py" || t.is_empty() {
            continue;
        }
        let deep = line.len() - t.len();
        if !class.0.is_empty() && deep <= class.1 && !matches!(t.chars().next(), Some('}' | ')' | '{')) {
            class.0.clear();
        }
        let head = ["export ", "default ", "declare ", "abstract ", "pub "].iter().fold(t, |a, p| a.strip_prefix(p).unwrap_or(a));
        let start = match fam {
            "rs" => head.strip_prefix("impl").filter(|r| r.starts_with([' ', '<'])).map(past_generics).or_else(|| head.strip_prefix("trait ")),
            _ => head.strip_prefix("class ").or_else(|| head.strip_prefix("interface ")),
        };
        if let Some(r) = start {
            let r = if fam == "rs" { r.rsplit(" for ").next().unwrap_or(r) } else { r };
            class = (r.trim_start_matches(|x: char| !ident(x)).chars().take_while(|&x| ident(x)).collect(), deep);
            continue;
        }
        let Some((name, at)) = defines(t, fam, !class.0.is_empty()) else { continue };
        // the arguments, over a few lines when they are written so
        let joined = lines[k..(k + 12).min(lines.len())].join("\n");
        let c: Vec<char> = joined.chars().collect();
        let open = deep_chars(line, deep) + at;
        let Some((end, mut params)) = inside(&c, open) else { continue };
        let after: String = c[end + 1..].iter().collect();
        let tail = after.trim_start();
        let is_def = match fam {
            // a call that stands on a line of its own is none: `name( a );`
            "js" => tail.starts_with('{') || tail.starts_with("=>") || tail.starts_with(':'),
            "py" => true,
            "rs" => true,
            _ => tail.starts_with(';') || tail.starts_with('{') || tail.starts_with("__") || tail.starts_with("const"),
        };
        if !is_def {
            continue;
        }
        if fam == "py" && matches!(params.first().map(|p| p.split([':', '=']).next().unwrap_or("").trim()), Some("self" | "cls")) || fam == "rs" && params.first().map(|p| p.ends_with("self")).unwrap_or(false) {
            params.remove(0);
        }
        if fam == "py" {
            params.retain(|p| p != "/" && p != "*");
        }
        if fam == "c" && params.len() == 1 && params[0] == "void" {
            params.clear();
        }
        let body: Vec<&str> = after.lines().skip(1).map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
        let any = params.iter().any(|p| p.starts_with("...") || p.starts_with('*') && fam == "py") || fam == "js" && body.iter().any(|l| l.contains("arguments"));
        let gives = body.first().filter(|l| l.starts_with("return ") && l.len() <= 90 && fam != "c").map(|l| l.trim_end_matches(';').to_string()).unwrap_or_default();
        let ctor = matches!(name.as_str(), "constructor" | "__init__" | "new") && !class.0.is_empty();
        if ctor && name == "new" && fam == "js" {
            continue;
        }
        let (name, cl) = if ctor && fam != "rs" { (class.0.clone(), "new".to_string()) } else { (name, class.0.clone()) };
        let d = Def { class: cl, params: cut(&params.join(", "), 160), most: if any { None } else { Some(params.len()) }, gives };
        let e = m.entry(name).or_default();
        if !e.contains(&d) && e.len() < 40 {
            e.push(d);
        }
    }
    m
}

// `<T: A<B>> Tree<T>` -> ` Tree<T>`
fn past_generics(r: &str) -> &str {
    if !r.starts_with('<') {
        return r;
    }
    let mut depth = 0;
    for (i, c) in r.char_indices() {
        match c {
            '<' => depth += 1,
            '>' if !r[..i].ends_with('-') => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &r[i + 1..];
        }
    }
    r
}

fn deep_chars(line: &str, bytes: usize) -> usize {
    line[..bytes].chars().count()
}

// does this line (no indent) start a definition: its name, and where its opening bracket is (in characters)
fn defines(t: &str, fam: &str, in_class: bool) -> Option<(String, usize)> {
    let open = t.find('(')?;
    let head = t[..open].trim_end();
    let last: String = head.chars().rev().take_while(|&x| ident(x)).collect::<Vec<_>>().into_iter().rev().collect();
    let at = t[..open].chars().count();
    match fam {
        "py" => t.strip_prefix("def ").or_else(|| t.strip_prefix("async def ")).map(|_| (last, at)),
        "rs" => {
            let f = head.find("fn ").filter(|&i| i == 0 || head[..i].ends_with(' '))?;
            Some((head[f + 3..].chars().take_while(|&x| ident(x)).collect(), at)).filter(|_| t.starts_with("pub ") || t.starts_with("fn "))
        }
        "c" => {
            // a type, then the name: `int name(`, `T *name(`
            let ty = head[..head.len() - last.len()].trim_end_matches(['*', ' ']);
            (!last.is_empty() && !ty.is_empty() && !ty.contains(['=', '(', '"', '.', '#']) && !matches!(ty.split_whitespace().next(), Some("return" | "else" | "typedef"))).then_some((last, at))
        }
        _ => {
            if last.is_empty() || WORDS.contains(&last.as_str()) && last != "constructor" && last != "function" {
                return None;
            }
            let lead = head[..head.len() - last.len()].trim_end();
            // name = function(, name: function(, X.prototype.name = function(, const name = (a) =>
            if last == "function" || last == "async" {
                return lead.trim_end_matches(['=', ':', ' ']).rsplit(|x: char| !ident(x)).next().filter(|n| !n.is_empty() && lead.ends_with(['=', ':'])).map(|n| (n.to_string(), at));
            }
            if lead.ends_with("function") || lead.ends_with("function*") {
                return Some((last, at));
            }
            let mods = lead.split_whitespace().all(|w| matches!(w, "async" | "static" | "public" | "readonly" | "*"));
            (mods && (in_class || lead.is_empty())).then_some((last, at))
        }
    }
}

// a file written for machines: long lines, no names to read
fn minified(text: &str) -> bool {
    text.len() > 2000 && text.len() / text.lines().count().max(1) > 300
}

// ---- where a project's libraries are ----

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Place {
    Url(String),
    File(PathBuf),
    Python(String), // a module, found by python itself
}

// the libraries the project's own files name, for one family: (name, where)
pub fn named(root: &Path, files: &[String], fam: &str) -> Vec<(String, Place)> {
    let mut v: Vec<(String, Place)> = Vec::new();
    let mut add = |n: String, p: Place| {
        if v.len() < 12 && !v.iter().any(|x| x.1 == p) {
            v.push((n, p));
        }
    };
    let read = |f: &String| std::fs::read_to_string(root.join(f)).ok().filter(|t| t.len() < 300_000);
    let own: HashSet<String> = files.iter().filter_map(|f| Path::new(f).file_stem().map(|s| s.to_string_lossy().to_string())).collect();
    for f in files.iter().filter(|f| family(f) == fam) {
        let Some(text) = read(f) else { continue };
        match fam {
            "js" => {
                for u in text.split(['"', '\'', '`', ' ', '\n', '(', ')', '<', '>']).filter(|w| w.starts_with("https://") || w.starts_with("http://")) {
                    let path = u.split(['?', '#']).next().unwrap_or(u);
                    if path.ends_with(".js") || path.ends_with(".mjs") {
                        add(path.rsplit('/').next().unwrap_or(path).to_string(), Place::Url(u.to_string()));
                    }
                }
                for line in text.lines().filter(|l| l.contains("import") || l.contains("require(")) {
                    for q in ['"', '\''] {
                        for w in line.split(q).skip(1).step_by(2).filter(|w| !w.is_empty() && !w.starts_with(['.', '/']) && !w.contains([':', ' '])) {
                            let pkg: String = w.split('/').take(if w.starts_with('@') { 2 } else { 1 }).collect::<Vec<_>>().join("/");
                            if let Some(p) = node_file(&root.join("node_modules").join(&pkg)) {
                                add(pkg, Place::File(p));
                            }
                        }
                    }
                }
            }
            "py" => {
                for line in text.lines().map(str::trim) {
                    let m = line.strip_prefix("import ").or_else(|| line.strip_prefix("from "));
                    for n in m.unwrap_or("").split(" import ").next().unwrap_or("").split(',') {
                        let n: String = n.trim().chars().take_while(|&c| ident(c) || c == '.').collect();
                        if !n.is_empty() && !n.starts_with('.') && !own.contains(n.split('.').next().unwrap_or("")) {
                            add(n.clone(), Place::Python(n));
                        }
                    }
                }
            }
            "c" => {
                for l in text.lines().filter_map(|l| l.trim().strip_prefix("#include")) {
                    let h: String = l.trim().trim_start_matches('<').chars().take_while(|&c| c != '>').collect();
                    if l.trim().starts_with('<') {
                        for d in ["/usr/include", "/usr/local/include", "/usr/include/x86_64-linux-gnu", "/usr/include/aarch64-linux-gnu"] {
                            let p = Path::new(d).join(&h);
                            if p.is_file() {
                                add(h.clone(), Place::File(p));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if fam == "rs" {
        let deps = std::fs::read_to_string(root.join("Cargo.lock")).unwrap_or_default();
        let toml = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
        let reg = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo"))).unwrap_or_default().join("registry/src");
        let dirs: Vec<PathBuf> = std::fs::read_dir(&reg).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        for p in deps.split("[[package]]") {
            let val = |k: &str| p.lines().find_map(|l| l.strip_prefix(k)).map(|x| x.trim_matches(['"', ' ', '=']).to_string()).unwrap_or_default();
            let (n, ver) = (val("name"), val("version"));
            if n.is_empty() || !toml.lines().any(|l| l.trim_start().starts_with(&n) && l.contains('=')) {
                continue;
            }
            if let Some(d) = dirs.iter().map(|d| d.join(format!("{}-{}", n, ver)).join("src")).find(|d| d.is_dir()) {
                add(n, Place::File(d));
            }
        }
    }
    v
}

// a package's own word on where its types or its source are
fn node_file(dir: &Path) -> Option<PathBuf> {
    let v = crate::json::parse(&std::fs::read_to_string(dir.join("package.json")).ok()?).ok()?;
    ["types", "typings", "module", "main"].iter().filter_map(|k| v.get(k).and_then(|x| x.as_str())).map(|p| dir.join(p)).chain([dir.join("index.d.ts"), dir.join("index.js")]).find(|p| p.is_file())
}

// Read a library: fetched once and kept in `cache` when it is an address. None when it is not there, or is written
// for machines and has no other form.
pub fn load(name: &str, place: &Place, cache: &Path, cancel: &AtomicBool) -> Option<Lib> {
    let (file, fam) = match place {
        Place::Url(u) => (fetched(u, cache, cancel)?, "js"),
        Place::File(p) if p.is_dir() => (p.clone(), "rs"),
        Place::File(p) => (p.clone(), family(&p.to_string_lossy())),
        Place::Python(m) => {
            let mut c = std::process::Command::new("python3");
            c.arg("-c").arg("import importlib.util,sys\ns=importlib.util.find_spec(sys.argv[1])\nprint(s.origin or '')").arg(m).stdin(std::process::Stdio::null());
            let o = crate::research::proc::run(c, Duration::from_secs(5), 4096, cancel).ok()?;
            let p = PathBuf::from(String::from_utf8_lossy(&o).trim());
            if !p.is_file() || p.extension().map(|e| e != "py").unwrap_or(true) {
                return None;
            }
            // a package: all of it
            (if p.ends_with("__init__.py") { p.parent()?.to_path_buf() } else { p }, "py")
        }
    };
    let mut all: HashMap<String, Vec<Def>> = HashMap::new();
    let (mut size, mut todo, mut n) = (0usize, vec![file.clone()], 0);
    while let Some(p) = todo.pop() {
        if p.is_dir() {
            let mut in_it: Vec<PathBuf> = std::fs::read_dir(&p).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
            in_it.retain(|x| x.is_dir() && !x.ends_with("tests") && !x.ends_with("__pycache__") || x.extension().map(|e| e == "py" || e == "pyi" || e == "rs").unwrap_or(false));
            in_it.sort();
            todo.extend(in_it.into_iter().rev());
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        size += text.len();
        n += 1;
        if minified(&text) {
            continue;
        }
        for (k, v) in defs(&text, fam) {
            let e = all.entry(k).or_default();
            e.extend(v.into_iter().take(40usize.saturating_sub(e.len())));
        }
        if size > 12_000_000 || n > 600 {
            break;
        }
    }
    let std = matches!(place, Place::Python(_)) && !file.to_string_lossy().contains("-packages");
    (!all.is_empty()).then(|| Lib { name: name.to_string(), file, std, defs: all })
}

// the readable form of an address's file (`x.js` for `x.min.js`, where the server has one), from the cache or the web
fn fetched(url: &str, cache: &Path, cancel: &AtomicBool) -> Option<PathBuf> {
    let plain = url.replace(".min.", ".");
    for u in [plain.as_str(), url] {
        let name = u.split(['?', '#']).next().unwrap_or(u).rsplit('/').next().unwrap_or("lib.js");
        let p = cache.join(format!("{:016x}-{}", crate::research::clean::fnv(u.as_bytes()), name));
        if !p.is_file() {
            std::fs::create_dir_all(cache).ok()?;
            let part = p.with_extension("part");
            let got = crate::research::fetch::Fetcher::with_gap(Duration::ZERO).get(u, &part, 8_000_000, 20, &[], cancel);
            if got.is_err() || std::fs::rename(&part, &p).is_err() {
                let _ = std::fs::remove_file(&part);
                continue;
            }
        }
        if std::fs::read_to_string(&p).map(|t| !minified(&t)).unwrap_or(false) {
            return Some(p);
        }
    }
    None
}

// ---- what goes back to the model ----

pub const MOST: usize = 6;
pub const WRONG: &str = "Called wrongly, by the library's own definition; fix it now, before anything else";

// what a look-up found: the text for the model, the functions in it, and how many of the calls do not fit
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub text: String,
    pub names: usize,
    pub wrong: usize,
    pub sure: Vec<String>, // of those, a line for each that is wrong whatever object it is on (a constructor, arguments in each other's places)
}

// The libraries read so far (None: not there, or not readable), and what the turn was told already. A worker sees
// nothing of another one's chat, so `told` starts again with each step; the libraries stay for the session.
#[derive(Default)]
pub struct Shelf {
    libs: HashMap<Place, Option<Lib>>,
    pub told: HashSet<String>,
}

impl Shelf {
    // the libraries the files name, each read once (None: stopped)
    pub fn open(&mut self, root: &Path, files: &[String], fam: &str, cache: &Path, web: bool, cancel: &AtomicBool) -> Option<Vec<(String, Place)>> {
        let list = named(root, files, fam);
        for (name, place) in &list {
            if !self.libs.contains_key(place) && (web || !matches!(place, Place::Url(_))) {
                let got = load(name, place, cache, cancel);
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return None;
                }
                self.libs.insert(place.clone(), got);
            }
        }
        Some(list)
    }

    // Where the sources read so far are, for a step before it writes: a model downloads a library's minified file again
    // and again to find a name in it (a real run's first step: 22 of its 30 commands), with the readable one here.
    pub fn sources(&self) -> String {
        let mut v: Vec<String> = self.libs.values().flatten().filter(|l| !l.std).map(|l| format!("{}: {}", l.name, l.file.display())).collect();
        v.sort();
        v.truncate(8);
        if v.is_empty() { String::new() } else { format!("\nReadable source of the libraries this project uses, here on the disk (grep it for a function's definition before you use it; do not download the library or search its minified file): {}.", v.join("; ")) }
    }

    // The calls in these files of one family, as they are now, that are surely wrong by the libraries read so far
    pub fn wrong(&self, root: &Path, files: &[String], fam: &str, of: &[String]) -> Vec<String> {
        let list = named(root, files, fam);
        let libs: Vec<&Lib> = list.iter().filter_map(|(_, p)| self.libs.get(p).and_then(|l| l.as_ref())).collect();
        if libs.is_empty() {
            return vec![];
        }
        let own = own_names(root, files, fam);
        let mut v = Vec::new();
        for path in of.iter().filter(|p| family(p) == fam) {
            let Some(text) = std::fs::read_to_string(root.join(path)).ok().filter(|t| t.len() < 300_000 && !minified(t)) else { continue };
            let sure = note(&text, fam, &libs, &mut HashSet::new(), &|n| own.contains(n)).map(|f| f.sure).unwrap_or_default();
            v.extend(sure.into_iter().map(|l| format!("{} (in {})", l, path)));
        }
        v
    }

    // The same for files that were there before the request: the libraries are read first. (Only a constructor's call is
    // sure, and only this family has `new`.)
    pub fn check(&mut self, root: &Path, files: &[String], of: &[String], cache: &Path, web: bool, cancel: &AtomicBool) -> Vec<String> {
        if !of.iter().any(|p| family(p) == "js") {
            return vec![];
        }
        self.open(root, files, "js", cache, web, cancel);
        let mut v = self.wrong(root, files, "js", of);
        v.truncate(MOST);
        v
    }

    // The text just written into `path`, looked up. `files`: the project's files (from its root); `web`: may an address
    // be fetched?
    pub fn look(&mut self, root: &Path, files: &[String], path: &str, text: &str, cache: &Path, web: bool, cancel: &AtomicBool) -> Option<Found> {
        let fam = family(path);
        if fam.is_empty() || calls(text, fam).is_empty() {
            return None;
        }
        let list = self.open(root, files, fam, cache, web, cancel)?;
        let mut libs = Vec::new();
        let mut closed = Vec::new();
        for (name, place) in list {
            match self.libs.get(&place) {
                Some(Some(l)) => libs.push(l),
                Some(None) if !matches!(place, Place::Python(_)) && self.told.insert(format!("no source: {}", name)) => closed.push(name),
                _ => {}
            }
        }
        if libs.is_empty() && closed.is_empty() {
            return None;
        }
        // the names the project defines itself are not a library's
        let own = own_names(root, files, fam);
        let found = note(text, fam, &libs, &mut self.told, &|n| own.contains(n));
        if closed.is_empty() {
            return found;
        }
        let more = format!("The source of {} could not be read here: search its documentation for each of its functions you use, before you go on.", closed.join(", "));
        Some(match found {
            Some(f) => Found { text: format!("{}\n{}", f.text, more), ..f },
            None => Found { text: more, names: 0, wrong: 0, sure: vec![] },
        })
    }
}

fn own_names(root: &Path, files: &[String], fam: &str) -> HashSet<String> {
    let mut own: HashSet<String> = HashSet::new();
    for f in files.iter().filter(|f| family(f) == fam).take(300) {
        if let Some(t) = std::fs::read_to_string(root.join(f)).ok().filter(|t| t.len() < 300_000 && !minified(t)) {
            own.extend(defs(&t, fam).into_keys());
        }
    }
    own
}

// The definitions of the calls in `text`, from the libraries read: first those called with more arguments than any
// definition takes. `told`: the names said in this request already; `own`: names the project defines itself.
pub fn note(text: &str, fam: &str, libs: &[&Lib], told: &mut HashSet<String>, own: &dyn Fn(&str) -> bool) -> Option<Found> {
    let (mut wrong, mut plain, mut sure): (Vec<String>, Vec<String>, Vec<String>) = (Vec::new(), Vec::new(), Vec::new());
    let mut from: Vec<&Lib> = Vec::new();
    for c in calls(text, fam) {
        // a plain call in this family is the page's own or the language's; a library's is on something or new
        if c.on.is_empty() && fam == "js" || own(&c.name) {
            continue;
        }
        let Some((lib, ds)) = libs.iter().copied().find_map(|l| l.defs.get(&c.name).map(|d| (l, d))) else { continue };
        let ds: Vec<&Def> = ds.iter().filter(|d| (d.class == "new") == (c.on == "new") || fam != "js").collect();
        if ds.is_empty() {
            continue;
        }
        let sig = |d: &Def| format!("{}{}({}){}", if d.class.is_empty() { String::new() } else if d.class == "new" { "new ".into() } else { format!("{}.", d.class) }, c.name, d.params, if d.gives.is_empty() { String::new() } else { format!(" {{ {} }}", d.gives) });
        let most = if ds.iter().all(|d| d.most.is_some()) { ds.iter().filter_map(|d| d.most).max() } else { None };
        let over = matches!((c.args, most), (Some(a), Some(m)) if a > m);
        // an argument in the place of another one, by every definition there is
        let swapped = ds.iter().map(|d| misplaced(&c.given, &d.params)).collect::<Option<Vec<_>>>().and_then(|v| v.into_iter().next());
        let bad = over || swapped.is_some();
        if !bad && (lib.std || told.contains(&c.name) || ds.len() > 3) {
            continue;
        }
        if bad && !told.insert(format!("{}!", c.text)) {
            continue;
        }
        told.insert(c.name.clone());
        if !from.iter().any(|l| l.file == lib.file) {
            from.push(lib);
        }
        let mut shown: Vec<String> = ds.iter().map(|d| sig(d)).collect();
        shown.truncate(3);
        if over {
            // what the same classes have under a longer name is often what was meant
            let near: Vec<String> = lib.defs.iter().filter(|(n, _)| *n != &c.name && n.starts_with(c.name.as_str()) && n.len() > c.name.len()).flat_map(|(n, v)| v.iter().filter(|d| ds.iter().any(|x| x.class == d.class) && d.most == c.args).map(move |d| format!("{}.{}({})", d.class, n, d.params))).collect();
            let near: Vec<String> = { let mut n = near; n.sort(); n.dedup(); n.truncate(3); n };
            let line = format!("- `{}` gives {} arguments, and it takes {} there: {}{}", c.text, c.args.unwrap_or(0), most.unwrap_or(0), shown.join("; "), if near.is_empty() { String::new() } else { format!(". There is also {}", near.join("; ")) });
            if c.on == "new" { &mut sure } else { &mut wrong }.push(line);
        } else if let Some((i, class, j, name)) = swapped {
            sure.push(format!("- `{}` has its arguments in the wrong places: argument {} is a {}, which belongs at place {} (`{}`): {}", c.text, i, class, j, name, shown.join("; ")));
        } else {
            plain.push(format!("- {}", shown.join("; ")));
        }
    }
    sure.truncate(MOST);
    wrong.truncate(MOST.saturating_sub(sure.len()));
    plain.truncate(MOST.saturating_sub(sure.len() + wrong.len()));
    if sure.is_empty() && wrong.is_empty() && plain.is_empty() {
        return None;
    }
    let names: Vec<String> = from.iter().map(|l| format!("{} ({})", l.name, l.file.display())).collect();
    let mut s = format!("hurairah looked up what you just called in the library's own source, {}:", names.join(", "));
    if !sure.is_empty() {
        s.push_str(&format!("\n{}:\n{}", WRONG, sure.join("\n")));
    }
    if !wrong.is_empty() {
        s.push_str(&format!("\nCalled wrongly, unless it is another object's; fix it before you go on:\n{}", wrong.join("\n")));
    }
    if !plain.is_empty() {
        s.push_str(&format!("\nHow these are defined; compare with your calls:\n{}", plain.join("\n")));
    }
    s.push_str("\nFor any other name, grep that source before you use it.");
    Some(Found { text: s, names: sure.len() + wrong.len() + plain.len(), wrong: sure.len() + wrong.len(), sure })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIB: &str = "class Vec {\n\n\tconstructor( x = 0, y = 0 ) {\n\t\tthis.x = x;\n\t}\n\n\tcross( v ) {\n\n\t\treturn this.crossOf( this, v );\n\n\t}\n\n\tcrossOf( a, b ) {\n\t\tconst ax = a.x;\n\t\treturn this;\n\t}\n\n\tmany() {\n\t\tif ( arguments.length > 1 ) {}\n\t}\n\n}\n\nfunction lerp( a, b, t ) {\n\treturn a + t;\n}\nlerp( 1, 2, 3 );\nconst go = function ( x ) {\n};\nVec.prototype.late = function (\n\ta,\n\tb\n) {\n};\n";

    fn lib(t: &str, fam: &str) -> Lib {
        Lib { name: "lib.js".into(), file: "/l/lib.js".into(), std: false, defs: defs(t, fam) }
    }

    #[test]
    fn definitions_are_read_with_their_class_and_what_they_take() {
        let d = defs(LIB, "js");
        assert_eq!(d["cross"], vec![Def { class: "Vec".into(), params: "v".into(), most: Some(1), gives: "return this.crossOf( this, v )".into() }]);
        assert_eq!((d["Vec"][0].class.as_str(), d["Vec"][0].most, d["many"][0].most), ("new", Some(2), None));
        assert_eq!((d["lerp"].len(), d["lerp"][0].most, d["go"][0].most, d["late"][0].most), (1, Some(3), Some(1), Some(2)));
        let p = defs("class A:\n    def __init__(self, n, *, name=None):\n        pass\n    def run(self, *a):\n        return 1\ndef top(x: int, y=2) -> int:\n    return x\n", "py");
        assert_eq!((p["A"][0].most, p["run"][0].most, p["top"][0].params.as_str(), p["run"][0].class.as_str()), (Some(2), None, "x: int, y=2", "A"));
        let r = defs("impl<T> Tree<T> {\n    pub fn put(&mut self, k: T, v: u8) -> bool {\n    }\n}\n", "rs");
        assert_eq!((r["put"][0].class.as_str(), r["put"][0].most), ("Tree", Some(2)));
        let c = defs("extern int open_it(const char *p, int flags);\nextern T *make(void);\n  return open_it(a, b);\n", "c");
        assert_eq!((c["open_it"].len(), c["open_it"][0].most, c["make"][0].most), (1, Some(2), Some(0)));
    }

    #[test]
    fn calls_leave_out_strings_comments_definitions_and_the_languages_own() {
        let t = "// a.gone(1)\nright.cross(fwd, up).normal();\nconst s = `cross(a,b) x.glsl(1)`;\nfunction mine(a) {}\nMath.max(1, 2); list.push(3);\nnew LIB.Vec(1, 2);\nrender(q) {\n}\nx.put(...all);";
        let v: Vec<(String, String, Option<usize>)> = calls(t, "js").into_iter().map(|c| (c.on, c.name, c.args)).collect();
        assert_eq!(v, vec![("right".into(), "cross".into(), Some(2)), (")".into(), "normal".into(), Some(0)), ("new".into(), "Vec".into(), Some(2)), ("x".into(), "put".into(), None)]);
    }

    #[test]
    fn a_call_with_too_many_arguments_is_said_with_what_was_meant() {
        let l = lib(LIB, "js");
        let l = [&l];
        let mut told = HashSet::new();
        let f = note("right.cross(fwd, up).normalize();\nv.lerp(a, b, 0.5);", "js", &l, &mut told, &|_| false).unwrap();
        // (a method: another object of the page's own can have one of the same name, so it is not sure)
        assert_eq!((f.names, f.wrong, f.sure.len()), (2, 1, 0));
        let n = f.text;
        assert!(n.contains("- `right.cross(fwd, up)` gives 2 arguments, and it takes 1 there: Vec.cross(v) { return this.crossOf( this, v ) }. There is also Vec.crossOf(a, b)"), "{}", n);
        assert!(n.contains("- lerp(a, b, t)") && n.contains("/l/lib.js"), "{}", n);
        // said once; the project's own functions and names no library has are left alone
        assert_eq!(note("right.cross(fwd, up); v.lerp(1, 2, 3)", "js", &l, &mut told, &|_| false), None);
        assert_eq!(note("a.cross(b, c); z.nowhere(1)", "js", &l, &mut HashSet::new(), &|n| n == "cross"), None);
    }

    #[test]
    fn arguments_in_each_others_places_are_called_wrong() {
        let l = lib("class Mesh {\n\tconstructor( geometry = new Geometry( 1, 2 ), material = new Material() ) {\n\t}\n}\nclass BoxGeometry {\n\tconstructor( width = 1, height = 1 ) {\n\t}\n}\n", "js");
        let l = [&l];
        let get = |t: &str| note(t, "js", &l, &mut HashSet::new(), &|_| false).map(|f| f.sure).unwrap_or_default();
        // a real program's own words: it drew nothing, with this definition shown to the model just after it wrote them
        let v = get("const body = new L.Mesh(\n  snap(new L.LambertMaterial({ color: 1 })),\n  new L.BoxGeometry(2.0, 0.8));");
        assert_eq!(v.len(), 1, "{:?}", v);
        assert!(v[0].contains("argument 2 is a BoxGeometry, which belongs at place 1 (`geometry`): new Mesh(geometry = new Geometry( 1, 2 ), material = new Material())"), "{}", v[0]);
        assert_eq!(get("const m = new L.LambertMaterial();\nconst g = new L.BoxGeometry(1, 1);\nconst a = new L.Mesh(m, g);").len(), 1);
        for t in ["new L.Mesh(new L.BoxGeometry(1, 1), new L.LambertMaterial())", "new L.Mesh(g, m)", "new L.Mesh(shape, new L.LambertMaterial())", "let m = new L.LambertMaterial();\nm = other();\nnew L.Mesh(m, g)", "new L.Mesh(new L.Shape(), new L.Paint())"] {
            assert!(get(t).is_empty(), "{}: {:?}", t, get(t));
        }
        // the right one first does not hide the wrong one
        assert_eq!(get("new L.Mesh(new L.BoxGeometry(1, 1), new L.LambertMaterial());\nnew L.Mesh(new L.LambertMaterial(), new L.BoxGeometry(1, 1));").len(), 1);
    }

    #[test]
    fn the_files_that_are_there_are_checked() {
        let d = std::env::temp_dir().join(format!("hurairah-libs-there-{}", std::process::id()));
        std::fs::create_dir_all(d.join("node_modules/lib")).unwrap();
        std::fs::write(d.join("node_modules/lib/package.json"), "{}").unwrap();
        std::fs::write(d.join("node_modules/lib/index.js"), "export class Mesh {\n\tconstructor( geometry = 1, material = 2 ) {\n\t}\n}\n").unwrap();
        std::fs::write(d.join("a.js"), "import { Mesh } from 'lib';\nnew Mesh(new PlainMaterial(), new BoxGeometry());\n").unwrap();
        std::fs::write(d.join("b.js"), "new Mesh(new BoxGeometry(), new PlainMaterial());\n").unwrap();
        let f = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (all, mut s) = (f(&["a.js", "b.js"]), Shelf::default());
        let v = s.check(&d, &all, &all, &d.join("cache"), false, &AtomicBool::new(false));
        assert!(v.len() == 1 && v[0].contains("argument 1 is a PlainMaterial") && v[0].ends_with("(in a.js)"), "{:?}", v);
        assert!(s.check(&d, &all, &f(&["b.js"]), &d.join("cache"), false, &AtomicBool::new(false)).is_empty());
        assert!(Shelf::default().check(&d, &all, &f(&["x.py"]), &d.join("cache"), false, &AtomicBool::new(false)).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    // the real library over a whole project: `REAL=/path/to/project cargo test --lib real_project -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn the_real_project_is_checked() {
        let d = PathBuf::from(std::env::var("REAL").unwrap());
        let mut all = Vec::new();
        let mut todo = vec![d.clone()];
        while let Some(p) = todo.pop() {
            for e in std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()).filter(|e| !e.file_name().unwrap().to_string_lossy().starts_with('.')) {
                if e.is_dir() { todo.push(e) } else { all.push(e.strip_prefix(&d).unwrap().to_string_lossy().to_string()) }
            }
        }
        let t = std::time::Instant::now();
        println!("{:#?} {:?}", Shelf::default().check(&d, &all, &all, &std::env::temp_dir().join("hurairah-libs-real"), true, &AtomicBool::new(false)), t.elapsed());
    }

    #[test]
    fn a_projects_libraries_are_the_ones_its_files_name() {
        let d = std::env::temp_dir().join(format!("hurairah-libs-{}", std::process::id()));
        std::fs::create_dir_all(d.join("node_modules/pk")).unwrap();
        std::fs::write(d.join("index.html"), "<script type=\"importmap\">{ \"imports\": { \"t\": \"https://x.test/t@1/t.module.js\" } }</script>").unwrap();
        std::fs::write(d.join("a.js"), "import { q } from 'pk/sub';\nimport './b.js';").unwrap();
        std::fs::write(d.join("node_modules/pk/package.json"), "{\"main\": \"m.js\"}").unwrap();
        std::fs::write(d.join("node_modules/pk/m.js"), "function q( a ) {\n}\n").unwrap();
        std::fs::write(d.join("m.py"), "import json, own\nfrom own.x import y\n").unwrap();
        std::fs::write(d.join("own.py"), "").unwrap();
        let files: Vec<String> = ["index.html", "a.js", "m.py", "own.py"].iter().map(|s| s.to_string()).collect();
        let js = named(&d, &files, "js");
        assert_eq!(js, vec![("t.module.js".into(), Place::Url("https://x.test/t@1/t.module.js".into())), ("pk".into(), Place::File(d.join("node_modules/pk").join("m.js")))]);
        assert_eq!(named(&d, &files, "py"), vec![("json".into(), Place::Python("json".into()))]);
        let l = load("pk", &js[1].1, &d.join("cache"), &AtomicBool::new(false)).unwrap();
        assert_eq!(l.defs["q"][0].most, Some(1));
        let mut s = Shelf::default();
        assert!(s.sources().is_empty() && s.open(&d, &files, "js", &d.join("cache"), false, &AtomicBool::new(false)).is_some());
        assert!(s.sources().contains(&format!("pk: {}", d.join("node_modules/pk").join("m.js").display())), "{}", s.sources());
        if crate::research::proc::have("python3") {
            assert!(load("json", &Place::Python("json".into()), &d.join("cache"), &AtomicBool::new(false)).unwrap().defs.contains_key("dumps"));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    // the real library and the real mistake: `cargo test --lib real_library -- --ignored` (needs the network once)
    #[test]
    #[ignore]
    fn the_real_library_shows_the_real_mistake() {
        let c = std::env::temp_dir().join("hurairah-libs-real");
        let l = load("three.module.js", &Place::Url("https://unpkg.com/three@0.160.0/build/three.module.js".into()), &c, &AtomicBool::new(false)).unwrap();
        let text = std::fs::read_to_string(std::env::var("OLD_MAIN").unwrap()).unwrap();
        println!("{}", note(&text, "js", &[&l], &mut HashSet::new(), &|_| false).unwrap().text);
    }
}
