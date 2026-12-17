// The research folder on disk: one folder per research, so a long run survives Ctrl+C or a crash
// and nothing big has to stay in memory or in the model's context.
//   task.json      the question, limits, clocks
//   plan.md        sub-questions and what counts as found
//   frontier.jsonl links waiting to be opened, with their scores
//   seen.txt       links already opened
//   sources/NNN/   one folder per source: meta.json, the raw file, text.txt
//   notes.jsonl    facts: exact quote, source, place
//   digest.md      the short form of the notes that goes into the context
//   prints.jsonl   a sample of each source's text, to skip copies of a page already read
//   log.jsonl      every step: time, what, tokens
//   report.md      the result

use crate::json::{self, Json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

// $HURAIRAH_HOME/research, else ~/.hurairah/research (Termux sets HOME too)
pub fn root() -> PathBuf {
    if let Some(h) = std::env::var_os("HURAIRAH_HOME") {
        return PathBuf::from(h).join("research");
    }
    match std::env::var_os("HOME") {
        Some(h) => PathBuf::from(h).join(".hurairah").join("research"),
        None => PathBuf::from(".hurairah").join("research"),
    }
}

// a few words of the question for the folder name; any script's letters are kept (Arabic too)
pub fn slug(q: &str) -> String {
    let mut s = String::new();
    for w in q.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let w: String = w.chars().flat_map(|c| c.to_lowercase()).collect();
        if s.chars().count() + w.chars().count() > 40 {
            break;
        }
        if !s.is_empty() {
            s.push('-');
        }
        s.push_str(&w);
    }
    if s.is_empty() {
        s.push_str("research");
    }
    s
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// UTC "YYYYMMDD-HHMM" without a date library (days to civil date, H. Hinnant's algorithm)
pub fn stamp(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let (h, m) = ((secs % 86400) / 3600, (secs % 3600) / 60);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if mo <= 2 { 1 } else { 0 };
    format!("{:04}{:02}{:02}-{:02}{:02}", y, mo, d, h, m)
}

#[derive(Debug, Clone)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn create(root: &Path, question: &str) -> io::Result<Store> {
        let base = format!("{}-{}", stamp(now_secs()), slug(question));
        let mut dir = root.join(&base);
        let mut n = 2;
        while dir.exists() {
            dir = root.join(format!("{}-{}", base, n));
            n += 1;
        }
        fs::create_dir_all(dir.join("sources"))?;
        Ok(Store { dir })
    }

    pub fn open(dir: &Path) -> io::Result<Store> {
        if !dir.join("task.json").is_file() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is not a research folder", dir.display())));
        }
        Ok(Store { dir: dir.to_path_buf() })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    // write to a temporary file, then rename: a crash leaves the old file or the new one, never half of one
    pub fn write(&self, name: &str, text: &str) -> io::Result<()> {
        let p = self.path(name);
        let tmp = p.with_extension("tmp");
        fs::write(&tmp, text)?;
        fs::rename(tmp, p)
    }

    pub fn read(&self, name: &str) -> io::Result<String> {
        fs::read_to_string(self.path(name))
    }

    pub fn append(&self, name: &str, line: &str) -> io::Result<()> {
        let mut f = OpenOptions::new().create(true).append(true).open(self.path(name))?;
        f.write_all(line.as_bytes())?;
        f.write_all(b"\n")
    }

    pub fn append_json(&self, name: &str, v: &Json) -> io::Result<()> {
        self.append(name, &v.dump())
    }

    // a crash can cut the last line: lines that do not parse are skipped
    pub fn read_jsonl(&self, name: &str) -> Vec<Json> {
        self.read(name)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| json::parse(l).ok())
            .collect()
    }

    pub fn write_jsonl(&self, name: &str, items: &[Json]) -> io::Result<()> {
        let mut s = String::new();
        for v in items {
            s.push_str(&v.dump());
            s.push('\n');
        }
        self.write(name, &s)
    }

    pub fn source_dir(&self, n: usize) -> PathBuf {
        self.dir.join("sources").join(format!("{:03}", n))
    }

    // bytes used by the whole folder (links are not followed)
    pub fn size(&self) -> u64 {
        du(&self.dir)
    }
}

pub fn du(p: &Path) -> u64 {
    let md = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(_) => return 0,
    };
    if md.is_dir() {
        fs::read_dir(p).map(|rd| rd.flatten().map(|e| du(&e.path())).sum()).unwrap_or(0)
    } else {
        md.len()
    }
}

// research folders, newest first (names start with the time stamp)
pub fn list(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(root)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.join("task.json").is_file()).collect())
        .unwrap_or_default();
    v.sort();
    v.reverse();
    v
}
