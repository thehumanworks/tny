"""User-initiated editor review in isolated Codex and Claude Code terminals."""

import argparse
import json
import os
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from terminal import Terminal
from ui_codex import codex

THIS = Path(__file__).resolve()
ROOT = THIS.parents[1]
SCRIPT = ROOT / "integrations/handoff/tny-review"
DOCS = ROOT / "crates/ui/examples/documents"


def launcher(ui):
    return [
        str(SCRIPT),
        "--ui",
        str(ui),
        "--bind",
        f"cover={DOCS / 'cover.tny.md'}",
        "--asset",
        f"lake={DOCS / 'lake.png'}",
        "--",
    ]


def fixture(home):
    expected = home / "draft with spaces"
    original = b"Earlier work\r\n\r\nreview cover\r\n"
    env = dict(os.environ, DRAFT=str(expected))
    tool = Path(env["VISUAL"])
    (home / "scope").write_text(env["TNY_REVIEW_ACTIVE"])
    assert tool.is_file() and tool.parent == Path(env["TNY_REVIEW_ACTIVE"])
    for mode, code in [
        ("cancel", 0),
        ("malformed", 1),
        ("conflict", 1),
        ("fail", 7),
        ("submit", 0),
    ]:
        expected.write_bytes(original)
        expected.chmod(0o640)
        before = expected.stat()
        out = subprocess.run(
            [tool, expected],
            env=dict(env, MODE=mode),
            capture_output=True,
            timeout=8,
            check=False,
        )
        assert out.returncode == code, (mode, out.stderr)
        assert not out.stdout and b"\x1b" not in out.stderr
        after = expected.stat()
        if mode == "submit":
            assert (
                expected.read_bytes()
                == "Earlier work\r\n\r\nReviewed cover · /quit\r\n".encode()
            )
            assert before.st_ino != after.st_ino and after.st_mode == before.st_mode
        else:
            assert expected.read_bytes() == (
                b"concurrent" if mode == "conflict" else original
            )
            assert before.st_ino == after.st_ino
        assert not list(home.glob(".tny-review-*"))
    for argv, content in [
        ([str(expected)], b"review ../../other"),
        (["--custom", "with spaces", str(expected)], b"review cover"),
        ([str(expected)], b"ordinary\nreview unknown\n"),
        ([str(expected)], b"review cover\nsomething else"),
    ]:
        expected.write_bytes(content)
        result = subprocess.run([tool, *argv], env=env, timeout=5, check=False)
        assert result.returncode == 23
        assert json.loads((home / "delegated").read_text()) == ["--wait", "A B", *argv]
        assert expected.read_bytes() == content
    assert (
        subprocess.run(
            [SCRIPT, "--", "false"], capture_output=True, check=False
        ).returncode
        != 0
    )


def interrupts(home, fake, env):
    program = """
import os, pathlib, signal, sys, time
mode = sys.argv[1]
def on_interrupt(*_):
    with open("received","a") as stream: stream.write("once\\n")
signal.signal(signal.SIGINT, {"slow":on_interrupt,"ignore":signal.SIG_IGN,"default":signal.SIG_DFL}[mode])
pathlib.Path("ready").write_text(os.environ["TNY_REVIEW_ACTIVE"])
if mode == "ignore":
    while not pathlib.Path("finish").exists():time.sleep(0.02)
    sys.exit(17)
while not pathlib.Path("received").exists():signal.pause()
time.sleep(4)
"""
    for mode, expected in [("slow", 0), ("ignore", 17), ("default", 130)]:
        ready = home / "ready"
        proc = subprocess.Popen(
            [*launcher(fake), sys.executable, "-c", program, mode],
            start_new_session=True,
            env=env,
            cwd=home,
        )
        try:
            deadline = time.monotonic() + 10
            while (
                not ready.exists() or not ready.read_bytes()
            ) and time.monotonic() < deadline:
                time.sleep(0.02)
            scope = Path(ready.read_text())
            os.killpg(proc.pid, signal.SIGINT)
            if mode == "ignore":
                time.sleep(0.2)
                assert proc.poll() is None
                (home / "finish").touch()
            code = proc.wait(timeout=10)
            assert code == expected, (mode, code)
            if mode == "slow":
                assert (home / "received").read_text() == "once\n"
            assert not scope.exists()
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGKILL)
                proc.wait()
            ready.unlink(missing_ok=True)
            (home / "received").unlink(missing_ok=True)


def simulated(home):
    fake = home / "tny-ui"
    fake.write_text("""#!/usr/bin/env python3
import os,sys,json,pathlib
if sys.argv[1]=='check': sys.exit(0)
assert sys.argv[1]=='view' and 'TNY_REVIEW_ACTIVE' not in os.environ
mode=os.environ['MODE']
if mode=='malformed': print('not JSON');sys.exit()
if mode=='cancel': print(json.dumps({'status':'cancelled'}));sys.exit()
if mode=='conflict': pathlib.Path(os.environ['DRAFT']).write_bytes(b'concurrent')
if mode=='fail':sys.exit(7)
print(json.dumps({'status':'submitted','draft':'/quit'}))
""")
    fake.chmod(0o700)
    visual = shlex.join([sys.executable, str(THIS), "--record", "--wait", "A B"])
    env = {"HOME": str(home), "PATH": os.environ["PATH"], "VISUAL": visual}
    interrupts(home, fake, env)
    subprocess.run(
        [*launcher(fake), sys.executable, THIS, "--fixture"],
        env=env,
        cwd=home,
        check=True,
    )
    assert not Path((home / "scope").read_text()).exists()
    # VISUAL is a command string. Exercise the same editor through a quoted
    # alias even when the checkout happens to have a simple path.
    alias = home / "reviewer's editor 界"
    alias.symlink_to(SCRIPT)
    for editor in (SCRIPT, alias):
        loop = subprocess.run(
            [*launcher(fake), "true"],
            env={**env, "VISUAL": shlex.quote(str(editor))},
            capture_output=True,
            check=False,
        )
        assert loop.returncode != 0 and b"recursive" in loop.stderr
    for sig in (signal.SIGHUP, signal.SIGTERM):
        ready = home / "ready"
        wait = "import os,pathlib,signal;pathlib.Path('ready').write_text(os.environ['TNY_REVIEW_ACTIVE']);signal.pause()"
        proc = subprocess.Popen(
            [*launcher(fake), sys.executable, "-c", wait], env=env, cwd=home
        )
        try:
            deadline = time.monotonic() + 8
            while (
                not ready.exists() or not ready.read_bytes()
            ) and time.monotonic() < deadline:
                time.sleep(0.02)
            assert ready.exists()
            scope = Path(ready.read_text())
            assert scope.is_dir()
            proc.send_signal(sig)
            assert proc.wait(timeout=6) == 128 + sig
            assert not scope.exists()
            ready.unlink()
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    print(
        "Editor simulation passed argv, exit status, ordinary edits, conflict, failed write, cancellation and cleanup"
    )


class Offline(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        if self.path.split("?")[0].endswith("/messages"):
            self.server.calls.append(self.path)
        self.send_error(404)


@contextmanager
def claude(binary, ui, visual):
    with (
        tempfile.TemporaryDirectory(dir="/tmp") as directory,
        ThreadingHTTPServer(("127.0.0.1", 0), Offline) as server,
    ):
        home = Path(directory)
        project = home / "project"
        config = home / ".claude"
        for path in (project, config, home / "tmp"):
            path.mkdir()
        server.calls = []
        port = server.server_port
        env = {
            "HOME": str(home),
            "CLAUDE_CONFIG_DIR": str(config),
            "PATH": os.environ["PATH"],
            "LANG": "C.UTF-8",
            "TMPDIR": str(home / "tmp"),
            "SHELL": "/bin/sh",
            "TERM": "xterm-256color",
            "COLORTERM": "truecolor",
            "VISUAL": visual,
            "DISABLE_TELEMETRY": "1",
            "DISABLE_AUTOUPDATER": "1",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
            "DISABLE_ERROR_REPORTING": "1",
            "CLAUDE_CODE_ENABLE_TELEMETRY": "0",
            "ANTHROPIC_AUTH_TOKEN": "local-only",
            "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}",
            "HTTP_PROXY": "http://127.0.0.1:1",
            "HTTPS_PROXY": "http://127.0.0.1:1",
            "NO_PROXY": "127.0.0.1,localhost",
        }
        version = subprocess.check_output(
            [binary, "--version"], env=env, cwd=project, text=True, timeout=15
        )
        assert "2.1.355" in version
        state = {
            "hasCompletedOnboarding": True,
            "lastOnboardingVersion": "2.1.355",
            "projects": {str(project): {"hasTrustDialogAccepted": True}},
        }
        (config / ".claude.json").write_text(json.dumps(state))
        (config / "settings.json").write_text(
            json.dumps({"autoUpdates": False, "theme": "dark", "fullscreen": True})
        )
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        view = Terminal(home, project, env)
        try:
            view.tmux(
                "new-session",
                "-d",
                "-x",
                "106",
                "-y",
                "38",
                *launcher(ui),
                binary,
                "--tools",
                "",
                "--strict-mcp-config",
                "--model",
                "sonnet",
            )
            yield view, server
        finally:
            subprocess.run(
                ["tmux", "-S", home / "sock", "kill-server"],
                check=False,
                stderr=subprocess.DEVNULL,
                **view.options,
            )
            server.shutdown()
            worker.join(3)


def exercise(name, manager, captures):
    with manager as (view, server):

        def capture(key):
            if captures:
                captures.mkdir(parents=True, exist_ok=True)
                (captures / f"{name}-editor-{key}.txt").write_text(view.screen())

        def start(text):
            view.send(text)
            view.expect(text)
            # Both clients intentionally defer processing large bursts.
            time.sleep(1.1)
            view.tmux("send-keys", "C-g")

        try:
            # The Codex splash accepts typed characters before it enables
            # the editor shortcut. Wait for the loaded model footer.
            view.expect("gpt-5.4 default" if name == "codex" else "Claude Code", 30)
            start("review cover")
            view.expect_all("Guide cover", "Last light", "Submit", timeout=30)
            capture("active")
            view.send("!")
            view.expect("Last light!")
            view.tmux("send-keys", "Tab", "Space", "Tab", "Enter")
            view.expect_all(
                "Reviewed cover", "Last light!", "Add photo credit = yes", timeout=12
            )
            capture("draft")
            view.tmux("send-keys", "C-e", "C-u")
            start("review cover")
            view.expect_all("Guide cover", "Submit", timeout=12)
            view.tmux("send-keys", "Escape")
            view.expect("review cover", 12)
            capture("cancel")
            view.tmux("send-keys", "C-e", "C-u")
            start("ordinary edit")
            view.expect("Edited normally", 12)
            capture("delegate")
            assert len(server.calls) == 0, server.calls
            print(
                f"{name} Ctrl+G review, unsent draft, cancellation, ordinary editor, zero model requests",
                flush=True,
            )
            view.tmux("send-keys", "C-c", "C-c")
        except Exception:
            capture("failed")
            raise


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("ui", type=Path)
    parser.add_argument("--codex", default=shutil.which("codex"))
    parser.add_argument("--claude", default=shutil.which("claude"))
    parser.add_argument("--captures", type=Path)
    args = parser.parse_args()
    ui = args.ui.resolve()
    with tempfile.TemporaryDirectory() as temp:
        simulated(Path(temp))
    visual = shlex.join([sys.executable, str(THIS), "--normal"])
    exercise(
        "codex",
        codex(args.codex, ui, visual=visual, launcher=launcher(ui)),
        args.captures,
    )
    exercise("claude", claude(args.claude, ui, visual), args.captures)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--record"]:
        assert "TNY_REVIEW_ACTIVE" not in os.environ
        assert "--record" in os.environ.get("VISUAL", "")
        (Path.home() / "delegated").write_text(json.dumps(sys.argv[2:]))
        sys.exit(23)
    elif sys.argv[1:2] == ["--fixture"]:
        fixture(Path.home())
    elif sys.argv[1:2] == ["--normal"]:
        Path(sys.argv[-1]).write_text("Edited normally")
    else:
        main()
