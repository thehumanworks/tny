# Using tny-ui in a host

Write a [versioned document](../crates/ui/README.md), let the active host collect the user's decision, then decide what to do with the result. The same file can be a read-only transcript, a terminal form, a native prompt or a browser card. No client needs an extra pane for these paths.

| Surface | How the user opens it | What happens on Submit |
| --- | --- | --- |
| Standalone, Linux or macOS | `tny-ui view review.tny.md` | Returns typed JSON to stdout after the viewer closes. |
| Tiny | Ctrl-G on a finished `tny-md` reply | Stages a literal, editable draft. Press Ctrl-G again for another occurrence. Sending is separate. |
| Claude Code 2.1.355 | Enable the [mod](../integrations/claude/README.md). Click controls in the response, or use Ctrl+X then Tab. | Stages a draft in Claude's existing composer. Enter text in the native field above the prompt. |
| Codex CLI 0.179.0 | Enable the MCP server below. The client presents eligible questions. | Returns a validated tool result to the calling agent. Codex supplies its own form layout. |
| Claude Code or Codex, full viewer | Start with the [one-command wrapper](../integrations/handoff/README.md). In an idle draft type `review cover` on the last line, then press Ctrl+G. | The viewer temporarily borrows the current screen. Return to an unsent draft, or cancel and keep the old bytes. |
| Pi 1.11.0 | Load the [extension](../integrations/pi/README.md). Open `/tny` or use `tny_review`. | The command stages a draft. A tool call returns typed data to the agent. Editing temporarily uses Pi’s editor area. |
| Pi Roam 1.11.0 | Install the [plugin](../integrations/roam/README.md) on the trusted server and open the tool card. | The authorized person gets a private, copyable draft for the originating conversation. The agent receives a preview acknowledgement. |
| A different host | Embed Rust or use [bridge v1](../crates/ui/BRIDGE.md). | Only a live owner can turn an event into a result. The caller chooses whether to stage a draft or return data. |

A preview never implies a decision. Only share data suitable for the destination. A tool submission can be visible to a model and retained in a host's history. Never use form data as code or authorization. Host applications must apply their own approval and effect-deduplication rules.

## Inspect a series

Use [a portable series](../crates/ui/README.md#plot-and-inspect-measurements) for a small inline chart. Pi displays read-only charts inline. A form with a series field opens in a review surface. The terminal and bridge support direct sample navigation. Claude and Roam offer labelled choices. Run `tny-ui check --target mcp review.tny.md` to predict whether a form-capable MCP client will get a preview.

For larger data, pipe JSON Lines into `tny-ui explore --field latency --unit ms --select` on a Unix terminal. The user can open the original record locally before submitting its ID. Keep the receipt's revision with the corresponding input snapshot.

## Install once

Run `tny-ui install --agent pi`, `tny-ui install --agent claude` or `tny-ui install --agent codex` with the desired CLI on PATH. See [installation, preview and removal](../crates/ui/README.md#install-for-an-agent). Pi gets an [inline dashboard renderer](../integrations/pi-inline/README.md) and MCP. Claude Code and Codex get MCP. The optional Claude mod, interactive Pi review tool, Pi Roam server plugin and same-screen launcher below are separate integrations.

## Try it locally

Build once from the repository root. The document examples and token files live under `crates/ui/examples`.

```sh
cargo build --locked -p tny-ui --bin tny-ui
export TNY_UI_BIN="$PWD/target/debug/tny-ui"
"$TNY_UI_BIN" render crates/ui/examples/documents/print.tny.md
"$TNY_UI_BIN" view crates/ui/examples/documents/cover.tny.md \
  --asset lake=crates/ui/examples/documents/lake.png --theme spruce
```

Choose one launch for your host. The extension and mod require a trusted local checkout.

```sh
TNY_UI_BIN="$TNY_UI_BIN" claude --plugin-dir "$PWD/integrations/claude"
TNY_UI_BIN="$TNY_UI_BIN" pi -e "$PWD/integrations/pi/index.ts"
integrations/handoff/tny-review --ui "$TNY_UI_BIN" \
  --bind cover=crates/ui/examples/documents/cover.tny.md -- codex
```

Omit those options on the next run to remove them. For the browser plugin, disable the plugin and remove the review thing in Roam. None of these adapters is included in the Rust package's dependencies.

## Native questions in Codex

Use an absolute path. For one launch, Codex can accept a config override.

```sh
codex -c "mcp_servers.tny.command=\"$TNY_UI_BIN\"" \
  -c 'mcp_servers.tny.args=["mcp","--prompt","auto"]'
```

For a persistent configuration, the equivalent entry in the user's chosen Codex config is below. Removing this table removes the server.

```toml
[mcp_servers.tny]
command = "/absolute/path/to/tny-ui"
args = ["mcp", "--prompt", "auto"]
tool_timeout_sec = 150
```

The agent can call `tiny_ui` with this JSON argument.

```json
{"source":"---\ntny: 1\n---\n## Review the proof\n<form id=\"proof\"><input id=\"title\" label=\"Title\" required /><check id=\"credit\">Include photo credit</check><button action=\"submit\">Submit</button></form>"}
```

The client must advertise the MCP form capability. Native field order, typography and interaction keys belong to Codex. Only simple forms with an unambiguous submit action can be projected. A conditional note, reset button, image or live output needs a richer surface. Such calls return a preview. To continue, finish the current tool call and use the explicit editor handoff or a standalone viewer. A tool must never wait for the user to open an external editor while it owns the turn.

## Limits and recovery

* A finished top-level `tny-md` fence activates only in hosts that have opted in. Use a separate host occurrence ID per block. Repeated source text is not an identity. An old transcript, partial reply, expired receipt or lost process cannot grant fresh input.
* Terminal controls use cells. Only host-bound images can produce Kitty packets or Unicode half blocks. The tested chat adapters use descriptive text for agent-authored image references. No URL or local file in a document is fetched.
* Claude Code's low-level transcript input lost multi-character bursts in the pinned release. The mod routes typing through the native Input and verifies the result before staging a draft. Use the keyboard path if mouse reporting is unavailable.
* Pi supports a focused custom component only on its TUI path. Print, JSON and RPC get previews. Pi Roam uses a separate browser plugin. Its SDK cannot attest which tab a person has open. A still-live receipt may be used by its owner in another tab, but returns only a private draft tied to its original review. A newer review replaces the old one.
* After cancellation, timeout, helper loss or an unknown result, start a fresh review. An external effect may require separate reconciliation. Never retry an old submit automatically.

## What the tests establish

See [the release workflow](ui-workflow.md). The pinned Linux suite runs actual Codex, Claude Code, Pi and Tiny terminals in disposable homes. A scripted provider or a loopback HTTP server drives each interaction. No paid inference or user login is needed. Pi Roam uses a loaded SDK worker and server facet, and a mounted React card in Chromium at 1,140 and 375 CSS pixels. A connected deployment, real phone, remote worker and full browser transcript are outside that test.

The pseudo-terminal tests supply protocol replies, including late and rejected responses. Separate tests run Kitty and xterm on an isolated virtual display, inspect the rendered colors and verify the final submission. Classic keeps the controls monochrome, so the only color in this fixture comes from the image. A Kitty upload should have more distinct colors than the maximum number of half blocks in this fixture. Removing a conditional image must return the screen to monochrome before the next input. A host drawing the Rust frames itself also needs to retire old placements when images move or disappear. Clearing a text row can leave a Kitty image on top of the new control.

These checks exercise software rendering on Linux. Physical devices and other graphics drivers can differ. Windows GNU, Apple Silicon and WebAssembly checks cross-compile code. They do not run foreign binaries.
