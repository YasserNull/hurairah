# Todo: facts learned from a search (/learn facts)

How it works for the user is in README.md, under Facts. The engine side is on BadPolyStrata's jasosa branch
(`engine/src/jasosa/FACTS.md`, commits dac14ec..fc1a08d).

## Done (on dev)

- `27a1c9c` learn: facts, part 1: when to learn, the fact, and whether the model knew it (`src/learn/fact.rs`).
- `a15a2d9` learn: facts, part 2: the template subject, other wordings, quiet names.
- `92db02b` learn: facts are kept beside the lessons (F1, F2...).
- `f079f8b` learn: facts, part 3: captures, the fact record and its checks (`src/learn/factflow.rs`).
- `2ab9a4a` learn: facts in the REPL: @learn at the end of a question, the review, /learn facts.

## Not tested yet

- On a real model: fake-server tests only. The engine side was built and tested on CPU with the toy model; the
  CUDA build and Qwen3.6 were not run.
- Whether the subject's middle-layer row tells the subject from the template and made-up names on Qwen3.6, and at
  which layer; whether wordings that were not captured fire.

## Left

- The vector (FACTS.md "later"): add the fact to the residual instead of a note, only once the note works.
- A fact found wrong later: today `/learn remove F1`; an update in place could keep the captures.

# Todo: projects, /init and topics

How it works for the user is in README.md, under Projects, Lessons and Topics.

## Done (on dev)

- `20adbd7` project: the root, `.hurairah/` and what the chat reads from it (`src/project.rs`).
- `320ea0f` repl: the project's `AGENTS.md` and notes in the system message.
- `60c9a7a` init: scan a project by code into `.hurairah/map.jsonl`.
- `0705f42` init: the model reads the project and drafts `AGENTS.md` and notes.
- `9d8730a` init: `/init` in the REPL, with a review, questions and refresh.
- `add5b06` init: check the build and test commands before the review.
- effort auto: the plan's `effort:` lines (`effort_now` in src/repl.rs); the / menu pages (6 at a time, Left/Right).
- raw: `/raw on|off` (off by default), the answer drawn as markdown (`src/render.rs`). Research's own output is not drawn yet.
- experts: `/experts on|off` (on by default), the `expert` tool, `@experts/programmer` and `@experts/planner` (`src/experts.rs`, `include/experts/`).
- skills: `/skills on|off|list`, the `skill` tool (load, save), the `skills` expert, `@experts/skills` (`src/skills.rs`, `include/experts/skills.txt`).
- advisor: `/advisor on|off`: questions and a better prompt after each prompt (`src/advisor.rs`, `src/repl/advisor_ui.rs`).
- repl: the input on a grey band; Left/Right edit; Up/Down history (`~/.hurairah/history`).
- learn: `@jasosa`, the model fixes its answer by itself with note records (`src/learn/spy.rs`).
- settings: `/jasosa on|off`, grey where the engine has no note records.
- learn: `@learn` asks inside the whole chat with a temporary message (not on the last reply only); covers every reply in the chat; the message is a plain one, without the thinking.
- `b48af74` learn: lessons kept for one project (P1...), and the chat names its records.
- `ac94792` init: project lessons from `/init` questions (`src/init/probe.rs`); saving moved to `learn::flow::keep`.
- `c618068` learn: correction or topic (`src/learn/kind.rs`).
- `6045ba3` research: learn mode for topics (`src/research/topic.rs`, `src/repl/topic_ui.rs`).

## Left

- Try all of it on a real model. Everything is tested against fake servers only.
- Topics: tested with a fake model and a fake outside world (`tests/research_topic.rs`) and through the program with
  a fake server whose search finds nothing (`tests/topic_agent.rs`); a real round on the web is untried.
- Topic test programs run with `sh -c` from their folder; the command and paths are checked, but there is no
  sandbox: a program can still do what its code does. `/command ask` is the safe setting.
- Topics live per place (a project's, else the home's): a topic learned outside a project is not used inside one.
- A topic's quiz lessons are reviewed at the end of a run only; drafts of a run that crashed stay in `drafts.jsonl`.
- Project lessons ask each question without `AGENTS.md` but with the notes, so facts that are in the notes pass.

# Earlier: lessons (@learn, /learn)

Design doc (approved "build with your picks"): https://claude.ai/artifact/CrSazDjzqyKcTt4aQn7qUS
How it works for the user is in README.md, under Lessons. Engine side: BadPolyStrata branch `jasosa`
(`terminal/serve/jasosa_api.py`: `/v1/jasosa/trace`, `record`, `check`, `lessons`, and `strata_jasosa` in chat).

## Done (on dev)

- `1620683` settings: `/learn`, `/learn text`, `/learn notes`, on by default.
- `b298a3c` chat: each reply keeps its thinking and its request (local keys, never sent back).
- `6a0c9fb` lesson store, log and keyword matching (`src/learn/mod.rs`).
- `88f7f36` the engine's lesson routes (`src/learn/server.rs`).
- `aa40fa9` the note, keywords and quote from the model (`src/learn/rewrite.rs`).
- `aa3eac1` quote to token step (`src/learn/locate.rs`).
- `204accf` checks: each layer alone, model as judge, regression set (`src/learn/check.rs`).
- `4ae1c35` @learn review screen, `/learn on|off|list|remove` (`src/learn/flow.rs`, `ui.rs`, `repl.rs`).
- `0306eaa` text lessons before matching messages.
- `4ed4863` saved note records sent with chat requests, a line when one fires.

## Left

- Try it on a real model. Everything is tested against a fake server only.
- The trace rebuilds the reply's tokens from its text unless the engine kept them (`exact` false in the review):
  a few tokens can differ, so the step can be off by a little.
- The checks need repeatable greedy runs: run the engine with fixed `STRATA_GPU_EXPERTS`.
- A reply that called tools has several legs; the record is keyed in the last one, and a note only fires there.
- After `/resume`, @learn rebuilds the request from the chat, not the exact one that was sent.
- Research does not use lessons yet (chat only); research and topics get the project's notes.

# Earlier: switchable tools the model calls itself

Design doc (approved "build with your picks"): https://claude.ai/artifact/2dBgK9Uyj9kVkut1Qjkocf
How it works for the user is in README.md, under Tools.

## Done (on dev)

- `889bfec` settings: switches `/search /command /research /todo`, saved in `~/.hurairah/settings`.
- `7001cd8` api: tools in the request, `Delta::ToolCall`, stopping a stream early, the chat template from `/props`.
- `0df1fb6` api: an answer sent inside the thinking is moved out (the grey answer bug); a reply that came only as
  thinking is the answer.
- `5c2e535` tools: tool list, system note, text mode (`CALL`/`RESULT`), raw markup, @ hints (`src/tools/mod.rs`).
- `482d455` tools: the model's to-do list (`src/tools/todo.rs`).
- `40379ba` tools: shell commands, 60 s, head and tail of the output (`src/tools/command.rs`).
- `9710b90` tools: one web search, best parts of two pages (`src/tools/search.rs`).
- `9d68e0b` research: `/todo off` runs a fixed plan with no model plan or review.
- `8b8d89c` repl: the model calls the tools itself; asking before commands; 8 calls per message; text-mode
  fallback when the server refuses tools; @ menu with three tools, greyed when off; `tests/agent.rs` runs the
  program against a fake server.

## Left

- Try it with a real model on PolyStrata and on llama-server (`--jinja`). Everything is tested against fakes only.
- Unverified: whether PolyStrata parses Spark X2.6's own tool-call format. If it does not, the reply carries the
  raw markup and hurairah switches that chat to text mode by itself.
