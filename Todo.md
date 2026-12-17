# Todo: switchable tools the model calls itself

Plan for the tools feature, written so the work can be picked up cold.
Design doc (approved "build with your picks"): https://claude.ai/artifact/2dBgK9Uyj9kVkut1Qjkocf

## What the feature is

- Switches: `/search on|off`, `/command on|off|auto`, `/research on|off`, `/todo on|off`.
  `/research <text>` no longer runs research; it prints a hint to write `@research <text>`.
- Mentions: `@search`, `@command`, `@research` in a message.
- Auto: every tool that is on is sent to the model, and the model calls it by itself when it needs it.
- One message can mix tools: `run @command time --help , and @search @search what the time and compare`.
  The model reads the request itself (the doubled `@search` is a typo it should just ignore); hurairah
  does not parse the message into commands.
- A tool that is off: the model is told it exists but is off, so `Search what is llm` with search off
  gets an answer saying search is off and `/search on` turns it on.

## Picks (approved)

- **Calling mode:** native OpenAI `tools` when the model's chat template knows tools, otherwise text mode.
  - Mode is picked from `/props` `chat_template` with a port of BadPolyStrata `serve/toolformat.py`
    `tool_format()` (xml, json, dsml, hy4, none, other). `none` → text mode.
  - Runtime fallback: if a native reply carries raw call markup in its content (`<tool_call`, `</tool_call>`,
    `<function=`, `<|tool_call`, `<tool_calls`, `[TOOL_CALLS]`, `<｜DSML｜`), switch this chat to text mode
    and run that call from the text.
  - Text mode: the model writes one line `CALL <tool> <json>`; the result goes back as a user message
    starting `RESULT <tool>`. CALL lines are hidden from the screen; the stream stops at the newline that
    ends a CALL line (`api::chat_stream_ctl` returning false).
- **What is sent:** only tools that are on, in a fixed order (search, command, research, todo) so the
  prompt prefix stays the same for the cache. One system line names the tools that are off.
- **Tools and their arguments:**
  - `search {query}`: one query, top 3 to 5 hits, then read up to 2 pages and keep their best BM25 parts.
    Result capped near 1500 tokens.
  - `command {cmd}`: `sh -c` in the start folder, stdin closed, 60 s limit, Ctrl+C stops it, output kept as
    first 4 KB + last 4 KB, plus exit code and time. Screen line: `· Ran time --help · exit 0 · 0.1s`.
  - `research {question}`: runs the existing deep research; its report comes back as the tool result.
  - `todo {items:[{text,done}]}`: the model's own to-do list for the chat, shown as lines.
- **Command safety:** `/command` defaults to ask. Before each run: Enter = yes, `n` = no,
  `a` = yes for the rest of this chat. `/command auto` never asks. A declined run returns
  "the user declined to run this". Not a terminal + ask mode → declined, with a hint about `/command auto`.
- **/todo:** on = the chat `todo` tool exists and research uses its planner.
  Off = no chat `todo` tool, research uses a fixed plan (search, read, answer) and skips the review step.
- **@ mentions are hints:** the message is sent unchanged, plus one note naming each mentioned tool once.
  A mentioned tool that is off: the note tells the model to say it is off and how to turn it on.
  The `@` menu lists `@search @command @research`, greyed out when off.
- **Limits:** at most 8 tool calls per message; calls run in order; one screen line per call.
  When context use passes 80%, older tool results are cut to their first lines.
- Defaults: everything on, command asks. Switches saved in `~/.hurairah/settings`.

## Engine (BadPolyStrata, llama-server)

- PolyStrata `serve/server.py` takes `tools` and `tool_choice`, streams `delta.tool_calls` and ends with
  `finish_reason: "tool_calls"`. Parser chosen from the chat template. No engine change needed.
- Unverified: whether PolyStrata parses Spark X2.6's own call format (no Spark family test; Spark's template
  could not be read). The text-mode fallback covers this.
- llama-server streams tool calls only with Jinja on (`--jinja`).

## Done (on dev)

- `889bfec` settings: `src/settings.rs` (`CommandMode` Off/Ask/Auto, `Switches`, load/save
  `~/.hurairah/settings`), menu entries and handlers in `src/repl.rs` (`switch_desc`, `Command::Search/Cmd/Todo`,
  `ResearchArg`), tests in `tests/repl.rs`.
- `7001cd8` api: `chat_request_tools`, `Delta::ToolCall`, `chat_stream_ctl` (stop early), `Props.template`;
  tests in `tests/api.rs`.

## Left to do (one commit each)

1. **Tool mode** — new `src/tools/mod.rs`
   - `tool_format(template) -> Format` (port of the engine's), `enum Mode { Native, Text }`.
   - `defs(&Switches) -> Json` (OpenAI tool list, only tools that are on, fixed order).
   - `system_note(&Switches, Mode) -> String` (which tools are on/off; in text mode the `CALL` format).
   - `parse_call(line) -> Option<(name, Json)>` for text mode, a line filter that hides CALL lines.
   - `has_raw_markup(text) -> bool` with the markers above.
   - Tests: template samples for each format, CALL parsing, markup detection.
2. **Agent loop** — new `src/agent.rs`, wired from `src/repl.rs` `submit()`
   - Runs on a thread and sends events to the repl: text delta, round end, tool line, todo lines,
     confirm (command + reply channel), research start/progress/end, mode switch, end (messages).
   - Per request: system message = `include/system.txt` + tool note; in text mode, stored native
     `tool_calls` messages are rewritten as CALL/RESULT text.
   - Loop: stream → collect tool calls (native deltas or CALL line) → run each in order → append results →
     stream again; stop when no calls or after 8 calls.
   - Tests with the mock server: native call round trip, text call round trip, fallback on raw markup,
     8-call cap.
3. **search tool** — `src/tools/search.rs`
   - Reuse `research::run::Web` (`RealWeb`), `Backend::named("web", searx)`, `html::to_text`,
     `chunk::pieces`, `bm25`. Top 5 hits, read 2 pages, cap ~1500 tokens.
   - Tests with the fake web.
4. **command tool** — `src/tools/command.rs`
   - `sh -c`, `process_group(0)`, kill the group (`kill -TERM -<pgid>`) on timeout or Ctrl+C,
     head/tail 4 KB, exit code and time; confirm prompt (Enter/n/a) in the repl.
   - Tests: output cut, timeout, exit code, declined.
5. **research tool and /todo off** — `src/research/run.rs`
   - Add `Config.planner: bool`. False → `Todo::fallback(question)` and skip the review
     (apply `Review { done: true, .. }`).
   - Research as a tool: start the run from the agent loop, Ctrl+C stops research only, report is the result.
6. **todo tool** — `src/tools/todo.rs`: per-chat list, replaced on each call, printed as lines.
7. **@ mentions as hints** — `src/repl.rs`
   - `@search` `@command` `@research` in the `@` menu, greyed when off.
   - Build the hint note (each tool once, off tools say how to turn on); message text unchanged.
   - Replace the current `@research` path (whole message minus the word) with the hint.
8. **README** — switches, mentions, command asking, text-mode fallback, limits.

## Not tested yet

Everything so far is tested against mocks only, not against PolyStrata or llama-server with a real model.
