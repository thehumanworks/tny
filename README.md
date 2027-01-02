# Tiny

Tiny is a programmable agent with a Rust kernel and a Lua controller the agent can change during a session. Use `/agent` to inspect it and `/rollback` to undo a change.

```sh
nix run . -- login
nix run .
```

Open a Kitty graphics terminal or Rex. Sign in with ChatGPT in the browser. Use `tny login --device` over SSH. Tiny 1.0 starts with fresh accounts and sessions. Your earlier data stays in place.

Run `tny --help` to list commands. Add `--help` or `-h` at any level to see the arguments and applicable flags. For example, `tny goals --help` lists actions and `tny goals every --help` explains the interval and goal text. Use `tny ask -- --help` to send the literal prompt `--help`.

Run `tny --continue` (or `tny -c`) to resume the foreground conversation with the most recent user message in this workspace. Like `tny --resume last`, it fails if there is no saved conversation or the latest one is in use. Use `tny --resume ID` to choose a specific session.

`tny sessions` lists the saved conversations in this workspace. `tny sessions remove ID` deletes one by its whole ID. Tiny refuses while the session is in use or a goal still depends on it.

**Commands run with your permissions on the selected host.** Use a trusted workspace. Add `--permission-mode ask` to review each agent call. Ephemeral runs can still change files.

| Action | Shortcut |
| --- | --- |
| Find files, skills or prompts | `@`, `$`, `/` |
| Choose a model or reasoning effort | `/model`, `/effort` |
| Insert a newline without sending | Ctrl-J |
| Steer the agent while it works | Type and press Enter |
| Read the transcript | Scroll from the current page of an answer into earlier turns. Esc or End returns to your page and draft. |
| Send a message after the current turn | `/queue` |
| Run a task alongside the current one | `/spawn` then Ctrl-T to switch |
| Delegate a persistent goal | `/goal TEXT` then `/goals start` |
| Interact with an answer | Ctrl-G |
| Expand or collapse a terminal result or reasoning summary | Click its header, or Ctrl-Y for the latest section |
| Compare repeated commands in Light Table | Ctrl-L, then Space to flip between runs |
| Copy text, code, tables or a section | Click [Copy] on its frame |
| Paste an image or attach media | Ctrl-V, `/attach` |
| Talk with the agent | Ctrl-R |
| Resume or quote a previous session | `/resume`, `/recall` |

Try the [SwiftUI client](apps/apple) on macOS to chat with Tiny and review cards and forms. It stages editable replies and disables terminal commands. The iPhone and iPad builds support offline review.

For [persistent goals](docs/goals.md), run `tny goals serve` in a trusted workspace to keep working after closing the TUI. From another terminal, try `tny goals add 'Check the release checklist and report blockers'`. Use `/goals` or `tny goals list` to see progress, review evidence and questions. The same ledger is available over JSON lines and a local socket with a Python client.

A message you send while Tiny works joins the running turn before its next model request, after the current commands finish. If the turn ends first, the message starts the next one. Use `/queue` to keep a message for a turn of its own. Audio and video attachments always get their own turn. Ctrl-C stops the turn and discards messages that are still waiting. See [how steering works](docs/adr/0230-steering.md).

You can interact with an answer while Tiny is still writing it. Tap a control to draft a reply, or press Ctrl-G, navigate with Tab or the arrows, toggle with Space and press Enter to return to the composer. Only you send the draft. Tiny keeps your selection when a control moves. If an option disappears or its reply changes, review the draft before sending.

Write a message, then press **Tab** to choose where it goes. While Tiny works, Tab cycles through **Next turn**, **Parallel** and the default send action. When idle, Tab offers **Parallel** immediately. Parallel opens a fresh conversation in the same workspace and is available for plain text without attachments. Esc resets the destination and keeps the text. Enter submits. In a completion menu, Tab still fills the selection.

**Light Table** opens a snapshot of repeated commands with **Ctrl-L**. A is the earliest retained run and B starts at the latest. Use ←→ to move B and Tab to switch commands. Space flips A/B in place. Enter restores facing pages at 84 columns or wider. Esc returns to your draft.

When the status row doesn't fit, the header shows differing outcomes such as `A✓0 B!1` (A succeeded, B failed). On the smallest screens, `1→2` shows the exit codes in A-to-B order, `✓→!` shows a change from success to failure, and `Δrc` flags a change when the codes won't fit.

Use **[** and **]** to jump between blocks of changes, ↑↓ for individual changed lines and Page Up/Down to scroll. Long unchanged stretches fold to show two lines of context on each side. Press **f** to expand or fold them. Each row of the moth represents a fifth of the full aligned preview, including folded lines. Tap a gold spot to jump to a change there.

Tiny matches exact command text from agent and `!` shell results in the current conversation, in completion order. It keeps up to 64 results or 4 MiB in memory. Each preview shows up to 8,192 lines or 256 KiB of captured output with tabs expanded and control characters filtered. Larger captures show the beginning and end with a partial label. Counts cover the preview. Use Ctrl-Y to inspect the latest agent result. Close and reopen Light Table for new runs.

**Ctrl-G** focuses a card. On a selectable bar chart, Space stages a choice and ↑↓ compares it with another row. Enter puts the highlighted reply in the editor. You can edit it before sending. Tiny keeps measurements and reply previews visible when space allows and prioritizes the controls on shorter screens. Press Esc to return to the conversation.

Use **Ctrl-F** or `--fullscreen` on a phone. In Rex and other terminals with an alternate screen, interactive cards resize above the bottom prompt and the keyboard can follow the cursor in your draft. Sending your reply returns the card to the transcript. In tmux, keep `alternate-screen` enabled for keyboards that overlay the pane without resizing it.

For a Markdown form in a completed `tny-md` block, press **Ctrl-G** while idle, edit the fields, then select Submit. Tiny stages an editable, literal reply. Escape discards that review. Press Ctrl-G again for the next form. Replayed answers are read-only.

The [tny-ui library and CLI](crates/ui/README.md) run independently. Try `nix run .#tny-ui -- view crates/ui/examples/documents/cover.tny.md`. See [host integration and verification](docs/ui-hosts.md) for Codex, Claude Code, Pi, Pi Roam and the [release workflow](docs/ui-workflow.md).

Run `tny rex install && rex config reload` for Rex shortcuts and trusted resume. Tiny discovers skills and prompts in `.agents/skills` and `.agents/prompts` in your project and home directory. Type `/help` for more.

```sh
tny --remote dev@host --remote-cwd /work/app
tny ask --json 'Run the smallest relevant test'
tny --provider anthropic ask 'Review this change'
tny --provider local --base-url http://localhost:8000/v1 --model my-model
```

Turns have no step limit by default. Use `tny ask --max-steps 20 'Run the tests'` to cap a turn at 20 steps. Each model request counts as one step, including any commands it requests. A command batch started independently by a Lua controller also counts as one step. `--max-steps 0` means unlimited.

Use the arrow keys or Page Up and Page Down to read long sections. Esc returns to the composer. Reasoning appears when the provider returns a readable summary. Copy uses the local clipboard or sends OSC 52 to the terminal over SSH. The receiving terminal must allow clipboard writes.

### Save and reuse an agent

After a turn finishes, use `/agent save reviewer` to save its Lua controller. Start a conversation with `--agent` and either a saved name or a local file. Tiny treats values ending in `.lua` or containing `/` as files. Use `./reviewer` for a file without an extension.

```sh
tny agent save reviewer --resume last
tny --agent reviewer
tny --agent reviewer ask 'Review the staged changes'
tny --agent ./reviewer.lua
tny agent save global --agent reviewer
tny agent list
```

In Tiny, `/agent list` shows saved names. Use `/agent load reviewer` or `/agent load ./reviewer.lua` to change the current session and `/rollback` to undo the change. Use `/agents` or Ctrl-T to switch between running agents.

Saving replaces the named Lua file and leaves messages, memory, permissions and credentials in place. Only save controllers you trust. Use `/agent save global` to set the default for new conversations across workspaces. To restore the built-in default, run `/agent reset` then `/agent save global`. An explicit `--agent` overrides the default. Resuming uses the session’s own copy, even if a saved agent changes.

Use `define` to give the built-in controller a role in plain language. You and Tiny can use these commands in a saved chat. In the TUI, replace `tny agent` with `/agent`.

```sh
tny agent define reviewer --global 'Review changes for regressions and cite the affected lines.'
tny agent sync reviewer
tny agent extend reviewer 'Check that the Rust and Lua interfaces agree.'
tny agent show reviewer
tny agent save release --project --agent ./release.lua
```

`save` and `define` default to `--global` in `~/.tny/agents/`. Choose `--project` to write to `.agents/definitions/` in the selected directory. For SSH projects Tiny stores the definition locally with that workspace’s state.

Lookup prefers a project definition, then a synced copy, then the global definition. Use `global:reviewer` or `project:reviewer` to choose a scope. Run `sync` again to refresh the global copy. The project instructions set by `extend` survive a refresh. Saving or defining the same name with `--project` replaces the entire behavior locally and takes precedence over the synced copy.

### Delegate a task

Tiny handles simple tasks directly. For complex work it can create or reuse a specialist. Give the specialist a self-contained task and a completion check. A synchronous call works in the selected workspace and returns the answer. A background call returns a job ID immediately and runs independently of the caller.

```sh
tny delegate reviewer 'Check how the Lua controller handles failed commands.'
tny delegate reviewer --background 'Add a regression test for a failed command and run it.'
tny jobs list
tny jobs show ID
tny jobs diff ID
tny jobs apply ID
tny jobs revert ID
tny jobs remove ID
```

Background jobs require Git, a local workspace, saved state and auto permissions. Each attempt starts in a private Git snapshot of the current directory, including uncommitted files and excluding ignored files and Tiny state. Snapshots can run together. While Git reads the workspace, a competing apply or revert reports “job busy”. Retry it once the snapshot finishes. Review the result and diff before applying. Tiny checks all affected regular files for conflicts, writes the new versions beside them as `.stage-*` files, then checks again and replaces the files individually. If you save one of them before its turn, Tiny keeps your edit, restores the files it had replaced and reports the conflict. If you save it after it was replaced, it stays as you left it and Tiny goes on. An edit that cannot go back into its file is saved beside it as `NAME.saved-*`, and the message names it. If interrupted, repeat `apply` to finish or `revert` to restore the originals. Either one also deletes leftover `.stage-*` files of that job. If one of them may hold an edit of yours, Tiny keeps it and names it instead. While that edit can still be finished or undone, Tiny refuses to apply or revert other jobs. Run job commands from the same workspace.

`tny delegate NAME --background TASK` and `tny jobs retry ID` print one JSON status to stdout and exit 1 if the worker cannot start. Exit 0 means the worker launched, not that the task succeeded. Neither command waits for completion. `tny jobs show ID` exits 0 when it reads the job, even if the job failed.

Use `tny jobs retry ID` after a failed or interrupted attempt. Tiny reuses the submitted task and controller with a fresh copy of the workspace. It also keeps any witnesses, and the model, effort, step limit and context window that the job started with unless the retry command sets them. A job does not keep its provider, so pass those flags again. Workers run with your account’s permissions. Check for external effects first. Reverting only covers the job’s applied project files.

`tny jobs remove ID` deletes a finished or failed job. Tiny refuses while the job is queued or running, or while its changes are partly applied or reverted. It also keeps every applied job while another job in that workspace is partway. Removing an applied job leaves its changes in your project, and Tiny can no longer revert them.

### Repair with independent checks

Use `tny ask --background` for a new task or `tny delegate NAME --background` for a specialist. Add a `--witness` for the bug and another for behavior you want to preserve. For example, in a Python project with a duration parser:

```sh
tny ask --background \
  --witness 'python3 -c "from duration import seconds; assert seconds(\"2m\") == 120"' \
  --witness 'python3 -c "from duration import seconds; assert seconds(\"3s\") == 3"' \
  'Fix minute parsing while keeping seconds working.'
```

Tiny runs each command twice in separate clean copies of the same Git tree. Exit 0 means pass and 1 means fail. At least one check must fail on the original tree. Inconsistent results, other exit codes and timeouts stop the attempt. Choose up to four short, repeatable checks that work without ignored files. Each run has 120 seconds. Use trusted commands with no external effects. Copies share your account, home and network. Tiny fixes the command strings at submission, but project scripts they call can change. Keep important assertions inline or outside the project. Failure output can reach the model.

Each of up to three proposals starts from the best tree so far and shares the job's step budget. A proposal must preserve every pass and add a new one to advance. If it gains a pass but loses another, Tiny can try one extra combination per attempt. It restores paths changed by the earlier fix and tests the resulting tree from scratch. Only one tree passing everything twice can produce a reviewable patch.

Before publishing a passing proposal, Tiny runs each check twice more on the original tree. Every exit pair must match the initial results. This catches cases where a shared cache warmed up or a service recovered during the repair. A changed result stops the attempt.

Run `tny jobs proof ID` to compare the current attempt's trees in the terminal. Each numbered column tracks one check. ✓ means two passes, × means two failures and ? marks inconsistent or invalid exits. A plus sign identifies the proposal used in a combination. The last row shows whether the original results reproduced or drifted.

`tny jobs show ID` reports the command list and `evidence`. Each row includes the tree, parent, exit pairs in command order, failure excerpts and decision. A combined row also identifies the rejected proposal in `recombined_from`. A passing proposal shows `confirm` during the final replay, then `accept` or `stop` with the original tree's measurements under `control`. A retry starts with fresh evidence and exposes the last attempt separately in `previous_attempt`. Review `tny jobs diff ID` before `tny jobs apply ID`. The checks cover the measured snapshot. Recheck if other files have changed since submission.

### Use MCP servers from Tiny

Register a local program or a Streamable HTTP endpoint. Tiny reads the configuration at the start of a turn and checks it again before each use. Servers start on demand. Listing configurations works offline.

```sh
tny mcp add local -- python3 /path/to/server.py --stdio
tny mcp add docs --url https://example.com/mcp
tny mcp list
tny mcp login docs
tny mcp tools docs
tny mcp call docs search '{"query":"pagination"}'
tny ask 'Use docs to check how this API handles pagination.'
tny mcp logout docs
tny mcp remove docs
```

`tools SERVER` includes input schemas. Quote server names with spaces, for example `tny mcp tools 'Team Docs/v2'`. You can also run `resources SERVER`, `templates SERVER`, `read SERVER URI`, `prompts SERVER` and `prompt SERVER NAME [JSON]`. A prompt is returned for inspection. Use `-` in place of a JSON object to read stdin. Add `--json` for machine-readable results. A tool reporting `isError` exits with status 1 and keeps the result on stdout.

**Configuration and trust.** By default, `add` writes to `~/.config/tny/mcp.json`. Set `XDG_CONFIG_HOME` to replace `~/.config`. Tiny also reads `~/.tny/mcp.json`, `~/.tny/config/mcp.json` and `~/.config/mcp.json`, in that order. Pass `--project` to add to the first existing project file or create `.mcp.json`. Tiny looks for the nearest directory with a project configuration up to the Git root, stopping before a parent home directory. In that directory it reads, in order, `.mcp.json`, `mcp.json`, `.tny/mcp.json`, `config/mcp.json`, `.vscode/mcp.json` and `.cursor/mcp.json`.

The first definition of a name wins, with project entries ahead of user entries. Use `--scope user` or `--scope project` to select a scope explicitly. `list` shows the file and approval status. `remove` edits the selected file and forgets that server's credentials. Files are JSON with a top-level `mcpServers` or `servers` object. For example,

```json
{
  "mcpServers": {
    "local": {
      "command": "node",
      "args": ["${workspaceFolder}/tools/server.js"],
      "env": { "SERVICE_KEY": "${env:SERVICE_KEY}" }
    },
    "docs": {
      "type": "http",
      "url": "https://example.com/mcp",
      "headers": { "X-Team": "${TEAM:-development}" }
    }
  }
}
```

Review a project's command, arguments, environment, endpoint and headers before running `tny mcp trust NAME`. A project server can run code with your permissions or send configured variables to a remote service. Tiny stores approval for that file, name and definition in your user profile. Editing the definition requires fresh approval. `add --project` approves the entry you supply. `untrust NAME` revokes approval and removes local credentials. Approval covers the configuration, not the contents of scripts or packages it runs.

Local programs start in the project directory or the current workspace for user entries. Set `cwd` to override it. Tiny passes basic path, user, locale and XDG settings to the child. Supply extra variables with repeated `--env 'KEY=${VAR}'` flags. HTTP supports repeated `--header 'Name: ${VAR}'` flags and `--bearer-token-env-var NAME`. Keep references single-quoted to save the variable names. The client accepts JSON and event-stream responses on a Streamable HTTP endpoint.

**OAuth.** Run `tny mcp login NAME` for an OAuth server. Tiny checks the initialize POST for a challenge, discovers the issuer, uses dynamic registration by default and opens a browser for authorization with S256 PKCE. OAuth, bearer tokens and Authorization headers require HTTPS except on loopback.

For an existing registration, use `--client-id ID` on `add`. A confidential client also needs the exact issuer from the registration and the environment variable containing the client secret. In JSON use `oauth.clientId`, `oauth.issuer` and `oauth.clientSecretEnv`. Tiny checks the issuer before using the secret.

```sh
tny mcp add team --url https://tools.example.com/mcp --client-id tiny \
  --issuer https://login.example.com --client-secret-env TEAM_CLIENT_SECRET
tny mcp login team --scopes read,write
```

Set `--callback-port PORT` for a fixed `http://127.0.0.1:PORT/auth/callback` and `--scopes read,write` on `add` or `login`. With `--no-browser`, open the printed link yourself and paste the full callback URL into the terminal if needed. Tiny keeps tokens in private files under `~/.tny/mcp-state`, checks the server definition and resolved URL before use and refreshes expiring tokens. `logout` forgets local credentials. Use the provider to revoke its grant.

**During a turn.** Tiny uses the same terminal commands for discovery and calls, with normal command permissions and journal receipts. Connections belong to one turn. Changes to the definition or credentials invalidate reuse. Check the server before repeating a tool with an unknown outcome. Server management and browser login are interactive CLI operations. Use a local workspace for MCP. Set a server's `timeout` in milliseconds to override the 60-second connection and request limits, up to ten minutes each.

### Call Tiny from another agent

For Claude Code, Codex or Pi, run one command:

```sh
tny mcp install --agent claude   # or codex, or pi
```

Then restart that agent. It gets a user-level stdio server named `tiny`, which works in the agent's current project. Clients can run commands with your permissions. Put `tny mcp` options after `--`, such as `-- --permission-mode ask`. Add `--dry-run` before `--` to see the command without changing any settings. For Codex, this still asks Codex for its server list, and Codex may then update its own working files and contact its servers.

To remove the server, run `claude mcp remove --scope user tiny`, `codex mcp remove tiny` or `pi mcp remove tiny`.

The entry holds the path of the `tny` that you ran, so install Tiny at a stable path first. Codex passes only a few environment variables to the server, such as `HOME` and `PATH`, and not `OPENAI_API_KEY`. Sign in to ChatGPT in Tiny with `tny login`, or add `env_vars = ["OPENAI_API_KEY"]` to the `tiny` entry in Codex's `config.toml`.

For other clients, register `tny mcp` as a stdio server yourself. Choose the workspace and provider when starting the server. For example, in a client that reads `mcpServers`:

```json
{
  "mcpServers": {
    "tiny": { "command": "tny", "args": ["mcp", "--cwd", "/path/to/project"] }
  }
}
```

| MCP tool | Example arguments | Result |
| --- | --- | --- |
| `tny_ask` | `{"prompt":"Review the staged changes"}` | Wait for `output`, a `session_id`, the `model`, the `effort` (null for the provider's default) and `usage`, as in `tny ask --json`. Pass that ID as `session_id` to continue. |
| `tny_ask` | `{"prompt":"Add a regression test","background":true}` | Get an `id` immediately. The job runs in a private snapshot and survives client and server exit. |
| `tny_ask` | `{"prompt":"Repair parsing","background":true,"witnesses":["python3 test_minutes.py","python3 test_seconds.py"]}` | Run a [repair with independent checks](#repair-with-independent-checks). Read `evidence` with `tny_job`. |
| `tny_job` | `{"id":"JOB_ID"}` | Check `state`, `result`, `changes` and any `evidence` from the same workspace. |
| `tny_job` | `{"id":"JOB_ID","action":"diff"}` | Read the job's `patch` before applying it. |
| `tny_job` | `{"id":"JOB_ID","action":"apply"}` | Write the changes to the workspace. `revert` undoes them and `retry` reruns a failed job. |
| `tny_list` | `{}` | Find earlier sessions and jobs of the workspace, newest first. Pass `next_offset` as `offset` for older ones. |

`tny_list` only reads. A session is `unfinished` while a turn runs or after one was cut off, and otherwise `idle`. A job whose worker died stays `running` until `tny jobs list` or `tny_job` looks at it.

A foreground `tny_ask` can take many steps. Over stdio, a client that sends a `progressToken` gets a progress notification naming each command as it starts, including those of a foreground `tny delegate`. A client that falls thousands of commands behind misses some. HTTP replies stay plain JSON, so a `progressToken` has no effect there.

A `tny_ask` call can also set these options, which mean the same as the flags of `tny ask`. The server's flags are the defaults, and its instructions name the provider and default model. If none is set, every call must pass `model`, also on resume.

| Option | What a call may choose |
| --- | --- |
| `model` | A model ID of the server's provider, which refuses one that it does not know. |
| `effort` | A level of the model, or `default` for the provider's own. Tiny refuses a wrong one where it knows the model's levels, and otherwise the provider does. |
| `max_steps` | At most the server's `--max-steps`. `0` means unlimited, if the server is. |
| `context_window` | At most the window that you set by flag, environment or settings file, if any. |
| `permission_mode` | `ask` denies every command, because nobody can confirm over MCP. `auto` needs a server in auto mode. |
| `ephemeral` | `true` saves nothing, so the call cannot resume a session. `false` changes nothing. |
| `attach` | Paths of images, audio or video inside the workspace, up to 72 MiB in total. Needs a foreground call and a local server in auto mode. |

Options apply to one call, so pass them again on resume. A background job keeps its witnesses, model, effort, step limit and context window on every retry, which a server with lower limits refuses. A call cannot change the provider, its URL or wire API, the workspace or the remote host. A refused call saves, starts and sends nothing.

New turns and jobs use Tiny's default controller or the server's `--agent`. Pass an `agent` name to choose a saved specialist. The [background job requirements](#delegate-a-task) apply. With `--permission-mode ask`, Tiny denies commands that need confirmation and refuses `apply`, `revert` and `retry`. Use `--ephemeral` for foreground calls without saved sessions.

For Streamable HTTP, run `tny mcp --http` and connect to `http://127.0.0.1:8080/mcp`. Override either setting with `--host` or `--port`. Port `0` selects a free port and Tiny prints the endpoint on stderr. Set `TNY_MCP_TOKEN` to require an `Authorization: Bearer <token>` header. A non-loopback bind requires this token. Use a trusted network or a TLS proxy for remote access.

Tiny can also call another instance through its terminal. For example, with the default HTTP listener running:

```sh
curl -sS http://127.0.0.1:8080/mcp \
  -H 'Accept: application/json, text/event-stream' \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tny_ask","arguments":{"prompt":"Summarize the latest commit"}}}'
```

### Providers and verification

`OPENAI_API_KEY` takes precedence over ChatGPT. Realtime voice and Astra video uploads require an API key. Use `ANTHROPIC_API_KEY` or `OPENROUTER_API_KEY` for those providers. Compatible endpoints support `--wire-api responses` and `--wire-api chat`.

The cache hit rate is the share of input tokens the provider reused across all model calls in one turn. For example, `cache 0% hit 100% miss · 1500 written` means the provider reused zero tokens and saved 1,500 for possible reuse. Tiny reserves 0% and 100% for exact results. It shows `<0.1%` or `>99.9%` when rounding would hide partial reuse.

Tiny shows `cache n/a` for zero total input or missing or invalid read counts. It omits the write count if any call lacks valid write data. Use `tny ask --json` for `cached_input_tokens`, `uncached_input_tokens` and `cache_write_tokens`. Writes are part of uncached input.

On OpenAI Responses models that append instructions (GPT-6.2 and later), Tiny derives a stable cache key from the [developer message](docs/adr/0229-openai-prompt-prefix.md). ChatGPT login also sends that key in the `session-id` header for cache affinity. Tiny keeps conversation IDs and changing hints outside the reusable message. OpenAI requires at least 1,024 eligible tokens. Short prompts, policy changes and cache expiry can still cause misses. The Anthropic provider marks the last user or tool block for ephemeral caching and puts the budget hint after it.

```sh
nix flake check
nix develop -c make quality
nix develop .#rex -c make test-rex
nix develop -c make valgrind   # Linux
```

After changing job, session or goal code, run `nix develop -c make mutants SINCE=main` to check that a test notices each small wrong change to your lines. Without `SINCE` it checks all of that code, which takes hours.

## Tiny releases

After the native and workspace checks pass on main, CI publishes the tested
Linux x86-64, Linux ARM64 and macOS ARM64 archives with `SHA256SUMS` on
[GitHub Releases](https://github.com/thehumanworks/tny/releases). Each first-parent
commit after a change to `release.json` increments the patch number. For a
new series, update that version, the workspace version and the lockfile together.
Automatic patch tags include a version-only commit so source builds match the
downloads. Re-run the failed release job to resume an interrupted upload.

## Checking the interactive UI

`nix develop -c make quality` runs the terminal and MCP tests, reproducible input sequences and bounded TLA+ models against transitions generated by the Rust implementation. The live model interleaves input and partial revisions of two checks and a choice. The panel model covers dragging, redraws, resize, loss of focus, cancellation and submission. The screen model runs the renderer's output on a terminal that changes height like Ghostty or tmux, as a phone keyboard does. It checks that the input box and cursor stay visible and that each line appears exactly once in history or on screen. `make verify-steer` checks how a user, the UI and a turn race to send, stop and finish. `make verify-jobs` checks that a background job whose edits stopped partway can always be finished or reverted, and that an edit saved while they run is kept.

`nix develop -c make verify-concurrency` checks goal cancellation during scheduling, peer inbox publication and workspace snapshots during patch application or recovery. See [verification coverage and assumptions](tests/formal/README.md).

`nix develop -c make verify-cache` runs the [prompt cache model](tests/formal/Cache.tla) included in `make quality`. It checks routing and replay against loopback requests and compares cache counts and rendered TUI rows with the model's calculations.

Run `make test-ssh-pty` where an unprivileged OpenSSH server can allocate a PTY to exercise taps, edits and resizing through an SSH terminal. With [Verus](https://github.com/verus-lang/verus/releases) on PATH, `make verify-verus` checks the Rust helpers for key uniqueness, lookup, reply matching, user overrides, navigation, viewport bounds and integer sliders. Tested with Verus 0.2026.12.13.c2ee748.
