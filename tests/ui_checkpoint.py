"""Save one offline check or inspect its result without executing stored text."""

import argparse
import hashlib
import json
import os
import re
import stat
import subprocess
import sys
import tempfile
from pathlib import Path


def git(*args):
    return subprocess.check_output(["git", "--literal-pathspecs", *args])


def nonempty(value):
    return isinstance(value, str) and value.strip()


def snapshot(scope):
    if not isinstance(scope, list) or not scope:
        raise ValueError("missing scope")
    for name in scope:
        if not nonempty(name) or Path(name).is_absolute() or ".." in Path(name).parts:
            raise ValueError("scope must contain repository-relative paths")
    base = git("rev-parse", "HEAD").decode().strip()
    digest = hashlib.sha256(json.dumps(scope).encode())
    # Distinguish index changes even when the working copy matches HEAD.
    for flags in [("--cached", base), ()]:
        delta = git(
            "diff",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            *flags,
            "--",
            *scope,
        )
        digest.update(hashlib.sha256(delta).digest())
    others = git("ls-files", "-z", "--others", "--exclude-standard", "--", *scope)
    for name in sorted(others.split(b"\0")[:-1]):
        mode = os.lstat(name).st_mode
        digest.update(name + b"\0" + mode.to_bytes(4, "big"))
        if stat.S_ISLNK(mode):
            content = hashlib.sha256(os.readlink(name))
        elif stat.S_ISREG(mode):
            with open(name, "rb") as source:
                content = hashlib.file_digest(source, "sha256")
        else:
            raise ValueError("unsupported file in checkpoint scope")
        digest.update(content.digest())
    return base, digest.hexdigest()


def write(path, record):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        try:
            tmp.write((json.dumps(record, indent=2) + "\n").encode())
            tmp.flush()
            os.fsync(tmp.fileno())
            os.replace(tmp.name, path)
        finally:
            Path(tmp.name).unlink(missing_ok=True)
    parent = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(parent)
    finally:
        os.close(parent)


def verify(record, ticket):
    check = record["check"]
    if not (
        record["ticket"] == ticket
        and nonempty(record["objective"])
        and nonempty(record["next"])
        and isinstance(record["evidence"], list)
        and all(map(nonempty, record["evidence"]))
        and isinstance(check["argv"], list)
        and all(isinstance(arg, str) for arg in check["argv"])
        and check["status"] in ("pending", "failed", "passed")
        and (check["exit"] is None or type(check["exit"]) is int)
    ):
        raise ValueError("invalid checkpoint")
    base, diff = snapshot(record["scope"])
    if base != record["base"]:
        raise ValueError("stale checkpoint base")
    if diff != record["diff"]:
        raise ValueError("stale checkpoint diff")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    save = actions.add_parser("save")
    for command in (save, actions.add_parser("resume")):
        command.add_argument("ticket")
        command.add_argument("--dir", type=Path, default=Path(".cache/ui"))
    save.add_argument("--objective", required=True)
    save.add_argument("--scope", nargs="+", required=True)
    save.add_argument("--next", required=True)
    save.add_argument("--evidence", action="append", default=[])
    save.add_argument("--check", nargs=argparse.REMAINDER, default=[])
    args = parser.parse_args()
    if not re.fullmatch(r"[A-Z][A-Z0-9]*-[1-9][0-9]*", args.ticket):
        parser.error("expected a ticket like THE-5")
    if git("rev-parse", "--show-prefix").strip():
        parser.error("run from the repository root")
    path = args.dir / f"{args.ticket}.json"
    if args.action == "save":
        if not all(map(nonempty, [args.objective, args.next, *args.evidence])):
            parser.error("empty objective, next command or evidence")
        base, diff = snapshot(args.scope)
        check = {"argv": args.check, "status": "pending", "exit": None}
        record = {
            "ticket": args.ticket,
            "objective": args.objective,
            "scope": args.scope,
            "base": base,
            "diff": diff,
            "check": check,
            "evidence": args.evidence,
            "next": args.next,
        }
        write(path, record)
        if args.check:
            try:
                code = subprocess.run(args.check, check=False).returncode
                check.update(exit=code, status="passed" if code == 0 else "failed")
            except OSError as exc:
                check.update(status="failed", error=str(exc))
            verify(record, args.ticket)
            write(path, record)
    else:
        record = json.loads(path.read_bytes())
        verify(record, args.ticket)
        check = record["check"]
    print(json.dumps(record, indent=2))
    passed = check["argv"] and check["status"] == "passed" and check["exit"] == 0
    return 0 if passed else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
    except (
        OSError,
        ValueError,
        KeyError,
        TypeError,
        subprocess.CalledProcessError,
    ) as exc:
        print(f"checkpoint error: {exc!r}", file=sys.stderr)
        sys.exit(2)
