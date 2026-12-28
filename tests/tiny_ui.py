"""Exercise marked replies in the native host and terminal using local SSE responses."""

import contextlib
import json
import select
import signal
import subprocess

from programmable import BIN, answer, call, cli, service, terminal
from streaming import Stream, history
from terminal import point, tap

FORM = """~~~tny-md
---
tny: 1
---
<form id="note">
  <input id="title" label="Title" required />
  <check id="print">Print</check>
  <button action="submit">Use title</button>
</form>
~~~
"""


def test_native_client():
    requests = []
    literal = "--resume last\n$private !touch never"
    chunks = ['Café\n{"type":"done"}\n', FORM]

    def respond(h):
        requests.append(h.body())
        if len(requests) == 1:
            call(h, "touch never")
        elif len(requests) == 2:
            h.events(
                *({"type": "response.output_text.delta", "delta": t} for t in chunks),
                {"type": "response.completed", "response": {"status": "completed"}},
            )
        else:
            h.events(
                {"type": "response.output_text.delta", "delta": FORM},
                {"type": "response.failed"},
            )

    with service(respond) as (root, env):
        skill = root / ".agents/skills/private"
        skill.mkdir(parents=True)
        (skill / "SKILL.md").write_text("private contents")
        args = ["ask", "--ui"]
        for options in (["--resume", "last"], ["--permission-mode", "auto"], ["text"]):
            cli(root, env, *args, *options, data=b"no", status=1)
        cli(root, env, *args, "--json", data=b"no", status=2)
        assert not requests
        result = cli(root, env, *args, data=literal.encode())
        events = list(map(json.loads, result.stdout.splitlines()))
        sid = events[-1]["session_id"]
        assert sid and events == [
            {"type": "reset"},
            {"type": "reset"},
            *({"type": "delta", "text": t} for t in chunks),
            {
                "type": "done",
                "session_id": sid,
                "output": "".join(chunks),
                "error": None,
            },
        ], events
        assert not (root / "never").exists()
        assert requests[0]["tools"] == []
        assert requests[0]["input"][0]["content"] == literal
        policy = requests[0]["instructions"]
        assert (
            "tny-md" in policy and "tny-ui" in policy and "Display width" not in policy
        )
        assert any(
            m.get("output") == "permission denied (not started)"
            for m in requests[1]["input"]
        )

        failed = cli(root, env, *args, "--resume", sid, data=b"next", status=1)
        users = [m["content"] for m in requests[-1]["input"] if m.get("role") == "user"]
        assert users == [literal, "next"]
        reset, delta, done = map(json.loads, failed.stdout.splitlines())
        assert reset == {"type": "reset"} and delta == {"type": "delta", "text": FORM}
        assert done["type"] == "done" and done["session_id"] == sid
        assert done["error"] and not done["output"]
    print("ok  native client, literal input, command denial, resume and failed stream")


def test_native_interruption():
    stream = Stream()

    def respond(h):
        # The interrupted client may close before the final SSE write.
        with contextlib.suppress(ConnectionError):
            stream(h)

    with service(respond) as (root, env):
        stream.data.put("ready")
        stream.data.put(None)
        first = cli(root, env, "ask", "--ui", data=b"one")
        sid = json.loads(first.stdout.splitlines()[-1])["session_id"]
        args = ["ask", "--ui", "--resume", sid]
        with subprocess.Popen(
            [BIN, *args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            bufsize=0,
            cwd=root,
            env=env,
        ) as p:

            def receive():
                assert select.select([p.stdout], [], [], 5)[0], "missing live UI event"
                return json.loads(p.stdout.readline())

            try:
                p.stdin.write(b"two")
                p.stdin.close()
                assert receive() == {"type": "reset"}
                stream.data.put("partial")
                assert receive() == {"type": "delta", "text": "partial"}
                blocked = cli(root, env, *args, data=b"conflict", status=1)
                assert not blocked.stdout
                p.send_signal(signal.SIGINT)
                done = receive()
                assert done == {
                    "type": "done",
                    "session_id": sid,
                    "output": "",
                    "error": "interrupted",
                }
                assert p.wait(timeout=5) == 130
            finally:
                stream.data.put(None)
                if p.poll() is None:
                    p.kill()
    print("ok  live native stream, single writer and interruption")


def test_host_sections_and_copy():
    requests = []

    def respond(h):
        requests.append(h.body())
        if len(requests) == 1:
            h.reply(
                {
                    "status": "completed",
                    "output": [
                        {
                            "type": "reasoning",
                            "encrypted_content": "opaque-replay-only",
                            "summary": [
                                {
                                    "type": "summary_text",
                                    "text": "Inspect files\nSecond summary line",
                                }
                            ],
                        },
                        {
                            "type": "function_call",
                            "name": "terminal",
                            "call_id": "test",
                            "arguments": json.dumps(
                                {"command": "printf 'one\\ntwo\\n'\nprintf three"}
                            ),
                        },
                    ],
                }
            )
        else:
            answer(h, "Report\n~~~rust\nlet café = 42;\n~~~\n")

    with (
        service(respond) as (root, env),
        terminal(BIN, root, dict(env, SSH_TTY="/dev/pts/1"), cols=65, rows=26) as t,
    ):
        t.tmux("set-option", "-s", "set-clipboard", "on")
        t.send("run\r")
        view = t.expect_all("Reasoning", "exit: 0", "let café", "tok/s")
        assert "opaque-replay-only" not in view and "Second summary" not in view
        t.send("draft")
        view = t.expect("> draft")
        t.send(tap(view, "Reasoning"))
        view = t.expect_all("Second summary line", "collapse")
        t.send(tap(view, "Reasoning", 61))
        t.expect("Copy sent")
        assert t.tmux("show-buffer") == "Inspect files\nSecond summary line"
        t.send(tap(view, "Reasoning"))
        view = t.expect("> draft")
        t.send(tap(view, "exit: 0"))
        view = t.expect_all("printf three", "│ two", "collapse")
        t.send(tap(view, "exit: 0", 61))
        t.expect("Copy sent")
        assert "printf three\nexit: 0\none\ntwo\nthree" in t.tmux("show-buffer")
        t.send(tap(view, "exit: 0"))
        view = t.expect("> draft")
        t.send("\x19")
        t.expect_all("printf three", "collapse")
        t.send("\x19")
        view = t.expect("> draft")
        code_row = next(
            i for i, line in enumerate(view.splitlines()) if "let café" in line
        )
        t.send(point(code_row + 2, 61) + point(code_row + 2, 61, release=True))
        t.expect("Copy sent")
        assert t.tmux("show-buffer") == "let café = 42;"
        assert len(requests) == 2
    print("ok  host sections, clipboard contents and draft preservation")


def test_light_table():
    requests = []

    def respond(h):
        requests.append(h.body())
        index = len(requests)
        if index <= 3:
            (root / "result").write_text(
                f"attempt {index}\n" + "stable\n" * 30 + f"last {index}\n"
            )
            call(h, "cat result", str(index))
        else:
            answer(h, "Inspection complete")

    with (
        service(respond) as (root, env),
        terminal(BIN, root, env, cols=100, rows=22) as t,
    ):
        t.send("inspect\r")
        t.expect_all("Inspection complete", "ctrl-l compare")
        t.send("draft")
        t.expect("> draft")
        t.tmux("send-keys", "C-l")
        t.expect_all(
            "Light Table", "attempt 1", "attempt 3", "26 unchanged", "block 1/2"
        )
        t.send("]")
        t.expect("block 2/2")
        t.send("f")
        expanded = t.expect_all("last 3", "f fold")
        assert "26 unchanged" not in expanded and "attempt 1" not in expanded
        t.send("[")
        t.expect_all("attempt 1", "block 1/2")
        t.send(point(6, 43) + point(6, 43, release=True))
        t.expect_all("last 1", "last 3")
        t.tmux("send-keys", "Left")
        t.expect_all("last 1", "last 2")
        t.size(38, 22)
        narrow = t.expect_all("last 2", "space flip")
        assert "last 1" not in narrow
        t.tmux("send-keys", "Space")
        first = t.expect("last 1")
        assert first.splitlines().index(" − last 1") == narrow.splitlines().index(
            " + last 2"
        )
        t.tmux("send-keys", "Up")
        t.expect("attempt 1")
        t.size(100, 22)
        t.tmux("send-keys", "Enter")
        t.expect_all("attempt 1", "attempt 2")
        t.tmux("send-keys", "Escape")
        t.expect("> draft")
        assert len(requests) == 4
    print("ok  Light Table flips aligned results and restores the draft")


def test_edit():
    stream = Stream()
    with (
        service(stream) as (root, env),
        terminal(BIN, root, env, cols=80, rows=26) as t,
    ):
        t.send("ask for a title\r")
        stream.data.put("First paragraph\n" + FORM[:-4])
        view = t.expect("First paragraph")
        assert "ctrl-g form" not in view
        t.send("keep")
        t.expect("> keep")
        stream.data.put("~~~\nLast paragraph\n")
        stream.data.put(None)
        view = t.expect_all(
            "First paragraph", "Use title", "Last paragraph", "ctrl-g form"
        )
        assert "<form " not in view and "tny-md" not in view, view
        assert (
            view.index("First paragraph")
            < view.index("Use title")
            < view.index("Last paragraph")
        )
        t.send("\x07")
        t.expect("esc cancel")
        t.send("\x1b[200~Café 界\x1b[201~")
        t.expect("Café 界")
        t.size(55, 16)
        t.expect_all("Café 界", "Use title")
        t.send("\t \t\r\r")
        text = "keep Title = Café 界 · Print = yes"
        t.expect("> " + text)
        t.send("!")
        t.expect("> " + text + "!")
        assert len(stream.requests) == 1
        t.send("\r")
        stream.data.put("Accepted\n")
        stream.data.put(None)
        t.expect("Accepted")
        assert len(stream.requests) == 2
        users = [
            m["content"]
            for m in stream.requests[-1]["input"]
            if m.get("role") == "user"
        ]
        assert users[-1] == text + "!", users
        assert history(t).count("Use title") == 1
    print("ok  ordered reply, paste, resize, explicit submit and separate send")


def test_series_draft():
    stream = Stream()
    source = """~~~tny-md
---
tny: 1
---
<form id="trace">
  <series id="sample" label="Latency" unit="ms" ids="r1,r2,r3" values="10,900,11" />
  <button action="submit">Stage sample</button>
</form>
~~~
"""
    with service(stream) as (root, env), terminal(BIN, root, env) as t:
        t.send("plot latency\r")
        stream.data.put(source)
        stream.data.put(None)
        t.expect("ctrl-g form")
        t.send("\x07")
        t.expect("esc cancel")
        t.send(" \t\r")
        t.expect("> Latency = r2 · 900 ms (2/3)")
        assert len(stream.requests) == 1


def test_cancel_and_replay():
    stream = Stream()
    with service(stream) as (root, env):
        with terminal(BIN, root, env) as t:
            t.send("request two reviews\r")
            stream.data.put(FORM + "Next review\n" + FORM)
            stream.data.put(None)
            t.expect("ctrl-g form")
            t.send("earlier\x07")
            t.expect("esc cancel")
            t.send("Do not keep")
            t.expect("Do not keep")
            t.send("\x1b")
            t.expect_all("> earlier", "ctrl-g form")
            t.send("\x07")
            view = t.expect("esc cancel")
            assert "Do not keep" not in view
            t.send("\x03")
            t.expect("> earlier")
            t.send("\x07")
            t.expect("no interactive card")
            assert len(stream.requests) == 1
        with terminal(BIN, root, env, "--resume", "last") as t:
            t.send("\x07")
            view = t.expect_all("read-only", "Use title", "Next review")
            assert "ctrl-g form" not in view and "Do not keep" not in view
            assert len(stream.requests) == 1
    print("ok  cancellation, repeated instances and read-only session replay")


def test_legacy_replay():
    stream = Stream()
    with service(stream) as (root, env):
        with terminal(BIN, root, env) as t:
            t.send("ask for a choice\r")
            stream.data.put(
                'Earlier\n~~~tny-ui\n{"id":"old","choices":[["Legacy","Old"]]}\n~~~\nLater'
            )
            stream.data.put(None)
            t.expect("ctrl-g card")
        with terminal(BIN, root, env, "--resume", "last") as t:
            t.send("/view\r")
            view = t.expect_all("read-only", "Earlier", "○ Legacy", "Later")
            assert view.index("Earlier") < view.index("○ Legacy") < view.index("Later")
            assert "ctrl-g card" not in view
            assert len(stream.requests) == 1
    print("ok  legacy replay renders once without enabling old controls")


def test_button_is_literal(label, previous="", *, history_roundtrip=False):
    stream = Stream()
    with service(stream) as (root, env), terminal(BIN, root, env, "--fullscreen") as t:
        t.send("ask for a button\r")
        stream.data.put(
            f'~~~tny-md\n---\ntny: 1\n---\n<button action="submit">{label}</button>\n~~~'
        )
        stream.data.put(None)
        t.expect("ctrl-g form")
        t.send(previous + "\x07")
        t.expect("esc cancel")
        t.send("\r")
        staged = t.expect("@ files")
        assert any(
            row.strip().startswith("> ") and row.strip()[1:].strip() == label.strip()
            for row in staged.splitlines()
        ), staged
        if history_roundtrip:
            t.tmux("send-keys", "Up")
            t.expect("> ask for a button")
            t.tmux("send-keys", "C-a", "C-k", "Down")
            t.expect("> " + label)
        assert len(stream.requests) == 1
        t.send("\r")
        stream.data.put("Received literal\n")
        stream.data.put(None)
        try:
            t.expect("Received literal")
        except AssertionError as exc:
            created = (root / "never").exists()
            raise AssertionError(
                f"{label!r} produced {len(stream.requests)} requests, file created = {created}"
            ) from exc
        assert len(stream.requests) == 2
        users = [
            m["content"]
            for m in stream.requests[-1]["input"]
            if m.get("role") == "user"
        ]
        assert users[-1] == label.strip(), users
        assert not (root / "never").exists()
    print(
        f"ok  literal button {label!r}, prior text {previous!r}, history {history_roundtrip}"
    )


if __name__ == "__main__":
    test_native_client()
    test_native_interruption()
    test_host_sections_and_copy()
    test_light_table()
    test_edit()
    test_series_draft()
    test_cancel_and_replay()
    test_legacy_replay()
    test_button_is_literal("!touch never")
    test_button_is_literal("/clear")
    test_button_is_literal("  !touch never", "   ")
    test_button_is_literal("  /clear", "   ")
    test_button_is_literal("!touch never", history_roundtrip=True)
    test_button_is_literal("/clear", history_roundtrip=True)
