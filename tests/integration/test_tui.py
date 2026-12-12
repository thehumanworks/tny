#!/usr/bin/env python3
"""pty-driven integration test for the interactive TUI (docs/tui.md).

Covers:
  1. first paint happens with no backend connect (runs with no API key at all)
  2. a typed prompt streams a real turn through the mock provider ("MOCK-OK")
  3. the /quit palette entry exits 0 and the terminal is left cooked
  4. the slash palette filters and dispatches commands
  5. the y/a/n approval UI blocks a sensitive tool and 'n' denies it
  6. the `--version` fast path is untouched

Pure stdlib: pty, os, select, subprocess, termios.
"""

import fcntl
import itertools
import json
import os
import pty
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer

from code_mode_fixture import code_response_events

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
TNY = (
    sys.argv[1]
    if len(sys.argv) > 1
    else os.environ.get("TNY", os.path.join(ROOT, "build", "tny"))
)
MOCK = os.path.join(HERE, "mock_openai.py")

# The version is derived from git at build time (docs/adr/0014); read it from
# the binary once and assert against that, never against a literal.
VERSION = subprocess.run(
    [TNY, "--version"], capture_output=True, text=True, timeout=10
).stdout.strip()
BANNER = f"tny {VERSION}"

# The pty the tests drive. test_menu_overlay_transient needs the whole /help
# overlay *and* some transcript on screen at once, so the window has to hold
# the menu (3 key-hint rows + one row per /command + the "esc hides" footer)
# plus tny's own status and composer rows, plus the banner and hint lines it
# asserts survive. Adding a /command grows the menu by a row; when this stops
# leaving headroom, raise ROWS rather than trimming the menu.
ROWS, COLS = 50, 100

ANSI = re.compile(r"\x1b\[[0-9;?]*[a-zA-Z]|\x1b[()][B0]|\r")


def clean(s):
    return ANSI.sub("", s)


class Screen:
    """Tiny terminal emulator for the escape subset tny emits (tui_draw.c:
    CR, LF, CUU, CUF, ED, SGR, cursor home, 2J/3J). Renders what a user
    would actually SEE, which is the only way to assert that transient
    blocks (popover, overlay) really left the screen."""

    SEQ = re.compile(r"\x1b\[([0-9;?]*)([a-zA-Z])|\x1b([78])")

    def __init__(self, rows=ROWS, cols=COLS):
        self.rows, self.cols = rows, cols
        self.grid = [[" "] * cols for _ in range(rows)]
        self.r = self.c = 0
        self.autowrap = True
        self.scroll_top, self.scroll_bottom = 0, rows - 1
        self.primary = None

    def resize(self, rows, cols):
        self.grid = [
            row[:cols] + [" "] * max(0, cols - len(row)) for row in self.grid[:rows]
        ]
        self.grid.extend([[" "] * cols for _ in range(rows - len(self.grid))])
        self.rows, self.cols = rows, cols
        self.r, self.c = min(self.r, rows - 1), min(self.c, cols - 1)
        self.scroll_top, self.scroll_bottom = 0, rows - 1

    def _put(self, ch):
        if self.c >= self.cols:
            if not self.autowrap:
                self.c = self.cols - 1
                self.grid[self.r][self.c] = ch
                return
            self.c = 0
            self._lf()
        self.grid[self.r][self.c] = ch
        self.c += 1

    def _lf(self):
        if self.r == self.scroll_bottom:
            self.grid.pop(self.scroll_top)
            self.grid.insert(self.scroll_bottom, [" "] * self.cols)
        elif self.r < self.rows - 1:
            self.r += 1

    def feed(self, s):
        i = 0
        while i < len(s):
            ch = s[i]
            if ch == "\x1b":
                m = self.SEQ.match(s, i)
                if not m:
                    i += 1
                    continue
                if m.group(3):  # DECSC / DECRC around the size probe (ADR 0054)
                    if m.group(3) == "7":
                        self.saved = (self.r, self.c)
                    else:
                        self.r, self.c = getattr(self, "saved", (0, 0))
                    i = m.end()
                    continue
                args, fin = m.group(1), m.group(2)
                n = int(args.split(";")[0]) if args and args[0].isdigit() else None
                if args.startswith("?") and fin in ("h", "l"):
                    for mode in args[1:].split(";"):
                        if mode == "7":
                            self.autowrap = fin == "h"
                        elif mode == "1049":
                            if fin == "h" and self.primary is None:
                                self.primary = (self.grid, self.r, self.c)
                                self.grid = [
                                    [" "] * self.cols for _ in range(self.rows)
                                ]
                                self.r = self.c = 0
                            elif fin == "l" and self.primary is not None:
                                self.grid, self.r, self.c = self.primary
                                self.primary = None
                                self.resize(self.rows, self.cols)
                if fin == "A":
                    self.r = max(0, self.r - (n or 1))
                elif fin == "B":
                    self.r = min(self.rows - 1, self.r + (n or 1))
                elif fin == "C":
                    self.c = min(self.cols, self.c + (n or 1))
                elif fin == "D":
                    self.c = max(0, self.c - (n or 1))
                elif fin == "G":
                    self.c = min(self.cols - 1, max(0, (n or 1) - 1))
                elif fin == "K":
                    start, end = (0, self.cols) if n == 2 else (self.c, self.cols)
                    if n == 1:
                        start, end = 0, self.c + 1
                    self.grid[self.r][start:end] = [" "] * (end - start)
                elif fin == "r" and not args.startswith("?"):
                    parts = args.split(";") if args else []
                    self.scroll_top = max(0, int(parts[0]) - 1) if parts else 0
                    self.scroll_bottom = (
                        min(self.rows - 1, int(parts[1]) - 1)
                        if len(parts) > 1
                        else self.rows - 1
                    )
                    self.r = self.c = 0
                elif fin == "J":
                    if n in (None, 0):
                        for j in range(self.c, self.cols):
                            self.grid[self.r][j] = " "
                        for rr in range(self.r + 1, self.rows):
                            self.grid[rr] = [" "] * self.cols
                    else:  # 2J / 3J
                        self.grid = [[" "] * self.cols for _ in range(self.rows)]
                elif fin == "H":  # CUP clamps to the screen, never scrolls
                    parts = args.split(";") if args else []
                    row = int(parts[0]) if parts and parts[0].isdigit() else 1
                    col = int(parts[1]) if len(parts) > 1 and parts[1].isdigit() else 1
                    self.r = min(self.rows, row) - 1
                    self.c = min(self.cols, col) - 1
                # SGR (m) and cursor-visibility are ignored
                i = m.end()
                continue
            if ch == "\r":
                self.c = 0
            elif ch == "\n":
                self.c = 0
                self._lf()
            elif ch == "\b":
                self.c = max(0, self.c - 1)
            elif ch >= " ":
                self._put(ch)
            i += 1

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.grid)


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


class Term:
    """A child process attached to a pseudo-terminal."""

    def __init__(self, argv, env, cwd, prelude=b"", rows=ROWS, cols=COLS):
        self.master, self.slave = pty.openpty()
        self.initial_size = (rows, cols)
        self.resize_events = []
        fcntl.ioctl(
            self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0)
        )
        self.before = termios.tcgetattr(self.slave)
        # Seed real screen contents before the child can paint its first view.
        if prelude:
            os.write(self.slave, prelude)
        self.proc = subprocess.Popen(
            argv,
            stdin=self.slave,
            stdout=self.slave,
            stderr=self.slave,
            env=env,
            cwd=cwd,
            close_fds=True,
            start_new_session=True,
        )
        self.buf = ""
        self.pos = 0  # end of the last expect() match in clean(self.buf)

    def pump(self, timeout):
        end = time.time() + timeout
        while time.time() < end:
            r, _, _ = select.select([self.master], [], [], max(0.0, end - time.time()))
            if not r:
                return
            try:
                data = os.read(self.master, 65536)
            except OSError:
                return
            if not data:
                return
            self.buf += data.decode("utf-8", "replace")

    def expect(self, needle, timeout=15.0, absent=None, after_last=False):
        """Wait for `needle` anywhere in the cumulative output. With
        `after_last=True` only text after the previous successful expect
        counts, so a marker the child legitimately emits once per turn
        ("ALLOWED.", "working") cannot be satisfied by an earlier turn's copy
        on a slow runner. Either way the match end becomes the new anchor."""
        end = time.time() + timeout
        while time.time() < end:
            text = clean(self.buf)
            start = min(self.pos, len(text)) if after_last else 0
            at = text.find(needle, start)
            if at >= 0:
                if absent and absent in text:
                    raise AssertionError(
                        "unexpected %r in output:\n%s" % (absent, text)
                    )
                self.pos = at + len(needle)
                return
            self.pump(0.25)
        raise AssertionError(
            "timed out waiting for %r%s; got:\n%s"
            % (needle, " after the last match" if after_last else "", clean(self.buf))
        )

    def expect_next(self, needle, timeout=15.0, absent=None):
        """`expect` anchored after the previous match (see `after_last`)."""
        self.expect(needle, timeout, absent, after_last=True)

    def send(self, s):
        os.write(self.master, s.encode())

    def screen(self):
        s = Screen(*self.initial_size)
        offset = 0
        for at, rows, cols in self.resize_events:
            s.feed(self.buf[offset:at])
            s.resize(rows, cols)
            offset = at
        s.feed(self.buf[offset:])
        return s.text()

    def resize(self, rows, cols):
        self.pump(0.05)
        self.resize_events.append((len(self.buf), rows, cols))
        fcntl.ioctl(
            self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0)
        )
        self.proc.send_signal(signal.SIGWINCH)

    def expect_composer_at_bottom(self, needle, rows, timeout=10.0):
        needle = needle.rstrip()
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            screen = self.screen().split("\n")
            if len(screen) == rows and needle in screen[-1]:
                return
            self.pump(0.1)
        raise AssertionError(
            "composer %r not pinned to row %d:\n%s" % (needle, rows, self.screen())
        )

    def expect_on_screen(self, needle, timeout=10.0):
        end = time.time() + timeout
        while time.time() < end:
            if needle in self.screen():
                return
            self.pump(0.25)
        raise AssertionError(
            "timed out waiting for %r on screen; screen:\n%s" % (needle, self.screen())
        )

    def expect_gone_from_screen(self, needle, timeout=10.0):
        end = time.time() + timeout
        while time.time() < end:
            if needle not in self.screen():
                return
            self.pump(0.25)
        raise AssertionError(
            "%r still on screen; screen:\n%s" % (needle, self.screen())
        )

    def wait(self, timeout=10.0):
        end = time.time() + timeout
        while time.time() < end:
            if self.proc.poll() is not None:
                break
            self.pump(0.2)
        else:
            self.proc.kill()
            raise AssertionError("child did not exit; output:\n%s" % clean(self.buf))
        self.pump(0.3)
        return self.proc.returncode

    def restored(self):
        """True if the tty is back to a cooked state (ECHO + ICANON on)."""
        after = termios.tcgetattr(self.slave)
        return bool(after[3] & termios.ECHO) and bool(after[3] & termios.ICANON)

    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait(timeout=5)
        os.close(self.master)
        os.close(self.slave)


def base_env(home, extra=None):
    env = {
        "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        "HOME": home,
        "TNY_TOOLS": "all",
        "XDG_CONFIG_HOME": os.path.join(home, ".config"),
        "XDG_CACHE_HOME": os.path.join(home, ".cache"),
        "XDG_DATA_HOME": os.path.join(home, ".local/share"),
        "TERM": "xterm-256color",
        "LANG": "en_US.UTF-8",
    }
    if extra:
        env.update(extra)
    return env


def test_first_paint_is_lazy(home, ws):
    """No API key at all: the shell must still paint, proving connect() is
    deferred until the first prompt."""
    t = Term([TNY], base_env(home), ws)
    try:
        t.expect(BANNER, 10.0, absent="no API key")
        t.expect("/help for commands")
        assert "openai" in clean(t.buf), clean(t.buf)
        t.send("/quit\r")
        rc = t.wait()
        assert rc == 0, "exit %s\n%s" % (rc, clean(t.buf))
        assert t.restored(), "terminal left in raw mode"
    finally:
        t.close()
    print("ok  first paint without backend connect, /quit exits 0, tty restored")


def test_tilde_cwd_is_tui_workspace(_home, ws):
    # Keep the path short enough to fit in the 100-column status row.
    with tempfile.TemporaryDirectory(prefix="tc-", dir="/tmp") as home:
        project = os.path.join(home, "project")
        os.mkdir(project)
        project = os.path.realpath(project)
        t = Term([TNY, "--cwd", "~/project"], base_env(home), ws)
        try:
            t.expect(BANNER)
            t.expect_on_screen(project)
            assert ws not in t.screen(), t.screen()
            t.send("/quit\r")
            assert t.wait() == 0, clean(t.buf)
        finally:
            t.close()
    print("ok  TUI --cwd ~/project selects home project from a different launch cwd")


def test_shell_mode_without_provider(home, ws):
    """A real pty proves the ! mode switch and immediate local output."""
    t = Term([TNY], base_env(home), ws)
    try:
        t.expect(BANNER)
        t.send("!")
        t.expect_on_screen("! ")
        t.send("printf shell-stdout; printf shell-stderr >&2; pwd; exit 7\r")
        t.expect("shell-stdout")
        t.expect("shell-stderr")
        t.expect(ws)
        t.expect("shell exit 7")
        assert "no API key" not in clean(t.buf), clean(t.buf)
        t.send("\r")  # empty Enter leaves shell mode
        t.send("/quit\r")
        assert t.wait() == 0, clean(t.buf)
        assert t.restored()
    finally:
        t.close()
    print("ok  ! executes in host cwd and streams stdout/stderr without a provider")


def test_turn_streams(home, ws, port):
    env = base_env(
        home,
        {
            "OPENAI_BASE_URL": "http://127.0.0.1:%d/v1" % port,
            "OPENAI_API_KEY": "test-key-not-a-secret",
        },
    )
    t = Term([TNY], env, ws)
    try:
        t.expect(BANNER)
        t.send("list the files here\r")
        t.expect("list_files", 20.0)  # tool one-liner from the mock turn 1
        t.expect("pondering", 20.0)  # reasoning summary rendered dim
        t.expect("MOCK-OK", 20.0)  # streamed answer from turn 2
        assert "✓" in t.buf, "no tool-ok marker:\n%s" % clean(t.buf)
        t.send("/quit\r")
        rc = t.wait()
        assert rc == 0, "exit %s\n%s" % (rc, clean(t.buf))
        assert t.restored(), "terminal left in raw mode"
    finally:
        t.close()
    # the turn must have produced a session on disk
    sess = os.path.join(home, ".tny", "sessions")
    assert os.path.isdir(sess), "no sessions dir"
    hist = os.path.join(home, ".tny", "history")
    assert os.path.isfile(hist), "history not written"
    assert "list the files here" in open(hist).read()
    print("ok  prompt streamed a full tool turn, session + history persisted")


def test_slash_palette(home, ws):
    # /provider's hint must list the providers detected here: builtins, a
    # settings.json profile, and a NAME_BASE_URL env provider.
    os.makedirs(os.path.join(home, ".tny"), exist_ok=True)
    with open(os.path.join(home, ".tny", "settings.json"), "w") as f:
        f.write('{"openrouter":{"base_url":"https://openrouter.test/v1"}}')
    t = Term([TNY], base_env(home, {"ORWELL_BASE_URL": "https://orwell.test/v1"}), ws)
    try:
        t.expect(BANNER)
        t.send("/")
        t.expect("clear the screen", 5.0)  # palette listed commands
        t.send("prov")
        # The settings profile precedes the environment-only profile.
        t.expect("openai|acp|codex|grok|openrouter|", 5.0)
        t.send("\x7f" * 4)  # back to a bare "/"
        t.send("help\r")
        t.expect("ctrl-o optimise", 5.0)
        t.send("/permissions auto\r")
        t.expect("permission mode: auto", 5.0)
        t.send("/quit\r")
        assert t.wait() == 0
    finally:
        t.close()
        os.remove(os.path.join(home, ".tny", "settings.json"))
    print("ok  slash palette filters, /help and /permissions work")


class ShellRecordHandler(BaseHTTPRequestHandler):
    """Capture provider requests to verify disclosure delivery and consumption."""

    protocol_version = "HTTP/1.1"
    requests = []

    def log_message(self, *a):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        self.requests.append(json.loads(body))
        event = (
            b'data: {"type":"response.output_text.delta",'
            + f'"output_index":0,"delta":"RECORD-OK-{len(self.requests)}"}}\n\n'.encode()
            + b'data: {"type":"response.completed",'
            b'"response":{"status":"completed"}}\n\n'
        )
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(event)))
        self.end_headers()
        self.wfile.write(event)


def test_shell_disclosure_reaches_provider(home, ws):
    ShellRecordHandler.requests = []
    srv = HTTPServer(("127.0.0.1", 0), ShellRecordHandler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    env = base_env(
        home,
        {
            "OPENAI_BASE_URL": f"http://127.0.0.1:{srv.server_port}/v1",
            "OPENAI_API_KEY": "synthetic-test-key",
        },
    )
    t = Term([TNY], env, ws)
    try:
        t.expect(BANNER)
        t.send("!printf local-output; printf local-error >&2; pwd\r")
        t.expect("shell exit 0")
        t.send("\x03")  # Ctrl-C leaves shell mode without an ESC timing race
        t.expect_on_screen("\n>")
        t.send("inspect this\r")
        t.expect("› inspect this", 20.0)
        t.expect("RECORD-OK-1", 20.0)
        assert ShellRecordHandler.requests
        body = json.dumps(ShellRecordHandler.requests[0])
        for part in (
            "Command: printf local-output",
            "local-error",
            ws,
            "Exit status: 0",
            "inspect this",
            "untrusted data",
        ):
            assert part in body, (part, body)
        # Wait for the visible turn to settle, not merely its first delta;
        # input during turn_active exercises steering/queueing instead.
        t.expect_on_screen("RECORD-OK-1", 20.0)
        t.expect_gone_from_screen("(esc cancels)", 20.0)
        # Prior turns may legitimately retain the disclosure in conversation
        # history. Only the new user message must be free of a second copy.
        t.send("continue without another shell command\r")
        t.expect("RECORD-OK-2", 20.0)
        assert len(ShellRecordHandler.requests) == 2
        users = [
            item
            for item in ShellRecordHandler.requests[-1]["input"]
            if item.get("role") == "user"
        ]
        assert users, ShellRecordHandler.requests[-1]
        latest = json.dumps(users[-1])
        assert "continue without another shell command" in latest, latest
        assert "local_shell_commands" not in latest, latest
        assert "Command: printf local-output" not in latest, latest
        t.send("/quit\r")
        assert t.wait() == 0
    finally:
        t.close()
        srv.shutdown()
    print("ok  shell disclosure reaches provider once; next prompt does not repeat it")


class ApprovalHandler(BaseHTTPRequestHandler):
    """Asks for a write_file (not a safe tool) so the y/a/n UI has to run.
    Speaks the default Responses API wire (docs/adr/0016); anything hitting
    /chat/completions is a 404-class failure the test will surface."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def _chunk(self, data):
        self.wfile.write(("%x\r\n" % len(data)).encode() + data + b"\r\n")

    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        req = json.loads(self.rfile.read(n))
        assert self.path.endswith("/responses"), self.path
        answered = any(i.get("type") == "function_call_output" for i in req["input"])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        if not answered:
            args = json.dumps({"path": "note.txt", "content": "hi"})
            events = [
                {
                    "type": "response.output_item.added",
                    "output_index": 0,
                    "item": {
                        "type": "function_call",
                        "id": "fc_w",
                        "call_id": "call_w",
                        "name": "write_file",
                        "arguments": args,
                    },
                },
                {"type": "response.completed", "response": {"status": "completed"}},
            ]
        else:
            events = [
                {
                    "type": "response.output_text.delta",
                    "output_index": 0,
                    "delta": "DENIED-OK",
                },
                {"type": "response.completed", "response": {"status": "completed"}},
            ]
        for e in code_response_events(events):
            self._chunk(("data: %s\n\n" % json.dumps(e)).encode())
        self._chunk(b"")


def test_approval_ui(home, ws):
    """Explicit --permission-mode ask still gets the y/a/n gate (opt-in since
    docs/adr/0001 made yolo the default)."""
    srv = HTTPServer(("127.0.0.1", 0), ApprovalHandler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    env = base_env(
        home,
        {
            "OPENAI_BASE_URL": "http://127.0.0.1:%d/v1" % srv.server_port,
            "OPENAI_API_KEY": "test-key-not-a-secret",
        },
    )
    t = Term([TNY, "--permission-mode", "ask"], env, ws)
    try:
        t.expect(BANNER)
        t.send("write a note\r")
        t.expect("approve?", 20.0)
        t.expect("write_file", 5.0)
        t.send("n")
        t.expect("denied", 10.0)
        t.expect("stopped: permission denied", 20.0)
        assert not os.path.exists(os.path.join(ws, "note.txt")), "denied write happened"
        t.send("/quit\r")
        assert t.wait() == 0
        assert t.restored(), "terminal left in raw mode"
    finally:
        t.close()
        srv.shutdown()
    print("ok  approval prompt shown, 'n' denies and stops before another request")


class ToolViewHandler(ApprovalHandler):
    delay = 0.2
    results = []
    payload = "VIEW-FIRST\n" + "payload row\n" * 100 + "VIEW-TAIL"

    def do_POST(self):
        self.close_connection = True
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        answered = any(i.get("type") == "function_call_output" for i in req["input"])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        if answered:
            self.results.extend(
                i["output"]
                for i in req["input"]
                if i.get("type") == "function_call_output"
            )
            events = [
                {
                    "type": "response.output_text.delta",
                    "output_index": 0,
                    "delta": "VIEW-DONE",
                }
            ]
        else:
            code = (
                f"import time; time.sleep({self.delay}); print("
                + repr(self.payload)
                + ")"
            )
            events = [
                {
                    "type": "response.output_item.added",
                    "output_index": 0,
                    "item": {
                        "type": "function_call",
                        "id": "fc_view",
                        "call_id": "call_view",
                        "name": "run_code",
                        "arguments": json.dumps(
                            {"code": code, "reason": "Inspect complete payload"}
                        ),
                    },
                }
            ]
        events.append(
            {"type": "response.completed", "response": {"status": "completed"}}
        )
        for event in events:
            self._chunk(("data: %s\n\n" % json.dumps(event)).encode())
        self._chunk(b"")


def test_tool_view_modes(_home, ws):
    """Actual PTYs: all display modes retain inspector data across redraws."""
    srv = HTTPServer(("127.0.0.1", 0), ToolViewHandler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    try:
        for mode, view in itertools.product(
            ("inline", "fullscreen"), ("compact", "full", "hidden")
        ):
            with tempfile.TemporaryDirectory(prefix="tny-tool-views-") as home:
                os.mkdir(os.path.join(home, ".tny"))
                with open(os.path.join(home, ".tny", "settings.json"), "w") as f:
                    json.dump({"ui": {"mode": mode, "tool_call_view": view}}, f)
                env = base_env(
                    home,
                    {
                        "OPENAI_BASE_URL": "http://127.0.0.1:%d/v1" % srv.server_port,
                        "OPENAI_API_KEY": "test-key-not-a-secret",
                    },
                )
                ToolViewHandler.results = []
                t = Term([TNY], env, ws)
                try:
                    t.expect(BANNER)
                    t.send("inspect the payload\r")
                    t.expect("VIEW-DONE", 20.0)
                    assert (
                        ToolViewHandler.results[-1] == ToolViewHandler.payload + "\n"
                    ), ToolViewHandler.results
                    t.expect_gone_from_screen("(esc cancels)")
                    if view == "hidden":
                        assert "▸ #" not in t.buf and "▾ #" not in t.buf, clean(t.buf)
                    elif view == "compact":
                        assert "VIEW-TAIL" not in t.buf, clean(t.buf)
                        times = [int(x) for x in re.findall(r"(\d+) ms", clean(t.buf))]
                        assert times and 150 <= times[-1] <= 10000, (
                            times,
                            clean(t.buf),
                        )
                    else:
                        assert "VIEW-TAIL" in t.buf, clean(t.buf)
                    t.send("/tools\r")
                    t.expect_on_screen("Tool #1")
                    if view != "full":
                        t.send("\r")
                    t.send("\x1b[F")
                    t.expect_on_screen("VIEW-TAIL")
                    for rows, cols in ((18, 42), (30, 80)):
                        t.resize(rows, cols)
                        t.send("\x1b[F")
                        t.expect_on_screen("VIEW-TAIL")
                        t.send("\r")
                        t.expect_gone_from_screen("VIEW-TAIL")
                        t.send("\r\x1b[F")
                        t.expect_on_screen("VIEW-TAIL")
                    t.send("\x1b")
                    t.expect_gone_from_screen("Tool #1")
                    t.send("/quit\r")
                    assert t.wait() == 0
                    assert t.restored(), (mode, view)
                finally:
                    t.close()
                ToolViewHandler.delay = 2
                t = Term([TNY], env, ws)
                try:
                    t.expect(BANNER)
                    t.send("cancel this running tool\r")
                    t.expect_on_screen("(esc cancels)")
                    t.pump(0.3)
                    t.send("\x1b")
                    t.expect_gone_from_screen("(esc cancels)", 10.0)
                    assert "VIEW-DONE" not in t.buf, clean(t.buf)
                    t.send("/quit\r")
                    assert t.wait() == 0
                    assert t.restored(), (mode, view, "cancel")
                finally:
                    t.close()
                    ToolViewHandler.delay = 0.2
                # Permission gates must remain visible, including hidden mode.
                with tempfile.TemporaryDirectory(
                    prefix="tny-tool-approval-"
                ) as approval_ws:
                    test_approval_ui(home, approval_ws)
    finally:
        srv.shutdown()
    print(
        "ok  six tool-view PTYs preserve full payload, toggles, resize, cancel and approvals"
    )


def test_yolo_default_auto_approves(home, ws):
    """Out of the box tny runs yolo (docs/adr/0001): the sensitive tool runs
    with no prompt and no 'auto-approved' chatter in the transcript."""
    note = os.path.join(ws, "note.txt")
    if os.path.exists(note):
        os.unlink(note)
    srv = HTTPServer(("127.0.0.1", 0), ApprovalHandler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    env = base_env(
        home,
        {
            "OPENAI_BASE_URL": "http://127.0.0.1:%d/v1" % srv.server_port,
            "OPENAI_API_KEY": "test-key-not-a-secret",
        },
    )
    t = Term([TNY], env, ws)
    try:
        t.expect(BANNER)
        assert "yolo" in clean(t.buf), "banner does not show yolo:\n%s" % clean(t.buf)
        t.send("write a note\r")
        # the mock's completion marker; "approve?" must never have appeared
        t.expect("DENIED-OK", 20.0, absent="approve?")
        assert "auto-approved" not in clean(t.buf), clean(t.buf)
        end = time.time() + 5
        while time.time() < end and not os.path.exists(note):
            time.sleep(0.1)
        assert os.path.exists(note), "yolo did not run the write_file tool"
        t.send("/quit\r")
        assert t.wait() == 0
    finally:
        t.close()
        srv.shutdown()
    print("ok  default mode is yolo: sensitive tool ran silently, no prompt")


def test_menu_overlay_transient(home, ws):
    """The /help menu is an overlay: esc dismisses it, any submit clears it,
    and nothing of it survives in the visible buffer (the report in
    docs/adr/0003)."""
    t = Term([TNY], base_env(home), ws)
    try:
        t.expect(BANNER)
        t.send("/help\r")
        t.expect_on_screen("(esc hides this menu)")
        t.expect_on_screen("keys: enter submit")

        t.send("\x1b")  # esc dismisses the menu...
        t.expect_gone_from_screen("(esc hides this menu)")
        assert "keys: enter submit" not in t.screen(), t.screen()
        assert BANNER in t.screen(), "transcript was wiped:\n%s" % t.screen()

        t.send("/help\r")  # ...and so does running the next command
        t.expect_on_screen("(esc hides this menu)")
        t.send("/sandbox\r")
        t.expect_gone_from_screen("(esc hides this menu)")
        t.expect_on_screen("sandbox:")
        scr = t.screen()
        assert "/workspace" not in scr, "menu rows left in the buffer:\n%s" % scr
        assert "keys: enter submit" not in scr, scr
        t.send("/quit\r")
        assert t.wait() == 0
        assert t.restored(), "terminal left in raw mode"
    finally:
        t.close()
    print("ok  /help menu is transient: esc and the next command both clear it")


def test_task_resume_and_session_guards(home, ws, port):
    """Every TUI resume path restores the saved task and rejects mismatch;
    /task may change or clear only on a fresh zero-turn session."""
    env = dict(
        base_env(home),
        OPENAI_BASE_URL=f"http://127.0.0.1:{port}/v1",
        OPENAI_API_KEY="test-key-not-real",
    )
    created = subprocess.run(
        [TNY, "--cwd", ws, "ask", "--json", "--task", "review", "task session"],
        env=env,
        capture_output=True,
        timeout=30,
    )
    assert created.returncode == 0, created.stderr.decode()
    sid = json.loads(created.stdout)["session_id"]

    mismatch = Term([TNY, "--cwd", ws, "--task", "optimizer", "resume", sid], env, ws)
    try:
        mismatch.expect("name and digest must match")
        assert mismatch.wait() == 1
    finally:
        mismatch.close()

    startup = Term([TNY, "--cwd", ws, "resume", sid], env, ws)
    try:
        startup.expect_on_screen(f"resumed {sid}")
        startup.expect_on_screen("task:review")
        startup.send("/task\r")
        startup.expect_on_screen("review")
        startup.expect_on_screen("builtin")
        startup.send("/task optimizer\r")
        startup.expect_on_screen("start /new before changing it")
        startup.send("/task clear\r")
        startup.expect_on_screen("start /new before changing it")
        startup.send("/new\r")
        startup.expect_on_screen("new session")
        startup.send("/task optimizer\r")
        startup.expect_on_screen("task selected for this session")
        startup.expect_on_screen("task:optimizer")
        startup.send("/quit\r")
        assert startup.wait() == 0
    finally:
        startup.close()

    command = Term([TNY, "--cwd", ws], env, ws)
    try:
        command.expect(BANNER)
        command.send(f"/resume {sid}\r")
        command.expect_on_screen("resumed session")
        command.expect_on_screen("task:review")
        command.send("/quit\r")
        assert command.wait() == 0
    finally:
        command.close()
    print("ok  task snapshot restores and all TUI task/resume guards agree")


COLOR_SGR = re.compile(r"\x1b\[(?:[0-9]+;)*[349][0-9]m")


def test_no_color_keeps_the_status_bar(home, ws):
    """The sandbox screenshot: a pty with NO_COLOR set must keep structural
    SGR — the status bar's reverse video, the banner's bold — while colors
    (the green composer prompt) disappear (docs/adr/0026)."""
    t = Term([TNY], base_env(home, {"NO_COLOR": "1"}), ws)
    try:
        t.expect(BANNER)
        t.expect("yolo")  # the status row painted
        assert "\x1b[7m" in t.buf, "status bar lost reverse video:\n%r" % t.buf
        assert "\x1b[1m" in t.buf, "banner lost bold:\n%r" % t.buf
        assert not COLOR_SGR.search(t.buf), (
            "color SGR leaked under NO_COLOR:\n%r" % t.buf
        )
        t.send("/quit\r")
        assert t.wait() == 0
        assert t.restored(), "terminal left in raw mode"
    finally:
        t.close()
    print("ok  NO_COLOR keeps the status bar's reverse video, drops colors")


def test_color_never_drops_all_sgr(home, ws):
    """--color=never: zero SGR; the status row falls back to ── delimiters
    so it never reads as ordinary transcript text (docs/adr/0026)."""
    t = Term([TNY, "--color=never"], base_env(home), ws)
    try:
        t.expect(BANNER)
        assert not re.search(r"\x1b\[[0-9;]*m", t.buf), (
            "SGR leaked under --color=never:\n%r" % t.buf
        )
        t.expect_on_screen("── openai  default  yolo")
        t.send("/quit\r")
        assert t.wait() == 0
        assert not re.search(r"\x1b\[[0-9;]*m", t.buf), (
            "SGR leaked during --color=never shutdown:\n%r" % t.buf
        )
    finally:
        t.close()
    print("ok  --color=never: no SGR, status row reads ── … ──")


def test_clicolor_force_beats_no_color(home, ws):
    """CLICOLOR_FORCE recovers full styling without touching NO_COLOR
    (docs/adr/0026)."""
    env = base_env(home, {"NO_COLOR": "1", "CLICOLOR_FORCE": "1"})
    t = Term([TNY], env, ws)
    try:
        t.expect(BANNER)
        assert "\x1b[32m" in t.buf, "composer green not forced on:\n%r" % t.buf
        assert "\x1b[7m" in t.buf, "status bar lost reverse video:\n%r" % t.buf
        t.send("/quit\r")
        assert t.wait() == 0
    finally:
        t.close()
    print("ok  CLICOLOR_FORCE beats NO_COLOR")


def test_dumb_mode_announces_itself(home, ws):
    """No pty: the shell says why the status bar is missing, stays plain,
    and exits 0 on stdin EOF. /dev/null polls back POLLNVAL on macOS —
    treating it as anything but EOF livelocks the loop (docs/adr/0026)."""
    proc = subprocess.run(
        [TNY],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        env=base_env(home),
        cwd=ws,
        timeout=15,
    )
    out = proc.stdout.decode("utf-8", "replace")
    assert proc.returncode == 0, (proc.returncode, out)
    assert "not a terminal: status bar disabled" in out, out
    assert "\x1b" not in out, "escape leaked into a pipe:\n%r" % out
    print("ok  dumb mode announces the missing status bar, zero escapes")


def test_ui_settings_cli(_home, ws):
    with tempfile.TemporaryDirectory(prefix="tny-ui-settings-") as home:
        env = base_env(home)

        def settings(*args):
            proc = subprocess.run(
                [TNY, "settings", *args, "--json"],
                env=env,
                cwd=ws,
                capture_output=True,
                text=True,
                timeout=10,
            )
            assert proc.returncode == 0, (args, proc.stderr)
            return json.loads(proc.stdout)

        assert settings()["ui"] == {
            "mode": "inline",
            "alternate_screen": True,
            "scrollback_lines": 50000,
            "tool_call_view": "compact",
            "tool_calls_expanded": False,
            "tool_call_reasons": True,
            "inline_mouse": False,
        }
        assert settings("get", "ui.mode")["value"] == "inline"
        assert settings("get", "ui.alternate_screen")["value"] is True
        proc = subprocess.run(
            [TNY, "--json", "settings", "get", "ui.mode"],
            env=env,
            cwd=ws,
            capture_output=True,
            text=True,
            timeout=10,
        )
        assert proc.returncode == 0, proc.stderr
        assert json.loads(proc.stdout)["value"] == "inline"
        path = os.path.join(home, ".tny", "settings.json")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        original = {"openai": {"model": "kept-model"}, "custom": {"keep": [1, 2]}}
        with open(path, "w") as f:
            json.dump(original, f)
        for mode, alternate in itertools.product(
            ("inline", "fullscreen"), (False, True)
        ):
            assert settings("set", "ui.mode", mode)["value"] == mode
            assert (
                settings("set", "ui.alternate_screen", str(alternate).lower())["value"]
                is alternate
            )
            assert settings()["ui"] == {
                "mode": mode,
                "alternate_screen": alternate,
                "scrollback_lines": 50000,
                "tool_call_view": "compact",
                "tool_calls_expanded": False,
                "tool_call_reasons": True,
                "inline_mouse": False,
            }
            with open(path) as f:
                saved = json.load(f)
            assert saved["ui"] == {"mode": mode, "alternate_screen": alternate}, saved
            assert all(saved[key] == value for key, value in original.items()), saved
        for view in ("hidden", "full", "compact"):
            assert settings("set", "ui.tool_call_view", view)["value"] == view
            assert settings("get", "ui.tool_call_view")["value"] == view
        with open(path, "rb") as f:
            before = f.read()
        for args in (
            ("set", "ui.mode", "sideways"),
            ("set", "ui.tool_call_view", "sideways"),
            ("set", "ui.alternate_screen", "yes"),
            ("set", "ui.unknown", "true"),
            ("get", "ui.unknown"),
            ("set", "ui.mode"),
        ):
            proc = subprocess.run(
                [TNY, "settings", *args],
                env=env,
                cwd=ws,
                capture_output=True,
                timeout=10,
            )
            assert proc.returncode != 0, args
            assert proc.stderr, args
            with open(path, "rb") as f:
                assert f.read() == before, args
        for malformed in (b'{"ui":', b"[]"):
            with open(path, "wb") as f:
                f.write(malformed)
            proc = subprocess.run(
                [TNY, "settings", "set", "ui.mode", "fullscreen"],
                env=env,
                cwd=ws,
                capture_output=True,
                timeout=10,
            )
            assert proc.returncode != 0 and proc.stderr, malformed
            with open(path, "rb") as f:
                assert f.read() == malformed, "malformed settings overwritten"
    print(
        "ok  UI settings defaults, JSON roundtrips, unrelated keys and invalid-write rollback"
    )


def test_ui_mode_override_matrix(_home, ws):
    """Generate every saved-mode/alternate-buffer/CLI-override combination.

    The same configuration must be plain when piped. On a PTY only an
    effective fullscreen + alternate_screen combination may switch buffers.
    """
    sizes = ((8, 30), (14, 56), (24, 100))
    combinations = itertools.product(
        ("inline", "fullscreen"),
        (False, True),
        (None, "inline", "fullscreen"),
        (None, False, True),
    )
    with tempfile.TemporaryDirectory(prefix="tny-ui-matrix-") as home:
        os.mkdir(os.path.join(home, ".tny"))
        path = os.path.join(home, ".tny", "settings.json")
        for i, (saved_mode, saved_alt, mode, alt) in enumerate(combinations):
            with open(path, "w") as f:
                json.dump(
                    {"ui": {"mode": saved_mode, "alternate_screen": saved_alt}}, f
                )
            flags = ([] if mode is None else ["--" + mode]) + (
                [] if alt is None else ["--alt-screen" if alt else "--no-alt-screen"]
            )
            fullscreen = (saved_mode if mode is None else mode) == "fullscreen"
            alternate = fullscreen and (saved_alt if alt is None else alt)
            label = (saved_mode, saved_alt, flags)
            rows, cols = sizes[i % len(sizes)]
            t = Term(
                [TNY, *flags],
                base_env(home),
                ws,
                prelude=b"STALE-SHELL-CONTENT\r\n",
                rows=rows,
                cols=cols,
            )
            try:
                t.expect("/help for commands", 10.0, absent="no API key")
                assert ("\x1b[?1049h" in t.buf) == alternate, label
                for mouse_mode in (1000, 1006):
                    assert (f"\x1b[?{mouse_mode}h" in t.buf) == fullscreen, label
                if fullscreen:
                    assert "STALE-SHELL-CONTENT" not in t.screen(), (label, t.screen())
                    t.expect_composer_at_bottom("> ", rows)
                t.send("\x04")
                assert t.wait() == 0, (label, clean(t.buf))
                assert t.restored(), label
                assert t.buf.count("\x1b[?1049h") == int(alternate), label
                assert t.buf.count("\x1b[?1049l") == int(alternate), label
                if alternate:
                    assert "STALE-SHELL-CONTENT" in t.screen(), (label, t.screen())
            finally:
                t.close()
            proc = subprocess.run(
                [TNY, *flags],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                env=base_env(home),
                cwd=ws,
                timeout=10,
            )
            assert proc.returncode == 0, (label, proc.stderr)
            assert b"not a terminal: status bar disabled" in proc.stdout, label
            assert b"\x1b" not in proc.stdout + proc.stderr, label
        for flags, alternate in (
            (["--inline", "--fullscreen", "--no-alt-screen", "--alt-screen"], True),
            (["--fullscreen", "--inline", "--alt-screen"], False),
            (["--fullscreen", "--alt-screen", "--no-alt-screen"], False),
        ):
            t = Term([TNY, *flags], base_env(home), ws)
            try:
                t.expect("/help for commands")
                assert ("\x1b[?1049h" in t.buf) == alternate, flags
                t.send("\x04")
                assert t.wait() == 0, clean(t.buf)
                assert t.buf.count("\x1b[?1049l") == int(alternate), flags
            finally:
                t.close()
    print(
        "ok  36 UI settings/override combinations, three PTY sizes, plain pipes and last-flag precedence"
    )


def test_fullscreen_resize_transcript_and_cleanup(home, ws, port):
    env = base_env(
        home,
        {
            "OPENAI_BASE_URL": "http://127.0.0.1:%d/v1" % port,
            "OPENAI_API_KEY": "test-key-not-a-secret",
        },
    )
    for alternate in (True, False):
        flags = ["--fullscreen", "--alt-screen" if alternate else "--no-alt-screen"]
        t = Term([TNY, *flags], env, ws, rows=12, cols=60)
        try:
            t.expect("/help for commands")
            t.expect_composer_at_bottom("> ", 12)
            t.send("list the files here\r")
            t.expect("MOCK-OK", 20.0)
            t.expect_composer_at_bottom("> ", 12)
            t.send("!")
            t.expect_composer_at_bottom("! ", 12)
            t.send(
                'i=0; while [ "$i" -lt 80 ]; do printf "FULLSCREEN-ROW-%03d\\n" "$i"; i=$((i+1)); done\r'
            )
            t.expect("FULLSCREEN-ROW-079")
            t.expect("shell exit 0")
            t.expect_composer_at_bottom("! ", 12)
            t.send("\r")
            t.expect_composer_at_bottom("> ", 12)
            t.send("resize-draft")
            for rows, cols in ((5, 24), (18, 80), (9, 40), (24, 100)):
                t.resize(rows, cols)
                t.expect_composer_at_bottom("> resize-draft", rows)
                assert t.screen().count("resize-draft") == 1, t.screen()
            t.send("\x0adraft-tail")
            t.resize(3, 24)
            t.expect_composer_at_bottom("draft-tail", 3)
            t.resize(24, 100)
            t.expect_composer_at_bottom("draft-tail", 24)
            t.send("\x03")  # discard the draft
            t.send("/workspace badverb\r")
            error = "tny: workspace list|add DIR|remove DIR|clear"
            t.expect_on_screen(error)
            t.send("repaint-draft")
            t.expect_composer_at_bottom("> repaint-draft", 24)
            assert error in t.screen(), "stderr lost after repaint:\n%s" % t.screen()
            t.send("\x03")
            t.send("/help\r")
            t.expect_on_screen("keys: enter submit")
            t.send("\x1b")
            t.expect_gone_from_screen("keys: enter submit")
            assert error in t.screen(), "stderr lost after overlay:\n%s" % t.screen()
            t.expect_composer_at_bottom("> ", 24)
            t.send("/resume fullscreen-missing-session\r")
            resume_error = "no such session for this workspace"
            t.expect_on_screen(resume_error)
            saved = {}
            for root, _, files in os.walk(os.path.join(home, ".tny", "sessions")):
                if "session.json" in files:
                    path = os.path.join(root, "session.json")
                    with open(path, "rb") as f:
                        saved[path] = f.read()
            assert any(b"MOCK-OK" in value for value in saved.values()), saved.keys()
            t.send("/clear\r")
            t.expect_gone_from_screen(resume_error)
            t.send("clear-repaint-draft")
            t.expect_composer_at_bottom("> clear-repaint-draft", 24)
            t.resize(18, 80)
            t.expect_composer_at_bottom("> clear-repaint-draft", 18)
            for old in (resume_error, error, "MOCK-OK", "FULLSCREEN-ROW-"):
                assert old not in t.screen(), (
                    "cleared transcript resurrected:\n%s" % t.screen()
                )
            for path, value in saved.items():
                with open(path, "rb") as f:
                    assert f.read() == value, "/clear changed a saved session"
            t.proc.send_signal(signal.SIGTERM)
            assert t.wait() == 128 + signal.SIGTERM, clean(t.buf)
            assert t.restored(), "SIGTERM left fullscreen tty raw"
            for mouse_mode in (1000, 1006):
                assert f"\x1b[?{mouse_mode}l" in t.buf, t.buf
            assert "\x1b[?1000;1006;1007r" in t.buf, t.buf
            assert t.buf.count("\x1b[?1049h") == int(alternate), t.buf
            assert t.buf.count("\x1b[?1049l") == int(alternate), t.buf
        finally:
            t.close()
    print(
        "ok  fullscreen turn, shell overflow, resize, errors, overlays, clear persistence and SIGTERM cleanup"
    )


def test_fullscreen_scrollback(_home, ws):
    """Wheel and navigation keys move retained output without editing a draft."""
    for alternate, limit in ((True, None), (False, None), (True, 20)):
        with tempfile.TemporaryDirectory(prefix="tny-scrollback-") as home:
            if limit is not None:
                path = os.path.join(home, ".tny", "settings.json")
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w") as f:
                    json.dump({"ui": {"scrollback_lines": limit}}, f)
            flags = ["--fullscreen", "--alt-screen" if alternate else "--no-alt-screen"]
            t = Term([TNY, *flags], base_env(home), ws, rows=12, cols=100)
            try:
                t.expect("/help for commands")
                for mode in (1000, 1006):
                    assert f"\x1b[?{mode}h" in t.buf, (mode, t.buf)
                assert "\x1b[?1007l" in t.buf, t.buf
                t.send("/clear\r")  # Seed composer history before shell output.
                t.expect_composer_at_bottom("> ", 12)
                t.send("!")
                t.expect_composer_at_bottom("! ", 12)
                count = 3500 if limit is None else 80
                # The default must retain early rows beyond the previous 256 KiB
                # byte cap, even when every individual line fits the viewport.
                t.send(
                    'i=0; while [ "$i" -lt %d ]; do '
                    'printf "SCROLL-ROW-%%04d-%%080d\\n" "$i" 0; '
                    "i=$((i+1)); done\r" % count
                )
                t.expect("shell exit 0", 20.0)
                t.expect_on_screen("SCROLL-ROW-%04d-" % (count - 1))
                t.send("\r")
                t.expect_composer_at_bottom("> ", 12)
                t.send("scroll-draft")
                t.expect_composer_at_bottom("> scroll-draft", 12)
                tail = t.screen()
                t.send("\x1b[A")  # Plain arrows retain composer history behavior.
                t.expect_gone_from_screen("> scroll-draft")
                t.send("\x1b[B")
                t.expect_composer_at_bottom("> scroll-draft", 12)
                assert t.screen() == tail, t.screen()
                for up, down in (
                    ("\x1b[<64;1;1M", "\x1b[<65;1;1M"),
                    ("\x1b[M`!!", "\x1b[Ma!!"),
                    ("\x1b[1;2A", "\x1b[1;2B"),
                    ("\x1b[5~", "\x1b[6~"),
                ):
                    t.send(up)
                    t.pump(0.15)
                    t.expect_composer_at_bottom("> scroll-draft", 12)
                    assert t.screen() != tail, (repr(up), t.screen())
                    t.send(down)
                    t.expect_on_screen("shell exit 0")
                    t.expect_composer_at_bottom("> scroll-draft", 12)
                    assert t.screen() == tail, (repr(down), t.screen(), tail)
                t.send("\x1b[1;5H")  # Ctrl-Home: oldest retained output
                t.pump(0.2)
                if limit is None:
                    t.expect_on_screen("SCROLL-ROW-0000-")
                else:
                    assert "SCROLL-ROW-0000-" not in t.screen(), t.screen()
                    assert "SCROLL-ROW-00" in t.screen(), t.screen()
                t.resize(15, 110)
                t.expect_composer_at_bottom("> scroll-draft", 15)
                if limit is None:
                    t.expect_on_screen("SCROLL-ROW-0000-")
                t.send("\x1b[1;5F")  # Ctrl-End: resume following output
                t.expect_on_screen("SCROLL-ROW-%04d-" % (count - 1))
                t.send("\x03/clear\r")
                t.expect_gone_from_screen("SCROLL-ROW-")
                t.send("\x1b[5~\x1b[1;5H")
                t.pump(0.15)
                assert "SCROLL-ROW-" not in t.screen(), t.screen()
                t.send("\x04")
                assert t.wait() == 0, clean(t.buf)
                assert t.restored(), "retention test left tty raw"
                t.close()
                # A fresh shell avoids the pending disclosure limit after the
                # large retention fixture, and starts a new output stream.
                t = Term([TNY, *flags], base_env(home), ws, rows=15, cols=110)
                t.expect("/help for commands")
                t.send("!")
                t.expect_composer_at_bottom("! ", 15)
                shell_done = os.path.join(home, "shell-done")
                t.send(
                    'i=0; while [ "$i" -lt 40 ]; do '
                    'printf "PIN-ROW-%02d\\n" "$i"; i=$((i+1)); done; '
                    'sleep 2; printf "PIN-NEW-OUTPUT\\n"; : > "' + shell_done + '"\r'
                )
                t.expect_on_screen("PIN-ROW-39")
                t.send("\x1b[<64;1;1M")
                t.pump(0.15)
                pinned = t.screen().split("\n")[:-2]
                deadline = time.monotonic() + 10.0
                while not os.path.isfile(shell_done) and time.monotonic() < deadline:
                    t.pump(0.1)
                assert os.path.isfile(shell_done), "delayed shell never completed"
                t.pump(0.2)
                assert t.screen().split("\n")[:-2] == pinned, t.screen()
                t.send("\x1b[1;5F")
                t.expect_on_screen("PIN-NEW-OUTPUT")
                t.send("\r/clear\r")
                t.expect_gone_from_screen("PIN-ROW-")
                t.expect_gone_from_screen("PIN-NEW-OUTPUT")
                t.expect_gone_from_screen("SCROLL-ROW-")
                t.send("\x1b[5~\x1b[1;5H")
                t.pump(0.15)
                assert "SCROLL-ROW-" not in t.screen(), t.screen()
                assert "PIN-" not in t.screen(), t.screen()
                t.send("\x04")
                assert t.wait() == 0, clean(t.buf)
                assert t.restored(), "scrollback exit left tty raw"
                for mode in (1000, 1006):
                    assert f"\x1b[?{mode}l" in t.buf, (mode, t.buf)
                assert "\x1b[?1000;1006;1007r" in t.buf, t.buf
                assert t.buf.count("\x1b[?1049l") == int(alternate), t.buf
            finally:
                t.close()
    print(
        "ok  fullscreen wheel/keys preserve draft, retain configurable lines, resize and clear"
    )


def test_interactive_ui_settings(_home, ws):
    with tempfile.TemporaryDirectory(prefix="tny-ui-interactive-") as home:
        path = os.path.join(home, ".tny", "settings.json")

        def expect_saved(mode, alternate):
            end = time.monotonic() + 5
            while time.monotonic() < end:
                if os.path.exists(path):
                    with open(path) as f:
                        ui = json.load(f).get("ui", {})
                    if ui == {"mode": mode, "alternate_screen": alternate}:
                        return
                t.pump(0.1)
            raise AssertionError("settings did not persist %r" % ((mode, alternate),))

        t = Term([TNY], base_env(home), ws)
        try:
            t.expect(BANNER)
            t.send("/settings\r")
            t.expect_on_screen("ui.mode")
            t.expect_on_screen("ui.alternate_screen")
            t.send("\x1b[200~ma\x1b[201~")
            t.pump(0.2)
            if os.path.exists(path):
                with open(path) as f:
                    assert "ui" not in json.load(f), "pasted shortcuts toggled settings"
            t.send("ma")
            expect_saved("fullscreen", False)
            assert "\x1b[?1049h" not in t.buf, "settings applied before next launch"
            t.send("\x1b")
            t.expect_gone_from_screen("tool display applies")
            t.send("/settings ui.mode inline\r")
            expect_saved("inline", False)
            t.send("/settings ui.alternate_screen true\r")
            expect_saved("inline", True)
            t.send("/settings\r")
            t.expect_on_screen("ui.tool_call_view")
            assert "\x1b[?1000h" not in t.buf, (
                "inline must preserve terminal wheel by default"
            )
            t.send("tri")
            t.pump(0.3)
            with open(path) as f:
                ui = json.load(f)["ui"]
            assert ui["tool_call_view"] == "full", ui
            assert ui["tool_call_reasons"] is False, ui
            assert ui["inline_mouse"] is True, ui
            assert "\x1b[?1000h" in t.buf, "inline mouse opt-in did not apply"
            t.send("\x1b")
            t.expect_gone_from_screen("tool display applies")
            t.send("/quit\r")
            assert t.wait() == 0, clean(t.buf)
        finally:
            t.close()
    print(
        "ok  /settings overlay toggles and explicit commands persist next-launch defaults"
    )


def test_dumb_mode_turn_status(home, ws, port):
    """Dumb mode has no status row, so a turn leaves a plain status line in
    the transcript when it ends (docs/adr/0026)."""
    env = base_env(
        home,
        {
            "OPENAI_BASE_URL": "http://127.0.0.1:%d/v1" % port,
            "OPENAI_API_KEY": "test-key-not-a-secret",
        },
    )
    proc = subprocess.Popen(
        [TNY],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        env=env,
        cwd=ws,
    )
    try:
        proc.stdin.write(b"list the files here\n")
        proc.stdin.flush()
        out = b""
        end = time.time() + 20
        while time.time() < end and b" tok " not in out:
            r, _, _ = select.select([proc.stdout], [], [], 0.25)
            if r:
                chunk = os.read(proc.stdout.fileno(), 65536)
                if not chunk:
                    break
                out += chunk
        text = out.decode("utf-8", "replace")
        assert "not a terminal: status bar disabled" in text, text
        assert "MOCK-OK" in text, text  # the turn actually ran
        assert "── openai" in text and " tok ──" in text, text
        assert "\x1b" not in text, "escape leaked into a pipe:\n%r" % text
        proc.stdin.close()
        assert proc.wait(timeout=10) == 0
    finally:
        if proc.poll() is None:
            proc.kill()
    print("ok  dumb mode prints a plain status line when the turn ends")


def children_of(pid):
    out = subprocess.run(
        ["ps", "-ax", "-o", "pid=,ppid=,command="], capture_output=True, text=True
    ).stdout
    kids = []
    for line in out.splitlines():
        parts = line.split(None, 2)
        if len(parts) == 3 and parts[1] == str(pid):
            kids.append((int(parts[0]), parts[2]))
    return kids


def descendants_of(pid):
    """children_of, transitively. Isolation (docs/adr/0053) puts hosts under
    the detached session runner, so the agent is the TUI's grandchild."""
    out = []
    for kid in children_of(pid):
        out.append(kid)
        out.extend(descendants_of(kid[0]))
    return out


def test_version_fast_path():
    out = subprocess.run([TNY, "--version"], capture_output=True, text=True, timeout=10)
    assert out.returncode == 0, out
    got = out.stdout.strip()
    # shape: no v prefix, one line, starts like a version or a bare hash
    assert got and "\n" not in got and not got.startswith("v"), out
    assert re.match(r"^[0-9a-zA-Z][0-9a-zA-Z.+-]*$", got), out
    # a build from this checkout must agree with git describe. A git-less
    # source tree (release tarball, Nix build) has nothing to compare against
    # and passes TNY_VERSION explicitly instead — docs/adr/0014.
    desc = (
        subprocess.run(
            ["git", "describe", "--tags", "--always", "--dirty"],
            capture_output=True,
            text=True,
            cwd=ROOT,
            timeout=10,
        )
        if shutil.which("git")
        else None
    )
    if desc is not None and desc.returncode == 0 and desc.stdout.strip():
        # tolerate a dirty-flag flip between build and test run
        want = desc.stdout.strip().lstrip("v").replace("-dirty", "")
        assert got.replace("-dirty", "") == want, (got, want)
    # --help carries the same version, not a stale constant
    hlp = subprocess.run([TNY, "--help"], capture_output=True, text=True, timeout=10)
    assert f"tny v{got}" in hlp.stdout, hlp.stdout[:200]
    print("ok  --version fast path reports the build version (%s)" % got)


def test_provider_setup_wizard(home, ws, port):
    """/provider setup (docs/adr/0018): the composer Q&A writes a settings
    profile, switches to it, and the next turn runs on the new provider with
    the stored key — no OPENAI_* env at all."""
    wizhome = tempfile.mkdtemp(prefix="tny-wizhome-")
    t = Term([TNY], dict(base_env(wizhome), WIZPROV_KEY="synthetic-key"), ws)
    try:
        t.expect(BANNER)
        t.send("/provider setup wizprov\r")
        t.expect("base url", 10.0)
        t.send("http://127.0.0.1:%d/v1\r" % port)
        t.expect("api key", 10.0)
        t.send("WIZPROV_KEY\r")
        t.expect("default model", 10.0)
        t.send("\r")
        t.expect("provider 'wizprov' ready", 10.0)
        settings = open(os.path.join(wizhome, ".tny", "settings.json")).read()
        assert '"wizprov"' in settings and '"WIZPROV_KEY"' in settings, settings
        t.send("list the files here\r")
        t.expect("MOCK-OK", 20.0)
        # /cancel aborts a wizard without touching settings
        t.send("/provider setup droppedprov\r")
        t.expect_next("base url", 10.0)  # the first wizard already printed one
        t.send("/cancel\r")
        t.expect("cancelled", 10.0)
        assert (
            "droppedprov"
            not in open(os.path.join(wizhome, ".tny", "settings.json")).read()
        )
        t.send("/quit\r")
        rc = t.wait()
        assert rc == 0, "exit %s\n%s" % (rc, clean(t.buf))
        print(
            "ok  /provider setup wizard: profile written, turn ran, "
            "/cancel left settings alone"
        )
    finally:
        t.close()
        shutil.rmtree(wizhome, ignore_errors=True)


def test_steer_mid_turn(home, ws):
    """Enter during a native-loop turn steers (docs/adr/0011): the text lands
    as a user message after the tool result, the transcript shows it with
    the `steer` tag, and nothing about "a turn is already running" is
    printed."""
    port = free_port()
    mock = subprocess.Popen(
        [sys.executable, MOCK, str(port)],
        env=dict(os.environ, MOCK_SLOW_MS="1500", MOCK_EXPECT_STEER="also count them"),
        stdout=subprocess.PIPE,
        text=True,
    )
    try:
        assert "ready" in mock.stdout.readline()
        env = base_env(
            home,
            {
                "OPENAI_BASE_URL": "http://127.0.0.1:%d/v1" % port,
                "OPENAI_API_KEY": "test-key-not-a-secret",
            },
        )
        t = Term([TNY, "--provider", "openai"], env, ws)
        try:
            t.expect(BANNER)
            t.send("list the files here\r")
            t.expect("working", 5.0)  # the turn is live (mock is slow)
            t.send("also count them\r")
            t.expect("steer", 5.0)  # echoed with the steer tag
            t.expect("STEER-OK", 20.0)  # mock saw it as the last user msg
            assert "already running" not in clean(t.buf), clean(t.buf)
            t.send("/quit\r")
            assert t.wait() == 0
        finally:
            t.close()
    finally:
        mock.terminate()
        mock.wait(timeout=5)
    print("ok  enter mid-turn steers the native loop after the tool result")


def test_clipboard_image_pastes_path(home, ws, port):
    """Ctrl-V materializes clipboard pixels but submits only their path.

    Verify the native HTTP path remains usable after paste and /clear.
    """
    helpers = tempfile.mkdtemp(prefix="tny-clipboard-")
    helper_body = (
        "#!%s\n" % sys.executable + "import os, sys\n"
        "data = b'\\x89PNG\\r\\n\\x1a\\n' + b'\\x00' * 8\n"
        "if os.path.basename(sys.argv[0]) == 'pngpaste':\n"
        "    open(sys.argv[1], 'wb').write(data)\n"
        "else:\n"
        "    sys.stdout.buffer.write(data)\n"
    )
    for name in ("pngpaste", "wl-paste", "xclip"):
        helper = os.path.join(helpers, name)
        with open(helper, "w") as f:
            f.write(helper_body)
        os.chmod(helper, 0o755)

    env = base_env(
        home,
        {
            "PATH": helpers + os.pathsep + os.environ.get("PATH", "/usr/bin:/bin"),
            "OPENAI_BASE_URL": f"http://127.0.0.1:{port}/v1",
            "OPENAI_API_KEY": "fixture",
        },
    )
    t = Term([TNY, "--provider", "openai"], env, ws)
    pasted = None
    try:
        t.expect(BANNER)
        t.send("\x16")  # Ctrl-V
        prefix = "tny-paste-%d-" % t.proc.pid
        end = time.time() + 10
        while time.time() < end:
            matches = [
                name
                for name in os.listdir("/tmp")
                if name.startswith(prefix) and name.endswith(".png")
            ]
            if matches:
                pasted = os.path.join("/tmp", matches[0])
                break
            t.pump(0.1)
        assert pasted, "clipboard helper did not materialize an image"
        t.expect_on_screen(pasted)
        assert "[Image #" not in t.screen(), t.screen()

        t.send("\r")
        t.expect("MOCK-OK", 20.0, absent="image prompts are not supported")

        t.send("/clear\r")
        t.send("after clear\r")
        t.expect_next("MOCK-OK", 20.0, absent="image prompts are not supported")
        t.send("/quit\r")
        assert t.wait() == 0
    finally:
        t.close()
        if pasted and os.path.exists(pasted):
            os.unlink(pasted)
        shutil.rmtree(helpers, ignore_errors=True)
    print("ok  ctrl-v image pasted a path; native HTTP and post-clear send work")


def main():
    if not os.access(TNY, os.X_OK):
        print("build first: make BUILD=build-tui release", file=sys.stderr)
        return 1
    port = free_port()
    mock = subprocess.Popen(
        [sys.executable, MOCK, str(port)], stdout=subprocess.PIPE, text=True
    )
    try:
        line = mock.stdout.readline()
        assert "ready" in line, line
        home = tempfile.mkdtemp(prefix="tny-home-")
        ws = tempfile.mkdtemp(prefix="tny-ws-")
        open(os.path.join(ws, "a.txt"), "w").write("alpha\n")
        open(os.path.join(ws, "b.txt"), "w").write("beta\n")
        try:
            test_version_fast_path()
            test_first_paint_is_lazy(home, ws)
            test_tilde_cwd_is_tui_workspace(home, ws)
            test_shell_mode_without_provider(home, ws)
            test_shell_disclosure_reaches_provider(home, ws)
            test_turn_streams(home, ws, port)
            test_slash_palette(home, ws)
            test_approval_ui(home, ws)
            test_yolo_default_auto_approves(home, ws)
            test_tool_view_modes(home, ws)
            test_menu_overlay_transient(home, ws)
            test_task_resume_and_session_guards(home, ws, port)
            test_no_color_keeps_the_status_bar(home, ws)
            test_color_never_drops_all_sgr(home, ws)
            test_clicolor_force_beats_no_color(home, ws)
            test_dumb_mode_announces_itself(home, ws)
            test_ui_settings_cli(home, ws)
            test_ui_mode_override_matrix(home, ws)
            test_fullscreen_resize_transcript_and_cleanup(home, ws, port)
            test_fullscreen_scrollback(home, ws)
            test_interactive_ui_settings(home, ws)
            test_dumb_mode_turn_status(home, ws, port)
            test_provider_setup_wizard(home, ws, port)
            test_steer_mid_turn(home, ws)
            test_clipboard_image_pastes_path(home, ws, port)
        finally:
            shutil.rmtree(home, ignore_errors=True)
            shutil.rmtree(ws, ignore_errors=True)
    finally:
        mock.terminate()
        mock.wait(timeout=5)
    print("\nall tui integration tests passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
