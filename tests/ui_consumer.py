"""Build an external Rust host with only tny-ui as a direct dependency."""

import argparse
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path


def check(crate, cli, lock):
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch)
        (root / "src").mkdir()
        shutil.copy2(crate / "examples/portable.rs", root / "src/main.rs")
        (root / "Cargo.toml").write_text(
            '[package]\nname = "standalone-import"\nversion = "0.0.0"\nedition = "2024"\n'
            "[dependencies]\n"
            f"tny-ui = {{ path = {json.dumps(str(crate))}, default-features = false }}\n"
            "[workspace]\n"
        )
        shutil.copy2(lock, root / "Cargo.lock")
        # A new root has a different package identity. Resolve only from the
        # preloaded cache, then freeze that external lock for every build.
        env = dict(os.environ, CARGO_NET_OFFLINE="true")
        target = Path(env.get("CARGO_TARGET_DIR", root / "target")).resolve()
        env["CARGO_TARGET_DIR"] = str(target)

        def cargo(*args):
            return subprocess.check_output(["cargo", *args], cwd=root, env=env)

        cargo("metadata", "--offline", "--format-version", "1")
        graph = json.loads(cargo("metadata", "--frozen", "--format-version", "1"))
        names = {item["name"] for item in graph["packages"]}
        assert "tny-ui" in names
        assert names.isdisjoint({"tny", "tny-kernel", "tokio", "image"}), names
        cargo("build", "--frozen")
        binary = target / "debug/standalone-import"
        cases = ["submit", "build", "cover", "print", "series"]
        for case in cases:
            data = (crate / f"examples/documents/{case}.tny.md").read_bytes()
            expected = subprocess.check_output(
                [cli, "render", "--width", "72", "-"], cwd=root, input=data
            )
            external = subprocess.check_output([binary], cwd=root, input=data)
            assert expected == external and b"\x1b" not in external, case
        print(
            "Independent Rust consumer matches all CLI transcripts without Tiny or terminal dependencies"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("crate", type=Path)
    parser.add_argument("cli", type=Path)
    parser.add_argument("lock", type=Path)
    args = parser.parse_args()
    check(args.crate.resolve(), args.cli.resolve(), args.lock.resolve())
