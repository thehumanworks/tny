"""Exercise marked replies in the real Tiny terminal using local SSE responses."""

import json

from programmable import BIN, answer, service, terminal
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
    test_host_sections_and_copy()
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
