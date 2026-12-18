# Todo: lessons (@learn, /learn)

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
- Research does not use lessons yet (chat only).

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
