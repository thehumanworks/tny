# Persistent goals

Run a supervisor in the workspace where Tiny should act. Leave this process running
under your usual service manager to work while every UI is closed. It checks for
work once a second. Idle polling uses local metadata and costs no model requests.

```sh
tny goals serve
```

From another terminal in that workspace, try a measurable goal or a routine.

```sh
tny goals add 'Fix the failing parser test and verify the whole parser suite'
tny goals every 86400 'Check the release checklist. Report blockers and suggest one next step.'
tny goals list
tny goals show ID
tny goals cancel ID
tny goals resume ID 'I checked the interrupted run. The branch already exists. Continue there.'
```

Use `tny goals show ID` or `/goals show ID` in the TUI to read the full
objective. Lists and notifications shorten it to 70 columns.

In a saved chat with auto permissions, you can also say “Keep checking the
release checklist every hour and report new blockers.” Tiny is instructed
to check for existing goals and queue work that needs background execution,
continuity across sessions or a requested schedule. It handles ordinary
requests in the current turn. Check the returned goal ID and phase with
`tny goals show ID`. A queued goal needs a supervisor to make progress.

The agent's terminal handles `tny goals list`, `show ID`, `add 'TEXT'` and
`every SECONDS 'TEXT'` on the host, using the same workspace and model
choices as the chat, including over SSH. Goal stages cannot use these
shortcuts to create more work. Starting a supervisor remains a user action.

In the TUI, use `/goal TEXT` and `/goals`. The same subcommands work after
`/goals`, including `/goals every 3600 TEXT`. New results and questions appear
in the terminal while you type. When you reopen Tiny, it shows outstanding
questions and the latest unseen completion for each goal, even if a new
cycle has started. Type
`/goals cancel ` and paste an ID, then confirm with a second Enter. Pasting
a whole command keeps it literal. Use `/goals start` to supervise from a TUI
until `/goals stop` or exit. `tny goals run` handles one cycle per goal due
at startup, including any repairs.
Stopping during a turn can leave effects in the workspace. Inspect the recorded
session before resuming. Cancel closes a goal permanently and requests interruption
of its current turn. It cannot undo effects. If you cancel during planning,
work or verification, `cancel` and `show` warn about possible effects and
include the interrupted run’s session ID when available.

**Start a supervisor only in a trusted workspace.** It executes with the same
permissions and terminal access as ordinary Tiny in auto mode. The supervisor
chooses the provider, account, endpoint and host for all clients. The ledger
belongs to the local home, canonical working directory and SSH target including
the remote directory. Ephemeral mode disables goals. In ask mode you can
inspect and cancel, while submission and supervision require auto mode.

## How a goal runs

Goal stages have no step limit by default. To set a limit, start the supervisor
with `tny goals serve --max-steps 20` or `tny goals run --max-steps 20`.
Each planner, worker and reviewer turn gets its own allowance.

1. A planner returns one to six ordered assignments. Each has an optional
   `deep` flag for harder reasoning.
2. Each assignment gets a new saved session. Workers share the workspace,
   run serially and receive reports from earlier steps, including retries.
   A worker returns `{"status":"complete","report":"evidence"}` or
   `{"status":"blocked","question":"what the user needs to decide"}`.
   A blocked worker stops dependent assignments immediately. A
   foreground chat remains available. Use `tny session SESSION_ID` for the
   full journal of a stage. `--resume last` selects a foreground conversation.
3. A fresh reviewer sees the goal and worker reports and can inspect the
   workspace. It returns a verdict with evidence. It can ask a question,
   request up to two rounds of repair, or pass. The reviewer can suggest
   a follow-up idea. Only an explicit goal authorizes pursuing that idea.
4. A pass completes a one-time goal. A routine sleeps until its interval
   (60 seconds to 365 days) after the pass. In the CLI and TUI, the queue
   confirmation, list and show display this delay in seconds for open routines.
   While a routine sleeps, list and show also display its next due time in
   UTC and mark it overdue once that time passes. This is the earliest time a
   supervisor can start the next cycle, not a guaranteed start time.
   Missed intervals coalesce into one cycle. The previous result is available
   to the next planner. A follow-up idea stays with the cycle that proposed
   it. If the next plan fails, the TUI shows any unseen completion separately
   under “Previous cycle”.
   A malformed response, execution error, exhausted repairs or uncertain interruption
   blocks the goal until someone provides guidance. Resume instructions
   accumulate in order through retries (16 KiB total). A successful routine
   starts its next scheduled cycle with fresh guidance.

The kernel stores a versioned snapshot under the workspace's `goals-v1`
directory. Each edit takes a short exclusive lock and publishes via fsync and
rename. A separate supervisor lock spans turns. Each stage records its unique
session before dispatch. An abrupt exit can leave shell commands running.
The next supervisor pauses the entire workspace queue. A lost SSH connection
or other unknown command outcome also pauses the queue immediately, even if
the supervisor stays alive. The pause notice in `tny goals list` and `/goals`
shows `tny session SESSION_ID` for the interrupted run, or `tny goals show ID`
if no matching session is available. Both commands include any SSH target
and remote working directory. Inspect surviving processes and their effects, then
resume or cancel the interrupted goal to release the queue. If the interruption
occurred during cancellation, confirm with another cancel. The ledger retains the last 32
stage records per goal. Saved sessions have their own journals. Snapshot edits
scale with ledger size, so this implementation targets a personal workspace.

## Model choice, memory and evaluation

- Use `--model` and `--effort` when submitting, or set `/model` and `/effort`
  first. Per-goal choices override supervisor flags. Otherwise deep assignments,
  reviews and resumed work use the provider's `strong_model` and `strong_effort`
  settings when present (also available as e.g. `OPENAI_STRONG_MODEL` and
  `OPENAI_STRONG_EFFORT`). The default OpenAI GPT-6 configuration raises
  effort to high for these stages when the selected model is in that family
  and effort is below high. Routing stays fixed inside a turn. Workspace
  instructions and goal text precede the role, assignment and session ID.
  Separate sessions can incur cold cache reads. Inspect per-stage usage with
  `tny goals show ID --json`.
- Pass `--goal-activity` when starting the supervisor to share the six most
  recent foreground session titles and timestamps with planners. This can
  inform a recurring check-in. By default the automatic context is scoped to
  the goal and its matching approved preferences.
- A successful review can propose a durable preference. `tny goals memory`
  lists candidates and approved entries with source goal and timestamp. Up
  to 32 candidates wait for seven days. `tny goals keep ID` promotes a specific
  version and replaces an older preference under the same key. Up to 128
  approved entries persist. Only the three strongest matching preferences
  by shared words of four or more characters enter a prompt. `tny goals forget ID`
  removes a candidate or approved entry from recall. Source journals remain.
  Goal workers cannot use the built-in `tny memory set` shortcut. Ordinary
  chat's explicit key-value memory is separate.
- Use `tny goals serve --agent reviewer` or `tny goals serve --agent ./reviewer.lua`
  to load a saved agent or a local Lua file for each worker. By default goal sessions
  use the stock controller, including when a global chat preset exists.
  Planning and review always start with the stock controller. Lua edits stay
  local to the worker session. `tny goals eval` lists the last 40 reviews, worker
  controller hashes, requests and elapsed time. Every five reviews Tiny compares
  pass rates for work with and without a net controller edit. A rate needs
  three observations in its group. Only valid verdicts count. Different task difficulty can affect the
  difference, so Tiny leaves promotion of a controller to the user.

## Client and plugin contract

Rust hosts can use `tny_kernel::goals::Ledger` and its typed `Command` enum.
A host with a `Supervisor` claims a `Job`, chooses a route, executes its
prompt and consumes the job with `finish`. A UI only needs the request
interface. Existing Lua plugins keep their per-event contract and the single
terminal tool. A client cannot assert success or claim work over the wire.

For a subprocess adapter, use `tny goals api` with a separate supervisor.
For a local socket endpoint, run `tny goals serve "$HOME/.tny/tiny.sock"`.
Use a private directory and one unique path per service. The socket accepts
trusted clients with your execution privileges. An unclean shutdown can leave
a stale socket. Check that the previous server exited before removing it.
A web or phone UI can use an authenticated backend on that host.

Both transports use one UTF-8 JSON object per line, up to 64 KiB per request.
Responses arrive in order with `v` and either `result` or `error`. Use the
same client-generated goal ID and payload when retrying add after disconnect.

```json
{"v":1,"command":{"op":"add","id":"release","text":"Review release notes","every":86400,"pins":{"model":"my-model","effort":"low"}}}
{"v":1,"command":{"op":"list"}}
{"v":1,"command":{"op":"show","id":"release"}}
```

| Operation | Fields | Result |
| --- | --- | --- |
| add | text, optional id, every (seconds), pins | goal |
| list | | revision, reconcile (interrupted goal ID or null), goal summaries newest first |
| show, cancel | id | goal with plan and runs |
| resume | id, guidance | requeued blocked goal |
| memory | | pending and saved entries |
| keep, forget | memory id as id | saved entry or forgotten id |
| eval | | review count, recent samples and latest comparison |

With [the Python client](../integrations/goals/tiny.py) on the import path, query a goal by ID.

```python
from pathlib import Path
from tiny import Tiny

tiny = Tiny(Path.home() / ".tny/tiny.sock")
goal = tiny.add("Check that installation works", id="install-check")
print(tiny.show(goal["id"])["phase"])
```

## Design references and checks

DeepSeek's prototype prioritizes work that needs human attention. Devin
Outcomes distinguishes one-time and ongoing targets. Tiny uses explicit
goals, review evidence and bounded repair before asking for help.
[DeepSeek](https://github.com/deepseek-ai/dsh-superagent-prototype) ·
[Devin Outcomes](https://docs.devin.ai/work-with-devin/bots/outcomes)

Dots and Duet informed the decision to keep conversation available during
background work and surface decisions proactively. Grok Bot's routines and
Muse's shared computer informed the persistent workspace and client boundary.
[Dots](https://learn.chatgpt.com/docs/dots) ·
[Duet](https://support.claude.com/en/articles/17631495-get-started-with-claude-duet) ·
[Grok Bot](https://docs.grok.com/grok-bot/overview) ·
[Muse](https://ai.meta.com/muse/)

Memory tests cover updates, stale candidates, abstention and expiration.
The periodic comparison uses observed outcomes. The quality gate runs a
bounded TLA+ model against transitions generated from Rust, including
negative controls for replay and dispatch with an unresolved command. It checks
ordering, finality, crash recovery and the requirement for review. Model
judgment and filesystem durability are outside the proof. Offline fixtures
exercise terminal execution, recovery,
the socket SDK and the TUI.
[LongMemEval](https://arxiv.org/abs/2410.10813) ·
[OpenAI evaluation guide](https://developers.openai.com/blog/eval-skills)
