"""Claude Code 2.1.355 in an empty home with a local-only Messages fixture."""

import argparse
import contextlib
import json
import os
import pathlib
import signal
import subprocess
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from terminal import Terminal

ROOT = pathlib.Path(__file__).resolve().parents[1]
MOD = ROOT / "integrations/claude"
COVER = (ROOT / "crates/ui/examples/documents/cover.tny.md").read_text()


def response(source=COVER):
    return (
        f"Please review.\n\n{chr(96) * 3}tny-md\n{source}{chr(96) * 3}\n\nAfter review."
    )


class Messages(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        path = self.path.split("?")[0]
        if path.endswith("/count_tokens"):
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"input_tokens":1}')
            return
        if not path.endswith("/messages"):
            return self.send_error(404)
        # The CLI also requests a short window title for this isolated session.
        # Count conversation requests independently, including unexpected drafts.
        user = next((m for m in reversed(body["messages"]) if m["role"] == "user"), {})
        content = user.get("content", "")
        make_title = "<tools-used-before-summary>" in str(content)
        if body.get("stream") and not make_title:
            self.server.calls.append(content)
        number = len(self.server.calls)
        text = self.server.reply if body.get("stream") and not make_title else "Local"
        data = {
            "type": "message",
            "id": f"msg_{number}",
            "model": body["model"],
            "role": "assistant",
            "content": [],
            "stop_reason": None,
            "stop_sequence": None,
            "usage": {"input_tokens": 10, "output_tokens": 1},
        }
        self.send_response(200)
        if not body.get("stream"):
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            data.update(
                content=[{"type": "text", "text": text}], stop_reason="end_turn"
            )
            self.wfile.write(json.dumps(data).encode())
            return
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()

        def emit(kind, **values):
            payload = json.dumps({"type": kind, **values})
            self.wfile.write(f"event: {kind}\ndata: {payload}\n\n".encode())
            self.wfile.flush()

        emit("message_start", message=data)
        emit("content_block_start", index=0, content_block={"type": "text", "text": ""})
        emit("content_block_delta", index=0, delta={"type": "text_delta", "text": text})
        emit("content_block_stop", index=0)
        emit(
            "message_delta",
            delta={"stop_reason": "end_turn", "stop_sequence": None},
            usage={"output_tokens": 76},
        )
        emit("message_stop")


def environment(home, cli, port):
    return {
        "HOME": str(home),
        "PATH": os.environ["PATH"],
        "LANG": "C.UTF-8",
        "CLAUDE_CONFIG_DIR": str(home / ".claude"),
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
        "DISABLE_TELEMETRY": "1",
        "DISABLE_AUTOUPDATER": "1",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
        "DISABLE_ERROR_REPORTING": "1",
        "CLAUDE_CODE_ENABLE_TELEMETRY": "0",
        "TNY_UI_BIN": str(cli),
        "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}",
        "ANTHROPIC_AUTH_TOKEN": "local-fixture",
        "HTTP_PROXY": "http://127.0.0.1:1",
        "HTTPS_PROXY": "http://127.0.0.1:1",
        "NO_PROXY": "127.0.0.1,localhost",
        "TMPDIR": str(home / "tmp"),
    }


@contextlib.contextmanager
def terminal(claude, cli, plugin, text):
    with tempfile.TemporaryDirectory(prefix="tny-cc-", dir="/tmp") as temp:
        home = pathlib.Path(temp)
        project = home / "project"
        config = home / ".claude"
        for path in [project, config, home / "tmp"]:
            path.mkdir()
        state = {
            "hasCompletedOnboarding": True,
            "lastOnboardingVersion": "2.1.355",
            "projects": {str(project): {"hasTrustDialogAccepted": True}},
        }
        (config / ".claude.json").write_text(json.dumps(state))
        (config / "settings.json").write_text(
            json.dumps(
                {
                    "autoUpdates": False,
                    "theme": "dark",
                    "fullscreen": True,
                    "showTurnDuration": False,
                }
            )
        )
        with ThreadingHTTPServer(("127.0.0.1", 0), Messages) as fixture:
            fixture.calls = []
            fixture.reply = text
            threading.Thread(target=fixture.serve_forever, daemon=True).start()
            env = environment(home, cli, fixture.server_port)
            view = Terminal(home, project, env)
            args = [
                str(claude),
                "--tools",
                "",
                "--strict-mcp-config",
                "--model",
                "sonnet",
            ]
            if plugin:
                args += ["--plugin-dir", str(plugin)]
            args += ["--", "Review this"]
            view.tmux("new-session", "-d", "-x", "100", "-y", "36", *args)
            view.tmux("set-window-option", "remain-on-exit", "on")
            pid = int(view.tmux("display-message", "-p", "#{pane_pid}"))
            try:
                yield view, fixture
            finally:
                # Wait for the CLI to finish its own session cleanup before
                # removing its temporary home. Never signal the caller's shell.
                if view.tmux("display-message", "-p", "#{pane_dead}").strip() == "0":
                    with contextlib.suppress(ProcessLookupError):
                        os.kill(pid, signal.SIGTERM)
                    deadline = time.monotonic() + 12
                    while time.monotonic() < deadline:
                        if (
                            view.tmux("display-message", "-p", "#{pane_dead}").strip()
                            == "1"
                        ):
                            break
                        time.sleep(0.2)
                subprocess.run(
                    ["tmux", "-S", home / "sock", "kill-server"],
                    check=False,
                    stderr=subprocess.DEVNULL,
                    **view.options,
                )
                fixture.shutdown()


def click(view, label, column=6):
    rows = view.screen().splitlines()
    row = next(i + 1 for i, line in enumerate(rows) if label in line)
    view.send(f"\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m")


def draft(view):
    return [row[2:] for row in view.screen().splitlines() if row.startswith("❯\xa0")][
        -1
    ]


def expect_draft(view, text):
    until = time.monotonic() + 10
    while time.monotonic() < until:
        if draft(view) == text:
            return
        time.sleep(0.1)
    assert draft(view) == text, view.screen()


def review(view):
    view.expect_all("Click controls", "Title: Last light", "After review.", timeout=60)
    view.expect_all(
        "Guide cover", "Image · Sunset over a lake", "[ ] Add photo credit", timeout=20
    )


def focus(view, mouse):
    if mouse:
        click(view, "Title: Last light", 15)
    else:
        view.tmux("send-keys", "C-x")
        time.sleep(0.2)
        view.tmux("send-keys", "Tab")
    view.expect("⏎ apply", 10)
    view.tmux("send-keys", "C-u")
    until = time.monotonic() + 10
    while "Title: Last light" in view.screen() and time.monotonic() < until:
        time.sleep(0.1)
    assert "Title: Last light" not in view.screen()


def again(view, prompt):
    view.tmux("send-keys", "Escape")
    time.sleep(0.25)
    view.tmux("send-keys", "C-u")
    time.sleep(0.2)
    view.send(prompt)
    expect_draft(view, prompt)
    view.tmux("send-keys", "Enter")


def live(claude, cli):
    with terminal(claude, cli, MOD, response()) as (view, fixture):
        for n, mouse in enumerate([True, False, True], 1):
            if n > 1:
                again(view, "Repeat " + str(n))
            review(view)
            view.send("Prior words")
            expect_draft(view, "Prior words")
            focus(view, mouse)
            burst = "Afterglow" + str(n)
            pasted = " café界"
            view.send(burst)
            view.expect("Title: " + burst, 10)
            view.send("\x1b[200~" + pasted + "\x1b[201~")
            title = burst + pasted
            view.expect("Title: " + title + "  ⏎ apply", 10)
            expect_draft(view, "Prior words")
            if mouse:
                view.size(86 if n == 1 else 91, 37)
                view.expect_all("Title: " + title, "[ ] Add photo credit", timeout=10)
                # Claude reflows the transcript and focus band separately.
                time.sleep(1.2)
                click(view, "[ ] Add photo credit")
                view.expect_all("[x] Add photo credit", "│ " + title, timeout=15)
                view.tmux("send-keys", "Tab")
                view.expect("› [ Submit ]", 12)
            else:
                view.tmux("send-keys", "Enter")
                view.expect("│ " + title, 10)
                time.sleep(0.7)
                view.tmux("send-keys", "Enter")
                view.expect("[x] Add photo credit", 10)
                view.tmux("send-keys", "Tab")
                time.sleep(0.25)
            view.tmux("send-keys", "Enter")
            expected = (
                f"Prior words · Reviewed · Title = {title} · Add photo credit = yes"
            )
            expect_draft(view, expected)
            view.expect("Added to draft", 12)
            assert len(fixture.calls) == n, fixture.calls
            print(f"Claude 2.1.355 exact {n}: {expected}")

        again(view, "Empty required")
        review(view)
        view.send("Keep me")
        expect_draft(view, "Keep me")
        focus(view, True)
        click(view, "[ Submit ]")
        view.expect("This field is required", 15)
        time.sleep(0.4)
        expect_draft(view, "Keep me")
        click(view, "[ Cancel ]", 22)
        view.expect("Cancelled", 12)
        expect_draft(view, "Keep me")
        assert len(fixture.calls) == 4

        fixture.reply = response() + "\n\n" + response()
        again(view, "Two identical forms")
        review(view)
        view.expect("Queued for review", 15)
        click(view, "[ Cancel ]", 22)
        view.expect("Next review", 15)
        click(view, "Next review")
        review(view)
        click(view, "[ Submit ]")
        expect_draft(view, "Reviewed · Title = Last light · Add photo credit = no")
        view.expect_all("Cancelled", "Added to draft", timeout=15)
        assert len(fixture.calls) == 5

        fixture.reply = response(
            COVER.replace('alt="Sunset over a lake"', 'onclick="x"')
        )
        again(view, "Show invalid")
        view.expect("onclick", 20)
        time.sleep(1)
        assert "Click controls" not in view.screen()
        assert "focus fields" not in view.screen()
        assert len(fixture.calls) == 6
        print(
            "Claude empty, cancel, repeated fences, invalid data and no auto-send passed"
        )

        proof = (ROOT / "crates/ui/examples/documents/print.tny.md").read_text()
        fixture.reply = response(proof)
        again(view, "Print options")
        view.expect_all("Click controls", "( ) Gloss", "Finish: Matte", timeout=30)
        click(view, "( ) Gloss", 8)
        view.expect_all("(●) Gloss", "Finish: Gloss", timeout=12)
        view.tmux("send-keys", "Tab")
        view.expect("› Copies", 12)
        view.tmux("send-keys", "Right")
        view.expect("Copies 4 [", 12)
        click(view, "[ ] Express delivery", 7)
        view.expect_all("Arrives tomorrow", "[x] Express delivery", timeout=12)
        time.sleep(0.4)
        click(view, "[ Review ]", 8)
        expect_draft(
            view, "Reviewed · Finish = Gloss · Copies = 4 · Express delivery = yes"
        )
        view.expect("Added to draft", 12)
        assert len(fixture.calls) == 7
        print("Claude choice, slider and conditional passed")

        fixture.reply = response()
        again(view, "Stop helper")
        review(view)
        parent = view.tmux("display-message", "-p", "#{pane_pid}").strip()
        children = []
        for line in subprocess.check_output(
            ["ps", "-eo", "pid,ppid,args"], text=True
        ).splitlines()[1:]:
            item = line.split(None, 2)
            if (
                len(item) == 3
                and item[1] == parent
                and item[2] == f"{cli} bridge --stdio"
            ):
                children.append(int(item[0]))
        assert len(children) == 1
        os.kill(children[0], signal.SIGTERM)
        time.sleep(0.3)
        click(view, "[ Submit ]")
        view.expect("Request a fresh form", 15)
        expect_draft(view, "")
        assert len(fixture.calls) == 8
        print("Claude helper loss stayed inactive")


def boundaries(claude, cli):
    header = "---\ntny: 1\n---\n"
    source = (
        header
        + "".join(f"- The list has an item at position {n}\n" for n in range(100))
        + "<text>UNIQUE TAIL 100</text>\n"
    )
    with terminal(claude, cli, MOD, response(source)) as (view, fixture):
        view.expect("\n  UNIQUE TAIL 100\n", 60)
        time.sleep(1.0)
        assert "UNIQUE TAIL 100" in view.screen()
        view.size(48, 28)
        time.sleep(1)
        view.expect_all("\n  UNIQUE TAIL 100\n", "After review.", timeout=15)
        view.size(100, 36)
        for label in ["/clear", "!echo"]:
            fixture.reply = response(
                header + f'<button action="submit">{label}</button>\n'
            )
            again(view, "Ask with button " + str(len(fixture.calls)))
            view.expect_all("Click controls", f"[ {label} ]", timeout=35)
            click(view, f"[ {label} ]")
            expect_draft(view, "Reviewed · " + label)
            view.expect("Added to draft", 15)
        assert len(fixture.calls) == 3
        print(
            "Claude long preview, narrow resize and literal command-looking labels passed"
        )

        fixture.reply = response(
            header
            + '<form id="edit">\n<input id="title" label="Title" value="Last light"/>\n<button action="submit">Submit</button>\n<button action="reset">Reset</button>\n</form>\n'
        )
        again(view, "Allow resetting a rejected edit")
        view.expect_all("Click controls", "Title: Last light", "[ Reset ]", timeout=30)
        focus(view, True)
        view.send("\x1b[200~" + "é" * 530 + "\x1b[201~")
        view.expect("é" * 12, 15)
        time.sleep(0.5)
        click(view, "[ Submit ]")
        view.expect("1024 bytes", 15)
        time.sleep(0.5)
        click(view, "[ Reset ]")
        view.expect("Title: Last light", 15)
        expect_draft(view, "")
        assert len(fixture.calls) == 4
        print("Claude reset after rejected edit passed")


def disabled(claude, cli):
    with terminal(claude, cli, None, response()) as (view, fixture):
        screen = view.expect_all("After review.", '<form id="cover">', timeout=60)
        assert "Click controls" not in screen and "focus fields" not in screen
        assert len(fixture.calls) == 1, str(fixture.calls)[:1800]
        print("Plugin disabled leaves ordinary source")


def probe(claude, cli):
    with terminal(claude, cli, ROOT / "tests/ui_claude_probe", response()) as (
        view,
        fixture,
    ):
        view.expect("Click for probe", 60)
        click(view, "Click for probe")
        view.expect("Probe field []", 10)
        view.send("A")
        view.expect("Probe field [A]", 10)
        view.send("fterglow")
        time.sleep(0.6)
        view.send("\x1b[200~café界\x1b[201~")
        expect_draft(view, "café界")
        line = next(
            line for line in view.screen().splitlines() if "Probe field [" in line
        )
        received = line.split("[")[1].split("]")[0]
        assert received != "Afterglowcafé界", "Recheck the pinned Client limitations"
        assert len(fixture.calls) == 1
        print(
            f"Unsupported Client probe reproduced, field {received!r}, composer {draft(view)!r}"
        )


def plugin(claude, cli):
    with tempfile.TemporaryDirectory(prefix="tny-mod-") as tmp:
        home = pathlib.Path(tmp)
        (home / "tmp").mkdir()
        env = environment(home, cli, 1)
        version = subprocess.check_output(
            [claude, "--version"], cwd=home, env=env, text=True, timeout=45
        )
        assert version.split()[0] == "2.1.355", version
        for command in ["validate", "test"]:
            subprocess.run(
                [claude, "plugin", command, MOD],
                cwd=home,
                env=env,
                check=True,
                timeout=100,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("claude", type=pathlib.Path)
    parser.add_argument("cli", type=pathlib.Path)
    parser.add_argument(
        "--only", choices=["live", "disabled", "plugin", "probe", "boundaries"]
    )
    args = parser.parse_args()
    claude, cli = args.claude.resolve(strict=True), args.cli.resolve(strict=True)
    if args.only in (None, "plugin"):
        plugin(claude, cli)
    if args.only in (None, "probe"):
        probe(claude, cli)
    if args.only in (None, "live"):
        live(claude, cli)
    if args.only in (None, "boundaries"):
        boundaries(claude, cli)
    if args.only in (None, "disabled"):
        disabled(claude, cli)
