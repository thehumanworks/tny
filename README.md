# tny

A Rust agent harness with one tool, `terminal`. The agent can edit its Lua
controller, run commands locally or over SSH and decide what stays in context.

**Commands run with your permissions on the selected host.** Use a trusted workspace.
`--permission-mode ask` requires approval per call and denies calls without
a terminal. It provides no sandbox. Ephemeral runs can still change files.

## Run

```sh
nix run . -- login
nix run .
```

In the terminal UI, type `/login` to **Continue with ChatGPT** in your browser.
You can also run `tny login` before starting a session. If you prefer an
API key, set `OPENAI_API_KEY`. A configured key takes precedence over ChatGPT.
Use `/help` for commands, `/recall` for earlier chats and `/resume` for saved Rust sessions.

At the account prompt, press Enter for a fresh sign-in or type a saved name to
reconnect. Use `tny login --new` to choose a new account or workspace directly.
See [workspace access errors](docs/README.md#workspace-access-errors).

**Signing in over SSH** — Run `tny login --device` or type `/login --device`
in the TUI. Open the printed link on your phone and sign in. The browser may
show a connection error. Copy the full `http://127.0.0.1:…/auth/callback?…`
address from the address bar, paste it into the waiting terminal and press
Enter. The paste stays hidden. No port forwarding is needed.

For batch use, pass a prompt or pipe it into `tny ask`.

```sh
nix run . -- ask 'Find the smallest failing test and run it'
nix run . -- ask --resume last --json 'Fix it and rerun the test'
nix run . -- sessions
nix run . -- session last
```

`--cwd DIR` selects the workspace. `--max-steps N` caps provider requests. `--ephemeral` skips
persistent session, output and memory writes. See `tny --help` for options.

The CLI and C library default to `gpt-6.3-astra` for OpenAI. To override the
CLI default, set `OPENAI_MODEL` or pass `--model gpt-6.2-sol` for one run.
ChatGPT sign-in uses OpenAI’s public Responses API. Model availability depends
on your account.

### OpenRouter and other OpenAI-compatible providers

Set `OPENROUTER_API_KEY` and run either command. OpenRouter uses the
Responses API by default. Choose Chat Completions with `--wire-api chat`.

```sh
tny --provider openrouter ask 'Run the tests'
tny --provider openrouter --wire-api chat ask 'Check the diff'
```

OpenRouter defaults to `openai/gpt-6.3-astra`. Set `OPENROUTER_MODEL` or pass
`--model openai/gpt-6.2-sol` to choose another tool-capable model. Omit
`ask` and the prompt to use the same options in the TUI.

For any other compatible service, use a name such as `--provider local`
and set `LOCAL_API_KEY`, `LOCAL_BASE_URL` and `LOCAL_MODEL`. Custom profiles
use Chat Completions by default and accept `--wire-api responses`. Only point
credentials at a server you trust. See [provider settings](docs/README.md#provider-settings).

## What the agent can do

Every shell command starts in the same workspace. Durable knowledge belongs in
files the agent can inspect and change. A helper can be as small as a shell
script. An edit to `AGENTS.md` takes effect on the next turn. Memory is
explicitly queried, so old notes never fill the prompt on their own.

Each request shows the agent an estimated percentage of its **258,000-token**
context budget. At **85%** tny suggests writing a handover. The agent can
run `tny context compact 'HANDOVER'` to continue with its own summary and
no old messages. A separate `clear` would discard the summary. Use
`--context-window 128000` for a smaller model or [set a provider default](docs/README.md#context-budget).

Inside the agent's terminal, these commands run individually with literal
arguments. The session owner handles them, even when tny is absent from PATH.

| Command | Effect |
| --- | --- |
| `tny context list 0 'test'` | Search the full transcript, including hidden messages. The starting index and query are optional. |
| `tny context read 4` | Read a message by original index. Append a byte offset for the next page. |
| `tny context compact 'Tests pass. Check docs.' 0,4` | Keep a summary and selected messages in original order. Selecting a tool result keeps its call and sibling results. |
| `tny context fork 'Explore an alternative' 0,4` | Save a separate session with that selection and return its ID. Continue the parent. |
| `tny context clear` | Hide all prior messages. The clear call and receipt remain. |
| `tny memory set build 'make test'` | Save a workspace note. Read it with `tny memory get build`. |

Omit the index list to keep just a summary. Context changes must be the only
call in a batch. A compact or clear changes the next model request. The
original history stays available to read or select again. Fork requires a
saved session. A fork shares files with its parent and has independent history.

## Build and verify

```sh
nix develop
make quality rust-check
make leaks                          # Linux, AddressSanitizer and UBSan
make install PREFIX="$HOME/.local"  # installs one executable
make lib                            # optional C embedding library
nix flake check                     # or nix build, nix develop
```

Lua is embedded. The bundled C ABI and `nix run .#tny-classic` retain the C++ implementation.
[ADR 0224](docs/adr/0224-one-terminal.md) records the live task comparison,
latency measurements and compatibility changes. [ADR 0225](docs/adr/0225-interactive-cli.md)
covers the TUI and ChatGPT login. See the [migration notes](docs/README.md)
before upgrading existing workflows.
