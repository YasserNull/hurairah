// The command tool: `sh -c` in the folder hurairah started in, stdin closed, a time limit, Ctrl+C.
// The program runs in its own process group, so stopping it stops what it started too.
// Output (stdout and stderr together) is kept as its first and last 4 KB.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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

fn kill_group(pid: u32, sig: &str) {
    let _ = Command::new("kill").args([sig, "--", &format!("-{}", pid)]).stdout(Stdio::null()).stderr(Stdio::null()).status();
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
    let reader = thread::spawn(move || {
        // head: the first KEEP bytes; tail: the last KEEP; total: all of it
        let (mut head, mut tail, mut total) = (Vec::new(), Vec::new(), 0usize);
        let mut buf = [0u8; 16384];
        loop {
            match so.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    total += n;
                    let mut b = &buf[..n];
                    if head.len() < KEEP {
                        let take = b.len().min(KEEP - head.len());
                        head.extend_from_slice(&b[..take]);
                        b = &b[take..];
                    }
                    tail.extend_from_slice(b);
                    if tail.len() > 2 * KEEP {
                        tail.drain(..tail.len() - KEEP);
                    }
                }
            }
        }
        (head, tail, total)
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
                kill_group(pid, "-TERM");
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(1) {
                    if let Ok(Some(_)) = child.try_wait() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                kill_group(pid, "-KILL");
            }
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    };
    // a program left in the background could keep the pipe open: the group is gone, so this ends
    let (head, tail, total) = reader.join().unwrap_or_default();
    let mut out = String::from_utf8_lossy(&head).into_owned();
    if total > head.len() {
        let keep = if tail.len() > KEEP { &tail[tail.len() - KEEP..] } else { &tail[..] };
        let skipped = total - head.len() - keep.len();
        if skipped > 0 {
            out.push_str(&format!("\n[... {} bytes left out ...]\n", skipped));
        }
        out.push_str(&String::from_utf8_lossy(keep));
    }
    Ok(Ran { output: out, code: if stopped.is_some() { None } else { status.code() }, secs: start.elapsed().as_secs_f64(), stopped })
}
