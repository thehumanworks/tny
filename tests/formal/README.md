# Verification coverage

Run `nix develop -c make verify-concurrency` for the three races below.
The runner generates small input tables by exercising Rust, then runs TLC
twice per model. The second run must fail on the named invariant with
the old behavior enabled. A missing table, solver error or unexpected
success fails the check. All three run in `make quality`.

| Model | Rust observations | Contract and counterexample |
| --- | --- | --- |
| [Drain](Drain.tla) | The ledger chooses among every subset of three due goals with a fourth submission outside the run. | A one-shot run claims or accounts for every cancellation before exiting. Reusing the initial choice after a concurrent cancel can strand the other goals. |
| [Inbox](Inbox.tla) | The reader sees two senders at each combination of absent, partially written, fully staged and renamed, plus one older message. | Include previously published mail once and in filename order. A scan can miss a concurrent rename. Reading staged bytes can expose an uncommitted message or fail JSON parsing. |
| [Snapshot](Snapshot.tla) | The shared snapshot and exclusive job locks contend on a real file. | Git must see a consistent pair of files during apply, revert or recovery. Without exclusion it can read one file before a replacement and another after. |

Drain assumes a live supervisor, a fixed set of due goals, no reconciliation
pause and weak fairness of polling and claiming. Each claim represents a
whole cycle. Inbox assumes immutable published messages and stays inside
the 32-message window. Snapshot assumes cooperative Tiny writers in the
same workspace and atomic replacement of each file. A crash can leave a
partial patch visible until the user finishes or reverses it. External
edits and filesystem durability are outside this model. The delegation
integration test probes the lock during the worker's actual Git command.

## Other checks

| Target | Features and constraints |
| --- | --- |
| `verify-help` | [CLI help](Help.tla) follows arguments to the requested command, checks usage, visible children and representative flags, and distinguishes help from literal text after `--`. [Probes](help.py) run both help spellings on every CLI path without HOME so reaching startup is observable. |
| `verify-dispatch` | [Journal](Dispatch.tla) checks single-use dispatch and recovery of uncertain outcomes. [Goals](Goals.tla) checks work before review, terminal phases and the pause after a lost command. |
| `verify-steer` | [Turn input](Steer.tla) checks steering, queued input, cancellation, ordering and delivery under fairness assumptions. |
| `verify-panel` | [Panel](Panel.tla) checks drag capture and one submission. [Live](Live.tla) checks focus and selections across streaming revisions. |
| `verify-screen` | [Screen](Screen.tla) checks resizing, prompt visibility and preservation of scrollback. |
| `verify-cache` | [Cache](Cache.tla) checks request routing, replay, usage accounting and displayed percentages. |

Use TLA+ for interleavings and state transitions. Keep the independent
contract in the model and export observations from the production path.
Pair bounded checks with regression tests for the concrete failure.

The optional `make verify-verus` checks nine Rust helpers directly. The
panel model bounds the slider to its two endpoints. The source contracts
cover arbitrary valid slider intervals, integer overflow, viewport bounds
and key matching across input slices. They require a separate toolchain
only when running that target.
