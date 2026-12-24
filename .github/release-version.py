"""Derive the same patch version for every job and rerun of a main commit."""

import json
import re
import subprocess
from pathlib import Path


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def prepare():
    if git("rev-parse", "--is-shallow-repository") != "false":
        raise SystemExit("Release numbering needs full first-parent history")
    release = Path("release.json")
    data = json.loads(release.read_text())
    base = data["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", base):
        raise SystemExit("Expected a stable Tiny version")
    anchor = git("log", "-1", "--first-parent", "--format=%H", "--", "release.json")
    offset = int(git("rev-list", "--count", "--first-parent", f"{anchor}..HEAD"))
    series, patch = base.rsplit(".", 1)
    version = f"{series}.{int(patch) + offset}"
    if offset:
        manifest = Path("Cargo.toml")
        lock = Path("Cargo.lock")
        for path, headers in (
            (manifest, ["[workspace.package]"]),
            (lock, ['name = "tny"', 'name = "tny-kernel"']),
        ):
            text = path.read_text()
            for header in headers:
                before = f'{header}\nversion = "{base}"'
                if text.count(before) != 1:
                    raise SystemExit(f"Unexpected version for {header} in {path}")
                text = text.replace(before, f'{header}\nversion = "{version}"')
            path.write_text(text)
        data["version"] = version
        release.write_text(json.dumps(data, indent=2) + "\n")
    print(f"v{version}")


if __name__ == "__main__":
    prepare()
