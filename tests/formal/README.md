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
| `verify-jobs` | [Jobs](Jobs.tla) checks interrupted apply and revert. [Witness](Witness.tla) checks repair selection, recombination, interruption and retry. [MCP client](McpClient.tla) checks project approval, token binding and connection reuse. |

Use TLA+ for interleavings and state transitions. Keep the independent
contract in the model and export observations from the production path.
Pair bounded checks with regression tests for the concrete failure.

### MCP client

The model interleaves configuration changes, trust, login, logout and commands for two endpoints sharing one project name. Each dispatch observes a fixed snapshot. Rust supplies the approval, credential lookup and connection identity tables. Six negative controls exercise name-only trust, skipped permission checks, token leakage across endpoints, stale connections, reuse after logout and replay after a lost response. The at-most-once property covers Tiny's dispatch of a single tool command. Transport behavior, server effects and OAuth callbacks are checked separately with local fixtures in `tests/mcp_client.py`.

### Repair selection

The host fixes the acceptance commands before the worker sees a task. Give each tree a set of checks that passed twice. Improvement is strict set inclusion. A count alone can hide a regression. The union of two sets can describe a tree that never existed. Tiny can combine files, then measures the combination as a new candidate. This addresses two failure modes in the research on [test overfitting](https://arxiv.org/abs/2511.16858) and [regression test selection](https://dl.acm.org/doi/10.1145/3808148) by letting a caller supply independent reproductions and guards.

The [Rust selector](../../crates/tny/src/delegate/witness.rs) exports decisions for all pairs of three-check pass sets, fresh and repeated trees, and representative unstable and invalid exit pairs. The [runner](witness.sh) checks a baseline, three worker proposals, one optional combination and one retry. Under weak fairness each attempt settles. Four negative controls must fail by name. They pool unrelated passes, trade away a pass, trust an untested combination or carry old evidence across retry.

The model abstracts checkout, process execution and storage. It assumes completed measurements describe one immutable tree. [Integration tests](../witness.py) exercise fresh copies, changed results on the same tree, misleading worker answers, a killed worker, retries, step limits and the bytes and executable bits applied and reverted. The assurance depends on the chosen checks and a cooperative local environment. Two runs can expose some instability and cannot establish determinism.

### Verus

The optional `make verify-verus` checks nine Rust helpers directly. The
panel model bounds the slider to its two endpoints. The source contracts
cover arbitrary valid slider intervals, integer overflow, viewport bounds
and key matching across input slices. They require a separate toolchain
only when running that target.
