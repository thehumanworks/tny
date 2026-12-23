# Review in the current terminal

This optional launcher lends the terminal to the full tny-ui viewer when **you** open your external editor. It works from the idle Claude Code or Codex composer on Unix with Python 3.11 or later. It changes `VISUAL` for one child process. No profile installation or extra pane is involved.

From the repository root, choose the local files to expose for this launch.

```sh
cargo build --locked -p tny-ui --bin tny-ui
integrations/handoff/tny-review \
  --ui "$PWD/target/debug/tny-ui" \
  --bind cover=crates/ui/examples/documents/cover.tny.md \
  --asset lake=crates/ui/examples/documents/lake.png \
  -- codex
```

Substitute `-- claude` for Claude Code. More harness options go after the command. Additional `--bind NAME=FILE` arguments can expose other reviews. Use `--theme spruce` or `--tokens FILE` before the separator.

1. Wait for the composer to finish loading. Put `review cover` on the last line and press Ctrl+G. The name must match a bound file. Text above that line stays in the draft.
2. Edit in place with Tab, arrows and Space. Press Enter on Submit to return an unsent summary. Escape leaves the original bytes unchanged.
3. Inspect the returned draft in the harness. Only send if you choose to.

An ordinary draft goes to your original `VISUAL` or `EDITOR`, with `vi` as the last fallback. Pass `--editor 'code --wait'` to choose an editor for this launch. Arguments are split using shell quoting and passed directly to the executable. Shell expressions are not evaluated.

The launcher snapshots the files you explicitly bind in a private temporary directory. Restart the launcher for changed files. Only a regular single-link draft of at most 1 MiB can be replaced. The wrapper checks its identity, modification times and bytes immediately before a same-directory atomic rename. A changed draft or failed viewer stops the edit. The host must still provide one writer. A non-cooperating process could race the final filesystem operation.

This command is a user action from the idle composer. A running tool call must never wait for Ctrl+G. Exit the harness and start it normally to stop using the wrapper. An uncatchable kill can leave the temporary scope on disk.
