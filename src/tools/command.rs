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

// lines of one command past which it is a whole file written at once (the parts asked for are ~150 lines)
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

// the note itself (the write tool gives it too, for a long part)
pub fn parts_text(lines: usize) -> String {
    format!(
        "(That was {} lines at once. Write a new file in parts: one write call for each part of at most about 150 lines (the first part, then the next ones with append true), and check each part before you write the next. A file that exists is changed with the edit tool.)",
        lines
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
