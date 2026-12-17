// The research to-do list. The model writes it at the start (a goal, smaller aims and steps, with
// sub-steps) and changes it after every step; code keeps it in bounds, picks what runs next and keeps
// it on disk. Nothing in here knows about any topic: what to search, collect or check is the model's.
//
// Steps have ids like "2" and "2.1": two levels at most. A step is open, doing, done or dropped.
// A step runs before its sub-steps, and is closed once they are.

use super::steps::Query;
use crate::json::Json;

pub const KINDS: [&str; 6] = ["search", "read", "collect", "verify", "compare", "answer"];
pub const MAX_OPEN: usize = 12;
pub const MAX_KEYWORDS: usize = 20;

// how big the research is, and what that may spend
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Size {
    Quick,
    Normal,
    Deep,
}

impl Size {
    pub fn named(s: &str) -> Option<Size> {
        match s.trim() {
            "quick" => Some(Size::Quick),
            "normal" => Some(Size::Normal),
            "deep" => Some(Size::Deep),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Size::Quick => "quick",
            Size::Normal => "normal",
            Size::Deep => "deep",
        }
    }
    // steps run, sources opened, minutes with no new fact
    pub fn budget(self) -> (usize, usize, u64) {
        match self {
            Size::Quick => (3, 3, 5),
            Size::Normal => (10, 15, 20),
            Size::Deep => (40, 80, 60),
        }
    }
    // sources a search step may open: even a quick question reads one or two
    pub fn reads(self) -> usize {
        match self {
            Size::Quick => 2,
            Size::Normal => 3,
            Size::Deep => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Open,
    Doing,
    Done,
    Dropped,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Doing => "doing",
            Status::Done => "done",
            Status::Dropped => "dropped",
        }
    }
    fn named(s: &str) -> Status {
        match s {
            "doing" => Status::Doing,
            "done" => Status::Done,
            "dropped" => Status::Dropped,
            _ => Status::Open,
        }
    }
    fn mark(self) -> &'static str {
        match self {
            Status::Open => "○",
            Status::Doing => "✱",
            Status::Done => "✓",
            Status::Dropped => "✗",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub id: String,
    pub kind: String,
    pub what: String,
    pub aim: String,
    pub priority: u8, // 1 high, 2 normal, 3 low
    pub status: Status,
    pub result: String,
    pub queries: Vec<Query>,
    pub runs: usize, // times it ran; code closes a step that ran twice without being marked done
}

impl Step {
    pub fn level(&self) -> usize {
        self.id.matches('.').count() + 1
    }
    pub fn parent(&self) -> Option<&str> {
        self.id.rfind('.').map(|i| &self.id[..i])
    }
    pub fn closed(&self) -> bool {
        matches!(self.status, Status::Done | Status::Dropped)
    }
    // "2.1 search: names of the projects"
    pub fn title(&self) -> String {
        format!("{} {}: {}", self.id, self.kind, self.what)
    }
    // a step just added, as printed under the one that added it
    pub fn added_line(&self) -> String {
        format!("{}+ {}", "  ".repeat(self.level() - 1), self.title())
    }
    // the line in the terminal and in Todo.md
    pub fn line(&self) -> String {
        let pad = "  ".repeat(self.level() - 1);
        let mut l = format!("{}{} {}", pad, self.status.mark(), self.title());
        if self.status == Status::Done && !self.result.is_empty() {
            l.push_str(&format!(" · {}", cut(&self.result, 100)));
        }
        l
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Todo {
    pub goal: String,
    pub done_when: String,
    pub size: Size,
    pub raised: bool, // the size was raised once already
    pub aims: Vec<String>,
    pub steps: Vec<Step>, // in id order: 1, 1.1, 1.2, 2, ...
    pub keywords: Vec<String>,
    pub notices: Vec<String>, // what the model noticed along the way, "2.1: ..."; the last few go to the model
}

impl Default for Todo {
    fn default() -> Todo {
        Todo { goal: String::new(), done_when: String::new(), size: Size::Normal, raised: false, aims: Vec::new(), steps: Vec::new(), keywords: Vec::new(), notices: Vec::new() }
    }
}

// one step as the model writes it, in the plan or in a review's "add"
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewStep {
    pub kind: String,
    pub what: String,
    pub aim: String,
    pub priority: u8,
    pub queries: Vec<Query>,
    pub sub: Vec<NewStep>,
}

// what the model says after a step ran
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Review {
    pub result: String,
    pub done: bool,
    pub keywords: Vec<String>,
    pub add: Vec<(String, NewStep)>, // under which step ("" for the top), the step
    pub drop: Vec<String>,
    pub next: String,
    pub answer_now: bool,
    pub size: Option<Size>, // a bigger size, if the step showed the question is bigger than planned
    pub why: String,
    pub notice: String, // something worth remembering that is not a fact for the answer
}

// what a review changed, for the lines printed and the log
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Change {
    pub closed: Vec<String>,  // ids now done
    pub added: Vec<String>,   // ids added
    pub dropped: Vec<String>, // ids dropped
    pub raised: Option<String>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.closed.is_empty() && self.added.is_empty() && self.dropped.is_empty() && self.raised.is_none()
    }
}

pub fn kind_of(s: &str) -> String {
    let k = s.trim().to_lowercase();
    if KINDS.contains(&k.as_str()) {
        k
    } else {
        "search".into()
    }
}

pub fn priority_of(s: &str) -> u8 {
    match s.trim() {
        "high" => 1,
        "low" => 3,
        _ => 2,
    }
}

fn priority_name(p: u8) -> &'static str {
    match p {
        1 => "high",
        3 => "low",
        _ => "normal",
    }
}

fn cut(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        s
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Todo {
    // the list as the model planned it, kept in bounds; an answer step is added at the end if missing
    pub fn new(goal: &str, done_when: &str, size: Option<Size>, aims: Vec<String>, steps: Vec<NewStep>) -> Todo {
        let mut t = Todo { goal: goal.trim().to_string(), done_when: done_when.trim().to_string(), size: size.unwrap_or(Size::Normal), aims, ..Todo::default() };
        for s in steps {
            t.add("", s);
        }
        t.ensure_answer();
        t
    }

    // the plan when the model could not write one: search the question, then answer
    pub fn fallback(question: &str) -> Todo {
        let s = NewStep { kind: "search".into(), what: question.trim().to_string(), priority: 1, queries: vec![Query { q: question.trim().to_string(), source: "web".into() }], ..NewStep::default() };
        Todo::new("", "a direct answer to the question", Some(Size::Normal), Vec::new(), vec![s])
    }

    // where a step stands in the list, for the status line: "2.1 of 7"
    pub fn place(&self, id: &str) -> String {
        format!("{} of {}", id, self.steps.iter().filter(|s| s.status != Status::Dropped).count())
    }

    pub fn open_count(&self) -> usize {
        self.steps.iter().filter(|s| !s.closed()).count()
    }

    pub fn get(&self, id: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.id == id)
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.steps.iter().position(|s| s.id == id)
    }

    fn children(&self, id: &str) -> impl Iterator<Item = &Step> {
        let id = id.to_string();
        self.steps.iter().filter(move |s| s.parent() == Some(id.as_str()))
    }

    fn ensure_answer(&mut self) {
        if !self.steps.iter().any(|s| s.kind == "answer" && s.level() == 1 && !s.closed()) {
            let s = NewStep { kind: "answer".into(), what: "answer the question from the notes".into(), priority: 3, ..NewStep::default() };
            // past the open-step limit too: there is always a way to end
            self.push("", s, true);
        }
    }

    // adds a step and its sub-steps; returns the ids added. Under a step that is closed or not there,
    // it goes to the top; below the second level, it goes beside its parent.
    pub fn add(&mut self, under: &str, s: NewStep) -> Vec<String> {
        let mut under = under.trim().to_string();
        match self.get(&under) {
            Some(p) if !p.closed() && p.level() < 2 => {}
            Some(p) if !p.closed() => under = p.parent().unwrap_or("").to_string(),
            _ => under.clear(),
        }
        let subs = s.sub.clone();
        let mut ids = Vec::new();
        if let Some(id) = self.push(&under, s, false) {
            ids.push(id.clone());
            if under.is_empty() {
                for c in subs {
                    if let Some(cid) = self.push(&id, c, false) {
                        ids.push(cid);
                    }
                }
            }
        }
        ids
    }

    fn push(&mut self, under: &str, s: NewStep, force: bool) -> Option<String> {
        let what = s.what.trim().to_string();
        if what.is_empty() || (!force && self.open_count() >= MAX_OPEN) {
            return None;
        }
        // the same step twice: once is enough
        if self.steps.iter().any(|x| !x.closed() && x.kind == kind_of(&s.kind) && norm(&x.what) == norm(&what)) {
            return None;
        }
        let next = |t: &Todo, under: &str| -> usize {
            t.steps.iter().filter(|x| x.parent().unwrap_or("") == under).map(|x| parts(&x.id).last().copied().unwrap_or(0)).max().unwrap_or(0) + 1
        };
        let mut id = if under.is_empty() { next(self, "").to_string() } else { format!("{}.{}", under, next(self, under)) };
        // the answer step stays last: a new top step takes its number and it moves one down
        if under.is_empty() && kind_of(&s.kind) != "answer" {
            if let Some(a) = self.steps.iter().find(|x| x.kind == "answer" && x.level() == 1 && !x.closed()).map(|x| x.id.clone()) {
                let moved = (parts(&a)[0] + 1).to_string();
                self.renumber(&a, &moved);
                id = a;
            }
        }
        let mut queries: Vec<Query> = Vec::new();
        for q in s.queries {
            if !q.q.trim().is_empty() && !queries.iter().any(|x| norm(&x.q) == norm(&q.q) && x.source == q.source) {
                queries.push(q);
            }
        }
        let step = Step { id: id.clone(), kind: kind_of(&s.kind), what, aim: s.aim.trim().to_string(), priority: s.priority.clamp(1, 3), status: Status::Open, result: String::new(), queries, runs: 0 };
        self.steps.push(step);
        self.steps.sort_by(|a, b| cmp_id(&a.id, &b.id));
        Some(id)
    }

    fn renumber(&mut self, old: &str, new: &str) {
        let pre = format!("{}.", old);
        for s in self.steps.iter_mut() {
            if s.id == old {
                s.id = new.to_string();
            } else if let Some(rest) = s.id.strip_prefix(&pre) {
                s.id = format!("{}.{}", new, rest);
            }
        }
    }

    // what runs next: the step the model named if it can run, else the most urgent step that can, in
    // list order on ties. A step runs before its sub-steps (they refine what it finds), and they run
    // before it closes. The answer step only when nothing else is left.
    pub fn next(&self, hint: &str) -> Option<usize> {
        let can = |s: &Step| {
            let parent_ran = match s.parent().and_then(|p| self.get(p)) {
                Some(p) => p.runs > 0 || p.closed(),
                None => true,
            };
            let subs_open = self.children(&s.id).any(|c| !c.closed());
            !s.closed() && parent_ran && (s.runs == 0 || !subs_open)
        };
        if let Some(i) = self.index(hint.trim()) {
            if can(&self.steps[i]) && self.steps[i].kind != "answer" {
                return Some(i);
            }
        }
        let work = self.steps.iter().enumerate().filter(|(_, s)| can(s) && s.kind != "answer").min_by_key(|(i, s)| (s.priority, *i));
        match work {
            Some((i, _)) => Some(i),
            None => self.steps.iter().position(|s| can(s) && s.kind == "answer"),
        }
    }

    pub fn only_answer_left(&self) -> bool {
        self.steps.iter().all(|s| s.closed() || s.kind == "answer")
    }

    // a review of step `i` applied to the list
    pub fn apply(&mut self, i: usize, r: &Review) -> Change {
        let mut c = Change::default();
        let id = self.steps[i].id.clone();
        if !r.result.trim().is_empty() {
            self.steps[i].result = r.result.trim().to_string();
        }
        for k in &r.keywords {
            let k = k.trim();
            if !k.is_empty() && !self.keywords.iter().any(|x| norm(x) == norm(k)) && self.keywords.len() < MAX_KEYWORDS {
                self.keywords.push(k.to_string());
            }
        }
        // new steps first, so one that repeats a step about to be dropped is still caught as a repeat
        for (under, s) in &r.add {
            c.added.extend(self.add(under, s.clone()));
        }
        for d in &r.drop {
            if let Some(j) = self.index(d.trim()) {
                if self.steps[j].kind != "answer" && !self.steps[j].closed() && self.steps[j].id != id {
                    self.steps[j].status = Status::Dropped;
                    c.dropped.push(self.steps[j].id.clone());
                    // its sub-steps go with it
                    let pre = format!("{}.", self.steps[j].id);
                    for s in self.steps.iter_mut().filter(|s| s.id.starts_with(&pre) && !s.closed()) {
                        s.status = Status::Dropped;
                    }
                }
            }
        }
        // a step closes when the model says so, or when it ran twice without that; one that just got
        // sub-steps waits for them
        let i = self.index(&id).unwrap_or(i);
        let waits = self.children(&id).any(|c| !c.closed());
        if (r.done || self.steps[i].runs >= 2) && !waits {
            self.steps[i].status = Status::Done;
            c.closed.push(id.clone());
        } else {
            self.steps[i].status = Status::Open;
        }
        let n = r.notice.split_whitespace().collect::<Vec<_>>().join(" ");
        if !n.is_empty() {
            self.notices.push(format!("{}: {}", id, n));
            if self.notices.len() > 50 {
                self.notices.remove(0);
            }
        }
        if let Some(sz) = r.size {
            if sz > self.size && !self.raised {
                self.raised = true;
                c.raised = Some(format!("{} to {}: {}", self.size.name(), sz.name(), r.why.trim()));
                self.size = sz;
            }
        }
        c.closed.extend(self.close_parents());
        self.ensure_answer();
        c
    }

    // a step whose sub-steps are all closed is closed with them
    fn close_parents(&mut self) -> Vec<String> {
        let mut closed = Vec::new();
        loop {
            let ready: Option<usize> = (0..self.steps.len()).find(|&i| {
                let s = &self.steps[i];
                !s.closed() && s.kind != "answer" && self.children(&s.id).count() > 0 && self.children(&s.id).all(|c| c.closed())
            });
            match ready {
                Some(i) => {
                    if self.steps[i].result.is_empty() {
                        let r: Vec<String> = self.children(&self.steps[i].id).filter(|c| c.status == Status::Done && !c.result.is_empty()).map(|c| cut(&c.result, 60)).collect();
                        self.steps[i].result = r.join("; ");
                    }
                    self.steps[i].status = Status::Done;
                    closed.push(self.steps[i].id.clone());
                }
                None => return closed,
            }
        }
    }

    // a rejected answer: what is still missing becomes a step of its own
    pub fn missing(&mut self, what: &str) -> Vec<String> {
        self.add("", NewStep { kind: "search".into(), what: what.to_string(), priority: 1, ..NewStep::default() })
    }

    // ---- text ----

    // the list for the model: done steps cut short, dropped ones left out, the oldest done steps
    // folded into one line when it grows past `cap` bytes
    pub fn text(&self, cap: usize) -> String {
        let mut head = format!("GOAL: {}\nSIZE: {}\n", self.goal, self.size.name());
        for a in &self.aims {
            head.push_str(&format!("AIM: {}\n", a));
        }
        if !self.keywords.is_empty() {
            head.push_str(&format!("KEYWORDS: {}\n", self.keywords.join(", ")));
        }
        for n in self.notices.iter().rev().take(5).rev() {
            head.push_str(&format!("NOTICED {}\n", cut(n, 160)));
        }
        let lines: Vec<(bool, String)> = self
            .steps
            .iter()
            .filter(|s| s.status != Status::Dropped)
            .map(|s| {
                let pad = "  ".repeat(s.level() - 1);
                let l = match s.status {
                    Status::Done => format!("{}[{}] done {} · {}", pad, s.id, s.kind, cut(&format!("{} → {}", s.what, s.result), 80)),
                    _ => format!("{}[{}] {} {} ({}): {}", pad, s.id, s.status.name(), s.kind, priority_name(s.priority), s.what),
                };
                (s.status == Status::Done, l)
            })
            .collect();
        let mut folded = 0;
        let mut keep: Vec<&(bool, String)> = lines.iter().collect();
        let size = |k: &[&(bool, String)]| head.len() + k.iter().map(|l| l.1.len() + 1).sum::<usize>();
        while size(&keep) > cap {
            match keep.iter().position(|l| l.0) {
                Some(i) => {
                    keep.remove(i);
                    folded += 1;
                }
                None => break,
            }
        }
        let mut s = head;
        if folded > 0 {
            s.push_str(&format!("({} earlier steps done)\n", folded));
        }
        for l in keep {
            s.push_str(&l.1);
            s.push('\n');
        }
        s
    }

    // the goal line and every step that is not dropped, as printed at the start and the end
    pub fn lines(&self) -> Vec<String> {
        let mut v = vec![format!("To-do ({}): {}", self.size.name(), self.goal)];
        v.extend(self.steps.iter().filter(|s| s.status != Status::Dropped).map(Step::line));
        v
    }

    pub fn markdown(&self) -> String {
        let mut s = format!("# To-do\n\nGoal: {}\n\nDone when: {}\n\nSize: {}\n\n", self.goal, self.done_when, self.size.name());
        if !self.aims.is_empty() {
            s.push_str("Aims:\n");
            for a in &self.aims {
                s.push_str(&format!("- {}\n", a));
            }
            s.push('\n');
        }
        if !self.keywords.is_empty() {
            s.push_str(&format!("Keywords: {}\n\n", self.keywords.join(", ")));
        }
        for st in &self.steps {
            s.push_str(&st.line());
            s.push('\n');
        }
        s
    }

    // ---- task.json ----

    pub fn to_json(&self) -> Json {
        let steps = self
            .steps
            .iter()
            .map(|s| {
                Json::obj(vec![
                    ("id", Json::str(&s.id)),
                    ("kind", Json::str(&s.kind)),
                    ("what", Json::str(&s.what)),
                    ("aim", Json::str(&s.aim)),
                    ("priority", Json::str(priority_name(s.priority))),
                    ("status", Json::str(s.status.name())),
                    ("result", Json::str(&s.result)),
                    ("queries", queries_json(&s.queries)),
                    ("runs", Json::Num(s.runs as f64)),
                ])
            })
            .collect();
        Json::obj(vec![
            ("goal", Json::str(&self.goal)),
            ("done_when", Json::str(&self.done_when)),
            ("size", Json::str(self.size.name())),
            ("raised", Json::Bool(self.raised)),
            ("aims", Json::Arr(self.aims.iter().map(|a| Json::str(a)).collect())),
            ("keywords", Json::Arr(self.keywords.iter().map(|a| Json::str(a)).collect())),
            ("notices", Json::Arr(self.notices.iter().map(|a| Json::str(a)).collect())),
            ("steps", Json::Arr(steps)),
        ])
    }

    pub fn from_json(v: &Json) -> Option<Todo> {
        let s = |v: &Json, k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
        let list = |k: &str| -> Vec<String> { v.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).map(str::to_string).collect() };
        let steps: Vec<Step> = v
            .get("steps")?
            .as_arr()?
            .iter()
            .filter_map(|x| {
                Some(Step {
                    id: x.get("id")?.as_str()?.to_string(),
                    kind: kind_of(&s(x, "kind")),
                    what: s(x, "what"),
                    aim: s(x, "aim"),
                    priority: priority_of(&s(x, "priority")),
                    status: Status::named(&s(x, "status")),
                    result: s(x, "result"),
                    queries: queries_from(x),
                    runs: x.get("runs").and_then(Json::as_f64).unwrap_or(0.0) as usize,
                })
            })
            .collect();
        Some(Todo {
            goal: s(v, "goal"),
            done_when: s(v, "done_when"),
            size: Size::named(&s(v, "size")).unwrap_or(Size::Normal),
            raised: matches!(v.get("raised"), Some(Json::Bool(true))),
            aims: list("aims"),
            steps,
            keywords: list("keywords"),
            notices: list("notices"),
        })
    }
}

pub fn queries_json(q: &[Query]) -> Json {
    Json::Arr(q.iter().map(|p| Json::obj(vec![("q", Json::str(&p.q)), ("source", Json::str(&p.source))])).collect())
}

pub fn queries_from(v: &Json) -> Vec<Query> {
    v.get("queries")
        .and_then(Json::as_arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|q| {
            let text = q.get("q")?.as_str()?.trim().to_string();
            if text.is_empty() {
                return None;
            }
            let src = q.get("source").and_then(Json::as_str).unwrap_or("").trim().to_string();
            Some(Query { q: text, source: if src.is_empty() { "web".into() } else { src } })
        })
        .collect()
}

fn parts(id: &str) -> Vec<usize> {
    id.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

fn cmp_id(a: &str, b: &str) -> std::cmp::Ordering {
    parts(a).cmp(&parts(b))
}

