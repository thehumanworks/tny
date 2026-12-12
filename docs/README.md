# Operating tny

See the [quick start](../README.md) and [decision record](adr/0224-one-terminal.md).
Earlier ADRs describe earlier releases. The current product has one native
agent loop.

## Credentials and instructions

Set the API key in the environment. Never put it in a prompt, instructions,
URL or settings file. The CLI unsets the selected credential variable before
starting shell commands. A process running with your permissions can still
access other credentials and files. Shell output may be sent to the model.

A named profile can supply defaults in `~/.tny/settings.json`. For example,
`tny --provider local ask 'Run the checks'` can use the following profile.

```json
{
  "local": {
    "base_url": "http://127.0.0.1:8080/v1",
    "wire_api": "chat",
    "api_key_env": "LOCAL_API_KEY",
    "default_model": "local-model"
  }
}
```

Explicit options take precedence over environment variables and profile
defaults. The CLI loads `~/.tny/AGENTS.md` and the instruction files from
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

`tny context list` reports up to 16 entries, the next index and the most
recent provider input token count when available. The agent decides when to
change the view. A context limit, failed request or step limit ends the turn
with an error, leaving saved history available. The harness never calls a
model to summarize or select history.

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
| OAuth, subscription backends and vendor launchers | Set credentials for a native OpenAI-compatible HTTP endpoint. |
| Full-screen TUI and browser runtime | The native CLI has an interactive line prompt and batch mode. |
| Automatic release jobs, website generator, language packages and Nix modules | Build with make or the pinned flake. The native executable and optional C library have separate install targets. |

### C clients

`make install-lib PREFIX=...` installs the header, shared library and pkg-config
metadata. The public ABI 1.5 record layouts and symbols remain. Check
`tny_runtime_get_capabilities` for available features. Embedding supports
native HTTP text turns, usage events, cancellation, saved sessions, explicit
instructions, the review preset and reasoning effort. A library client never
implicitly gains process execution. Retired toolkit, execution helper, host
callback, custom tool, steering and ACP operations report unsupported.
Handle ownership stays on the creating thread except for cancellation.
See [the C client test](../tests/client.c).
