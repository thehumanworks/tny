"""Stop a reply mid-sentence and inspect real terminal cells and scrollback."""

import json
import queue
import re
import time

from programmable import BIN, service, terminal
from terminal import point, tap


class Stream:
    def __init__(self):
        self.data = queue.Queue()

    def __call__(self, h):
        h.body()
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


def position(t, row, mouse):
    limit = time.monotonic() + 5
    while time.monotonic() < limit:
        fields = t.tmux(
            "display-message", "-p", "#{alternate_on} #{cursor_y} #{mouse_any_flag}"
        )
        view = t.screen()
        alt, cursor, enabled = fields.strip().split()
        if (
            alt == "0"
            and enabled == str(int(mouse))
            and (mouse or int(cursor) == row)
            and len(view.splitlines()) > row
            and ">" in view.splitlines()[row]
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
        t.send("stream a long message\r")
        t.expect("ctrl-c interrupt")
        reply.rows(0, 14)
        reply.data.put("in progr")
        view = t.expect("in progr")
        assert "result-000" in view and "result-013\nin progr" in view, view
        lines(t, 14)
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
        assert 0 <= before - after <= 2, (before, after)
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
        position(t, 20, True)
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
        for cols, rows in [(70, 14), (120, 24), (42, 9), (108, 21)]:
            t.size(cols, rows)
            view = position(t, rows - 2, True)
            assert view.count("> ACBD") == 1 and history(t).count("ACBD") == 1, view
    print(
        "ok  primary-screen fullscreen pins the composer, toggles and keeps tmux keys and drafts"
    )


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
            view = t.expect("end-000")
            assert "begin-000" in view and "scrollback" in view, view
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
        view = t.expect("scrollback")
        assert t.tmux("display-message", "-p", "#{alternate_on}").strip() == "1"
        assert "result-048" in view and "result-063" not in view, view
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
        view = t.expect("☑ Lint")
        assert "> keep Jobs = 4 · Lint" in view
        t.send(tap(view, "☐ Build", 39))
        view = t.expect("☑ Build")
        assert "Lint, Build" in view
        t.send(tap(view, "☑ Lint"))
        view = t.expect("☐ Lint")
        t.send(tap(view, "☑ Build"))
        view = t.expect("☐ Build")
        t.send(tap(view, "🧠 Quiz", 8))
        view = t.expect("● 🧠 Quiz")
        assert "> keep Quiz (Jobs = 4)" in view
        t.send(tap(view, "Storage analyzer"))
        view = t.expect("● 📊 Storage analyzer")
        assert "> keep !touch forbidden (Jobs = 4)" in view
        assert "○ 🧠 Quiz" in view and not (root / "forbidden").exists()
        # A drag remains bound to its slider even when the finger crosses a button.
        y = next(i + 1 for i, line in enumerate(view.splitlines()) if "‹ 4 ›" in line)
        t.send(point(y, 45))
        t.expect("‹ 12 ›")
        t.send(point(y + 2, 1, 32))
        t.expect("‹ 1 ›")
        t.send(point(y + 2, 45, 32) + point(y + 2, 45, release=True))
        view = t.expect("‹ 12 ›")
        assert "☐ Build" in view and "Jobs = 12" in view
        t.send(point(y, 1, 32) + point(y, 2, 2) + point(y + 1, 3, release=True))
        # Simulate the phone keyboard opening and a rotation.
        t.size(35, 22)
        view = t.expect("tap · ctrl-g card")
        assert "‹ 12 ›" in view and "☐ Lint" in view
        t.send(tap(view, "🧠 Quiz", 13))
        view = t.expect("● 🧠 Quiz")
        assert "> keep Quiz (Jobs = 12)" in view
        # A second card must update the same draft without losing surrounding edits.
        t.send(" later")
        t.expect("(Jobs = 12) later")
        t.send(tap(view, "☐ Watch"))
        view = t.expect("☑ Watch")
        assert "> keep Quiz (Jobs = 12) · Watch" in view and "later" in view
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


if __name__ == "__main__":
    test_paragraph()
    test_fullscreen()
    for full in (False, True):
        test_mobile(full)
        test_live(full)
        test_reader(full)
        test_reflow(full, False)
        test_reflow(full, True)
