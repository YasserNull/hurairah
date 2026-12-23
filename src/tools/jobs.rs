// Background jobs: a command that does not end on its own (a dev server, a watcher) started with the command
// tool's background flag. It runs in its own process group; its output is kept (the last KEEP_JOB bytes) and
// read with the job tool, which also stops it. Every job is stopped when the model's answer to the message
// ends, and at the latest after MAX_JOB, so nothing is left running once the model is done.

use super::command::stop_group;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const KEEP_JOB: usize = 65536; // output kept per job
pub const READ_MAX: usize = 4096; // given back by one read
pub const MAX_JOB: Duration = Duration::from_secs(600);
pub const READ_WAIT: Duration = Duration::from_secs(10); // how long a read of a job that runs waits for something new
pub const FIRST_WAIT: Duration = Duration::from_secs(3); // how long a start waits for the first output

#[derive(Default)]
struct Buf {
    text: Vec<u8>,
    dropped: usize, // bytes cut off the front
    read: usize,    // bytes given back so far (counted from the very start)
}

pub struct Job {
    pub id: usize,
    pub cmd: String,
    pid: u32,
    child: Child,
    buf: Arc<Mutex<Buf>>,
    started: Instant,
    pub code: Option<Option<i32>>, // Some once it ended (None inside: by a signal)
    told: bool, // a read said that it ended
}

#[derive(Default)]
pub struct Jobs {
    pub list: Vec<Job>,
    next: usize,
}

impl Job {
    fn poll(&mut self) {
        if self.code.is_none() {
            if let Ok(Some(s)) = self.child.try_wait() {
                self.code = Some(s.code());
            } else if self.started.elapsed() > MAX_JOB {
                self.stop();
            }
        }
    }

    pub fn running(&mut self) -> bool {
        self.poll();
        self.code.is_none()
    }

    fn state(&mut self) -> String {
        self.poll();
        match self.code {
            None => format!("running for {:.0}s", self.started.elapsed().as_secs_f64()),
            Some(Some(c)) => format!("ended with exit code {}", c),
            Some(None) => "ended (stopped)".to_string(),
        }
    }

    fn unread(&self) -> bool {
        let b = self.buf.lock().unwrap();
        b.read < b.dropped + b.text.len()
    }

    // the output since the last read (its end, past READ_MAX)
    fn take_new(&mut self) -> String {
        let mut b = self.buf.lock().unwrap();
        let total = b.dropped + b.text.len();
        let from = b.read.max(b.dropped) - b.dropped;
        let new = &b.text[from..];
        let mut s = String::new();
        if b.read < b.dropped {
            s.push_str(&format!("[... {} bytes left out ...]\n", b.dropped - b.read));
        }
        if new.len() > READ_MAX {
            s.push_str(&format!("[... {} bytes left out ...]\n", new.len() - READ_MAX));
            s.push_str(&String::from_utf8_lossy(&new[new.len() - READ_MAX..]));
        } else {
            s.push_str(&String::from_utf8_lossy(new));
        }
        b.read = total;
        s
    }

    fn stop(&mut self) {
        stop_group(self.pid);
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(2) {
            if let Ok(Some(s)) = self.child.try_wait() {
                self.code = Some(s.code());
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.code = Some(None);
    }
}

impl Jobs {
    // starts a job; waits up to FIRST_WAIT (less when it ends sooner) and gives back its id and first output
    pub fn start(&mut self, cmd: &str) -> Result<(usize, String), String> {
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
        let buf = Arc::new(Mutex::new(Buf::default()));
        let b2 = buf.clone();
        thread::spawn(move || {
            let mut chunk = [0u8; 16384];
            loop {
                match so.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut b = b2.lock().unwrap();
                        b.text.extend_from_slice(&chunk[..n]);
                        if b.text.len() > KEEP_JOB {
                            let cut = b.text.len() - KEEP_JOB;
                            b.text.drain(..cut);
                            b.dropped += cut;
                        }
                    }
                }
            }
        });
        self.next += 1;
        let id = self.next;
        let mut job = Job { id, cmd: cmd.to_string(), pid, child, buf, started: Instant::now(), code: None, told: false };
        let t = Instant::now();
        while t.elapsed() < FIRST_WAIT && job.running() {
            thread::sleep(Duration::from_millis(50));
        }
        let text = format!("job {} started: {}\n{}\noutput so far:\n{}", id, cmd, job.state(), job.take_new());
        self.list.push(job);
        Ok((id, text))
    }

    // Can a read of this job say something the last one did not: it runs, it ended since, or it has output not read yet?
    // Such a read is no repeat of the one before it, though the call is the same.
    pub fn news(&mut self, id: usize) -> bool {
        self.list.iter_mut().find(|j| j.id == id).map(|j| j.running() || !j.told || j.unread()).unwrap_or(false)
    }

    // it has nothing to say yet: it runs, and there is no output since the last read
    pub fn quiet(&mut self, id: usize) -> bool {
        self.list.iter_mut().find(|j| j.id == id).map(|j| j.running() && !j.unread()).unwrap_or(false)
    }

    pub fn read(&mut self, id: usize) -> String {
        match self.list.iter_mut().find(|j| j.id == id) {
            Some(j) => {
                let st = j.state();
                j.told = j.code.is_some();
                let new = j.take_new();
                format!("job {} ({}): {}\nnew output:\n{}", id, j.cmd, st, if new.trim().is_empty() { "(none)".to_string() } else { new })
            }
            None => self.unknown(id),
        }
    }

    pub fn stop(&mut self, id: usize) -> String {
        match self.list.iter().position(|j| j.id == id) {
            Some(i) => {
                let mut j = self.list.remove(i);
                if j.running() {
                    j.stop();
                }
                let new = j.take_new();
                format!("job {} stopped ({})\nlast output:\n{}", id, j.cmd, if new.trim().is_empty() { "(none)".to_string() } else { new })
            }
            None => self.unknown(id),
        }
    }

    pub fn list_text(&mut self) -> String {
        if self.list.is_empty() {
            return "no jobs".into();
        }
        self.list
            .iter_mut()
            .map(|j| {
                let st = j.state();
                format!("job {}: {} ({})", j.id, j.cmd, st)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn unknown(&self, id: usize) -> String {
        let ids: Vec<String> = self.list.iter().map(|j| j.id.to_string()).collect();
        format!("there is no job {} (jobs: {})", id, if ids.is_empty() { "none".to_string() } else { ids.join(", ") })
    }

    // every job stopped (the answer ended, or hurairah quits): the commands of the ones that were still running
    pub fn stop_all(&mut self) -> Vec<String> {
        let mut was = Vec::new();
        for mut j in self.list.drain(..) {
            if j.running() {
                j.stop();
                was.push(j.cmd.clone());
            }
        }
        was
    }
}
