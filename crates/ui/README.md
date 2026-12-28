# tny-ui

Write a short Markdown document with native controls. Render it in a terminal, pass it to a host through JSON lines, or run the Rust layout engine in your own event loop. You can use all three without Tiny, a model, a login or a display server.

## Install for an agent

Install the CLI with `cargo install tny-ui --locked` (Rust 1.94.1 or newer). Agent installation is available from 1.1.2.

Choose one command after installing this CLI at a stable path. The selected agent must be on PATH for MCP registration. Add `--dry-run` to preview the command and paths without writing files or running an agent.

```sh
tny-ui install --agent pi
tny-ui install --agent claude
tny-ui install --agent codex
```

Restart the selected agent. Each command registers the user-level stdio server `tny` with the absolute path of this executable. No background daemon is required. On Unix, Claude Code and Codex use `mcp --prompt auto`. Eligible forms use the host prompt where supported. The separate Claude transcript mod is optional and is not installed by this command.

Pi 1.11.0 gets direct access to the MCP tool and a self-contained extension at `~/.pi/agent/extensions/tny-inline.ts` (or under `PI_CODING_AGENT_DIR`). Ask Pi to “show a dashboard for three of four passing tests.” A short prompt hint guides the agent to emit a complete `tny-md` block. The extension renders read-only dashboards between paragraphs, including after resizing or reopening the conversation. It leaves forms to the separate review tool. It does not execute markup, capture input or change saved messages.

- `tny-ui install --agent pi --extension-only` installs the inline renderer alone, without an MCP server or a Pi CLI invocation. This also works on platforms without the Unix MCP driver.
- `tny-ui install --agent pi --mcp-only` registers the tool without installing the renderer.
- Running the same command again keeps a matching setup. To change executable paths or replace a different installation, inspect existing settings first. The installer refuses a conflicting server name or extension file.
- To remove just the server, use the relevant host command, `pi mcp remove tny`, `claude mcp remove --scope user tny` or `codex mcp remove tny`. To remove the Pi renderer, delete the installed `tny-inline.ts` file and restart Pi.

## Try a review

From this repository, build only the UI and ask for a title.

```sh
cargo build --locked -p tny-ui --bin tny-ui
UI=target/debug/tny-ui
"$UI" view --text '<form id="cover"><input id="title" label="Title" required /><button action="submit">Submit</button></form>'
```

Type a title. Press Tab, then Enter. The viewer returns a single JSON result after restoring the terminal. Escape cancels and returns `{"status":"cancelled"}`. The result is data for the caller. It never sends a chat message or authorizes an external action.

Save this as `review.tny.md`. The first three lines select the format.

```text
---
tny: 1
---
## Print a proof
Check the quantity before ordering.

<form id="proof">
  <slider id="copies" label="Copies" min="1" max="10" value="3" />
  <check id="rush">Express delivery</check>
  <when for="rush"><text tone="accent">Arrives tomorrow</text></when>
  <row>
    <button action="submit">Review</button>
    <button action="cancel" variant="secondary">Cancel</button>
  </row>
</form>
```

```sh
"$UI" check review.tny.md
"$UI" render review.tny.md --width 48
"$UI" view review.tny.md --theme spruce
"$UI" view - < review.tny.md > answer.json
"$UI" render --text '<button action="submit">Submit</button>'
```

Use `cargo install --locked --path crates/ui` for a local install. From an extracted package use `cargo install --locked --path .`. The CLI is `tny-ui`. The Rust crate name is `tny_ui`.

| What you need | Command or API |
| --- | --- |
| Read a file, standard input or a short snippet | `render FILE`, `render -` or `render --text TEXT`. Only `--text` can omit the header. |
| Edit a form | `view FILE`, `view -` or `view --text TEXT`. A Unix terminal must be available. |
| Check several files in a build | `check --json FILE...` writes one JSON line per input, with a nonzero exit on failure. `check --json -` reads one file. |
| Get ordered validated nodes | `compile FILE` returns a versioned document. `components` returns the registry. |
| Find controls in finished chat text | `fences -` reads up to 1 MiB and returns zero-based UTF-8 byte ranges. The end is exclusive. Invalid candidates contain no source. |
| Own the screen in another language | `bridge --stdio` uses one private process per controller. See [the protocol](BRIDGE.md). |
| Offer a simple form in a supporting client | `mcp --prompt auto` requests native MCP form elicitation. `mcp` alone previews. |

`view` and the POSIX MCP and paired-viewer drivers run on Linux and macOS. Windows can build the parser, renderer, checker, JSON bridge and non-interactive CLI. The portable Rust core has no terminal dependency. The non-Linux checks are cross-compiles. They do not exercise keyboard input on those systems.

## Write a document

In a finished assistant reply put the complete file, including the header, in a top-level `tny-md` Markdown fence. Prose can precede, follow or separate fences. Each occurrence is independent, even when its text repeats. A host must never infer a button from ordinary chat or from a partial response. Inside an opted-in file, code spans and fenced code remain examples. Keep top-level components at the margin. Indent children for readability. If a list, quote or indentation makes a code boundary ambiguous, move the tag outside the list or write an explicit fenced example.

| Components | Composition |
| --- | --- |
| `stack`, `row`, `box`, `divider` | Arrange children in order. A row stacks when it cannot fit. Set `gap="0"`, `"1"` or `"2"`. Give a box a `title`. |
| `text`, `image`, `progress`, `output` | Emphasize a phrase, name an asset with alt text, show an integer percentage or mirror a field using `for`. |
| `series` | Plot an ordered trend or labelled bars. An `id` inside a form makes one sample selectable. |
| `input`, `check`, `choice`, `option`, `slider` | Collect single-line strings, booleans, a stable option value or null, and bounded signed 32-bit integers. Put options directly inside a choice. |
| `form`, `when`, `button` | Group named fields, reveal display-only content for a checked box, or choose `submit`, `reset` or `cancel`. A standalone button uses the implicit form `reply`. |

Use at most one form per document. Write attributes in double quotes and use bare `checked` and `required` flags. Names start with an ASCII letter and use up to 48 ASCII letters, digits, underscores or hyphens. Buttons default to their action as their ID. Keep all IDs distinct. Give a changed field a new ID and a changed overall purpose a fresh instance. A named choice only retains an edit if its option survives. A changed label, removed option or tightened slider range requires review. Edit the highlighted field or press Enter on it to confirm. Reset alone cannot clear that requirement. Removed controls do not contribute values.

The compiler rejects unknown markup, scripts, callback attributes, invalid bindings and terminal control characters. There is no JavaScript, path lookup, CSS or expression evaluation in the document. Limits are 16,384 UTF-8 bytes, 256 nodes, depth 12, 512 bytes per label or alternative description, and 1,024 bytes per single-line value. Keep confidential data out of reviews.

Tab and Shift-Tab move focus. Left and Right adjust or edit. Space toggles a checkbox. Enter activates a focused button. Page Up and Page Down scroll. A mouse-reporting terminal also supports clicks and slider drags. Bracketed paste is text. Newlines in pasted field values are rejected. Close an inert review with Enter or Escape.

## Plot and inspect measurements

Pipe one JSON object per line. Give each record a unique string `id` and name a numeric top-level field. The same command works for up to 10,000 rows, 16,384 bytes per line and 4 MiB total.

```sh
printf '%s\n' '{"id":"r1","latency":10}' '{"id":"r2","latency":900}' '{"id":"r3","latency":12}' |
  tny-ui explore --field latency --unit ms --width 40
```

Use `--select` in place of `--width 40` to review the snapshot on a Unix terminal. Space jumps to the maximum and minimum. Click a column or press Left or Right to inspect exact samples. Home and End jump to the endpoints. Enter opens and closes the original record locally. Tab to **Submit sample** and press Enter. Escape cancels. Only the receipt goes to stdout. Pass `--revision 7` to identify an existing snapshot, or omit it to use the opening time in microseconds.

```json
{"status":"submitted","dataset":"stdin","revision":7,"values":{"sample":"r2"}}
```

IDs use 1–64 UTF-8 bytes on one line, without surrounding whitespace, double quotes or backslashes. A malformed record, duplicate ID or exceeded limit stops the whole snapshot. The error identifies the offending row or input limit. Numbers use finite double precision.

For a small document, supply comma-separated `values` with a label and a unit. A trend accepts up to 1,024 samples. Use `mode="bars"` for up to 16 signed bars. Bars and selectable series require one unique entry in `ids` per value. Read-only trends default to one-based positions.

```tny-md
---
tny: 1
---
<form id="trace">
  <series id="sample" label="Latency" unit="ms" values="10,900,12" ids="r1,r2,r3" />
  <button action="submit">Stage sample</button>
</form>
```

For a read-only Pi dashboard use the series on its own, omitting `id`. See [the trend and bars example](examples/documents/series.tny.md). When samples outnumber columns, the top row shows each column's high and the bottom row its low. JSON card trends use the same reduction and print the positions of the overall extrema.

Rust hosts can replace inline `values` and `ids` with `ref="requests"` and call `Document::bind_series("requests", ids, values)` before opening a session. The binding stays out of the serialized document. Supply a fresh document and higher revision to replace a snapshot. A missing binding displays a message and prevents submission of that field.

## Themes and images

Classic uses white ink on black, visible focus, shape and text. Spruce and Cobalt are bundled alternatives. Use `tone="muted"` or `"accent"`, `weight="bold"` and `variant="secondary"` to specify intent. The host picks the palette.

Pass a partial design token file to `--tokens FILE`. The supported DTCG subset uses opaque sRGB `color` tokens named `canvas`, `ink`, `muted`, `border`, `accent` and `onAccent`. The `space` tokens `gap` and `pad` accept integer cells from 0 to 2. A value can reference another token of the same type. Invalid ranges, contrast, alias cycles or unknown names fail validation. `Theme::with_tokens` returns a new theme so an embedder can retain the previous one on error.

```json
{
  "color": { "accent": { "$type": "color", "$value": "{color.ink}" } },
  "space": { "gap": { "$type": "number", "$value": 1 } }
}
```

```sh
"$UI" check crates/ui/examples/themes/*.tokens.json
"$UI" view crates/ui/examples/documents/cover.tny.md \
  --asset lake=crates/ui/examples/documents/lake.png --theme cobalt
```

An agent writes `<image ref="lake" alt="Sunset over a lake" />`. The host explicitly binds the file. Unbound references keep their descriptions. The interactive viewer uses a short Kitty query when a direct graphics-capable terminal is plausible. It starts with a fallback and only accepts a timely affirmative reply. Without confirmation it uses coloured Unicode half blocks on true-colour or 256-colour UTF-8 terminals, then the description. A multiplexer disables the direct probe. Redirected output, `NO_COLOR` and limited terminals keep a text transcript. No ASCII-art conversion is used. Controls and prose remain cells in every mode.

`render` cannot read terminal replies. It defaults to Unicode or text. Pass `--images kitty` there only if the calling host has already confirmed support. `--images unicode` and `--images text` limit the presentation further. The interactive viewer restores terminal settings on normal exit, unwind and catchable termination. A forced kill such as SIGKILL cannot run cleanup.

## Embed without Tiny

Use a dependency like `tny-ui = { path = "path/to/crates/ui", default-features = false }`. This omits Tokio, terminal I/O and PNG decoding. See `examples/portable.rs` for an external consumer. The host allocates a distinct live instance for each session, message and block, and verifies its revision and unique event ID.

```rust
use tny_ui::{document, ui::{Event, Images, Outcome, Session, Theme}};

let doc = document::snippet(r#"<button action="submit">Submit</button>"#).unwrap();
let mut review = Session::new(doc, "session7:message3:block1", 1);
let frame = review.render(48, 12, &Theme::default(), Images::Text);
assert!(frame.plain().join("\n").contains("Submit"));

// Translate a real user action in the host's own event loop.
let decision = review.handle(Event::Activate).unwrap();
assert!(matches!(decision, Some(Outcome::Submitted { .. })));
assert!(review.handle(Event::Activate).is_err());
```

Draw `frame.rows` yourself, or use `plain()` and `ansi()` to preserve cell geometry. Use `review.transcript(72)` for a complete text reading with labels, values and accessible descriptions. Redraw after input, resize or replacement. Use hits relative to the latest viewport. Pass `Images::Kitty` only after the host confirms the protocol. `Session::replace` requires a strictly newer revision. `Session::answer` validates a complete external form with a unique submit button. The host must separately authorize and deduplicate external effects. Never reopen a saved receipt as live input.

Interactive hosts can use `Session::render_copyable`, `Canvas::chat_copyable` or `Stream::with_copy`. Match a physical pointer press against `CopyButton::at(x, y)` in the latest frame's `copies` or the permanent rows' `Stream::take_copies()`. Coordinates are zero-based terminal cells. Send the button's source text to the host clipboard. With the terminal feature, `clipboard::copy` uses local utilities or writes OSC 52 to the supplied terminal descriptor. Clipboard actions stay outside document events and submissions. Hosts can build read-only expandable headers with `Section::terminal` and `Section::reasoning`.

When you own an alternate screen, set `theme.base_ansi()` before clearing a row or the screen on a color terminal with background-color erase. Reset the style after drawing. This keeps empty space and text on the same canvas. Clearing a text row alone can leave an old Kitty image in place. Retire moved or hidden images before drawing the next controls. A host that only owns a region must restrict updates to that region.

Build reusable recipes by composing the existing tags. For a new primitive, extend the trusted Rust registry in `src/document/components.rs`, the validation rules and the layout recipe in `src/ui/layout.rs`. Add typed state and events if interactive. Test narrow, wide and text presentations and regenerate the editor vocabulary. Hosts that cannot preserve the semantics must display a preview.

## Native forms with MCP

Run `tny-ui check --target mcp --json review.tny.md` to predict eligibility for a client with form support. A valid document that requires a preview exits with status 1 and reports `T201`, a `reason` and a suggested `next` step. Charts, images and live outputs require a full viewer. At runtime the MCP server also checks client capabilities and prompt mode. A preview includes the reason and next step in its structured result.

Configure `tny-ui mcp --prompt auto` as a stdio server. Call `tiny_ui` with `{"source":"..."}` containing the complete document. Simple input, check, choice and integer slider fields can use the client's native form if it advertises that capability. The server validates all returned values. It represents an empty choice explicitly. Dynamic bindings, images, ambiguous buttons, reset actions, display-only documents and unsupported clients produce a preview. The host decides how to display it.

The result distinguishes `submitted`, `cancelled`, `declined`, `timeout` and `preview`. Only a validated submission carries field values. No decision can be inferred from a preview or failed call. The timeout is 120 seconds by default. Set `--timeout SECONDS` after `--prompt auto` for a value from 1 to 1800.

## Existing JSON cards

`tny-ui demo`, `view file.json` and `render < file.json` still accept the original cards. The paired viewer remains optional. It is for a caller that specifically wants a separate terminal for JSON reviews.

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

### JSON card controls

| Task | Keyboard | Mouse or touch |
|---|---|---|
| Navigate | Tab / Shift-Tab, ↑ / ↓, Home / End | Tap any row of a control |
| Set an integer | ← / → | Tap ‹ or ›, tap the track or drag |
| Toggle a check or choice | Space or Enter | Tap the label again to clear |
| Read a long card | PgUp / PgDn | Wheel or tap Back / More |
| Finish a form | Ctrl-S or Esc | Submit or Cancel |

Mobile terminals must forward taps as SGR mouse events. Dragging needs motion reports. Tap the track or use the step buttons on clients that only report taps. The layout reflows after rotation or a keyboard resize. Use `"density":"roomy"` for taller buttons. Kitty graphics are optional. Text, charts and controls use terminal cells.

### Compose a JSON card

* Use a short unique `id` and `title`. Add a `badge` and one `accent` from `sky`, `mint`, `lilac`, `amber` or `rose`. The viewer adapts its colors to terminals that answer the background query.
* Compare same-unit numbers in `bars`. Negative values extend left of zero. Use `metrics` for label/value pairs and `units` to map metric labels to units. Use `trend` for an ordered series with optional `"units":{"trend":"ms"}` and `progress` for a known percentage from 0 through 100.
* For a selectable chart, give two or more bars and choices identical labels in the same order, with no checks or slider. Each bar becomes the corresponding button. Space stages a selection. Move focus to compare another value and preview its reply. Integer comparisons show a difference where exact, and fractional comparisons show both measurements.
* Show a sequence with `"steps":[["Compile","done"],["Test","active"],["Ship","pending"]]`. Use `blocked` to mark a problem. Put headers first in `table`. Use `text` for a short Markdown explanation.
* Use `choices` for a single reply, `checks` for independent options and `slider` for a bounded integer. Use distinct labels and short literal replies.
* Supply 1–12 cards of at most 32 KiB each. For an existing PNG, the host can add a sibling `image` object with `alt` text and a base64 `png` string up to 2 MiB. The tool accepts no image paths or URLs. The viewer shows the caption without graphics support.

### Keep a live JSON form stable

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

### Embed JSON cards in Rust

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
assert!(printed.is_empty());
assert!(stream.card.render(40).iter().any(|row| row == "The build is ready."));
assert_eq!(stream.card.controls(), 2);
assert_eq!(stream.card.answers()[0]["checks"][0]["checked"], true);
stream.finish(None, 40);
```

Append the first group of rows from `frame` to history once. The rows following a live form stay with it until archived. Redraw `stream.card.layout` and the temporary tail in order, and use only the latest hit targets. After each frame and `finish`, drain `stream.card.take_change()`. Show its notice and apply any draft replacement only to text your composer still owns. Tiny preserves edits on either side of that text and stops replacing it when the user edits inside. After an explicit send, `stream.take_card()` moves the current controls into history so late updates cannot reopen them in this answer.

The stream API works in-process. The stdio MCP server receives a complete `tools/call` request. It does not receive partial model tokens. A harness can issue the tool call early and continue streaming prose in its own transcript while the viewer waits for input.
