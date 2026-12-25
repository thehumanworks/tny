"""Exercise the real viewer with a controlling PTY and separate data pipes."""

import base64
import contextlib
import json
import os
import pty
import select
import signal
import subprocess
import sys
import tempfile
import termios
import time
from pathlib import Path

UI = Path(sys.argv[1]).resolve()
EXAMPLES = Path(__file__).resolve().parents[1] / "crates/ui/examples"
DOCS = EXAMPLES / "documents"
COVER = DOCS / "cover.tny.md"
SOURCE = """---
tny: 1
---
## Review
<form id="review">
  <input id="title" label="Title" required />
  <check id="credit">Add credit</check>
  <button action="submit">Submit</button>
</form>
"""
QUERY = b"\x1b_Gi=31,"
KITTY = b"\x1b_Ga=T"
OK = b"\x1b_Gi=31;OK\x1b\\"
BLOCK = "▀".encode()
ALT = b"Sunset over a lake"
ENTER = b"\x1b[?1049h"
EXIT = b"\x1b[?1049l"


def environment(home, **changes):
    base = {"LANG": "C.UTF-8", "HOME": home, "TERM": "xterm-kitty"}
    return {**base, **changes}


def plain(home, *args, data=None, ok=True, **env):
    p = subprocess.run(
        [UI, *args],
        input=data or b"",
        env=environment(home, **env),
        capture_output=True,
        cwd=home,
        timeout=6,
        start_new_session=True,
        check=False,
    )
    assert p.returncode == (0 if ok else 1), (args, p.stderr, p.stdout[:120])
    assert b"\x1b" not in p.stdout + p.stderr
    return p.stdout if ok else p.stderr


class Review:
    def __init__(
        self, home, args, data, environment, width=76, height=20, command="view"
    ):
        self.master, self.slave = pty.openpty()
        self.before = termios.tcgetattr(self.slave)
        self.resize(width, height)

        # Claim the new session's controlling terminal in a separate child
        # interpreter. No Python runs between fork and the first exec.
        # Darwin revokes the PTY on session leader exit. Check the line
        # discipline in that leader *after* the viewer exits, before revoke.
        claim = """
import fcntl, os, signal, subprocess, sys, termios
fd = int(sys.argv[1])
fcntl.ioctl(fd, termios.TIOCSCTTY, 0)
if sys.platform != "darwin":
    os.close(fd)
    os.execv(sys.argv[2], sys.argv[2:])
before = termios.tcgetattr(fd)
with subprocess.Popen(sys.argv[2:]) as viewer:
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, lambda signum, frame: viewer.send_signal(signum))
    code = viewer.wait()
    assert termios.tcgetattr(fd) == before
    sys.exit(code)
"""
        self.p = subprocess.Popen(
            [
                sys.executable,
                "-I",
                "-S",
                "-c",
                claim,
                str(self.slave),
                UI,
                command,
                *args,
            ],
            cwd=home,
            env=environment,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            pass_fds=(self.slave,),
            start_new_session=True,
        )
        if data is not None:
            self.p.stdin.write(data)
        self.p.stdin.close()
        self.output = b""

    def resize(self, width, height):
        termios.tcsetwinsize(self.slave, (height, width))

    def send(self, data):
        os.write(self.master, data)

    def read(self, seconds=0.2):
        if select.select([self.master], [], [], seconds)[0]:
            data = os.read(self.master, 65536)
            self.output += data
            return data
        return b""

    def expect(self, *tokens):
        deadline = time.monotonic() + 8
        seen = b""
        while time.monotonic() < deadline:
            seen += self.read()
            if all(token in seen for token in tokens):
                return seen
            if self.p.poll() is not None:
                break
        raise AssertionError((tokens, self.output[-400:], self.p.poll()))

    def finish(self):
        deadline = time.monotonic() + 8
        while self.p.poll() is None and time.monotonic() < deadline:
            self.read(0.05)
        while self.read(0):
            pass
        assert self.p.poll() == 0, (self.p.poll(), self.output[-250:])
        assert self.p.stderr.read() == b""
        response = self.p.stdout.read()
        assert b"\x1b" not in response and response.count(b"\n") == 1
        assert self.output.count(ENTER) == self.output.count(EXIT) == 1
        for code in (b"\x1b[?25h", b"\x1b[?7h"):
            assert code in self.output.split(EXIT)[-1]
        if sys.platform != "darwin":  # checked in the session leader above
            assert termios.tcgetattr(self.slave) == self.before
        return json.loads(response)

    def close(self):
        if self.p.poll() is None:
            self.p.kill()
            self.p.wait(3)
        os.close(self.master)
        os.close(self.slave)
        self.p.stdout.close()
        self.p.stderr.close()


@contextlib.contextmanager
def review(home, *args, data=None, width=76, height=20, command="view", **env):
    session = Review(home, args, data, environment(home, **env), width, height, command)
    try:
        yield session
    finally:
        session.close()


def explore(home):
    args = ["--field", "latency", "--unit", "ms"]
    for count in [100, 10000]:
        data = b"".join(
            json.dumps(
                {
                    "id": f"r{i}",
                    "latency": 900 if i == 42 else 10,
                    "extra": "local-only",
                }
            ).encode()
            + b"\n"
            for i in range(count)
        )
        chart = plain(home, "explore", *args, data=data)
        assert b"Max 900 ms r42" in chart and b"local-only" not in chart
        assert len(chart) < 600 and f"{count} samples".encode() in chart
    for bad, message in [
        (b"", b"expected 1"),
        (b"bad", b"row 1"),
        (b'{"id":"r","latency":"3"}', b"finite number"),
        (b'{"id":"r","latency":2}\n' * 2, b"row 2: duplicate"),
        (data + b"{}\n", b"10000 sample limit"),
        (b"x" * 16385, b"16384 bytes"),
        (b"x" * ((4 << 20) + 1), b"4194304 bytes"),
    ]:
        assert message in plain(home, "explore", *args, data=bad, ok=False)
    reader, writer = os.pipe()
    os.close(reader)
    with os.fdopen(writer, "wb") as closed:
        subprocess.run([UI, "explore", *args], input=data, stdout=closed, check=True)
    for cancel in (True, False):
        with review(
            home,
            *args,
            "--select",
            "--revision",
            "7",
            command="explore",
            data=data,
            SSH_TTY="/dev/pts/1",
        ) as t:
            t.expect(ENTER, b"Max 900 ms r42")
            t.send(b" ")
            t.expect(b"Samples", b"r42", b"r43")
            t.send(b"\r")
            t.expect(b"local-only")
            t.send(b"\x1b[<0;72;20M\x1b[<0;72;20m")
            t.expect(b"\x1b]52;c;" + base64.b64encode(data.splitlines()[42]) + b"\x07")
            if cancel:
                t.send(b"\x1b")
                assert t.finish() == {"status": "cancelled"}
                continue
            t.send(b"\r")
            t.expect(b"Submit sample")
            t.resize(32, 20)
            t.expect(b"r42")
            t.send(b"\t\r")
            result = t.finish()
            assert result == {
                "status": "submitted",
                "dataset": "stdin",
                "revision": 7,
                "values": {"sample": "r42"},
            }
            assert len(json.dumps(result).encode()) < 200


def basics(home):
    label = b"Please submit by pressing"
    doc = DOCS / "submit.tny.md"
    src = doc.read_bytes()
    text = src.decode().split("---\n", 2)[-1]
    expected = plain(home, "render", doc)
    assert label in expected
    assert expected == plain(home, "render", "--text", text)
    assert expected == plain(home, "render", "-", data=src)
    assert expected == plain(home, "render", data=src, TERM="dumb")
    assert expected == plain(home, "render", doc, "--theme", "spruce")
    assert expected == plain(
        home, "render", doc, "--tokens", EXAMPLES / "themes/cobalt.tokens.json"
    )
    assert b"controlling terminal" in plain(home, "view", doc, ok=False)
    assert b"render" in plain(home, "view", doc, TERM="dumb", ok=False)
    for options, data in [
        (["check", "-"], b"---\ntny: 2\n---\nbad"),
        (["check", "-"], b"a" * 16385),
        (["compile", "-"], b"\xff"),
        (["render", "--text", "<script>bad()</script>"], None),
        (["render", "--text", "\x1b]52;c;test\x07"], None),
        (["view", "--text", "<form>"], None),
        (["render", "--width", "0", doc], None),
        (["render", "--theme", "typo", doc], None),
    ]:
        plain(home, *options, data=data, ok=False)
    assert list(Path(home).iterdir()) == []
    print(
        "Standalone file, text, pipe, no terminal, tokens, invalid input and clean home passed"
    )


def actions(home):
    with review(home, "-", data=SOURCE.encode(), SSH_TTY="/dev/pts/1") as t:
        t.expect(ENTER, b"Submit", b"Title")
        # A physical click writes OSC 52 on the controlling TTY. The form
        # stays focused and stdout still carries only the final result.
        t.send(b"\x1b[<0;72;1M\x1b[<0;72;1m")
        t.expect(b"\x1b]52;c;" + base64.b64encode(b"## Review") + b"\x07")
        # Paste is never a key sequence. The invalid newline rejects the
        # entire paste. Then exercise UTF-8 editing and a genuine resize.
        t.send(b"\x1b[200~must not submit\r\x1b[201~")
        t.expect(b"control")
        assert t.p.poll() is None
        title = "e\u0301 北 🇬🇧"
        t.send(b"\x1b[200~" + title.encode() + b"\x1b[201~")
        t.expect(title.encode())
        t.resize(30, 13)
        t.expect(b"\x1b[2J", "北".encode())
        t.send(b"\t \t\r")
        result = t.finish()
        assert result["status"] == "submitted" and result["id"] == "review"
        assert result["values"] == {"title": title, "credit": True}
        assert title in result["draft"]
    with review(home, "--text", '<button action="submit">Submit</button>') as t:
        t.expect(b"Submit")
        t.send(b"\r")
        assert t.finish()["status"] == "submitted"
    for key in (b"\x03", b"\x1b", signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        with review(home, COVER) as t:
            t.expect(b"Last light")
            if isinstance(key, bytes):
                t.send(key)
            else:
                t.send(b"\x1b[200~partial paste")
                t.p.send_signal(key)
            assert t.finish() == {"status": "cancelled"}
    print(
        "Controlling TTY, Unicode paste, resize, submit, Escape, Ctrl+C and signal cleanup passed"
    )


def canvas(home):
    # Fullscreen erasure and row changes must use the same theme as the
    # spans, even on a light terminal. The host's palette stays untouched.
    for theme, rgb in [
        ("classic", b"255;255;255;48;2;0;0;0"),
        ("cobalt", b"15;33;65;48;2;241;246;255"),
    ]:
        with review(home, COVER, "--theme", theme, width=32) as t:
            data = t.expect(b"\x1b[?2026l", b"Last light")
            base = b"\x1b[0;38;2;" + rgb + b"m"
            assert base + b"\x1b[2J" in data
            assert base + b"\x1b[2K" in data
            assert b"Esc cancel" in data
            t.send(b"!")
            updated = t.expect(b"Last light!", b"\x1b[?2026l")
            assert base + b"\x1b[2K" in updated and b"\x1b[2J" not in updated
            t.send(b"\x03")
            assert t.finish() == {"status": "cancelled"}
    for width in [13, 20, 25, 31, 35, 48, 63, 64]:
        with review(home, COVER, width=width, NO_COLOR="1") as t:
            frame = t.expect(b"\x1b[?2026l")
            assert b"Esc" in frame and b"Tab" in frame and b"Enter" in frame
            assert b";38;" not in frame and b";48;" not in frame
            t.send(b"\x03")
            t.finish()
    print(
        "Themed full-screen and row erasure, narrow hints and plain color policy passed"
    )


def images(home):
    asset = "lake=" + str(DOCS / "lake.png")
    data = plain(home, "render", "--asset", asset, COVER, "--images", "kitty")
    assert ALT in data and BLOCK not in data
    with review(home, COVER) as t:
        seen = t.expect(ALT, b"Submit")
        assert QUERY not in seen and BLOCK not in seen
        t.send(b"\x03")
        t.finish()

    for env, query, blocks in [
        ({}, True, True),
        ({"TMUX": "/tmp/example", "COLORTERM": "truecolor"}, False, True),
        ({"TERM": "vt100", "LANG": "C"}, False, False),
        ({"TERM": "xterm-256color"}, True, True),
        ({"TERM": "screen-256color"}, False, True),
        ({"TERM": "xterm-color"}, False, False),
        ({"NO_COLOR": "1"}, False, False),
    ]:
        with review(home, COVER, "--asset", asset, **env) as t:
            seen = t.expect(ALT, b"Submit")
            assert (QUERY in seen) == query and (BLOCK in seen) == blocks, (
                env,
                seen[:200],
            )
            assert KITTY not in seen
            if "256color" in env.get("TERM", ""):
                assert b";38;5;" in seen and b";38;2;" not in seen
            t.send(b"\x1b_Gi=31;ENOSYS\x1b\\" + b"\x1b_Gi=31;OK-but-no\x1b\\")
            t.send(b"\t \t\r")
            assert t.finish()["values"] == {"title": "Last light", "credit": True}
            assert KITTY not in t.output
    with review(home, "--asset", asset, COVER) as t:
        t.expect(QUERY)
        t.send(OK)
        t.expect(KITTY, ALT, b"Submit")
        transmissions = t.output.count(KITTY)
        t.send(b"\t \t\r")
        assert t.finish()["values"]["credit"] is True
        assert t.output.count(KITTY) == transmissions == 1
    # Kitty images survive erasure of the text on a row. A hidden image must
    # leave the screen before the following button moves into its rectangle.
    toggle = b"""---
tny: 1
---
<form id="cover">
  <check id="show" checked>Include preview</check>
  <when for="show"><image ref="lake" alt="Sunset over a lake" /></when>
  <button action="submit">Use this setting</button>
</form>
"""
    with review(home, "--asset", asset, "-", data=toggle) as t:
        t.expect(QUERY, ALT, b"Use this setting", b"\x1b[?2026l")
        t.send(OK)
        t.expect(KITTY, ALT, b"Use this setting", b"\x1b[?2026l")
        # A single style reset lets Kitty present its decoded texture even
        # when no cursor is blinking and the user never types another key.
        settled = b"\x1b[?2026l\x1b[0m"
        deadline = time.monotonic() + 2
        while not t.output.endswith(settled) and time.monotonic() < deadline:
            t.read()
        assert t.output.endswith(settled) and not t.read(0.1)
        t.send(b" ")
        hidden = t.expect(b"[ ] Include preview", b"Use this setting")
        assert KITTY not in hidden and ALT not in hidden
        assert 0 <= hidden.find(b"\x1b[2J") < hidden.find(b"Use this setting")
        t.send(b" ")
        t.expect(KITTY, ALT, b"[x] Include preview")
        t.send(b"\t\r")
        assert t.finish()["values"] == {"show": True}
        assert t.output.count(KITTY) == 2
        assert t.output.count(b"\x1b[?2026h") == t.output.count(b"\x1b[?2026l")
    with review(home, COVER, "--asset", asset) as t:
        t.expect(QUERY, b"Submit")
        time.sleep(0.45)
        t.send(OK + b"\t \t\r")
        assert t.finish()["values"] == {"title": "Last light", "credit": True}
        assert KITTY not in t.output
    with review(home, COVER, "--asset", asset, width=15, height=5) as t:
        t.expect(ENTER, b"Title")
        t.send(b"\x03")
        assert t.finish() == {"status": "cancelled"}
    print(
        "Kitty handshake, rejected, absent, late, tmux, colour, tiny and text-only passed"
    )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as home:
        basics(home)
        explore(home)
        actions(home)
        canvas(home)
        images(home)
