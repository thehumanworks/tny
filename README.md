# tny

A C11 and C++20 agent harness with one tool, `terminal`. The agent can use
anything its OS user can run, write scripts, leave instructions for later turns
and decide what stays in context. There is no automatic compaction.

**Commands run on your host with your permissions.** Use a trusted workspace.
`--permission-mode ask` requires approval per call and denies calls without
a terminal. It provides no sandbox. Ephemeral runs can still change files.

## Run

Build on Linux or macOS with make, C11 and C++20 compilers, libcurl 7.85+
and OpenSSL 3 development files. On Debian or Ubuntu install
`build-essential libcurl4-openssl-dev libssl-dev`. On macOS install the
Command Line Tools and `brew install openssl@3`. The JSON parser is vendored.

```sh
make -j4
build/tny
```

In the terminal UI, type `/login` to **Continue with ChatGPT** in your browser.
You can also run `build/tny login` before starting a session. If you prefer an
API key, set `OPENAI_API_KEY`. A configured key takes precedence over ChatGPT.
The header shows the active credential, model, permission mode and session.
Use `/sessions`, `/resume ID`, `/new`, `/status`, `/logout` or `/quit`.
Run `tny status` or `tny logout` from the shell.

To reconnect, press Enter at the saved account prompt. For another ChatGPT
workspace, pick a new name, for example `tny login personal` or `/login personal`.
See [workspace access errors](docs/README.md#workspace-access-errors).

**Signing in over SSH** — Run `tny login --device` or type `/login --device`
in the TUI. Open the printed link on your phone and sign in. The browser may
show a connection error. Copy the full `http://127.0.0.1:…/auth/callback?…`
address from the address bar, paste it into the waiting terminal and press
Enter. The paste stays hidden. No port forwarding is needed.

For batch use, pass a prompt or pipe it into `tny ask`.

```sh
build/tny ask 'Find the smallest failing test and run it'
build/tny ask --resume last --json 'Fix it and rerun the test'
build/tny sessions
build/tny session last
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
| `tny memory set build 'make test'` | Save a note across workspaces. Use `tny memory list` or `tny memory get build` to retrieve it. |

Omit the index list to keep just a summary. Context changes must be the only
call in a batch. A compact or clear changes the next model request. The
original history stays available to read or select again. Fork requires a
saved session. A fork shares files with its parent and has independent history.

## Build and verify

```sh
make test                           # offline, Node 20+ and Linux util-linux for the TUI test
make quality                        # also checks clang-format
make leaks                          # Linux, AddressSanitizer and UBSan
make install PREFIX="$HOME/.local"  # installs one executable
make lib                            # optional C embedding library
nix flake check                     # or nix build, nix develop
```

The shipped harness has no interpreter dependency beyond the host shell.
[ADR 0224](docs/adr/0224-one-terminal.md) records the live task comparison,
latency measurements and compatibility changes. [ADR 0225](docs/adr/0225-interactive-cli.md)
covers the TUI and ChatGPT login. See the [migration notes](docs/README.md)
before upgrading existing workflows.
