# Tiny for Apple

Open the sample, change **Parallel workers** and press **Prepare draft**. Edit the result. You can do this without an account, network connection or model.

![Native SwiftUI rendering of the sample release checks and retry form](sample.png)

## macOS 14 or newer

Use a Mac with Xcode 16 or newer selected and the Rust toolchain from the [workspace](../../Cargo.toml). From the repository root, run:

```sh
apps/apple/build.sh
open target/Tiny.app
```

The script builds a local, ad-hoc signed app containing the matching `tny` binary. The app uses the same Tiny configuration as the CLI. If you need to sign in, run `target/debug/tny login` first. With a custom `CARGO_TARGET_DIR`, use that directory in place of `target`.

Choose **Connect to Tiny** and select a trusted workspace. Try asking “Show a comparison card for two build strategies, then a form to choose one.” **Send** or **⌘ Return** sends the composer to the configured provider. Normal usage charges can apply. Connecting alone does not send anything. Use **Stop** to interrupt. Each new window starts independently.

The macOS client runs one `tny ask --ui` process per turn and resumes only the session ID it received. It uses the workspace instructions and configured agent. The native surface omits the terminal tool and denies command requests. There are no tool approvals, file attachments or automatic skill expansions. A form submission edits the draft. It cannot send it or grant permission. Disconnecting clears the transcript in this window. Saved sessions remain with Tiny and can be resumed from the CLI.

## iPhone and iPad

The iOS 17+ build is an **offline reviewer**. It shares the SwiftUI views and Rust engine. It has no remote runtime or credentials. Use an Apple Silicon Mac with Xcode, XcodeGen and rustup:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
apps/apple/build.sh ios
open apps/apple/Tiny.xcodeproj
```

Choose the Tiny scheme and an arm64 simulator. To run on a device, select your development team and a unique bundle ID. Regenerate after Rust or project changes. Xcode links the device or simulator archive in the repository's `target` directory.

## Review a file or pasted reply

Use the document menu while offline. Open a [standalone document](../../crates/ui/examples/documents/print.tny.md), or paste a complete assistant message containing `tny-ui` cards or `tny-md` fences. Use **Copy draft** to take the edited text to another client. Importing starts a fresh local review. It does not reconnect to the originating session.

- Text is UTF-8, limited to 1 MiB and 32 documents per reply. The [document limits](../../crates/ui/README.md) also apply.
- The app displays plain prose, headings, native controls, tables and inline charts. Images use their alt text. Host-local series references require a dataset this client does not have.
- Partial replies are read-only. Only a successful final reply activates controls. A new turn retires prior controls. There is no persistent UI state or cross-device sync.

## Implementation and tests

The [Rust client crate](../../crates/apple) links `tny-ui` with default features off. One opaque handle owns one reply, its card canvas and a session per validated form. Swift owns presentation, focus, scrolling and draft editing. Named gestures go back to Rust for validation and draft generation. [Bridge.h](Bridge.h) is a private synchronous interface. All calls happen on the main actor. No terminal frames or pointer coordinates cross it.

The host reads a literal UTF-8 prompt on stdin through EOF. Its stdout is JSON Lines. A `reset` clears the current preview, a `delta` appends `text`, and `done` supplies the authoritative `output`, nullable `session_id` and nullable `error`. Require a successful exit and a single error-free final event. A failed or interrupted stream cannot become a live reply.

```sh
cargo test --locked -p tny-apple
apps/apple/build.sh test
```

The second command builds the macOS app, checks the bundle, lays out the sample at two widths, tests cancellation and malformed streams, and runs two real CLI turns against a local fake provider. It uses a temporary workspace and requires no login.
