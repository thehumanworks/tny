"""Pipe local fixture messages through the real MCP server and record only test data."""

import json
import os
import subprocess
import sys
import threading
from pathlib import Path


def pump(source, sink, log):
    with Path(log).open("w") as capture:
        while line := source.readline():
            capture.write(json.dumps(json.loads(line)) + "\n")
            capture.flush()
            sink.write(line)
            sink.flush()
    sink.close()


if __name__ == "__main__":
    # The harness test provisions its own empty temporary cwd, private pipes
    # and synthetic review. Never point this recorder at a live account.
    ui, location = sys.argv[1:]
    with subprocess.Popen(
        [ui, "mcp", "--prompt", "auto"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        env={"HOME": os.environ["HOME"]},
    ) as child:
        incoming = threading.Thread(
            target=pump,
            args=(sys.stdin.buffer, child.stdin, location + ".in"),
            daemon=True,
        )
        incoming.start()
        pump(child.stdout, sys.stdout.buffer, location + ".out")
        child.wait(timeout=5)
