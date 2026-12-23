"""Measure a release tny-ui via bridge pipes and a Unix PTY.

Run python3 tests/ui_bench.py target/release/tny-ui. Cold includes starting a
real process, handshake, parsed document, optional PNG and first edit. Warm
round trips include client JSON and pipe I/O. See the Rust ui_bench example for
the local 16 ms frame budget.
"""

import contextlib
import json
import platform
import signal
import subprocess
import tempfile
import time

from ui_view import BLOCK, COVER, DOCS, UI, review

START = b"\x1b[?2026h"
END = b"\x1b[?2026l"
ASSET = "lake=" + str(DOCS / "lake.png")
SOURCE = COVER.read_text(encoding="utf-8")
LIMIT = 1 << 20


def report(path, workload, samples, sizes, **meta):
    samples.sort()
    print(
        json.dumps(
            dict(
                path=path,
                workload=workload,
                samples=len(samples),
                p50_ms=samples[(50 * len(samples) - 1) // 100] / 1e6,
                p95_ms=samples[(95 * len(samples) - 1) // 100] / 1e6,
                max_reply_bytes=max(sizes),
                **meta,
            )
        ),
        flush=True,
    )


@contextlib.contextmanager
def helper(home, viewport):
    args = [UI, "bridge", "--stdio"]
    if viewport["images"] != "text":
        args += ["--asset", ASSET]
    child = subprocess.Popen(
        args,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=home,
        env={"HOME": home, "TERM": "dumb"},
    )
    request_id = 0
    address = {}

    def call(op, **fields):
        nonlocal request_id
        request_id += 1
        msg = {"v": 1, "id": request_id, "op": op, **address, **fields}
        child.stdin.write(json.dumps(msg).encode() + b"\n")
        child.stdin.flush()
        line = child.stdout.readline(LIMIT + 1)
        assert len(line) <= LIMIT and line.endswith(b"\n")
        response = json.loads(line)
        assert response["v"] == 1 and response["id"] == request_id
        assert response["ok"], response.get("error")
        return response["result"], len(line)

    try:
        hello, _ = call("hello")
        address.update(session=hello["session"], instance="bench:1", revision=1)
        call("open", source=SOURCE, viewport=viewport)
        yield call
        child.stdin.close()
        assert child.wait(4) == 0
        assert child.stdout.read() == child.stderr.read() == b""
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(4)
        child.stdin.close()
        child.stdout.close()
        child.stderr.close()


def helper_samples(home, mode, width):
    viewport = {"width": width, "height": 30, "images": mode, "ansi": True}
    for cold in [True, False]:
        times = []
        sizes = []
        for _ in range(31 if cold else 1):
            start = time.perf_counter_ns()
            with helper(home, viewport) as call:
                for i in range(1 if cold else 101):
                    event = (
                        {"type": "backspace"}
                        if i % 2
                        else {"type": "text", "text": "e\u0301"}
                    )
                    if not cold:
                        start = time.perf_counter_ns()
                    reply, size = call("input", event=event)
                    times.append(time.perf_counter_ns() - start)
                    sizes.append(size)
                    assert reply["frame"]["images"][0]["mode"] == mode
                    expected = "Last light" if i % 2 else "Last lighte\u0301"
                    assert reply["values"]["title"] == expected
                    assert any(expected in line for line in reply["ansi"])
        report("bridge", "cold" if cold else "warm", times, sizes, **viewport)


def terminal_samples(home):
    times = []
    sizes = []
    with review(
        home, COVER, "--asset", ASSET, "--images", "unicode", width=72, height=30
    ) as tty:
        tty.expect(END, BLOCK, b"Last light")
        # First Home visibly moves the caret. A repeated Home changes nothing.
        # The following insert is a positive control and a barrier for the read.
        tty.send(b"\x1b[H\x1b[H!")
        observed = tty.expect(b"!Last light", END)
        assert observed.count(START) == 2 and BLOCK not in observed, observed[:240]
        for i in range(101):
            start = time.perf_counter_ns()
            tty.send(b"\x7f" if i % 2 else b"x")
            update = tty.expect(END)
            times.append(time.perf_counter_ns() - start)
            sizes.append(len(update))
            assert update.count(START) == 1 and BLOCK not in update
            assert (b"!Last light" if i % 2 else b"!xLast light") in update
        tty.send(b"\x03")
        assert tty.finish() == {"status": "cancelled"}
    report(
        "pty",
        "warm",
        times,
        sizes,
        width=72,
        height=30,
        images="unicode",
        unchanged_writes=0,
    )


def timeout(signum, frame):
    raise TimeoutError("Benchmark exceeded two minutes")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with Python assertions enabled")
    signal.signal(signal.SIGALRM, timeout)
    signal.alarm(120)
    print(
        json.dumps(
            {
                "arch": platform.machine(),
                "os": platform.system(),
                "python": platform.python_version(),
                "binary_bytes": UI.stat().st_size,
                "source_bytes": COVER.stat().st_size,
                "png_bytes": (DOCS / "lake.png").stat().st_size,
            }
        ),
        flush=True,
    )
    with tempfile.TemporaryDirectory() as home:
        for mode, width in [("text", 24), ("text", 144), ("unicode", 72)]:
            helper_samples(home, mode, width)
        terminal_samples(home)
