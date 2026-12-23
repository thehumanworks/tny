"""A release cannot inherit stale, failed or missing evidence."""

import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import ui_package as package
import ui_release as release


class Release(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        destination = patch.object(release, "REPORT", self.root)
        destination.start()
        self.addCleanup(destination.stop)
        self.id = {"base": "a", "diff": "b", "versions": {"rustc": "1.94.1"}}
        self.log = self.root / "ui-fast.log"
        self.log.write_text("passed")
        self.first = {
            "gate": "ui-fast",
            "state": "passed",
            "exit": 0,
            "evidence": release.sha(self.log),
        }
        self.record = {"candidate": self.id, "checks": [self.first]}

    def test_after_interruption_retry_pending_or_failed_step(self):
        self.assertEqual(release.resume(self.record, self.id), 1)
        for state, status in [("pending", None), ("failed", 1), ("passed", 1)]:
            self.record["checks"] = [
                self.first,
                {"gate": "quality", "state": state, "exit": status},
            ]
            self.assertEqual(release.resume(self.record, self.id), 1)

    def test_never_reuse_for_changed_inputs_or_a_version_bump(self):
        for key in ["base", "diff", "versions"]:
            with self.assertRaisesRegex(ValueError, "Stale"):
                release.resume(self.record, {**self.id, key: "changed"})
        with (
            patch.object(release, "snapshot", return_value=("a", "changed")),
            self.assertRaisesRegex(ValueError, "changed"),
        ):
            release.current(self.id)

    def test_reject_missing_or_changed_log_and_injected_order(self):
        self.log.write_text("different")
        with self.assertRaisesRegex(ValueError, "evidence"):
            release.resume(self.record, self.id)
        self.log.unlink()
        with self.assertRaisesRegex(ValueError, "evidence"):
            release.resume(self.record, self.id)
        self.first["gate"] = "ui-package-check"
        with self.assertRaisesRegex(ValueError, "steps"):
            release.resume(self.record, self.id)

    def test_child_gates_cannot_inherit_flags_that_skip_checks(self):
        unsafe = {
            "MAKEFLAGS": "-i",
            "MFLAGS": "-n",
            "GNUMAKEFLAGS": "-n",
            "MAKEFILES": "override.mk",
            "PYTHONOPTIMIZE": "2",
        }
        settings = {"NIX_CONFIG": "cores = 2", "CARGO_NET_OFFLINE": "true"}
        with (
            patch.dict(os.environ, {**unsafe, **settings}),
            patch.object(release, "stage_flake"),
            patch.object(release.subprocess, "Popen") as start,
        ):
            child = start.return_value.__enter__.return_value
            child.stdout = ()
            child.wait.return_value = 7
            for gate in ("quality", "flake"):
                self.assertEqual(release.execute(gate, self.root), 7)
                env = start.call_args.kwargs.get("env", os.environ)
                self.assertFalse(unsafe.keys() & env.keys())
                self.assertLessEqual(settings.items(), env.items())

    def test_fresh_publish_target_requires_every_generated_copy(self):
        archive = self.root / "tny-ui-1.1.1.crate"
        archive.write_bytes(b"inspected")
        expected = release.sha(archive)

        def attempt(contents, *, change_original=False):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)

                def simulate(*cmd, target):
                    self.assertEqual(cmd, ("cargo", "publish", "--dry-run", "--locked"))
                    self.assertEqual(target.parent, root)
                    self.assertEqual(list(target.iterdir()), [])
                    for folder, data in zip(("tmp-crate", "tmp-registry"), contents):
                        copy = target / "package" / folder / archive.name
                        copy.parent.mkdir(parents=True)
                        copy.write_bytes(data)
                    if change_original:
                        archive.write_bytes(b"changed")

                return package.dry_run(simulate, ["--locked"], root, archive, expected)

        with self.assertRaisesRegex(ValueError, "No dry-run archives"):
            attempt([])
        with self.assertRaisesRegex(ValueError, "Invalid dry-run archive"):
            attempt([b"inspected", b"other"])
        self.assertEqual(
            attempt([b"inspected", b"inspected"]),
            {
                f"package/{folder}/{archive.name}": expected
                for folder in ["tmp-crate", "tmp-registry"]
            },
        )
        with self.assertRaisesRegex(ValueError, "Inspected archive changed"):
            attempt([b"inspected"], change_original=True)

    def test_resume_rejects_missing_or_mismatched_dry_run_hashes(self):
        archive = self.root / "tny-ui-1.1.1.crate"
        archive.write_bytes(b"inspected")
        digest = release.sha(archive)
        receipt = {
            "archive": archive.name,
            "sha256": digest,
            "published": False,
            "dry_run": "passed",
        }
        copy = f"package/tmp-crate/{archive.name}"
        with (
            patch.object(release, "PACKAGE_REPORT", self.root),
            patch.object(release, "GATES", ("ui-fast",)),
        ):
            for copies in [
                None,
                {},
                {copy: "different"},
                {"../old.crate": digest},
                {copy: digest},
            ]:
                receipt["dry_run_archives"] = copies
                (self.root / "receipt.json").write_text(json.dumps(receipt))
                self.record["artifact"] = receipt
                if copies == {copy: digest}:
                    self.assertEqual(release.resume(self.record, self.id), 1)
                else:
                    with self.assertRaises(ValueError):
                        release.resume(self.record, self.id)


if __name__ == "__main__":
    unittest.main()
