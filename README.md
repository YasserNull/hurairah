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

At start it asks the server about the model and shows what it learns: the model name, the context length, the
thinking levels, whether it takes images, and the server build. After each answer it shows the tokens, the speed
and how full the context is.

Works on Linux and in Termux on Android (needs `stty`, which both have).

## Using it

Type a prompt and press Enter; the answer streams back. Thinking shows dimmed above the answer.

Type `/` at the start of the line for the commands (Up/Down to pick, Tab or Enter to take one):

- `/think <level>`: the thinking level. Shown only when the server lists levels for the model; until you pick one, the server's default is used.
- `/new`: a new session (the conversation is cleared).
- `/exit`: quit.

Ctrl+C stops an answer or clears the line. Ctrl+D on an empty line quits. Pasted text keeps its newlines.

Without a terminal it reads one prompt or command per line: `printf 'hello\n' | hurairah`.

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

## Layout

- `src/main.rs`: start: arguments, model choice, the REPL.
- `src/args.rs`: the command line.
- `src/json.rs`: a small JSON parser and writer.
- `src/http.rs`: a small HTTP/1.1 client: chunked bodies, server-sent events, cancel.
- `src/api.rs`: the engine's API.
- `src/term.rs`: terminal raw mode and keys.
- `src/repl.rs`: the REPL, the `/` menu and the line editor.
- `include/system.txt`: the system prompt, built into the program. Empty means none is sent.
- `tests/`: tests, run with `cargo test`. They need no server.
