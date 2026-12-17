// Reading long texts: only the parts that match the question go to the model, a source that gives
// nothing twice in a row is left, and a text's map marks the sections that match.
use hurairah::json::{self, Json};
use hurairah::research::fetch::{FetchError, Fetched};
use hurairah::research::run::{Config, Event, Run, Web};
use hurairah::research::search::{Backend, Hit};
use hurairah::research::steps::{Brain, Reply};
use hurairah::research::store::Store;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const KEY: &str = "When the owner goes out of scope, the value will be dropped.";

struct OnePage {
    ctype: &'static str,
    body: String,
}

impl Web for OnePage {
    fn search(&mut self, _b: &Backend, _q: &str, _tmp: &Path, _c: &AtomicBool) -> Result<Vec<Hit>, String> {
        Ok(vec![Hit { url: "https://doc.example/long".into(), title: "Long".into(), snippet: "".into(), from: "test" }])
    }
    fn fetch(&mut self, url: &str, dest: &Path, _max: u64, _c: &AtomicBool) -> Result<Fetched, FetchError> {
        fs::write(dest, &self.body).unwrap();
        Ok(Fetched { status: 200, ctype: self.ctype.into(), url: url.into(), path: dest.into(), size: self.body.len() as u64 })
    }
    fn clone_repo(&mut self, _url: &str, _dest: &Path, _c: &AtomicBool) -> Result<(), String> {
        Err("no".into())
    }
}

#[derive(Default)]
struct Reader {
    pieces: Vec<String>, // what each extract step was given
    maps: Vec<String>,   // what each choose step was given
}

fn reply(v: &str) -> Result<Reply, String> {
    Ok(Reply { value: json::parse(v).unwrap(), prompt_tokens: None, cached: None, bytes: 0 })
}

impl Brain for Reader {
    fn ask(&mut self, name: &str, _s: &str, user: &str, _schema: &Json, _c: &Arc<AtomicBool>) -> Result<Reply, String> {
        match name {
            "plan" => reply(r#"{"goal":"what dropping does","done_when":"what happens at scope end","size":"normal","aims":[],"steps":[{"do":"search","what":"scope end","priority":"high","queries":[{"q":"owner scope","source":"web"}]}]}"#),
            "rank" => reply(r#"{"scores":[{"n":1,"score":8}]}"#),
            "choose" => {
                let map = user.split("MAP:\n").nth(1).unwrap_or("").to_string();
                self.maps.push(map.clone());
                // the first section that matches and is not read yet
                for l in map.lines() {
                    if l.contains("[matches]") && !l.contains("(read)") {
                        let n = l.split('.').next().unwrap();
                        return reply(&format!(r#"{{"action":"section","n":{}}}"#, n));
                    }
                }
                reply(r#"{"action":"leave"}"#)
            }
            "extract" => {
                let piece = user.split("PIECE:\n<<<\n").nth(1).unwrap_or("").split("\n>>>").next().unwrap_or("").to_string();
                let fact = if piece.contains(KEY) { format!(r#"{{"quote":"{}","note":"dropped"}}"#, KEY) } else { String::new() };
                self.pieces.push(piece);
                reply(&format!(r#"{{"facts":[{}],"links":[],"keep_reading":true}}"#, fact))
            }
            "answer" => {
                if user.contains("[1]") {
                    reply(r#"{"found":true,"answer":"It is dropped [1].","cites":[1],"missing":""}"#)
                } else {
                    reply(r#"{"found":false,"answer":"","cites":[],"missing":"scope end"}"#)
                }
            }
            "verify" => reply(r#"{"supported":true,"problem":""}"#),
            "review" => reply(r#"{"result":"read","done":true,"keywords":[],"add":[],"drop":[],"next":"","answer_now":true}"#),
            "queries" => reply(r#"{"queries":[]}"#),
            "compact" => reply(r#"{"notes":"short"}"#),
            _ => Err(format!("unexpected step {}", name)),
        }
    }
}

fn run(name: &str, ctype: &'static str, body: String) -> (Reader, Vec<String>, bool) {
    let r = std::env::temp_dir().join(format!("hurairah-read-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&r);
    let st = Store::create(&r, name).unwrap();
    let mut b = Reader::default();
    let mut w = OnePage { ctype, body };
    let mut tools = Vec::new();
    let mut on = |e: Event| {
        if let Event::Tool(t) = e {
            tools.push(t)
        }
    };
    let cfg = Config::new("What happens when the owner goes out of scope in Rust?", Some(8192));
    let found = Run::new(cfg, st, &mut b, &mut w, &mut on, Arc::new(AtomicBool::new(false))).run().found;
    let _ = fs::remove_dir_all::<PathBuf>(r);
    (b, tools, found)
}

// sentences about something else, each its own line, none sharing a word with the question
fn filler(n: usize) -> String {
    let topics = ["gardening", "tomatoes", "weather", "painting", "fishing", "cooking", "music", "travel"];
    (0..n).map(|i| format!("This line talks about {} and {} on a quiet afternoon.\n", topics[i % 8], topics[(i / 8) % 8])).collect()
}

#[test]
fn only_the_matching_part_is_read() {
    let body = format!("{}{}\n{}", filler(200), KEY, filler(200));
    assert!(body.len() > 20_000);
    let (b, tools, found) = run("best", "text/plain", body);
    assert!(found);
    assert_eq!(b.pieces.len(), 1, "{:?}", tools);
    assert!(b.pieces[0].contains(KEY));
    assert!(b.pieces[0].len() < 2000, "{}", b.pieces[0].len());
    assert!(tools.iter().any(|t| t.starts_with("Read \"") && t.contains("lines ") && t.ends_with("+1 note")), "{:?}", tools);
}

#[test]
fn a_source_that_gives_nothing_twice_is_left() {
    // every line matches a little ("owner"), none answers
    let body: String = (0..300).map(|i| format!("The owner of garden {} waters the tomatoes every morning.\n", i)).collect();
    let (b, tools, found) = run("dry", "text/plain", body);
    assert!(!found);
    assert_eq!(b.pieces.len(), 2, "{:?}", tools);
    assert!(tools.iter().any(|t| t.starts_with("Left \"") && t.ends_with("two reads in a row gave nothing new")), "{:?}", tools);
}

#[test]
fn the_map_marks_matching_sections() {
    let sec = |h: &str, p: &str| format!("<h2>{}</h2><p>{}</p>\n", h, p);
    let long = |s: &str| s.repeat(40);
    let body = format!(
        "<html><head><title>Book</title></head><body>{}{}{}{}</body></html>",
        sec("Gardening", &long("Tomatoes like the sun and water in the morning. ")),
        sec("Painting", &long("Brushes and colours make a picture on the wall. ")),
        sec("Dropping values", &format!("{} {}", long("Memory is given back to the system here. "), KEY)),
        sec("Fishing", &long("A quiet lake and a long line catch a fish. ")),
    );
    let (b, _tools, found) = run("map", "text/html", body);
    assert!(found);
    let map = &b.maps[0];
    let line = |w: &str| map.lines().find(|l| l.contains(w)).unwrap().to_string();
    assert!(line("Dropping values").contains("[matches]"), "{}", map);
    assert!(!line("Gardening").contains("[matches]"), "{}", map);
    // the section chosen is the one read, and only it; then the map shows it as read
    assert_eq!(b.pieces.len(), 1);
    assert!(b.maps.len() >= 2, "{:?}", b.maps);
    assert!(b.maps[1].lines().find(|l| l.contains("Dropping values")).unwrap().contains("(read)"));
    assert!(b.pieces[0].contains(KEY) && !b.pieces[0].contains("Tomatoes"));
}
