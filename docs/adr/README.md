# Architecture decision records

[0224 — One terminal](0224-one-terminal.md),
[0225 — Interactive CLI](0225-interactive-cli.md),
[0226 — OpenRouter defaults](0226-openrouter.md),
[0227 — Remote sign-in](0227-remote-sign-in.md),
[0228 — Context budget](0228-context-budget.md),
[0229 — OpenAI prompt prefix](0229-openai-prompt-prefix.md) and
[0230 — Steering](0230-steering.md) define the current architecture.
Older paths and interfaces in these records refer to their historical revisions.

Numbered, append-only. A new decision that changes an old one gets a new ADR
that names what it supersedes; the old file stays. Code and docs reference
these as `docs/adr/NNNN`. This is a selected-decision index; the numbered
files in this directory are the complete record.

| ADR | Decision |
| --- | --- |
| [0205](0205-reversible-tool-display-and-reasons.md) | Reversible tool cards, full-detail inspection and optional short reasons |
| [0172](0172-release-site-metadata.md) | Release-tag site version and measured stripped binary size; republish Pages after tagging |
| [0171](0171-formal-verification-smt-lib.md) | SMT-LIB 2/Z3 formal protocol contracts, paired with concrete integration checks |
| [0167](0167-workspace-dashboard-navigation.md) | Current-workspace-first session sections and fuzzy directory filtering |
| [0166](0166-global-sessions-and-immediate-backgrounding.md) | Fresh native runners, immediate background detachment and a dashboard of all saved workspaces |
| [0165](0165-tnyjev-decision-engine.md) | Isolated typed tnyjev decision client (removed by 0221) |
| [0157](0157-purposeful-file-defined-swarms.md) | Superseded by 0221. Strict versioned swarm files compile bounded nesting into one durable team with persisted provenance |
| [0150](0150-agent-first-harness-and-measured-footprint.md) | Agent-first harness: effective context, no binary-size ceiling, no competitor-size target |
| [0136](0136-terminal-background-completion.md) | Owned background terminal completion, bounded observation and no PID polling |
| [0001](0001-run-all-agents-in-yolo-mode.md) | All agents run in yolo mode by default |
| [0002](0002-tui-provider-prewarm.md) | The TUI pre-warms the provider's host at startup |
| [0003](0003-transient-menu-overlay.md) | In-TUI menus are transient overlays, never transcript |
| [0004](0004-time-to-first-token.md) | Resume on the warm-up thread; ask overlaps connect with stdin; codex one-shots attach to a live host |
| [0005](0005-client-side-landing-terminal.md) | GitHub Pages terminal is a client-side BYOK preview; keys encrypted, base URL obfuscated |
| [0006](0006-ci-build-targets.md) | CI builds Linux x86_64+aarch64 (glibc + musl static), Darwin arm64 only, Windows via MSYS2 |
| [0007](0007-linux-tls-system-openssl.md) | Linux TLS dlopen's the system OpenSSL (libssl.so.3) at first use; nothing linked or vendored |
| [0008](0008-native-loop-images.md) | Native-loop images are user-role `image_url` parts; `read_image` replaces the vision stub |
| [0009](0009-reasoning-effort.md) | Canonical reasoning-effort levels (`off…max`), mapped per provider, catalog-discovered where possible |
| [0010](0010-fast-tier-capability.md) | `--fast` is a `TNY_CAP_FAST` capability mapped per provider; cursor composes it with effort in one `params` array |
| [0011](0011-mid-turn-input-steer-or-queue.md) | Enter during a turn steers (codex `turn/steer`, native loop) or queues (cursor, acp); queue sends at turn end, Esc drops it |
| [0012](0012-self-contained-sgr-lines.md) | Streamed transcript color is per-line: SGR never crosses a newline |
| [0013](0013-steer-rejection-owns-the-text.md) | The backend owns a steered text: `STEER_REJECTED` carries it, unanswered steers resolve as rejected before `TURN_END`, stale responses never fail a later turn |
| [0014](0014-build-time-version-from-git.md) | `TNY_VERSION` comes from `git describe` at build time (generated header); releases pass the tag; nothing hardcoded |
| [0015](0015-settings-default-effort.md) | settings.json carries a user-authored default effort (global or per-provider); flag//effort > env > settings; tny still never writes it |
| [0016](0016-responses-api-default-wire.md) | The native backend defaults to the Responses API wire; Chat Completions is the `wire_api:"chat"` opt-in |
| [0017](0017-wasm-browser-parity.md) | The landing terminal is the real CLI compiled to wasm; parity enforced by shared sources, the tny_poll/net seams, and the same mock suites in CI |
| [0018](0018-provider-setup-stored-keys.md) | `provider setup` writes guided profiles (CLI flags/tty prompts, TUI wizard, browser hash pairs); a stored `api_key` is the fallback below env vars, settings.json drops to 0600 |
| [0019](0019-subscription-logins-claude-grok.md) | `tny login` drives the codex app-server `account/login/start`; claude and grok are builtin openai-compatible profiles fed by subscription credentials (Claude Code OAuth token, grok session token), never persisted by tny |
| [0020](0020-ephemeral-sessions.md) | `--ephemeral` keeps conversation state process-local, blocks resume/import, and applies provider no-store controls where defined |
| [0021](0021-native-grok-device-login.md) | `tny --provider grok login` runs the RFC 8628 device flow natively against auth.x.ai (no grok CLI), writes/refreshes the session in the grok CLI's own `~/.grok/auth.json` format, and logout removes only the xAI entries |
| [0022](0022-ssh-execution-boundary.md) | `--ssh user@host[:port]` / `/ssh` keep tny local and run every native-loop workspace tool (files, grep, terminal) on the remote host over one OpenSSH ControlMaster; no tny needed remotely; host backends are refused. Project `AGENTS.md` follows the remote cwd ([0040](0040-ssh-agents-md.md)) |
| [0023](0023-libtny-embedding-abi.md) | libtny is one headless runtime with an experimental pull-driven C ABI; CLI/TUI/ACP are adapters; ABI 0 ships shared libraries on macOS arm64 and Linux glibc |
| [0024](0024-unlimited-steps-default.md) | The native agent loop is unlimited by default; `--max-steps` / `/max-steps` / `.tny.json` `"steps"` set an explicit cap (0 = unlimited everywhere, libtny included) |
| [0025](0025-clipboard-images-paste-as-paths.md) | Ctrl-V materializes clipboard images and inserts the path as provider-neutral prompt text; `/image` remains the explicit attachment path |
| [0026](0026-color-vs-attribute-sgr.md) | `NO_COLOR` gates SGR colors only — bold/dim/reverse are structural; `--color=always`/`CLICOLOR_FORCE` force, `--color=never`/`--no-color` silence all SGR; dumb mode announces itself |
| [0027](0027-python-event-hooks.md) | Superseded by 0218. Trusted global Python extensions consume versioned normalized events through one optional persistent host; `agent_end` may continue with visible context, `agent_settled` is final |
| [0028](0028-extension-parity-contract.md) | Superseded by 0218. Extension parity is capability-scoped; one versioned vocabulary, immutable provider matrix, deterministic folding, and explicit unsupported states govern all lanes |
| [0029](0029-named-acp-agent-profiles.md) | Reusable ACP commands resolve as `acp:NAME`; requested models are applied through advertised session config options before the first prompt (catalog membership dropped by 0181) |
| [0030](0030-settings-schema-and-acp-map.md) | Publish a settings JSON Schema; provider/model/effort/fast become user defaults; canonical ACP profiles use `acp.NAME` and `acp@NAME` with legacy compatibility |
| [0031](0031-background-ask.md) | `tny ask -B` detaches the turn into a forked child keyed by the session id; flock is truth, pid file is control, session.json is the record; `session stop` signals the group, `--resume --steer` is interrupt-and-redirect |
| [0032](0032-libtny-capability-discovery.md) | libtny capabilities are a sized, side-effect-free snapshot separating availability, selection, initialization, reachability and packaging |
| [0033](0033-libtny-multi-runtime-cancel.md) | libtny supports independent runtimes; cancel is the sole cross-thread-safe operation and wakes the owner through the tny_poll seam |
| [0034](0034-native-python-and-node-sdks.md) | Python/cffi and TypeScript/Node-API packages are thin native schedulers over libtny with bounded ownership, cancellation and packaging contracts |
| [0035](0035-nix-flake-packaging.md) | Nix consumes tny through a first-party flake that builds from source; TLS resolves via a post-fixup RUNPATH, the version comes from the flake revision; native `nix flake check` covers all claimed systems |
| [0036](0036-libtny-host-services.md) | libtny host callbacks use a copied, versioned, owner-thread and non-reentrant v1 service table |
| [0037](0037-libtny-abi-1.md) | Active ABI 1 freezes capacity-aware prefix negotiation and ABI0.8 compatibility after immutable Linux consumers and full matrices passed |
| [0038](0038-libtny-custom-tools.md) | libtny custom tools use copied specs, native permission gating and generation-tagged async completion |
| [0039](0039-quality-gates.md) | First-party formatting, lint, strict warnings, static analysis, and workflow checks are required through `make quality` and CI |
| [0040](0040-ssh-agents-md.md) | `--ssh` / `/ssh` keep `$HOME/.tny/AGENTS.md` (labeled as local user policy) and load `AGENTS.md` from the remote cwd; launch-dir / ancestor project files stay out so the model is not instructed about the wrong tree |
| [0041](0041-session-wait.md) | `tny session <id> --wait [--timeout SECS]` blocks on the 0031 writer-lock probe until a background turn finalizes and exits with the turn's `exit_code` (124 on timeout) |
| [0042](0042-help-flag-alignment.md) | CLI parser flags and rendered help are checked in both directions, and root help must list every dispatched subcommand |
| [0043](0043-macho-version-floor.md) | Mach-O current_version floors at 1.0.0 for every pre-1.0 product version so 0.y.z release tags build libtny on macOS |
| [0044](0044-cursor-stays-on-sdk-bridge.md) | Cursor stays on the `sdk.v1` bridge; the private `agent.v1` HTTP/2 route measured slower per warm turn (2.2–2.6 s vs 1.3–1.4 s) and would cost HTTP/2, protobuf, and a CLI-pinned executor protocol. *(superseded by ADR 0152; retained as historical context)* |
| [0045](0045-system-prompt-flag.md) | `--system-prompt` rides the openai system/instructions field natively; cursor, codex and ACP pin no such schema field, so the engine prepends the text to the first user message of a fresh session |
| [0047](0047-scriptable-workflow-dags.md) | Shell, Python and TypeScript expose one validated dependency DAG: bounded parallel tasks, ordered direct-output fan-in, blocked descendants, independent branch completion, and explicit cancellation |
| [0048](0048-runtime-task-presets.md) | Runtime-owned task presets with deterministic discovery, source-safe metadata, ABI 1.1 embedding, workflow isolation, and session-scoped resume semantics |
| [0049](0049-mcp-background-warmup.md) | Native sessions warm `~/.tny/mcp.json` servers on background threads at session start and inject a capped cached `server/tool` catalog into the system prompt; calls stay on `mcp_select_tool`, failures stay silent until a call, wasm stays lazy |
| [0050](0050-complete-cursor-sdk-v1.md) | Implement the complete public Cursor SDK Bridge v1.0.30 contract while retaining the external host and rejecting private agent.v1. *(superseded by ADR 0152; retained as historical context)* |
| [0051](0051-mcp-streamable-http.md) | Remote MCP uses POST-only Streamable HTTP with legacy sessions and stateless 2026-07-28 negotiation; GET/SSE and SSE responses fail actionably; wasm is remote-only |
| [0052](0052-mcp-import-from-harnesses.md) | Opt-in `mcp.import_from` reads documented user/project MCP configs from Codex, Claude Code, Grok Build, and cursor-agent; `~/.tny/mcp.json` wins; remote entries are skipped behind a transport capability seam; TOML uses a bounded subset parser |
| [0053](0053-forked-turn-isolation.md) | Every turn runs in a detached session-runner process (no tmux): the caller renders an NDJSON stream from `<session>/sock`, caller death detaches instead of killing the agent, `session attach` watches live runs; wasm/`--ephemeral`/`TNY_ISOLATE=0` stay in-process. The Linux 1 MiB size gate named here is historical ([0150](0150-agent-first-harness-and-measured-footprint.md)). |
| [0054](0054-terminal-size-probe-and-no-autowrap-block.md) | The TUI asks the terminal for its real size (`DSR 6` after `CUP 999;999`) at startup and on `SIGWINCH`, and paints the bottom block with DECAWM off so a pty whose winsize lies (sandbox shells, web consoles) clips rows instead of duplicating the status row on every repaint |
| [0055](0055-web-search-gating-and-command-provider.md) | `web_search` is advertised only when settings name a provider; a new `web_search_command` template (run through the `terminal` path) beats `web_search_url`; both accept `{query}` and `{{query}}` and always receive the percent-encoded query; wasm keeps the URL provider and cleanly refuses the command one |
| [0056](0056-skill-mention-injection.md) | A `/name` or `$name` whole-token mention puts that SKILL.md in a `<skill>` block ahead of the user text for every backend (system prompt stays cacheable); a `skill_injections` session record keeps the typed text for transcripts and stops re-sending a body still in the verbatim window |
| [0057](0057-shell-first-native-loop.md) | Shell-first native loop: the model sees `terminal` plus the smallest set the evidence defends, every other capability is a `tny` verb usable from any shell; tool profiles instead of deletion until a three-arm A/B decides the default; the OS sandbox is the boundary |
| [0058](0058-session-control-channel-roles-and-tool-ops.md) | The session socket gains a client handshake with owner/observer/tool roles and per-role op allowlists; `terminal` children get `TNY_SESSION_SOCK`/`TNY_SESSION_ID`, `tny ask-user` and `tny image attach` ride it, questions fail closed when the owner leaves, and the terminal wait loop pumps only control ops |
| [0059](0059-permission-tokeniser-metacharacters-fail-closed.md) | Shell commands are classified by a POSIX-aware tokeniser that fails closed: chaining, substitution, redirection, env prefixes, unbalanced quotes and exec-capable options can never be auto-allowed, session grants key on program plus subcommand (`git status` ≠ `git push`) or on the exact line, and argv classification is documented as a UX accelerator, not the security boundary |
| [0060](0060-os-sandbox-seatbelt-and-bubblewrap.md) | Local native-loop terminal children use Seatbelt on macOS or bubblewrap on Linux; writes are limited to workspace/extra dirs/temp, network stays open, and effective-mode reporting never claims an unavailable wrapper |
| [0061](0061-toolchain-and-leak-gates.md) | `.mise.toml` pins the whole quality toolchain so `mise install && make quality` needs no flags (uvx stays the fallback, a test keeps the pins in lockstep with CI), and `make leaks` adds a memory gate — valgrind on Linux (a new CI job), `/usr/bin/leaks` suite-by-suite on macOS, honest skip elsewhere |
| [0062](0062-native-tool-profiles-advertise-and-enforce.md) | `tools: all|terminal+edit|terminal` changes what the native loop advertises and accepts; shell profiles add a stable command discipline prompt and return exit/bytes/cwd plus lossless `0600` output spills, while libtny, wasm, and ACP server mode keep `all` |
| [0063](0063-in-process-intercept-of-first-party-verbs.md) | A single simple `tny` verb typed into `terminal` runs in-process through the typed tool it stands for — same permission identity, undo, warmed MCP client and `--ssh` route — with here-doc and single-producer-pipe payloads; foreground `tny ask` is refused, `TNY_NESTED` stops a child widening the mode, and anything the recogniser does not understand goes to `/bin/sh` unchanged |
| [0064](0064-cli-verb-conventions.md) | First-party CLI verbs take multiline payloads on stdin, use exact fences or one-object `--json` contracts with stable `kind` fields, reserve stdout for results and stderr for operations, and share exit codes 0/1/2/130 |
| [0065](0065-codex-chatgpt-responses-backend.md) | `codex` is a builtin profile of the native loop against the Responses-compatible ChatGPT backend (`chatgpt.com/backend-api/codex`, bearer from `$CODEX_HOME/auth.json`, `chatgpt-account-id` + `OpenAI-Beta: responses=v1`, tny-run token refresh); `codex app-server`, its WebSocket client, host registry, and flags are removed, and the Codex CLI remains only as the login helper |
| [0066](0066-native-chatgpt-login-and-credential-sources.md) | Native ChatGPT sign-in (browser PKCE with localhost callback or pasted URL, and device code) writes tny's own `~/.tny/codex-auth.json`; credentials resolve `--chatgpt-token` > `CHATGPT_ACCESS_TOKEN` > tny store > `$CODEX_HOME/auth.json`, the winning file is refreshed in place, and flag/env tokens need no filesystem |
| [0067](0067-provider-request-extras.md) | Vendor-specific request add-ons (first: OpenCode Go's `x-opencode-session: <session id>`) live in one detachable table in `provider_extras.c`, matched per request by base-URL host or `opencode*` profile name, called from a single seam in the openai backend, and switched off wholesale by `TNY_PROVIDER_EXTRAS=0` — never a `tny_ctx` field, a settings key, or profile-resolver logic |
| [0068](0068-mcp-tool-schema-discovery.md) | `tny mcp tools SERVER` and `tny mcp describe SERVER/TOOL` print the cached `tools/list` — argument names, or one tool's full `inputSchema` — in text or `--json`, are answered in-process by the warmed client under the `mcp_search_tools` identity, the shell-profile prompt tells the model to describe before its first call, and a rejected `tny mcp call` prints the tool's input schema after the error; no client-side validator |
| [0069](0069-native-loop-stream-error-recovery.md) | The native loop retries one model call with bounded non-blocking backoff when it fails before any output (408/409/425/429/5xx, lost or empty streams, transient SSE error events), classifies failures into status + a bounded category token (never provider text; `TNY_DEBUG_PROVIDER_ERRORS=1` opts in), sends the provider a repaired view of the transcript (every tool call paired, empty assistant messages skipped), and echoes provider reasoning (`reasoning_details`, `reasoning_content`, encrypted Responses `reasoning` items) back with the tool calls it produced |
| [0070](0070-provider-independent-speech.md) | Superseded by 0221. Provider-independent speech service reuses Codex login and gates agent availability |
| [0071](0071-ephemeral-host-audio-playback.md) | Superseded by 0221. Automatic anonymous MP3 playback through an external host player; explicit atomic export |
| [0072](0072-zsh-ephemeral-quick-ask.md) | Opt-in Zsh Ctrl-X then a widget sends the literal edit buffer to ephemeral ask over stdin, preserving Enter and excluding prompts from shell history |
| [0073](0073-quick-ask-preserves-rendered-output.md) | Quick ask uses normal ZLE refresh after external output; final-screen tests prevent multiline prompts from erasing answer rows |
| [0074](0074-extensible-image-service.md) | Provider-independent image service, Codex Images adapter, bounded requests/results and atomic artifacts |
| [0075](0075-image-cli-and-agent-tools.md) | Standalone generate/edit CLI, agent discovery, shared interception and image permission scope |
| [0076](0076-structured-system-prompt.md) | Short native prompt directives for autonomy, verification, and clear work/checks/blockers reporting; environment facts stay separate and skill discovery matches the tool profile |
| [0077](0077-openai-prompt-cache-routing.md) | OpenAI session cache routing, turn-scoped ChatGPT affinity, and complete cache usage accounting |
| [0078](0078-workspace-shared-prompt-cache.md) | Reuse cache affinity across independent tasks in the same workspace while keeping conversation and turn state separate |
| [0079](0079-provider-independent-dictation.md) | Superseded by 0221. Independent microphone/file dictation service and Codex account adapter; explicit composer review before submission, bounded ephemeral audio, lazy external recorders, and remote-only file transcription on wasm |
| [0082](0082-prompt-optimisation.md) | Independent OpenRouter prompt optimiser; read-only project exploration, configurable model, and explicit draft review before submission |
| [0083](0083-optimiser-timeout.md) | Remove the optimiser step cap; use a configurable 300-second default timeout with validated CLI, environment, project, and user overrides |
| [0084](0084-codex-image-defaults.md) | Codex generation and editing default to GPT Image 2.5 Sunburst with high quality; preserve model overrides and all six quality settings; model default superseded by [0217](0217-codex-image-2-6-default.md) |
| [0085](0085-automatic-release-on-merge.md) | Every green merge to `main` is tagged and published automatically; the bump comes from Conventional Commits prefixes and `release.yml` is dispatched on the tag ref |
| [0086](0086-standalone-sdk-toolkit.md) | Standalone Python and TypeScript toolkit methods reuse native media and optimisation services through cancellable ABI 1.2 jobs |
| [0087](0087-stream-completion-and-continuation.md) | A stream without its terminal event is an interruption, never a finished step; after shown text the next attempt continues the answer instead of repeating it; a 300 s stall clock ends silent streams |
| [0109](0109-provider-independent-codex-search.md) | Provider-independent search uses the Codex login regardless of conversation provider/model; DuckDuckGo only without that login; partially supersedes ADR0106 routing |
| [0110](0110-one-suite-per-platform.md) | Each suite runs once per platform: native `linux-x86_64` and the hermetic `nix` job carry the full suite, other lanes build and package, `release.yml` does not re-test, and `main` runs are never cancelled |
| [0111](0111-aarch64-size-cliff.md) | Linux native releases omit the frame pointer, `YYJSON_DISABLE_NON_STANDARD` drops dead JSON paths, the Nix package drops `zerocallusedregs`; the aarch64 64 KiB RELRO cliff is documented |

- [0114 — Private C++20 ownership boundaries](0114-private-cpp20-ownership-boundaries.md)
- [0115 — Owned stream decoding and failure boundaries](0115-owned-stream-decoding-and-failure-boundaries.md)
- [0116 — Private runtime event and async tool ownership](0116-runtime-event-and-async-ownership.md)
- [0117 — Allocation-free provider OOM settlement](0117-allocation-free-provider-oom-settlement.md)
- [0118 — Runner and durable job resource ownership](0118-runner-and-job-resource-ownership.md)

- [0119 — Build-lane parity and exhaustive ownership-fault proof](0119-build-lane-parity-and-exhaustive-fault-proof.md)

- [0120 — Measured Linux aarch64 C++ artifact budget](0120-measured-linux-aarch64-cpp-artifact-budget.md) (historical; superseded)

- [0121 — Maintainable C++ and the six-megabyte ceiling](0121-maintainable-cpp-and-six-megabyte-ceiling.md) (numeric ceiling superseded by 0150)

- [0123 — Reconcile the two C++ migration histories](0123-reconcile-the-two-cpp-migration-histories.md)

- [0122 — Scoped MSYS GCC LTO workaround](0122-msys-gcc-lto-exempt-jobs-module.md)

- [0124 — Analyzable ownership and complete build inputs](0124-analyzable-ownership-and-complete-build-inputs.md)

- [0125 — Durable job transaction value owners](0125-durable-job-transaction-value-owners.md)

- [0126 — Checkpoint context ownership](0126-checkpoint-context-ownership.md)

- [0127 — Native request and retained-turn ownership](0127-native-provider-request-owners.md)

- [0128 — Native Windows GCC Responses LTO exemption](0128-windows-responses-lto-workaround.md)

- [0129 — Integrated Windows runner LTO exemption](0129-integrated-windows-runner-lto.md)

- [0130 — Windows stream decoder LTO exemption](0130-windows-decoder-lto.md)

- [0131 — Consistent native C++ release graph on Windows GCC](0131-windows-gcc-private-cpp-lto-boundary.md)

- [0132 — Bounded fan-out for independent per-file work](0132-bounded-fan-out-for-independent-file-work.md)
- [0133 — Owned sub-agent launch snapshots](0133-owned-subagent-launch-snapshots.md)
- [0134 — Preserve edit permissions and require integration tests](0134-preserve-edit-permissions-and-require-integration-tests.md)
- [0135 — Clean disposable build variants](0135-clean-build-variants.md)
- [0198 — Preserve optional tool arguments on Responses](0198-preserve-optional-tool-arguments-on-responses.md)
- [0199 — Repository-scoped background-agent discovery](0199-repository-scoped-background-agent-discovery.md)
- [0137 — Linux/macOS CI and optional developer Nix](0137-linux-macos-ci-and-optional-nix.md)
- [0138 — Full-screen agents dashboard](0138-full-screen-agents-dashboard.md)
- [0139 — Subagent provider, model and reasoning effort](0139-subagent-provider-model-and-effort.md)
- [0143 — Durable DAG execution over existing jobs](0143-durable-dag-over-jobs.md)
- [0144 — Lazy, selective workflow context](0144-lazy-selective-workflow-context.md)
- [0145 — Managed task workspaces with explicit integration](0145-managed-task-workspaces.md)
- [0146 — Bounded durable collaboration mailboxes](0146-durable-team-mailbox.md) (superseded by 0221)
- [0147 — Shared launch admission](0147-shared-admission.md)
- [0148 — Thin asynchronous team controls](0148-team-control-over-jobs.md) (superseded by 0221)
- [0149 — Native team boundaries and safe delivery](0149-native-team-boundaries.md)
- [0150 — Agent-first harness and measured footprint](0150-agent-first-harness-and-measured-footprint.md)
- [0151 — Actionable exact-edit failures](0151-actionable-exact-edit-failures.md)

- [0155 — Optional local branch cleanup after worktree removal](0155-optional-worktree-branch-cleanup.md)

## Provider scope at ADR 0152

[ADR 0152](0152-native-http-only-providers.md) supersedes external ACP/Cursor
providers, built-in Claude subscription authentication, and stored BYOK keys.
Earlier records above are historical; the new ADR lists the affected decisions.

- [0153: Environment keys, OAuth stores and atomic provider selection](0153-environment-keys-and-oauth-credentials.md)
- [0154 — Agents session inspection and continuation](0154-agents-session-inspection-and-continuation.md) — proposed: attach when available, otherwise inspect read-only; explicit ownership and `/continue` for saved-checkpoint recovery; preserves ADR 0104.

- [0157: Purposeful file-defined swarms](0157-purposeful-file-defined-swarms.md) (superseded by 0221) — required coordinators, bounded nested definitions and one durable runtime.
- [0158: Capability-aligned purposeful participant context](0158-purposeful-capability-surface.md) (superseded by 0221) — readonly reviewer tool surface and evidence-based evaluation.
- [0159: Yolo and writable defaults for every agent](0159-yolo-agent-defaults.md) — writable team/swarm defaults, explicit read-only overrides.

- [0160: Swarm contribution contracts](0160-swarm-contribution-contracts.md) (superseded by 0221) — causal readiness, bounded direct evidence and explicit isolated workspaces.
- [0161: Typed swarm messages](0161-typed-swarm-messages.md) (superseded by 0221) — named recipients and approval-bound durable sends.
- [0162: Durable swarm review continuity](0162-durable-swarm-review-continuity.md) (superseded by 0221) — immutable review packets, explicit follow-up work, capacity visibility and profile-aligned guidance.
- [0163: Explicit reasoning effort for embedded runtimes](0163-sdk-reasoning-effort.md) — ABI 1.3 `tny_runtime_options_v3`, `reasoning_effort` / `reasoningEffort` in both SDKs.

- [0164: Optional ACP clients with an owning-runtime MCP bridge](0164-optional-acp-clients.md)
- [0166: Experimental Slint desktop companion (retired)](historical-feature-adr0166.md) — CLI-backed Linux desktop UI; retired by ADR 0195.
- [0168: Desktop model picker and visual language](0168-desktop-model-picker-and-visual-language.md) — composer provider/model picker with lazy catalogs; flat, shadow-elevated UI with tooltips.
- [0169: Desktop effort picker, working folder, Markdown replies and proven turn status](0169-desktop-effort-folder-markdown-and-verified-turn-status.md) — Lean 4 proofs of the GUI state machines, replayed by Rust tests.
- [0170: Codex catalog discovery version](0170-codex-catalog-discovery-version.md) — live model queries avoid Codex CLI minimum-version filtering.
- [0173: Local interactive shell mode](0173-interactive-shell-mode.md) — host shell commands stream into the TUI and are disclosed to the next agent prompt.

- [0174: Isolated execution server and code-only agent tools](0174-execution-server-code-mode.md) — one provider tool surface; bounded Lua until ADR 0179 (Python).
- [0175: Dictation transcript normalization](0175-dictation-transcript-normalization.md) (superseded by 0221) — opt-in rewrite on the STT subscription's small model with a user dictionary; verified in C against Lean-proven golden tables, raw transcript on any failure.
- [0177: Minimum-compatible Claude ACP admission](0177-acp-minimum-compatible-version.md) — stable versions >= 0.75.1, exact identity and fresh handshake authority, with Lean 4 admission/lifecycle proofs.

- [0178: Retain Lua after the Codex language benchmark](0178-retain-lua-after-codex-language-benchmark.md) — measured agent efficiency, native embedding probes, synthetic evidence and source-linked Lean decision gates. Superseded by 0179.
- [0179: Python code mode on pinned embedded CPython](0179-python-code-mode-cpython.md) — runtime superseded by 0222 (host python3); runtime selection (PocketPy, MicroPython, Monty, CPython) with held-out Luna trials; confined per-cell child, sticky budgets, native JSON facade, Lean gates. Confinement and restricted surface superseded by 0180.
- [0180: Host-authorized Python code cells](0180-host-authorized-python-code-cells.md) — amended by 0222 (no heap meter; the user's interpreter and packages); cells act with the OS user's authority (files, sockets, subprocesses, inherited environment, workspace cwd); full frozen stdlib with pinned static OpenSSL/zlib/bz2/xz/zstd/SQLite/libffi; captured, bounded output; 600 s ceiling; direct effects not tool-mediated.
- [0181: Unlisted ACP model IDs are requested, not rejected](0181-acp-unlisted-models.md) — the adapter catalog informs `models` but never gates `--model`; the agent confirms or rejects, with Lean proofs and ast-grep rules.
- [0182: Inline and fullscreen TUI display](0182-fullscreen-tui.md) — shared ANSI shell with configurable display mode, optional alternate buffer, saved display settings and headless CLI access.
- [0183: Fullscreen transcript scrollback](0183-fullscreen-scrollback.md) — configurable logical-line retention, wrapped-row navigation and anchored streaming views.
- [0184: Code-cell deadlines accommodate delegated inference](0184-code-cell-delegation-budget.md) — ten-minute bounded default, explicit shorter budgets, delayed-child and live Codex end-to-end acceptance.
- [0185: Grok proxy client-version compatibility](0185-grok-proxy-client-version.md) — current subscription version pin, HTTP/1.1 evidence and actionable HTTP 426 diagnostics.
- [0186: Sign in with ChatGPT for the openai provider](0186-sign-in-with-chatgpt-openai-provider.md) — `tny --provider openai login` puts the ChatGPT plan on api.openai.com/v1; codex stays as the legacy backend-api profile.
- [0187: OpenAI Ultrafast tier](0187-openai-ultrafast-tier.md) — distinct paid Responses tier, exact model/provider gates, CLI/TUI/settings parity and wasm request behavior.
- [0188: Focus verification maintenance on production invariants](0188-focused-verification-maintenance.md) — replace benchmark-only Lean translators with direct decision, exact-ratio and mutation checks; retain production proofs and archived evidence.
- [0190: Cache-stable context and bounded discovery](0190-cache-stable-context-and-bounded-discovery.md) — deterministic resolved skill catalogs, stable learned advice, bounded MCP discovery and direct result slices.

- [0191 — Metadata-driven releases](0191-metadata-driven-releases.md)
- [0192: Budgeted recoverable working context](0192-budgeted-recoverable-working-context.md) — reversible old tool-output references at native request boundaries; preserve exact user constraints and latest batches instead of automatic lossy turn summaries.
- [0200 — Bounded instruction evolution](0200-bounded-instruction-evolution.md)
- [0201 — Default automatic workflow learning](0201-default-automatic-workflow-learning.md) (removed by 0221)
- [0202 — Verification value density](0202-verification-value-density.md)
- [0203 — Explicit current-route benchmark profiles](0203-current-route-benchmarks.md)
- [0193: Strict owned command checks](0193-strict-owned-command-checks.md) — opt-in Linux guardian adoption and drainage without changing ordinary shell semantics.

- [0195: Retire unused desktop interfaces](0195-retire-unused-desktop-interfaces.md) — remove Slint and the independent terminal emulator; preserve harness durability.
- [0194: Direct Inception Chat Completions default](0194-inception-chat-completions-default.md)

- [0197: Subagent failure recovery](0197-subagent-failure-recovery.md) — preserve unlimited budgets, report safe failure classes and inspect partial work before continuation.

- [0206: Recoverable execution output](0206-recoverable-execution-output.md) — bounded previews with retained raw diagnostics, without rerunning effects.
- [0207: Bounded execution session projection](0207-bounded-execution-session-projection.md) — keep historical transcripts out of fresh-execution transport while preserving exact owner state.

- [0208: Truthful scoped file search](0208-truthful-scoped-file-search.md)

- [0209: Exact-edit text integrity](0209-exact-edit-text-integrity.md) — reject NUL-bearing sources before writes or undo side effects.

- [0210: Stable tool-call views](0210-stable-tool-call-views.md) — compact, full and hidden views with retained inspection and measured layout stability.

- [0213: Recoverable transcript provenance](0213-recoverable-transcript-provenance.md) — bounded original-message discovery and exact source recovery before semantic compaction.

- [0215: Native SDK tool workers](0215-native-sdk-tool-workers.md) — in-process libtny sessions with explicitly configured private native tool workers, not a CLI wrapper.

- [0217: Codex image 2.6 default](0217-codex-image-2-6-default.md) — Codex image generation and editing default to GPT Image 2.6 Sunburst; Flare and older models stay explicit overrides.

- [0218: Python tool extensions](0218-python-tool-extensions.md) — `@tny.tool` modules in `~/.tny/extensions/tools` and `<repo>/.tny/extensions/tools`, served by one tool host on the user's python3 (0222) to code mode, the CLI and MCP; replaces the event hooks of 0027/0028.
- [0219: MIT license](0219-mit-license.md) — tny, its SDKs and Nix packages are MIT; wheels and npm packages carry the root `LICENSE`, and registry publication stays gated on the owner's switch (PyPI uploads with twine and an API token).
- [0220: The build's shell in every shipped path](0220-build-shell-in-every-shipped-path.md) — `TNY_SHELL_PATH` also replaces `/bin/sh` in the TUI shell fallback and the frozen CPython stdlib, so a Nix build names no host shell.
- [0221: Remove features without evidence of value](0221-remove-unproven-features.md) — Jev, default workflow learning and the other items listed in the ADR leave the product; each removal is its own revertable commit.
- [0222: Code cells and tool extensions run on the user's python3](0222-host-python3-code-cells.md) — no embedded CPython: cells and the tool host run on `TNY_PYTHON` or the first python3 (3.8+, extensions 3.10+) on `PATH` with the user's environment and packages; without one the native tools are model-facing. The binary drops from 27.4 MB to 1.47 MB.
- [0223: A shell and an agent-selected working context](0223-agent-context.md) — native HTTP turns expose terminal directly and let the agent choose the next view of its transcript.
