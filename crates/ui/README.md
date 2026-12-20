# Tiny UI

Turn a model's structured answer into terminal cards. The calling model picks the components. The Rust library validates the data, lays it out in terminal cells and handles input. It needs no Tiny process, model credentials, session store or second inference call.

## Try it

From the repository root, run `cargo run --locked -p tny-ui -- demo` or `nix run .#tny-ui -- demo`. Install just the tool with `cargo install --locked --path crates/ui`. The terminal adapter supports Linux and macOS, including a shell reached over SSH.

* `tny-ui demo` opens an interactive sample with fictional data.
* `tny-ui view file.json` opens one form and prints its result when the terminal closes.
* `tny-ui render < file.json` draws once. Redirect stdout for plain text.
* `tny-ui schema` prints the tool description and JSON Schema.

## Give an agent one tool

Start `tny-ui listen work` in a spare terminal pane. In the agent's MCP configuration, start the same executable with `mcp work`. A common configuration is

```json
{
  "mcpServers": {
    "tiny-ui": { "command": "tny-ui", "args": ["mcp", "work"] }
  }
}
```

Both processes need the same machine, user and temporary directory. Use a different name for each independent pane. Pairing uses a local Unix socket in a private directory. The viewer owns the terminal and the MCP server reserves stdout for JSON-RPC. A harness that already owns the terminal can embed the library directly.

Call `tiny_ui` with one object. For example, the following form presents a measured comparison and collects one decision.

```json
{
  "cards": [{
    "id": "runs",
    "title": "Build time · seconds",
    "badge": "CI",
    "accent": "mint",
    "bars": [["Linux", 9], ["Mac", 6]],
    "slider": {"name": "Workers", "min": 1, "max": 8, "value": 3},
    "checks": [["Keep logs", true]],
    "choices": [["Linux", "Use Linux"], ["Mac", "Use Mac"]]
  }]
}
```

A display-only call returns `{"status":"displayed"}` immediately. A form waits for **Submit** or **Cancel**. Use a client timeout long enough for the user to decide. Only one form can be active per viewer. A second call cannot replace it. An MCP cancellation discards the pending edits.

A submitted result in `structuredContent` looks like

```json
{"status":"submitted","answers":[{"id":"runs","slider":{"name":"Workers","value":3},"checks":[["Keep logs",true]],"choice":["Linux","Use Linux"]}]}
```

All check values are explicit. An unselected choice is `null`. Cancel returns `{"status":"cancelled"}` with no answers. Treat literal replies as data. The UI never executes them or grants permission to perform an action.

For a headless harness, use `"args": ["mcp"]`. This returns a `preview` with plain text and, if supplied, an MCP image block. Have the host present the result and collect its own input. A preview is never a user decision.

## Use the controls

| Task | Keyboard | Mouse or touch |
|---|---|---|
| Navigate | Tab / Shift-Tab, ↑ / ↓, Home / End | Tap any row of a control |
| Set an integer | ← / → | Tap ‹ or ›, tap the track or drag |
| Toggle a check or choice | Space or Enter | Tap the label again to clear |
| Read a long card | PgUp / PgDn | Wheel or tap Back / More |
| Finish a form | Ctrl-S or Esc | Submit or Cancel |

Mobile terminals must forward taps as SGR mouse events. Dragging needs motion reports. Tap the track or use the step buttons on clients that only report taps. The layout reflows after rotation or a keyboard resize. Use `"density":"roomy"` for taller buttons. Kitty graphics are optional. Text, charts and controls use terminal cells.

## Compose a card

* Use a short unique `id` and `title`. Add a `badge` and one `accent` from `sky`, `mint`, `lilac`, `amber` or `rose`. The viewer adapts its colors to terminals that answer the background query.
* Compare same-unit numbers in `bars`. Negative values extend left of zero. Use `metrics` for label/value pairs and `units` to map metric labels to units. Use `trend` for an ordered series and `progress` for a known percentage from 0 through 100.
* Show a sequence with `"steps":[["Compile","done"],["Test","active"],["Ship","pending"]]`. Use `blocked` to mark a problem. Put headers first in `table`. Use `text` for a short Markdown explanation.
* Use `choices` for a single reply, `checks` for independent options and `slider` for a bounded integer. Use distinct labels and short literal replies.
* Supply 1–12 cards of at most 32 KiB each. For an existing PNG, the host can add a sibling `image` object with `alt` text and a base64 `png` string up to 2 MiB. The tool accepts no image paths or URLs. The viewer shows the caption without graphics support.

## Keep a live form stable

For changing forms, give the card and each control a stable ID. Put the card ID first and send the controls before secondary details. A check or choice can be used as soon as its item closes, even inside an unfinished list. A slider needs its complete object. Strings, numbers, replies and missing values are never filled in.

```json
{
  "id": "build",
  "title": "Build options",
  "checks": [{"id": "lint", "label": "Lint", "checked": false}],
  "slider": {"id": "jobs", "name": "Workers", "min": 1, "max": 8, "value": 3},
  "choices": [{"id": "apply", "label": "Use settings", "reply": "Use these settings"}]
}
```

Use the object inside `cards` for a tool call. In a streamed chat, write one object per line in a `tny-ui` fence. To revise it, send the **complete** card again with the same card ID. The previous version stays interactive until its replacement validates. Leaving out a control removes it. Repeating the card with display-only data retires the controls.

* IDs are scoped to a card. Use 1–64 bytes and keep them unique across control types. Use a new ID if the meaning changes. Named answers include the ID. Compact pairs still work and return pairs. Their identity follows the label, or the name for a slider without an ID.
* A reorder or label change keeps focus and edits on the same named control. New defaults cannot add themselves to an existing draft. If a slider range shrinks, the nearest valid value is shown with a notice.
* Removing a control, changing its kind or changing a choice’s reply clears the old decision. The next key cannot activate a different option in its place. A drag continues only over the same slider, range and track geometry.
* A bad replacement leaves the last valid version intact. If the first record turns out to be invalid, its provisional controls are withdrawn. An interrupted stream can keep fully received controls.

## Embed in Rust

Use `tny-ui` as a path or Git dependency. Set `default-features = false` to use the card parser, renderer and action API without Tokio, image decoding or a terminal driver.

```rust
use tny_ui::{Action, tool::Document};
let args = serde_json::json!({"cards":[{"id":"build","checks":[["Lint",false]]}]});
let mut document = Document::parse(args)?;
let frame = document.canvas.layout(42, 12);
assert!(!frame.hits.is_empty());
document.canvas.action(Action::Toggle);
assert_eq!(document.canvas.answers()[0]["checks"][0][1], true);
# Ok::<(), anyhow::Error>(())
```

Use `tool::definition(true)` to register the tool. With the terminal feature, feed zero-based events to `panel::Panel::event` and redraw with `Panel::draw`. A host with complete JSON snapshots can use `Document::update` or `Panel::update`. Each validates the whole document before changing anything. Redraw the panel before accepting more input. No update submits a form.

### Stream an answer

For chat, include `tny_ui::GUIDE` in the model instructions and feed deltas into `Stream`. The example pauses inside the array, accepts a tap, then delivers the next control and the rest of the answer.

```rust
use tny_ui::Stream;

let mut stream = Stream::default();
stream.push("~~~tny-ui\n");
stream.push(r#"{"id":"build","checks":[{"id":"lint","label":"Lint","checked":false},"#);
let (printed, tail) = stream.frame(40);
assert!(printed.is_empty() && tail.is_empty());
let layout = stream.card.layout(40, 10);
let draft = stream.card.touch(layout.hits[0], 4, false);
assert_eq!(draft.as_deref(), Some("Lint"));

stream.push(r#"{"id":"tests","label":"Tests","checked":false}]}"#);
stream.push("\n~~~\nThe build is ready.\n");
let (printed, _) = stream.frame(40);
assert_eq!(printed, ["The build is ready."]);
assert_eq!(stream.card.controls(), 2);
assert_eq!(stream.card.answers()[0]["checks"][0]["checked"], true);
stream.finish(None, 40);
```

Append the first group of rows from `frame` to history once. Redraw the temporary tail and `stream.card.layout` together, and use only the latest hit targets. After each frame and `finish`, drain `stream.card.take_change()`. Show its notice and apply any draft replacement only to text your composer still owns. Tiny preserves edits on either side of that text and stops replacing it when the user edits inside. After an explicit send, `stream.take_card()` moves the current controls into history so late updates cannot reopen them in this answer.

The stream API works in-process. The stdio MCP server receives a complete `tools/call` request. It does not receive partial model tokens. A harness can issue the tool call early and continue streaming prose in its own transcript while the viewer waits for input.
