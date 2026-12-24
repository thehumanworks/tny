# tny-ui bridge v1

Use this interface if your app owns the terminal, editor or browser view. Spawn `tny-ui bridge --stdio` with private pipes. Keep the process for a review. A host can pass up to eight `--asset name=file.png` options at launch. A document can only refer to those names.

## First frame

Send one JSON object per line. Flush the line. Read one matching response before sending more work.

```json
{"v":1,"id":1,"op":"hello"}
```

Copy `result.session` from the response into each following request. It identifies this helper lifetime and confers no authorization. Use a unique `instance` for each occurrence in a new, finished reply. Keep the same ID only for a revision of that occurrence.

```json
{"v":1,"id":2,"session":"FROM_HELLO","instance":"turn7:block1","revision":1,"op":"open","source":"---\ntny: 1\n---\n## Ready?\n<button action=\"submit\">Submit</button>","viewport":{"width":48,"height":12}}
```

On success the envelope contains `v`, `id`, `ok:true` and `result`. Use `result.document` for semantic native widgets, `result.frame` for cell-based layout, or `result.plain` for strings. A frame has ordered rows of styled spans, visible `hits`, `focus`, a zero-based `cursor`, `images`, the first visible row `top` and the total row count. Each hit has an ID, x, y and width. Use only the latest geometry. The response includes the document on open and replacement.

Only send the next request when the user actually activates the focused control.

```json
{"v":1,"id":3,"session":"FROM_HELLO","instance":"turn7:block1","revision":1,"op":"input","event":{"type":"activate"}}
```

A completed form returns `result.outcome` containing `status:"submitted"`, a form `id` and a typed `values` object. `result.draft` is a human-readable string for an editable composer. Cancellation returns `{"status":"cancelled"}` with no answers and a null draft. A live result has a null outcome. Reading `values` or displaying a preview never consumes a decision.

For a `series` field, `values` starts at null and submission requires a sample ID from the current revision. Keep the result's instance and revision with that ID. A `series` hit carries the sample ID in `option`. High and low rows point to their respective extrema. Selecting a dense column shows nearby exact samples. Use `left` and `right` to step, `home` and `end` for the endpoints, or `toggle` to alternate maximum and minimum. Resizing preserves the selection. Replacement always clears it, even if the same ID recurs. The bridge accepts inline data. Use the Rust binding or `tny-ui explore` for a local snapshot.

## Requests

| Operation | Additional fields | Effect |
| --- | --- | --- |
| `hello` | None beyond version and request ID | Get the lifetime and limits. |
| `open` | `source`, optional `viewport` | Validate a complete document and create the only live instance. |
| `render` | `viewport` | Replace the viewport and prepare a frame. Omitted viewport keys use defaults. |
| `transcript` | None beyond the current address | Read `result.text` for the entire document, wrapped to the current width. This leaves focus and hit targets intact. |
| `replace` | `source` plus a **higher** revision | Apply a complete valid update and reconcile compatible edits. |
| `input` | `event` | Apply a single user event and prepare the next frame or return an outcome. |
| `answer` | `values` | Accept a native form with one submit button and exactly one typed value for every field. The caller owns the user gesture and validation of the originating view. |
| `close` | None beyond the current address | Discard the live review. No decision is implied. |

The viewport defaults to `{"width":72,"height":40,"theme":"classic","images":"text","ansi":false}`. Choose 1–512 cells per side and up to 65,536 cells in total. Pass optional `tokens` as an object. An invalid viewport leaves the previous one intact. Only a trusted terminal host that explicitly requests `ansi:true` should interpret the additional `result.ansi` strings. The helper never probes the terminal. Supply `images:"kitty"` only after confirmation, `"unicode"` for true-colour half blocks, or `"text"` for descriptions. Leave images at text for transcript storage. The structured frame excludes terminal command bytes.

An event is an object with a snake_case `type`. The following forms cover the v1 event set.

* Move with `next`, `prev`, `up`, `down`, `left`, `right`, `home`, `end`, `page_up` and `page_down`.
* Edit with `{"type":"text","text":"Lumière"}`, `backspace`, `delete`, `toggle` or `{"type":"set","id":"copies","value":4}`. Keep paste as one text event. It cannot press a button.
* Use `focus` and `blur` when the host gains or loses focus. A pointer event takes `{"type":"pointer","x":3,"y":4,"phase":"down"}`. Subsequent phases are `drag` and `up`.
* `activate` follows the focused control. `submit` is for a host's explicit submit control. `reset` restores defaults. `cancel` ends the review without returning edited values.

## Recovery and limits

The parent process owns authorization, occurrence identity and stale UI rejection. Use increasing request IDs from 1 to 2^53 − 1. The request ID is also the event ID. Revisions use the same numeric range. Instance identifiers are 1–128 printable ASCII bytes without spaces. A helper retires a completed or closed instance and remembers at most 1,024 opened instances.

Requests and responses are limited to 1 MiB each, excluding the final LF. The server drains an oversized line before processing another. An unterminated line at EOF does nothing. A normal error is `{"v":1,"id":7,"ok":false,"error":{"code":"stale","message":"…"}}`. An unparseable or oversized request can have a null ID. Validate both version and ID. If a response exceeds the limit the server discards the review.

An `event` validation error leaves the review live. Replace your current view with `error.state` before accepting input. It has the same fields as a render result, including the updated focus, notices and hit targets. A duplicate, stale or expired event is never a reason to send the same decision under a new ID. On EOF, process loss, mismatched responses or unknown completion, stop accepting input. Keep the transcript inert. Require an explicit fresh review before starting again. A host that performs external work still needs separate permission and its own deduplication.
