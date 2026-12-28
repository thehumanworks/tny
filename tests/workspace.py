"""Exercise the compiled CLI, a real terminal, and OpenSSH against a loopback model."""

import contextlib
import json
import os
import pathlib
import shlex
import shutil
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

    def do_GET(self):
        srv = self.server
        srv.catalogs.append((self.path, self.headers.get("Authorization")))
        srv.started.set()
        body = json.dumps(srv.catalog).encode()
        status = srv.catalog_status
        srv.release.wait(10)
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.send_response(status)
            if status == 302:
                self.send_header("Location", "/elsewhere")
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append(body)
        assert self.headers.get("Authorization") == "Bearer fixture"
        assert [(t.get("function") or t)["name"] for t in body["tools"]] == ["terminal"]
        self.server.reply.wait(10)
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
        if self.server.usage:
            incoming, outgoing, hits = self.server.usage.pop(0)
            if body.get("messages"):
                usage = {
                    "prompt_tokens": incoming,
                    "completion_tokens": outgoing,
                    "prompt_tokens_details": {"cached_tokens": hits},
                }
                events.append({"choices": [], "usage": usage})
            else:
                events[-1]["response"]["usage"] = {
                    "input_tokens": incoming,
                    "output_tokens": outgoing,
                    "input_tokens_details": {"cached_tokens": hits},
                }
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
            srv.usage = []
            srv.catalogs = []
            srv.catalog = {"data": []}
            srv.catalog_status = 200
            srv.started = threading.Event()
            srv.release = threading.Event()
            srv.release.set()
            srv.reply = threading.Event()
            srv.reply.set()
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
            }
            try:
                yield home, ws, env, srv
            finally:
                srv.release.set()
                srv.reply.set()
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
            t.send("\x03/literal\t")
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
            t.send("first\t $pai")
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
            t.send("\x03check\t @normal.c")
            t.expect("enter insert")
            t.send("\r")
            t.expect_all("> check src/normal.c", "enter spawn")
            t.send("\x1b[200~ safely\x1b[201~\t")
            view = t.expect("> check src/normal.c  safely")
            assert "enter spawn" not in view and not srv.requests
    print(
        "ok  ranked file completion beyond 6000 files, ignores, UTF-8 editing and resize"
    )


def test_home_scan():
    with workspace() as (home, ws, env, srv):
        put(home / "project/useful.rs", "")
        put(home / "Library/CloudStorage/no-cloud-index.rs", "")
        put(home / ".tny/runs/no-session-index.rs", "")
        helper = ws / "bin/find"
        put(
            helper,
            "#!/bin/sh\ntouch scanned\n"
            + f'{shlex.quote(shutil.which("find"))} "$@"\n'
            + "echo 'find: private folder: Operation not permitted' >&2\nexit 1\n",
        )
        helper.chmod(0o700)
        env["PATH"] = str(helper.parent) + ":" + env["PATH"]
        with terminal(BIN, home, env, cols=100, rows=24) as t:
            t.send("hello\r")
            t.finished(1)
            assert not (home / "scanned").exists(), "indexed HOME without @"
            t.send("@useful\t")
            screen = t.expect("> project/useful.rs")
            assert (home / "scanned").exists()
            assert "workspace scan failed" not in screen
            t.send("\x03@no-cloud-index")
            t.expect("no matches")
            t.send("\x03@no-session-index")
            t.expect("no matches")
            t.send("\x03@permitted")
            t.expect("no matches")
            assert len(srv.requests) == 1

        # Home directories under version control must skip untracked system
        # data too. Keep explicitly versioned dotfiles discoverable.
        subprocess.run(["git", "init", "-q"], cwd=home, env=env, check=True)
        put(home / ".config/tracked.conf", "")
        subprocess.run(
            ["git", "add", ".config/tracked.conf"], cwd=home, env=env, check=True
        )
        with terminal(BIN, home, env) as t:
            t.send("@tracked.conf\t")
            t.expect("> .config/tracked.conf")
            t.send("\x03@no-cloud-index")
            t.expect("no matches")
            t.send("\x03@no-session-index")
            t.expect("no matches")
    print(
        "ok  HOME is lazy, skips private data and keeps matches despite unreadable folders"
    )


def test_search_retry():
    with workspace() as (home, ws, env, srv):
        helper = home / "bin/find"
        put(
            helper,
            "#!/bin/sh\nif test -f retry; then printf 'found\\0'; else exit 1; fi\n",
        )
        helper.chmod(0o700)
        env["PATH"] = str(helper.parent) + ":" + env["PATH"]
        with terminal(BIN, ws, env) as t:
            t.send("hello\r")
            t.finished(1)
            assert "file search unavailable" not in t.screen()
            t.send("@f")
            t.expect("file search unavailable")
            (ws / "retry").touch()
            t.send("\x03@f\t")
            t.expect("> found")
            assert len(srv.requests) == 1
    print("ok  a file search failure stays in its menu and the next @ retries")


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


def test_slash_return():
    with workspace() as (home, ws, env, srv):
        put(ws / ".agents/prompts/translate.md", "Translate {{phrase}}")
        put(ws / ".agents/prompts/brief.md", "!touch never")
        srv.catalog = {"data": [{"id": "picked-on-return"}]}
        with terminal(BIN, ws, env) as t:
            t.send("/he")
            t.expect("› /help")
            t.send("\r")
            t.expect("/clear discards it")
            t.send("/re\x1b[B\x1b[B")
            t.expect("› /remote")
            t.send("\r")
            t.expect("> /remote\n")
            t.send("/mo\r")
            t.expect("› picked-on-return")
            t.send("\r/ef\r")
            t.expect("provider decides")
            t.send("med\r")
            t.expect("model picked-on-return  ·  effort medium")
            t.send("/trans\r")
            t.expect("phrase  1/1")
            t.send("morning\r")
            t.expect("> Translate morning")
            assert not srv.requests
            t.send("\r")
            t.finished(1)
            assert user(srv) == "Translate morning"
            t.send("/ren\r")
            t.expect("> /rename")
            t.send("My title\r/new\r/resu\r")
            t.expect("My title")
            t.send("title\r")
            t.expect("> /resume ")
            t.send("continue\r")
            t.finished(2)
            assert "Translate morning" in json.dumps(srv.requests[1])
            assert len(list(home.glob(".tny/**/session.json"))) == 1
            t.send("/bri\r")
            t.finished(3)
            assert user(srv) == "!touch never" and not (ws / "never").exists()
            t.send("/stat\t")
            t.expect("> /status")
            assert len(srv.requests) == 3
            t.send("\x03")
            t.expect("@ files")
            history = t.tmux("capture-pane", "-p", "-S", "-")
            assert (
                "cannot read prompt" not in history and "unknown command" not in history
            )
    print(
        "ok  Return runs the highlighted command, including pickers, forms and resume"
    )


def test_model_options():
    for wire in ("responses", "chat"):
        with workspace() as (home, ws, env, srv):
            flags = ["--wire-api", wire, "--model", "start"]
            if wire == "chat":
                flags.extend(["--provider", "demo", "--ephemeral"])
                env["DEMO_API_KEY"] = env.pop("OPENAI_API_KEY")
                env["DEMO_BASE_URL"] = env.pop("OPENAI_BASE_URL") + "/"
            put(ws / ".agents/prompts/model.md", "shadowed model")
            put(ws / ".agents/prompts/effort.md", "shadowed effort")
            srv.catalog = {
                "data": [
                    {"id": "start", "created": 1},
                    {
                        "id": "lab/future:v2",
                        "created": 100,
                        "name": "New Model",
                        "supported_reasoning_levels": [
                            {"effort": "low"},
                            {"effort": "high"},
                        ],
                    },
                    {"id": "elsewhere", "created": 20},
                    {"id": "start", "created": 0},
                    {"id": "invalid\n/quit", "created": 120},
                    {"id": "hidden", "visibility": "hide", "created": 101},
                ]
            }
            with terminal(BIN, ws, env, *flags) as t:
                t.send("before switch\r")
                t.finished(1)
                t.send("/mo")
                t.expect("choose a model")
                assert not srv.catalogs
                t.send("\t")
                # tmux can capture a partial redraw before the menu footer arrives.
                screen = t.expect("1/3 · ↑↓  enter apply")
                assert "› lab/future:v2  ·  New Model" in screen, screen
                assert screen.index("elsewhere") < screen.index("start  ·  current")
                t.send("futu\t")
                t.expect("> /model lab/future:v2")
                t.send("\r/eff\t")
                screen = t.expect("1/3 · ↑↓  enter apply")
                assert "provider decides" in screen and "xhigh" not in screen
                t.send("hi\t")
                t.expect("> /effort high")
                t.send("\r")
                t.expect("model lab/future:v2  ·  effort high")
                t.send("after switch\r")
                t.finished(2)
                request = srv.requests[-1]
                assert request["model"] == "lab/future:v2"
                assert "before switch" in json.dumps(request)
                if wire == "chat":
                    assert (
                        request["reasoning_effort"] == "high"
                        and "reasoning" not in request
                    )
                else:
                    assert (
                        request["reasoning"] == {"effort": "high"}
                        and "reasoning_effort" not in request
                    )
                assert len(srv.catalogs) == 1

                # Reopen the picker after a deployment and use arrows and Enter.
                srv.catalog = {
                    "data": [
                        {"id": "new-release", "created": 50},
                        {
                            "id": "new-mini",
                            "created": 49,
                            "supported_reasoning_efforts": ["low"],
                        },
                    ]
                }
                t.send("/model\r")
                t.expect("› new-release")
                t.send("\x1b[B\r")
                t.expect("model new-mini  ·  effort default")
                t.send("/effort high\r")
                t.expect("choose a listed /effort level")
                t.send("/effort low\r/effort default\rfinal\r")
                t.finished(3)
                assert srv.requests[-1]["model"] == "new-mini"
                assert not {"reasoning", "reasoning_effort"}.intersection(
                    srv.requests[-1]
                )
                assert srv.catalogs == [("/v1/models", "Bearer fixture")] * 2
                assert len(list(home.glob(".tny/**/session.json"))) == (
                    wire == "responses"
                )
    print(
        "ok  live model catalog ordering, refresh, effort choices and continuity on both wires"
    )


def test_model_delay():
    with workspace() as (_, ws, env, srv), terminal(BIN, ws, env) as t:
        srv.catalog = {"data": [{"id": "live-new"}]}
        srv.release.clear()
        t.send("/model li\t")
        t.expect("Tab queued")
        assert srv.started.wait(5)
        t.send("ve")
        t.expect("> /model live")
        srv.release.set()
        t.expect("› live-new")
        assert "> /model live-new" not in t.screen()
        srv.started.clear()
        srv.release.clear()
        t.send("\x03")
        t.expect("@ files")
        t.send("/model li\t")
        t.expect("Tab queued")
        assert srv.started.wait(5)
        srv.release.set()
        t.expect("> /model live-new")
        assert not srv.requests
        t.send("\r")
        t.expect("model live-new")
        srv.started.clear()
        srv.release.clear()
        t.send("/model \t")
        assert srv.started.wait(5)
        t.send("\x03no wait\r")
        t.finished(1)
        assert user(srv) == "no wait" and srv.requests[-1]["model"] == "live-new"
        srv.release.set()
        srv.catalog_status = 503
        srv.catalog = {"error": {"message": "DO-NOT-DISPLAY"}}
        t.send("/model\r")
        t.expect("models unavailable · HTTP 503")
        t.send("private/model\r/effort max\rcheck\r")
        t.finished(2)
        assert srv.requests[-1]["model"] == "private/model"
        assert srv.requests[-1]["reasoning"]["effort"] == "max"
        assert "DO-NOT-DISPLAY" not in t.tmux("capture-pane", "-p", "-S", "-")
    print(
        "ok  slow catalog edits, cancellation, unavailable provider and manual model IDs"
    )


def test_catalog_failures():
    with workspace() as (_, ws, env, srv):
        with terminal(BIN, ws, env, "--model", "original") as t:
            for status, body, reason in [
                (302, {}, "HTTP 302"),
                (200, {"data": "invalid"}, "invalid model list"),
                (200, {"data": [{"id": "bad\r/quit"}]}, "no available models"),
            ]:
                srv.catalog_status = status
                srv.catalog = body
                t.send("/model\r")
                t.expect("models unavailable · " + reason)
                t.send("\x03")
                t.expect("@ files")
            assert srv.catalogs == [("/v1/models", "Bearer fixture")] * 3
            t.send("\x1b[200~/model pasted\x1b[201~\r")
            t.finished(1)
            assert user(srv) == "/model pasted"
            assert srv.requests[-1]["model"] == "original"
            assert len(srv.catalogs) == 3
        # A custom endpoint cannot receive a ChatGPT bearer, even for a GET.
        del env["OPENAI_API_KEY"]
        with terminal(BIN, ws, env) as t:
            t.send("/model\r")
            t.expect("set an API key for this endpoint")
            assert len(srv.catalogs) == 3
    print(
        "ok  model lookup ignores redirects, rejects invalid lists and respects literal paste"
    )


def test_turn_stats():
    for wire, flags, cols in [("responses", [], 100), ("chat", ["--ephemeral"], 46)]:
        with (
            workspace() as (home, ws, env, srv),
            terminal(BIN, ws, env, "--wire-api", wire, *flags, cols=cols, rows=15) as t,
        ):
            srv.commands = ["printf hello"]
            srv.usage = [(100, 3, 100), (300, 4, 0), (11, 2, 11)]
            t.send("use a tool\r")
            t.finished(2)
            t.expect("400 in 7 out · cache 25% hit 75% miss")
            t.send("/sta\rnext turn\r")
            t.finished(3)
            t.expect("11 in 2 out · cache 100% hit 0% miss")
            t.send("no usage\r")
            t.finished(4)
            t.expect("tokens n/a")
            t.expect("cache n/a")
            history = t.tmux("capture-pane", "-p", "-S", "-")
            before = history.split(" tok/s")
            assert len(before) == 4 and "n/a tok/s" in history, history
            assert history.count("first ") == history.count("total ") == 3, history
            for i, section in enumerate(before[:-1], 2):
                assert f"FINISHED-{i}" in section, history
            assert "tok/s" not in json.dumps(srv.requests)
            for saved in home.glob(".tny/**/session.json"):
                assert "tok/s" not in saved.read_text()
    print(
        "ok  one footer per turn in scrollback, with fresh tokens and weighted cache rates"
    )


def test_scrollback():
    with (
        workspace() as (_, ws, env, server),
        terminal(BIN, ws, env, cols=90, rows=18) as t,
    ):
        assert t.tmux("display-message", "-p", "#{alternate_on}").strip() == "0"
        for word in ("first", " exchange"):
            t.send(word)
            t.expect(word)
        assert t.tmux("display-message", "-p", "#{history_size}").strip() == "0"
        server.reply.clear()
        t.send("\r")
        t.expect("ctrl-c interrupt")
        server.reply.set()
        t.finished(1)
        server.catalog = {
            "data": [
                {
                    "id": f"gpt-family-{i}",
                    "name": f"Long model name for resizing panes {i}",
                }
                for i in range(7)
            ]
        }
        t.send("/model\r")
        t.expect("› gpt-family-0")
        t.size(44, 13)
        t.send("\x1b[B")
        t.expect("› gpt-family-1")
        t.size(90, 20)
        t.send("\x03")
        t.expect("@ files")
        t.send('!i=0; while [ "$i" -lt 55 ]; do echo "row-$i-end"; i=$((i+1)); done\r')
        t.expect("shell output attached")
        assert "row-0-end" not in t.screen()
        for _ in range(3):
            t.send("/re")
            t.expect("quote a previous chat")
            t.send("\x03")
            t.expect("shell output attached")
        t.send("/clear\rsecond exchange\r")
        t.finished(2)
        # Check actual scrollback, not only a log of bytes written to the PTY.
        history = t.tmux("capture-pane", "-p", "-S", "-").splitlines()
        for line in (
            "▞▚ first exchange",
            "FINISHED-1",
            "▞▚ second exchange",
            "FINISHED-2",
        ):
            assert history.count(line) == 1, history
        assert [line for line in history if line.startswith("row-")] == [
            f"row-{i}-end" for i in range(55)
        ]
        for transient in (
            "ctrl-c interrupt",
            "quote a previous chat",
            "/model",
            "gpt-family",
        ):
            assert not any(transient in line for line in history), history
        assert len(server.requests) == 2
    print(
        "ok  native terminal scrollback preserves turns and long shell output without menus"
    )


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
        test_home_scan()
        test_search_retry()
        test_late_scan()
        test_scrollback()
        test_turn_stats()
        test_slash_return()
        test_model_options()
        test_model_delay()
        test_catalog_failures()
