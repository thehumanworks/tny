# tny

A C11 and C++20 agent harness with one tool, `terminal`. The agent can use
anything its OS user can run, write scripts, leave instructions for later turns
and decide what stays in context. There is no automatic compaction.

**Commands run on your host with your permissions.** Use a trusted workspace.
`--permission-mode ask` requires approval per call and denies calls without
a terminal. It provides no sandbox. Ephemeral runs can still change files.

## Run

Build on modern Linux or macOS with a C11 compiler, C++20 compiler, make and
libcurl headers and runtime (7.85+). On Debian or Ubuntu install
`build-essential libcurl4-openssl-dev`. The JSON parser is vendored.

Set `OPENAI_API_KEY` in your environment. ChatGPT sign-in is no longer supported.

```sh
make -j4
build/tny ask 'Find the smallest failing test and run it'
build/tny ask --resume last --json 'Fix it and rerun the test'
build/tny sessions
build/tny session last
```

Run `build/tny` for an interactive line prompt. Use `/new`, `/resume ID` or
`/quit`. Pipe a prompt into `tny ask` for batch use. `--cwd DIR` selects
the workspace. `--max-steps N` caps provider requests. `--ephemeral` skips
persistent session, output and memory writes. See `tny --help` for options.

The CLI and C library default to `gpt-6.3-astra` for OpenAI. To override the
CLI default, set `OPENAI_MODEL` or pass `--model gpt-6.2-sol` for one run.
The Responses API is the default. For another OpenAI-compatible
endpoint set `--base-url` and `--wire-api chat` or `responses`. Only point a
credential at a server you trust. A named profile such as `--provider local`
uses `LOCAL_API_KEY`, `LOCAL_BASE_URL` and `LOCAL_MODEL`. It defaults to Chat.
See [configuration and storage](docs/README.md).

## What the agent can do

Every shell command starts in the same workspace. Durable knowledge belongs in
files the agent can inspect and change. A helper can be as small as a shell
script. An edit to `AGENTS.md` takes effect on the next turn. Memory is
explicitly queried, so old notes never fill the prompt on their own.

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
make test                           # offline, Node 20+ for the HTTP fixture
make quality                        # also checks clang-format
make leaks                          # Linux, AddressSanitizer and UBSan
make install PREFIX="$HOME/.local"  # installs one executable
make lib                            # optional C embedding library
nix flake check                     # or nix build, nix develop
```

The shipped harness has no interpreter dependency beyond the host shell.
[ADR 0224](docs/adr/0224-one-terminal.md) records the live task comparison,
latency measurements and compatibility changes. The former SDKs, Python
execution service, extra tool profiles, external agent bridges, full-screen
TUI and browser build are retired. See the [migration notes](docs/README.md)
before upgrading existing workflows.
