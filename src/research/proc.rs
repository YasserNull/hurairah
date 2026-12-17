// Running outside programs (pdftotext, unzip, tar, git) with a time limit and Ctrl+C.
// Output is read on a second thread so a program that prints a lot never blocks on a full pipe.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub fn have(program: &str) -> bool {
    Command::new(program).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
}

// stdout of the program; an error holds the end of stderr. `max` caps what is kept of stdout.
pub fn run(mut cmd: Command, timeout: Duration, max: usize, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start {}: {}", name, e))?;
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let out = thread::spawn(move || {
        let mut v = Vec::new();
        let mut buf = [0u8; 65536];
        loop {
            match so.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if v.len() < max {
                        let take = n.min(max - v.len());
                        v.extend_from_slice(&buf[..take]);
                    }
                }
            }
        }
        v
    });
    let err = thread::spawn(move || {
        let mut v = Vec::new();
        let _ = se.read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    let status = loop {
        if cancel.load(Ordering::Relaxed) || start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out.join();
            let _ = err.join();
            return Err(if cancel.load(Ordering::Relaxed) { "cancelled".into() } else { format!("{} took over {}s", name, timeout.as_secs()) });
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let o = out.join().unwrap_or_default();
    let e = err.join().unwrap_or_default();
    if status.success() {
        Ok(o)
    } else {
        let e = String::from_utf8_lossy(&e);
        let tail: String = e.trim().lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" / ");
        Err(format!("{} failed ({}): {}", name, status, tail))
    }
}
