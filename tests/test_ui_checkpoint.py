"""Exercise checkpoints against a real, disposable Git worktree."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

CLI = Path(__file__).with_name("ui_checkpoint.py").resolve()


class Checkpoint(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.git("init", "-q")
        self.fixture = self.root / "fixture"
        self.fixture.mkdir()
        self.tracked = self.fixture / "data"
        self.tracked.write_text("ready")
        self.git("add", "fixture")
        self.git("commit", "-qm", "base")
        self.file = self.root / ".cache/ui/THE-5.json"

    def git(self, *args):
        subprocess.run(
            ["git", "-c", "user.name=Test", "-c", "user.email=test@invalid", *args],
            cwd=self.root,
            check=True,
        )

    def cli(self, action, *args, status=0):
        result = subprocess.run(
            [sys.executable, CLI, action, "THE-5", *args],
            cwd=self.root,
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(result.returncode, status, result.stderr + result.stdout)
        return result

    def save(self, *check, status=0):
        self.cli(
            "save",
            "--objective",
            "Verify fixture",
            "--scope",
            "fixture",
            "--next",
            "touch never",
            "--evidence",
            "offline",
            "--check",
            *check,
            status=status,
        )
        return json.loads(self.file.read_bytes())

    def test_resume_is_read_only_and_never_repeats_a_check(self):
        self.save(sys.executable, "-c", "open('once', 'x').close()")
        before = self.file.stat()
        for _ in range(2):
            record = json.loads(self.cli("resume").stdout)
            self.assertEqual(record["next"], "touch never")
            self.assertEqual(record["evidence"], ["offline"])
        self.assertFalse((self.root / "never").exists())
        self.assertEqual(self.file.stat().st_mtime_ns, before.st_mtime_ns)
        self.assertEqual(self.file.stat().st_ino, before.st_ino)

    def test_scope_detects_content_staging_and_new_base(self):
        new = self.fixture / "new item"
        new.write_text("A")
        self.save(sys.executable, "-c", "pass")
        new.write_text("B")
        self.assertIn("diff", self.cli("resume", status=2).stderr)
        new.write_text("A")
        self.tracked.write_text("changed")
        self.cli("resume", status=2)
        self.git("add", "fixture/data")
        self.tracked.write_text("ready")
        self.cli("resume", status=2)
        self.git("restore", "--staged", "fixture/data")
        self.cli("resume")
        self.git("commit", "--allow-empty", "-qm", "new base")
        self.assertIn("base", self.cli("resume", status=2).stderr)

    def test_failure_missing_tool_and_interruption_stay_incomplete(self):
        self.save(sys.executable, "-c", "pass")
        self.save("missing-command-the-5", status=1)
        self.assertIn("missing-command", self.cli("resume", status=1).stdout)
        bad = (
            "from pathlib import Path; assert Path('fixture/data').read_text() == 'ok'"
        )
        record = self.save(sys.executable, "-c", bad, status=1)
        self.assertEqual(record["check"]["exit"], 1)
        self.cli("resume", status=1)
        interrupt = "import os,signal; os.kill(os.getppid(), signal.SIGINT)"
        self.save(sys.executable, "-c", interrupt, status=130)
        self.assertIn("pending", self.cli("resume", status=1).stdout)

    def test_interrupted_replace_keeps_previous_file(self):
        import ui_checkpoint

        record = self.save(sys.executable, "-c", "pass")
        with (
            patch.object(os, "replace", side_effect=KeyboardInterrupt),
            self.assertRaises(KeyboardInterrupt),
        ):
            ui_checkpoint.write(self.file, {"partial": True})
        self.assertEqual(json.loads(self.file.read_bytes()), record)
        self.assertEqual(list(self.file.parent.iterdir()), [self.file])
        self.file.write_text("{")
        self.cli("resume", status=2)

    def test_pending_and_changed_during_check(self):
        options = ["--dir", "notes", "--objective", "Verify", "--next", "pwd"]
        self.cli("save", *options, "--scope", "../outside", status=2)
        self.cli("save", *options, "--scope", "fixture", status=1)
        self.cli("resume", "--dir", "notes", status=1)
        self.assertFalse(self.file.exists())
        self.save(sys.executable, "-c", "open('fixture/new', 'w').close()", status=2)
        self.cli("resume", status=2)


if __name__ == "__main__":
    unittest.main()
