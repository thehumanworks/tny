"""Measure first and cached @ suggestions through the real terminal renderer."""

import argparse
import json
import os
import pty
import select
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


def summary(values):
    return {
        "samples": len(values),
        "median_ms": statistics.median(values),
        "p95_ms": sorted(values)[(95 * len(values) - 1) // 100],
    }


TARGET = b"qzxpicker-target.txt"


def frame(fd, needle):
    deadline = time.monotonic() + 5
    output = bytearray()
    while time.monotonic() < deadline:
        if not select.select([fd], [], [], 0.1)[0]:
            continue
        output.extend(os.read(fd, 65536))
        at = output.find(needle)
        if at >= 0 and b"\x1b[?7h" in output[at:]:
            return
    raise TimeoutError(f"incomplete frame for {needle!r}: {output[-250:]!r}")


def measure(binary, env, work, cold, warm):
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            [binary, "--ephemeral"],
            cwd=work,
            env=env,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            start_new_session=True,
        ) as child:
            try:
                frame(master, b"> ")
                for i in range(6):
                    start = time.perf_counter_ns()
                    os.write(master, b"@qzxpick")
                    frame(master, TARGET)
                    (cold if not i else warm).append(
                        (time.perf_counter_ns() - start) / 1e6
                    )
                    os.write(master, b"\t")
                    frame(master, TARGET + b" ")
                    os.write(master, b"\x03")
                    frame(master, b"> ")
                os.write(master, b"\x04")
                assert child.wait(timeout=5) == 0
            finally:
                if child.poll() is None:
                    child.kill()
    finally:
        os.close(master)
        os.close(slave)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path, nargs="+")
    parser.add_argument("--files", type=int, default=50000)
    args = parser.parse_args()
    samples = {binary.resolve(): ([], []) for binary in args.binaries}
    with tempfile.TemporaryDirectory() as td:
        home = Path(td)
        work = home / "work"
        work.mkdir()
        env = {
            "HOME": str(home),
            "PATH": os.environ["PATH"],
            "TERM": "xterm-256color",
            "LANG": "C.UTF-8",
        }
        subprocess.run(["git", "init", "-q"], cwd=work, env=env, check=True)
        for i in range(args.files):
            src = work / f"module_{i // 500:04d}" / "src"
            if i % 500 == 0:
                src.mkdir(parents=True)
            (src / f"sample_{i:06d}.cpp").touch()
        (work / TARGET.decode()).touch()
        for i in range(6):
            for binary in reversed(samples) if i % 2 else samples:
                measure(binary, env, work, *samples[binary])
    for binary, (cold, warm) in samples.items():
        print(
            json.dumps(
                {
                    "binary": str(binary),
                    "other_files": args.files,
                    "first": summary(cold),
                    "cached": summary(warm),
                }
            )
        )


if __name__ == "__main__":
    main()
