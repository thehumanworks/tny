# tny Markdown for VS Code

Open a `*.tny.md` file and choose **tny Markdown** if VS Code still shows Markdown in the status bar. In an empty document, invoke **Insert Snippet** and choose `tny-submit` for a single button, `tny-cover` for text and a checkbox, `tny-print` for a choice and slider, or `tny-build` for a progress report. The cover shows a description until the host supplies an image named `lake`.

The extension highlights components and reports the first error in each open document in **Problems**. Install the v1-capable `tny-ui` executable on the extension host's PATH. In a trusted workspace the extension passes unsaved text over stdin to `tny-ui check --json -` after a short pause. It never opens a viewer, loads images or submits forms. The checker runs locally without a model or network connection. The CLI decides whether the document is valid. TextMate highlighting is a guide and can differ on incomplete Markdown.

For command-line diagnostics run `tny-ui check --json document.tny.md`. Each file gets one JSON line. An error includes `code`, `message`, one-based `line` and a one-based `column` counting Unicode scalars. A nonzero exit means at least one document failed. Run `tny-ui components` to see supported tags, attributes and example names. Write attribute values in double quotes and use `required` and `checked` as bare flags. Wrap example tags in code spans or fences. Indentation inside a layout is formatting, including after blank lines. At the document root, move ambiguous indented controls to the left margin. Put named fields inside one form and give each control a unique ID.

## Build and install locally

From the repository root with Node.js 22 or newer, the editor tests use the compiled CLI. The first test requires no npm packages. The second also runs the VS Code TextMate engine with the pinned development dependencies.

```sh
cargo build --locked -p tny-ui --bin tny-ui
node integrations/editor/test.mjs target/debug/tny-ui
npm ci --ignore-scripts --prefix integrations/editor
node integrations/editor/test.mjs target/debug/tny-ui --textmate
cd integrations/editor
npx --yes --package=@vscode/vsce@4.1.1 vsce package --no-dependencies
```

In VS Code, choose **Extensions → Install from VSIX** and select the local archive. To remove it, uninstall **tny Markdown** from Extensions. A standalone TextMate editor can use `tny.tmLanguage.json` for syntax alone.

After changing the Rust registry or any example under `crates/ui/examples/documents/`, rebuild the CLI, run `node integrations/editor/generate.mjs target/debug/tny-ui` from the repository root and rerun the tests. The offline test compares generated files with the checked-in copies, then runs the real CLI and the diagnostic adapter with a simulated VS Code document API.
