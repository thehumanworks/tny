# tny

tny is a C11 and C++20 agent harness with a CLI and an interactive terminal.
The native HTTP loop gives the agent one tool, `terminal`. Commands run as your
OS user by default. Use `--permission-mode ask` for approvals.

```text
tny                          # interactive shell (lazy backend, ~4 ms first paint)
tny --ephemeral              # multi-turn shell with no local conversation store
tny ask --json "fix the failing test"
tny ask --ephemeral "review this without saving the session"
tny --task review ask "inspect the current diff"
```

Task presets (`--task NAME`) configure a native task independently of the HTTP provider.

For new ChatGPT-plan sessions, use `tny --provider openai login`: the supported
Sign in with ChatGPT flow uses the public Responses API. Legacy Codex credentials
no longer silently choose the old provider; explicit legacy selections remain
compatible. See [migration and credential boundaries](docs/backends/openai-chatgpt.md).

## The agent chooses what to carry forward

The agent can save scripts in the workspace, keep notes with `tny memory`
and edit `AGENTS.md` for future sessions. Within a turn it can issue these
standalone commands through `terminal`.

```sh
tny context list
tny context read 4
tny context compact 'Build fixed. Verify the migration.' 0,4
tny context fork 'Investigate the flaky test separately.' 0,7
tny context clear
```

Compaction changes the next request. The originals stay searchable, even
after a clear. A fork returns a new session ID for `tny ask --resume ID`.
There is no automatic compaction. See [working context](docs/features/sessions.md#working-context)
for the exact semantics.

For Python cells and the nested tool catalog, set `TNY_TOOLS=all`.
[Tool extensions](docs/extensions.md) use the host Python interpreter.
Start with the [development map](docs/development-map.md) to change tny.

## Ephemeral sessions

Use `--ephemeral` before the command to keep a CLI or TUI conversation
process-local. `tny ask` also accepts it after the subcommand, and `--no-save`
remains an alias.

The session stays multi-turn in memory while the process runs, but tny does not
write session JSON, recovery checkpoints, large tool-result blobs, or TUI
prompt history. Shell commands still have their normal effects. Remote
providers may retain data under their own policies.

## Backends

Native OpenAI-compatible HTTP profiles support Chat Completions and Responses.
[Optional ACP clients](docs/backends/acp.md) own their inference loop.
See [architecture](docs/architecture.md) and
[interaction measurements](docs/verification/interaction-latency/report.md).

## Install with Nix

```sh
nix run github:thehumanworks/tny                    # no install
nix profile install github:thehumanworks/tny        # put tny on PATH
```

The flake builds from source — same tree CI builds — and exposes `tny`,
`tny-unwrapped`, `libtny`, an overlay, a dev shell, and `nix flake check`
running the full `make test` suite. Non-flake users get `nix-build -A tny` and
`nix-shell`. Details, including the TLS and version specifics Nix needs:
[docs/nix.md](docs/nix.md), [ADR 0035](docs/adr/0035-nix-flake-packaging.md).

## Scriptable workflows

Source the installed Bash/Zsh helpers to run dependency chains with bounded
parallel agents. Root tasks fan out; a dependent task receives successful
outputs in declared order and starts only after all of them finish:

```sh
. "$HOME/.local/share/tny/tny-workflows.sh"
tny_workflow_begin
trap 'tny_workflow_cleanup' EXIT

tny_task review-api --task review --provider codex -- "Review the public API"
tny_task review-tests --task review --provider openai -- "Find missing tests"
tny_task implement --after review-api --after review-tests -- \
  "Implement the change from both reports and run the tests"
tny_task optimize --task optimizer --after implement -- "Optimize performance and complexity"
tny_task docs --task document --after optimize -- "Document the final behavior"
tny_task retro --task retro --after docs -- "Capture durable lessons from the work"

tny_workflow_run --jobs 2
tny_result implement
```

The Python and TypeScript SDKs expose the same validated DAG, branch-isolated
failure semantics, dependency context, and concurrency bound through
`Workflow`. See [docs/workflows.md](docs/workflows.md) for the full shell API,
SDK examples, cancellation, result handling, and security limits.

## Build & test

```sh
make            # release build → build/tny (stripped, size printed)
make test       # unit tests (greatest, ASan/UBSan) + fixture-driven
                # integration tests for every backend — no live keys needed
make bench      # hyperfine startup benchmark
python3 tests/bench/bench_ttft.py --tny build/tny --repo . --bench tui
                # time-to-first-token benches (tui, ask-stdin) against the
                # scripted openai mock
```

Requirements: C11 and C++20 compilers and make; python3 for integration fixtures.
Vendored deps (yyjson, picohttpparser, greatest) are pinned in
`third_party/*/VERSION` — nothing is downloaded at build time.

CI (`.github/workflows/ci.yml`) builds the stripped binary on Linux
x86_64 and aarch64 (glibc + musl static), Darwin arm64 (Apple Silicon
only — not Intel x86). Nix remains an optional local developer workflow, not
a CI or release gate. See [docs/ci.md](docs/ci.md).

## SDKs

The experimental [Python/cffi and TypeScript/Node-API SDKs](docs/sdks.md)
embed the same native `libtny` loop. They provide typed events, explicit
lifecycle management, permissions, steering, cancellation, sync/async Python
iteration, pull-driven TypeScript async iteration, and validated dependency
workflows with bounded parallel runtimes without duplicating provider logic. Supported native SDK targets are macOS arm64 and Linux glibc
x86_64/aarch64.

## Docs

Public site (Geist Mono, fx.sh-style): [thehumanworks.github.io/tny](https://thehumanworks.github.io/tny/).
The landing terminal is a client-side BYOK preview — pass `OPENAI_API_KEY`
(and optionally `OPENAI_BASE_URL`) in the URL hash; both are encrypted in
the tab ([ADR 0005](docs/adr/0005-client-side-landing-terminal.md)).

The implementation contract lives in [docs/](docs/README.md): product scope,
architecture, CLI/TUI specs, per-backend protocol notes,
sessions/permissions/skills/MCP behavior, and measured size/speed.
Update the contract and `site/` when behavior changes (`make site`).

## License

MIT — see [LICENSE](LICENSE). Bundled third-party components keep their own
licenses; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
