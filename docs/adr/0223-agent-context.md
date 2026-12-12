# 0223 — A shell and an agent-selected working context

Accepted 2026-12-12. Supersedes [0192](0192-budgeted-recoverable-working-context.md). Amends [0062](0062-native-tool-profiles-advertise-and-enforce.md),
[0174](0174-execution-server-code-mode.md) and
[0213](0213-recoverable-transcript-provenance.md).

## Decision

Make `terminal` the single advertised and accepted provider tool for native
HTTP turns by default. The agent can use whatever is installed, leave scripts
and notes in its workspace, change project instructions and explicitly access
memory. Existing permission modes and host authority apply. Keep the Python
catalog behind `TNY_TOOLS=all` for clients that use it. The experiments in
[0221](0221-remove-unproven-features.md) did not compare code mode with direct
shell access. There is no reason to discard that interface or impose it on
every conversation. ACP owns its inference loop. Standalone tools, embedding
and wasm keep their existing defaults.

Use the existing foreground command interceptor for [context operations](../features/sessions.md#working-context).
Only the session writer can change the view. Keep the transcript addressable
by original index. Store one boundary, a sorted set of indices and an optional
assistant note. Expand a chosen call or result to its complete batch. Append
the command and receipt together and include later messages normally.
Both HTTP formats serialize this same view. A saved fork copies the chosen
messages into an independent session without starting a turn.

Remove automatic folding of older results and generated summaries. A fixed
threshold cannot tell which result matters to the next decision. An agent can
now exceed its model's window if it waits too long. Individual output limits
still bound a single command. Share the existing result store across local
and SSH previews so ephemeral output stays in memory.

## Evidence

- `tests/test_core.c` exhausts the 64 subsets of a six-message transcript,
  checks invalid selections leave the view intact, and exercises ephemeral
  byte recovery and forked skill markers.
- `tests/integration/test_prompt_cache.py` observes the actual HTTP requests
  for both wires, including selection after more than 64 KiB of output,
  clear, reread, fork and independent resume. It also checks that a saved
  script, project instructions and memory survive the intended boundaries.
- With the same Python profile in both builds, the ten-output fixture
  `test_code_mode_keeps_old_outputs_until_explicit_compaction` retained 7 of
  10 middle markers on the last request at `f170ea8f` and all 10 here.
- In an empty temporary workspace, use that test's `WorkingContextProvider`
  with no commands, no profile override and the prompt `hello`. For each
  wire, compact JSON encoding of the first request body measured 7,668 bytes
  at `f170ea8f`, 2,014 at `cc87a424` and 2,134 with the revised examples.
  This measures request content only.
- The last users of the job directory watcher and the private C++ registry
  visitor disappeared in `1afe45ba` and `63af7197`. The declarations and
  definitions had no callers at `f170ea8f`. Both libtny ABI baselines still
  match after removal.
- On Linux x86-64 the clean stripped releases at `f170ea8f` and `cc87a424`
  both measured 1,209,664 bytes
  with `make size-check` and had the same three shared library dependencies.
  The text section reported by `size` grew by 1,288 bytes.

## Live shell exercise

A bounded `gpt-6-luna` Responses exercise used a disposable workspace and a
local forwarding relay for the host's HTTPS proxy. The model copied optional
argument brackets literally, chained a memory command inside a shell script
and included the byte count and working directory in a requested result.
Give runnable examples, explain that built-ins require standalone calls,
and return just exit status and output in the default shell.

With those changes the model created a script, selected its result by index,
forked and compacted. The saved child retained the matching call, reran the
script after an input change and stored the new value. A fresh session read
that value from memory. In a separate reset check, the child cleared its view
and recovered its original output by index on request.

These are observations from individual turns. A retry also produced a reset
acknowledgement without a tool call. Verify the tool receipt and saved selection
when the operation matters. The model's final text alone cannot prove a change.
