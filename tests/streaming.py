"""Stop a reply mid-sentence and inspect real terminal cells and scrollback."""

import contextlib
import json
import queue
import re
import shlex
import sys
import time

from loopback_ssh import loopback
from programmable import BIN, PNG, service, terminal
from terminal import point, tap


class Stream:
    def __init__(self):
        self.data = queue.Queue()
        self.requests = []

    def __call__(self, h):
        self.requests.append(h.body())
        self.respond(h)

    def respond(self, h):
        h.send_response(200)
        h.send_header("Content-Type", "text/event-stream")
        h.send_header("Connection", "close")
        h.end_headers()
        h.close_connection = True
        while True:
            chunk = self.data.get(timeout=20)
            event = (
                {"type": "response.output_text.delta", "delta": chunk}
                if chunk is not None
                else {"type": "response.completed", "response": {"status": "completed"}}
            )
            h.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())
            h.wfile.flush()
            if chunk is None:
                break

    def rows(self, start, end):
        self.data.put("".join(f"result-{i:03}\n" for i in range(start, end)))


def history(t):
    return t.tmux("capture-pane", "-p", "-S", "-")


def lines(t, count):
    text = history(t)
    assert re.findall(r"^result-(\d+)$", text, re.MULTILINE) == [
        f"{i:03}" for i in range(count)
    ], text


def position(t, row, mouse, *, column=None):
    """Wait for the visible cursor in the input box and any requested coordinates."""
    limit = time.monotonic() + 5
    while time.monotonic() < limit:
        fields = t.tmux(
            "display-message",
            "-p",
            "#{alternate_on} #{cursor_y} #{cursor_flag} #{mouse_any_flag} #{cursor_x}",
        )
        view = t.screen()
        alt, cursor, shown, enabled, x = fields.strip().split()
        rows = view.splitlines()
        at = int(cursor)
        if (
            alt == "0"
            and enabled == str(int(mouse))
            and shown == "1"
            and (column is None or int(x) == column)
            and at == (at if row is None else row)
            and len(rows) > at + 1
            and at > 0
            and rows[at].startswith(" >")
            and rows[at - 1].startswith(" ╭─")
            and rows[at + 1].startswith(" @ files")
        ):
            return view
        time.sleep(0.02)
    raise AssertionError((fields, t.screen()))


def test_live(full):
    reply = Stream()
    with (
        service(reply) as (root, env),
        terminal(
            BIN, root, env, *(["--fullscreen"] if full else []), cols=90, rows=26
        ) as t,
    ):
        t.send("stream\na long\x1b[106;5umessage")
        t.expect_all("stream", "a long", "message", "@ files")
        assert not reply.requests
        t.send("\r")
        t.expect_all("ctrl-c interrupt", "Waiting for model")
        reply.rows(0, 14)
        reply.data.put("in progr")
        view = t.expect("in progr")
        assert "Waiting for model" not in view and "Thinking" not in view, view
        assert reply.requests[0]["input"][0]["content"] == "stream\na long\nmessage"
        assert "result-000" in view and "result-013\nin progr" in view, view
        lines(t, 14)
        t.tmux("send-keys", "PageUp")
        t.expect_all("scrollback", "in progr")
        t.tmux("send-keys", "Escape")
        t.expect("ctrl-c interrupt")
        reply.data.put("ess\n")
        reply.rows(14, 70)
        view = t.expect("result-069")
        # Fill the pane before scrolling. Early lines must already be in the primary history.
        assert "result-048" in view, view
        lines(t, 70)
        assert "in progress\n" in history(t)
        t.send("/mo")
        t.expect("choose a model")
        t.send("\x03")
        t.expect("ctrl-c interrupt")
        reply.data.put("last wor")
        before = t.expect("last wor").splitlines().index("last wor")
        reply.data.put("d")
        reply.data.put(None)
        t.expect("tok/s")
        after = t.expect("@ files").splitlines().index("last word")
        # Completion adds one copy footer above the usage and composer.
        assert "[Copy]" in t.screen().splitlines()[after + 1]
        assert 0 <= before - after <= 3, (before, after)
        lines(t, 70)
        text = history(t)
        assert text.count("last word") == 1 and text.count("in progress") == 1
        assert "ctrl-c interrupt" not in text and "choose a model" not in text
    print(
        "ok  in-flight text fills the pane, scrolls into native history and stays put on completion"
    )


def test_paragraph():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=44, rows=13) as t:
        t.send("wrap a single paragraph\r")
        reply.data.put("".join(f"span{i:03} " for i in range(160)))
        t.expect("span159")
        assert "span000" in history(t)
        t.size(32, 16)
        reply.data.put("".join(f"span{i:03} " for i in range(160, 226)) + "boundary")
        t.expect("boundary")
        reply.data.put("\n" + chr(96) * 3 + "diff\n+plus\n-minus\n")
        t.expect("│ -minus")
        reply.data.put(chr(96) * 3 + "\nall done")
        reply.data.put(None)
        t.expect("@ files")
        text = t.tmux("capture-pane", "-p", "-J", "-S", "-")
        assert re.findall(r"span(\d+)", text) == [f"{i:03}" for i in range(226)], text
        assert text.count("│ +plus") == text.count("│ -minus") == 1
    print("ok  a long paragraph survives a resize and code fences keep their styling")


def test_fullscreen():
    with (
        service(None) as (root, env),
        terminal(BIN, root, env, "--fullscreen", cols=120, rows=22) as t,
    ):
        t.expect("ctrl-f inline")
        # The intro starts at the top and the input box follows it. Blank rows
        # stay below, where a shorter pane removes them before the transcript.
        view = position(t, 5, True)
        assert view.splitlines()[0].startswith("   ▄██▄    tny"), view
        assert "openai  ·  API key" in view and "  ·  auto" in view
        t.tmux("set-option", "-w", "alternate-screen", "off")
        t.send("draft")
        t.tmux("send-keys", "C-f")
        view = position(t, 5, False)
        assert "> draft" in view
        assert "ctrl-f inline" not in view, view
        t.tmux("send-keys", "C-f")
        view = t.expect("ctrl-f inline")
        assert "> draft" in view
        t.tmux("send-keys", "C-c")
        t.send("/full\r")
        position(t, 5, False)
        t.send("/fullscreen\r")
        t.expect("ctrl-f inline")
        t.send("/mo")
        t.expect("choose a model")
        t.tmux("send-keys", "Escape")
        t.expect("> /mo")
        t.tmux("send-keys", "C-u")
        t.send("A")
        t.tmux("send-keys", "C-a", "Right", "B", "Left", "C", "End", "D")
        t.expect("> ACBD")
        assert t.tmux("display-message", "-p", "#{alternate_on}").strip() == "0"
        # A phone keyboard opens, closes and opens again. Nothing moves.
        for rows in [9, 24, 9, 22]:
            t.size(120, rows)
            view = position(t, 5, True)
            assert view.splitlines()[0].startswith("   ▄██▄    tny"), view
            assert history(t).count("▄██▄    tny") == 1, history(t)
        # A pane can show the previous frame after a resize. Move the caret
        # to a different column to confirm a fresh redraw without editing.
        # Repeated width changes must leave only one copy in the entire grid.
        sizes = [(70, 14), (120, 24), (42, 9), (108, 21)] * 2
        for step, (cols, rows) in enumerate(sizes):
            t.size(cols, rows)
            key, x = ("C-a", 3) if step % 2 == 0 else ("End", 7)
            t.tmux("send-keys", key)
            view = position(t, None, True, column=x)
            entire = history(t)
            assert view.count("> ACBD") == 1 and entire.count("ACBD") == 1, (
                view,
                entire,
            )
            assert entire.count("▄██▄    tny") == 1, entire
            assert "…" not in next(
                row for row in view.splitlines() if " @ files" in row
            )
            assert entire.count("╭─") == entire.count(" @ files") == 1, entire
    print(
        "ok  primary-screen fullscreen keeps the intro and input box visible, toggles and keeps tmux keys and drafts"
    )


def test_keyboard_over_card(alternate, short=False):
    reply = Stream()
    with (
        service(reply) as (root, env),
        terminal(BIN, root, env, "--fullscreen", cols=46, rows=37) as t,
    ):
        if not alternate:
            t.tmux("set-option", "-w", "alternate-screen", "off")
        t.send("help please\r")
        card = {
            "id": "help",
            "title": "What can I help with?",
            "choices": [[f"Option {i}", f"Reply {i}"] for i in range(6)],
        }
        if short:
            reply.rows(0, 50)
            t.expect("result-049")
        details = 0 if short else 40
        reply.data.put(
            "~~~tny-ui\n" + json.dumps(card) + "\n~~~\n" + "More details\n" * details
        )

        def composer(height, draft):
            # An overlay keyboard follows the terminal cursor without sending
            # SIGWINCH. A painted block on the right row cannot substitute.
            limit = time.monotonic() + 6
            while time.monotonic() < limit:
                view = t.screen()
                rows = view.splitlines()
                fields = t.tmux(
                    "display-message", "-p", "#{cursor_flag} #{cursor_y} #{cursor_x}"
                )
                if (
                    len(rows) == height
                    and rows[-2].rstrip() == (" > " + draft).rstrip()
                    and "tap to draft" in rows[-1]
                    and (
                        fields.strip() == f"1 {height - 2} {3 + len(draft)}"
                        if alternate
                        else fields.startswith("0 ")
                    )
                    and "○ Option 0" in view
                ):
                    return view
                time.sleep(0.02)
            raise AssertionError((fields, view))

        t.expect("○ Option 0")
        reply.data.put(None)
        view = composer(37, "")
        if short:
            first = int(re.search(r"result-(\d+)", view)[1])
            t.send(point(2, 5, 64))
            t.expect_all("scrollback", f"result-{first - 3:03}", "result-049")
            t.tmux("send-keys", "End")
            composer(37, "")
        t.size(46, 19)
        view = composer(19, "")
        t.send(tap(view, "○ Option 1"))
        composer(19, "Reply 1")
        for height in [37, 19, 37]:
            t.size(46, height)
            composer(height, "Reply 1")
        assert len(reply.requests) == 1
        t.send("\r")
        reply.data.put("All done\n")
        reply.data.put(None)
        t.expect_all("All done", "@ files")
        assert t.tmux("display-message", "-p", "#{alternate_on}").strip() == "0"
        text = history(t)
        assert text.count("What can I help with?") == 1, text
        assert text.count("More details") == details, text
    print(
        f"ok  phone keyboard and fullscreen card draft, alternate={alternate} short={short}"
    )


def test_multiline_draft_reflow(full):
    with (
        service(None) as (root, env),
        terminal(
            BIN, root, env, *(["--fullscreen"] if full else []), cols=120, rows=24
        ) as t,
    ):
        first, middle, last = "first proof", "second proof", "third proof"
        t.send(f"\x1b[200~{first}\n{middle}\n{last}\x1b[201~")
        t.expect_all(first, middle, last)
        suffix = ""
        for cols, rows in [(70, 18), (120, 24), (42, 11), (108, 21)] * 2:
            t.size(cols, rows)
            # The caret stays on the last line. Require a new frame so that
            # both lines above it have been cleared and redrawn.
            t.send("x")
            suffix += "x"
            t.expect_all(first, middle, last + suffix, "@ files")
            # A second redraw can be in flight between the visible pane
            # and scrollback captures. Count a frame with the footer present.
            deadline = time.monotonic() + 6
            entire = history(t)
            while " @ files" not in entire and time.monotonic() < deadline:
                time.sleep(0.02)
                entire = history(t)
            for label in (first, middle, last, "╭─", " @ files"):
                assert entire.count(label) == 1, (label, entire)
    print("ok  multi-line draft reflows once, fullscreen =", full)


def copy_mode(t, active, pane=""):
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        if t.tmux(
            "display-message", "-p", "-t", pane, "#{pane_in_mode}"
        ).strip() == str(int(active)):
            return
        time.sleep(0.02)
    raise AssertionError(t.screen())


def test_reflow(full, native):
    reply = Stream()
    with (
        service(reply) as (root, env),
        terminal(
            BIN, root, env, *(["--fullscreen"] if full else []), cols=95, rows=18
        ) as t,
    ):
        if native:
            t.tmux("set-option", "-w", "alternate-screen", "off")
        t.send("go\r")
        reply.data.put(
            "".join(
                f"begin-{i:03} " + ("word " * 12) + f"end-{i:03}\n" for i in range(100)
            )
        )
        t.expect("end-099")
        t.send("draft")
        t.expect("> draft")
        if native and full:
            # A wheel event can land on a pane that does not have focus.
            pane = t.tmux("display-message", "-p", "#{pane_id}").strip()
            t.tmux("split-window", "-v", "/bin/sh")
            t.tmux("send-keys", "-t", pane, "-l", "--", "\x1b[<64;10;5M")
            copy_mode(t, True, pane)
            t.tmux("select-pane", "-t", pane)
            t.tmux("send-keys", "q")
            copy_mode(t, False)
            t.tmux("resize-pane", "-Z")
            t.expect("> draft")
        t.tmux("send-keys", "PageUp")
        if native:
            copy_mode(t, True)
            assert "begin-" in t.tmux("capture-pane", "-p", "-M")
        else:
            t.expect("scrollback")
        t.size(47, 12)
        if not native:
            t.tmux("send-keys", "Home")
            # tmux can expose a partial redraw before the footer arrives.
            t.expect_all("begin-000", "end-000", "scrollback")
        reply.data.put("last bit")
        reply.data.put(None)
        if native:
            t.expect("tok/s")
            t.tmux("send-keys", "q")
            copy_mode(t, False)
        else:
            t.tmux("send-keys", "End")
        t.expect("last bit")
        t.expect("tok/s")
        t.expect("> draft")
        t.tmux("send-keys", "Home", "X", "End")
        t.expect("> Xdraft")
        text = t.tmux("capture-pane", "-p", "-J", "-S", "-")
        for marker in ["begin", "end"]:
            assert re.findall(marker + r"-(\d+)", text) == [
                f"{i:03}" for i in range(100)
            ], text
        assert text.count("last bit") == 1 and "scrollback" not in text, text
        assert t.tmux("display-message", "-p", "#{alternate_on}").strip() == "0"
    print("ok  long lines reflow once, fullscreen =", full, "tmux copy mode =", native)


def test_reader(full):
    reply = Stream()
    with (
        service(reply) as (root, env),
        terminal(
            BIN, root, env, *(["--fullscreen"] if full else []), cols=108, rows=18
        ) as t,
    ):
        t.send("start\r")
        reply.rows(0, 64)
        reply.data.put("pending")
        t.expect("pending")
        t.send("draft stays")
        t.expect("> draft stays")
        lines(t, 64)
        t.tmux("send-keys", "PageUp")
        view = t.expect_all("scrollback", "pending", "result-063")
        assert view.count("pending") == 1, view
        t.tmux("send-keys", "PageUp")
        # Both pages contain result-048. Wait for the second PageUp to redraw.
        view = t.expect_all("result-040", "result-048", "scrollback")
        assert t.tmux("display-message", "-p", "#{alternate_on}").strip() == "1"
        assert "result-063" not in view, view
        t.tmux("send-keys", "Home")
        t.expect("result-000")
        reply.data.put(" finished\n")
        reply.rows(64, 98)
        reply.data.put("last live word")
        reply.data.put(None)
        view = t.expect("result-000")
        assert "last live word" not in view and "scrollback" in view, view
        t.tmux("send-keys", "PageDown")
        t.expect("result-022")
        t.tmux("send-keys", "End")
        t.expect("last live word")
        t.expect("tok/s")
        t.expect("> draft stays")
        lines(t, 98)
        t.tmux("send-keys", "PageUp")
        t.expect("scrollback")
        t.size(80, 12)
        t.expect("scrollback")
        t.tmux("send-keys", "Up")
        t.expect("scrollback")
        t.tmux("send-keys", "Escape")
        t.expect("> draft stays")
        lines(t, 98)
        # SGR wheel events are forwarded in fullscreen. The default inline
        # interface leaves wheel scrolling to the terminal.
        if full:
            t.send("\x1b[<64;10;5M")
            t.expect("scrollback")
            t.send("\x1b[<65;10;5M")
            t.expect("> draft stays")
        t.tmux("send-keys", "C-a", "X", "End")
        t.expect("> Xdraft stays")
        lines(t, 98)
        text = history(t)
        assert "scrollback" not in text and text.count("last live word") == 1, text
        assert text.count("pending") == text.count("pending finished") == 1, text
        assert t.tmux("display-message", "-p", "#{alternate_on}").strip() == "0"
    print("ok  tmux paging, follow, wheel and native history with fullscreen =", full)


def test_mobile(full):
    reply = Stream()
    with (
        service(reply) as (root, env),
        terminal(
            BIN, root, env, *(["--fullscreen"] if full else []), cols=48, rows=42
        ) as t,
    ):
        t.send("show the interface\r")
        reply.data.put("When you're asking about… | I can present…\n:--")
        t.expect("I can present…")
        reply.data.put("|---\nLong-running operations | Progress indicators\n")
        t.expect("Long-running operations   │ Progress indicators")
        reply.data.put("Ongoing tasks | Updated UI components\n\n~~~tny-ui\n")
        card = {
            "id": "test",
            "title": "Choose a demo",
            "slider": {"name": "Jobs", "min": 1, "max": 12, "value": 4},
            "checks": [["Lint", False], ["Build", False]],
            "choices": [
                ["📊 Storage analyzer", "!touch forbidden"],
                ["🧠 Quiz", "Quiz"],
            ],
        }
        extra = {"id": "extras", "checks": [["Watch", False]]}
        reply.data.put(json.dumps(card) + "\n" + json.dumps(extra) + "\n~~~\n")
        t.expect("Storage analyzer")
        reply.data.put(None)
        t.expect("ctrl-g card")
        t.send("keep")
        view = t.expect("> keep")
        assert "│ components" in view and "---|" not in view and "tny-ui" not in view
        assert view.count("Choose a demo") == 1
        modes = t.tmux(
            "display-message", "-p", "#{mouse_button_flag} #{mouse_sgr_flag}"
        )
        assert modes.strip() == "1 1"
        # A full press and release must toggle only once. Clicking the
        # right end of the same line also hits the label.
        t.send(tap(view, "☐ Lint"))
        view = t.expect_all("☑ Lint", "> keep Jobs = 4 · Lint")
        t.send(tap(view, "☐ Build", 39))
        view = t.expect_all("☑ Build", "Lint, Build")
        t.send(tap(view, "☑ Lint"))
        view = t.expect("☐ Lint")
        t.send(tap(view, "☑ Build"))
        view = t.expect("☐ Build")
        t.send(tap(view, "🧠 Quiz", 8))
        view = t.expect_all("● 🧠 Quiz", "> keep Quiz (Jobs = 4)")
        t.send(tap(view, "Storage analyzer"))
        view = t.expect_all(
            "● 📊 Storage analyzer", "○ 🧠 Quiz", "> keep !touch forbidden (Jobs = 4)"
        )
        assert not (root / "forbidden").exists()
        # A drag remains bound to its slider even when the finger crosses a button.
        y = next(i + 1 for i, line in enumerate(view.splitlines()) if "‹ 4 ›" in line)
        t.send(point(y, 45))
        t.expect("‹ 12 ›")
        t.send(point(y + 2, 1, 32))
        t.expect("‹ 1 ›")
        t.send(point(y + 2, 45, 32) + point(y + 2, 45, release=True))
        view = t.expect_all("‹ 12 ›", "☐ Build", "Jobs = 12")
        t.send(point(y, 1, 32) + point(y, 2, 2) + point(y + 1, 3, release=True))
        # Simulate the phone keyboard opening and a rotation.
        t.size(35, 22)
        view = t.expect("tap · ctrl-g card")
        assert "‹ 12 ›" in view and "☐ Lint" in view
        t.send(tap(view, "🧠 Quiz", 13))
        view = t.expect_all("● 🧠 Quiz", "> keep Quiz (Jobs = 12)")
        # A second card must update the same draft without losing surrounding edits.
        t.send(" later")
        t.expect("(Jobs = 12) later")
        t.send(tap(view, "☐ Watch"))
        view = t.expect_all("☑ Watch", "> keep Quiz (Jobs = 12) · Watch", "later")
        t.send(tap(view, "☑ Watch"))
        view = t.expect("> keep Quiz (Jobs = 12) later")
        # Dismissing a shortcut restores the original draft and hit geometry.
        t.send("\x05")
        t.expect("/effort")
        t.send(tap(view, "☐ Lint") + "\x1b")
        view = t.expect("> keep Quiz (Jobs = 12)")
        assert "☐ Lint" in view
        t.send("\r")
        reply.data.put("Thanks\n")
        reply.data.put(None)
        t.expect("Thanks")
        t.expect("@ files")
        assert t.tmux("display-message", "-p", "#{mouse_button_flag}").strip() == "0"
        assert not (root / "forbidden").exists()
    print(
        "ok  phone-width Markdown, taps, slider capture, replacement drafts, resize, fullscreen =",
        full,
    )


@contextlib.contextmanager
def live_terminal(root, env, full, ssh):
    args = ["--fullscreen"] if full else []
    with contextlib.ExitStack() as stack:
        binary = BIN
        if ssh:
            # Put the terminal itself on the far side of a real SSH PTY. Only
            # the fixture's isolated environment is passed to the other end.
            client, target = stack.enter_context(loopback(env))
            user, port = target.rsplit(":", 1)
            run = shlex.join(
                ["env", "-i", *(f"{k}={v}" for k, v in env.items()), str(BIN), *args]
            )
            binary = "ssh"
            args = [
                "-tt",
                "-p",
                port,
                user,
                f"cd {shlex.quote(str(root))} && exec {run}",
            ]
            env = client
        with terminal(binary, root, env, *args, cols=47, rows=26) as t:
            yield t


def test_live_form(full, ssh=False):
    reply = Stream()
    with service(reply) as (root, env), live_terminal(root, env, full, ssh) as t:
        # Deliberately hold the stream open inside the very first checks array.
        # Every expect before put(None) requires a real, early rendered frame.
        t.send("show settings\r")
        build = {"id": "b", "label": "Build", "checked": False}
        lint = {"id": "l", "label": "Lint", "checked": False}
        reply.data.put(
            '~~~tny-ui\n{"id":"tasks","title":"Jobs","checks":['
            + json.dumps(build)
            + ","
        )
        view = t.expect_all("☐ Build", "ctrl-g card")
        assert '"checks"' not in view
        t.send("keep")
        view = t.expect("> keep")
        t.send(tap(view, "☐ Build", 32))
        t.expect("> keep Build")
        t.send(" later")
        t.expect("> keep Build later")
        reply.data.put(json.dumps(lint) + "]}")
        t.expect("☐ Lint")
        t.send("\x07")
        t.expect("↑↓ choose")
        # An incomplete replacement must neither move focus nor remove Build.
        reply.data.put(
            '\n{"id":"tasks","title":"Phase 2","checks":[' + json.dumps(lint) + ","
        )
        t.size(35, 21)
        view = t.expect("╰" + "─" * 26 + "[Copy]╯")
        assert "☑ Build" in view and "Phase 2" not in view
        reply.data.put(json.dumps(dict(build, label="Compile")) + "]}")
        view = t.expect("> keep Compile later")
        assert "☑ Compile" in view
        # Space acts on the same control even though it is now the second row.
        t.send(" ")
        t.expect_all("☐ Compile", "☐ Lint", "> keep later")
        t.send("\r")
        t.expect("☑ Compile")
        # An inside edit detaches the generated range. No later update may overwrite it.
        t.send("\x1b[H" + "\x1b[C" * 7 + "X")
        t.expect("> keep CoXmpile later")
        reply.data.put(
            "\n"
            + json.dumps(
                {
                    "id": "tasks",
                    "title": "Final",
                    "checks": [lint, dict(build, label="Package")],
                }
            )
            + "\n~~~\n"
        )
        t.expect_all("☑ Package", "> keep CoXmpile later")
        reply.data.put("More results are arriving.\n")
        t.expect_all("More results are arriving.", "☑ Package", "> keep CoXmpile later")
        reply.data.put("All done.\n")
        reply.data.put(None)
        t.expect_all("All done.", "☑ Package", "> keep CoXmpile later")
        assert len(reply.requests) == 1
    print(
        f"ok  streaming taps, relabel, focus, rotation, hand edits, fullscreen={full} ssh={ssh}",
    )


def test_live_invalidation():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=64, rows=26) as t:
        t.send("compare options\r")
        option = {"id": "next", "label": "Inspect", "reply": "Inspect the run"}
        card = {"id": "options", "choices": [option]}
        reply.data.put("~~~tny-ui\n" + json.dumps(card) + "\n")
        view = t.expect("○ Inspect")
        t.send("keep")
        t.expect("> keep")
        t.send(tap(view, "○ Inspect"))
        t.expect("> keep Inspect the run")
        t.send("\x07")
        t.expect("↑↓ choose")
        changed = dict(option, reply="!touch forbidden")
        reply.data.put(json.dumps(dict(card, choices=[changed])) + "\n")
        view = t.expect("Reply changed")
        assert (
            "○ Inspect" in view and "> keep" in view and "Inspect the run" not in view
        )
        t.send("\r")
        t.expect("Review draft")
        assert len(reply.requests) == 1
        reply.data.put("~~~\nFinal text\n")
        reply.data.put(None)
        view = t.expect("Final text")
        assert "steering" not in view and "> keep" in view and len(reply.requests) == 1
        assert not (root / "forbidden").exists()
    print("ok  changed reply clears selection and cannot redirect Enter into send")


def test_live_send():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=64, rows=20) as t:
        t.send("pick one\r")
        option = {"id": "x", "label": "Example", "reply": "!touch from-card"}
        reply.data.put('~~~tny-ui\n{"id":"form","choices":[' + json.dumps(option))
        view = t.expect("○ Example")
        t.send(tap(view, "○ Example"))
        t.expect("> !touch from-card")
        assert len(reply.requests) == 1
        t.send("\r")
        t.expect("1 steering")
        assert len(reply.requests) == 1
        # Finish the original response and replace the payload after submission.
        replacement = {"id": "form", "choices": [dict(option, reply="Changed")]}
        reply.data.put("]}\n" + json.dumps(replacement) + "\n~~~\nDone with first\n")
        reply.data.put(None)
        reply.data.put("Received second\n")
        reply.data.put(None)
        t.expect("Received second")
        t.expect("@ files")
        assert len(reply.requests) == 2
        assert history(t).count("Example") == 1
        messages = reply.requests[1]["input"]
        assert [m.get("content") for m in messages if m.get("role") == "user"][
            -1
        ] == "!touch from-card", messages
        assert not (root / "from-card").exists()
    print("ok  an explicit mid-stream send delivers the exact literal reply once")


def test_card_order():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=66, rows=22) as t:
        t.send("compare the options\r")
        reply.data.put(
            'Before choice\n~~~tny-ui\n{"id":"ask","choices":[["Select","Yes"]]}\n'
        )
        t.expect("○ Select")
        reply.data.put('{"id":"ask","progress":125}\n~~~\nFollowing text')
        order = ["Before choice", "○ Select", "Following text"]
        view = t.expect_all(*order)
        assert "100%" not in view and "125" not in view
        assert [view.index(s) for s in order] == sorted(view.index(s) for s in order)
        reply.data.put(" continues.\n")
        reply.data.put(None)
        t.expect("tok/s")
        cols = 50
        t.size(cols, 20)
        # tmux can reflow the old card before Tiny has processed the resize.
        # Wait for its new bottom edge before using a row as a click target.
        # Tiny leaves the final column free and the two corners use one each.
        edge = "╰" + "─" * (cols - 9) + "[Copy]╯"
        view = t.expect_all(*order, "Following text continues.", edge)
        t.send(tap(view, "○ Select"))
        t.expect_all("● Select", "> Yes")
        assert len(reply.requests) == 1
        t.send("\r")
        reply.rows(0, 40)
        reply.data.put(None)
        t.expect("result-039")
        text = history(t)
        markers = ["Before choice", "● Select", "Following text continues.", "▞▚ Yes"]
        assert all(text.count(s) == 1 for s in markers), text
        offsets = [text.index(s) for s in markers]
        assert offsets == sorted(offsets), text
        assert len(reply.requests) == 2
    print("ok  controls keep their position through resize, update and scrollback")


def test_scroll_completed_card(full):
    reply = Stream()
    with (
        service(reply) as (root, env),
        terminal(
            BIN, root, env, *(["--fullscreen"] if full else []), cols=45, rows=36
        ) as t,
    ):
        t.send("read the report\r")
        reply.rows(0, 52)
        t.expect("result-051")
        card = {"id": "report", "choices": [["Inspect", "Investigate"]]}
        reply.data.put("~~~tny-ui\n" + json.dumps(card) + "\n~~~\n")
        reply.rows(52, 182)
        reply.data.put(None)
        view = t.expect_all("More ›", "tok/s")
        t.send("my draft")
        t.expect("> my draft")
        t.send(tap(view, "More ›", 40))
        page = t.expect_all("‹ Back", "> my draft")
        first = int(re.search(r"result-(\d+)", page)[1])
        up, down = point(7, 8, 64), point(7, 8, 65)
        t.send(up)
        view = t.expect("scrollback")
        assert view.startswith(f"result-{first - 3:03}\n"), view
        assert f"result-{first:03}" in view, view
        t.send(up * 10)
        t.expect_all("scrollback", "result-051", "○ Inspect", "result-052")
        t.send(down * 11)
        t.expect_all("‹ Back", f"result-{first:03}", "> my draft")
        t.send(down)
        view = t.expect("scrollback")
        assert view.startswith(f"result-{first + 3:03}\n"), view
        t.tmux("send-keys", "Up", "Up", "Up")
        t.expect_all("‹ Back", f"result-{first:03}", "> my draft")
        t.send(up)
        t.expect("scrollback")
        t.size(39, 20)
        t.expect_all("scrollback", f"result-{first - 3:03}")
        t.tmux("send-keys", "Escape")
        t.expect_all("‹ Back", f"result-{first:03}", "> my draft")
        assert len(reply.requests) == 1
        t.send("\r")
        reply.data.put("Archived.\n")
        reply.data.put(None)
        t.expect("Archived.")
        lines(t, 182)
    print("ok  wheel crosses the completed card boundary, fullscreen =", full)


def test_tall_live_card(full):
    reply = Stream()
    with (
        service(reply) as (root, env),
        terminal(
            BIN, root, env, *(["--fullscreen"] if full else []), cols=35, rows=12
        ) as t,
    ):
        t.send("show options\r")
        card = {
            "id": "tasks",
            "title": "Tasks",
            "density": "roomy",
            "checks": [[f"Option {i}", False] for i in range(12)],
        }
        reply.data.put("~~~tny-ui\n" + json.dumps(card) + "\n~~~\n")
        t.expect("☐ Option 0")
        reply.data.put("First result\nSecond result")
        view = t.expect("Second result")
        assert "☐ Option 0" in view and "More ›" in view
        t.send(tap(view, "☐ Option 0", 25))
        t.expect("> Option 0")
        t.send("\x07\x1b[F ")
        view = t.expect("☑ Option 11")
        assert "Second result" in view and "> Option 0, Option 11" in view
        reply.data.put("\nNext result\n")
        view = t.expect("Next result")
        assert "☑ Option 11" in view
        t.send("\x1b")
        t.expect("ctrl-g card")
        reply.data.put(None)
        t.expect("> Option 0, Option 11")
        assert len(reply.requests) == 1
    print(
        "ok  a short screen keeps the streaming answer and focused control visible, fullscreen =",
        full,
    )


def test_live_footer(full):
    reply = Stream()
    with (
        service(reply) as (root, env),
        terminal(
            BIN, root, env, *(["--fullscreen"] if full else []), cols=48, rows=31
        ) as t,
    ):
        t.send("hold a slider\r")
        card = {
            "id": "count",
            "title": "Options",
            "slider": {"name": "Jobs", "min": 1, "max": 8, "value": 3},
            "checks": [["Build", False]],
        }
        reply.data.put("~~~tny-ui\n" + json.dumps(card) + "\n~~~\n")
        before = t.expect("‹ 3 ›")
        row = next(
            i + 1 for i, line in enumerate(before.splitlines()) if "‹ 3 ›" in line
        )
        t.send(point(row, 45))
        t.expect("> Jobs = 8")
        reply.data.put(None)
        after = t.expect("tap to draft · enter send")
        assert "tok/s" in after and "‹ 8 ›" in after.splitlines()[row - 1], (
            before,
            after,
        )
        # A footer is the only thing that changed. Keep the held track and
        # target a second press using the original on-screen coordinates.
        t.send(point(row + 1, 1, 32) + point(row + 1, 1, release=True))
        view = t.expect("> Jobs = 1")
        assert "☐ Build" in view
        t.send(tap(before, "☐ Build", 39))
        t.expect("> Jobs = 1 · Build")
        assert len(reply.requests) == 1
    print(
        "ok  completion keeps the visible controls and held slider in place, fullscreen =",
        full,
    )


def test_live_slider():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=48, rows=19) as t:
        t.send("show workers\r")
        slider = {"id": "n", "name": "Jobs", "min": 1, "max": 10, "value": 3}
        card = {
            "id": "jobs",
            "title": "Parallelism",
            "slider": slider,
            "checks": [["Lint", False]],
        }
        reply.data.put("~~~tny-ui\n" + json.dumps(card) + "\n")
        view = t.expect("‹ 3 ›")
        y = next(i + 1 for i, line in enumerate(view.splitlines()) if "‹ 3 ›" in line)
        t.send(point(y, 45))
        t.expect("> Jobs = 10")
        # Same row and track, new numeric scale. Late motion cannot edit it.
        card["slider"] = dict(slider, max=6)
        reply.data.put(json.dumps(card) + "\n")
        view = t.expect("Slider adjusted")
        assert "> Jobs = 6" in view
        t.send(point(y + 1, 1, 32) + point(y + 1, 1, release=True) + "!")
        view = t.expect("> Jobs = 6!")
        assert "☐ Lint" in view and "‹ 6 ›" in view
        # An update behind the effort picker belongs to the saved draft.
        t.send("\x05")
        t.expect("/effort")
        card["slider"]["name"] = "Workers"
        reply.data.put(json.dumps(card) + "\n~~~\nRevised name\n")
        view = t.expect("Revised name")
        assert "/effort" in view and "Workers" not in view
        t.send("\x1b")
        view = t.expect("> Workers = 6!")
        assert "‹ 6 ›" in view
        # Once the transcript fills the pane, more lines scroll above the
        # same physical slider. The held finger should still control it.
        reply.rows(0, 30)
        view = t.expect("result-029")
        y = next(i + 1 for i, line in enumerate(view.splitlines()) if "‹ 6 ›" in line)
        t.send(point(y, 18))
        t.expect("> Workers = 1!")
        reply.data.put("Another line of output\n")
        view = t.expect("Another line of output")
        assert "‹ 1 ›" in view.splitlines()[y - 1]
        t.send(point(y + 1, 45, 32) + point(y + 1, 45, release=True))
        assert "☐ Lint" in t.expect("> Workers = 6!")
        reply.data.put(None)
        t.expect("tok/s")
        assert len(reply.requests) == 1
    print(
        "ok  new bounds release the slider and a live rename respects the saved draft"
    )


def test_attach():
    """A file that no request can carry is refused before a message holds it."""
    with service(Stream()) as (root, env):
        project = root / "project"
        project.mkdir()
        (project / "clip.wav").write_bytes(b"mock audio")
        (root / "outside.png").write_bytes(PNG)
        with terminal(BIN, project, env, "--provider", "anthropic") as t:
            t.send("/attach clip.wav\r")
            assert "◈ clip.wav" not in t.expect("unsupported audio/wav")
            # The person may attach files from anywhere.
            t.send("/attach ../outside.png\r")
            t.expect("◈ outside.png")


def test_comparison():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=84, rows=21) as t:
        t.send("compare times\r")
        card = {
            "id": "ci",
            "title": "Build time · seconds",
            "bars": [["Mac", 12.25], ["Linux", 7.125]],
            "choices": [["Mac", "Keep Mac"], ["Linux", "Use Linux"]],
        }
        reply.data.put("~~~tny-ui\n" + json.dumps(card) + "\n~~~\n")
        reply.data.put(None)
        t.expect("ctrl-g card")
        t.tmux("send-keys", "C-g", "Space", "Down")
        t.expect_all("12.25 → 7.125", "Enter → Use Linux", "> Keep Mac")
        t.size(36, 14)
        t.expect_all("12.25 → 7.125", "Enter → Use Linux", "> Keep Mac")
        t.send("\r")
        t.expect_all("> Use Linux", "ctrl-g card")
        assert len(reply.requests) == 1
    print("ok  fractional comparison survives resize and Enter only stages the reply")


def test_card_keys():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=35, rows=16) as t:
        t.send("show a form\r")
        card = {
            "id": "checks",
            "title": "Options",
            "density": "roomy",
            "checks": [[f"Task {i}", False] for i in range(12)],
        }
        reply.data.put("~~~tny-ui\n" + json.dumps(card) + "\n~~~\n")
        reply.data.put(None)
        t.expect("ctrl-g card")
        t.expect("More ›")
        t.send("\x1b[6~")
        t.expect("‹ Back")
        t.send("\x1b[5~")
        t.expect("☐ Task 0")
        t.send("\x07\x1b[F ")
        t.expect_all("☑ Task 11", "> Task 11", "↑↓ choose")
        t.send("\x1b[H ")
        t.expect_all("☑ Task 0", "> Task 0, Task 11")
        t.send("\x1b")
        t.expect("ctrl-g card")
        assert "> Task 0, Task 11" in t.screen()
    print("ok  Tiny pages long cards and retains a multi-toggle keyboard draft")


if __name__ == "__main__":
    if "--ssh" in sys.argv:
        for full in (False, True):
            test_live_form(full, ssh=True)
        sys.exit()
    test_live_send()
    test_card_order()
    test_live_invalidation()
    test_live_slider()
    test_comparison()
    test_card_keys()
    test_attach()
    test_paragraph()
    test_fullscreen()
    for alternate in (True, False):
        test_keyboard_over_card(alternate)
    test_keyboard_over_card(True, short=True)
    for full in (False, True):
        test_multiline_draft_reflow(full)
    for full in (False, True):
        test_live_form(full)
        test_scroll_completed_card(full)
        test_tall_live_card(full)
        test_live_footer(full)
        test_mobile(full)
        test_live(full)
        test_reader(full)
        test_reflow(full, False)
        test_reflow(full, True)
