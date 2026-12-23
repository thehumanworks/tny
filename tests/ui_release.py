"""Run the pre-publication checks against one source tree and record every gate."""

import argparse
import fcntl
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from ui_checkpoint import git, snapshot, write
from ui_package import REPORT as PACKAGE_REPORT
from ui_package import verify_dry_run_archives

REPORT = Path(".cache/ui/release")
RECEIPT = REPORT / "checks.json"
GATES = (
    "ui-fast",
    "quality",
    "ui-cross",
    "ui-host-check",
    "ui-emulators",
    "ui-bench",
    "flake",
    "ui-package-check",
)


def sha(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def identity():
    base, diff = snapshot(["."])
    # Refuse to resume after a checkout, compiler, cross-toolchain or
    # host change. Host package versions and fixture locks are in the diff.
    browser = os.environ.get("CHROMIUM_BIN") or shutil.which("chromium")
    emulators = ("xvfb-run", "xdotool", "kitty", "xterm", "import")
    if not browser or any(not shutil.which(tool) for tool in emulators):
        raise ValueError("Use nix develop .#ui for the browser and emulator checks.")
    cross = Path(os.environ.get("UI_CROSS_BIN", ""))
    rust = str(cross / "rustc") if os.environ.get("UI_CROSS_BIN") else "rustc"
    versions = {}
    for tool, argv in [
        ("cargo", ["cargo", "--version"]),
        ("rustc", ["rustc", "-Vv"]),
        ("cross", [rust, "-Vv"]),
        ("nix", ["nix", "--version"]),
        ("tmux", ["tmux", "-V"]),
        ("node", ["node", "--version"]),
        ("browser", [browser, "--version"]),
        ("kitty", ["kitty", "--version"]),
        ("xterm", ["xterm", "-version"]),
    ]:
        versions[tool] = subprocess.check_output(argv, text=True, timeout=30).strip()
    versions["python"] = platform.python_version()
    return {
        "base": base,
        "diff": diff,
        "system": platform.system(),
        "arch": platform.machine(),
        "versions": versions,
    }


def current(candidate):
    if snapshot(["."]) != (candidate["base"], candidate["diff"]):
        raise ValueError(
            "Release inputs changed. Inspect the diff and start a fresh make ui-release."
        )


def resume(record, candidate):
    if record.get("candidate") != candidate:
        raise ValueError(
            "Stale release candidate. Review changes and restart make ui-release."
        )
    checked = record["checks"]
    if not isinstance(checked, list) or len(checked) > len(GATES):
        raise ValueError("Invalid gate record")
    for index, entry in enumerate(checked):
        gate = GATES[index]
        if entry.get("gate") != gate:
            raise ValueError("Release steps have changed")
        if entry.get("state") != "passed" or entry.get("exit") != 0:
            return index
        log = REPORT / (gate + ".log")
        if not log.is_file() or sha(log) != entry.get("evidence"):
            raise ValueError(f"Missing or changed evidence for {gate}")
    if len(checked) == len(GATES) and record.get("artifact") != package():
        raise ValueError("Package does not match the release record")
    return len(checked)


def stage_flake(dest):
    # Git flakes silently omit new, untracked sources. Copy exactly the
    # tracked and unignored worktree, including newly added examples.
    files = git("ls-files", "-coz", "--exclude-standard").split(b"\0")
    for entry in files:
        if not entry:
            continue
        src = Path(os.fsdecode(entry))
        dst = dest / src
        if not src.exists() and not src.is_symlink():
            continue
        dst.parent.mkdir(parents=True, exist_ok=True)
        if src.is_symlink():
            dst.symlink_to(os.readlink(src))
        else:
            shutil.copy2(src, dst)


def package():
    path = PACKAGE_REPORT
    result = json.loads((path / "receipt.json").read_text())
    name = result["archive"]
    if (
        result.get("published") is not False
        or result.get("dry_run") != "passed"
        or Path(name).name != name
        or sha(path / name) != result["sha256"]
    ):
        raise ValueError("Package is missing, changed, or not confirmed by the dry run")
    verify_dry_run_archives(result.get("dry_run_archives"), result["sha256"])
    return result


def execute(gate, folder):
    if gate == "flake":
        stage_flake(folder)
        cmd = ["nix", "flake", "check", "--no-update-lock-file", "-L", f"path:{folder}"]
    else:
        cmd = ["make", gate]
    env = os.environ.copy()
    for key in ("MAKEFLAGS", "MFLAGS", "GNUMAKEFLAGS", "MAKEFILES", "PYTHONOPTIMIZE"):
        env.pop(key, None)
    log = REPORT / (gate + ".log")
    with (
        log.open("wb") as output,
        subprocess.Popen(
            cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env
        ) as child,
    ):
        for line in child.stdout:
            output.write(line)
            sys.stdout.buffer.write(line)
            sys.stdout.buffer.flush()
        return child.wait()


def run(restart):
    candidate = identity()
    if restart:
        record = {"candidate": candidate, "checks": []}
        start = 0
    else:
        record = json.loads(RECEIPT.read_text())
        start = resume(record, candidate)
        record["checks"] = record["checks"][:start]
    record.pop("artifact", None)
    record["ready"] = False
    write(RECEIPT, record)
    for gate in GATES[start:]:
        current(candidate)
        print(f"\n== {gate} ==", flush=True)
        entry = {"gate": gate, "state": "pending", "exit": None}
        record["checks"].append(entry)
        write(RECEIPT, record)
        began = time.monotonic()
        with tempfile.TemporaryDirectory(prefix="tny-gate-") as work:
            status = execute(gate, Path(work))
        entry.update(
            exit=status,
            elapsed_s=round(time.monotonic() - began, 2),
            evidence=sha(REPORT / (gate + ".log")),
        )
        current(candidate)
        entry["state"] = "passed" if status == 0 else "failed"
        write(RECEIPT, record)
        if status != 0:
            raise SystemExit(f"Stopped at {gate}. See {REPORT}/{gate}.log")
    if identity() != candidate:
        raise ValueError("Release inputs changed during verification")
    record.update(artifact=package(), ready=True)
    write(RECEIPT, record)
    print(f"Release checks complete. See {RECEIPT}. No publication took place.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--resume", action="store_true")
    args = parser.parse_args()
    if git("rev-parse", "--show-prefix").strip():
        parser.error("run from the repository root")
    REPORT.mkdir(exist_ok=True, parents=True)
    with (REPORT / "lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            parser.error("another release check is in progress")
        run(not args.resume)
