# Operating tny

See the [quick start](../README.md), [agent loop](adr/0224-one-terminal.md)
and [interactive CLI](adr/0225-interactive-cli.md).
Earlier ADRs describe earlier releases. The current product has one native
agent loop.

## Credentials

Run `tny` in a terminal to use the full-screen UI. Type `/help` for commands.
`TERM=dumb` uses a line prompt. Piped input and `tny ask` run a single turn.

Use `tny login` or `/login` for ChatGPT. A browser on the same machine
returns to tny automatically. `tny login --no-browser` prints the link without
opening it. Keep the link private. When reconnecting, it can include your
saved email as an account hint.

`tny login work` creates or reauthorizes a separate registration. Use
`tny login default` to return to the original account. `tny status` shows
the active credential without calling OpenAI. The CLI only sends ChatGPT
credentials to the public OpenAI Responses API. An explicit API key takes
precedence. Unset `OPENAI_API_KEY` to use a saved ChatGPT login.

The default registration is stored in `~/.tny/openai-auth.json`, named ones
in `~/.tny/openai-accounts/`. Tokens refresh on demand. `tny logout` attempts
revocation and clears local tokens for the selected account. Use
`tny logout --forget` to remove that registration too. Neither deletes the
stable host ID in `~/.tny/openai-host-id`. Protect these files like API keys.
The C library continues to use caller-supplied credentials.

If using an API key, set it in the environment. Never put it in a prompt, instructions,
URL or settings file. The CLI unsets the selected credential variable before
starting shell commands. A process running with your permissions can still
access other credentials and files. Shell output may be sent to the model.

### Sign in from a phone or another computer

1. In your SSH terminal, run `tny login --device` or use `/login --device` in
   the TUI. Append a name, such as `work`, to select a separate registration.
2. Open the printed link on your other device and complete ChatGPT sign-in.
3. Copy the full final URL from the browser address bar. It starts with
   `http://127.0.0.1:` and includes `/auth/callback?` and a query string.
   The page may fail to load because that address points to the other device.
4. Paste it into the same waiting terminal and press Enter. Terminal echo is
   disabled during sign-in. Use an interactive SSH session (`ssh -t` when
   running a remote command) to keep the paste hidden.

The callback URL contains a one-time authorization code. Only paste it
into the login you started. Never put it in a shell command, prompt or chat.
A paste also works during ordinary interactive login. The listener stays on
loopback. Ctrl-C cancels the attempt and the link expires in tny after ten
minutes. If you restart, use the new link and its matching callback.

### Workspace access errors

Each [OpenAI registration](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions)
belongs to one ChatGPT account and workspace. If the browser shows
`3p_login_workspace_scope_denied`, press Ctrl-C in tny to stop waiting for
the browser callback.

- For the same workspace, run `tny login`, press Enter to reconnect, and
  select the original ChatGPT account in the browser.
- For a different workspace or a stale registration, run `tny login personal`
  or `/login personal` with a **previously unused name**. This opens a new
  registration and keeps the old one. An existing name reuses its registration.
- If a new registration also fails, check that the selected workspace allows
  third-party sign-in and ChatGPT plan usage. Share the request ID with
  OpenAI support if the denial persists. Keep sign-in links and tokens private.

## Provider settings

The CLI accepts OpenAI-compatible services through `--provider NAME`. The
name selects a profile in `~/.tny/settings.json` and the prefix for
environment variables. For example, `my-gateway` uses `MY_GATEWAY_API_KEY`,
`MY_GATEWAY_BASE_URL` and `MY_GATEWAY_MODEL`.

| Provider | Default API root | Default model | Default protocol |
| --- | --- | --- | --- |
| `openai` | `https://api.openai.com/v1` | `gpt-6.3-astra` | `responses` |
| `openrouter` | `https://openrouter.ai/api/v1` | `openai/gpt-6.3-astra` | `responses` |
| Other names | Supply a base URL | `default` | `chat` |

Use the API root as the base URL. tny appends `/responses` or
`/chat/completions`. Each provider uses its own API key variable. Changing
only `--base-url` keeps the selected provider's key.

For example, this file makes `tny --provider openrouter` use Responses and
configures a second service for `tny --provider local`.

```json
{
  "openrouter": {
    "wire_api": "responses",
    "default_model": "openai/gpt-6.2-sol"
  },
  "local": {
    "base_url": "http://127.0.0.1:8080/v1",
    "context_window": 32000,
    "wire_api": "chat",
    "api_key_env": "LOCAL_API_KEY",
    "default_model": "local-model"
  }
}
```

Explicit options take precedence over environment variables and profile
defaults. `--wire-api chat` or `--wire-api responses` overrides the protocol
for one invocation. Choose a model that supports tool calls. When resuming a
session, select the provider and model again. If you previously configured
OpenRouter as a generic profile, set `"wire_api": "chat"` to keep using
Chat Completions.

## Instructions and memory

The CLI loads `~/.tny/AGENTS.md` and the instruction files from
the nearest repository root down to the workspace. Outside a repository the
search extends to the filesystem root. `--system-prompt` appends instructions.
Memory is a separate key-value file at `~/.tny/memories.json`. The same memory
commands work in the CLI and in an agent turn.

## Sessions and results

Each saved turn has a detached child process and an exclusive session lock.
Killing the caller alone allows the turn to finish. Interrupting the caller
with Ctrl-C requests cancellation, including the current shell process group.
The single-threaded caller forks before opening a provider connection.
`TNY_ISOLATE=0` and ephemeral turns run in the caller.

The session directory is `~/.tny/sessions/<workspace hash>/<id>/`. A snapshot
is atomically replaced before commands and after results. The final snapshot
is flushed before return. This protects against a runner crash. Power loss can
lose an intermediate snapshot. Resume reports an unanswered call as interrupted
with unknown outcome. Check the filesystem before trying that operation again.

Each terminal call runs a fresh `sh -c` with closed input. It returns an exit
code and combined stdout and stderr. The timeout defaults to 120 seconds.
Set `timeout_s` to 1 through 86400. Use redirection for output over 16 MiB,
which terminates capture and the command. The first 8192 bytes of text are
shown inline. Larger or binary output is available under the session's
`results/` directory or via `tny context read @HANDLE` in ephemeral sessions
(up to 1 MiB total retained there). Message and handle reads page by byte
offset. Binary pages use base64. Session files are limited to 256 MiB.

## Context budget

The CLI tells the agent how full the active context is on every request.
The default budget is 258,000 tokens. Set it to fit your model and endpoint.
`--context-window N` takes precedence over the provider's environment variable
(such as `OPENAI_CONTEXT_WINDOW` or `OPENROUTER_CONTEXT_WINDOW`), then
`context_window` in the provider's settings. Use a positive integer. This
setting doesn't change the provider's limit.

The percentage uses the last request's input tokens, including cached input,
plus an estimate for new content at three serialized bytes per token. On a
fresh view tny estimates the whole request. It recalibrates when the provider
reports usage. `tny context list` reports the last input count when available,
the budget and percentage alongside up to 16 entries and the next index.

At 85% (219,300 tokens by default), tny suggests a handover. The agent can
run `tny context compact 'Goal, constraints, progress, next steps'` alone
to keep only that note, or append message indices to retain evidence.
`tny context clear` also removes the note. Forking leaves the parent unchanged.
Only the agent changes the view. Estimates can be off, and one large input
can exceed a provider limit before the agent sees a warning. A failed request
ends the turn with saved history available. There is no automatic compaction.

## Upgrading from c06661b0

The old tree is available with `git worktree add --detach ../tny-old c06661b0`.
Back up state before resuming older sessions. Plain text sessions, indices,
tool results, working selections and memory use the existing paths. Historical
tool calls remain history. Resuming rewrites the snapshot in the reduced
format. Old per-turn accounting and integration metadata may be lost.
Multimodal messages are unsupported. Finish any old runners before switching.

| Previous feature | Current behavior |
| --- | --- |
| Tool profiles, Python cells, extension SDKs, MCP and ACP | One terminal. Use ordinary host commands or scripts. The old profile variable has no effect. |
| Background jobs, worker pools, workflows and remote adapters | Use the host's scheduler or shell utilities. There is no built-in job supervision. |
| Subscription backends and vendor launchers | Use ChatGPT sign-in for OpenAI Responses or a key for an OpenAI-compatible endpoint. |
| Previous terminal dashboard and browser runtime | The CLI has a small full-screen TUI and batch mode. |
| Automatic release jobs, website generator, language packages and Nix modules | Build with make or the pinned flake. The native executable and optional C library have separate install targets. |

### C clients

`make install-lib PREFIX=...` installs the header, shared library and pkg-config
metadata. For OpenAI-compatible services, leave `provider` empty or set it
to `openai` and pass `api_key`, `base_url`, `model` and `wire_api` directly.
For OpenRouter, use the API root and a provider-qualified model from the table
above. The library defaults to Responses and does not read CLI profiles.

The public ABI 1.5 record layouts and symbols remain. Check
`tny_runtime_get_capabilities` for available features. Embedding supports
native HTTP text turns, usage events, cancellation, saved sessions, explicit
instructions, the review preset and reasoning effort. A library client never
implicitly gains process execution. Retired toolkit, execution helper, host
callback, custom tool, steering and ACP operations report unsupported.
Handle ownership stays on the creating thread except for cancellation.
See [the C client test](../tests/client.c).
