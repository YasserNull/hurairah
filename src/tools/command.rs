// The command tool: `sh -c` in the folder hurairah started in, stdin closed, a time limit, Ctrl+C.
// The program runs in its own process group, so stopping it stops what it started too, and whatever it left
// running in the background is stopped when it ends: a command never keeps the chat waiting.
// Output (stdout and stderr together) is kept as its first and last 4 KB.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const KEEP: usize = 4096;

#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    pub output: String,      // first and last KEEP bytes
    pub code: Option<i32>,   // None: stopped, or ended by a signal
    pub secs: f64,
    pub stopped: Option<String>, // why it was stopped: the time limit or Ctrl+C
}

impl Ran {
    // what the model gets back
    pub fn text(&self) -> String {
        let mut s = String::new();
        match (&self.stopped, self.code) {
            (Some(w), _) => s.push_str(&format!("stopped: {} after {:.1}s\n", w, self.secs)),
            (None, Some(c)) => s.push_str(&format!("exit code {} after {:.1}s\n", c, self.secs)),
            (None, None) => s.push_str(&format!("ended by a signal after {:.1}s\n", self.secs)),
        }
        if self.output.trim().is_empty() {
            s.push_str("(no output)");
        } else {
            s.push_str(&self.output);
        }
        s
    }

    // the end of the line on screen: "exit 0 · 0.1s"
    pub fn summary(&self) -> String {
        match (&self.stopped, self.code) {
            (Some(w), _) => format!("{} · {:.1}s", w, self.secs),
            (None, Some(c)) => format!("exit {} · {:.1}s", c, self.secs),
            (None, None) => format!("signal · {:.1}s", self.secs),
        }
    }
}

// lines of one command past which it is a whole file written at once (the parts asked for are of STEP_LINES)
pub const LONG_LINES: usize = 200;

// A command that writes a long file in one go (a here-document or a redirect over LONG_LINES lines) gets a
// note after its result: one part that breaks is hard to find in a whole file, and a giant command is slow
// to write and easy to cut. The model is asked to write the rest in parts it checks one by one.
pub fn parts_note(cmd: &str) -> Option<String> {
    let lines = cmd.lines().count();
    if lines <= LONG_LINES || !(cmd.contains("<<") || cmd.contains('>')) {
        return None;
    }
    Some(parts_text(lines))
}

// `command -v a b c` in sh looks up its first name only and says nothing of the others: a model that asks for several
// programs at once takes them all for missing (real runs: "no browser installed", with one there).
pub fn lookup_note(cmd: &str) -> Option<String> {
    let words = crate::tools::write::words(&crate::tools::write::command_lines(cmd).join("\n"));
    let i = words.windows(2).position(|w| w[0] == "command" && w[1] == "-v")?;
    let names: Vec<&str> = words[i + 2..].iter().map(|w| w.as_str()).take_while(|w| !matches!(*w, ";" | "&&" | "||" | "|" | "&") && !w.ends_with('>')).filter(|w| !w.chars().all(|c| c.is_ascii_digit())).collect();
    if names.len() < 2 || names[0].contains('$') {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    let there: Vec<&str> = names.iter().copied().filter(|n| std::env::split_paths(&path).any(|d| d.join(n).is_file())).collect();
    let list = if there.is_empty() { "none of them is installed".to_string() } else { format!("installed here: {}", there.join(", ")) };
    Some(format!("(sh's `command -v` looks up its first name only. Of the {} names asked, {}.)", names.len(), list))
}

// The linker takes a library only for what the files before it asked for: with the libraries before the source, each of
// their functions is "undefined", and the message does not say why (a real run searched the whole disk for five minutes).
pub fn link_note(cmd: &str, output: &str) -> Option<String> {
    if !output.contains("undefined reference to") && !output.contains("undefined symbol: ") {
        return None;
    }
    let lines = crate::tools::write::command_lines(cmd).join("\n");
    // `$(pkg-config ...)` as one word: it stands for libraries when it asks for them
    let mut text = lines.replace('`', " ` ");
    while let Some(i) = text.find("$(pkg-config") {
        let end = text[i..].find(')').map(|e| i + e + 1)?;
        let libs = text[i..end].contains("--libs");
        text.replace_range(i..end, if libs { "-lpkg" } else { "" });
    }
    let early = text.split(['\n', ';', '&', '|']).any(|seg| {
        let w: Vec<&str> = seg.split_whitespace().collect();
        let Some(c) = w.iter().position(|x| matches!(x.rsplit('/').next().unwrap_or(x), "gcc" | "cc" | "g++" | "c++" | "clang" | "clang++")) else { return false };
        let source = |x: &&str| !x.starts_with('-') && [".c", ".cc", ".cpp", ".cxx", ".o", ".a"].iter().any(|e| x.ends_with(e));
        let last = w[c..].iter().rposition(|x| source(&x));
        let first = w[c..].iter().position(|x| x.starts_with("-l"));
        matches!((first, last), (Some(l), Some(s)) if l < s)
    });
    early.then(|| "(The libraries stand before the source file in this command, and the linker takes a library only for what the files before it need. Nothing is missing on this machine: put the source files first and the libraries, `-l...` or `$(pkg-config --libs ...)`, at the end of the command.)".to_string())
}

// the note itself (the write tool gives it too, for a long part)
pub fn parts_text(lines: usize) -> String {
    format!(
        "(That was {} lines at once. Write a new file in parts: one write call for each part of at most about {} lines (the first part, then the next ones with append true), and run each part before you write the next. A file that exists is changed with the edit tool.)",
        lines, PART_LINES
    )
}

// In a step's turn, the most lines one write, one edit's new text or one command that writes a file may hold: more is
// refused before anything is written (a note after the write left the worker writing large parts all the same)
// (80 for some time, after a real run where steps that wrote 309, 116 and 84 lines before their first check had to be
// done again; that made small files take many steps and turns, so it is the size of a step again)
pub const PART_LINES: usize = crate::tools::todo::STEP_LINES;
pub const PART_MOST: usize = crate::tools::todo::with_slack(PART_LINES); // a part over this is refused

// The same number is the most code a step has written and not checked: past it the next part waits for a check
pub fn unchecked_refusal(unchecked: usize, lines: usize) -> String {
    format!(
        "not done: this step has written {} lines of code since its last check, and this part has {} more: at most {} go unchecked. Nothing was written. Run what is there now with the command tool (the smallest run or test that reaches the lines just written), fix what it shows, then write this part.",
        unchecked, lines, PART_LINES
    )
}

// what a write, an edit or a command over PART_LINES gets back in a step's turn (nothing was written)
pub fn part_refusal(what: &str, lines: usize) -> String {
    format!(
        "not done: that {} holds {} lines, and a step writes at most {} lines at a time. Nothing was written. Write the first part of at most {} lines (a new file with the write tool, the rest added with append true; a file that exists with the edit tool), run its check, then write the next part.",
        what, lines, PART_LINES, PART_LINES
    )
}

// kill(2) on the whole process group, straight from the C library std already links: the `kill` program
// differs between systems (Termux's toybox), and a kill that silently failed left a command running forever
extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}
const SIGTERM: i32 = 15;
const SIGKILL: i32 = 9;

fn kill_group(pid: u32, sig: i32) {
    unsafe {
        kill(-(pid as i32), sig);
    }
}

// is anything of the group still alive? (signal 0 only checks)
fn group_alive(pid: u32) -> bool {
    unsafe { kill(-(pid as i32), 0) == 0 }
}

// TERM to the group, a second to end, then KILL
pub fn stop_group(pid: u32) {
    if !group_alive(pid) {
        return;
    }
    kill_group(pid, SIGTERM);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(1) && group_alive(pid) {
        thread::sleep(Duration::from_millis(20));
    }
    kill_group(pid, SIGKILL);
}

#[derive(Default)]
struct Out {
    head: Vec<u8>,
    tail: Vec<u8>,
    total: usize,
}

pub fn run(cmd: &str, limit: Duration, cancel: &AtomicBool) -> Result<Ran, String> {
    let start = Instant::now();
    // stderr into the same pipe, in the order it is written
    let script = format!("{{ {}\n}} 2>&1", cmd);
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot start sh: {}", e))?;
    let pid = child.id();
    let mut so = child.stdout.take().unwrap();
    // head: the first KEEP bytes; tail: the last KEEP; total: all of it. Shared, so what came is there even
    // when the pipe never closes (a program that left the group still holds it)
    let got = Arc::new(Mutex::new(Out::default()));
    let (g2, (done_tx, done_rx)) = (got.clone(), mpsc::channel::<()>());
    thread::spawn(move || {
        let mut buf = [0u8; 16384];
        loop {
            match so.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut o = g2.lock().unwrap();
                    o.total += n;
                    let mut b = &buf[..n];
                    if o.head.len() < KEEP {
                        let take = b.len().min(KEEP - o.head.len());
                        o.head.extend_from_slice(&b[..take]);
                        b = &b[take..];
                    }
                    o.tail.extend_from_slice(b);
                    if o.tail.len() > 2 * KEEP {
                        let cut = o.tail.len() - KEEP;
                        o.tail.drain(..cut);
                    }
                }
            }
        }
        let _ = done_tx.send(());
    });
    let mut stopped = None;
    let status = loop {
        if stopped.is_none() {
            if cancel.load(Ordering::Relaxed) {
                stopped = Some("stopped by the user".to_string());
            } else if start.elapsed() > limit {
                stopped = Some(format!("took over {}s", limit.as_secs()));
            }
            if stopped.is_some() {
                stop_group(pid);
            }
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    // what the command left running in the background (a server, a `&` job) is stopped with it
    let left = group_alive(pid);
    stop_group(pid);
    // the pipe closes once the group is gone; a program that left the group may hold it: wait a little only
    let _ = done_rx.recv_timeout(Duration::from_secs(2));
    let o = std::mem::take(&mut *got.lock().unwrap());
    let mut out = String::from_utf8_lossy(&o.head).into_owned();
    if o.total > o.head.len() {
        let keep = if o.tail.len() > KEEP { &o.tail[o.tail.len() - KEEP..] } else { &o.tail[..] };
        let skipped = o.total - o.head.len() - keep.len();
        if skipped > 0 {
            out.push_str(&format!("\n[... {} bytes left out ...]\n", skipped));
        }
        out.push_str(&String::from_utf8_lossy(keep));
    }
    if left && stopped.is_none() {
        out.push_str("\n[programs it left running in the background were stopped when it ended]");
    }
    Ok(Ran { output: out, code: if stopped.is_some() { None } else { status.code() }, secs: start.elapsed().as_secs_f64(), stopped })
}

// Commands that only look at files or the system: a check made of these alone says nothing about whether the
// program works (a built binary that `ls` and `file` show can still do nothing when it runs)
const LOOKS: &[&str] = &[
    "ls", "file", "stat", "test", "[", "[[", "wc", "du", "df", "nm", "ldd", "readelf", "objdump", "otool", "size", "strings",
    "cat", "head", "tail", "less", "more", "grep", "egrep", "fgrep", "rg", "ag", "find", "fd", "tree", "which", "whereis", "type",
    "command", "echo", "printf", "pwd", "true", "false", "md5sum", "sha1sum", "sha256sum", "xxd", "hexdump", "od", "diff", "cmp",
    "realpath", "readlink", "dirname", "basename", "cd", "pushd", "popd", "export", "set", "unset", "source", ".", "mkdir", "touch",
    "chmod", "cp", "mv", "rm", "ln", "sort", "uniq", "cut", "tr", "awk", "sed", "date", "uname", "whoami", "id", "env", "printenv",
    "sleep", "kill", "pkill", "killall", "jobs", "wait", "git", "pkg-config", "dpkg", "rpm", "apt", "apt-get", "dnf", "yum", "pacman",
    "brew", "tar", "unzip", "zip", "gzip", "column", "xargs", "tee", "nproc", "free", "ps", "pgrep", "lsof", "ss", "netstat",
];

// commands that build, compile or fetch what a build needs: they show that the code builds, not that it works
const BUILDS: &[&str] = &[
    "make", "gmake", "cmake", "ninja", "meson", "gcc", "g++", "cc", "c++", "clang", "clang++", "tcc", "ld", "ar", "as", "nasm",
    "rustc", "cargo", "go", "javac", "kotlinc", "tsc", "esbuild", "webpack", "vite", "rollup", "npm", "yarn", "pnpm", "bun", "pip",
    "pip3", "pipx", "uv", "poetry", "gradle", "gradlew", "mvn", "dotnet", "swiftc", "swift", "zig", "ghc", "stack", "cabal", "dune",
    "mix", "rebar3", "composer", "bundle", "gem", "luarocks", "autoreconf", "configure", "pkgbuild", "msbuild", "xcodebuild",
];

// the sub-commands or targets of a build tool that run the program or its tests
const RUN_WORDS: &[&str] = &["run", "test", "tests", "check", "start", "serve", "dev", "exec", "bench", "x", "ctest"];

// the command run first in a segment: past VAR=x, and wrappers that run what follows (timeout 5 ./app, xvfb-run ./app)
fn first(seg: &[String]) -> (String, Vec<String>) {
    let mut i = 0;
    while i < seg.len() {
        let w = seg[i].as_str();
        let name = w.rsplit('/').next().unwrap_or(w);
        if w.contains('=') && !w.starts_with('-') && !w.starts_with('.') && !w.starts_with('/') {
            i += 1;
        } else if matches!(name, "sudo" | "nohup" | "time" | "nice" | "stdbuf" | "exec" | "(" | "{" | "!") {
            i += 1;
            while i < seg.len() && seg[i].starts_with('-') {
                i += 1;
            }
        } else if matches!(name, "timeout" | "xvfb-run" | "dbus-run-session" | "strace" | "ltrace" | "valgrind" | "gdb") {
            // their own options, and timeout's length: what is left is the program they run
            i += 1;
            while i < seg.len() && (seg[i].starts_with('-') || (name == "timeout" && seg[i].chars().next().is_some_and(|c| c.is_ascii_digit()))) {
                i += 1;
            }
            return match seg.get(i) {
                Some(w) => (w.rsplit('/').next().unwrap_or(w).to_string(), seg[i + 1..].to_vec()),
                // `timeout 5` with nothing after: a wrapper alone runs nothing
                None => ("true".into(), vec![]),
            };
        } else {
            return (name.to_string(), seg[i + 1..].to_vec());
        }
    }
    ("true".into(), vec![])
}

// Does the command run a program (the project's own, its tests, a script), not only look at files or build them?
// A check made only of `ls`/`file`/a build says nothing about whether the program works when it runs.
pub fn runs_program(cmd: &str) -> bool {
    let lines = crate::tools::write::command_lines(cmd);
    let words = crate::tools::write::words(&lines.join("\n"));
    words
        .split(|w| matches!(w.as_str(), ";" | "&&" | "||" | "|" | "&"))
        .filter(|s| !s.is_empty())
        .any(|seg| {
            // redirects and their targets are not arguments that say what runs
            let seg: Vec<String> = seg.iter().filter(|w| !w.ends_with('>') && !w.ends_with(">>") && !w.ends_with(">|") && !w.ends_with(">&")).cloned().collect();
            let (name, args) = first(&seg);
            if LOOKS.contains(&name.as_str()) {
                return false;
            }
            if BUILDS.contains(&name.as_str()) || name.ends_with("-config") {
                // npm run build / yarn build: a build; npm test / cargo run / make check / go test: a run
                let plain: Vec<&str> = args.iter().map(|a| a.as_str()).filter(|a| !a.starts_with('-')).collect();
                let builds_only = plain.iter().any(|a| matches!(*a, "build" | "compile" | "install" | "ci" | "i" | "add" | "fetch" | "clippy" | "fmt" | "lint"));
                return !builds_only && plain.iter().any(|a| RUN_WORDS.contains(a) || a.starts_with("test") || a.ends_with(":test") || a.ends_with(":run"));
            }
            // python -m py_compile, node --check: they parse the file, they do not run it
            if args.iter().any(|a| matches!(a.as_str(), "py_compile" | "compileall" | "--check" | "-fsyntax-only" | "--version" | "-V" | "--help")) {
                return false;
            }
            true
        })
}

// the segments of a command (between ; && || | &), each as its words without redirects
fn segments(cmd: &str) -> Vec<Vec<String>> {
    let lines = crate::tools::write::command_lines(cmd);
    let words = crate::tools::write::words(&lines.join("\n"));
    words
        .split(|w| matches!(w.as_str(), ";" | "&&" | "||" | "|" | "&"))
        .filter(|s| !s.is_empty())
        .map(|seg| seg.iter().filter(|w| !w.ends_with('>') && !w.ends_with(">>") && !w.ends_with(">|") && !w.ends_with(">&")).cloned().collect())
        .collect()
}

// Does a command install or download a program or a library? The planner only looks at what is here: a real one fetched
// two browsers into the user's /tmp to see a page that `look` shows without them. (what it installs with, for the line)
pub fn installs(cmd: &str) -> Option<String> {
    segments(cmd).iter().find_map(|seg| {
        let (name, args) = first(seg);
        let has = |w: &[&str]| args.iter().filter(|a| !a.starts_with('-')).take(3).any(|a| w.contains(&a.as_str()));
        let yes = match name.as_str() {
            "npm" | "pnpm" | "yarn" | "bun" => has(&["install", "i", "add", "ci"]),
            "npx" | "pnpx" | "bunx" => has(&["install"]),
            "pip" | "pip3" | "pipx" | "uv" | "gem" | "cargo" | "go" | "brew" | "snap" | "flatpak" | "conda" | "playwright" => has(&["install", "add"]),
            "apt" | "apt-get" | "dnf" | "yum" | "zypper" | "apk" => has(&["install", "add"]),
            "pacman" => args.iter().any(|a| a.starts_with("-S") && !a.starts_with("-Ss") && !a.starts_with("-Si")),
            n if n.starts_with("python") => args.windows(3).any(|w| w[0] == "-m" && w[1] == "pip" && w[2] == "install"),
            _ => false,
        };
        yes.then_some(name)
    })
}

// commands that only move around, set up or write: a segment made of these checks nothing
const NOT_CHECKS: &[&str] = &["cd", "pushd", "popd", "export", "set", "unset", "source", ".", "mkdir", "touch", "chmod", "cp", "mv", "rm", "ln", "echo", "printf", "tee", "git", "sleep", "kill", "pkill", "clear"];

// Is the command a step's check: does any part of it look at, test, build or run the work? A command made only of
// git (`git add && git commit`), moving around and writing is not: it exits 0 and shows nothing about the part (a
// worker's step 1 was reported done on its commit).
pub fn is_check(cmd: &str) -> bool {
    segments(cmd).iter().any(|seg| {
        let (name, _) = first(seg);
        !NOT_CHECKS.contains(&name.as_str())
    })
}

// Does it run a program or build the work, not only look at files? What such a check said is not taken back by a later
// look at a file (a build that failed, then a `sed` that exits 0).
pub fn runs_or_builds(cmd: &str) -> bool {
    runs_program(cmd) || segments(cmd).iter().any(|seg| BUILDS.contains(&first(seg).0.as_str()))
}

// Does it run a script written into the command itself (`node -e "..."`, `python3 -c "..."`, `python3 - <<EOF`)? Such a
// check can fail for a mistake of its own, which says nothing of the work.
pub fn inline_script(cmd: &str) -> bool {
    segments(cmd).iter().any(|seg| {
        let (name, args) = first(seg);
        let base = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        let runs = matches!(base, "node" | "nodejs" | "deno" | "bun" | "python" | "pypy" | "ruby" | "perl" | "php" | "lua");
        runs && args.iter().any(|a| matches!(a.as_str(), "-e" | "-c" | "-p" | "-r" | "--eval" | "--print" | "eval" | "-") || a.starts_with("<<"))
    })
}

// Does its exit code 0 show that the part works? It ran a program or its tests, or built the work, and nothing in it
// hides how that ended: a pipe, a later command after `;` or a new line, `||`, `&` and `echo $?` give an exit code of
// their own. Stricter than is_check, for a step that ends on its check alone (a `find` or a `cat` that exits 0 is no
// proof).
pub fn proves(cmd: &str) -> bool {
    let lines = crate::tools::write::command_lines(cmd);
    let words = crate::tools::write::words(&lines.join("\n"));
    let hidden = lines.iter().filter(|l| !l.trim().is_empty()).count() > 1 || cmd.contains("$?") || words.iter().any(|w| matches!(w.as_str(), ";" | "|" | "||" | "&"));
    !hidden && runs_or_builds(cmd)
}

// May a command that is no check have changed a file (a redirect, a copy, a move)? What was checked before it is then
// not known to hold.
pub fn may_change(cmd: &str) -> bool {
    cmd.contains('>') || segments(cmd).iter().any(|seg| matches!(first(seg).0.as_str(), "cp" | "mv" | "rm" | "ln" | "tee" | "touch" | "chmod")) || git_change(cmd).is_some()
}

// Does a command write a file of the work? A redirect to /dev or to a temporary folder and `2>&1` do not: most commands
// that only read have one.
pub fn writes_file(cmd: &str) -> bool {
    let away = |t: &str| t.starts_with('&') || ["/dev/", "/tmp/", "/var/tmp/"].iter().any(|p| t.starts_with(p));
    let words = crate::tools::write::words(&crate::tools::write::command_lines(cmd).join("\n"));
    let redirect = words.iter().enumerate().any(|(i, w)| (w.ends_with('>') || w.ends_with(">|")) && words.get(i + 1).map(|t| !away(t)).unwrap_or(false));
    redirect
        || segments(cmd).iter().any(|seg| {
            let (name, args) = first(seg);
            let last = args.iter().rev().find(|a| !a.starts_with('-')).map(|a| !away(a)).unwrap_or(false);
            match name.as_str() {
                "cp" | "mv" | "ln" | "tee" | "touch" => last,
                "sed" | "perl" => args.iter().any(|a| a.starts_with("-i") || a == "--in-place" || a == "-pi"),
                "patch" => true,
                _ => false,
            }
        })
}

// the git sub-commands that throw work away, move off it or send it out: a step's turn does not run them unless the
// user's request speaks of git. A commit is not one of them: the programmer's rules commit each change on its own
// (it is still never a step's check)
const GIT_CHANGES: &[&str] = &["push", "reset", "rebase", "checkout", "switch", "stash", "merge", "revert", "restore", "clean", "cherry-pick", "am"];

// the first such git sub-command in the command, if any (`git status`, `git diff`, `git log` only look)
pub fn git_change(cmd: &str) -> Option<String> {
    segments(cmd).into_iter().find_map(|seg| {
        let (name, args) = first(&seg);
        if name != "git" {
            return None;
        }
        // past git's own options (-C dir, -c key=value)
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "-C" || a == "-c" {
                it.next();
            } else if !a.starts_with('-') {
                return GIT_CHANGES.contains(&a.as_str()).then(|| format!("git {}", a));
            }
        }
        None
    })
}

#[cfg(test)]
mod install_tests {
    use super::{inline_script, installs};

    #[test]
    fn a_script_in_the_command_is_told_from_a_program() {
        for c in ["cd /p && node -e \"\nconst a = 1;\nthrow a;\n\"", "python3 -c 'import x'", "python3 - <<'EOF'\nprint(1)\nEOF", "timeout 5 node --eval '1'"] {
            assert!(inline_script(c), "{}", c);
        }
        for c in ["node test.js", "python3 -m pytest", "cargo test", "cat a.js", "echo node -e 1", "sh /h/look.sh '/h/a.png' 4 index.html"] {
            assert!(!inline_script(c), "{}", c);
        }
    }

    #[test]
    fn what_installs_is_told_from_what_looks() {
        for c in ["cd /tmp && timeout 60 npm install puppeteer-core 2>&1 | tail -3", "npx @puppeteer/browsers install chrome@stable", "sudo apt-get install -y x", "python3 -m pip install y", "cargo install z", "pacman -S q"] {
            assert!(installs(c).is_some(), "{}", c);
        }
        for c in ["npm ls", "npm run build", "pip list", "cargo build", "grep -n install README.md", "which npm pip", "pacman -Ss q", "echo npm install"] {
            assert_eq!(installs(c), None, "{}", c);
        }
    }
}

#[cfg(test)]
mod check_tests {
    use super::{git_change, is_check, lookup_note, may_change, proves, runs_or_builds, writes_file};

    #[test]
    fn only_an_exit_code_of_the_run_itself_proves_the_part() {
        for c in ["cargo test", "cargo test 2>&1", "cd /p && g++ -o /tmp/t t.cpp && /tmp/t", "timeout 10 ./app --once", "make", "gcc -c a.c -o a.o"] {
            assert!(proves(c), "{}", c);
        }
        assert!(may_change("echo x > a.c") && may_change("cp a b") && may_change("git checkout -- a.c"));
        assert!(!may_change("git status && git log --oneline -3") && !may_change("cd /p && git commit -m x"));
        for c in ["cat a.c", "find . -name a.c", "ls && cat a.c", "./t; echo \"exit=$?\"", "cargo test | tail -3", "./t || true", "./t; ls", "./t\nls", "./app &", "git status"] {
            assert!(!proves(c), "{}", c);
        }
    }

    #[test]
    fn asking_for_several_programs_at_once_is_answered_for_each() {
        let undef = "main.c:(.text+0x1e): undefined reference to `gtk_init'";
        for c in ["cd /p && gcc -Wall $(pkg-config --cflags --libs gtk+-3.0) -o app main.c && ls", "gcc -lm -o a a.c", "gcc -lm a.o"] {
            assert!(super::link_note(c, undef).unwrap().contains("source files first"), "{}", c);
            assert_eq!(super::link_note(c, "error: x"), None);
        }
        for c in ["gcc $(pkg-config --cflags gtk4) main.c -o app $(pkg-config --libs gtk4)", "gcc a.c -lm", "make", "gcc a.c -o a"] {
            assert_eq!(super::link_note(c, undef), None, "{}", c);
        }
        let n = lookup_note("command -v no-such-a no-such-b sh ls 2>/dev/null; echo x").unwrap();
        assert!(n.contains("Of the 4 names asked, installed here: sh, ls."), "{}", n);
        assert!(lookup_note("cd /p && command -v no-such-a no-such-b").unwrap().contains("none of them is installed"));
        for c in ["command -v sh", "command -v sh >/dev/null && ls", "command -v sh || command -v ls", "ls -v a b", "for i in a b; do command -v $i; done"] {
            assert_eq!(lookup_note(c), None, "{}", c);
        }
    }

    #[test]
    fn a_command_that_reads_with_a_redirect_writes_nothing() {
        for c in ["sed -n '1,9p' a.c 2>/dev/null | head", "grep x a.c 2>&1", "ls >/dev/null 2>&1; cat a.c", "cat a.c > /tmp/copy", "git status --short && ls", "cp a.c /tmp/a.c", "grep -n 'a->b' a.c"] {
            assert!(!writes_file(c), "{}", c);
        }
        for c in ["echo x > a.c", "cat <<'E' > b.py\nx\nE", "printf x >> log.txt", "cp a.c b.c", "sed -i 's/a/b/' a.c", "echo x | tee a.txt", "touch a", "cd p && echo x >a.c 2>/dev/null"] {
            assert!(writes_file(c), "{}", c);
        }
        assert!(runs_or_builds("make 2>&1 | tail -3") && runs_or_builds("node t.js; echo $?") && !runs_or_builds("sed -n '1,9p' a.c && grep -n x a.c"));
    }

    #[test]
    fn a_commit_or_a_listing_is_not_a_check() {
        for c in ["cd /p && git add a.html && git commit -m \"step 1\"", "git status", "echo one > a.txt", "mkdir -p src && touch src/a.c"] {
            assert!(!is_check(c), "{}", c);
        }
        for c in ["make", "gcc a.c -o a", "cargo build", "./a", "python3 -m py_compile a.py", "node --check a.js", "npm test", "tidy -e a.html", "grep -q 'id=\"game\"' a.html", "echo one > a.txt && cat a.txt", "exit 3"] {
            assert!(is_check(c), "{}", c);
        }
    }

    #[test]
    fn git_that_changes_the_repository() {
        // a commit is the programmer's rule (each change on its own); throwing work away or pushing is not a step's
        assert_eq!(git_change("cd /p && git add x && git commit -m s"), None);
        assert_eq!(git_change("git checkout -- a.c").as_deref(), Some("git checkout"));
        assert_eq!(git_change("git -C /p push").as_deref(), Some("git push"));
        assert_eq!(git_change("git status && git diff"), None);
        assert_eq!(git_change("ls"), None);
    }
}

#[cfg(test)]
mod runs_tests {
    use super::runs_program;

    #[test]
    fn looking_and_building_are_not_running() {
        for c in ["ls -la build/", "file build/app && ls -l build/app", "cmake -B build && make -C build", "gcc main.c -o app $(pkg-config --cflags gtk+-3.0)", "cargo build --release", "npm run build", "test -x ./app && echo ok", "python3 -m py_compile main.py", "node --check app.js", "cd build; make 2>&1 | tail -20", "timeout 5"] {
            assert!(!runs_program(c), "{}", c);
        }
    }

    #[test]
    fn a_program_its_tests_or_a_script_are_running() {
        for c in ["./app", "timeout 5 ./build/app; echo exit=$?", "xvfb-run -a timeout 5 ./app", "cargo test", "cargo run", "make test", "npm test", "go test ./...", "python3 main.py", "node server.js &", "ctest --output-on-failure", "VAR=1 ./app --once", "cd build && ./app"] {
            assert!(runs_program(c), "{}", c);
        }
    }
}
