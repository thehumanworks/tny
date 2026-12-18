"""Exercise the compiled CLI, a real terminal, and OpenSSH against a loopback model."""

import contextlib
import json
import os
import pathlib
import socket
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from loopback_ssh import loopback
from terminal import terminal

BIN = pathlib.Path(sys.argv[1]).resolve()


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append(body)
        assert self.headers.get("Authorization") == "Bearer fixture"
        assert [(t.get("function") or t)["name"] for t in body["tools"]] == ["terminal"]
        command = self.server.commands.pop(0) if self.server.commands else None
        tag = f"call_{len(self.server.requests)}"
        args = json.dumps({"command": command})
        answer = f"FINISHED-{len(self.server.requests)}"
        if body.get("messages"):
            delta = (
                {
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": tag,
                            "type": "function",
                            "function": {"name": "terminal", "arguments": args},
                        }
                    ]
                }
                if command
                else {"content": answer}
            )
            events = [
                {
                    "choices": [
                        {
                            "delta": delta,
                            "finish_reason": "tool_calls" if command else "stop",
                        }
                    ]
                }
            ]
        else:
            event = (
                {
                    "type": "response.output_item.done",
                    "output_index": 0,
                    "item": {
                        "type": "function_call",
                        "name": "terminal",
                        "call_id": tag,
                        "arguments": args,
                    },
                }
                if command
                else {"type": "response.output_text.delta", "delta": answer}
            )
            events = [
                event,
                {"type": "response.completed", "response": {"status": "completed"}},
            ]
        data = (
            "".join("data: " + json.dumps(e) + "\n\n" for e in events).encode()
            + b"data: [DONE]\n\n"
        )
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


@contextlib.contextmanager
def workspace():
    with tempfile.TemporaryDirectory(prefix="tny-ui-") as td:
        root = pathlib.Path(td).resolve()
        home, ws = root / "home", root / "local"
        home.mkdir()
        ws.mkdir()
        with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as srv:
            srv.requests = []
            srv.commands = []
            thread = threading.Thread(
                target=srv.serve_forever, kwargs={"poll_interval": 0.03}, daemon=True
            )
            thread.start()
            env = {
                "HOME": str(home),
                "PATH": os.environ["PATH"],
                "TERM": "xterm-256color",
                "LANG": "C.UTF-8",
                "OPENAI_API_KEY": "fixture",
                "OPENAI_BASE_URL": f"http://127.0.0.1:{srv.server_port}/v1",
                **{
                    k: os.environ[k]
                    for k in ("ASAN_OPTIONS", "UBSAN_OPTIONS")
                    if k in os.environ
                },
            }
            if os.environ.get("TNY_MEMCHECK"):
                env["TNY_ISOLATE"] = "0"
            try:
                yield home, ws, env, srv
            finally:
                srv.shutdown()
                thread.join()


def put(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def cli(ws, env, *args, success=True):
    result = subprocess.run(
        [BIN, *args],
        check=False,
        cwd=ws,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=25,
    )
    assert (result.returncode == 0) == success, (
        result.returncode,
        result.stderr,
        result.stdout,
    )
    return result.stdout


def test_remote():
    with workspace() as (home, ws, env, srv), loopback(env) as (client, target):
        project = home.parent / "remote user's repo"
        remote = project / "src"
        (project / ".git").mkdir(parents=True)
        put(project / "AGENTS.md", "REMOTE ROOT")
        put(remote / "AGENTS.md", "REMOTE LEAF")
        put(ws / "AGENTS.md", "LOCAL ONLY")
        put(remote / "proof.txt", "from SSH")
        put(ws / "proof.txt", "wrong host")
        flags = ["--remote=ssh://" + target, "--remote-cwd", str(remote)]
        for wire in ("responses", "chat"):
            srv.requests.clear()
            srv.commands = [
                "test -z \"$OPENAI_API_KEY\" && cat 'proof.txt' > receipt && cat receipt",
                "printf '%09000dEND' 1",
                "tny context list",
            ]
            result = json.loads(
                cli(ws, client, *flags, "ask", "--json", "--wire-api", wire, "verify")
            )
            sid = result["session_id"]
            first = srv.requests[0]
            instructions = first.get("instructions") or first["messages"][0]["content"]
            assert instructions.index("REMOTE ROOT") < instructions.index("REMOTE LEAF")
            assert (
                "LOCAL ONLY" not in instructions
                and f"ssh://{target}{remote}" in instructions
            )
            assert all(c["status"] == "success" for c in result["tool_calls"])
            last = srv.requests[-1]
            outputs = [
                m.get("output", m.get("content"))
                for m in last.get("input", last.get("messages"))
                if m.get("type") == "function_call_output" or m.get("role") == "tool"
            ]
            assert (
                outputs[0] == "exit: 0\nfrom SSH" and "tny context read @" in outputs[1]
            )
            assert json.loads(outputs[2][8:])["messages"][0]["role"] == "user"
            assert (remote / "receipt").read_text() == "from SSH" and not (
                ws / "receipt"
            ).exists()
            handle = outputs[1].split("@")[-1]
            srv.commands = ["tny context read @" + handle + " 9000"]
            cli(ws, client, *flags, "ask", "--resume", sid, "read again")
            assert "exit: 0\\nEND" in json.dumps(srv.requests[-1])
            assert sid in cli(ws, client, *flags, "sessions") and not cli(
                ws, client, "sessions"
            )
            assert (
                json.loads(cli(ws, client, *flags, "session", sid))["workspace"]
                == f"ssh://{target}{remote}"
            )
            cli(ws, client, "ask", "--resume", sid, "local", success=False)
            cli(
                ws,
                client,
                "--remote",
                target,
                "--remote-cwd",
                str(project),
                "ask",
                "--resume",
                sid,
                "other",
                success=False,
            )
        assert not (remote / ".tny").exists()
        srv.commands = ["touch forbidden"]
        cli(ws, client, *flags, "ask", "--permission-mode", "ask", "deny")
        assert "permission denied" in json.dumps(srv.requests[-1])
        assert not (remote / "forbidden").exists() and not (ws / "forbidden").exists()
        count = len(srv.requests)
        for bad in (
            ["--remote", ""],
            ["--remote-cwd", "dir"],
            ["--remote", "-V"],
            ["--remote", "bad@host:0"],
            ["--remote", "x:65536"],
            ["--remote", "user:secret@host"],
            ["--remote", "[::]bad"],
            ["--remote", "box", "--ssh", "box"],
            ["--remote", target, "--remote-cwd", "/no-such-tny-project"],
        ):
            cli(ws, client, *bad, "ask", "no provider", success=False)
        assert len(srv.requests) == count
    print(
        "ok  SSH commands, routing, permissions, saved results and workspace identity on both wires"
    )


def user(server):
    req = server.requests[-1]
    items = req.get("input", req.get("messages"))
    assert all("visible_bytes" not in m for m in items)
    return next(m["content"] for m in reversed(items) if m.get("role") == "user")


def test_templates():
    with workspace() as (home, ws, env, srv):
        local, global_ = ws / ".agents/prompts", home / ".agents/prompts"
        put(local / "review.md", "Check {{ path }} in {{lang}}.\nRecheck {{path}}.\n")
        put(global_ / "review.md", "shadowed")
        put(global_ / "hello.md", "Hello world\n")
        put(local / "quit.md", "never select this")
        put(local / "literal.md", "/quit")
        put(local / "shell.md", "!touch surprise")
        put(local / "reject.md", "bad\x1b[31m")
        (local / "link.md").symlink_to(global_ / "hello.md")
        put(ws / "src/main.c", "")
        for i in range(300):
            put(
                (local if i % 2 else global_) / f"sample-{i:03}.md",
                f"Sample number {i}\n",
            )
        with terminal(BIN, ws, env) as t:
            t.send("/sample-299\t")
            t.expect("> Sample number 299")
            t.send("\x03/rev")
            t.expect("/review")
            t.send("\t")
            t.expect("path  1/2")
            t.send("draft\x03")
            t.expect("> /rev")
            t.send("iew\r")
            t.expect("path  1/2")
            t.send("!{{lang}}\r")
            t.expect("lang  2/2")
            t.send("C++\r")
            t.expect("Check !{{lang}} in C++.")
            t.expect("Recheck !{{lang}}.")
            assert not srv.requests
            t.send(" Done\r")
            t.finished(1)
            assert user(srv) == "Check !{{lang}} in C++.\nRecheck !{{lang}}. Done"
            t.send("/review\t@main\t")
            t.expect("> src/main.c")
            t.send("\rC\r")
            t.expect("Check src/main.c in C.")
            t.expect("Recheck src/main.c.")
            t.send("\x03/hello\t")
            t.expect("> Hello world")
            for name in ("link", "reject"):
                t.send(f"\x03/{name}\r")
                t.expect("cannot read prompt")
                t.expect(f"> /{name}")
            t.send("\x03/literal\r")
            t.expect("> /quit")
            assert len(srv.requests) == 1
            t.send("\r")
            t.finished(2)
            assert user(srv) == "/quit"
            t.send("/shell\t\r")
            t.finished(3)
            assert user(srv) == "!touch surprise" and not (ws / "surprise").exists()
            t.send("\x1b[200~!touch surprise\n/quit\x1b[201~\r")
            t.finished(4)
            assert (
                user(srv) == "!touch surprise\n/quit" and not (ws / "surprise").exists()
            )
    print(
        "ok  project and global presets, repeated fields, cancellation, literal review and paste"
    )


def test_skills():
    with workspace() as (home, ws, env, srv):
        for root, name, body in (
            (home, "paint", "SHADOWED"),
            (home, "global", "HOME-CONTENT"),
            (ws, "paint", "PROJECT-CONTENT"),
        ):
            put(
                root / ".agents/skills" / name / "SKILL.md",
                f"---\nname: {name}\ndescription: {name} description\n---\n{body}",
            )
        with terminal(BIN, ws, env) as t:
            t.send("!printf ONLY-IN-OUTPUT\r")
            t.expect("shell output attached")
            t.send("first $pai")
            t.expect("paint description")
            t.send("\tand $glob\t")
            t.expect("> first $paint and $global")
            t.send("\r")
            t.finished(1)
            msg = user(srv)
            assert (
                "PROJECT-CONTENT" in msg
                and "HOME-CONTENT" in msg
                and "ONLY-IN-OUTPUT" in msg
            )
            assert "SHADOWED" not in msg
            t.send("/rename Retrospective\r/new\r/recall\r")
            t.expect("Retrospective")
            t.send("Retro\t")
            t.expect("Quoted context from chat")
            t.expect("Assistant · FINISHED-1")
            assert len(srv.requests) == 1
            t.send("what next?\r")
            t.finished(2)
            quoted = user(srv)
            assert (
                "FINISHED-1" in quoted and "what next?" in quoted and "paint" in quoted
            )
            assert "ONLY-IN-OUTPUT" not in quoted and "CONTENT" not in quoted
        original = json.loads(cli(ws, env, "sessions", "--json"))[-1]
        cli(ws, env, "ask", "--resume", original, "--wire-api", "chat", "check again")
        assert (
            "PROJECT-CONTENT" in json.dumps(srv.requests[-1])
            and user(srv) == "check again"
        )
        cli(
            ws,
            env,
            "ask",
            "--ephemeral",
            "--wire-api",
            "chat",
            r"Use $paint. $paint \$global",
        )
        assert user(srv).count("PROJECT-CONTENT") == 1 and "HOME-CONTENT" not in user(
            srv
        )
    print(
        "ok  selected skills reach both wires and survive resume, recall excludes hidden content"
    )


def test_files():
    with workspace() as (_, ws, env, srv):
        subprocess.run(["git", "init", "-q", ws], env=env, check=True)
        put(ws / ".gitignore", "*.ignore\n")
        put(ws / "x.ignore", "")
        put(ws / "src/odd file.txt", "")
        put(ws / "src/danger\x1b[2J.txt", "")
        put(ws / "src/normal.c", "")
        put(ws / "src/normal.cpp", "")
        (ws / "generated").mkdir()
        for i in range(6010):
            (ws / f"generated/normal.c.{i}").touch()
        with terminal(BIN, ws, env, cols=36, rows=8) as t:
            t.send("@normal.c\t")
            t.expect("> src/normal.c")
            t.send("@odd\t")
            t.expect('"src/odd file.txt"')
            t.send("\x03@x.ignore")
            t.expect("no matches")
            t.send("\x03a@ordinary.com ")
            t.expect("> a@ordinary.com")
            t.send("@danger")
            t.expect("no matches")
            t.send("\x03@normal")
            t.expect("1/40")
            t.send("\x1b[B\t")
            t.expect("> src/normal.cpp")
            t.send("\x03café終\x1b[D\x7fX")
            t.expect("> cafX終")
            t.send("\x03@normal")
            t.expect("1/40")
            t.size(22, 6)
            t.expect("1/40")
            t.size(90, 18)
            t.send("\x1b")
            t.expect("@ files")
            assert "normal.cpp" not in t.screen() and not srv.requests
    print(
        "ok  ranked file completion beyond 6000 files, ignores, UTF-8 editing and resize"
    )


def test_late_scan():
    with workspace() as (home, ws, env, srv):
        put(ws / "only-locally.txt", "")
        helper = home / "bin/git"
        put(
            helper,
            '#!/bin/sh\nwhile ! test -e release; do sleep 0.05; done\nprintf "only-locally.txt\\0"\n',
        )
        helper.chmod(0o700)
        env["PATH"] = str(helper.parent) + ":" + env["PATH"]
        with terminal(BIN, ws, env) as t:
            t.send("@on\t")
            t.expect("Tab queued")
            t.send("ly")
            t.expect("> @only")
            (ws / "release").touch()
            t.expect("only-locally.txt")
            assert "> @only" in t.screen()
            t.send("\t")
            t.expect("> only-locally.txt")
            assert not srv.requests
    print("ok  a late scan cannot replace an edited draft")


def test_remote_ui(addr):
    with workspace() as (home, ws, env, srv), loopback(env, addr) as (client, target):
        remote = home.parent / "other's repo"
        put(remote / "remote.txt", "remote-value")
        put(ws / "local.txt", "local-value")
        with terminal(BIN, ws, client, "--remote", target, "--remote-cwd", remote) as t:
            t.expect(f"remote {target}")
            t.send("@rem\t")
            t.expect("> remote.txt")
            t.send("\x03/remote invalid:0\r!touch typeahead\r")
            t.expect("workspace unchanged")
            t.send("!pwd > user-check; cat remote.txt\r")
            t.expect("shell exit 0")
            assert (
                not (remote / "typeahead").exists() and not (ws / "typeahead").exists()
            )
            assert (remote / "user-check").read_text().strip() == str(remote)
            srv.commands = ["cat remote.txt > model-result"]
            t.send("verify\r")
            t.finished(2)
            assert (
                "remote-value" in user(srv)
                and (remote / "model-result").read_text() == "remote-value"
            )
            assert (
                not (ws / "user-check").exists() and not (ws / "model-result").exists()
            )
            if addr == "127.0.0.1":
                srv.commands = [
                    "touch started; for i in 1 2 3 4 5 6 7 8; do test -e release && exit 0; sleep 1; done"
                ]
                try:
                    t.send("wait\r")
                    deadline = time.monotonic() + 10
                    while not (remote / "started").exists():
                        assert time.monotonic() < deadline, t.screen()
                        time.sleep(0.02)
                    t.send("\x03")
                    t.expect("interrupted", 3)
                    t.expect("@ files")
                finally:
                    (remote / "release").touch()
                srv.commands = ["cat remote.txt > again"]
                t.send("continue\r")
                t.finished(5)
                assert (remote / "again").read_text() == "remote-value"
            t.send("/remote off\r@local\t")
            t.expect("> local.txt")
            t.send(f"\x03/remote {target} {remote}\r")
            t.expect(f"\n remote {target}  |")
            remote.rename(home.parent / "moved")
            t.send("!pwd > unexpected\r")
            t.expect("shell exit 1")
            assert not (ws / "unexpected").exists()
    print(
        f"ok  OpenSSH {addr} TUI workspace switching, interruption and no host fallback"
    )


if __name__ == "__main__":
    if "--ssh" in sys.argv:
        test_remote()
        test_remote_ui("127.0.0.1")
        try:
            with socket.socket(socket.AF_INET6) as sock:
                sock.bind(("::1", 0))
        except OSError:
            print("skip  IPv6 loopback unavailable")
        else:
            test_remote_ui("::1")
    else:
        test_templates()
        test_skills()
        test_files()
        test_late_scan()
