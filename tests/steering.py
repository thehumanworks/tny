"""Send messages to a busy agent and inspect what the model and journal receive."""

import argparse
import contextlib
import json
import queue
import random
import socket
import time

from programmable import BIN, PNG, cli, service
from terminal import terminal

WIRES = {
    "responses": [],
    "chat": ["--wire-api", "chat", "--model", "fixture"],
    "messages": ["--provider", "anthropic"],
}


class Request:
    def __init__(self, h):
        self.body = h.body()
        self.token = h.headers["Authorization"]
        self.wire = h.path.rsplit("/", 1)[-1]
        self.reply = queue.Queue()
        self.connection = h.connection

    def abandoned(self):
        """Ctrl-C closes a request that the test still has to release."""
        try:
            flags = socket.MSG_PEEK | socket.MSG_DONTWAIT
            return self.connection.recv(1, flags) == b""
        except BlockingIOError:
            return False
        except ConnectionResetError:
            return True

    def answer(self, text):
        self.reply.put(("text", text))

    def call(self, command, tag):
        self.reply.put((tag, command))

    def flow(self):
        """The conversation as (speaker, text) pairs without Tiny's own guidance."""
        found = []
        for item in self.body.get("input") or self.body["messages"]:
            role = item.get("role")
            if item.get("type") == "function_call":
                found.append(("call", item["call_id"]))
            elif item.get("type") == "function_call_output":
                found.append(("result", item["call_id"]))
            elif role == "tool":
                found.append(("result", item["tool_call_id"]))
            elif role in ("user", "assistant"):
                parts = item["content"]
                if isinstance(parts, str):
                    parts = [{"type": "text", "text": parts}] if parts else []
                if (
                    self.wire == "messages"
                    and item is self.body["messages"][-1]
                    and role == "user"
                ):
                    assert parts[-1]["text"].startswith("tny context ~")
                    parts = parts[:-1]  # transient budget hint, not a steering message
                for part in parts:
                    kind = part["type"]
                    if kind == "tool_use":
                        found.append(("call", part["id"]))
                    elif kind == "tool_result":
                        found.append(("result", part["tool_use_id"]))
                    else:
                        found.append((role, part.get("text", kind)))
                for call in item.get("tool_calls", []):
                    found.append(("call", call["id"]))
        return found

    def said(self):
        return [text for role, text in self.flow() if role == "user"]


class Model:
    """Hold every request open until the test supplies its reply."""

    def __init__(self):
        self.requests = queue.Queue()

    def next(self):
        return self.requests.get(timeout=10)

    def quiet(self, seconds=0.3):
        with contextlib.suppress(queue.Empty):
            raise AssertionError(self.requests.get(timeout=seconds).flow())

    def __call__(self, h):
        if h.path.startswith("/v1/files"):
            h.rfile.read(int(h.headers.get("Content-Length", 0)))
            return h.reply({"id": "file-1"})
        request = Request(h)
        self.requests.put(request)
        kind, value = request.reply.get(timeout=30)
        if request.abandoned():
            h.close_connection = True
        else:
            # Ctrl-C may close the socket between the peek and the reply.
            try:
                getattr(self, request.wire)(h, None if kind == "text" else kind, value)
            except (BrokenPipeError, ConnectionResetError):
                h.close_connection = True

    def responses(self, h, tag, value):
        arguments = json.dumps({"command": value})
        item = (
            {
                "type": "function_call",
                "call_id": tag,
                "name": "terminal",
                "arguments": arguments,
            }
            if tag
            else {
                "type": "message",
                "content": [{"type": "output_text", "text": value}],
            }
        )
        h.reply({"status": "completed", "output": [item]})

    def completions(self, h, tag, value):
        call = {
            "index": 0,
            "id": tag,
            "type": "function",
            "function": {
                "name": "terminal",
                "arguments": json.dumps({"command": value}),
            },
        }
        delta = {"tool_calls": [call]} if tag else {"content": value}
        reason = "tool_calls" if tag else "stop"
        h.events({"choices": [{"index": 0, "delta": delta, "finish_reason": reason}]})

    def messages(self, h, tag, value):
        start = {
            "id": "msg_test",
            "type": "message",
            "role": "assistant",
            "model": "claude-sonnet-4-6",
            "content": [],
            "stop_reason": None,
            "stop_sequence": None,
            "usage": {"input_tokens": 1, "output_tokens": 1},
        }
        block = (
            {"type": "tool_use", "id": tag, "name": "terminal", "input": {}}
            if tag
            else {"type": "text", "text": ""}
        )
        delta = (
            {
                "type": "input_json_delta",
                "partial_json": json.dumps({"command": value}),
            }
            if tag
            else {"type": "text_delta", "text": value}
        )
        end = {"stop_reason": "tool_use" if tag else "end_turn", "stop_sequence": None}
        h.events(
            {"type": "message_start", "message": start},
            {"type": "content_block_start", "index": 0, "content_block": block},
            {"type": "content_block_delta", "index": 0, "delta": delta},
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "delta": end, "usage": {"output_tokens": 1}},
            {"type": "message_stop"},
        )


@contextlib.contextmanager
def tiny(*args, setup=None, saved=None, **options):
    """Run Tiny, then reopen what it saved. A live session has one owner."""
    model = Model()
    with service(model, **options) as (root, env):
        extra = setup(root, env) if setup else []
        with terminal(BIN, root, env, *args, *extra, rows=30) as t:
            yield model, t, root
        found = journal(root, env)
        if saved:
            saved(found)


def gate(root, name):
    """A command that reports it has started and returns when released."""
    return (
        f"touch {name}.up; while ! test -e {name}.go; do sleep 0.02; done; echo {name}"
    )


def started(root, name):
    limit = time.monotonic() + 10
    while not (root / f"{name}.up").exists():
        assert time.monotonic() < limit, f"{name} never ran"
        time.sleep(0.01)


def release(root, name):
    (root / f"{name}.go").touch()


def journal(root, env):
    """Return the user's messages after checking that every call has its result."""
    (sid,) = json.loads(cli(root, env, "sessions", "--json").stdout)
    saved = json.loads(cli(root, env, "session", sid).stdout)["messages"]
    waiting = []
    for item in saved:
        if item["role"] == "tool":
            assert item["id"] == waiting.pop(0), saved
        else:
            assert not waiting, saved
            waiting = [call["id"] for call in item.get("calls", [])]
    assert not waiting, saved
    return [m["content"] for m in saved if m["role"] == "user"]


def test_draft_destination():
    model = Model()
    with service(model) as (root, env), terminal(BIN, root, env) as t:
        t.send("first task\r")
        first = model.next()
        t.send("follow up\t")
        t.expect_all("> follow up", "Next turn", "enter queue")
        t.size(36, 10)
        t.send("\t")
        t.expect_all("> follow up", "Parallel", "enter spawn")
        t.tmux("send-keys", "Escape")
        t.expect_all("> follow up", "tab route")
        t.send(" later\t\r")
        t.expect("1 queued")
        model.quiet()
        t.send("independent\t\t\r")
        peer = model.next()
        assert peer.said() == ["independent"]
        peer.answer("peer finished")
        first.answer("first finished")
        second = model.next()
        assert second.said() == ["first task", "follow up later"]
        t.send("race\t")
        t.expect("enter queue")
        second.answer("done")
        t.expect_all("Send now", "> race", "enter send")
        model.quiet()
        t.send("\r")
        last = model.next()
        assert last.said() == ["first task", "follow up later", "race"]
        last.answer("All done")
        t.expect_all("All done", "@ files")
    print(
        "ok  routing survives resize and turn completion, and parallel starts a fresh chat"
    )


def test_boundary(wire):
    def saved(found):
        assert found == ["inspect", "use metric units", "and be brief", "summarize"]

    with tiny(*WIRES[wire], saved=saved) as (model, t, root):
        t.send("inspect\r")
        first = model.next()
        assert first.said() == ["inspect"]
        first.call(gate(root, "probe"), "probe")
        started(root, "probe")
        t.expect("enter steer")
        t.send("use metric units\r")
        t.expect("1 steering · ctrl-c")
        t.send("/queue summarize\r")
        t.expect("1 steering · 1 queued")
        t.send("and be brief\r")
        t.expect("2 steering · 1 queued")
        model.quiet()
        release(root, "probe")
        second = model.next()
        turn = [
            ("user", "inspect"),
            ("call", "probe"),
            ("result", "probe"),
            ("user", "use metric units"),
            ("user", "and be brief"),
        ]
        assert second.flow() == turn, second.flow()
        t.expect_all("steering added to this turn", " 1 queued · ctrl-c")
        second.answer("42 metres")
        third = model.next()
        turn += [("assistant", "42 metres"), ("user", "summarize")]
        assert third.flow() == turn, third.flow()
        third.answer("All done")
        t.expect_all("All done", "@ files")
        model.quiet()
    print(f"ok  steering joins after the result and queued work follows on {wire}")


def test_final_answer():
    with tiny() as (model, t, _):
        t.send("one\r")
        first = model.next()
        t.send("two\rthree\r")
        t.expect("2 steering")
        first.answer("Answer one")
        second = model.next()
        assert second.flow() == [
            ("user", "one"),
            ("assistant", "Answer one"),
            ("user", "two"),
            ("user", "three"),
        ]
        second.answer("Answer both")
        t.expect_all("Answer both", "@ files")
        model.quiet()
        # An idle agent has nothing to wait for.
        t.send("/queue four\r")
        third = model.next()
        assert third.said() == ["one", "two", "three", "four"]
        third.answer("Answer four")
        t.expect("Answer four")
        t.send("/queue\r")
        t.expect("> /queue")
        t.send("\r")
        t.expect("add a message to queue")
        model.quiet()
    print("ok  steering that misses the last request starts the next turn together")


def test_stop():
    kept = ["begin"]

    def saved(found):
        assert found == kept

    with tiny(saved=saved) as (model, t, root):
        t.send("begin\r")
        model.next().call(gate(root, "slow"), "slow")
        started(root, "slow")
        t.send("discarded\r/queue also discarded\r")
        t.expect("1 steering · 1 queued")
        t.send("\x03")
        t.expect_all("interrupted", "@ files")
        model.quiet()
        # One burst holds both Ctrl-C and its redirect. Alternate between a
        # streaming reply and a running command.
        for i in range(8):
            t.send(f"work {i}\r")
            held = model.next()
            kept.append(f"work {i}")
            assert held.said() == kept, held.flow()
            if i % 2:
                held.call(gate(root, f"held-{i}"), f"held-{i}")
                started(root, f"held-{i}")
            t.send(f"lost {i}\r\x03redirect {i}\r")
            kept.append(f"redirect {i}")
            redirect = model.next()
            assert redirect.said() == kept, redirect.flow()
            held.answer("too late")
            redirect.answer(f"Redirected {i}")
            t.expect_all(f"Redirected {i}", "@ files")
        model.quiet()
    print("ok  Ctrl-C discards waiting messages and its redirect gets the next turn")


OFFLINE = """
return function(e)
  if #e.commands > 0 then return {run=e.commands} end
  if e.kind == "results" then return {answer="Controller answered"} end
  if e.kind == "reply" then return {answer=e.text} end
  return {infer=true}
end"""


def test_controller():
    """A controller may end a turn without another request."""

    def setup(root, env):
        (root / "offline.lua").write_text(OFFLINE)
        return ["--agent", "offline.lua"]

    with tiny(setup=setup) as (model, t, root):
        t.send("measure\r")
        model.next().call(gate(root, "tape"), "tape")
        started(root, "tape")
        t.send("in metres\r")
        t.expect("1 steering")
        release(root, "tape")
        second = model.next()
        assert second.flow()[-2:] == [
            ("assistant", "Controller answered"),
            ("user", "in metres"),
        ], second.flow()
        second.answer("Three metres")
        t.expect_all("Three metres", "@ files")
        model.quiet()
    print("ok  steering a controller ignores is answered in the next turn")


def test_delegate_status():
    """The status names the parent's running command, not those of its delegate."""

    def setup(root, env):
        cli(root, env, "agent", "define", "worker", "Work")
        return []

    with tiny(setup=setup) as (model, t, root):
        t.send("begin\r")
        model.next().call("tny delegate worker 'child task'", "delegate")
        child = model.next()
        assert child.said() == ["child task"], child.flow()
        child.call(gate(root, "child"), "child")
        started(root, "child")
        t.expect("Running tny delegate worker")
        release(root, "child")
        child = model.next()
        time.sleep(0.2)
        view = t.screen()
        assert "Running tny delegate worker" in view, view
        child.answer("child done")
        model.next().call(gate(root, "parent"), "parent")
        t.expect("Running touch parent.up")
        release(root, "parent")
        model.next().answer("All finished")
        t.expect_all("All finished", "@ files")
        assert "Running" not in t.screen(), t.screen()
    print("ok  a delegate leaves its parent's command in the status")


def test_step_limit():
    with tiny("--max-steps", "1") as (model, t, root):
        t.send("measure\r")
        model.next().call(gate(root, "tape"), "tape")
        started(root, "tape")
        t.send("stop measuring\r")
        t.expect("1 steering")
        release(root, "tape")
        second = model.next()
        t.expect("step limit reached")
        assert second.said() == ["measure", "stop measuring"]
        second.answer("Stopped")
        t.expect_all("Stopped", "@ files")
        model.quiet()
    print("ok  steering survives a turn that ends at its step limit")


def test_skills():
    def setup(root, env):
        skills = root / ".agents/skills"
        for name, text in [("units", "Always convert"), ("broken", "bad \x07 bell")]:
            (skills / name).mkdir(parents=True)
            (skills / name / "SKILL.md").write_text(text)
        return []

    with tiny(setup=setup) as (model, t, root):
        t.send("measure\r")
        model.next().call(gate(root, "tape"), "tape")
        started(root, "tape")
        t.send("use $broken now\ruse $units now\r")
        t.expect("2 steering")
        release(root, "tape")
        second = model.next()
        assert len(second.said()) == 2, second.flow()
        assert second.said()[1].startswith("use $units now\n\n<tny-context>")
        assert "Always convert" in second.said()[1]
        t.expect("steering not sent: cannot read skill")
        second.answer("Converted")
        t.expect_all("Converted", "@ files")
        model.quiet()
    print("ok  steering loads skills, and an unreadable one leaves the turn running")


def test_media():
    def setup(root, env):
        (root / "pic.png").write_bytes(PNG)
        (root / "clip.wav").write_bytes(b"mock audio")
        return []

    with tiny(setup=setup) as (model, t, root):
        t.send("measure\r")
        model.next().call(gate(root, "tape"), "tape")
        started(root, "tape")
        t.send("/attach pic.png\r")
        t.expect("pic.png")
        # Attached drafts can queue, but must skip the text-only parallel agent.
        t.send("match this\t")
        t.expect("enter queue")
        t.send("\t\r")
        t.expect("1 steering · ctrl-c")
        t.send("/attach clip.wav\r")
        t.expect("clip.wav")
        t.send("transcribe\r")
        t.expect("1 steering · 1 queued")
        release(root, "tape")
        second = model.next()
        assert second.said() == ["measure", "input_image", "match this"]
        second.answer("Matched")
        third = model.next()
        assert third.said()[3:] == ["input_audio", "transcribe"]
        third.answer("Transcribed")
        t.expect_all("Transcribed", "@ files")
        model.quiet()
    print("ok  images steer, other media waits for a turn of its own")


def test_video():
    """The hosted inspection step belongs to the message that has the video."""

    def setup(root, env):
        (root / "clip.mp4").write_bytes(b"mock video")
        return []

    with tiny(setup=setup, openai=True) as (model, t, _):
        t.send("/attach clip.mp4\r")
        t.expect("clip.mp4")
        t.send("what happens?\rin metres\r")
        first = model.next()
        assert first.said() == ["input_video_reference", "what happens?"]
        t.expect("1 steering")
        first.answer(json.dumps({"handoff": True, "text": "a jump"}))
        second = model.next()
        note, question, observed, steering = second.flow()
        assert note[1].startswith("[Previously attached video: clip.mp4")
        assert question == ("user", "what happens?")
        assert observed[0] == "assistant" and observed[1].endswith("a jump")
        assert steering == ("user", "in metres")
        second.answer("Two metres")
        t.expect_all("Two metres", "@ files")
        model.quiet()
    print("ok  steering waits for a hosted video step to finish")


def test_accounts():
    """A message must never reach an account other than the one it was sent under."""

    def select(root, issuer, name):
        port = issuer.rsplit(":", 1)[1]
        store = root / f".tny/auth/openai/loopback-{port}"
        (store / "accounts").mkdir(parents=True, exist_ok=True)
        account = {
            "issuer": issuer,
            "client_id": f"client-{name}",
            "subject": name,
            "access_token": f"token-{name}",
            "refresh_token": "unused",
            "scopes": ["chatgpt.tokens.use.direct"],
            "expires_at": "2099-01-01T00:00:00Z",
        }
        path = store / "accounts" / f"{name}.json"
        path.write_text(json.dumps(account))
        path.chmod(0o600)
        (store / "current").write_text(name)

    issuer = None

    def setup(root, env):
        nonlocal issuer
        issuer = env["TNY_OPENAI_OAUTH_ISSUER"]
        del env["OPENAI_API_KEY"]
        select(root, issuer, "work")
        return []

    with tiny(setup=setup, openai=True) as (model, t, root):
        t.send("work question\r")
        first = model.next()
        assert first.token == "Bearer token-work"
        first.call(gate(root, "tape"), "tape")
        started(root, "tape")
        t.send("work detail\r")
        t.expect("1 steering · ctrl-c")
        select(root, issuer, "home")
        t.send("home question\r")
        t.expect("1 steering · 1 queued")
        release(root, "tape")
        second = model.next()
        assert second.token == "Bearer token-work"
        assert second.said() == ["work question", "work detail"]
        second.answer("Work answer")
        third = model.next()
        assert third.token == "Bearer token-home"
        assert third.said()[-1] == "home question"
        third.answer("Home answer")
        t.expect_all("Home answer", "@ files")
        model.quiet()
    print("ok  steering keeps to the turn's account after another one is selected")


def test_random(seed):
    """Race a user against the agent and account for every message."""
    rng = random.Random(seed)
    sent, kinds, carried, commands = [], {}, set(), []
    open_requests, last_stop = [], 0

    def saved(found):
        context = (seed, sent, kinds, last_stop, found, sorted(carried))
        assert len(found) == len(set(found)) and set(found) <= set(sent), context
        # Ctrl-C may discard what was waiting. Nothing sent later is lost.
        assert set(sent[last_stop:]) <= set(found), context
        assert set(sent[last_stop:]) <= carried, context
        for kind in ("steer", "queue"):
            order = [m for m in found if kinds[m] == kind]
            assert order == sorted(order), context

    with tiny(saved=saved) as (model, t, root):

        def collect(timeout=0.0):
            with contextlib.suppress(queue.Empty):
                while True:
                    request = model.requests.get(timeout=timeout)
                    carried.update(request.said())
                    open_requests.append(request)
                    timeout = 0.0

        def respond(final=False):
            request = open_requests.pop(0)
            if final or rng.random() < 0.4:
                request.answer("ok")
            else:
                name = f"job{len(commands)}"
                commands.append(name)
                request.call(gate(root, name), name)

        for step in range(rng.randint(8, 16)):
            action = rng.choice(["steer", "steer", "queue", "model", "model", "stop"])
            if step == 0 or action in ("steer", "queue"):
                name = f"m{len(sent):02}"
                sent.append(name)
                kinds[name] = action
                t.send(("/queue " if action == "queue" else "") + name + "\r")
            elif action == "stop":
                last_stop = len(sent)
                t.send("\x03")
            else:
                collect(rng.choice([0.0, 0.05]))
                if open_requests and rng.random() < 0.6:
                    respond()
                elif commands:
                    release(root, rng.choice(commands))
            time.sleep(rng.choice([0, 0, 0.002, 0.01, 0.05]))
        # Ctrl-C can win before the first user message reaches the journal.
        # Give every schedule a post-stop message whose persistence we check.
        if last_stop == len(sent):
            name = f"m{len(sent):02}"
            sent.append(name)
            kinds[name] = "steer"
            t.send(name + "\r")
        required = set(sent[last_stop:])
        idle = 0
        limit = time.monotonic() + 20
        while idle < 4:
            assert time.monotonic() < limit, t.screen()
            for name in commands:
                release(root, name)
            collect(0.1)
            # A slow terminal can still show the previous idle frame while
            # the final keystrokes wait in its input queue.
            busy = open_requests or not required <= carried or "ctrl-c" in t.screen()
            idle = 0 if busy else idle + 1
            while open_requests:
                respond(final=True)


if __name__ == "__main__":
    options = argparse.ArgumentParser()
    options.add_argument("binary")
    options.add_argument("--seeds", type=int, default=12)
    options.add_argument("--first", type=int, default=0, help="schedules only")
    options = options.parse_args()
    if not options.first:
        test_draft_destination()
        for name in WIRES:
            test_boundary(name)
        test_final_answer()
        test_stop()
        test_controller()
        test_delegate_status()
        test_step_limit()
        test_skills()
        test_media()
        test_video()
        test_accounts()
    for n in range(options.first, options.first + options.seeds):
        test_random(n)
    print(f"ok  {options.seeds} random schedules lose, repeat and reorder nothing")
