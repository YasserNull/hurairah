// Downloads go through curl: Rust's standard library has no TLS and the project takes no crates.
// curl writes straight to a file on disk, so a 500-page book never sits in memory.
// While it runs we watch three things every 100ms: Ctrl+C, the file size (a server can lie
// about the length or send none) and curl's own end. Each host gets at most one request a second.

use super::url;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) hurairah/0.1";

#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub status: u16,
    pub ctype: String, // lower case, parameters dropped: "text/html"
    pub url: String,   // after redirects
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Debug, PartialEq)]
pub enum FetchError {
    Cancelled,
    TooBig,
    Failed(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            FetchError::Cancelled => write!(f, "cancelled"),
            FetchError::TooBig => write!(f, "file is over the size limit"),
            FetchError::Failed(e) => write!(f, "{}", e),
        }
    }
}

pub struct Fetcher {
    pub curl: String,
    pub gap: Duration,
    last: HashMap<String, Instant>,
}

impl Default for Fetcher {
    fn default() -> Self {
        Fetcher { curl: "curl".to_string(), gap: Duration::from_secs(1), last: HashMap::new() }
    }
}

// true when curl can be started at all
pub fn have(program: &str) -> bool {
    Command::new(program).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

impl Fetcher {
    pub fn with_gap(gap: Duration) -> Fetcher {
        Fetcher { gap, ..Default::default() }
    }

    // wait until this host was last asked at least `gap` ago; Ctrl+C still works while waiting
    fn pace(&mut self, host: &str, cancel: &AtomicBool) -> Result<(), FetchError> {
        if let Some(t) = self.last.get(host) {
            while t.elapsed() < self.gap {
                if cancel.load(Ordering::Relaxed) {
                    return Err(FetchError::Cancelled);
                }
                thread::sleep(Duration::from_millis(50).min(self.gap - t.elapsed().min(self.gap)));
            }
        }
        self.last.insert(host.to_string(), Instant::now());
        Ok(())
    }

    pub fn get(&mut self, link: &str, dest: &Path, max: u64, timeout: u64, headers: &[&str], cancel: &AtomicBool) -> Result<Fetched, FetchError> {
        let u = url::parse(link).ok_or_else(|| FetchError::Failed(format!("not an http(s) address: {}", link)))?;
        self.pace(u.hostname(), cancel)?;
        if let Some(d) = dest.parent() {
            fs::create_dir_all(d).map_err(|e| FetchError::Failed(e.to_string()))?;
        }
        let mut cmd = Command::new(&self.curl);
        cmd.args(["-sS", "-L", "--max-redirs", "5", "--proto", "=http,https", "--proto-redir", "=http,https"])
            .args(["--connect-timeout", "20", "--max-time", &timeout.to_string(), "--max-filesize", &max.to_string()])
            .args(["-A", UA, "--compressed", "-w", "%{http_code}\t%{content_type}\t%{url_effective}"])
            .arg("-o")
            .arg(dest);
        for h in headers {
            cmd.args(["-H", h]);
        }
        cmd.args(["--url", &u.to_string()]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| FetchError::Failed(format!("cannot start {}: {}", self.curl, e)))?;
        let stop = |child: &mut std::process::Child, e: FetchError| {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(dest);
            Err(e)
        };
        let status = loop {
            if cancel.load(Ordering::Relaxed) {
                return stop(&mut child, FetchError::Cancelled);
            }
            if fs::metadata(dest).map(|m| m.len() > max).unwrap_or(false) {
                return stop(&mut child, FetchError::TooBig);
            }
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) => thread::sleep(Duration::from_millis(100)),
                Err(e) => return stop(&mut child, FetchError::Failed(e.to_string())),
            }
        };
        let mut out = String::new();
        let mut err = String::new();
        if let Some(mut o) = child.stdout.take() {
            let _ = o.read_to_string(&mut out);
        }
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        match status.code() {
            Some(0) => {}
            Some(63) => {
                let _ = fs::remove_file(dest);
                return Err(FetchError::TooBig);
            }
            Some(28) => {
                let _ = fs::remove_file(dest);
                return Err(FetchError::Failed(format!("timed out after {}s", timeout)));
            }
            _ => {
                let _ = fs::remove_file(dest);
                let e = err.trim().trim_start_matches("curl: ").to_string();
                return Err(FetchError::Failed(if e.is_empty() { format!("curl failed ({})", status) } else { e }));
            }
        }
        let mut parts = out.splitn(3, '\t');
        let code = parts.next().unwrap_or("").trim().parse().unwrap_or(0);
        let ctype = parts.next().unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let final_url = parts.next().unwrap_or("").trim().to_string();
        let size = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        Ok(Fetched { status: code, ctype, url: if final_url.is_empty() { u.to_string() } else { final_url }, path: dest.to_path_buf(), size })
    }
}
