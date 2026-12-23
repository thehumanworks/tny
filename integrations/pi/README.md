# tny-ui for Pi 1.11.0

For read-only dashboards in assistant replies, run `tny-ui install --agent pi` and restart Pi. The [inline renderer](../pi-inline/README.md) and MCP registration are independent of this interactive review tool. Load this tool too when the agent needs to collect form answers.

Use the desktop terminal client provided by `@earendil-works/pi-coding-agent@1.11.0`. Pi supplies its own extension imports. No extension package installation or account setup is needed for the local example.

From the repository root, build the CLI and enable this extension for one run.

```sh
cargo build --locked -p tny-ui --bin tny-ui
TNY_UI_BIN="$PWD/target/debug/tny-ui" pi -e ./integrations/pi/index.ts
```

Run `/tny` for a local review. Type a note, press Tab, toggle with Space, then Tab to **Stage reply** and press Enter. Inspect the unsent draft before sending it. The fixed `Reviewed · ` prefix keeps slash and shell-like labels literal. Escape cancels. You can also type `/tny <button action="submit">Looks good</button>`. The command interprets inline text as v1 markup and never opens a path. Omit `-e` on your next launch to remove the integration. Without `TNY_UI_BIN`, Pi looks up `tny-ui` on its process PATH. Use an absolute path to a trusted executable.

## Tool calls

An agent can call `tny_review` with a single `source` string containing the complete file including its header. Pi owns the terminal and temporarily replaces the editor with a focused review. The tool result stays in the transcript. The answer goes back to the calling agent as a tool result, without a new user message. Only share information suitable for the agent and its session history.

- Tab and Shift-Tab move focus. Left and Right change a choice or slider. Space toggles a checkbox. Enter activates the focused button. Escape cancels. The keyboard guide reflects Pi's configured bindings.
- Pi provides the theme, keyboard events, cursor and redraw. The Rust helper validates the document, lays out rows and processes one event at a time. Images use their descriptions. Regular terminal mode uses keyboard input. Fullscreen also forwards primary presses on controls.
- A submission returns JSON with `status: "submitted"`, the form `id`, and typed `values`. Cancellation returns only `{"status":"cancelled"}`. The host's separate result `details` carry version 1, validated source, the document, status and outcome. Existing draft text stays in Pi's editor. An answer never grants permission to perform an external effect.
- Print, JSON and RPC calls return an inert preview with no outcome. If the preview exceeds 512 rows or 65,536 characters, a notice points to the full validated source in the tool details. In print mode the CLI ordinarily shows the agent's final text. Invalid documents, repeated call IDs and lost helpers return an unavailable result with no outcome. Start a fresh interaction to retry. Replayed tool results are display-only.

## Verify

With the pinned `pi`, Node.js, Python 3 and tmux on PATH, run `python3 tests/ui_pi.py target/debug/tny-ui` from the repository root. The Linux test uses a temporary home, real Pi and tmux, and a scripted in-process provider with no external model. Select `--only probe` to test the host API alone, or use `regular`, `fullscreen`, `print`, `json` or `rpc` to replay a single production path. The terminal tests cover resize, Unicode, bracketed paste, submission, cancellation, duplicate calls, invalid input, helper loss and explicit recovery.
