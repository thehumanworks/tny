# 0224 — One terminal and an agent-owned view of history

Accepted 2026-12-12. Supersedes the optional catalog in 0223 and the execution
service, extension, SDK, adapter and browser requirements of earlier releases.
The previous tree, tests and generated reports are available at `c06661b0`.

## Decision

Use one native loop. The only callable model tool is `terminal`. The agent
can turn a repeated operation into a script, change future instructions and
store notes. Only the session owner can directly change the context while a
turn is running. It recognizes standalone literal commands inside terminal.
Everything else runs in the host shell. The harness never chooses which
messages to forget.

The decision rule was set before comparison. A verified output advantage
would justify keeping the richer interface as the only one. A tie selects
terminal. No measured improvement justified a second execution environment.

## Paired evaluation

The comparison used the same stripped Linux executable at `c06661b0`, with
`TNY_TOOLS=shell` or `all`. The latter offered the Python `run_code` entry
point and its catalog. We used the OpenAI Responses API with `gpt-6.2-sol`,
low effort and at most 12 requests per task. Each run started with a fresh
home, fixture workspace and local git history. A loopback relay held the real
API key. The verifier ran outside the workspace against the files and final
answer. A pass required successful CLI and verifier exits.

We alternated the order of interfaces per task. The initial ten tasks were
all six held-out fixtures plus C debugging, a large file fix, a rename and log
triage. Both passed all ten. We then added two more involved implementations,
a ledger and a workflow DAG, with the same protocol. Both passed those too.

| Series | Verified | Input | Uncached input | Output | Requests | Seconds |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Paired, catalog | 12/12 | 117,682 | 96,550 | 10,483 | 56 | 154.62 |
| Paired, terminal | 12/12 | 83,504 | 53,723 | 8,298 | 57 | 133.00 |
| Reduced candidate | 12/12 | 71,318 | 46,191 | 9,331 | 56 | 138.26 |
| Final CLI | 11/12 | 72,152 | 48,331 | 9,948 | 57 | 148.00 |
| Rename repeats, catalog | 4/4 | 29,042 | 21,166 | 2,351 | 15 | 35.18 |
| Rename repeats, final CLI | 4/4 | 20,325 | 14,180 | 2,827 | 17 | 41.63 |

[Individual scores](../../tests/bench/sol.csv) include cached tokens. Uncached
input is total input minus reported cached input. The paired terminal path
used 29.0% less input and 44.4% less uncached input with one extra request.
These are observations on a small task set. Model sampling, server caches,
network time and changes to the harness confound comparisons across series.
The trial measures the complete interfaces including their prompts. It cannot
establish a universal quality ranking or isolate the cost of each helper.

The first reduced candidate preceded the launcher and snapshot optimizations.
In the final run the rename verifier found the old key in a README migration
sentence. The implementation, alias and 16 client checks passed. The verifier
forbids the old spelling anywhere in those docs. We kept the failure, left the
verifier and instructions unchanged and ran four additional paired trials of
that task. Both interfaces passed all four. The repeats are reported separately.

The first trials used the original benchmark's recording relay. The final
CLI and repeats used [the replay driver](../../tests/eval.mjs) with the same
pinned fixtures, original hidden verifiers, prompt, model and limits.

## Replay

Run the offline tests with `make test`. Build an old binary in a separate
worktree to compare it with the current one. The old build requires its
original development dependencies. The local timing command uses a fake key.

```sh
git worktree add --detach ../tny-paired c06661b0
make -C ../tny-paired
make
node tests/harness.mjs build ../tny-paired/build/tny
```

The next commands run **paid inference with unrestricted shell access**.
Use only with permission, an isolated disposable host, Node 24, git, tar,
Bash and the fixture dependencies, including a C toolchain and Python 3.
The historical benchmark is extracted with git archive. It requires the full
commit history. No evaluation code ships in tny.

```sh
node --use-env-proxy tests/eval.mjs --live-pair ../tny-paired/build/tny
node --use-env-proxy tests/eval.mjs --live build/tny
node --use-env-proxy tests/eval.mjs --live-pair ../tny-paired/build/tny build/tny rename-refactor 4
```

## Context and execution checks

- A separate three-turn live test with the same model took 15 requests.
  The agent wrote a script and an instruction file, stored a memory key,
  found the output index and created a child and parent with different
  summaries. The child resumed, read the memory and used the script and new
  instructions. Clearing the parent left exactly the call and receipt in
  the next request. We checked the stored messages and the wire data.
- The original shell-authority and working-context tests from
  `tests/integration/test_prompt_cache.py` passed unchanged. Copies of all
  24 paired sessions resumed against a local fixture and retained their
  original message objects. Old integration metadata is outside this check.
- The current [core test](../../tests/core.cpp) checks all 256 subsets of
  an eight-message transcript against independent expected groups. Changing
  selection from any member to all members in a scratch build failed this
  check. The test also tries every byte split of two streaming fixtures.
- [CLI tests](../../tests/harness.mjs) check both wires, large results, false
  tool names, explicit approval, incomplete responses, step limits, interrupted
  shells, single-writer exclusion, child isolation, memory and instruction
  reloads. C consumers test record boundaries and inference. Linux checks all
  72 exported symbol versions. Optional features report unsupported.

## Cost of the implementation

On x86-64 Linux the stripped executable went from 1,213,760 to 249,016 bytes
(79.5% smaller). First-party source under `src/` went from 77,083 to 2,154
lines including the optional C ABI adapter. The CLI loads the system libcurl
on the first request. The binary size excludes that shared dependency and its
TLS stack. The Nix CLI package installs one binary and has no Python dependency.

[Paired medians](../../tests/bench/latency.csv) use alternating runs with fresh
workspaces, identical commands and validated outputs. The version probe took
3.03 and 3.04 ms. A cold ephemeral request rose from 3.88 to 9.34 ms and ten
small commands from 22.07 to 26.84 ms. A saved 20-command turn fell from
57.22 to 53.78 ms. A saved 40-command turn with 7,000 bytes returned per
command fell from 174.22 to 133.69 ms. The previous stdin benchmark also
measured 32.1 ms for both medians over 11 trials with a 3 ms producer delay
and the mock's no-call tool-name assertion updated to terminal.

The session caches serialized history. The provider reuses a connection
and serializes only new messages until a view change. Commands use
`posix_spawn` and a foreground process group. Intermediate snapshots use
atomic replacement. Final saves and durable results also flush to disk.
A long saved turn still writes complete snapshots. See the
[operating and migration notes](../README.md) for limits and retired surfaces.
