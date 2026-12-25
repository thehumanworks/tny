"""Drive tiny_ui over real MCP stdio, a paired viewer, and tmux SGR input."""

import base64
import contextlib
import json
import os
import pathlib
import pty
import select
import subprocess
import sys
import tempfile
import termios
import time

from programmable import PNG
from terminal import point, tap, terminal

BIN = pathlib.Path(sys.argv[1]).resolve()
CARD = {
    "id": "build",
    "title": "Test run",
    "badge": "CI",
    "accent": "lilac",
    "slider": {"name": "Jobs", "min": 1, "max": 10, "value": 2},
    "checks": [["Lint", False]],
    "choices": [["Run", "Run"], ["Inspect", "Inspect the output"]],
}
ARGS = {"cards": [CARD]}


class Client:
    def __init__(self, proc):
        self.proc = proc
        self.number = 0

    def send(self, method, params=None, notify=False):
        request = {"jsonrpc": "2.0", "method": method, "params": params or {}}
        if not notify:
            self.number += 1
            request["id"] = self.number
        self.proc.stdin.write(json.dumps(request).encode() + b"\n")
        self.proc.stdin.flush()
        return self.number

    def receive(self, number):
        assert select.select([self.proc.stdout], [], [], 5)[0], "no reply"
        line = self.proc.stdout.readline()
        assert b"\x1b" not in line
        response = json.loads(line)
        assert response["id"] == number and response["jsonrpc"] == "2.0", response
        return response["result"]

    def call(self, args=ARGS):
        return self.send("tools/call", {"name": "tiny_ui", "arguments": args})


@contextlib.contextmanager
def server(*args):
    with subprocess.Popen(
        [BIN, "mcp", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0
    ) as proc:
        try:
            c = Client(proc)
            hello = c.receive(c.send("initialize", {"protocolVersion": "2025-06-18"}))
            assert hello["protocolVersion"] == "2025-06-18"
            c.send("notifications/initialized", notify=True)
            tools = c.receive(c.send("tools/list"))["tools"]
            assert [tool["name"] for tool in tools] == ["tiny_ui"]
            assert "cards" in tools[0]["inputSchema"]["properties"]
            yield c
        finally:
            proc.stdin.close()
            assert proc.wait(timeout=5) == 0


def preview():
    with server() as c:
        result = c.receive(c.call())
        assert result["structuredContent"]["status"] == "preview"
        text = result["content"][0]["text"]
        assert "☐ Lint" in text and "Test run" in text and "\x1b" not in text
        raw = base64.b64encode(PNG).decode()
        image = c.receive(c.call(dict(ARGS, image={"alt": "Test image", "png": raw})))
        assert base64.b64decode(image["content"][1]["data"]).startswith(PNG[:8])
        assert "Test image" in image["content"][0]["text"]
        for args in [
            {},
            {"cards": [CARD, CARD]},
            {"cards": [dict(CARD, run="ignored")]},
            {"cards": [dict(CARD, accent="red")]},
            dict(ARGS, image={"alt": "Bad", "png": "AAAA"}),
        ]:
            assert c.receive(c.call(args))["isError"]
        assert c.receive(c.send("ping")) == {}
    print(
        "ok  standalone MCP discovery, validation, Kitty image data and plain fallback"
    )


def kitty_preview():
    master, slave = pty.openpty()

    def read_until(token):
        deadline = time.monotonic() + 6
        data = bytearray()
        while time.monotonic() < deadline:
            if select.select([master], [], [], 0.1)[0]:
                data.extend(os.read(master, 65536))
                if token in data:
                    return data
        raise AssertionError((token, data[-200:]))

    try:
        before = termios.tcgetattr(slave)
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "sample.json"
            picture = {"alt": "Sample PNG", "png": base64.b64encode(PNG).decode()}
            path.write_text(json.dumps(dict(ARGS, image=picture)))
            with subprocess.Popen(
                [BIN, "view", path],
                stdin=slave,
                stdout=slave,
                env={"TERM": "xterm-kitty", "KITTY_WINDOW_ID": "1", "LANG": "C.UTF-8"},
            ) as proc:
                try:
                    first = read_until(b"Submit")
                    assert b"\x1b_Gi=31," in first and b"Sample PNG" in first
                    assert b"\x1b_Ga=T" not in first
                    os.write(master, b"\x1b_Gi=31;OK\x1b\\")
                    shown = read_until(b"\x1b_Ga=T,t=d,f=100")
                    assert b"\x1b_Ga=T" in shown
                    os.write(master, b"\t\x1b[C")
                    update = read_until("‹ 3 ›".encode())
                    assert b"\x1b_Ga=T" not in update
                    os.write(master, b"\x13")
                    result = read_until(b'"status":"submitted"')
                    assert b"\x1b[?1049l" in result and b'"value":3' in result
                    assert proc.wait(timeout=5) == 0
                    assert termios.tcgetattr(slave) == before
                finally:
                    if proc.poll() is None:
                        proc.kill()
    finally:
        os.close(master)
        os.close(slave)
    print(
        "ok  standalone Kitty PNG, incremental frames, JSON result and terminal restore"
    )


def viewer():
    name = f"test-{os.getpid()}"
    with (
        tempfile.TemporaryDirectory() as tmp,
        terminal(
            BIN,
            pathlib.Path(tmp),
            dict(os.environ, SSH_TTY="/dev/pts/1"),
            "listen",
            name,
            cols=75,
            rows=20,
            ready="Waiting for a card",
            quit_keys="\x03",
        ) as t,
        server(name) as c,
    ):
        t.tmux("set-option", "-s", "set-clipboard", "on")
        initial = c.call(
            {
                "cards": [
                    {"id": "report", "title": "Complete", "steps": [["Built", "done"]]}
                ]
            }
        )
        assert c.receive(initial)["structuredContent"] == {"status": "displayed"}
        t.expect("✓ Built")
        call = c.call()
        t.expect("Test run")
        assert c.receive(c.send("ping")) == {}
        assert c.receive(c.call())["isError"]
        # Tab focuses, arrows adjust, Space toggles, Enter selects. No implicit submit.
        t.send("\t\x1b[C\t ")
        t.expect("☑ Lint")
        t.send("\x1b[F\r")
        view = t.expect("● Inspect")
        assert "‹ 3 ›" in view, view
        assert not select.select([c.proc.stdout], [], [], 0.1)[0]
        t.send("\x13")
        response = c.receive(call)["structuredContent"]
        assert response == {
            "status": "submitted",
            "answers": [
                {
                    "id": "build",
                    "slider": {"name": "Jobs", "value": 3},
                    "checks": [["Lint", True]],
                    "choice": ["Inspect", "Inspect the output"],
                }
            ],
        }, response
        t.expect("Waiting for a card")
        # Named controls round-trip unchanged, including through real MCP stdio.
        check = {"id": "lint", "label": "Check style", "checked": False}
        choice = {"id": "open", "label": "Details", "reply": "Show results"}
        slider = dict(CARD["slider"], id="workers")
        named = dict(
            CARD, title="Named form", checks=[check], choices=[choice], slider=slider
        )
        invalid = dict(named, choices=[dict(choice, id=check["id"])])
        assert c.receive(c.call({"cards": [invalid]}))["isError"]
        call = c.call({"cards": [named]})
        view = t.expect("Named form")
        t.send(tap(view, "☐ Check style"))
        view = t.expect("☑ Check style")
        t.send(tap(view, "Show results"))
        view = t.expect("● Details")
        t.send(tap(view, "Submit", 60))
        assert c.receive(call)["structuredContent"] == {
            "status": "submitted",
            "answers": [
                {
                    "id": "build",
                    "slider": {"id": "workers", "name": "Jobs", "value": 2},
                    "checks": [dict(check, checked=True)],
                    "choice": choice,
                }
            ],
        }
        t.expect("Waiting for a card")
        # Narrow screen, full-width tap, drag across another control, then rotate.
        t.size(34, 13)
        call = c.call()
        view = t.expect("☐ Lint")
        t.send(tap(view, "☐ Lint", 29))
        view = t.expect("☑ Lint")
        y = next(i + 1 for i, s in enumerate(view.splitlines()) if "‹ 2 ›" in s)
        t.send(point(y, 31) + point(y + 1, 1, 32) + point(y + 1, 1, release=True))
        view = t.expect("‹ 1 ›")
        assert "☑ Lint" in view
        t.size(48, 16)
        view = t.expect("╰" + "─" * 40 + "[Copy]╯")
        assert "Submit  Ctrl-S" in view
        t.send(tap(view, "[Copy]", 44))
        t.expect("Copy sent")
        assert t.tmux("show-buffer").splitlines() == [
            "Jobs = 1",
            "[x] Lint",
            "[ ] Run",
            "[ ] Inspect",
            "Inspect the output",
        ]
        t.send(tap(view, "○ Run"))
        view = t.expect("● Run")
        t.send(tap(view, "Submit", 39))
        answer = c.receive(call)["structuredContent"]["answers"][0]
        assert answer["slider"]["value"] == 1 and answer["checks"] == [["Lint", True]]
        assert answer["choice"] == ["Run", "Run"]
        t.expect("Waiting for a card")
        call = c.call()
        view = t.expect("☐ Lint")
        t.send(tap(view, "☐ Lint"))
        view = t.expect("☑ Lint")
        t.send(tap(view, "Cancel"))
        assert c.receive(call)["structuredContent"] == {"status": "cancelled"}
        t.expect("Waiting for a card")
        call = c.call()
        t.expect("Test run")
        c.send("notifications/cancelled", {"requestId": call}, notify=True)
        t.expect("Waiting for a card")
        assert c.receive(c.send("ping")) == {}
    print(
        "ok  paired viewer, cancellation, explicit submission, keys, taps, drag, rotation, tty cleanup"
    )


if __name__ == "__main__":
    preview()
    kitty_preview()
    viewer()
