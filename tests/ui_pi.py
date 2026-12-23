"""Exercise the installed Pi binary against a local script, without a model service."""

import argparse
import json
import os
import pathlib
import shutil
import signal
import subprocess
import tempfile
import threading
import time
from contextlib import contextmanager

from terminal import Terminal

ROOT = pathlib.Path(__file__).resolve().parents[1]
PROVIDER = ROOT / "tests/ui_pi_provider.ts"
EXTENSION = ROOT / "integrations/pi/index.ts"


def environment(home):
    return {
        "HOME": str(home),
        "PATH": os.environ["PATH"],
        "SHELL": "/bin/sh",
        "LANG": "C.UTF-8",
        "PI_OFFLINE": "1",
        "TNY_PI_LOG": str(home / "events.jsonl"),
    }


def arguments(probe=False):
    args = [
        shutil.which("pi"),
        "--offline",
        "--no-approve",
        "--no-session",
        "--no-extensions",
        "--no-mcp",
        "--no-context-files",
        "--no-builtin-tools",
        "-e",
        PROVIDER,
        "--model",
        "tny-local/script",
    ]
    if not probe:
        args += ["-e", EXTENSION]
    return args


def log(home):
    file = home / "events.jsonl"
    return (
        [json.loads(line) for line in file.read_text().splitlines()]
        if file.exists()
        else []
    )


@contextmanager
def session(home, env, mode, probe=False):
    term = Terminal(home, home, env)
    args = [*arguments(probe), "--tui-mode", mode, "review"]
    term.tmux("new-session", "-d", "-x", "96", "-y", "30", *args)
    try:
        yield term
    except Exception:
        print(log(home))
        raise
    finally:
        subprocess.run(
            ["tmux", "-S", home / "sock", "kill-server"],
            check=False,
            stderr=subprocess.DEVNULL,
            **term.options,
        )


def feasibility(mode):
    with tempfile.TemporaryDirectory(prefix="tny-pi-", dir="/tmp") as tmp:
        home = pathlib.Path(tmp)
        env = environment(home) | {"TNY_PI_PROBE": "1"}
        with session(home, env, mode, probe=True) as term:
            term.expect("Native probe >", 45)
            term.send("fixture")
            term.expect("Native probe > fixture", 15)
            term.send("\r")
            term.expect_all("LOCAL RECEIVED", "Probe answer fixture", timeout=20)
            results = [e for e in log(home) if e["event"] == "result"]
            assert len(results) == 1 and results[0]["details"] == {"text": "fixture"}
            print("Native Pi", mode, "probe passed")


def production(home, binary):
    examples = ROOT / "crates/ui/examples/documents"
    return environment(home) | {
        "TNY_UI_BIN": str(binary),
        "TNY_PI_SOURCE": (examples / "cover.tny.md").read_text(),
        "TNY_PI_PRINT": (examples / "print.tny.md").read_text(),
    }


def receipt(home, mode, number, status):
    events = log(home)
    results = [e for e in events if e["event"] == "result"]
    assert len(results) == number, events
    result = results[-1]
    assert result["mode"] == mode and not result["error"], result
    details = result["details"]
    assert details["status"] == status, details
    assert details["version"] == 1
    replies = [
        e for e in events if e["event"] == "provider" and e["role"] == "toolResult"
    ]
    assert len(replies) == number, events
    assert replies[-1]["result"] == result["content"]
    assert replies[-1]["tools"] == ["tny_review"]
    if status == "unavailable":
        assert "source" not in details and "document" not in details
    else:
        assert details["document"]["version"] == 1
    if status in ("cancelled", "submitted"):
        assert json.loads(result["content"][0]["text"]) == details["outcome"]
    else:
        assert details["outcome"] is None
    return result


def helpers(term, binary):
    pid = term.tmux("display-message", "-p", "#{pane_pid}").strip()
    processes = subprocess.check_output(["ps", "-eo", "pid,ppid,args"], text=True)
    children = []
    for line in processes.splitlines()[1:]:
        item = line.split(None, 2)
        if len(item) == 3 and item[1] == pid and item[2] == f"{binary} bridge --stdio":
            children.append(int(item[0]))
    return children


def live(mode, binary):
    with tempfile.TemporaryDirectory(prefix="tny-pi-", dir="/tmp") as tmp:
        home = pathlib.Path(tmp)
        env = production(home, binary)
        with session(home, env, mode) as term:

            def complete(n, status):
                term.expect(f"LOCAL RECEIVED {n}", 30)
                return receipt(home, "tui", n, status)

            term.expect_all(
                "Guide cover", "Last light", "Sunset over a lake", timeout=45
            )
            term.size(49, 26)
            term.expect_all("Title", "Last light", timeout=20)
            term.send(" edit")
            term.send("\x1b[200~界 café\x1b[201~")
            term.expect("Last light edit界 café", 15)
            term.size(100, 32)
            term.expect("Last light edit界 café", 15)
            term.send("\t \t")
            term.expect("[x] Add photo credit", 15)
            term.send("\r")
            submitted = complete(1, "submitted")
            assert submitted["details"]["outcome"] == {
                "status": "submitted",
                "id": "cover",
                "values": {"title": "Last light edit界 café", "credit": True},
            }
            term.expect_all(
                "Unsent draft",
                "Submitted",
                "Title = Last light edit界 café",
                timeout=10,
            )

            term.send("\x15again\r")
            term.expect_all("Guide cover", "Last light", "tab move", timeout=20)
            term.send("private")
            term.expect("Last lightprivate", 15)
            term.send("\x1b")
            cancelled = complete(2, "cancelled")
            assert cancelled["details"]["outcome"] == {"status": "cancelled"}
            assert "private" not in json.dumps(cancelled)

            term.send("proof\r")
            term.expect("Print a proof", 15)
            term.send("\x1b[C\t\x1b[C\t ")
            term.expect("Arrives tomorrow", 15)
            term.send("\t\r")
            proof = complete(3, "submitted")
            assert proof["details"]["outcome"]["values"] == {
                "copies": 4,
                "finish": "gloss",
                "rush": True,
            }

            term.send("repeat\r")
            assert (
                "already finished" in complete(4, "unavailable")["content"][0]["text"]
            )
            term.send("invalid\r")
            bad = complete(5, "unavailable")
            assert "T110" in bad["content"][0]["text"]
            assert "\x1b" not in bad["content"][0]["text"]

            term.send("interrupt\r")
            term.expect("Guide cover", 15)
            pids = helpers(term, binary)
            assert len(pids) == 1, pids
            os.kill(pids[0], signal.SIGTERM)
            complete(6, "unavailable")
            assert not helpers(term, binary)

            term.send("/tny\r")
            term.expect("Stage reply", 15)
            term.send("\t\t\r")
            term.expect("This field is required", 15)
            term.send("unsent-note\t\t\r")
            term.expect("Note = unsent-note", 15)
            for label in ["/clear", "!echo"]:
                term.send(f'\x15/tny <button action="submit">{label}</button>\r')
                term.expect_all("tab move", label, timeout=20)
                term.send("\r")
                term.expect("Reviewed · " + label, 15)
            time.sleep(0.25)
            entries = log(home)
            assert (
                len(
                    [
                        e
                        for e in entries
                        if e["event"] == "provider" and e["role"] == "user"
                    ]
                )
                == 6
            )
            assert not helpers(term, binary)
            print(
                "Native Pi",
                mode,
                "typed submit, cancel, replay, resize, interruption, unsent draft passed",
            )


def no_tui(mode, binary):
    with tempfile.TemporaryDirectory(prefix="tny-pi-", dir="/tmp") as tmp:
        home = pathlib.Path(tmp)
        env = production(home, binary)
        args = arguments()
        if mode == "json":
            env["TNY_PI_SOURCE"] = (
                "---\ntny: 1\n---\nSunset over a lake\n"
                + "".join(
                    f"- Item {i} has several words to cross the short preview limit.\n"
                    for i in range(120)
                )
                + "UNIQUE TAIL 120\n"
            )
        if mode == "print":
            env["TNY_PI_SOURCE"] = (
                "---\ntny: 1\n---\nSunset over a lake\n"
                + "- More\n" * 650
                + "FULL SOURCE TAIL\n"
            )
        if mode == "rpc":
            with subprocess.Popen(
                [*args, "--mode", "rpc"],
                cwd=home,
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
            ) as process:
                timer = threading.Timer(60, process.kill)
                timer.start()
                try:
                    process.stdin.write(
                        b'{"id":"test","type":"prompt","message":"review"}\n'
                    )
                    process.stdin.flush()
                    records = []
                    for line in process.stdout:
                        record = json.loads(line)
                        records.append(record["type"])
                        if record["type"] == "agent_settled":
                            break
                    process.stdin.close()
                    assert process.wait(timeout=10) == 0
                    assert "agent_settled" in records
                    assert "extension_ui_request" not in records
                finally:
                    timer.cancel()
                    if process.poll() is None:
                        process.kill()
        else:
            if mode == "json":
                args += ["--mode", "json"]
            done = subprocess.run(
                [*args, "--print", "review"],
                cwd=home,
                env=env,
                text=True,
                capture_output=True,
                timeout=60,
                check=True,
            )
            assert "LOCAL RECEIVED" in done.stdout, (done.stdout, done.stderr)
            if mode == "json":
                assert all(
                    json.loads(row)["type"] for row in done.stdout.split("\n") if row
                )
        result = receipt(home, mode, 1, "preview")
        assert "Preview only" in result["content"][0]["text"]
        assert "Sunset over a lake" in result["content"][0]["text"]
        if mode == "json":
            assert "UNIQUE TAIL 120" in result["content"][0]["text"]
        if mode == "print":
            assert "[Shortened." in result["content"][0]["text"]
            assert "FULL SOURCE TAIL" in result["details"]["source"]
        print("Native Pi", mode, "preview only passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=pathlib.Path)
    parser.add_argument(
        "--only", choices=["probe", "regular", "fullscreen", "json", "rpc", "print"]
    )
    options = parser.parse_args()
    binary = options.binary.resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        version = subprocess.check_output(
            ["pi", "--version"],
            cwd=tmp,
            env=environment(pathlib.Path(tmp)),
            text=True,
            timeout=30,
        ).strip()
    assert version == "1.11.0", version
    print("Pi", version)
    if options.only in (None, "probe"):
        for tui_mode in ["regular", "fullscreen"]:
            feasibility(tui_mode)
    for tui_mode in ["regular", "fullscreen"]:
        if options.only in (None, tui_mode):
            live(tui_mode, binary)
    for print_mode in ["print", "json", "rpc"]:
        if options.only in (None, print_mode):
            no_tui(print_mode, binary)
