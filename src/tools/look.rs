// A look at a window or a page on a display the user does not see (include/look.sh), for the turns that test the work.
// Without it a model tries a program's own headless mode, gets a blank picture, and takes the machine for one that
// cannot show anything (a real run ended that way twice, with its page black on every machine). The script is offered
// only where the programs it needs are installed.

use std::path::Path;
use std::sync::OnceLock;

pub const SCRIPT: &str = include_str!("../../include/look.sh");

// what a command's output says of a picture the script took: Some(true) when it is blank, None when it took none
pub fn blank(output: &str) -> Option<bool> {
    let at = output.rfind("\npicture: ")?;
    Some(output[at..].contains("NOTHING IS DRAWN"))
}

// Does the request ask for an empty window? Its picture is one colour, and that is then right: a real run made such a
// window in 83 seconds and looked for twelve minutes more for why "nothing is drawn". Only plain requests count: one that
// tells of a fault ("fix the blank page") or asks for something in the window is no such request.
pub fn asks_empty(request: &str) -> bool {
    const OTHER: &[&str] = &[
        "fix", "why", "bug", "wrong", "problem", "shows", "still", "stays", "not", "no", "with", "then", "draw", "add", "button", "game", "صلح", "اصلح", "أصلح", "ليش", "لماذا", "ليه", "مشكلة", "مشكله", "خطأ", "يظهر",
        "تظهر", "تطلع", "يطلع", "حل", "ارسم", "أضف", "اضف", "زر", "ثم", "لعبة", "لعبه", "ما", "لا", "لكن", "مع", "فيها", "فيه",
    ];
    const WINDOW: &[&str] = &["window", "windows", "ui", "gui", "interface", "form", "screen", "واجهة", "واجهه", "نافذة", "نافذه", "شاشة", "شاشه"];
    let low = request.to_lowercase();
    let w: Vec<&str> = low.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if w.len() > 15 || w.iter().any(|x| OTHER.contains(&x.strip_prefix("ال").unwrap_or(x))) {
        return false;
    }
    let window = |x: &&str| WINDOW.contains(x) || x.strip_prefix(['ب', 'و']).map(|x| WINDOW.contains(&x)).unwrap_or(false);
    w.iter().enumerate().any(|(i, x)| match *x {
        // "an empty GTK window"
        "empty" | "blank" => w[i + 1..].iter().take(3).any(|x| window(x)),
        // "واجهة رسومية فارغة"; "الواجهة فارغة" says that it is empty
        "فارغة" | "فارغه" | "فاضية" | "فاضيه" | "خالية" | "خاليه" => w[i.saturating_sub(3)..i].iter().any(|x| window(x)),
        _ => false,
    })
}

// goes with such a request: three real runs of three wrote a program that opens no window ("an empty interface: nothing
// is shown") and made the window only when it was tested
pub const EMPTY_NOTE: &str = "(An empty interface is a window that opens, stays open until the user closes it, and has nothing in it.)";

// every look from now on, the model's own too, is told whether an empty window is right (look.sh reads it)
pub fn for_request(request: &str) {
    if asks_empty(request) {
        std::env::set_var("LOOK_EMPTY", "1");
    } else {
        std::env::remove_var("LOOK_EMPTY");
    }
}

fn has(name: &str) -> bool {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file())).unwrap_or(false)
}

// can clicks and keys be sent to a window here? (weston, which takes the pictures, has no tool for it)
pub fn sends_input() -> bool {
    has("xdotool") && (has("xvfb-run") || has("Xvfb"))
}

pub fn can() -> bool {
    if own().is_some() {
        return true;
    }
    (has("weston") && has("weston-screenshooter")) || (has("xvfb-run") && has("import"))
}

// a script of the user's own in the place of this one (same arguments, same words in its report)
fn own() -> Option<String> {
    std::env::var("HURAIRAH_LOOK").ok().filter(|p| !p.trim().is_empty())
}

// the script's place, written there when it is not there as it is here; None where it could not run
fn path() -> Option<String> {
    static P: OnceLock<Option<String>> = OnceLock::new();
    P.get_or_init(|| {
        if let Some(p) = own() {
            return Some(p);
        }
        if !can() {
            return None;
        }
        let p = crate::session::home().join("look.sh");
        if std::fs::read_to_string(&p).ok().as_deref() != Some(SCRIPT) {
            std::fs::create_dir_all(p.parent()?).ok()?;
            std::fs::write(&p, SCRIPT).ok()?;
        }
        Some(p.display().to_string())
    })
    .clone()
}

// what the model is told of it ("" where it cannot run)
// where the model's own looks put their picture: not in the project (two were left there, and could be committed)
pub fn picture() -> String {
    crate::session::home().join("step.png").display().to_string()
}

pub fn note() -> String {
    let empty = if std::env::var_os("LOOK_EMPTY").is_some() { " This request asks for an empty window, so one colour is right when the report says that the window is open and empty." } else { "" };
    path().map(|p| note_for(&p, &picture()) + empty).unwrap_or_default()
}

pub fn note_for(path: &str, picture: &str) -> String {
    format!(
        "To see what a window or a page shows here, run `sh {0} '{1}' 4 PAGE` with the page's file or address as the user opens it (it finds the installed browser itself), or `sh {0} '{1}' 4 COMMAND ARGUMENTS` for a program: it opens it on a hidden display, takes a picture after 4 seconds (give more where the work needs longer to show), stops it, and prints the picture's main colours with the box each one fills, the picture as text, and the errors and console lines of the page or what the program printed. One colour means nothing was drawn: the work fails, and the lines it printed are where to look for the cause. To try the work the way the user uses it, put LOOK_INPUT before it, as in `LOOK_INPUT='click key:space' sh {0} ...` (xdotool's key names, click or click:X,Y): after the picture it sends that input and says whether the work moves by itself, whether it answered the input, and what it said after it. Go by this report; measure single pixels only for what it leaves open. The script needs no reading, and no other display or tool has to be looked for: it brings what it needs. Do not use a program's own headless mode for this: it often draws nothing, and its blank picture says nothing about this machine.",
        path, picture
    )
}

// ---- the look hurairah takes itself after a step ----

const BROWSERS: &[&str] = &["firefox", "firefox-esr", "chromium", "chromium-browser", "google-chrome", "xdg-open", "open", "browser", "browser:", "open:"];

pub fn is_page(w: &str) -> bool {
    w.contains("://") && !w.ends_with("://") || [".html", ".htm", ".xhtml", ".svg"].iter().any(|e| w.to_lowercase().ends_with(e))
}

// what the plan says the user opens, as the script takes it: a page's file or address alone (a plan writes "open
// index.html in the browser"), or a program's command as it stands
pub fn target(said: &str) -> Option<String> {
    let t = said.trim().trim_matches(['`', '"', '\'']).trim();
    let words: Vec<&str> = t.split_whitespace().map(|w| w.trim_matches(['`', '"', '\'', ',', '(', ')'])).collect();
    let first = words.first()?;
    // the look's own command, copied from the note: what it opens is what is opened. (A real plan gave the whole command:
    // the look then opened the look, on a display of its own, and its black picture failed a step whose work was right.)
    if let Some(i) = words.iter().position(|w| w.rsplit('/').next() == Some("look.sh") || path().as_deref() == Some(w)) {
        let rest = &words[i + 1..];
        let rest = &rest[rest.iter().position(|w| w.parse::<f32>().is_ok()).map(|k| k + 1).unwrap_or(rest.len().min(1))..];
        let rest: Vec<&str> = rest.iter().skip_while(|w| matches!(**w, "PAGE" | "COMMAND")).copied().collect();
        return target(&rest.join(" "));
    }
    // "start the server, then http://localhost:8000/": the address is what is opened
    if let Some(p) = words.iter().find(|w| is_page(w) && w.contains("://") && !w.starts_with("file://")) {
        return Some(p.trim_end_matches('.').to_string());
    }
    if let Some(p) = words.iter().find(|w| is_page(w)) {
        if is_page(first) || BROWSERS.contains(&first.to_lowercase().as_str()) || !has(first) && !Path::new(first).exists() {
            return Some(p.trim_end_matches('.').to_string());
        }
    }
    Some(t.lines().next()?.to_string())
}

// Looks at the same thing with the files as they are: this many, whatever their seconds. A real testing turn took seventeen
// pictures of one page in a row, each a second later than the one before, and read past the note that it was enough.
pub const MOST_SAME: usize = 3;

// what a command that looks opens, without the picture's name and the seconds; None: it does not look
pub fn opens(cmd: &str) -> Option<String> {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    let i = words.iter().position(|w| w.trim_matches(['"', '\'', ';', '(']).rsplit('/').next() == Some("look.sh"))?;
    let rest = &words[i + 1..];
    let secs = rest.iter().position(|w| w.parse::<f32>().is_ok()).map(|k| k + 1).unwrap_or(0);
    Some(words[..i].iter().chain(&rest[secs..]).copied().collect::<Vec<_>>().join(" "))
}

pub fn enough_note() -> String {
    format!("not run: this was looked at {} times already with the files as they are, and a picture at another second shows no more. Decide from the pictures above: if something is wrong, change the file that makes it and look once more; else give your answer now. What a still picture cannot show (a speed, a change over time) is told from the code, in a line.", MOST_SAME)
}

// is it opened through a server on this machine?
fn served(target: &str) -> bool {
    ["localhost", "127.0.0.1", "0.0.0.0", "http.server"].iter().any(|s| target.contains(s))
}

// The page the user's own words name, when they speak of no server: (as written, do they say it is opened from disk?).
// A real plan put a server in the place of the "straight from disk" of its request, and every look then went through it.
pub fn from_disk(request: &str) -> Option<(String, bool)> {
    let low = request.to_lowercase();
    let server = low.split(|c: char| matches!(c, '.' | ',' | ';' | '\n') ).any(|s| (s.contains("server") || s.contains("سيرفر") || s.contains("خادم")) && !["no ", "not ", "without", "بدون", "بلا"].iter().any(|n| s.contains(n)));
    if server || served(&low) {
        return None;
    }
    let page = request.split_whitespace().map(|w| w.trim_matches(|c: char| !(c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '~'))).trim_end_matches('.')).find(|w| is_page(w) && !w.contains("://"))?;
    let sure = ["from disk", "from the disk", "double click", "double-click", "file://", "directly in the browser", "directly in a browser", "من القرص", "دبل كليك", "نقرتين", "ضغطتين"].iter().any(|p| low.contains(p));
    Some((page.to_string(), sure))
}

// Does this page load module files of its own from the disk (a script with type="module" and a local src, an import map
// or an import that names a local file)? A browser refuses those in a page opened from disk. One that comes from the web
// it loads there too: a real page with an import map to an https address works, and its plans were sent back for it.
pub fn loads_modules(html: &str) -> bool {
    let low = html.to_lowercase();
    // (what a comment says is no tag)
    let bare: String = low.split("<!--").enumerate().map(|(i, p)| if i == 0 { p } else { p.split_once("-->").map(|x| x.1).unwrap_or("") }).collect();
    let web = |a: &str| ["http://", "https://", "data:", "blob:"].iter().any(|p| a.starts_with(p));
    bare.split("<script").skip(1).filter_map(|t| t.split_once('>')).any(|(tag, rest)| {
        let tag: String = tag.chars().filter(|c| !matches!(c, '"' | '\'' | ' ' | '\n' | '\t')).collect();
        let body = rest.split("</script").next().unwrap_or("");
        if tag.contains("type=importmap") {
            // the strings that are values, not names (a name has a colon after it)
            let parts: Vec<&str> = body.split('"').collect();
            return (1..parts.len()).step_by(2).any(|k| !parts.get(k + 1).unwrap_or(&"").trim_start().starts_with(':') && !web(parts[k]));
        }
        if !tag.contains("type=module") {
            return false;
        }
        match tag.split_once("src=") {
            Some((_, src)) => !web(src),
            None => body.split(['"', '\'']).skip(1).step_by(2).any(|a| (a.starts_with("./") || a.starts_with("../") || a.starts_with('/')) && a.contains("js")),
        }
    })
}

// the plan says it is opened in another way than the user does: a server for a page on the disk
pub fn against(request: &str, target: &str) -> Option<String> {
    from_disk(request).filter(|_| served(target)).map(|(p, _)| p)
}

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

// the look at it, as a command
pub fn command(target: &str, out: &str) -> Option<String> {
    let p = path()?;
    let plain = target.chars().all(|c| c.is_alphanumeric() || " ._-/=:+,@%".contains(c));
    let what = if is_page(target) && !target.contains(' ') {
        quoted(target)
    } else if plain {
        target.to_string()
    } else {
        format!("sh -c {}", quoted(target))
    };
    Some(format!("sh {} {} 4 {}", quoted(&p), quoted(out), what))
}

// ---- the play: input sent after the picture, and whether the work answers it ----

// the input sent when the plan names none: what most windows and pages that wait for the user answer to
pub const PLAY_DEFAULT: &str = "click key:space key:Return key:Up";

// can the look also play here? (xdotool sends the input, ImageMagick's compare finds what changed)
pub fn can_play() -> bool {
    own().is_some() || can() && has("xdotool") && has("compare")
}

// the input as the script takes it: key:NAME (xdotool's key names), click, click:X,Y; anything else is left out
pub fn input_of(said: &str) -> String {
    said.split(char::is_whitespace)
        .map(|w| w.trim_matches(['`', '"', '\'', ';']))
        .filter(|w| {
            let key = w.strip_prefix("key:").map(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+'))).unwrap_or(false);
            let click = *w == "click" || w.strip_prefix("click:").map(|xy| xy.split_once(',').map(|(x, y)| x.parse::<u32>().is_ok() && y.parse::<u32>().is_ok()).unwrap_or(false)).unwrap_or(false);
            key || click
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// the look's command with the play: the input given, or the default where none is given
pub fn command_play(target: &str, out: &str, input: &str) -> Option<String> {
    let i = input_of(input);
    let i = if i.is_empty() { PLAY_DEFAULT.to_string() } else { i };
    command(target, out).map(|c| format!("LOOK_INPUT='{}' {}", i, c))
}

// is there something to open yet? A page's file, or a server that answers; a program is only known when it runs
pub fn there(target: &str) -> bool {
    if !is_page(target) || target.contains(' ') {
        return true;
    }
    match target.split_once("://") {
        Some(("file", p)) => Path::new(p).is_file(),
        Some((_, r)) => {
            let host = r.split(['/', '?', '#']).next().unwrap_or("");
            let local = ["localhost", "127.0.0.1", "0.0.0.0"].iter().any(|h| host.split(':').next() == Some(h));
            let port = host.split(':').nth(1).and_then(|p| p.parse().ok()).unwrap_or(80u16);
            !local || std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_secs(1)).is_ok()
        }
        None => Path::new(target).is_file(),
    }
}

// ---- the look before a request that speaks of something wrong ----

// does the user's message say that something does not work? (a wrong yes costs one look, a wrong no the cause)
pub fn speaks_of_fault(message: &str) -> bool {
    let low = message.to_lowercase().replace('\u{2019}', "'");
    let word = |w: &str| matches!(w, "fix" | "broken" | "bug" | "bugs" | "buggy" | "error" | "errors" | "crash" | "crashes" | "crashed" | "wrong" | "fail" | "fails" | "failing" | "freezes" | "frozen" | "problem" | "problems" | "issue" | "issues" | "blank" | "debug");
    low.split(|c: char| !c.is_alphanumeric()).any(word)
        || ["not work", "n't work", "nt work", "stopped working", "not show", "n't show", "nothing show", "nothing appear", "nothing happen", "shows nothing", "show nothing", "does nothing", "do nothing", "not appear", "n't appear", "not load", "n't load", "not open", "n't open", "not run", "n't run", "screen is black", "black screen", "white screen", "screen is white", "empty screen"].iter().any(|p| low.contains(p))
        || ["صلح", "خربان", "خرب", "مشكل", "مشاكل", "خطأ", "خطا", "أخطاء", "اخطاء", "غلط", "معطل", "تعطل", "عطلان", "شغال", "يشتغل", "تشتغل", "اشتغلت", "يعمل", "تعمل", "شاشة سودا", "الشاشة سودا", "شاشه سودا", "الشاشه سودا", "شاشة بيضا", "الشاشة بيضا", "يظهر", "تظهر", "يطلع", "تطلع", "يفتح", "تفتح"].iter().any(|p| {
            // the last ones say that it works, unless a "not" stands before them
            let plain = matches!(*p, "شغال" | "يشتغل" | "تشتغل" | "اشتغلت" | "يعمل" | "تعمل" | "يظهر" | "تظهر" | "يطلع" | "تطلع" | "يفتح" | "تفتح");
            low.match_indices(p).any(|(i, _)| {
                let before = low[..i].trim_end();
                !plain || ["ما", "لا", "مو", "مب", "مش", "لم", "ماعاد", "عاد"].iter().any(|n| before.ends_with(n) && !before[..before.len() - n.len()].ends_with(char::is_alphanumeric))
            })
        })
}

// a page of this machine's own server that the message names ("http://localhost:3000/")
pub fn local_address(message: &str) -> Option<String> {
    message.split_whitespace().map(|w| w.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '(' | ')' | '<' | '>' | ',' | ';' | '.' | '!' | '?'))).find(|w| ["http://localhost", "http://127.0.0.1"].iter().any(|h| w.starts_with(h))).map(|w| w.to_string())
}

// The files of the project that a page loads, itself first: those it names by their place, and those these name. `files`
// holds the text of each page and script.
pub fn loads(page: &str, files: &[(String, String)]) -> Vec<String> {
    let mut v = vec![page.to_string()];
    let mut k = 0;
    while k < v.len() {
        let at = v[k].clone();
        k += 1;
        let Some((_, text)) = files.iter().find(|f| f.0 == at) else { continue };
        let dir = at.rsplit_once('/').map(|d| d.0).unwrap_or("");
        for w in text.split(['"', '\'', '`']).filter(|w| w.len() < 200 && [".js", ".mjs"].iter().any(|e| w.split(['?', '#']).next().unwrap_or("").ends_with(e))) {
            let w = w.split(['?', '#']).next().unwrap_or("");
            let mut parts: Vec<&str> = if w.starts_with('/') { vec![] } else { dir.split('/').filter(|p| !p.is_empty()).collect() };
            for p in w.split('/').filter(|p| !p.is_empty() && *p != ".") {
                if p == ".." { parts.pop(); } else { parts.push(p); }
            }
            let p = parts.join("/");
            if !v.contains(&p) && files.iter().any(|f| f.0 == p) {
                v.push(p);
            }
        }
    }
    v
}

// What hurairah saw before the model starts: facts beside the user's message. The message says what is to be done with
// them (it can ask to look and change nothing).
pub fn before_note(at: &str, report: &str, calls: &str, sources: &str) -> String {
    let mut s = String::from("[What hurairah saw before you start, as the message speaks of something wrong. These are facts to start from; the message says what to do.]");
    if !at.is_empty() {
        s.push_str(&format!("\nIt opened {} as the user does. The report of that look:\n{}", at, for_model(report, 2600)));
    }
    if !calls.is_empty() {
        s.push_str(&format!("\nThese calls in the project's files do not fit the library's own definition. An error that comes from inside a library is most often such a call:\n{}", calls));
    }
    if !at.is_empty() {
        s.push_str(&format!("\n{}", note()));
    }
    s + sources + "\n"
}

// A report for a message, in at most `most` characters: what the page said goes first. It is the last part of the report,
// so a cut took away just the error.
pub fn for_model(report: &str, most: usize) -> String {
    let (seen, said) = match report.find("\nthe page said") {
        Some(i) => (&report[..i], report[i + 1..].trim_end()),
        None => (report, ""),
    };
    let said = crate::project::cut(said, most / 2).0;
    let seen = crate::project::cut(seen, most - said.chars().count()).0;
    if said.is_empty() { seen } else { format!("{}\n{}", said, seen) }
}

// the address of the page that a look's report says it opened
pub fn opened(report: &str) -> Option<String> {
    let l = report.lines().find_map(|l| l.strip_prefix("opened "))?;
    blank(&format!("\n{}", report))?;
    l.rsplit_once(" in ").map(|(p, _)| p.to_string())
}

// a file that a browser reads as it is, not in a hidden folder
pub fn web_file(path: &str) -> bool {
    !path.split('/').any(|p| p.starts_with('.') || matches!(p, "node_modules" | "target" | "vendor")) && ["html", "htm", "js", "mjs", "css"].iter().any(|e| path.rsplit('.').next() == Some(e))
}

// The page that shows the changed files: one that changed itself or that names a changed file; index.html goes first, then
// the one nearest to the project's root. A template (it holds another language's marks) is no page a browser opens.
pub fn page_of<'a>(changed: &[String], pages: &'a [(String, String)]) -> Option<(&'a str, &'a str)> {
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let mut v: Vec<&(String, String)> = pages.iter().filter(|(p, t)| {
        let marks = ["{{", "{%", "<?php", "<%"].iter().any(|m| t.contains(m));
        !marks && (changed.contains(p) || changed.iter().any(|c| !is_page(c) && t.contains(&name(c))))
    }).collect();
    v.sort_by_key(|(p, _)| (name(p) != "index.html", p.matches('/').count(), p.clone()));
    v.first().map(|(p, t)| (p.as_str(), t.as_str()))
}

// does a page or a script ask a server for things (a request, an address from the server's root)? From disk it says nothing
pub fn needs_server(text: &str) -> bool {
    ["fetch(", "XMLHttpRequest", "WebSocket(", "EventSource(", "src=\"/", "href=\"/", "action=\"/", "from '/", "from \"/"].iter().any(|w| text.replace("=\"//", "").contains(w))
}

// a command that takes a look with the script
pub fn takes_look(cmd: &str) -> bool {
    path().map(|p| cmd.contains(&p)).unwrap_or(false)
}

// a command that ends with a look (its exit code is the look's)
pub fn is_look(cmd: &str) -> bool {
    let last = cmd.rsplit(['&', ';', '\n']).next().unwrap_or(cmd);
    path().map(|p| last.contains(&p)).unwrap_or(false)
}

// did this command, with this report, open the target as the user does?
pub fn same(cmd: &str, report: &str, target: &Option<String>) -> bool {
    let Some(t) = target else { return false };
    if blank(&format!("\n{}", report)).is_none() {
        return false;
    }
    if !is_page(t) || t.contains(' ') {
        return cmd.contains(t.as_str());
    }
    let end = format!("/{}", t.trim_start_matches("./"));
    report.contains("\nthe page said") && cmd.split_whitespace().map(|w| w.trim_matches(['"', '\''])).any(|w| w.trim_start_matches("./") == &end[1..] || !w.starts_with("http") && w.ends_with(&end))
}

// Does this say something a picture can tell from an empty page? A plan writes "loads with no error" or "the window in
// one colour" too: a step that shows only that is not failed for a picture of one colour.
pub fn visible(shows: &str) -> bool {
    if stays_blank(shows) {
        return false;
    }
    const NOT: &[&str] = &["error", "loads", "opens", "console", "one colo", "single colo", "solid colo", "blank", "empty", "nothing", "still draws", "still works", "unchanged", "no change", "same as before"];
    shows.to_lowercase().split([',', ';', '.', ':']).any(|c| !c.trim().is_empty() && !NOT.iter().any(|n| c.contains(n)) && !elsewhere(c))
}

// The plan leaves the check to another step ("no separate check", "verified by the render in unit 3"): these words say
// nothing of a picture. A real run's two steps were sent back four times for the blank page before that step.
fn elsewhere(clause: &str) -> bool {
    let w: Vec<&str> = clause.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !["is", "it", "this", "will", "be", "to", "only", "gets", "can"].contains(w)).collect();
    let starts = |v: &[&str]| w.first().map(|f| v.contains(f)).unwrap_or(false);
    let step = w.windows(2).any(|p| {
        (["step", "steps", "unit", "units", "part", "parts", "item", "items"].contains(&p[0]) && p[1].chars().all(|c| c.is_ascii_digit())) || (["later", "next", "last", "final", "following"].contains(&p[0]) && ["step", "steps", "unit", "units", "part", "parts", "item", "items"].contains(&p[1]))
    });
    let at = |k: usize, v: &[&str]| w.get(k).map(|x| v.contains(x)).unwrap_or(false);
    let no_check = at(0, &["no"]) && (at(1, &["check", "checks"]) || at(1, &["separate", "own", "extra"]) && at(2, &["check", "checks"]) || at(1, &["visible", "visual"]) && at(2, &["change", "changes", "output", "result", "effect"]));
    no_check || at(0, &["nothing"]) && at(1, &["see", "visible"]) || starts(&["verified", "checked", "tested", "confirmed", "seen", "shown", "visible", "covered"]) && step
}

// The plan says that nothing is seen yet after this step ("the page is still blank, no loop yet"). An empty picture is
// then what was planned: two steps of a real run were sent back three times each for it.
pub fn stays_blank(shows: &str) -> bool {
    shows.to_lowercase().split([',', ';', '.', ':']).any(|c| {
        let c = c.split_whitespace().collect::<Vec<_>>().join(" ");
        let word = |w: &str| {
            ["still", "still a", "still an", "stays", "stay", "remains", "remain"].iter().any(|p| c.contains(&format!("{} {}", p, w))) || c.contains(w) && c.contains(" yet")
        };
        !["no longer", "not ", "never", "instead"].iter().any(|n| c.contains(n)) && (word("blank") || word("empty") || c.contains("still nothing") || c.contains("nothing") && c.contains(" yet"))
    })
}

// the report without the missing files that later steps name (for a step after which nothing is seen yet)
pub fn without_missing(report: &str, later: &[String]) -> String {
    report.lines().filter(|l| !(l.starts_with("error: there is no file ") && later.iter().any(|f| l.ends_with(&format!("/{}", f))))).collect::<Vec<_>>().join("\n")
}

#[derive(Debug, Clone, PartialEq)]
pub enum Seen {
    Fine(bool),                // it opens without an error; is something drawn?
    Bad(String, Vec<String>),  // why it does not work, and the errors it gave
    Unknown(String),           // the look itself could not be taken: this says nothing of the work
}

// What a report says of the work. shows: the step changes what is seen; drew: something was drawn before this step;
// later: files that later steps make (a page that names one already is not wrong yet); known: errors that stood when a
// step was passed over.
pub fn judge(report: &str, shows: bool, drew: bool, later: &[String], known: &[String]) -> Seen {
    let line = |p: &str| report.lines().find(|l| l.starts_with(p));
    let Some(blank) = blank(&format!("\n{}", report)) else {
        if let (Some(l), true) = (line("look: there is no program"), shows) {
            return Seen::Bad(l.trim_start_matches("look: ").to_string(), vec![]);
        }
        return Seen::Unknown(line("look: ").unwrap_or("no picture was taken").to_string());
    };
    let said = report.split("\nthe page said:\n").nth(1).unwrap_or("");
    let errors: Vec<String> = said.lines().filter(|l| l.starts_with("error: ") && !known.iter().any(|k| k == l) && (blank || !l.contains("had not loaded when"))).map(|l| l.to_string()).collect();
    // it waits for a file that a later step makes (and this one may not): what is missing or broken now says nothing
    if errors.iter().any(|e| later.iter().any(|f| e.contains(f.as_str()))) {
        return Seen::Fine(!blank);
    }
    if !errors.is_empty() {
        let more = if errors.len() > 1 { format!(" (and {} more)", errors.len() - 1) } else { String::new() };
        return Seen::Bad(format!("{}{}", errors[0].trim_start_matches("error: "), more), errors);
    }
    if let Some(l) = line("the program had ended") {
        // a program that ended well showed no window: it may be one that has none
        if l.contains("(exit code 0)") || !(shows || drew) {
            return Seen::Fine(false);
        }
        return Seen::Bad(l.to_string(), vec![]);
    }
    // the play: nothing answered the input, or the page failed once the input came
    if let Some(l) = report.lines().find(|l| l.trim_start().starts_with("after the input the page said: ")) {
        return Seen::Bad(format!("after the input: {}", l.trim().trim_start_matches("after the input the page said: ").trim_start_matches("error: ")), vec![l.trim().to_string()]);
    }
    if report.contains("NOTHING ANSWERED THE INPUT") && !blank {
        let input = line("the play: input ").map(|l| l.trim_start_matches("the play: input ").to_string()).unwrap_or_default();
        return Seen::Bad(format!("it did not answer the input ({}): the picture stood still before it and stayed the same after it", input), vec![]);
    }
    if blank && (shows || drew) {
        return Seen::Bad(if drew { "nothing is drawn any more: the whole picture is one colour, and it was not before this step".into() } else { "nothing is drawn: the whole picture is one colour".into() }, vec![]);
    }
    Seen::Fine(!blank)
}

#[cfg(test)]
mod play_tests {
    use super::*;

    #[test]
    fn the_input_is_kept_to_what_the_script_takes_and_a_play_that_got_no_answer_fails() {
        assert_eq!(input_of("key:space click key:Up; rm -rf / click:10,20 click:x,1 key:$(x)"), "key:space click key:Up click:10,20");
        let report = "the program was still running after 4 seconds\npicture: a.png, 1280x800, 30 colours\nthe play: input key:space\n  it stands still without input\n  NOTHING ANSWERED THE INPUT: the picture is the same before and after it, and it was standing still\n";
        match judge(report, true, false, &[], &[]) {
            Seen::Bad(why, _) => assert!(why.contains("did not answer the input (key:space)"), "{}", why),
            s => panic!("{:?}", s),
        }
        let report = "picture: a.png, 1280x800, 30 colours\nthe page said nothing: no error, no console line\nthe play: input click\n  it moves by itself: 900 pixels changed in one second without input\n  after the input: 1200 pixels changed\n  after the input the page said: error: TypeError: bird is undefined\n";
        match judge(report, true, false, &[], &[]) {
            Seen::Bad(why, _) => assert!(why.contains("after the input: TypeError: bird is undefined"), "{}", why),
            s => panic!("{:?}", s),
        }
        let fine = "picture: a.png, 1280x800, 30 colours\nthe play: input click\n  it stands still without input\n  after the input: 5000 pixels changed\n";
        assert_eq!(judge(fine, true, false, &[], &[]), Seen::Fine(true));
    }

    #[test]
    fn the_script_plays_a_window_and_says_whether_it_answered() {
        let sh = |c: &str| std::process::Command::new("sh").arg("-c").arg(c).output().unwrap();
        // needs a hidden display, xdotool, compare and a Tk window here
        if !can_play() || own().is_some() || !sh("python3.12 -c 'import tkinter'").status.success() {
            return;
        }
        let d = std::env::temp_dir().join(format!("hurairah-play-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let app = |name: &str, bind: bool| {
            let p = d.join(name);
            let hit = if bind { "r.bind('<space>', hit); r.bind('<Button-1>', hit)" } else { "" };
            std::fs::write(&p, format!("import tkinter as tk\nr = tk.Tk(); r.geometry('1280x800+0+0'); c = tk.Canvas(r, width=1280, height=800, bg='#203040'); c.pack()\nc.create_text(640, 300, text='hello', fill='white', font=('Sans', 40))\ndef hit(e=None): c.create_rectangle(400, 400, 900, 700, fill='red')\n{}\nr.mainloop()\n", hit)).unwrap();
            p
        };
        let script = format!("{}/include/look.sh", env!("CARGO_MANIFEST_DIR"));
        let run = |p: &std::path::Path| sh(&format!("LOOK_INPUT='click key:space' sh {} {} 3 python3.12 {}", script, d.join("x.png").display(), p.display()));
        let yes = run(&app("yes.py", true));
        let out = String::from_utf8_lossy(&yes.stdout).to_string();
        assert!(yes.status.success() && out.contains("it stands still without input") && out.contains("after the input:"), "{}", out);
        let no = run(&app("no.py", false));
        let out = String::from_utf8_lossy(&no.stdout).to_string();
        assert!(!no.status.success() && out.contains("NOTHING ANSWERED THE INPUT"), "{}", out);
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_for_an_empty_window_is_told_from_one_about_a_blank_one() {
        for t in ["تطبيق بلغة c واجهة فارغة", "سوي نافذة GTK فاضية", "برنامج بواجهة رسومية فارغة", "make an empty window in C", "a C app that opens a blank GTK4 window", "Empty GUI app in python"] {
            assert!(asks_empty(t), "{}", t);
        }
        for t in ["the window is blank", "fix the blank window", "why is there an empty screen", "الشاشة فارغة صلحها", "ليش الواجهة فارغة", "an empty window with a red circle", "make a snake game", "النافذة تظهر فارغة", "empty the trash", ""] {
            assert!(!asks_empty(t), "{}", t);
        }
    }

    #[test]
    fn an_empty_window_is_right_only_where_it_was_asked_for() {
        if !can() || !has("convert") || !has("weston") || !has("weston-image") {
            return; // needs a window to open on a hidden display on this machine
        }
        let d = std::env::temp_dir().join(format!("hurairah-look-empty-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let sh = |env: &str, cmd: &str| {
            let c = format!("cd {} && {} LOOK_AGAIN=1 sh {}/include/look.sh a.png 2 {}", d.display(), env, env!("CARGO_MANIFEST_DIR"), cmd);
            let o = std::process::Command::new("sh").arg("-c").arg(c).env_remove("LOOK_EMPTY").output().unwrap();
            (String::from_utf8_lossy(&o.stdout).to_string(), o.status.code())
        };
        // a picture of one colour, as large as the display, is the empty window
        std::process::Command::new("convert").args(["-size", "1280x800", "xc:#F6F5F4"]).arg(d.join("w.png")).status().unwrap();
        let (t, code) = sh("LOOK_EMPTY=1", "weston-image -f w.png");
        let whole = t.contains(" 1 colours");
        if whole {
            assert!(t.contains("THE WINDOW IS OPEN AND EMPTY") && blank(&t) == Some(false) && code == Some(0), "{}", t);
            assert_eq!(judge(&t, true, false, &[], &[]), Seen::Fine(true));
            let (t, code) = sh("", "weston-image -f w.png");
            assert!(t.contains("NOTHING IS DRAWN: a window is open") && blank(&t) == Some(true) && code == Some(1), "{}", t);
        }
        // a black one too: the display has another colour then
        std::process::Command::new("convert").args(["-size", "1280x800", "xc:black"]).arg(d.join("w.png")).status().unwrap();
        let (t, code) = sh("LOOK_EMPTY=1", "weston-image -f w.png");
        assert!(!whole || t.contains("fills the picture with #000000") && code == Some(0), "{}", t);
        // asked for, and no window came
        let (t, code) = sh("LOOK_EMPTY=1", "sleep 20");
        assert!(t.contains("NOTHING IS DRAWN: the whole picture") && blank(&t) == Some(true) && code == Some(1), "{}", t);
        let _ = std::fs::remove_dir_all(&d);
        assert!(whole, "the window did not fill the picture: {}", t);
    }

    #[test]
    fn the_script_says_when_nothing_is_drawn_and_leaves_nothing_running() {
        let sh = |c: &str| std::process::Command::new("sh").arg("-c").arg(c).output().unwrap();
        assert!(sh(&format!("sh -n {}/include/look.sh", env!("CARGO_MANIFEST_DIR"))).status.success());
        if !can() || !has("convert") {
            return; // needs a hidden display on this machine
        }
        let d = std::env::temp_dir().join(format!("hurairah-look-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // a program that shows no window: the picture is one colour, its output is in the report, the exit code says it
        let o = sh(&format!("cd {} && LOOK_AGAIN=1 sh {}/include/look.sh a.png 1 sh -c 'echo no window from me; sleep 20'", d.display(), env!("CARGO_MANIFEST_DIR")));
        let t = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(t.contains("still running after 1 and again after 1 more seconds") && t.contains("1 colours") && t.contains("NOTHING IS DRAWN") && t.contains("program: no window from me"), "{}", t);
        assert_eq!(o.status.code(), Some(1));
        assert!(d.join("a.png").is_file());
        // the one who asked is gone before the report (hurairah was closed during a look): nothing is left running
        sh(&format!("cd {} && LOOK_AGAIN=1 sh {}/include/look.sh a.png 1 sleep 47.{} | true", d.display(), env!("CARGO_MANIFEST_DIR"), std::process::id()));
        std::thread::sleep(std::time::Duration::from_secs(2));
        let left = sh(&format!("pgrep -f '^sleep 47.{}'", std::process::id()));
        assert!(left.stdout.is_empty(), "{:?}", left);
        // a hidden display that does not come up the first time is started once more; twice, and the report says why
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|p| p.join("weston")).find(|p| p.is_file());
        if let Some(real) = real.filter(|_| has("weston-screenshooter")) {
            let fake = |body: String| {
                std::fs::create_dir_all(d.join("bin")).unwrap();
                std::fs::write(d.join("bin/weston"), format!("#!/bin/sh\n{}\n", body)).unwrap();
                sh(&format!("cd {0} && chmod +x bin/weston && PATH={0}/bin:$PATH LOOK_AGAIN=1 sh {1}/include/look.sh a.png 1 sleep 20", d.display(), env!("CARGO_MANIFEST_DIR")))
            };
            let o = fake(format!("[ -e {0}/once ] && exec {1} \"$@\"; : > {0}/once; exit 3", d.display(), real.display()));
            assert!(String::from_utf8_lossy(&o.stdout).contains("picture: "), "{:?}", o);
            let o = fake("echo no display; exit 3".into());
            let t = String::from_utf8_lossy(&o.stdout).to_string();
            assert!(t.contains("did not start (it ended with exit code 3)") && t.contains("no display"), "{}", t);
        }
        // a page's report: a file the browser refused, a file that is not there, its errors and console lines, each once,
        // and none of the browser's own (a stand-in browser that prints what a real one did)
        std::fs::write(d.join("p.html"), "").unwrap();
        std::fs::write(d.join("m.js"), "").unwrap();
        let log = |dir: &str| {
            format!(
                "[Child 1: Main Thread]: D/ScriptLoader ScriptLoadRequest (7a): Start Module Load (url = file://{0}/m.js)\n[Child 1: Main Thread]: D/ScriptLoader ScriptLoadRequest (7b): Start Classic Load (url = file://{0}/gone.js)\n[Child 1: Main Thread]: D/ScriptLoader ScriptLoadRequest (7b): Stream complete (url = file://{0}/gone.js)\nconsole.warn: RSLoader: x\nJavaScript error: resource:///a.mjs, line 1: x\nJavaScript error: file://{0}/p.html, line 3: TypeError: a.b is not a function\nJavaScript warning: , line 0: too many draws\nJavaScript warning: , line 0: too many draws\nconsole.log: \"made 3\"\n",
                dir
            )
        };
        let _ = std::fs::remove_file(d.join("bin/weston"));
        std::fs::create_dir_all(d.join("bin")).unwrap();
        std::fs::write(d.join("log"), log(&d.display().to_string())).unwrap();
        std::fs::write(d.join("bin/firefox"), format!("#!/bin/sh\ncat {}/log\nexec sleep 20\n", d.display())).unwrap();
        let o = sh(&format!("cd {0} && chmod +x bin/firefox && PATH={0}/bin:$PATH LOOK_AGAIN=1 sh {1}/include/look.sh a.png 1 p.html", d.display(), env!("CARGO_MANIFEST_DIR")));
        let t = String::from_utf8_lossy(&o.stdout).to_string();
        let said = t.split("the page said:\n").nth(1).unwrap_or_default();
        let f = format!("file://{}", d.display());
        assert!(said.starts_with(&format!("error: the browser did not load {}/m.js: a page opened from disk may not load a module file", f)), "{}", t);
        assert!(said.contains(&format!("error: there is no file {}/gone.js\n", d.display())) && said.contains(&format!("error: {}/p.html, line 3: TypeError: a.b is not a function\n", f)), "{}", t);
        assert!(said.matches("warning: too many draws").count() == 1 && said.contains("console.log: \"made 3\"") && !said.contains("RSLoader") && !said.contains("resource:"), "{}", t);
        // the graphics card gave the page no WebGL (a model fills its memory): opened again and drawn by the processor, and
        // the report is of that picture (a real page that worked was reported as one that cannot start). Only the weston
        // display does this (the xvfb one draws with the processor already).
        if has("weston") && has("weston-screenshooter") {
        std::fs::write(d.join("bin/firefox"), "#!/bin/sh\n[ -n \"$LIBGL_ALWAYS_SOFTWARE\" ] && echo 'console.log: \"it runs\"' || echo 'JavaScript warning: http://x/a.js, line 2: Failed to create WebGL context: WebGL creation failed: '\nexec sleep 20\n").unwrap();
        let o = sh(&format!("cd {0} && PATH={0}/bin:$PATH LOOK_AGAIN=1 sh {1}/include/look.sh a.png 1 p.html", d.display(), env!("CARGO_MANIFEST_DIR")));
        let t = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(t.contains("opened again, drawn by the processor") && t.contains("console.log: \"it runs\"") && !t.contains("WebGL creation failed"), "{}", t);
        }
        // a page is told from a program: no browser has to be named, and a wrong name is said
        let o = sh(&format!("cd {} && sh {}/include/look.sh a.png 1 nosuchprogram x", d.display(), env!("CARGO_MANIFEST_DIR")));
        assert!(String::from_utf8_lossy(&o.stdout).contains("there is no program nosuchprogram"), "{:?}", o);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_last_picture_counts() {
        let (no, yes) = ("x\npicture: a.png, 9x9, 1 colours\nNOTHING IS DRAWN: the", "x\npicture: a.png, 9x9, 700 colours\n#000000");
        assert_eq!((blank(no), blank(yes), blank("ls")), (Some(true), Some(false), None));
        assert_eq!(blank(&format!("{}\n{}", no, yes)), Some(false));
    }

    #[test]
    fn what_the_user_opens_is_read_from_the_plans_words() {
        for (said, t) in [("index.html", "index.html"), ("open `web/index.html` in the browser", "web/index.html"), ("firefox index.html", "index.html"), ("Double-click index.html (a file:// URL), no server", "index.html"), ("http://localhost:3000/", "http://localhost:3000/"), ("sh run.sh --fast", "sh run.sh --fast"), ("python3 -m http.server, then http://localhost:8000/index.html", "http://localhost:8000/index.html"), (" ", "")] {
            assert_eq!(target(said).unwrap_or_default(), t, "{}", said);
        }
        assert!(loads_modules("<script\n type='module' src=\"a.js\"></script>") && loads_modules("<script type=\"module\" src=\"js/main.js\"></script>"));
        // an import map to the web, with plain scripts, works from disk; one to a local file does not
        let map = |to: &str| format!("<script type=\"importmap\">\n {{ \"imports\": {{ \"lib\": \"{}\" }} }}\n</script><script src=\"js/main.js\"></script>", to);
        assert!(!loads_modules(&map("https://cdn.example/lib.module.js")) && loads_modules(&map("./lib.module.js")));
        assert!(!loads_modules("<script type=module src=https://cdn.example/a.js></script>") && loads_modules("<script type=module>import { a } from './a.js'</script>"));
        assert!(!loads_modules("<!-- <script type=module src=a.js></script> --><script src=\"a.js\"></script><script type=\"module\">let a = 1</script>"));
        let disk = |r: &str| from_disk(r);
        assert_eq!(disk("The page web/index.html is opened straight from disk (double click)."), Some(("web/index.html".into(), true)));
        assert_eq!(disk("Fix index.html, with no server"), Some(("index.html".into(), false)));
        assert_eq!((disk("Serve index.html from a small server"), disk("open http://localhost:80/index.html"), disk("a program")), (None, None, None));
        assert_eq!(against("open index.html from disk", "http://localhost:8000/index.html"), Some("index.html".into()));
        assert_eq!((against("open index.html from disk", "/p/index.html"), against("a server for index.html", "http://localhost:8000/")), (None, None));
        assert!(there("sh run.sh") && !there("nosuch.html") && there("https://example.com/"));
        if can() {
            assert!(command("a b.html", "/o.png").unwrap().ends_with(" '/o.png' 4 a b.html"));
            assert!(command("p's.html", "/o.png").unwrap().ends_with(" 4 'p'\\''s.html'"));
            assert!(command("make && ./app", "/o.png").unwrap().ends_with(" 4 sh -c 'make && ./app'"));
        }
    }

    #[test]
    fn a_report_is_judged_by_what_the_step_was_to_show() {
        let r = |colours: usize, said: &str| format!("exit code 0 after 5s\nthe program was still running after 4 seconds\npicture: a.png, 9x9, {} colours\n{}{}", colours, if colours == 1 { "NOTHING IS DRAWN: x\n" } else { "" }, if said.is_empty() { "the page said nothing: no error, no console line".to_string() } else { format!("the page said:\n{}", said) });
        let bad = |s: Seen| match s { Seen::Bad(w, _) => w, x => format!("{:?}", x) };
        // a step that draws nothing yet is not failed for it; one that was to show something, or took it away, is
        assert_eq!(judge(&r(1, ""), false, false, &[], &[]), Seen::Fine(false));
        assert!(bad(judge(&r(1, ""), true, false, &[], &[])).starts_with("nothing is drawn: "));
        assert!(bad(judge(&r(1, ""), false, true, &[], &[])).starts_with("nothing is drawn any more"));
        assert_eq!(judge(&r(9, "console.log: x"), true, true, &[], &[]), Seen::Fine(true));
        // an error fails any step, but for one that waits for a later step's file or stood before
        let e = "error: there is no file /p/js/late.js\nerror: f is not defined";
        assert!(bad(judge(&r(9, e), false, true, &[], &[])).ends_with("late.js (and 1 more)"));
        assert_eq!(judge(&r(1, e), false, false, &["js/late.js".into()], &[]), Seen::Fine(false));
        assert_eq!(judge(&r(1, e), true, false, &["js/late.js".into()], &[]), Seen::Fine(false));
        assert_eq!(judge(&r(9, "error: f is not defined"), false, true, &[], &["error: f is not defined".into()]), Seen::Fine(true));
        assert_eq!(judge(&r(9, "error: http://x/a.js had not loaded when the picture was taken"), true, true, &[], &[]), Seen::Fine(true));
        for (shows, v) in [("a red disc in the middle", true), ("page loads, no module/CORS error", false), ("the canvas fills the window with one colour", false), ("no error, a grid of lines", true), ("", false),
            ("no separate check; verified by the render in unit 3", false), ("It is checked in the next step.", false), ("no visual change", false), ("nothing to see here", false),
            ("a red disc, checked in step 3", true), ("the disc seen in step 1 turns blue", true), ("seen in step 2: a red disc", true), ("no gap in the visible ring", true), ("no visible seam in the disc", true)] {
            assert_eq!(visible(shows), v, "{}", shows);
        }
        // the step's own look counts when it opened the same thing, not a server's address of it
        let t = Some("index.html".to_string());
        assert!(same("sh /h/look.sh a.png 4 index.html", &r(9, ""), &t) && same("sh /h/look.sh a.png 4 '/p/index.html'", &r(9, ""), &t));
        assert!(!same("sh /h/look.sh a.png 4 http://localhost:80/index.html", &r(9, ""), &t) && !same("cat index.html", "<html>", &t));
        // a program that crashed; one that has no window; a look that could not be taken
        let ended = |c: i32| format!("the program had ended before the picture was taken (exit code {})\npicture: a.png, 9x9, 1 colours\nNOTHING IS DRAWN: x", c);
        assert!(bad(judge(&ended(1), true, false, &[], &[])).contains("exit code 1"));
        assert_eq!((judge(&ended(0), true, false, &[], &[]), judge(&ended(1), false, false, &[], &[])), (Seen::Fine(false), Seen::Fine(false)));
        assert!(matches!(judge("look: the hidden display did not start (x):", true, true, &[], &[]), Seen::Unknown(_)));
    }

    #[test]
    fn a_plan_that_gives_the_looks_own_command_means_what_it_opens() {
        let t = |s: &str| target(s);
        // a real plan's words
        assert_eq!(t("sh /h/look.sh '/h/step.png' 4 PAGE file:///p/index.html"), Some("file:///p/index.html".into()));
        assert_eq!(t("sh ~/.hurairah/look.sh out.png 4 index.html"), Some("index.html".into()));
        assert_eq!(t("look.sh a.png 2.5 ./game --level 3"), Some("./game --level 3".into()));
        assert_eq!(t("sh look.sh"), None);
    }

    #[test]
    fn a_message_that_speaks_of_a_fault() {
        for m in ["the screen is black, find why", "Fix the menu", "it doesn\u{2019}t work", "nothing shows up", "the page shows nothing", "the button does nothing", "there is an ERROR", "الشاشة سوداء", "صلح القائمة", "ما تشتغل الصفحة", "الزر لا يعمل", "شوف وش مشاكل ، لا تصلحها", "الكرة ما عاد تظهر"] {
            assert!(speaks_of_fault(m), "{}", m);
        }
        for m in ["make a page with a clock", "add a blue ball", "make the header black", "prefix the names", "سوي صفحة فيها ساعة", "خلي اللون اسود", "أضف زر يفتح القائمة", "ابغى الوقت يظهر تحت"] {
            assert!(!speaks_of_fault(m), "{}", m);
        }
        assert_eq!(local_address("open (http://localhost:3000/a), it is blank"), Some("http://localhost:3000/a".into()));
        assert_eq!(local_address("https://example.test/a is blank"), None);
    }

    #[test]
    fn the_files_a_page_loads() {
        let f = |p: &str, t: &str| (p.to_string(), t.to_string());
        let files = [f("index.html", "<script src=\"js/a.js?v=2\"></script>"), f("js/a.js", "import x from './lib/b.js'; import '../c.mjs'; // 'js/a.js'"), f("js/lib/b.js", ""), f("c.mjs", ""), f("old/a.js", ""), f("d.js", "")];
        assert_eq!(loads("index.html", &files), vec!["index.html", "js/a.js", "js/lib/b.js", "c.mjs"]);
        assert_eq!(loads("no.html", &files), vec!["no.html"]);
    }

    #[test]
    fn a_report_that_is_cut_keeps_what_the_page_said() {
        let r = format!("opened a.html in x\npicture: a.png, 9x9, 700 colours\n{}the page said:\nerror: b is not defined", "|####\n".repeat(900));
        let t = for_model(&r, 3000);
        assert!(t.starts_with("the page said:\nerror: b is not defined\nopened a.html") && t.chars().count() <= 3001, "{}", t);
        assert_eq!(for_model("opened a.html in x\nlook: no picture was taken", 3000), "opened a.html in x\nlook: no picture was taken");
    }

    #[test]
    fn a_look_at_the_same_thing_is_known_whatever_its_seconds() {
        let a = opens("sh /h/look.sh '/h/step.png' 5 /w/index.html");
        assert!(a.is_some() && a == opens("sh /h/look.sh '/h/b.png' 19 /w/index.html"));
        assert_ne!(a, opens("sh /h/look.sh '/h/step.png' 5 /w/other.html"));
        assert_eq!((opens("cat look.txt"), opens("python3 a.py 5")), (None, None));
    }

    #[test]
    fn the_page_that_changed_files_belong_to() {
        let c = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let pages = vec![("old/index.html".to_string(), "x".to_string()), ("index.html".into(), "<script src=\"js/a.js\">".into()), ("t.html".into(), "{{ name }} a.js".into()), ("try.html".into(), "a.js".into())];
        assert_eq!(page_of(&c(&["js/a.js"]), &pages).map(|p| p.0), Some("index.html"));
        assert_eq!(page_of(&c(&["try.html"]), &pages).map(|p| p.0), Some("try.html"));
        assert_eq!((page_of(&c(&["b.js"]), &pages), page_of(&c(&["t.html"]), &pages), page_of(&[], &pages)), (None, None, None));
        assert!(web_file("js/a.js") && !web_file(".probe/a.html") && !web_file("vendor/x.js") && !web_file("a.rs"));
        assert_eq!(opened("opened file:///p/a.html in firefox\nx\npicture: a.png, 9x9, 9 colours"), Some("file:///p/a.html".into()));
        assert_eq!(opened("opened file:///p/a.html in firefox\nlook: no picture was taken"), None);
        assert!(needs_server("fetch('/api/x')") && needs_server("<link href=\"/a.css\">") && !needs_server("<script src=\"//cdn.test/a.js\"><img src=\"a.png\">"));
    }

    #[test]
    fn the_picture_is_the_right_way_up() {
        if !can() || !has("weston") || !has("weston-image") || !has("convert") || !(has("firefox") || has("firefox-esr") || has("chromium")) {
            return; // needs a hidden display and a browser on this machine
        }
        let d = std::env::temp_dir().join(format!("hurairah-look-up-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.html"), "<body style='margin:0;background:#00f'><div style='height:50vh;background:#f00'></div>").unwrap();
        // the first look asks which way up the display gives its pictures, the second one knows it
        for k in 0..2 {
            let o = std::process::Command::new("sh").arg(format!("{}/include/look.sh", env!("CARGO_MANIFEST_DIR"))).args(["a.png", "3", "a.html"]).current_dir(&d).env("HURAIRAH_HOME", &d).output().unwrap();
            let t = String::from_utf8_lossy(&o.stdout).to_string();
            let rows: Vec<&str> = t.split("5 down:\n").nth(1).unwrap_or("").lines().take(5).collect();
            assert!(rows.len() == 5 && rows[1].starts_with("#FF0000") && rows[3].starts_with("#0000FF"), "look {}: {}", k, t);
            assert!(d.join("look.flip").is_file(), "{}", t);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_step_after_which_nothing_is_seen_yet() {
        for t in ["Page still blank (no loop yet); node --check a.js passes.", "the window stays empty", "Nothing is drawn yet", "still a blank page"] {
            assert!(stays_blank(t) && !visible(t), "{}", t);
        }
        for t in ["the page is no longer blank", "a red disc on a blank page", "the empty field still shows the disc", "nothing else changes, a red disc", "the page is not blank yet"] {
            assert!(!stays_blank(t), "{}", t);
        }
        let r = "picture: x\nthe page said:\nerror: there is no file /p/js/main.js\nerror: /p/js/main.js, line 3: x";
        assert_eq!(without_missing(r, &["js/main.js".into()]), "picture: x\nthe page said:\nerror: /p/js/main.js, line 3: x");
    }

    #[test]
    fn the_note_names_the_script_and_no_topic() {
        let n = note_for("/h/look.sh", "/h/step.png");
        assert!(n.contains("sh /h/look.sh '/h/step.png' 4 PAGE") && n.contains("sh /h/look.sh '/h/step.png' 4 COMMAND") && n.contains("One colour means nothing was drawn"), "{}", n);
        assert!(note().is_empty() || can());
    }
}
