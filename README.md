# hurairah

A terminal AI coding tool for local model servers. Plain Rust, no dependencies.

## Build and run

```sh
cargo build --release
./target/release/hurairah --ip 127.0.0.1 --port 8080 --model qwen4
```

- `--ip`, `--port`: the server (default `127.0.0.1:8080`, PolyStrata's and llama-server's default).
- `--model`: the model name. Left out, the first model the server lists is used.
- `--key`: the API key, only when the server was started with one.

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
| Model list | `GET /v1/models` | `GET /v1/models` |
| Chat | `POST /v1/chat/completions`, streamed | same |
| Thinking text | `delta.reasoning_content` | `delta.reasoning_content` |
| Thinking levels | `supported_reasoning_efforts` in `/v1/models` | `chat_template_caps.reasoning_effort_levels` in `/props` |
| Level sent as | `reasoning_effort` | `reasoning_effort` |
| Speed shown | `usage` and `timings` on the last chunk | `timings` on the last chunk |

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
