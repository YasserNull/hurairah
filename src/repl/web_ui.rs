// The web page in the REPL: one chat, two front ends. What the chat writes goes to the page through the hub
// (out() and out_status() tee there); what the page sends comes back into the same loop. On a terminal a
// browser's input becomes the bytes a person would type (a pasted line and Enter, an option's letter,
// Ctrl+C), so every question and the / menu work as they do there; with no terminal it becomes a line, as a
// pipe's would. One input at a time, and a message waits while an answer is running.

use super::*;
use crate::web::{auth::{Auth, Door}, cert, server, tls::Identity};
use std::net::{IpAddr, Ipv4Addr};

// how --web asked for the page
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub port: u16,
    pub plain: bool, // --web-plain: HTTP, not encrypted
    pub door: Door,  // --password, --no-password, or a PIN
}

pub struct Web {
    pub run: server::Running,
    pub urls: Vec<String>,
    pub outside: Vec<Ipv4Addr>, // addresses the certificate cannot cover (not local): HTTPS there fails
    pub pin: String,
    pub door: Door,
    pub fingerprint: Option<String>, // the authority's (None: plain HTTP)
}

// the computer's IPv4 addresses that another device could reach: the one the default route uses, and the
// local ones Linux lists (a phone's hotspot has its own); loopback last
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    // no packet is sent: connect() on UDP only picks the route
    if let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if s.connect("8.8.8.8:80").is_ok() {
            if let Ok(std::net::SocketAddr::V4(a)) = s.local_addr() {
                out.push(*a.ip());
            }
        }
    }
    if let Ok(t) = std::fs::read_to_string("/proc/net/fib_trie") {
        let lines: Vec<&str> = t.lines().collect();
        for w in lines.windows(2) {
            if w[1].contains("/32 host LOCAL") {
                if let Some(ip) = w[0].trim().trim_start_matches("|-- ").parse::<Ipv4Addr>().ok() {
                    if !ip.is_loopback() && !out.contains(&ip) {
                        out.push(ip);
                    }
                }
            }
        }
    }
    out.retain(|ip| !ip.is_unspecified() && !ip.is_link_local());
    out.push(Ipv4Addr::LOCALHOST);
    out
}

pub fn start(plan: &Plan) -> Result<Web, String> {
    let ips = addresses();
    let auth = Arc::new(Mutex::new(Auth::with_door(&plan.door).map_err(|e| format!("random bytes: {}", e))?));
    let pin = auth.lock().map(|a| a.pin().to_string()).unwrap_or_default();
    let (identity, ca, fingerprint) = if plan.plain {
        (None, None, None)
    } else {
        let a = cert::authority(&cert::dir())?;
        let leaf = crate::web::crypto::p256::Key::generate().map_err(|e| format!("random bytes: {}", e))?;
        let leaf_der = cert::make_leaf(&leaf, &a.key, &ips).map_err(|e| format!("random bytes: {}", e))?;
        let fp = cert::fingerprint(&a.cert);
        (Some(Arc::new(Identity { chain: vec![leaf_der, a.cert.clone()], key: leaf })), Some(a.cert), Some(fp))
    };
    let scheme = if plan.plain { "http" } else { "https" };
    let run = server::start(server::Config { bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED), port: plan.port, identity, ca, auth: auth.clone() })?;
    let port = run.addr.port();
    let (shown, outside): (Vec<Ipv4Addr>, Vec<Ipv4Addr>) = ips.iter().partition(|ip| plan.plain || cert::covered(ip));
    let urls = shown.iter().map(|ip| if ip.is_loopback() { format!("{}://localhost:{}", scheme, port) } else { format!("{}://{}:{}", scheme, ip, port) }).collect();
    Ok(Web { run, urls, outside, pin, door: plan.door.clone(), fingerprint })
}

// the lines that tell the user where the page is and how to get in
pub fn lines(w: &Web, plain: bool) -> Vec<String> {
    let mut v = vec![format!("web page: {}", w.urls.join("  "))];
    v.push(match &w.door {
        Door::Pin => format!("PIN for the page: {}", w.pin),
        Door::Password(_) => "password for the page: the one given with --password".to_string(),
        Door::Open => "no password (--no-password): anyone who can reach this address can use this chat and run commands on this computer".to_string(),
    });
    match &w.fingerprint {
        Some(fp) => {
            v.push(format!("certificate authority: {}", fp));
            if let Some(u) = w.urls.first() {
                v.push(format!("first time on a device: install the authority from {}/ca.crt (the page shows how)", u));
            }
        }
        None if plain => v.push("not encrypted (--web-plain): anyone on the network can read it".into()),
        None => {}
    }
    if !w.outside.is_empty() {
        let list: Vec<String> = w.outside.iter().map(|ip| ip.to_string()).collect();
        v.push(format!("not on the certificate (not a local network address): {}", list.join(", ")));
    }
    v
}

// typed into the line editor: clear what is there, paste the text, Enter
fn typed(text: &str) -> Vec<u8> {
    let mut b = vec![0x15];
    b.extend_from_slice(b"\x1b[200~");
    b.extend_from_slice(text.as_bytes());
    b.extend_from_slice(b"\x1b[201~\r");
    b
}

impl Repl {
    // commands that need someone to say yes may ask when a terminal or a web page is there to answer
    pub(super) fn can_ask(&self) -> bool {
        self.tty || self.web.is_some()
    }

    // a question waits for an answer (and not something running)
    pub(super) fn is_question(busy: &Step) -> bool {
        match busy {
            Step::Topic(t) => t.ask.is_some(),
            Step::Confirm(_) | Step::Review(_) | Step::EditNote(_) | Step::FactReview(_) | Step::FactEdit(_) | Step::LearnKind(_) | Step::InitReview(_) | Step::InitAsk(_) | Step::InitCheck(_) | Step::ProbeReview(_) | Step::TopicAgain(_) | Step::TopicRemove(_) | Step::AdviseAsk(_) | Step::AdviseReview(_) | Step::ContinueAsk(_) => true,
            _ => false,
        }
    }

    // the question waiting, for the page: its text, its options (label, what it does, what is sent), and
    // whether an answer can be typed
    pub(super) fn web_ask(&self, busy: &Step) -> Option<(String, Vec<(String, String, String)>, bool)> {
        let o = |l: &str, d: &str, s: &str| (l.to_string(), d.to_string(), s.to_string());
        let yes_no = |q: &str| Some((q.to_string(), vec![o("Yes", "", "y"), o("No", "", "n")], false));
        let from_choice = || {
            self.choice_q.as_ref().map(|(q, rows)| {
                let opts = rows.iter().map(|(n, d)| (n.clone(), d.clone(), n.chars().next().unwrap_or('y').to_ascii_lowercase().to_string())).collect();
                (q.clone(), opts, false)
            })
        };
        match busy {
            Step::Confirm(_) | Step::InitCheck(_) => from_choice(),
            Step::Review(b) => {
                let mut v = vec![o("Yes", "save it", "y"), o("Edit", "change the note first", "e")];
                if b.0.project.is_some() {
                    v.push(o("Project", "save it for this project only", "p"));
                }
                v.push(o("No", "do not save it", "n"));
                Some(("Save this lesson?".into(), v, false))
            }
            Step::FactReview(_) => Some(("Save this fact?".into(), vec![o("Yes", "save it", "y"), o("Edit", "change it first", "e"), o("No", "do not save it", "n")], false)),
            Step::InitReview(_) => Some(("Save AGENTS.md and notes?".into(), vec![o("Yes", "save them", "y"), o("Edit", "keep them as drafts to edit", "e"), o("No", "do not save", "n")], false)),
            Step::EditNote(_) | Step::FactEdit(_) => Some(("Type the new text".into(), vec![], true)),
            Step::InitAsk(_) | Step::ProbeReview(_) => Some(("Type your answer".into(), vec![], true)),
            Step::LearnKind(_) => Some(("A correction, or a topic to learn?".into(), vec![o("Correction", "", "c"), o("Topic", "", "t"), o("No", "neither", "n")], false)),
            Step::TopicAgain(_) => yes_no("Go on in the topic's folder?"),
            Step::TopicRemove(_) => yes_no("Remove the topic and its folder?"),
            Step::Topic(t) if t.ask.is_some() => yes_no("Answer the question above"),
            Step::ContinueAsk(_) => yes_no("The server stopped: go on from where it was?"),
            Step::AdviseReview(_) => yes_no("Send the new prompt?"),
            Step::AdviseAsk(p) => {
                let q = &p.qs[p.idx];
                let opts = q.options.iter().enumerate().map(|(i, t)| {
                    let letter = ((b'A' + i as u8) as char).to_string();
                    let rec = if q.recommended == Some(i) { "recommended" } else { "" };
                    (format!("{} {}", letter, t), rec.to_string(), letter.to_lowercase())
                }).collect();
                Some((q.text.clone(), opts, true))
            }
            _ => None,
        }
    }

    // keep the page's state in step with the loop's: running or not, the question waiting
    pub(super) fn web_sync(&self, busy: &Step) {
        if self.web.is_none() {
            return;
        }
        hub::busy(!matches!(busy, Step::Idle) && !Self::is_question(busy));
        match self.web_ask(busy) {
            Some((q, o, t)) => hub::ask(&q, &o, t),
            None => hub::ask_end(),
        }
    }

    // On a terminal: the next web input as key bytes, when it can be taken now. A message waits while
    // something runs; an option or a stop with nothing to answer or stop is dropped.
    pub(super) fn web_next(&self, busy: &Step, queue: &mut VecDeque<hub::Input>) -> Option<Vec<u8>> {
        loop {
            let front = queue.front()?.clone();
            let idle = matches!(busy, Step::Idle);
            let q = Self::is_question(busy);
            match front {
                hub::Input::Stop => {
                    queue.pop_front();
                    if !idle {
                        return Some(vec![0x03]);
                    }
                }
                hub::Input::Key(k) => {
                    queue.pop_front();
                    if q {
                        return Some(self.answer_bytes(busy, &k));
                    }
                }
                hub::Input::Line(l) => {
                    if idle {
                        queue.pop_front();
                        return Some(typed(&l));
                    }
                    if q {
                        queue.pop_front();
                        return Some(self.answer_bytes(busy, &l));
                    }
                    return None;
                }
            }
        }
    }

    // an answer to the question waiting, as a terminal would send it
    fn answer_bytes(&self, busy: &Step, a: &str) -> Vec<u8> {
        let t = a.trim();
        match busy {
            Step::EditNote(_) | Step::FactEdit(_) | Step::InitAsk(_) | Step::ProbeReview(_) => typed(a),
            Step::AdviseAsk(p) => {
                let n = p.qs[p.idx].options.len();
                let mut c = t.chars();
                if let (Some(ch), None) = (c.next(), c.next()) {
                    let i = (ch.to_ascii_uppercase() as usize).wrapping_sub('A' as usize);
                    if i < n {
                        return vec![ch.to_ascii_lowercase() as u8];
                    }
                }
                if t.is_empty() {
                    return vec![b'\r'];
                }
                // the last row, "Your answer:", takes typed text
                let mut b = if self.pick == n { Vec::new() } else { b"y".to_vec() };
                b.extend_from_slice(b"\x1b[200~");
                b.extend_from_slice(t.as_bytes());
                b.extend_from_slice(b"\x1b[201~\r");
                b
            }
            _ => match t.chars().next() {
                Some(c) => c.to_ascii_lowercase().to_string().into_bytes(),
                None => vec![b'\r'],
            },
        }
    }

    // --web: start the page when the loop starts; the input comes back through `tx`
    pub(super) fn web_begin(&mut self, tx: &Sender<Ev>) {
        self.web_tx = Some(tx.clone());
        if let Some(plan) = self.web_plan.clone() {
            self.web_on(&plan);
        }
    }

    pub(super) fn web_on(&mut self, plan: &Plan) {
        let (d, r) = (self.c(DIM), self.c(RESET));
        if let Some(w) = &self.web {
            for l in lines(w, plan.plain) {
                out(&format!("{}{}{}\n", d, l, r));
            }
            return;
        }
        match start(plan) {
            Ok(w) => {
                if let Some(tx) = self.web_tx.clone() {
                    let tx = Mutex::new(tx);
                    hub::set_sink(Box::new(move |i| {
                        if let Ok(t) = tx.lock() {
                            let _ = t.send(Ev::Web(i));
                        }
                    }));
                }
                hub::set_info(Json::obj(vec![
                    ("model", Json::str(&self.model.id)),
                    ("host", Json::str(&self.ep.host())),
                    ("ctx", self.model.ctx.map(|c| Json::Num(c as f64)).unwrap_or(Json::Null)),
                ]));
                let items = menu("/", &self.model.efforts, self.effort.as_deref(), self.show_thinking);
                hub::set_menu(Json::Arr(items.iter().filter(|i| i.enabled).map(|i| Json::obj(vec![("text", Json::str(&i.text)), ("desc", Json::str(&i.desc)), ("submit", Json::Bool(i.submit))])).collect()));
                for l in lines(&w, plan.plain) {
                    out(&format!("{}{}{}\n", d, l, r));
                }
                self.web = Some(w);
            }
            Err(e) => out(&format!("{}web page not started: {}{}\n", d, e, r)),
        }
    }

    pub(super) fn web_off(&mut self) {
        let (d, r) = (self.c(DIM), self.c(RESET));
        match self.web.take() {
            Some(w) => {
                w.run.stop();
                hub::reset();
                out(&format!("{}web page stopped{}\n", d, r));
            }
            None => out(&format!("{}the web page is not running{}\n", d, r)),
        }
    }
}
