# Inline Pi dashboards

The CLI carries the TypeScript extension template, a compressed Rust WebAssembly module and license notices under `crates/ui/src/install`. It assembles one self-contained file at install time. Pi 1.11.0 runs it synchronously in its assistant Markdown transformer. It performs no filesystem access, network requests or subprocess launches to render a reply.

Run `tny-ui install --agent pi`, restart Pi, then ask for a dashboard. The installer also supports `--extension-only`. See [a complete assistant response](dashboard.txt) and the [setup guide](../../crates/ui/README.md#install-for-an-agent). To collect responses, use the separate [review tool](../pi/README.md).

The transformer adds a short TUI prompt hint. It processes complete, top-level, read-only `tny-md` blocks in assistant messages, including on replay. Original text stays in model context and session history. During streaming Pi can show the markup. Interactive or invalid documents stay source. Images use descriptions. The renderer considers up to eight blocks in 64 KiB of Markdown and up to 96 rows per block at 12 to 160 columns. It caches 24 views and drops them at session start.

## Rebuild the embedded engine

The separate Cargo workspace builds the portable engine from this checkout with terminal features disabled. Rebuild after changing the vocabulary or layout, regenerate notices and check the output. Installing tny-ui only needs the bundled module.

From this directory, with Rust 1.94.1 and the wasm32-unknown-unknown standard library installed, run

```sh
cargo build --locked --target wasm32-unknown-unknown --release --target-dir target
python3 -c 'import gzip,pathlib; p=pathlib.Path; p("../../crates/ui/src/install/inline.wasm.gz").write_bytes(gzip.compress(p("target/wasm32-unknown-unknown/release/tny_pi_inline.wasm").read_bytes(),mtime=0))'
{ cat ../../LICENSE; cargo metadata --format-version 1 --locked | python3 ../../nix/notices.py; } > ../../crates/ui/src/install/notices.txt
```

Verify with `make ui-host-check` at the repository root. The installer tests use real Claude Code, Codex and Pi in temporary homes. They exercise extension discovery, automatic MCP registration, width changes, draft editing and restored history. For a quick check on Node 26, run `node checks.mjs /path/to/installed/tny-inline.ts` in this directory.
