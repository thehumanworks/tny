# Portable UI checkpoints

Start with `nix develop --no-update-lock-file`. Run `make ui-preflight` to
record Git, Python, Cargo, Rust and the checkout, then `make ui-fast` for
the two feature sets and checkpoint checks. Cargo can prime its locked
cache on the first run. Use `CARGO_NET_OFFLINE=true make ui-fast` once
the dependencies are cached. Keep real services and paid tests opt-in.

Before a release, enter `nix develop .#ui --no-update-lock-file` and run `make ui-release`. It includes
`nix flake check --no-update-lock-file` on the source snapshot. Require the complete host,
quality and packaged-consumer checks. If a dependency is missing,
the ticket remains open. Do not publish from a verification job.

Pick one unblocked ticket, read its dependencies and inspect the current diff.
From the repository root, run `python3 tests/ui_checkpoint.py resume THE-5`
before continuing an existing ticket. Review the objective, paths, evidence and
next command alongside the actual diff. Resume only reads and prints JSON.
Never pipe the output to a shell.

## Record a check

Use Git and Python 3.11 or later. Save at the first failing example, after a
fix and before handing off. For example, run the checkpoint tests with

```sh
python3 tests/ui_checkpoint.py save THE-5 \
  --objective 'Verify checkpoint recovery after interruption' \
  --scope tests/ui_checkpoint.py tests/test_ui_checkpoint.py docs/ui-workflow.md \
  --evidence 'Offline tests in disposable Git repositories' \
  --next 'git status --short' \
  --check python3 -B tests/test_ui_checkpoint.py -v
```

Put `--check` last. Save runs the supplied argument list directly, once. Use
a test target for a group of checks. Output stays on the terminal. Repeat
`--evidence` to record observations, prior failures, or paths to logs. Keep
credentials out of arguments and notes. Record simulations and skipped cases
explicitly. A successful command only proves the checks it actually ran.

Each save replaces the latest ticket record in `.cache/ui/THE-5.json`. Copy
results to the ticket before the next save. Use one writer per ticket. Pass
`--dir PATH` after the ticket on both commands for another location outside
the checked paths. Save writes a pending record before starting the check.
It flushes each replacement to a temporary file and renames it atomically.

## Read the result

| Exit | Meaning |
| --- | --- |
| 0 | The recorded command succeeded on this revision and scope. |
| 1 | The command failed, could not start or is pending. Omitting `--check` saves pending work. |
| 2 | The checkpoint is stale, missing or invalid, or Git could not verify it. |
| 130 | The operator interrupted the command. Resume to inspect the saved state. |

The record binds the base commit to a SHA-256 digest of the declared relative
paths, staged and unstaged diffs, and non-ignored untracked names, modes and
contents. Symlinks contribute their target text. Include relevant fixtures and
dependencies in scope. Changes outside that scope do not invalidate a local
check. If the base or digest changed, compare the saved record with the
current work, review any changes and save a fresh run. A check that changes
its own inputs cannot record a pass.

## Reproduce a release candidate

The standalone loop uses Git, Python 3.11 or later, Node.js and Cargo.
The workspace minimum is Rust 1.94.1. The locked Nix shell supplies the
native compilers, linters, tmux, TLC, OpenSSH, Python and Node.js. Prime the
locked Cargo dependencies once. Then the fast loop is offline.

```sh
nix develop --no-update-lock-file
cargo fetch --locked
CARGO_NET_OFFLINE=true make ui-fast
```

If the linker reports a missing fragment of `outputs/out/lib` and the
checkout path contains spaces, start Nix from a directory whose path has no
spaces. Nix 2.36 can split the startup path in its linker flags. Pass the
absolute checkout path to `nix develop` and enter the checkout inside the
shell. If your home path has no spaces, run this from the checkout in Bash.

```sh
project="$PWD"
(cd "$HOME" && nix develop --no-update-lock-file "$project" \
  -c bash -c 'cd "$1" && make ui-fast' bash "$project")
```

The full release runner currently targets x86_64 Linux. The `ui` shell
adds Chromium, Kitty, xterm, Xvfb and the tools for checking what they draw.
These packages are separate from the ordinary shell and the published crate.
Set `CHROMIUM_BIN` only to check a different local browser. Supply a
toolchain with standard libraries for `x86_64-pc-windows-gnu`,
`aarch64-apple-darwin` and `wasm32-unknown-unknown` in `UI_CROSS_BIN`.
This is a directory containing `cargo` and `rustc`, e.g. a Rust 1.94.1
toolchain's bin directory. The host checks need local PTYs and a loopback
interface. They use temporary profiles and scripted providers.

```sh
nix develop .#ui --no-update-lock-file
export UI_CROSS_BIN=/absolute/path/to/cross-toolchain/bin
make ui-host-prepare
make ui-release
```

The first host preparation downloads pinned packages using npm, with
lifecycle scripts disabled. It stores each locked tree under
`.cache/ui/hosts`. It does not install into an existing client profile.
The full suite uses Node 26.15.1, Claude Code 2.1.355, Codex CLI 0.179.0,
Pi and Pi Roam 1.11.0, and TypeScript 5.9.3. Changing a lockfile selects a
different cache. With that cache populated, `npm_config_offline=true make
ui-host-check` can run offline. Packaging still needs the public crates.io
index. No gate requires a paid inference, registry login or hosted Roam
workspace.

| Gate | Required evidence |
| --- | --- |
| `make ui-fast` | Checkpoint and release recovery tests, crate tests with both feature sets, editor agreement, versioned helper and MCP tests. |
| `make quality` | Workspace lint, bounded TLA+ models with negative controls, Tiny and terminal tests including loopback SSH, identical data across PTY, helper and MCP, 216 independent helper histories. |
| `make ui-cross` | Portable core for Windows GNU, Apple Silicon and WebAssembly, plus default builds for Windows GNU and Apple Silicon. |
| `make ui-host-check` | Real isolated terminal clients, editor tokenizer, Pi type check, Roam plugin check, server facet tests and a mounted browser card at desktop and phone widths. See [the host matrix](ui-hosts.md). |
| `make ui-emulators` | Start a private Xvfb display. Inspect actual Kitty and xterm pixels before and after hiding, restoring and resizing the lake. Check the submitted value and text-only xterm. |
| `make ui-bench` | Release-mode input-to-frame p95 at or below 16 ms, with cold setup, helper I/O and PTY measurements separate. A cold process per keystroke is not the intended usage. |
| `nix flake check` | Build a source snapshot including untracked additions that an ordinary Git flake would miss. Check the Tiny package, the independent UI package and the packaged harness. |
| `make ui-package-check` | Inspect file list, manifest, license and every source byte. Test the exact extracted archive with both feature sets. Install in a disposable prefix. Compare a separate no-default Rust consumer, Python helper and terminal. Confirm an anonymous crates.io dry run produces the same archive digest. |

Run the combined command from the repository root. The release runner
uses one writer, records the Git revision, complete diff and tool versions,
and writes a pending record before each gate. It stops if a command fails
or the candidate changes. It clears inherited Make flags, preloaded makefiles
and `PYTHONOPTIMIZE` for child gates so failures and assertions stay visible.
Evidence consists of the per-gate logs and
`.cache/ui/release/checks.json`. The archive, inventory and package receipt
are under `.cache/ui/package`. A package-only test is insufficient to
claim a complete release check.

The publish dry run uses its own empty Cargo target with verification enabled.
It must produce at least one new `.crate` under `package/`. Every copy and
the original inspected archive must match the inspected SHA-256. The package
receipt stores relative paths and digests in `dry_run_archives`. On resume,
the runner rechecks that map against the retained archive and release record.

After interruption, inspect the failed or pending step and run
`make ui-release-resume` with the same environment. It verifies the
candidate and earlier log hashes, then retries the first unconfirmed step.
It never executes text from a saved record. If sources, stages, fixtures,
tool versions or evidence have changed, inspect the difference and start
`make ui-release` again. Re-run from scratch if the machine changed in a
way the recorded tool versions do not capture.

## Publish the standalone crate

The release checks end with a credential-free dry run. A GitHub release
does not upload a crate. From the repository root, check out the intended
release commit and keep the working tree clean. Preview the upload with

```sh
nix develop -c make ui-publish-dry-run
```

After verifying that commit, confirm the name, version and publishing
rights on crates.io. Authenticate with Cargo or supply the standard
`CARGO_REGISTRY_TOKEN` through your environment. Keep tokens out of the
flake and shell history. The following command publishes only `tny-ui`
to crates.io at the version in `crates/ui/Cargo.toml`. Tiny keeps its own workspace version. A published version cannot be replaced.

```sh
nix develop -c make ui-publish
```

For a tagged GitHub release, use **Actions → Publish tny-ui to crates.io**
on `main` instead of uploading locally. Enter the version without a prefix
and the SHA-256 of the reviewed crate from the release. The workflow checks
out `tny-ui-v<VERSION>`, tests both feature sets, compares the package,
runs a dry run, then uses the repository secret `CARGO_REGISTRY_TOKEN`
only during upload. It checks the downloaded registry archive afterwards.
A normal push or GitHub release never triggers this workflow.
