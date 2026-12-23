// A trace for finding mistakes: one JSON line per event in $HURAIRAH_HOME/debug.log
// (call: a tool call as the model wrote it; tool: what the tool line said; answer: how an answer ended).
// A failed write is not worth stopping for.
use crate::json::Json;
use std::io::Write;

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut t: String = s.chars().take(n).collect();
    t.push_str("…");
    t
}

pub fn log(event: &str, fields: Vec<(&str, Json)>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut kv = vec![("time", Json::Num(now as f64)), ("event", Json::str(event))];
    kv.extend(fields);
    // the line and its end in one write: threads and other hurairah processes write here too, and two writes for a
    // line let another's come between them
    let line = Json::obj(kv).dump() + "\n";
    let dir = crate::session::home();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("debug.log")) {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn text(s: &str) -> Json {
    Json::str(&cut(s, 2000))
}
