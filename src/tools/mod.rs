// Tools the model calls by itself: search, command, research, todo. Only the ones switched on are offered.
//
// Two ways to call them:
//   native  the OpenAI "tools" list goes in the request and the server parses the model's calls
//           (PolyStrata, llama-server with --jinja). Used when the chat template knows tools.
//   text    the model writes one line `CALL <tool> <JSON arguments>`; the result comes back in a user
//           message that starts with `RESULT <tool>`. For templates with no tool section, and as the
//           fallback when a server leaves the model's raw call markup in the answer.
// The chat is stored in the native form; `wire` turns it into the text form when needed.

pub mod batch;
pub mod command;
pub mod edit;
pub mod errors;
pub mod jobs;
pub mod libs;
pub mod look;
pub mod search;
pub mod todo;
pub mod write;

use crate::api::Delta;
use crate::json::Json;
use crate::settings::Switches;

pub const NAMES: [&str; 11] = ["search", "command", "job", "edit", "write", "research", "todo", "jasosa", "expert", "skill", "map"];

// what the model is told once the limit of `max` calls for a turn is reached, at the end of every request
// after it. It says plainly that no tool runs again in this turn, so the model does not try the same call
// again; the work goes on in a new turn (go_on_prompt), so it only has to say where it stopped.
pub fn limit_note(max: usize) -> String {
    format!(
        "(The limit of {} tool calls for this turn is reached. No tool can run again in this turn: do not call any tool. Say in a few lines what is done and what is left, so the work can go on from there in a new turn.)",
        max
    )
}

// the new turn after a turn that reached the limit of calls before the work was done (not inside /steps,
// which has its own: todo::continue_prompt)
pub fn go_on_prompt(max: usize) -> String {
    format!(
        "(The last turn reached the limit of {} tool calls before the work was done. This is a new turn and the limit starts again: go on from where you stopped. Do not redo what is already done; check what is left and finish it.)",
        max
    )
}

// adds a note to the end of the last message's text (the request's tail, so the cached prefix is kept)
pub fn tail_note(messages: &mut [Json], note: &str) {
    if let Some(Json::Obj(kv)) = messages.last_mut() {
        match kv.iter_mut().find(|(k, _)| k == "content") {
            Some((_, Json::Str(c))) => {
                c.push_str("\n\n");
                c.push_str(note);
            }
            Some((_, Json::Arr(parts))) => parts.push(Json::obj(vec![("type", Json::str("text")), ("text", Json::str(note))])),
            Some((_, v)) => *v = Json::str(note),
            None => kv.push(("content".to_string(), Json::str(note))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Format {
    Xml,   // <tool_call><function=NAME><parameter=NAME>
    Json,  // <tool_call>{"name": ..., "arguments": {...}}
    Dsml,  // DeepSeek's <｜DSML｜...> blocks
    Hy4,   // Tencent Hy4's <tool_calls:opensource>
    None,  // the template has no tool section
    Other, // tools in a form this does not know (llama-server may still parse it)
}

// the tool-call form a chat template teaches the model: the same test as BadPolyStrata's
// serve/toolformat.py tool_format(), so both sides agree
pub fn tool_format(src: &str) -> Format {
    if src.is_empty() {
        return Format::None;
    }
    if src.contains("｜DSML｜") {
        return Format::Dsml;
    }
    if src.contains("<tool_calls{}>") {
        return Format::Hy4;
    }
    let has_call = src.contains("<tool_call>");
    let xml_open = src.match_indices("<function=").any(|(i, _)| src[i..].find('>').is_some());
    if has_call && xml_open && src.contains("<parameter=") {
        return Format::Xml;
    }
    if has_call && src.contains("tools") && (src.contains("\"name\"") || src.contains("'name'") || src.contains("| tojson") || src.contains("|tojson")) {
        return Format::Json;
    }
    if !src.contains("tools") && !has_call {
        return Format::None;
    }
    Format::Other
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Native,
    Text,
}

// no template known: native, which both servers take; a template with no tools: text
pub fn mode_for(template: Option<&str>) -> Mode {
    match template.map(tool_format) {
        Some(Format::None) => Mode::Text,
        _ => Mode::Native,
    }
}

fn on(sw: &Switches, name: &str) -> bool {
    match name {
        "search" => sw.search,
        "command" => sw.command.on(),
        "job" => sw.command.on(),
        // it writes files, as commands do, so it goes with /command
        "edit" => sw.command.on(),
        "write" => sw.command.on(),
        "research" => sw.research,
        "todo" => sw.todo,
        "jasosa" => sw.jasosa && sw.jasosa_here,
        "expert" => sw.experts,
        "skill" => sw.skills,
        "map" => sw.map_here,
        _ => false,
    }
}

pub fn is_on(sw: &Switches, name: &str) -> bool {
    on(sw, name)
}

pub fn turn_on(name: &str) -> String {
    // the experts are one switch: /experts
    if name == "expert" {
        return "/experts on".into();
    }
    if name == "skill" {
        return "/skills on".into();
    }
    if name == "map" {
        return "/init".into();
    }
    if name == "job" || name == "edit" || name == "write" {
        return "/command on".into();
    }
    format!("/{} on", name)
}

// what each tool is for and its arguments, as (name, description, [(arg, type, description)])
fn spec(name: &str) -> (&'static str, Vec<(&'static str, &'static str, &'static str)>) {
    match name {
        "search" => (
            "Search the web and read the best parts of the top pages. Use it for facts you are not sure of, recent things, versions, prices, news, or when the user asks to search.",
            vec![("query", "string", "what to search for, a few words")],
        ),
        "command" => (
            "Run a shell command (sh -c) in the user's folder and get its output and exit code. Use it when the user asks to run something, or to check files, versions, the time or the system. A command is stopped after 60 seconds, and whatever it left running in the background is stopped when it ends. A command that does not end on its own (a dev server, a watcher) goes with background true: it keeps running and you get its id and first output; then try it with other commands (curl, a test), read its output with the job tool, and stop it with the job tool when you are done. Never run such a command without background, and never one that waits for input. Do not write files with commands: a new file goes with the write tool, and a file that exists is changed with the edit tool, only in the lines that need it; a command that writes a whole code file over one that exists (cat >, tee, cp, mv) or changes it in place (sed -i) is not run.",
            vec![("cmd", "string", "the command line"), ("background", "boolean?", "true for a command that does not end on its own, like a server: it runs on as a job")],
        ),
        "research" => (
            "Deep web research: many searches and pages, checked against each other, can take minutes. Use it only for questions that need it or when the user asks for research; use search for quick facts.",
            vec![("question", "string", "the full question to research")],
        ),
        "todo" => (
            "Keep a to-do list for larger work, as few steps as it needs (each about 150 lines of code that can be run; small work has no list): give the whole list each time, with what is done.",
            vec![("items", "array", "the steps: [{\"text\": \"...\", \"done\": false, \"context\": \"what it needs from earlier steps (optional)\"}]"), ("open", "string?", "for work that shows a page or a window: how the user opens it, the page's file or address alone or the command that starts the program; leave it out for work with nothing to look at"), ("input", "string?", "for work the user plays or uses with keys or the mouse: the input that shows it working, as key:NAME (xdotool's key names), click or click:X,Y, separated by spaces, for example \"click key:space\"")],
        ),
        "expert" => (
            "Get the instructions of a specialist for the kind of task at hand, then follow them for this request. The experts: programmer (code, builds, tests, bugs) and planner (for work of more than about 150 lines of code or of several parts: a plan of a few steps, each done in its own turn). A small program or change needs no expert: write it at once and run it. An expert may call another one when its part needs it. The skills expert (designs a skill) only when the user asked for it by name (@experts/skills) or an advisor said to design a skill: never call it on your own.",
            vec![("name", "string", "the expert: programmer or planner (skills only when asked)")],
        ),
        "edit" => (
            "Change part of a file that already exists: use it for every change to an existing file, instead of writing the file again. Only the lines you change are touched; the rest stays as it is. Two forms: old and new (the exact text to replace, which must be in the file exactly once, and the text that goes in its place; give a few lines around the place so it matches once), or start, end and new (lines start to end, from 1, become the new lines; end = start - 1 puts the lines in before start; an empty new takes them out). You get back a short diff and the new lines around the change with their numbers. Read the lines you change first, and make one edit per place.",
            vec![
                ("path", "string", "the file's path from the folder you work in"),
                ("old", "string?", "the exact text to replace, spaces included (found exactly once)"),
                ("new", "string", "the text or lines that go in its place (empty takes it out)"),
                ("start", "integer?", "instead of old: the first line to replace, from 1"),
                ("end", "integer?", "instead of old: the last line to replace (start - 1 puts lines in before start)"),
            ],
        ),
        "write" => (
            "Write a new file, or one that is empty. A file that exists and has text is not written again: change it with the edit tool. A file of up to about 150 lines goes in one call. A longer one goes in parts of about that size (the first part, then the next ones with append true, which adds to the file this request started), and each part is run before the next. Folders on the path are made.",
            vec![
                ("path", "string", "the file's path from the folder you work in"),
                ("content", "string", "the text of the file, or of this part of it"),
                ("append", "boolean?", "true: add this part at the end of the file this request started"),
            ],
        ),
        "job" => (
            "The jobs started with the command tool's background flag (servers and other commands that do not end on their own). Action \"read\" with id: its new output since the last read, and whether it still runs (it waits up to 10 seconds for something new). Action \"stop\" with id: stop it and get its last output. Action \"list\": the jobs. Every job is stopped when your answer to this message ends, so stop one yourself as soon as you are done with it.",
            vec![("action", "string", "read, stop or list"), ("id", "integer?", "read and stop: the job's id")],
        ),
        "map" => (
            "The project's index, kept up to date: use it to find your way instead of reading files to look around. Action \"tree\": the folders and files. Action \"file\" with path: that file's outline (its definitions with line numbers), the project files it uses and the ones that use it. Action \"find\" with name: where a name is defined, from the outlines. Read a file itself only for the lines you need.",
            vec![
                ("action", "string", "tree, file or find"),
                ("path", "string?", "file: the file's path from the project root"),
                ("name", "string?", "find: a function, type or other name"),
            ],
        ),
        "skill" => (
            "Skills are saved instructions for a kind of task, listed by name in the skill index. Action \"load\" with name gives a skill's full text: load one when the request matches its description, then follow it. Action \"save\" with name, description, body and scope designs a new skill; use it only as the skills expert, after the user asked for a skill by name; the user is asked to approve the draft first.",
            vec![
                ("action", "string", "load or save"),
                ("name", "string", "the skill's name: lowercase letters, digits and hyphens"),
                ("description", "string?", "save: one line, when to use the skill"),
                ("body", "string?", "save: the skill's text in markdown (steps, files, checks, examples)"),
                ("scope", "string?", "save: project (this project only) or global (every project); project when there is one"),
            ],
        ),
        "jasosa" => (
            "Fix your own answer with note records (jasosa), for a question whose right answer the user gave. Only this tool, in steps: action \"ask\" with prompt (the question) and answer (the right answer) runs you fresh on the question and gives your answer, whether it is right, a trace and your thinking by step. Action \"note\" with trace, step and note puts the note into that thinking at that step, runs again and gives the new answer: the note is one short line of plain English (ASCII) on how to think at that point, never the answer itself or a clue that names it. Find the step where the thinking went wrong and try again with other steps or notes until the answer is right. Then action \"save\" with candidate and keywords (2 to 6 words for this kind of question, comma separated) keeps it as a lesson; the user is asked first.",
            vec![
                ("action", "string", "ask, note or save"),
                ("prompt", "string?", "ask: the question, as the user gave it"),
                ("answer", "string?", "ask: the right answer the user gave"),
                ("trace", "string?", "note: the trace from ask"),
                ("step", "integer?", "note: the step where the note goes in"),
                ("note", "string?", "note: the note, plain English, under 40 tokens"),
                ("candidate", "string?", "save: the candidate from note"),
                ("keywords", "string?", "save: 2 to 6 words, comma separated"),
            ],
        ),
        _ => ("", vec![]),
    }
}

// the OpenAI tools list: the tools that are on, always in the same order, so the prompt stays the same
pub fn defs(sw: &Switches) -> Json {
    let mut v = Vec::new();
    for name in NAMES.iter().filter(|n| on(sw, n)) {
        let (desc, args) = spec(name);
        let mut props = Vec::new();
        let mut req = Vec::new();
        for (a, t, d) in &args {
            // a type ending in ? is an argument only some calls take
            let (t, needed) = match t.strip_suffix('?') {
                Some(t) => (t, false),
                None => (*t, true),
            };
            let mut p = vec![("type", Json::str(t)), ("description", Json::str(d))];
            if t == "array" {
                let item = Json::obj(vec![
                    ("type", Json::str("object")),
                    ("properties", Json::obj(vec![
                        ("text", Json::obj(vec![("type", Json::str("string"))])),
                        ("done", Json::obj(vec![("type", Json::str("boolean"))])),
                        ("context", Json::obj(vec![("type", Json::str("string")), ("description", Json::str("optional: what this step needs from the steps before it (file paths, function names and signatures, data formats)"))])),
                        ("shows", Json::obj(vec![("type", Json::str("string")), ("description", Json::str("optional: for a step that changes what is seen: what must be seen when it is done, a shape with its colour and place (not one colour, not the lack of errors)"))])),
                        ("effort", Json::obj(vec![("type", Json::str("string")), ("description", Json::str("optional: how much thinking this step needs: low for a lookup or a small edit, medium by default, high for a design or a hard bug"))])),
                    ])),
                    ("required", Json::Arr(vec![Json::str("text")])),
                ]);
                p.push(("items", item));
            }
            props.push((*a, Json::obj(p)));
            if needed {
                req.push(Json::str(a));
            }
        }
        let params = Json::obj(vec![("type", Json::str("object")), ("properties", Json::obj(props)), ("required", Json::Arr(req))]);
        let f = Json::obj(vec![("name", Json::str(name)), ("description", Json::str(desc)), ("parameters", params)]);
        v.push(Json::obj(vec![("type", Json::str("function")), ("function", f)]));
    }
    Json::Arr(v)
}

// the part of the system prompt about tools: which are on, which are off, and in text mode how to call
pub fn system_note(sw: &Switches, mode: Mode) -> String {
    system_note_for(sw, mode, &[])
}

// the same, with some tools left out altogether (a /fission worker has no to-do list and no experts: it is not
// told they are off, because for it they are not there)
pub fn system_note_for(sw: &Switches, mode: Mode, hidden: &[&str]) -> String {
    let ons: Vec<&str> = NAMES.iter().copied().filter(|n| on(sw, n) && !hidden.contains(n)).collect();
    // jasosa on a server without note records is not a tool that is off: it is not there
    // the map with no index yet is not off either: /init makes it
    let offs: Vec<&str> = NAMES.iter().copied().filter(|n| !on(sw, n) && (*n != "jasosa" || sw.jasosa_here) && *n != "map" && !hidden.contains(n)).collect();
    let mut s = String::new();
    if !ons.is_empty() {
        s.push_str("You have tools and you call them yourself whenever the request needs them, without asking first. ");
        s.push_str("You can call several, one after another, and use their results in your answer. ");
        s.push_str("The user may name a tool with @, like @search, and may make typos or repeat words: work out what they mean and do it. ");
        s.push_str("Never say you cannot search the web or run commands while those tools are on.\n");
    }
    if mode == Mode::Text && !ons.is_empty() {
        s.push_str("\nTo call a tool, write one line on its own and nothing after it:\nCALL <tool> <JSON arguments>\n");
        s.push_str("Then stop. The result comes in the next message, which starts with RESULT. Example:\nCALL search {\"query\": \"what is an llm\"}\n\nTools:\n");
        for n in &ons {
            let (desc, args) = spec(n);
            let a: Vec<String> = args.iter().map(|(a, t, _)| format!("\"{}\": {}", a, t)).collect();
            s.push_str(&format!("- {} {{{}}}: {}\n", n, a.join(", "), desc));
        }
    }
    if !offs.is_empty() {
        let list: Vec<String> = offs.iter().map(|n| format!("{} ({})", n, turn_on(n))).collect();
        s.push_str(&format!(
            "\nThese tools exist but the user turned them off: {}. When a request needs one, say that it is off and how to turn it on, then help as well as you can without it. Never pretend you used it.\n",
            list.join(", ")
        ));
    }
    s.trim().to_string()
}

// the skill index for the system prompt: the skills there are and how to use them; "" when off or none
pub fn skills_note(sw: &Switches, root: Option<&std::path::Path>) -> String {
    if !sw.skills {
        return String::new();
    }
    let idx = crate::skills::index(root);
    if idx.is_empty() {
        return String::new();
    }
    format!("Skills you may load with the skill tool (action load, name) when a request matches one; follow a loaded skill:\n{}", idx.trim_end())
}

// the tools named with @ in a message, each once, in the order first named
pub fn mentioned(line: &str) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = Vec::new();
    for w in line.split_whitespace() {
        let w = w.trim_end_matches([':', ',', '.', ';', '!', '?']);
        if let Some(n) = NAMES.iter().find(|n| w.len() > 1 && w.strip_prefix('@') == Some(**n) && **n != "todo") {
            if !v.contains(n) {
                v.push(n);
            }
        }
    }
    v
}

// the note added to a message that names tools with @: a hint, the message itself stays as written
pub fn mention_note(line: &str, sw: &Switches) -> Option<String> {
    let names = mentioned(line);
    let experts = crate::experts::mentioned(line);
    if names.is_empty() && experts.is_empty() {
        return None;
    }
    let ons: Vec<&str> = names.iter().copied().filter(|n| on(sw, n)).collect();
    let offs: Vec<&str> = names.iter().copied().filter(|n| !on(sw, n)).collect();
    let mut parts = Vec::new();
    // @experts/<name>: the expert tool, with that name (or the switch's word when it is off)
    for name in &experts {
        if sw.experts && name == "skills" && !sw.skills {
            parts.push("The user named @experts/skills, but the skills are off: tell them, and that /skills on turns them on.".to_string());
        } else if sw.experts {
            parts.push(format!("The user named @experts/{} with @: call the expert tool with name {} for this request.", name, name));
        } else {
            parts.push(format!("The user named @experts/{}, but the experts are off: tell them, and that /experts on turns them on.", name));
        }
    }
    if !ons.is_empty() {
        let l: Vec<String> = ons.iter().map(|n| format!("the {} tool", n)).collect();
        parts.push(format!("The user named {} with @: call it for this request.", l.join(" and ")));
    }
    for n in offs {
        parts.push(format!("The user named @{}, but the {} tool is off: tell them, and that {} turns it on.", n, n, turn_on(n)));
    }
    Some(format!("({})", parts.join(" ")))
}

// ---- calls ----

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: String, // the JSON text as the model wrote it
}

impl Call {
    pub fn json(&self) -> Option<Json> {
        let a = self.args.trim();
        if a.is_empty() {
            return Some(Json::obj(vec![]));
        }
        crate::json::parse(a).ok().filter(|v| matches!(v, Json::Obj(_)))
    }

    // one argument as text; a model that sends the wrong name for the only argument still works
    pub fn arg(&self, key: &str) -> Option<String> {
        let v = self.json()?;
        if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
            return Some(s.to_string());
        }
        match &v {
            Json::Obj(kv) if kv.len() == 1 => kv[0].1.as_str().map(|s| s.to_string()),
            _ => None,
        }
    }
}

// the pieces of native calls in one answer, put together by their index
#[derive(Default)]
pub struct Calls {
    parts: Vec<(usize, Option<String>, String, String)>, // index, id, name, arguments
}

impl Calls {
    pub fn add(&mut self, index: usize, id: Option<String>, name: Option<String>, args: &str) {
        match self.parts.iter_mut().find(|p| p.0 == index) {
            Some(p) => {
                if p.1.is_none() {
                    p.1 = id;
                }
                if let Some(n) = name {
                    p.2.push_str(&n);
                }
                p.3.push_str(args);
            }
            None => self.parts.push((index, id, name.unwrap_or_default(), args.to_string())),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    // the calls, with an id for each (text mode and some servers give none); `n` counts calls in the chat
    pub fn done(self, n: &mut usize) -> Vec<Call> {
        let mut v: Vec<_> = self.parts;
        v.sort_by_key(|p| p.0);
        v.into_iter()
            .map(|(_, id, name, args)| {
                *n += 1;
                Call { id: id.unwrap_or_else(|| format!("call_{}", n)), name: name.trim().to_string(), args }
            })
            .collect()
    }
}

// ---- calls written in the answer text ----

const RAW_OPEN: &str = "<tool_call>";
const RAW_CLOSE: &str = "</tool_call>";

// markup of a native call left in the answer: the server did not parse it
pub fn has_raw_markup(text: &str) -> bool {
    ["<tool_call", "</tool_call>", "<function=", "<|tool_call", "<tool_calls", "[TOOL_CALLS]", "<｜DSML｜"].iter().any(|m| text.contains(m))
}

// the calls in a <tool_call>...</tool_call> run found in text the server did not parse (the model wrote
// them in its thinking): (name, args) for each block that parses, in order
pub fn raw_calls_in(text: &str) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(RAW_OPEN) {
        let after = &rest[i + RAW_OPEN.len()..];
        let end = after.find(RAW_CLOSE).unwrap_or(after.len());
        if let Some(c) = parse_text_call(&after[..end]) {
            v.push(c);
        }
        rest = &after[end.min(after.len())..];
        rest = rest.strip_prefix(RAW_CLOSE).unwrap_or(rest);
    }
    v
}

// the one argument a tool cannot do without, when there is just one and it is text
fn sole_argument(name: &str) -> Option<&'static str> {
    if !NAMES.contains(&name) {
        return None;
    }
    let args = spec(name).1;
    let mut needed = args.iter().filter(|(_, t, _)| !t.ends_with('?'));
    match (needed.next(), needed.next()) {
        (Some((k, "string", _)), None) => Some(k),
        _ => None,
    }
}

// What a call's body holds before its first <parameter=...>: a small model leaves that tag out (and at times the
// closing one too) and writes the value right after <function=NAME>. The value of the tool's one needed argument,
// or the arguments when they are a JSON object. None for a call that was cut, so half a command never runs.
fn headless(name: &str, body: &str) -> Option<Json> {
    let tagged = body.find("<parameter=");
    let head = &body[..tagged.unwrap_or(body.len())];
    let end = match (head.find("</parameter>"), tagged) {
        (Some(i), _) => i,
        (None, None) => head.rfind("</function>").filter(|i| head[i + "</function>".len()..].trim().is_empty())?,
        (None, Some(_)) => return None,
    };
    let val = head[..end].trim();
    if val.is_empty() || val.starts_with('<') {
        return None;
    }
    if let Ok(Json::Obj(kv)) = crate::json::parse(val) {
        return Some(Json::Obj(kv)).filter(|_| tagged.is_none());
    }
    sole_argument(name).map(|_| Json::str(val))
}

// a call written as text: `search {"query": "x"}` after CALL, or the inside of <tool_call>...</tool_call>
// in the JSON form ({"name": ..., "arguments": ...}) or the XML form (<function=NAME><parameter=K>V</parameter>)
pub fn parse_text_call(s: &str) -> Option<(String, String)> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('{') {
        let v = crate::json::parse(&format!("{{{}", rest)).ok()?;
        let name = v.get("name")?.as_str()?.to_string();
        let args = match v.get("arguments").or_else(|| v.get("parameters")) {
            Some(Json::Str(t)) => t.clone(),
            Some(a) => a.dump(),
            None => "{}".into(),
        };
        return Some((name, args));
    }
    if let Some(rest) = s.strip_prefix("<function=") {
        let end = rest.find('>')?;
        let name = rest[..end].trim().to_string();
        let mut kv = Vec::new();
        let mut body = &rest[end + 1..];
        if let Some(first) = headless(&name, body) {
            match first {
                Json::Obj(all) => kv = all,
                one => kv.extend(sole_argument(&name).map(|k| (k.to_string(), one))),
            }
        }
        while let Some(i) = body.find("<parameter=") {
            let after = &body[i + "<parameter=".len()..];
            let e = after.find('>')?;
            let key = after[..e].trim().to_string();
            let val_all = &after[e + 1..];
            let close = val_all.find("</parameter>").unwrap_or(val_all.len());
            let val = val_all[..close].trim_matches('\n').trim();
            let j = match crate::json::parse(val) {
                Ok(v) if !matches!(v, Json::Str(_)) && key != "cmd" && key != "query" && key != "question" => v,
                _ => Json::str(val),
            };
            kv.push((key, j));
            body = &val_all[close.min(val_all.len())..];
        }
        let obj = Json::Obj(kv);
        return Some((name, obj.dump()));
    }
    // CALL form: the name, then the JSON
    let (name, rest) = match s.find(|c: char| c.is_whitespace() || c == '{') {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s, ""),
    };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    let args = if rest.is_empty() { "{}".to_string() } else { rest.to_string() };
    Some((name.to_string(), args))
}

// Watches what the model writes and takes calls out of it, so they are not shown as answer text:
// - text mode: a line `CALL <tool> <json>` (the answer stops there: `stop` turns true)
// - either mode: a <tool_call>...</tool_call> block the server left unparsed (`raw` turns true,
//   which switches the chat to text mode)
// Text that may still turn into one is held until it is clear.
pub struct TextCalls {
    text_mode: bool,
    line: String,  // the current line, held while it may be a CALL line
    block: String, // from <tool_call> on, held until </tool_call>
    in_block: bool,
    pub stop: bool,
    pub raw: bool,
    n: usize,
}

impl TextCalls {
    pub fn new(mode: Mode) -> TextCalls {
        TextCalls { text_mode: mode == Mode::Text, line: String::new(), block: String::new(), in_block: false, stop: false, raw: false, n: 0 }
    }

    fn call(&mut self, name: String, args: String, out: &mut Vec<Delta>) {
        out.push(Delta::ToolCall { index: 1000 + self.n, id: None, name: Some(name), args });
        self.n += 1;
    }

    pub fn feed(&mut self, d: Delta) -> Vec<Delta> {
        let mut out = Vec::new();
        match d {
            Delta::Content(t) => {
                for ch in t.chars() {
                    if self.stop {
                        break;
                    }
                    self.push(ch, &mut out);
                }
                self.release(&mut out);
                // a call being written is held: say that writing goes on
                if !self.stop && (self.in_block || (self.text_mode && self.line.trim_start().trim_start_matches('`').starts_with("CALL "))) {
                    out.push(Delta::CallText(t));
                }
            }
            Delta::Done { .. } => {
                self.flush(&mut out);
                out.push(d);
            }
            other => out.push(other),
        }
        out
    }

    fn push(&mut self, ch: char, out: &mut Vec<Delta>) {
        if self.in_block {
            self.block.push(ch);
            if self.block.ends_with(RAW_CLOSE) {
                let inner = self.block[RAW_OPEN.len()..self.block.len() - RAW_CLOSE.len()].to_string();
                self.block.clear();
                self.in_block = false;
                match parse_text_call(&inner) {
                    Some((n, a)) => {
                        self.raw = true;
                        self.call(n, a, out);
                        self.stop = true;
                    }
                    None => out.push(Delta::Content(format!("{}{}{}", RAW_OPEN, inner, RAW_CLOSE))),
                }
            }
            return;
        }
        self.line.push(ch);
        if self.line.ends_with(RAW_OPEN) {
            let before = self.line[..self.line.len() - RAW_OPEN.len()].to_string();
            if !before.is_empty() {
                out.push(Delta::Content(before));
            }
            self.line.clear();
            self.in_block = true;
            self.block.push_str(RAW_OPEN);
            return;
        }
        if ch == '\n' {
            let l = std::mem::take(&mut self.line);
            if let Some(c) = self.call_line(&l) {
                self.call(c.0, c.1, out);
                self.stop = true;
            } else {
                out.push(Delta::Content(l));
            }
        }
    }

    // a finished CALL line in text mode: the tool and its arguments
    fn call_line(&self, l: &str) -> Option<(String, String)> {
        if !self.text_mode {
            return None;
        }
        let t = l.trim().trim_matches('`').trim();
        parse_text_call(t.strip_prefix("CALL ")?)
    }

    // the held line goes out as soon as it can no longer be a CALL line or the start of <tool_call>
    fn release(&mut self, out: &mut Vec<Delta>) {
        if self.in_block || self.line.is_empty() {
            return;
        }
        let t = self.line.trim_start().trim_start_matches('`');
        let maybe_call = self.text_mode && ("CALL ".starts_with(t) || t.starts_with("CALL "));
        let maybe_raw = (1..RAW_OPEN.len()).any(|n| self.line.ends_with(&RAW_OPEN[..n]));
        if maybe_call {
            return;
        }
        if maybe_raw {
            // everything before the possible start goes out
            let n = (1..RAW_OPEN.len()).rev().find(|n| self.line.ends_with(&RAW_OPEN[..*n])).unwrap_or(0);
            let cut = self.line.len() - n;
            if cut > 0 {
                let t: String = self.line.drain(..cut).collect();
                out.push(Delta::Content(t));
            }
            return;
        }
        out.push(Delta::Content(std::mem::take(&mut self.line)));
    }

    // the end of the answer: a CALL line with no newline after it still counts
    pub fn flush(&mut self, out: &mut Vec<Delta>) {
        if self.in_block {
            let b = std::mem::take(&mut self.block);
            self.in_block = false;
            let inner = b[RAW_OPEN.len()..].to_string();
            match parse_text_call(&inner) {
                Some((n, a)) if crate::json::parse(&a).is_ok() => {
                    self.raw = true;
                    self.call(n, a, out);
                }
                _ => out.push(Delta::Content(b)),
            }
        }
        if !self.line.is_empty() {
            let l = std::mem::take(&mut self.line);
            match self.call_line(&l) {
                Some(c) => self.call(c.0, c.1, out),
                None => out.push(Delta::Content(l)),
            }
        }
    }
}

// ---- the chat as sent ----

pub fn assistant(content: &str, calls: &[Call]) -> Json {
    let mut v = vec![("role", Json::str("assistant")), ("content", Json::str(content))];
    if !calls.is_empty() {
        let list = calls
            .iter()
            .map(|c| {
                let f = Json::obj(vec![("name", Json::str(&c.name)), ("arguments", Json::str(if c.args.trim().is_empty() { "{}" } else { &c.args }))]);
                Json::obj(vec![("id", Json::str(&c.id)), ("type", Json::str("function")), ("function", f)])
            })
            .collect();
        v.push(("tool_calls", Json::Arr(list)));
    }
    Json::obj(v)
}

pub fn result(call: &Call, text: &str) -> Json {
    Json::obj(vec![("role", Json::str("tool")), ("tool_call_id", Json::str(&call.id)), ("content", Json::str(text))])
}

fn role(m: &Json) -> &str {
    m.get("role").and_then(|r| r.as_str()).unwrap_or("")
}

fn content(m: &Json) -> String {
    m.get("content").and_then(|c| c.as_str()).unwrap_or("").to_string()
}

// A call that came with no arguments at all for a tool that needs some: the model's call was written badly (its
// parameter's tag left out) and the server dropped what it could not read, or the model copied such a call.
pub fn bare(name: &str, args: &str) -> bool {
    let empty = args.trim().is_empty() || matches!(crate::json::parse(args.trim()), Ok(Json::Obj(kv)) if kv.is_empty());
    empty && NAMES.contains(&name) && spec(name).1.iter().any(|(_, t, _)| !t.ends_with('?'))
}

// what the model reads when it wrote such a call again after it was asked for the call as text
pub fn bare_note(name: &str) -> String {
    let args: Vec<String> = spec(name).1.iter().filter(|(_, t, _)| !t.ends_with('?')).map(|(a, _, _)| format!("\"{}\": ...", a)).collect();
    format!("(Your last call of the {} tool came without its arguments, so nothing was run. Write it again as one line, with them: CALL {} {{{}}})", name, name, args.join(", "))
}

// The messages without the answers that were only such calls, and without their results: a model that sees one
// in its chat writes the next one the same way.
fn without_bare(messages: &[Json]) -> Vec<Json> {
    let text = |v: Option<&Json>| v.and_then(|x| x.as_str()).unwrap_or("").to_string();
    let mut gone: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for m in messages {
        if role(m) != "tool" {
            gone.clear(); // a call's results come right after it, and a server may use an id again
        }
        if let Some(calls) = m.get("tool_calls").and_then(|t| t.as_arr()) {
            let all = !calls.is_empty() && calls.iter().all(|c| c.get("function").map(|f| bare(&text(f.get("name")), &text(f.get("arguments")))).unwrap_or(false));
            if all && content(m).trim().is_empty() {
                gone.extend(calls.iter().map(|c| text(c.get("id"))));
                continue;
            }
        }
        if role(m) == "tool" && gone.contains(&text(m.get("tool_call_id"))) {
            continue;
        }
        out.push(m.clone());
    }
    out
}

// The messages for one request: the system prompt gets the tool note, and in text mode calls become
// CALL lines and results become RESULT messages. `cut`: the context is nearly full, so all tool results
// but the last two are cut to their first lines.
// What a message keeps only for this program: the reply's thinking ("reasoning", for /learn).
// It never goes back to the server, where a chat template could put it in the prompt.
// "lessons": the text lessons picked for a user message, joined to it here so the chat keeps the message
// as typed (and /learn sees it as typed).
pub const LOCAL_KEYS: [&str; 3] = ["reasoning", "lessons", "compacted"];

// a user message with its text lessons before it, as the model gets it
pub fn with_lessons(m: &Json) -> Json {
    let block = match m.get("lessons").and_then(|v| v.as_str()) {
        Some(b) if !b.trim().is_empty() => b.to_string(),
        _ => return m.clone(),
    };
    match m {
        Json::Obj(kv) => Json::Obj(
            kv.iter()
                .filter(|(k, _)| k != "lessons")
                .map(|(k, v)| if k == "content" { (k.clone(), Json::str(&format!("{}\n{}", block, v.as_str().unwrap_or("")))) } else { (k.clone(), v.clone()) })
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn without_local(m: &Json) -> Json {
    match m {
        Json::Obj(kv) => Json::Obj(kv.iter().filter(|(k, _)| !LOCAL_KEYS.contains(&k.as_str())).cloned().collect()),
        other => other.clone(),
    }
}

pub fn wire(messages: &[Json], note: &str, mode: Mode, cut: bool) -> Vec<Json> {
    let kept = without_bare(messages);
    let messages = &kept[..];
    let msg = |r: &str, c: &str| Json::obj(vec![("role", Json::str(r)), ("content", Json::str(c))]);
    let results: Vec<usize> = messages.iter().enumerate().filter(|(_, m)| role(m) == "tool").map(|(i, _)| i).collect();
    let keep_from = results.len().saturating_sub(2);
    let old: Vec<usize> = if cut { results[..keep_from].to_vec() } else { vec![] };
    let mut names: Vec<(String, String)> = Vec::new(); // call id, tool name
    let mut out: Vec<Json> = Vec::new();
    let messages: Vec<Json> = messages.iter().map(with_lessons).collect();
    for (i, m) in messages.iter().enumerate() {
        let r = role(m);
        if i == 0 && r == "system" {
            let c = content(m);
            let s = if note.is_empty() { c } else { format!("{}\n\n{}", c.trim(), note) };
            out.push(msg("system", &s));
            continue;
        }
        if let Some(calls) = m.get("tool_calls").and_then(|t| t.as_arr()) {
            for c in calls {
                let id = c.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let name = c.get("function").and_then(|f| f.get("name")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                names.push((id, name));
            }
        }
        let text_of = |m: &Json| {
            let mut c = content(m);
            if old.contains(&i) {
                let lines: Vec<&str> = c.lines().take(5).collect();
                c = format!("{}\n[older result cut to save context]", lines.join("\n"));
            }
            c
        };
        if mode == Mode::Native {
            if old.contains(&i) {
                let mut m2 = without_local(m);
                if let Json::Obj(kv) = &mut m2 {
                    for (k, v) in kv.iter_mut() {
                        if k == "content" {
                            *v = Json::str(&text_of(m));
                        }
                    }
                }
                out.push(m2);
            } else {
                out.push(without_local(m));
            }
            continue;
        }
        match r {
            "assistant" => {
                let mut c = content(m);
                for call in m.get("tool_calls").and_then(|t| t.as_arr()).unwrap_or(&[]) {
                    let f = call.get("function");
                    let n = f.and_then(|f| f.get("name")).and_then(|x| x.as_str()).unwrap_or("");
                    let a = f.and_then(|f| f.get("arguments")).and_then(|x| x.as_str()).unwrap_or("{}");
                    if !c.is_empty() && !c.ends_with('\n') {
                        c.push('\n');
                    }
                    c.push_str(&format!("CALL {} {}", n, a));
                }
                out.push(msg("assistant", &c));
            }
            "tool" => {
                let id = m.get("tool_call_id").and_then(|x| x.as_str()).unwrap_or("");
                let name = names.iter().rev().find(|(i, _)| i == id).map(|(_, n)| n.as_str()).unwrap_or("tool");
                let text = format!("RESULT {}:\n{}", name, text_of(m));
                // results right after each other become one user message
                match out.last_mut() {
                    Some(prev) if role(prev) == "user" && content(prev).starts_with("RESULT ") => {
                        let joined = format!("{}\n\n{}", content(prev), text);
                        *prev = msg("user", &joined);
                    }
                    _ => out.push(msg("user", &text)),
                }
            }
            _ => out.push(msg(r, &content(m))),
        }
    }
    out
}

// keeps the first and last `n` bytes of a long text, with how much was left out between them
pub fn head_tail(s: &str, n: usize) -> String {
    if s.len() <= 2 * n {
        return s.to_string();
    }
    let mut a = n;
    while !s.is_char_boundary(a) {
        a -= 1;
    }
    let mut b = s.len() - n;
    while !s.is_char_boundary(b) {
        b += 1;
    }
    format!("{}\n[... {} bytes left out ...]\n{}", &s[..a], b - a, &s[b..])
}

// ---- a call as it is written ----

// What a tool call says, drawn while its arguments stream in: the text of the values (a command, a file's
// lines, a search, a to-do item) with the JSON around them taken off. Keys, brackets and quotes are not
// shown, escapes are written out (\n is a new line), and each value starts on a line of its own.
#[derive(Debug, Default)]
pub struct ArgView {
    stack: Vec<bool>, // the open brackets: true for an object, false for a list
    expect_key: bool, // in an object, the next string is a key
    in_str: bool,
    is_key: bool,     // the string being read is a key (not shown)
    esc: bool,
    uni: Option<String>, // the hex digits of a \uXXXX being read
    values: usize,
    last_nl: bool,       // the text given out so far ends with a new line
}

impl ArgView {
    pub fn feed(&mut self, s: &str) -> String {
        let mut out = String::new();
        for c in s.chars() {
            if self.in_str {
                if let Some(h) = self.uni.as_mut() {
                    h.push(c);
                    if h.len() == 4 {
                        let ch = u32::from_str_radix(h, 16).ok().and_then(char::from_u32);
                        self.uni = None;
                        if let (Some(ch), false) = (ch, self.is_key) {
                            out.push(ch);
                        }
                    }
                    continue;
                }
                if self.esc {
                    self.esc = false;
                    let ch = match c {
                        'n' => Some('\n'),
                        't' => Some('\t'),
                        'u' => {
                            self.uni = Some(String::new());
                            None
                        }
                        'r' | 'b' | 'f' => None,
                        c => Some(c), // \" \\ \/
                    };
                    if let (Some(ch), false) = (ch, self.is_key) {
                        out.push(ch);
                    }
                    continue;
                }
                match c {
                    '\\' => self.esc = true,
                    '"' => self.in_str = false,
                    c if !self.is_key => out.push(c),
                    _ => {}
                }
                continue;
            }
            match c {
                '{' => {
                    self.stack.push(true);
                    self.expect_key = true;
                }
                '[' => self.stack.push(false),
                '}' | ']' => {
                    self.stack.pop();
                    self.expect_key = false;
                }
                ':' => self.expect_key = false,
                ',' => self.expect_key = self.stack.last() == Some(&true),
                '"' => {
                    self.in_str = true;
                    self.is_key = self.stack.last() == Some(&true) && self.expect_key;
                    if !self.is_key {
                        // a new value starts on a line of its own
                        let ends_nl = if out.is_empty() { self.last_nl } else { out.ends_with('\n') };
                        if self.values > 0 && !ends_nl {
                            out.push('\n');
                        }
                        self.values += 1;
                    }
                }
                _ => {} // spaces, numbers, true and false: not drawn
            }
        }
        if !out.is_empty() {
            self.last_nl = out.ends_with('\n');
        }
        out
    }
}
