# Tiny

Tiny is a programmable agent with a Rust kernel and a Lua controller the agent can change during a session. Use `/harness` to inspect it and `/rollback` to undo a change.

```sh
nix run . -- login
nix run .
```

Open a Kitty graphics terminal or Rex. Sign in with ChatGPT in the browser. Use `tny login --device` over SSH. Tiny 1.0 starts with fresh accounts and sessions. Your earlier data stays in place.

**Commands run with your permissions on the selected host.** Use a trusted workspace. Add `--permission-mode ask` to review each agent call. Ephemeral runs can still change files.

| Action | Shortcut |
| --- | --- |
| Find files, skills or prompts | `@`, `$`, `/` |
| Choose a model or reasoning effort | `/model`, `/effort` |
| Insert a newline without sending | Ctrl-J |
| Steer the agent while it works | Type and press Enter |
| Send a message after the current turn | `/queue` |
| Run a task alongside the current one | `/spawn` then Ctrl-T to switch |
| Delegate a persistent goal | `/goal TEXT` then `/goals start` |
| Interact with an answer | Ctrl-G |
| Paste an image or attach media | Ctrl-V, `/attach` |
| Talk with the agent | Ctrl-R |
| Resume or quote a previous session | `/resume`, `/recall` |

For [persistent goals](docs/goals.md), run `tny goals serve` in a trusted workspace to keep working after closing the TUI. From another terminal, try `tny goals add 'Check the release checklist and report blockers'`. Use `/goals` or `tny goals list` to see progress, review evidence and questions. The same ledger is available over JSON lines and a local socket with a Python client.

A message you send while Tiny works joins the running turn before its next model request, after the current commands finish. If the turn ends first, the message starts the next one. Use `/queue` to keep a message for a turn of its own. Audio and video attachments always get their own turn. Ctrl-C stops the turn and discards messages that are still waiting. See [how steering works](docs/adr/0230-steering.md).

You can interact with an answer while Tiny is still writing it. Tap a control to draft a reply, or press Ctrl-G, navigate with Tab or the arrows, toggle with Space and press Enter to return to the composer. Only you send the draft. Tiny keeps your selection when a control moves. If an option disappears or its reply changes, review the draft before sending.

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

### Save a harness as an agent

After a turn finishes, inspect the controller with `/harness`. Use `/harness save reviewer` to save a named copy or `/harness save global` to make it the default for new conversations across workspaces. `/harness list` shows saved names. `/harness load reviewer` installs a copy in the current session; `/rollback` undoes that installation. To restore the built-in default, run `/harness reset` then `/harness save global`.

```sh
tny --agent reviewer
tny --agent reviewer ask 'Review the staged changes'
tny harness save reviewer --resume last
tny harness save global --harness my-controller.lua
tny harness list
```

Saving replaces the named Lua file in `~/.tny/agents/`, not your messages, memory, permissions or credentials. Only save controllers you trust. `--agent NAME` and `--harness FILE` override the global default. Resuming uses the session’s own copy, even if a saved agent changes.

`OPENAI_API_KEY` takes precedence over ChatGPT. Realtime voice and Astra video uploads require an API key. Use `ANTHROPIC_API_KEY` or `OPENROUTER_API_KEY` for those providers. Compatible endpoints support `--wire-api responses` and `--wire-api chat`.

The cache hit rate is the share of input tokens the provider reused across all model calls in one turn. A first request can show 0% while it writes a [reusable prefix](docs/adr/0229-openai-prompt-prefix.md). If any call lacks cache data, Tiny shows `cache n/a`. Use `tny ask --json` for the token counts.

On OpenAI Responses models that append instructions (GPT-6.2 and later), Tiny keeps session IDs and changing hints outside the reusable developer message. A routing key derived from that message stays the same across sessions with the same policy. The Anthropic provider marks the last user or tool block for ephemeral caching and puts the budget hint after it. Short prompts, policy changes and cache expiry can still cause misses. Tiny reports the provider’s actual reads, not writes or estimated savings.

```sh
nix flake check
nix develop -c make quality
nix develop .#rex -c make test-rex
nix develop -c make valgrind   # Linux
```

## Tiny releases

After the native and workspace checks pass on main, CI publishes the tested
Linux x86-64, Linux ARM64 and macOS ARM64 archives with `SHA256SUMS` on
[GitHub Releases](https://github.com/thehumanworks/tny/releases). Each first-parent
commit after a change to `release.json` increments the patch number. For a
new series, update that version, the workspace version and the lockfile together.
Automatic patch tags include a version-only commit so source builds match the
downloads. Re-run the failed release job to resume an interrupted upload.

## Checking the interactive UI

`nix develop -c make quality` runs the terminal and MCP tests, reproducible input sequences and three TLA+ models against transitions generated by the Rust implementation. The live model interleaves input and partial revisions of two checks and a choice. The panel model covers dragging, redraws, resize, loss of focus, cancellation and submission. The screen model runs the renderer's output on a terminal that changes height like Ghostty or tmux, as a phone keyboard does. It checks that the input box and cursor stay visible and that each line appears exactly once in history or on screen. The models are bounded. `make verify-steer` checks a fourth model, in which a user, the UI and a turn race to send, stop and finish.

Run `make test-ssh-pty` where an unprivileged OpenSSH server can allocate a PTY to exercise taps, edits and resizing through an SSH terminal. With [Verus](https://github.com/verus-lang/verus/releases) on PATH, `make verify-verus` checks the Rust helpers for key uniqueness, lookup, reply matching, user overrides, navigation, viewport bounds and integer sliders. Tested with Verus 0.2026.12.13.c2ee748.
