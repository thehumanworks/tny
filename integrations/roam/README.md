# Tiny reviews

A Pi Roam 1.11.0 plugin that displays a checked `tny: 1` document in a tool result.
Open the review, edit its fields and submit to get a **private draft** in that
card. Copy the text to share it. Discarding the review returns no answers.
The agent receives a preview acknowledgement only. No automatic send,
composer edit, terminal handoff or approval takes place.

## Check a clean copy

Use Node 26.15.1, npm, a Rust toolchain for this checkout, and Chromium. Run
from the Tiny repository root. The temporary copy isolates npm dependencies
and the SDK's disposable test host. These checks require no Roam account.
The initial dependency download needs registry access.

```sh
set -eu
cargo build --locked -p tny-ui --bin tny-ui
export TNY_UI_BIN="$(realpath "${CARGO_TARGET_DIR:-target}/debug/tny-ui")"
export CHROMIUM_BIN="$(command -v chromium)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cp -R integrations/roam "$tmp/plugin"
cd "$tmp/plugin"
npm ci --ignore-scripts --no-audit --no-fund
npm run check
npm test
```

With dependencies already installed, run the following from the plugin
directory with the same two absolute paths exported. The SDK registration
hook loads published TypeScript sources. The worker and browser tests use the
actual Rust bridge executable.

```sh
./node_modules/.bin/pi-roam plugin check . --json
./node_modules/.bin/tsc -p .
node --import @earendil-works/pi-roam/v1/testing/register --test --test-timeout=90000 test/server.test.ts
node --import @earendil-works/pi-roam/v1/testing/register test/browser.mjs
```

The tests stage plugin source outside the SDK's own dependencies, as a
separate host installation would. Roam 1.11 rejects a harness contract loaded
from inside the plugin's own `node_modules` as a private package path.
The server tests load the server facet, run Roam's kindServer, load the worker tool registration and
check real caller permissions, concurrent answers, cancellation, replacement,
deletion and unavailable helpers. The browser test mounts the React card in
Chromium at 1140 and 375 CSS pixels. Playwright connects its actions to the
same kindServer API as the authorized person. The suite exercises the card
component outside the Roam shell. It simulates a lost and restored route,
checks draft retention for the same person and clears that draft on identity
change. It does not exercise a connected deployment,
a remote worker or the full transcript's rendering and placement.

## Use with an existing Roam server

1. Give the trusted server an absolute `TNY_UI_BIN` pointing to a local
   `tny-ui` binary with bridge v1. The helper runs on the server. No paths
   or commands come from the document.
2. On the intended Pi, use `pi-roam plugin install /absolute/path/to/roam`
   for this plugin directory. Enable **Tiny reviews** in Plugins. The
   plugin defaults off. The harness and transcript plugins must be enabled.
3. In the **session's own** Settings, create a Tiny reviews thing as the
   person who will review. The session's agents need the offer permission.
   A thing created higher in the workspace tree cannot bind this session.
4. Ask the agent to use `tny_review`. Its arguments are `review` (the thing
   ID) and `source` (the entire Markdown document, including its header).
   Supply one submit button. For example, use the contents of
   `crates/ui/examples/documents/print.tny.md`.
5. To stop reviews, remove the thing or disable the plugin. To remove the
   local source, use `pi-roam plugin remove /absolute/path/to/roam`.

## Who can act

The server records the human creator and original workspace from Roam's
making hook. It verifies the worker's session at presentation. The worker
takes the conversation and call IDs from Durable's tool execution context.
Each subsequent action checks the authenticated person and workspace, the
server-held occurrence token and both IDs. Submitted drafts carry the
server-recorded destination. Browsers cannot choose a different destination.
The initial form and its defaults are visible to transcript readers, so keep
sensitive data out of the document itself.

Roam's tool card reports its session and call ID. Its server methods cannot
attest which conversation tab the browser currently displays. An authorized
owner can use their **own still-live** receipt from another tab. This returns
only their private draft for the original conversation. A newer review on
that thing, even in a different conversation, immediately retires the older
receipt. Copying an expired or consumed receipt cannot reopen it.

One live review per thing, at most 32 helpers per server plugin instance.
Each expires after 15 minutes. A server restart, lost helper, missing
permission or superseded review requires a fresh invocation. Invalid or
unsupported inputs never synthesize decisions. Multiple submit targets and
display-only documents get a preview. If a rendered preview would omit rows
or exceed 16 KiB, the full validated source appears as literal text. This
adapter displays Markdown as
plain text with headings and uses image descriptions. It does not load
assets. If that loses information needed for the decision, review the source
in the full viewer before proceeding.
