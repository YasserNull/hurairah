# Todo: switchable tools the model calls itself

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
