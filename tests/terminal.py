"""Read actual terminal cells and check exit status and restored line discipline."""

import contextlib
import os
import pathlib
import shlex
import subprocess
import tempfile
import time


def point(row, col, button=0, release=False):
    return f"\x1b[<{button};{col};{row}{'m' if release else 'M'}"


def tap(view, label, col=3):
    row = next(i + 1 for i, line in enumerate(view.splitlines()) if label in line)
    return point(row, col) + point(row, col, release=True)


class Terminal:
    def __init__(self, root, cwd, env):
        self.options = {"env": env, "cwd": cwd, "timeout": 10, "text": True}
        self.root = root

    def tmux(self, *args):
        return subprocess.check_output(
            ["tmux", "-u", "-f", "/dev/null", "-S", self.root / "sock", *args],
            **self.options,
        )

    def send(self, text):
        self.tmux("send-keys", "-l", "--", text)

    def size(self, cols, rows):
        self.tmux("resize-window", "-x", str(cols), "-y", str(rows))

    def screen(self):
        return self.tmux("capture-pane", "-p")

    def expect(self, text, timeout=6):
        return self.expect_all(text, timeout=timeout)

    def expect_all(self, *texts, timeout=6):
        """Require every expected row in a single capture, even during a redraw."""
        limit = time.monotonic() + timeout
        while time.monotonic() < limit:
            screen = self.screen()
            missing = [text for text in texts if text not in screen]
            if not missing:
                return screen
            time.sleep(0.02)
        raise AssertionError(f"missing {missing!r}\n{screen}")

    def finished(self, number):
        self.expect(f"FINISHED-{number}", 20)
        self.expect("@ files")


@contextlib.contextmanager
def terminal(
    binary, cwd, env, *args, cols=100, rows=22, ready="@ files", quit_keys="\x03/quit\r"
):
    with tempfile.TemporaryDirectory(prefix="tny-pty-", dir="/tmp") as tmp:
        root = pathlib.Path(tmp)
        t = Terminal(root, cwd, env)
        script = """
        trap : INT
        before=$(stty -g)
        "$@"
        code=$?
        after=$(stty -g)
        if test "$after" != "$before"; then
            echo "terminal settings changed from $before to $after" > "$0"/status
        else
            echo "$code" > "$0"/status
        fi
        """
        t.tmux(
            "new-session",
            "-d",
            "-x",
            str(cols),
            "-y",
            str(rows),
            "/bin/sh",
            "-c",
            script,
            root,
            *shlex.split(os.environ.get("TNY_MEMCHECK", "")),
            str(binary),
            *map(str, args),
        )
        try:
            t.expect(ready, 12)
            yield t
            t.send(quit_keys)
            limit = time.monotonic() + 10
            status = root / "status"
            # A shell redirection creates the file before echo has written
            # the exit code. Read only a complete line.
            while time.monotonic() < limit:
                if status.exists() and status.read_bytes().endswith(b"\n"):
                    break
                time.sleep(0.02)
            assert status.exists(), t.screen()
            assert status.read_text().strip() == "0", status.read_text()
        finally:
            subprocess.run(
                ["tmux", "-S", root / "sock", "kill-server"],
                stderr=subprocess.DEVNULL,
                check=False,
                **t.options,
            )
