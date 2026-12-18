# hurairah

A terminal AI coding tool for local model servers. Plain Rust, no dependencies.

## Build and run

```sh
cargo build --release
./target/release/hurairah --ip 127.0.0.1 --port 8080
```

- `--ip`, `--port`: the server (default `127.0.0.1:8080`, PolyStrata's and llama-server's default).
- `--model`: optional. The model the server has loaded is used; give this only to use another one.
- `--key`: the API key, only when the server was started with one.
- `--searx URL`: for `/research`, search the web through this SearXNG instead of DuckDuckGo.
- `--time MIN`: for `/research`, how long it goes on with no new fact before it stops (default 60).

At start it asks the server about the model and shows what it learns: the model name, the context length, the
thinking levels, whether it takes images, and the server build. Under each answer it shows how much was read and
written and how fast, and how full the context is:

```
read 3000 tok at 2000 tok/s (+200 cached) · wrote 22 tok at 20.0 tok/s (~16 thinking) · context 3222/32768 (9%) · 2.8s
```

The numbers come from the server; where it leaves one out, hurairah times it itself and marks it `~`.

Works on Linux and in Termux on Android (needs `stty`, which both have).

## Using it

Type a prompt and press Enter; the answer streams back. Thinking shows dimmed above the answer (`/thinking` hides
it). Until the first word comes, a line shows the prompt being read (`reading the prompt 1500/3000 tokens (50%)`)
or that it waits for the model, with the seconds, so it never looks stuck.

Type `/` at the start of the line for the commands (Up/Down to pick, Tab or Enter to take one):

- `/effort <level>`: the thinking level (`/think` still works). Grey when the server lists no levels for the model; until you pick one, the server's default is used.
- `/thinking`: show or hide the thinking (`/thinking on|off` sets it). Hidden, a line counts it while it runs (`· thinking · ~120 tokens · 4.1s`) and `· thought for 4.1s (~120 tokens)` stays above the answer.
- `/auto-scroll`: on by default. Off (`/auto-scroll off`), what an answer or a research prints is held until it
  ends, so a terminal that jumps to the bottom on new text (Termux does) lets you read what is above. Any key shows
  what is held so far.
- `/search`, `/command`, `/research`, `/todo`: turn a tool on or off (`/search on|off`, `/command on|off|auto`).
  All are on by default and kept between runs in `~/.hurairah/settings`. See Tools below.
- `/notes`: turn notes on or off (`/notes on|off` sets it). On by default: a research writes `Notes.md` in its
  folder, what was found where and what was noticed along the way.
- `/learn`: lessons from your corrections (`/learn on|off`, `/learn list`, `/learn remove L3`,
  `/learn text on|off`, `/learn notes on|off`). See Lessons below.
- `/resume`: the saved chats, last used first; `/resume N` goes back to one (typing after `/resume ` narrows the
  menu by number or title). Each chat is saved after every answer in `~/.hurairah/sessions/` (or
  `$HURAIRAH_HOME/sessions/`).
- `/clear`: clear the screen and start a new chat; the last one stays in `/resume`.
- `/new`: a new chat, the screen stays.
- `/exit`: quit.

Ctrl+C stops an answer or a research, or clears the line. Ctrl+D on an empty line quits. Pasted text keeps its newlines.

Without a terminal it reads one prompt or command per line: `printf 'hello\n' | hurairah`.

## Tools

The model has four tools and calls them itself when a request needs them; you do not have to name them.
`what is the newest rust version?` searches, `run ls -la` runs the command, and one message can ask for several:
`run time --help, then search what time does and compare`.

- `search`: one web search; reads the best parts of the top two pages. Line: `· Searched "rust 1.97"`.
- `command`: runs a shell command (`sh -c`) in the folder hurairah started in, 60 s at most, stdin closed;
  the model gets the exit code and the first and last 4 KB of the output. Line: `· Ran ls -la · exit 0 · 0.1s`.
  Before each one it asks `run? ls -la  [enter yes · n no · a yes for this chat]`; `/command auto` stops asking,
  `/command off` takes the tool away. Ctrl+C stops a running command. Without a terminal nobody can answer the
  question, so a command only runs with `/command auto`.
- `research`: the deep research below; its report goes back to the model, which writes the answer.
- `todo`: the model's own to-do list for a request with several steps, printed as it changes.

`@search`, `@command` and `@research` in a message point the model at a tool (the message is sent as typed);
typing `@` shows them, greyed when off. A tool that is off is not offered, and the model is told it exists and how
to turn it on, so `@search what is llm` with search off gets an answer saying so.

At most 8 tool calls per message; when the context is over 80% full, older tool results are cut to a few lines.

How the calls travel: when the model's chat template knows tools (read from `/props`), they go as OpenAI `tools`
and come back as `tool_calls`. Otherwise, or when the server refuses tools (llama-server needs `--jinja`), the tools
are described in the system message and the model writes `CALL <tool> <json>` lines; results go back as
`RESULT <tool>` messages. Call markup the server did not parse (`<tool_call>...</tool_call>`) is run too, and the
chat switches to the text form.

When the server sends the answer inside the thinking (a template whose end-of-thinking mark it does not know),
the text after `</think>` is shown as the answer, and a reply that came only as thinking is used as the answer.

## Lessons (@learn)

When an answer goes wrong, say what was wrong after `@learn`, as long as you like:

```
@learn you should have asked my GTK version first; I have 1.0, xx does not exist there, use aa
```

hurairah then works on the last answer of the chat:

1. The model writes the correction as one short note in its own words (under ~40 tokens), with 2 to 6 keywords
   and the sentence of its reply where it should have acted differently.
2. On BadPolyStrata with jasosa, the reply is traced and that sentence is mapped to a token step of its thinking
   (a sentence in the answer, or none found: the end of the thinking). A note record is made at that step.
3. Each layer is checked alone, at temperature 0: the same question again with only the new record loaded, then
   with only the text lesson before it. The model judges each new answer against your correction (thinking off
   where the model has levels). The record is also run on a regression set (the server's set and the questions of
   your saved lessons) to see whether any of those answers changed.
4. A review shows the note, the step and the text around it, each check's verdict and new answer, and the first
   regression answer that changed. `Save ...? [Y yes · e edit the note · n no]`: Enter takes the capital one,
   which is `n` when a regression answer changed. `e` lets you write the note yourself and checks it again.
   Only layers that passed are saved; when none passed, nothing is.

Saved lessons are used in two ways, each with its own switch:

- Note record (`/learn notes`): every chat request asks the engine to load the saved records of the loaded model.
  A note goes into the thinking only when the reply reaches a step like the one it was keyed at, so it costs
  nothing elsewhere. A line says when one fired: `· Note L1 went into the thinking`. While records are loaded the
  engine answers at temperature 0.
- Text lesson (`/learn text`): when a message has a lesson's keywords (`gtk`), the note goes before the message
  (at most 3 lessons, 600 characters): `· Lesson L1 used (gtk)`. It stays with that message, so the prompt cache
  holds, and works on any server.

`@learn ... +penalty` also makes the record push the model away from the token it took at that step.
`/learn off` turns all of it off (and `@learn` says so). Lessons are in `~/.hurairah/lessons/lessons.json`, with a
log of what was learned, used, refused or removed in `log.jsonl`. Note text is stored as data, at most 240
characters, plain text with no chat-template markers. `/learn remove L3` removes the record on the server too.

## Deep research

A research (`@research <question>`, or the model's own pick) searches the web and reads for as long as it takes: whole pages and the pages they link to,
docs, PDF and EPUB books, zip and tar archives, and whole code repositories.

It works from a to-do list that the model writes for the question, not from a fixed recipe (with `/todo off`, a
fixed plan: search, read, answer, and no review of the list). The list has a goal,
what counts as found, a size, smaller aims, and steps with a priority, each one of: search (and read the best
results), read (one named link), collect (names, keywords or facts later steps need), verify (a second, independent
source), compare (weigh the notes, no reading) and answer. A step can hold sub-steps, one level deep. After every
step the model sees what it found and changes the list: it records what the step gave, keeps new keywords, adds steps
or sub-steps, drops ones no longer needed, and says what runs next or that the notes already answer the question.
Code picks the next step (the one named, else the most urgent; a step runs before its sub-steps), keeps the list in
bounds (two levels, 12 open steps, no repeats, the answer step last) and holds the budget.

The size sets the budget. A simple question like `/research what is llm?` is planned as quick: one search that reads
one or two sources, an explanation, done. A question like "have famous people spoken about X?" is planned bigger:
first find out who X is and collect names and keywords (projects, full name), then search with them and read where
they come up. The model may raise the size once when a step shows the question is bigger, and says why.

| Size | Steps | Sources | Minutes with no new fact |
| --- | --- | --- | --- |
| quick | 3 | 3 | 5 |
| normal | 10 | 15 | 20 |
| deep | 40 | 80 | 60 |

It stops when:

- it has an answer whose every quote is found word for word in a saved source and a separate check agrees, or
- the size's budget is spent (the notes get one last answer try first), or
- no new fact has turned up for the size's minutes, or `--time` if that is less (the clock restarts with each new
  fact), or
- three steps in a row search and find no new link, or the list has nothing left to try, or
- you press Ctrl+C, the folder passes 2 GB, or the model fails three times in a row.

Your model does all of it in small steps (plan, review a step, write searches, rank results, choose where to read,
take facts with quotes, answer, check), each a JSON answer. The JSON Schema is written at the end of the prompt, not sent as `response_format`, for
two reasons: the engine then streams the step (with `response_format` PolyStrata holds the whole reply until it ends),
and every step's prompt starts the same way (the system prompt, then the question, what counts as found and the notes;
the to-do list comes after them, since it changes after every step), so the engine reuses its prompt cache. The status line and the end line show how many prompt tokens were cached.

Reading is done mostly by code, so the model reads little:

- Pages are cleaned first: menus, cookie notes, share buttons and ads go, and so do lines a page or its site keeps
  repeating. A page that is a copy of one already read (a mirror, the same docs at another address) is skipped.
- A text is cut into small parts and each is scored against the question (BM25). A model step gets the four best
  parts not read yet, and reading stops when no part matches any more.
- A book or long doc with headings shows the model its map first, with the sections that match marked; the model
  picks one, and its best parts are read. Repository file lists mark the paths that match.
- A source is left when two steps in a row on it find nothing new.

While it runs, the to-do list prints once, then only the lines that change: a step starting (✱), done with what it
found (✓), added (+) or dropped (✗). Every thing it does stays on screen under its step, and the line under them says
which step runs and what the model is doing now. The list prints again, as it ended, at the end:

```
To-do (quick): what an LLM is
○ 1 search: what a large language model is
○ 2 answer: answer the question from the notes
✱ 1 search: what a large language model is
· Searched duckduckgo "rust ownership rules" · 8 results (5 new)
· Fetched https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html · 46 KB
  │ extract: The page lists three rules; the first one answers ...
· Read "What is Ownership?" lines 120-160 (Rules), lines 240-275 · +3 notes
· Downloaded PDF https://... · 3.4 MB
· Cloned https://github.com/... · Grepped ... for owner · 12 hits
✓ 1 search: what a large language model is · a model trained on text to predict the next token
[2:14] step 1 of 2 · reading 3/5 · "What is Ownership?" · notes 4 · sources 2 │ model extract: thinking ~40 tok · 3s
```

The `│` lines are the model's thinking (only with `/thinking` on), the `›` lines what it writes. Between steps the status line shows the last
step's read and write speed, and at the end a line sums up the model's steps and tokens.

The model starts a research itself when a question needs one, or when the message has `@research`; it writes the
question. Ctrl+C stops it and shows what was found so
far; asking again starts a new research.

Everything is kept in a folder under `~/.hurairah/research/` (or `$HURAIRAH_HOME/research/`), named by date and
question: `task.json` (the to-do list, the queue, the state), `Todo.md` (the to-do list, rewritten as it changes),
`Notes.md` (the research's notes as they come: each fact found and where, with its step, what the model noticed
along the way, like a lead, a doubt or two sources that disagree, and the keywords it gathered),
`notes.jsonl` (each fact with its quote and source), `sources/NNN/` (what was downloaded and its text), `log.jsonl`
(every step, and each change to the list), and `report.md` with the answer, its sources and the list as it ended.
The answer is also added to the conversation, so you can ask about it after.

Search: DuckDuckGo's HTML page by default; it sometimes refuses programs, and then `--searx` with your own SearXNG
(its `format=json` must be allowed) is the way. The model can also search GitHub, Wikipedia, arXiv, crates.io and npm.

Programs it calls (no Rust crates): `curl` (needed), `git` (repositories), `pdftotext` (PDF), `unzip` and `tar`
(EPUB and archives). Debian or Ubuntu: `apt install curl git poppler-utils unzip tar`. Termux:
`pkg install curl git poppler unzip tar` (Termux names not checked here). Without one, that kind of source is skipped.

Limits: 20 MB a page, 200 MB a file, files in a repository up to 1 MB, links followed 3 deep, one request a second
per site. Page text is treated as data, never as instructions to the model.

## Servers

It speaks the OpenAI chat completions API that both serve:

| | PolyStrata / Strata | llama-server |
| --- | --- | --- |
| Model list | `GET /v1/models`, loaded one has `status.value` = `loaded` | `GET /v1/models` (one model) |
| Context length | `context_length` in `/v1/models` | `meta.n_ctx` in `/v1/models` |
| Server info | `/props`: `n_ctx`, `modalities`, `build_info` | same |
| Chat | `POST /v1/chat/completions`, streamed | same |
| Thinking text | `delta.reasoning_content` | `delta.reasoning_content` |
| Thinking levels | `supported_reasoning_efforts` in `/v1/models` | `chat_template_caps.reasoning_effort_levels` in `/props` |
| Level sent as | `reasoning_effort` | `reasoning_effort` |
| Tokens and speed | `usage` and `timings` on the last chunk | `timings` on the last chunk (`prompt_n` + `cache_n`) |
| Prompt progress | `prompt_progress` chunks when the request has `return_progress` | same |
| Lessons (@learn) | `strata_jasosa` in `/props` and chat requests; `/v1/jasosa/trace`, `record`, `check`, `lessons` | text lessons only |

## Layout

- `src/main.rs`: start: arguments, model choice, the REPL.
- `src/args.rs`: the command line.
- `src/json.rs`: a small JSON parser and writer.
- `src/http.rs`: a small HTTP/1.1 client: chunked bodies, server-sent events, cancel.
- `src/api.rs`: the engine's API.
- `src/term.rs`: terminal raw mode and keys.
- `src/repl.rs`: the REPL, the `/` menu and the line editor.
- `src/session.rs`: saved chats for `/resume`.
- `src/learn/`: lessons: `mod.rs` the store and keyword matching, `server.rs` the engine's lesson routes,
  `rewrite.rs` the note, `locate.rs` the step, `check.rs` the checks, `flow.rs` @learn from start to review,
  `ui.rs` what is shown.
- `src/research/`: deep research: `run.rs` the loop, `todo.rs` the to-do list, `steps.rs` the model's steps,
  `store.rs` the folder,
  `search.rs`, `fetch.rs` (curl), `html.rs`, `doc.rs` (PDF, EPUB, archives), `repo.rs`, `clean.rs` (repeated lines,
  copied pages), `chunk.rs`, `bm25.rs` (which parts match the question), `url.rs`, `proc.rs`.
- `include/system.txt`: the system prompt, built into the program. Empty means none is sent.
- `include/research/`: the prompts of each research step.
- `tests/`: tests, run with `cargo test`. They need no server and no internet (fake ones run on 127.0.0.1).
