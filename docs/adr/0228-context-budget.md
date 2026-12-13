# 0228 — Context budget

Accepted 2026-12-13. Extends [0224](0224-one-terminal.md).

An agent can miss a full window if it must remember to ask for usage.
Append one transient estimate to each CLI request after the active messages.
This keeps the prefix reusable and leaves saved messages, indices and tool
outputs unchanged. At 85% suggest a handover using summary-only compaction.
The agent still chooses whether to act.

Use a configurable 258,000-token budget without a model catalog or an extra
network request. Anchor estimates to the most recent input usage and count
only added bytes until the next measurement. Resume can reuse that count
for the same provider, model and wire format. Recalculate on a new view.

[Wire tests](../../tests/harness.mjs) check both protocols across the warning
threshold, omitted usage, compaction, clearing, forking and resuming.
