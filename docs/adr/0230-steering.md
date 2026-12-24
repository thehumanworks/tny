# 0230 — Steer the running turn or queue the next one

2026-12-23. Extends the turn loop in [0224](0224-one-terminal.md) and the
terminal UI in [0225](0225-interactive-cli.md).

Until now a message sent during a turn waited for the whole turn, including
every remaining command. The only way to redirect the agent was to stop it.

## Decision

Enter steers. The message joins the running turn as an ordinary user message
just before the next model request. `/queue` keeps a message for its own turn.

- **Delivery point.** Record steering only when a request is certain to follow.
  At that point every command has its result. A custom controller can end a turn
  after the results, so recording it there could leave it unanswered.
- **Leftovers.** The UI and the turn share one pair of lanes. Whatever a turn did
  not take starts the next turn, steering first. Nothing is handed back.
- **Ctrl-C** clears and detaches both lanes. The first message after Ctrl-C
  starts the next turn. Its steering uses fresh lanes so messages sent during
  shutdown keep their order with messages sent after the new turn starts.
- **Account.** Steering must have been sent under the account the turn uses.
  After a switch, a message waits for its own turn and its own account.
- **Attachments.** Images steer. Audio and video wait for their own turn, since an
  unsupported format or a failed upload would end work already underway.
- **Controllers** see no new event. `e.text` remains the message that started
  the turn.

A command that needs approval still takes only an answer. `tny ask` and the
voice CLI do not accept steering. Waiting messages are not saved, and quitting
discards them.

`/queue` is a command because Tab already completes files and moves
through cards. An extra Tab would have sent an unfinished draft.

## Verification

`make verify-steer` checks [the model](../../tests/formal/Steer.tla) with up to
three messages and every interleaving of the user, UI, turn and controller. The
lane operations are generated from the Rust type. It proves within that bound
that each message is in exactly one place, that a completed turn showed the model
all the steering it recorded, and that steering arrives even if the turn never
ends. Three rejected designs each produce a counterexample: recording steering
with the results, accepting it after Ctrl-C, and letting the turn own it.

[The end-to-end tests](../../tests/steering.py) hold each model request open and
check the order of messages on all three wire formats, then race random
schedules against the real terminal. Run more of them with

```sh
python3 tests/steering.py target/debug/tny --first 1 --seeds 100
```
