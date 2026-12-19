# Tiny

Tiny is a terminal agent with a Rust kernel and a Lua controller the agent can change during a session. Use `/harness` to inspect it and `/rollback` to undo a change.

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
| Run a task alongside the current one | `/spawn` then Ctrl-T to switch |
| Interact with an answer | Ctrl-G |
| Paste an image or attach media | Ctrl-V, `/attach` |
| Talk with the agent | Ctrl-R |
| Resume or quote a previous session | `/resume`, `/recall` |

Run `tny rex install && rex config reload` for Rex shortcuts and trusted resume. Tiny discovers skills and prompts in `.agents/skills` and `.agents/prompts` in your project and home directory. Type `/help` for more.

```sh
tny --remote dev@host --remote-cwd /work/app
tny ask --json 'Run the smallest relevant test'
tny --provider anthropic ask 'Review this change'
tny --provider local --base-url http://localhost:8000/v1 --model my-model
```

`OPENAI_API_KEY` takes precedence over ChatGPT. Realtime voice and Astra video uploads require an API key. Use `ANTHROPIC_API_KEY` or `OPENROUTER_API_KEY` for those providers. Compatible endpoints support `--wire-api responses` and `--wire-api chat`.

```sh
nix flake check
nix develop -c make quality
nix develop .#rex -c make test-rex
nix develop -c make valgrind   # Linux
```
