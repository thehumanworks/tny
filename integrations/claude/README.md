# tny-ui for Claude Code 2.1.355

This local mod supports the fullscreen terminal on Linux. Enable it for one session with a trusted build of the CLI.

```sh
cargo build --locked -p tny-ui --bin tny-ui
TNY_UI_BIN="$PWD/target/debug/tny-ui" claude --plugin-dir "$PWD/integrations/claude"
```

Run in a workspace you trust. The mod launches the installed `tny-ui` helper by argument vector. Set `TNY_UI_BIN` to its absolute path or leave it unset to use a trusted PATH. It changes no global configuration. Start Claude without `--plugin-dir` to remove it.

Ask for one complete top-level `tny-md` fenced document, including its `tny: 1` header. For example, a completed assistant message can contain the following block between paragraphs.

````markdown
```tny-md
---
tny: 1
---
## Guide cover
<form id="cover">
  <input id="title" label="Title" required />
  <check id="credit">Add photo credit</check>
  <button action="submit">Submit</button>
  <button action="cancel">Cancel</button>
</form>
```
````

## Review and edit

Click a checkbox, option, slider or button in the reply. After a click, Tab moves within the reply, arrows adjust choices and sliders, and Enter activates the focused button. Escape returns focus to the prompt. To edit text, click the **native field above the prompt**. Press Enter to apply the edit, or select another control to apply it while moving on.

For keyboard-only interaction, press **Ctrl+X**, then **Tab**, to focus the controls above the prompt. Tab and Shift+Tab move through these controls. Enter acts on the current field or button. Use **More fields** for longer forms. **Submit** appends an editable draft to any existing composer text. Drafts start with `Reviewed · ` so a label like `/clear` or `!echo` remains part of the answer. It never sends a message or grants permission. **Cancel** discards the form edits. When a reply contains more than one review, choose **Next review** after completing the first.

The transcript Client in this version can lose a burst of text and can route a bracketed paste to the composer. The mod disables text entry in the Client and uses Claude's native Input above the prompt. Check the field has the `⏎ apply` hint before typing or pasting. Images show their descriptions. Display-only documents use the full text renderer at the available width. If the renderer cannot deliver a complete preview within 65,536 characters, Claude displays the original fenced source.

## Scope and recovery

Only a newly completed main turn can open a review. Ordinary code, open fences and unvalidated documents pass through. Claude gives identical fences the same content identity. The mod binds each occurrence to a fresh render-only identifier in the matching assistant message. It checks the session, latest message, live control and event again before acting. Claude retains the original message in its transcript. Archived blocks stay read-only.

The helper receives the completed text over stdin to find validated fences, then accepts events over private pipes. The mod reads the latest assistant message to bind a review and checks the composer before appending a draft. It never evaluates code in a response. Closing, rewinding, starting another turn or losing the helper retires the review. Request a fresh response after an interruption.

## Verification

Run `python3 tests/ui_claude.py /absolute/path/to/claude target/debug/tny-ui` from the repository root. The verifier uses Python 3, tmux, an isolated Claude home and a local scripted Messages endpoint. It requires version 2.1.355. Select `--only plugin` for validation and the Claude plugin runner, `--only probe` to reproduce the unsupported Client text path, `--only live` for the mod on the real terminal, `--only boundaries` for long previews, command-looking labels and reset, or `--only disabled` for normal rendering without the mod. The replay checks compare the exact final draft after repeated bursts, Unicode and bracketed pastes. No external service or user profile is required.
