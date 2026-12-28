"""Run the installed binary against independent protocol peers."""

import base64
import contextlib
import fcntl
import hashlib
import json
import os
import pathlib
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from terminal import tap, terminal

BIN = pathlib.Path(sys.argv[1]).resolve()
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def reply(self, value, mime="application/json"):
        data = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def events(self, *events):
        data = b"".join(
            (
                ("event: " + event["type"] + "\r\n" if "type" in event else "")
                + "data: "
                + json.dumps(event, ensure_ascii=False)
                + "\r\n\r\n"
            ).encode()
            for event in events
        )
        self.reply(data, "text/event-stream")

    def do_GET(self):
        try:
            self.server.handle_fixture(self)
        except (
            AssertionError,
            ValueError,
            OSError,
            KeyError,
            IndexError,
            TypeError,
        ) as exc:
            self.server.errors.append(exc)
            self.close_connection = True

    do_POST = do_GET
    do_DELETE = do_GET

    def body(self):
        return json.loads(self.rfile.read(int(self.headers["Content-Length"])))


@contextlib.contextmanager
def service(handler, *, openai=False):
    with (
        tempfile.TemporaryDirectory() as path,
        ThreadingHTTPServer(("127.0.0.1", 0), Handler) as srv,
    ):
        root = pathlib.Path(path)
        srv.handle_fixture = handler
        srv.errors = []
        base = f"http://127.0.0.1:{srv.server_port}"
        env = {
            "PATH": os.environ["PATH"],
            "HOME": path,
            "LANG": "C.UTF-8",
            "TERM": "xterm-256color",
            "OPENAI_BASE_URL": base + "/v1",
            "OPENAI_API_KEY": "test-openai",
            "ANTHROPIC_BASE_URL": base,
            "ANTHROPIC_API_KEY": "test-claude",
        }
        if openai:
            env["TNY_OPENAI_OAUTH_ISSUER"] = base
        thread = threading.Thread(
            target=srv.serve_forever, kwargs={"poll_interval": 0.02}
        )
        thread.start()
        try:
            yield root, env
        finally:
            srv.shutdown()
            thread.join()
            if srv.errors:
                raise srv.errors[0]


def cli(root, env, *args, data=b"", status=0):
    check = shlex.split(os.environ.get("TNY_MEMCHECK", ""))
    r = subprocess.run(
        [*check, BIN, *args],
        env=env,
        cwd=root,
        input=data,
        capture_output=True,
        # Only stops a hang. A busy machine can take long for a large file.
        timeout=120,
        check=False,
    )
    assert r.returncode == status, (r.returncode, r.stdout[:150], r.stderr[:500])
    return r


def plain_user():
    """The command that runs Tiny under normal permission checks, if any."""
    if os.geteuid() != 0:
        return [BIN]
    # Root passes every permission check unless it gives that up.
    if sys.platform == "linux" and shutil.which("setpriv"):
        drop = "-dac_override,-dac_read_search"
        return ["setpriv", "--bounding-set", drop, BIN]
    print("skip  permission checks, run as a regular user or add setpriv")
    return None


def fail_deletion(root, env, directory, *args):
    """Run Tiny on a tree that is too deep for its limit of open files."""
    (directory / ("d/" * 64)).mkdir(parents=True)
    run = subprocess.run(
        ["sh", "-c", 'ulimit -n 40; exec "$@"', "sh", BIN, *args],
        env=env,
        cwd=root,
        capture_output=True,
        timeout=15,
        check=False,
    )
    assert run.returncode == 1 and b"Too many open files" in run.stderr, run.stderr
    assert directory.exists()
    return run.stderr.decode()


def ask(root, env, *args):
    return json.loads(cli(root, env, "ask", "--json", *args).stdout)


def answer(h, text):
    h.reply(
        {
            "status": "completed",
            "output": [
                {"type": "message", "content": [{"type": "output_text", "text": text}]}
            ],
        }
    )


def call(h, command, tag="terminal_1"):
    h.reply(
        {
            "status": "completed",
            "output": [
                {
                    "type": "function_call",
                    "call_id": tag,
                    "name": "terminal",
                    "arguments": json.dumps({"command": command}),
                }
            ],
        }
    )


def test_continue():
    with service(lambda h: answer(h, "ok")) as (root, env):
        for flag in ("--continue", "-c"):
            empty = cli(root, env, "ask", flag, "hello", status=1)
            assert b"no saved foreground session" in empty.stderr
            cli(root, env, flag, "--resume", "last", status=2)
            cli(root, env, flag, "--agent", "reviewer", status=2)
        first = ask(root, env, "first")["session_id"]
        second = ask(root, env, "second")["session_id"]
        assert first != second
        assert ask(root, env, "-c", "latest")["session_id"] == second
        ephemeral = cli(root, env, "ask", "-c", "--ephemeral", "more", status=1)
        assert b"cannot resume in ephemeral mode" in ephemeral.stderr
        ui = cli(root, env, "ask", "--ui", "--continue", data=b"more", status=1)
        assert b"explicit session ID" in ui.stderr
        assert ask(root, env, "--resume", first, "again")["session_id"] == first
        other = root / "other"
        other.mkdir()
        ask(other, env, "another workspace")
        for flag in ("--continue", "-c"):
            assert ask(root, env, flag, "more")["session_id"] == first
        with terminal(BIN, root, env, "-c"):
            busy = cli(root, env, "ask", "--continue", "more", status=1)
            assert b"session busy" in busy.stderr
    print("ok  continue most recently used foreground session")


def test_remove_session():
    with service(lambda h: answer(h, "ok")) as (root, env):
        first = ask(root, env, "first")["session_id"]
        second = ask(root, env, "second")["session_id"]
        other = root / "other"
        other.mkdir()
        foreign = ask(other, env, "another workspace")["session_id"]
        runs = root / ".tny/runs"

        def listed(cwd=root):
            return json.loads(cli(cwd, env, "sessions", "--json").stdout)

        def refused(expected, *args):
            run = cli(root, env, "sessions", "remove", *args, status=1)
            assert expected.encode() in run.stderr, run.stderr
            assert not run.stdout
            assert listed() == [second, first] and listed(other) == [foreign]

        names = ["missing", foreign, first[:8], "*", "all", "last", f"../runs/{first}"]
        for name in names:
            refused("unknown session", name)
        refused("use tny sessions remove ID")
        refused("use tny sessions remove ID", first, second)
        with terminal(BIN, root, env, "--resume", first):
            refused("session busy", first)
            refused("close it first", first)
        run = cli(root, env, "sessions", "remove", first)
        assert run.stdout == f"removed session {first}\n".encode()
        assert not (runs / first).exists()
        assert listed() == [second] and listed(other) == [foreign]
        cli(root, env, "session", first, status=1)
        cli(root, env, "ask", "--resume", first, "again", status=1)
        assert not (runs / first).exists()
        # A deletion that stopped partway does not break listing or resuming,
        # and running it again finishes it.
        (runs / second / "events.jsonl").unlink()
        assert listed() == []
        cli(root, env, "ask", "--resume", second, "again", status=1)
        third = ask(root, env, "third")["session_id"]
        assert ask(root, env, "--continue", "more")["session_id"] == third
        cli(root, env, "sessions", "remove", second)
        assert not (runs / second).exists()
        # Nor does a session without its metadata.
        (runs / third / "session.json").unlink()
        assert listed() == []
        # A turn that failed before its first message still named its session,
        # and so did a goal that could not start.
        nokey = {k: v for k, v in env.items() if k != "OPENAI_API_KEY"}
        failed = cli(root, nokey, "ask", "--json", "hello", status=1)
        unsent = json.loads(failed.stdout)["session_id"]
        goal = json.loads(cli(root, nokey, "goals", "--json", "add", "G").stdout)["id"]
        cli(root, nokey, "goals", "run")
        shown = cli(root, nokey, "goals", "--json", "show", goal).stdout
        planner = json.loads(shown)["runs"][0]["session"]
        cli(root, env, "sessions", "remove", planner, status=1)
        cli(root, env, "goals", "cancel", goal)
        for session in [unsent, planner]:
            cli(other, env, "sessions", "remove", session, status=1)
            assert (runs / session / "events.jsonl").exists()
            assert listed() == []
            cli(root, env, "sessions", "remove", session)
            assert not (runs / session).exists()
    print("ok  remove one saved session of this workspace, never one in use")


def test_interrupted_session_removal():
    commands = []

    def fixture(h):
        h.body()
        if commands:
            call(h, commands.pop())
        else:
            answer(h, "ok")

    with service(fixture) as (root, env):
        other = root / "other"
        other.mkdir()
        victim = ask(root, env, "victim")["session_id"]
        directory = root / ".tny/runs" / victim
        info = (directory / "session.json").read_text()

        def send(*args):
            commands.append(f"tny peer send {victim} 'private text'")
            return ask(root, env, *args)["tool_calls"][0]["output"]

        def remove(cwd=root, status=0):
            return cli(cwd, env, "sessions", "remove", victim, status=status)

        assert "sent" in send("send")
        (letter,) = (root / ".tny").glob(f"workspaces/*/mail/{victim}/*.json")
        mail, text = letter.parent, letter.read_text()

        # Unread mail does not turn a path into the name of a stopped removal.
        jobs = mail.parent.parent / "jobs"
        jobs.mkdir()
        run = cli(root, env, "sessions", "remove", "../jobs", status=1)
        assert b"unknown session" in run.stderr and jobs.exists()

        # Deleting a link would leave the data that it leads to.
        for path in [directory, mail]:
            path.rename(root / "moved")
            path.symlink_to(root / "moved")
            refused = remove(status=1).stderr
            assert b"is a link" in refused and b"with its folder, then" in refused
            assert (directory / "events.jsonl").exists() and letter.exists()
            path.unlink()
            (root / "moved").rename(path)

        # A session in use loses nothing, not even its mail and attachments.
        blob = directory / "blobs/attachment"
        blob.parent.mkdir(exist_ok=True)
        blob.write_text("kept")
        with (directory / "events.jsonl").open("a") as log:
            fcntl.flock(log, fcntl.LOCK_EX)
            assert b"session busy" in remove(status=1).stderr
        assert blob.exists() and letter.exists()
        shutil.rmtree(blob.parent)

        # Stopped before the last step on the session, then on its mail.
        for name in ["events.jsonl", "session.json"]:
            (directory / name).unlink()
        assert not list(directory.iterdir())
        if command := plain_user():
            directory.parent.chmod(0o555)
            run = subprocess.run(
                [*command, "sessions", "remove", victim],
                env=env,
                cwd=root,
                capture_output=True,
                timeout=15,
                check=False,
            )
            directory.parent.chmod(0o700)
            assert run.returncode == 1 and b"Permission denied" in run.stderr
            assert b"unknown session" not in run.stderr
        remove()
        assert not directory.exists() and not mail.exists()
        for left in [[], [letter]]:
            mail.mkdir()
            for path in left:
                path.write_text(text)
            assert b"unknown session" in remove(other, 1).stderr
            assert mail.exists()
            remove()
            assert not mail.exists()
        assert b"unknown session" in remove(status=1).stderr

        # Mail that cannot be deleted is reported, and a later run finishes.
        mail.write_text("not a directory")
        assert b"peer mail" in remove(status=1).stderr
        mail.unlink()
        mail.mkdir()
        remove()
        assert not mail.exists()

        # Senders can add letters while the removal deletes the others. One in
        # the way of the last step is likely, so a few rounds meet it.
        for _ in range(5):
            mail.mkdir()
            for n in range(1000):
                (mail / f"{n}.json").write_text(text)
            directory.mkdir()
            (directory / "session.json").write_text(info)
            with subprocess.Popen(
                [BIN, "sessions", "remove", victim], cwd=root, env=env
            ) as process:
                while directory.exists() and process.poll() is None:
                    pass
                with contextlib.suppress(FileNotFoundError):
                    for n in range(90):
                        (mail / f"late-{n}.json").write_text(text)
            assert process.returncode == 0
            assert not directory.exists() and not mail.exists()

        # Hold a sender at each read of the session list with a pipe.
        directory.mkdir()
        (directory / "events.jsonl").touch()
        pipe = root / "pipe"
        os.mkfifo(pipe)
        os.link(pipe, directory / "session.json")

        def reader():
            """Open the pipe for writing once a sender waits to read it."""
            deadline = time.monotonic() + 10
            while True:
                try:
                    return open(os.open(pipe, os.O_WRONLY | os.O_NONBLOCK), "w")
                except OSError:
                    assert time.monotonic() < deadline, "the list was not read"
                    time.sleep(0.02)

        with ThreadPoolExecutor(1) as pool:
            sender = pool.submit(send, "late")
            with reader() as file:
                file.write(info)
            deadline = time.monotonic() + 10
            while not list(mail.glob("*.json")):
                assert time.monotonic() < deadline
                time.sleep(0.02)
            with reader() as file:
                (directory / "session.json").unlink()
                (directory / "session.json").write_text(info)
                remove()
                # As if the message had been written just after the removal.
                mail.mkdir()
                letter.write_text(text)
                file.write(info)
            assert "just removed" in sender.result()
        assert not directory.exists() and not mail.exists()

        # Remove a session after `--resume` has found it. The list goes on to
        # another one behind it, where the pipe holds it.
        directory.mkdir()
        (directory / "session.json").write_text(info)
        (directory / "events.jsonl").touch()
        extra = 0
        while (
            last := [entry.name for entry in os.scandir(directory.parent)][-1]
        ) == victim:
            (directory.parent / f"z{extra}").mkdir()
            extra += 1
        held = directory.parent / last / "session.json"
        held.unlink(missing_ok=True)
        os.link(pipe, held)
        with ThreadPoolExecutor(1) as pool:
            resumed = pool.submit(
                cli, root, env, "ask", "--resume", victim, "more", status=1
            )
            with reader() as file:
                remove()
                file.write(info)
            assert b"unknown session" in resumed.result().stderr
        assert not directory.exists()
    print(
        "ok  an interrupted session removal can be finished, leaves no peer mail and is not undone by a resume"
    )


def test_unreadable_session():
    """A folder in place of the metadata fails to be read, for root as well."""
    commands = []

    def fixture(h):
        h.body()
        if commands:
            call(h, commands.pop())
        else:
            answer(h, "ok")

    with service(fixture) as (root, env):
        good = ask(root, env, "good")["session_id"]
        bad = ask(root, env, "bad")["session_id"]
        info = root / ".tny/runs" / bad / "session.json"
        info.unlink()
        info.mkdir()

        def refused(*args):
            return cli(root, env, *args, status=1).stderr.decode()

        # It could be the latest one, so nothing is left out or picked instead.
        for args in (["sessions"], ["ask", "--continue", "more"], ["session", "last"]):
            assert f"{bad}/session.json" in refused(*args), args
        # Its own name leads to the reason, and any other name does not.
        for args in (
            ["session"],
            ["agent", "show", "--resume"],
            ["sessions", "remove"],
        ):
            error = refused(*args, bad)
            assert f"{bad}/session.json" in error and "unknown" not in error, error
            error = refused(*args, "missing")
            assert "unknown session" in error and bad not in error, error
        assert info.is_dir()
        assert ask(root, env, "--resume", good, "more")["session_id"] == good
        # So do the commands that name a peer or a chat.
        for command, expected in [
            (f"tny peer recall {good}", "User · good"),
            (f"tny peer send {good} hello", "sent"),
            ("tny peer recall missing", "unknown peer"),
            ("tny peer send last hello", "unknown peer"),
        ]:
            commands.append(command)
            called = ask(root, env, "--resume", good, "go")["tool_calls"][0]
            assert expected in called["output"], called
            assert bad not in called["output"], called
        with terminal(BIN, root, env) as t:
            t.send("/resume missing\r")
            t.expect("unknown session")
            t.send("/recall missing\r")
            t.expect("unknown peer")
            t.send(f"/resume {good}\r")
            t.expect(f"> /resume {good}")
            assert bad not in t.screen()
    print("ok  a session that cannot be read is reported and hides no named one")


def test_failed_session_removal():
    with service(lambda h: answer(h, "ok")) as (root, env):
        session = ask(root, env, "hello")["session_id"]
        directory = root / ".tny/runs" / session
        info = directory / "session.json"
        text = info.read_text()
        # Try to fail on a folder that is listed after the metadata, so deleting
        # in that order would lose the metadata first. File systems list by
        # name, by age or by hash, so vary all of them.
        for n in range(100):
            stuck = directory / f"x{n}"
            stuck.mkdir()
            if n % 2:
                info.unlink()
                info.write_text(text)
            names = os.listdir(directory)
            if names.index(info.name) < names.index(stuck.name):
                break
        fail_deletion(root, env, stuck, "sessions", "remove", session)
        assert info.read_text() == text
        assert json.loads(cli(root, env, "sessions", "--json").stdout) == []
        cli(root, env, "sessions", "remove", session)
        assert not directory.exists()
    print("ok  a session removal that fails is reported and can be run again")


def test_controller():
    code = """
return function(e)
  if e.kind == "start" and e.text == "health" then
    return {run={"printf left; touch ready; while ! test -f other; do sleep 0.01; done",
                 "printf right; touch other; while ! test -f ready; do sleep 0.01; done"},parallel=true}
  elseif e.kind == "start" and e.text == "fault" then
    error("runtime failure")
  elseif #e.commands > 0 then
    return {run=e.commands}
  elseif e.kind == "results" then
    return {answer="changed: " .. table.concat(e.outputs," | ")}
  elseif e.kind == "reply" then
    return {answer=e.text}
  end
  return {infer=true}
end"""
    seen = []

    def fixture(h):
        assert h.path == "/v1/responses"
        req = h.body()
        assert [x["name"] for x in req["tools"]] == ["terminal"]
        seen.append(req)
        if len(seen) == 1:
            call(h, "tny agent show")
        elif len(seen) == 2:
            assert "return function(e)" in req["input"][-2]["output"]
            call(h, "tny agent apply <<'LUA'\n" + code + "\nLUA", "terminal_2")
        else:
            answer(h, "default again")

    with service(fixture) as (root, env):
        installed = ask(root, env, "teach yourself")
        sid = installed["session_id"]
        assert "changed: exit: 0\ninstalled" in installed["output"]
        command = ["--resume", sid]
        r = ask(root, env, *command, "health")
        assert len(seen) == 2 and r["usage"]["requests"] == 0
        assert r["output"] == "changed: exit: 0\nleft | exit: 0\nright"
        assert len(r["tool_calls"]) == 2
        bad = root / "bad.lua"
        bad.write_text("return function() while true do end end")
        cli(root, env, "ask", *command, "--harness", bad, "health", status=1)
        assert "changed" in ask(root, env, *command, "health")["output"]
        help_text = cli(root, env, "--help").stdout
        assert b"--agent <NAME|FILE>" in help_text and b"harness" not in help_text
        cli(root, env, "agent", "save", "doctor", *command)
        cli(root, env, "agent", "save", "../escape", *command, status=1)
        cli(root, env, "agent", "save", "doctor", "--agent", bad, status=1)
        assert cli(root, env, "agent", "list").stdout.strip() == b"doctor"
        cli(root, env, "ask", *command, "--agent", "doctor", "health", status=2)
        other = root / "elsewhere"
        other.mkdir()
        local = """return function(e)
  if #e.commands > 0 then return {run=e.commands} end
  return {answer="local"}
end"""
        (other / "doctor").write_text(local)
        (other / "local.lua").write_text(local)
        named = ask(other, env, "--agent", "doctor", "health")
        assert "changed" in named["output"]
        assert ask(other, env, "--agent", "./doctor", "health")["output"] == "local"
        cli(other, env, "agent", "save", "copy", "--agent", "local.lua")
        assert ask(other, env, "--agent", "copy", "health")["output"] == "local"
        legacy = cli(other, env, "harness", "show", "--harness", "doctor")
        assert legacy.stdout.decode() == local
        cli(other, env, "ask", "--agent", "missing", "health", status=1)
        assert ask(root, env, *command, "fault")["output"] == "default again"
        assert ask(root, env, *command, "health")["output"] == "default again"
        assert len(seen) == 4
        assert "changed" not in str(ask(root, env, "unrelated session"))
        with terminal(BIN, root, env) as t:
            t.send("/agent load doctor\r")
            t.expect("Controller installed")
            t.send("/agent save global\r")
            t.expect("Saved agent: global")
            t.send("/harness load copy\r")
            t.expect("Controller installed")
        assert "changed" in ask(other, env, "health")["output"]
        assert ask(root, env, *command, "health")["output"] == "default again"
    print(
        "ok  live controller install, parallel dependencies, resume, validation, fallback, isolation"
    )


def test_controller_steps():
    with service(lambda h: answer(h, "unexpected request")) as (root, env):
        agent = root / "steps.lua"
        agent.write_text("""
return function(e)
  if #e.commands > 0 then return {run=e.commands} end
  if e.step < 1025 then return {run={"tny context read 0"}} end
  return {answer="done"}
end""")
        args = ["--ephemeral", "--agent", agent, "count"]
        for flags in ([], ["--max-steps", "0"], ["--max-steps", "1025"]):
            report = ask(root, env, *flags, *args)
            assert report["output"] == "done" and report["usage"]["requests"] == 0
            assert len(report["tool_calls"]) == 1025
        stopped = cli(root, env, "ask", "--json", "--max-steps", "2", *args, status=1)
        report = json.loads(stopped.stdout)
        assert report["error"] == "step limit reached"
        assert len(report["tool_calls"]) == 2
    print("ok  Lua batches beyond 1024 and explicit step limits")


def test_definitions():
    def fixture(h):
        req = h.body()
        if not any(m.get("type") == "function_call_output" for m in req["input"]):
            call(h, "tny agent define --project analyst 'Analyze graphs'")
        else:
            answer(h, "saved")

    with service(fixture) as (root, env):
        other = root / "other"
        other.mkdir()

        def show(where, name):
            return cli(where, env, "agent", "show", name).stdout.decode()

        cli(root, env, "agent", "define", "--global", "audit", "First version")
        cli(root, env, "agent", "sync", "audit")
        cli(root, env, "agent", "extend", "audit", 'Check "local" invariants')
        cli(other, env, "agent", "define", "audit", "Updated version")
        assert "First version" in show(root, "audit")
        assert "Updated version" in show(root, "global:audit")
        assert "invariants" not in show(other, "audit")
        cli(root, env, "agent", "sync", "audit")
        updated = show(root, "project:audit")
        assert "Updated version" in updated and "invariants" in updated
        cli(root, env, "agent", "save", "audit", "--project", "--agent", "audit")
        cli(other, env, "agent", "define", "audit", "Third version")
        cli(root, env, "agent", "sync", "audit")
        assert show(root, "audit") == updated
        assert "Third version" in show(other, "audit")
        cli(root, env, "agent", "sync", "../audit", status=1)
        cli(other, env, "agent", "show", "project:audit", status=1)
        assert (
            ask(root, env, "create a specialist")["tool_calls"][0]["status"]
            == "success"
        )
        assert "Analyze graphs" in show(root, "project:analyst")
        with terminal(BIN, root, env) as t:
            t.send("/agent load analyst\r")
            t.expect("Controller installed")
            t.send("/agent save second --project\r")
            t.expect("Saved agent: second")
        assert show(root, "second") == show(root, "analyst")
        cli(other, env, "agent", "show", "second", status=1)
    print("ok  global sync, project instructions, overrides and saves from chat")


def test_chat_usage():
    # Some gateways repeat the final choice alongside usage instead of sending [].
    extra = {}
    args = ["--wire-api", "chat", "--model", "fixture", "--ephemeral", "check"]

    def fixture(h):
        assert h.path == "/v1/chat/completions"
        request = h.body()
        after = any(m["role"] == "tool" for m in request["messages"])
        reason = "stop" if after else "tool_calls"
        call = {
            "index": 0,
            "id": "task",
            "type": "function",
            "function": {
                "name": "terminal",
                "arguments": json.dumps({"command": "echo ok >> ran"}),
            },
        }
        content = {"content": "finished"} if after else {"tool_calls": [call]}
        usage = {
            "prompt_tokens": 12,
            "completion_tokens": 2,
            "prompt_tokens_details": {"cached_tokens": 3},
        }
        end = {
            "index": 0,
            "finish_reason": reason,
            "delta": {"role": "assistant", "content": ""},
        }
        h.events(
            {"choices": [{"index": 0, "delta": content}]},
            {"choices": [end]},
            {"choices": [{**end, **extra}], "usage": usage},
        )

    with service(fixture) as (root, env):
        data = ask(root, env, *args)
        assert data["output"] == "finished"
        assert data["usage"]["total_tokens"] == 28
        assert data["usage"]["cache_hit_percent"] == 25
        for extra in [
            {"delta": {"content": "late text"}},
            {"delta": {"tool_calls": [{"index": 0}]}},
            {"finish_reason": "length"},
        ]:
            failed = cli(root, env, "ask", *args, status=1)
            assert b"after finish" in failed.stderr
        assert (root / "ran").read_text() == "ok\n"
    print("ok  duplicate usage markers, strict stream boundaries and single dispatch")


def test_catalog():
    models = [
        {"id": "gpt-live-1.2", "created": 31},
        {"id": "gpt-realtime-2.1", "created": 30},
        {"id": "gpt-image-2", "created": 29},
        {"id": "gpt-6.3-astra", "created": 28},
        {"id": "next-mini", "created": 27},
        {"id": "next", "created": 26},
    ] + [{"id": f"model-{i}"} for i in range(50)]

    def fixture(h):
        assert h.path == "/v1/models"
        h.reply({"data": models})

    with service(fixture) as (root, env):
        raw = cli(root, env, "models").stdout.decode()
        assert "gpt-live-1.2" in raw and "model-49" in raw
        with terminal(BIN, root, env) as t:
            t.send("/mo\r")
            screen = t.expect("1/53 · ↑↓  enter apply")
            assert "› gpt-6.3-astra" in screen and "gpt-live" not in screen
            t.send("\r/ef\r")
            screen = t.expect("1/6 · ↑↓  enter apply")
            assert "none" not in screen and "minimal" not in screen
            t.send("\x1b[B\r")
            t.expect("effort low")
            t.send("/model next")
            t.expect("› next\n    next-mini")
            t.send("\r")
            t.expect("model next  ·  effort low")
        with terminal(
            BIN, root, env, "--provider", "local", "--base-url", env["OPENAI_BASE_URL"]
        ) as t:
            t.send("/model\r")
            assert "› gpt-live-1.2" in t.expect("1/56 · ↑↓  enter apply")
    print("ok  complete catalog, terminal model suggestions and Astra effort choices")


def test_messages():
    rounds = []

    def fixture(h):
        assert h.path == "/v1/messages"
        assert h.headers["Authorization"] == "Bearer test-claude" and h.headers.get(
            "anthropic-version"
        )
        req = h.body()
        rounds.append(req)
        assert req["stream"] and req["model"] == "claude-sonnet-4-6"
        assert req["tools"][0]["input_schema"]["required"] == ["command"]
        assert (
            req["messages"][0]["content"][0]["source"]["data"]
            == base64.b64encode(PNG).decode()
        )
        assert "tny context ~" not in req["system"]
        parts = req["messages"][-1]["content"]
        assert parts[-2]["cache_control"] == {"type": "ephemeral"}
        assert parts[-1]["text"].startswith("tny context ~")
        assert "cache_control" not in parts[-1]
        tool = len(rounds) == 1
        if not tool:
            assert rounds[0]["system"] == req["system"]
            assert "tny context ~" not in json.dumps(req["messages"][:-1])
            block = req["messages"][-1]["content"][0]
            assert (
                block["type"] == "tool_result" and block["content"] == "exit: 0\nclaude"
            )
            assert block["tool_use_id"] == "toolu_test" and not block["is_error"]
        start = {
            "id": "msg_test",
            "type": "message",
            "role": "assistant",
            "model": req["model"],
            "content": [],
            "stop_reason": None,
            "stop_sequence": None,
            "usage": {
                "input_tokens": 12,
                "cache_read_input_tokens": 20,
                "cache_creation_input_tokens": 8,
                "output_tokens": 1,
            },
        }
        block = (
            {"type": "tool_use", "id": "toolu_test", "name": "terminal", "input": {}}
            if tool
            else {"type": "text", "text": ""}
        )
        delta = (
            {
                "type": "input_json_delta",
                "partial_json": json.dumps({"command": "printf claude"}),
            }
            if tool
            else {"type": "text_delta", "text": "ready 🍂"}
        )
        h.events(
            {"type": "message_start", "message": start},
            {"type": "content_block_start", "index": 0, "content_block": block},
            {"type": "content_block_delta", "index": 0, "delta": delta},
            {"type": "content_block_stop", "index": 0},
            {
                "type": "message_delta",
                "delta": {
                    "stop_reason": "tool_use" if tool else "end_turn",
                    "stop_sequence": None,
                },
                "usage": {"output_tokens": 9},
            },
            {"type": "message_stop"},
        )

    with service(fixture) as (root, env):
        (root / "pic.png").write_bytes(PNG)
        r = ask(root, env, "--provider", "anthropic", "--attach", "pic.png", "inspect")
        assert r["output"] == "ready 🍂" and len(rounds) == 2
        u = r["usage"]
        assert (
            u["input_tokens"] == 80
            and u["output_tokens"] == 18
            and u["cache_hit_percent"] == 50
        ), u
        # An attachment that the wire cannot carry is refused before it is saved.
        saved = cli(root, env, "sessions", "--json").stdout
        (root / "clip.wav").write_bytes(b"mock audio")
        line = ["ask", "--provider", "anthropic", "--attach", "clip.wav", "hear"]
        refused = cli(root, env, *line, status=1)
        assert b"unsupported audio/wav" in refused.stderr
        # Nor does a pipe without a writer hold it up.
        os.mkfifo(root / "pipe.png")
        line = ["ask", "--provider", "anthropic", "--attach", "pipe.png", "look"]
        refused = cli(root, env, *line, status=1)
        assert b"expected a regular file" in refused.stderr
        assert cli(root, env, "sessions", "--json").stdout == saved and len(rounds) == 2
    print("ok  Anthropic Rust SDK stream, image, tool exchange and cache accounting")


def test_media():
    paths = []

    def fixture(h):
        paths.append((h.command, h.path))
        assert h.headers["Authorization"] == "Bearer test-openai"
        if h.path == "/v1/files":
            data = h.rfile.read(int(h.headers["Content-Length"]))
            assert (
                b"video/mp4" in data
                and b"user_data" in data
                and b"expires_after" in data
            )
            h.reply({"id": "file-42"})
        elif h.command == "DELETE":
            assert h.path == "/v1/files/file-42"
            h.reply({"deleted": True})
        elif len(paths) == 2:
            req = h.body()
            assert req["tools"] == [{"type": "video_read", "execution": "server"}]
            assert "video_read" in req["instructions"]
            assert "You are Tiny" not in str(req)
            video, audio, question = req["input"][0]["content"]
            assert video == {
                "type": "input_video_reference",
                "execution": "server",
                "file_id": "file-42",
            }
            assert audio["audio_url"].startswith("data:audio/wav;base64,")
            assert question["text"] == "extract the number"
            answer(h, json.dumps({"handoff": True, "text": "the number is 42"}))
        elif len(paths) == 4:
            req = h.body()
            assert [t["name"] for t in req["tools"]] == ["terminal"]
            assert req["input"][0]["role"] == "developer"
            assert "the number is 42" in str(req["input"]) and "file-42" not in str(req)
            call(h, "echo 42 > report")
        else:
            assert h.body()["input"][-1]["output"] == "exit: 0\n"
            answer(h, "saved")

    with service(fixture, openai=True) as (root, env):
        (root / "clip.mp4").write_bytes(b"mock video")
        (root / "clip.wav").write_bytes(b"mock audio")
        r = ask(
            root,
            env,
            "--attach",
            "clip.mp4",
            "--attach",
            "clip.wav",
            "extract the number",
        )
        assert r["output"] == "saved" and (root / "report").read_text() == "42\n"
        assert paths[2] == ("DELETE", "/v1/files/file-42")
        assert r["usage"]["requests"] == 3
    print("ok  native video/audio, automatic upload cleanup and workspace handoff")


class Realtime:
    def __init__(self, h):
        self.h = h
        assert h.headers["Authorization"] == "Bearer test-openai"
        assert h.path == "/v1/realtime?model=gpt-realtime-2.1"
        key = h.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        h.send_response(101)
        h.send_header("Connection", "Upgrade")
        h.send_header("Upgrade", "websocket")
        h.send_header(
            "Sec-WebSocket-Accept",
            base64.b64encode(hashlib.sha1(key.encode()).digest()).decode(),
        )
        h.end_headers()
        h.close_connection = True

    def send(self, kind, **payload):
        body = json.dumps({"type": kind, **payload}).encode()
        n = len(body)
        header = (
            bytes([129, n]) if n < 126 else bytes([129, 126]) + struct.pack(">H", n)
        )
        self.h.wfile.write(header + body)

    def receive(self, kind):
        read = self.h.rfile.read
        while True:
            op, length = read(2)
            assert op == 129 and length & 128
            n = length & 127
            if n == 126:
                n = struct.unpack(">H", read(2))[0]
            if n == 127:
                n = struct.unpack(">Q", read(8))[0]
            key = read(4)
            body = json.loads(bytes(v ^ key[i % 4] for i, v in enumerate(read(n))))
            if body["type"] == kind:
                return body
            assert body["type"] == "input_audio_buffer.append", body["type"]


def test_voice_disconnect():
    def fixture(h):
        ws = Realtime(h)
        ws.receive("session.update")
        ws.send("session.updated")
        ws.receive("input_audio_buffer.append")
        h.wfile.write(b"\x88\x02\x03\xe8")

    # The upstream audio pipe stays open until Tiny has fully shut down.
    check = shlex.split(os.environ.get("TNY_MEMCHECK", ""))
    with (
        service(fixture) as (root, env),
        subprocess.Popen(
            [*check, BIN, "voice", "--pcm"],
            env=env,
            cwd=root,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as proc,
    ):
        try:
            proc.stdin.write(b"\x10\x00" * 480)
            proc.stdin.flush()
            assert proc.wait(timeout=60 if check else 5) == 0, proc.stderr.read()
            assert b"listening" in proc.stderr.read()
        finally:
            if proc.poll() is None:
                proc.kill()
    print("ok  voice disconnect releases a still-open PCM reader")


def test_missing_device():
    def fixture(h):
        ws = Realtime(h)
        ws.receive("session.update")
        ws.send("session.updated")
        h.connection.settimeout(3)
        with contextlib.suppress(OSError):
            h.rfile.read(2)

    with service(fixture) as (root, env):
        env["PATH"] = str(root)
        r = cli(root, env, "voice", "--ephemeral", status=1)
        assert b"listening" not in r.stderr
        if sys.platform == "darwin":
            assert b"Privacy & Security" in r.stderr and b"SoX" not in r.stderr
        else:
            assert b"install sox" in r.stderr and b"os error 2" not in r.stderr
    print("ok  missing audio device or permission gives actionable instructions")


def test_voice_devices():
    # Only synthetic devices are visible to the recorder.
    samples = struct.pack("<h", 735) * 3000

    def fixture(h):
        ws = Realtime(h)
        ws.receive("session.update")
        ws.send("session.updated")
        frame = ws.receive("input_audio_buffer.append")
        captured = base64.b64decode(frame["audio"])
        assert 0 < len(captured) <= 960
        if sys.platform == "darwin":
            assert captured == b"\x12\x34" * 480
        ws.send("response.created")
        ws.send(
            "response.output_audio.delta",
            item_id="tts",
            content_index=0,
            delta=base64.b64encode(samples).decode(),
        )
        ws.send("response.output_audio_transcript.done", transcript="virtual playback")
        ws.send(
            "response.done",
            response={
                "status": "completed",
                "usage": {"input_tokens": 19, "output_tokens": 7},
            },
        )
        h.wfile.write(b"\x88\x02\x03\xe8")
        # Drain virtual microphone frames already in flight before disconnect.
        h.connection.settimeout(2)
        try:
            while h.rfile.read(4096):
                pass
        except (ConnectionError, TimeoutError):
            pass

    with service(fixture) as (root, env):
        if sys.platform == "darwin":
            env.update(PATH=str(root), ALLOW_TEST_MIC="1")
        else:
            config = root / "virtual.conf"
            config.write_text("""
pcm.tny {
  type asym
  capture.pcm { type null }
  playback.pcm {
    type file
    slave.pcm { type null }
    file "playback.raw"
    format "raw"
  }
}
""")
            env.update(AUDIODRIVER="alsa", AUDIODEV="tny", ALSA_CONFIG_PATH=str(config))
        r = cli(root, env, "voice", "--ephemeral")
        assert b"virtual playback" in r.stderr and b"19 in 7 out" in r.stderr
        playback = (root / "playback.raw").read_bytes()
        if sys.platform == "darwin":
            assert playback == samples
            assert (root / "closed").read_text() == "mic\nspeaker\n"
        else:
            assert samples in playback
    print("ok  microphone capture and speaker playback through virtual devices")


def test_voice(manual=False):
    audio = b"\x32\x00" * 24000
    spoken = b"\x07\x00" * 1200
    truncate = []
    complete = threading.Event()

    def fixture(h):
        if h.path == "/v1/responses":
            req = h.body()
            clip, question = req["input"][0]["content"]
            assert question["text"] == "summarize the sound"
            assert clip["format"] == {"type": "audio/pcm", "sample_rate": 24000}
            assert base64.b64decode(clip["audio_url"].split(",")[1]) == (
                audio if manual else audio[:960]
            )
            answer(h, "agent result")
            return
        ws = Realtime(h)
        session = ws.receive("session.update")["session"]
        assert session["audio"]["input"]["format"]["rate"] == 24000
        assert session["tools"][0]["name"] == "ask_agent"
        ws.send("session.updated")
        chunk = ws.receive("input_audio_buffer.append")
        assert base64.b64decode(chunk["audio"]) == audio[:960]
        if manual:
            ws.receive("input_audio_buffer.commit")
            ws.receive("response.create")
        else:
            ws.send("response.created")
            ws.send(
                "response.output_audio.delta",
                item_id="first",
                content_index=0,
                delta=base64.b64encode(b"\0" * 34000).decode(),
            )
            ws.send("input_audio_buffer.speech_started", audio_start_ms=0)
            rec = ws.receive("conversation.item.truncate")
            assert rec["item_id"] == "first" and rec["audio_end_ms"] < 700
            truncate.append(rec)
            ws.send("response.done", response={"status": "cancelled"})
            ws.send("input_audio_buffer.speech_stopped", audio_end_ms=20)
        ws.send(
            "conversation.item.input_audio_transcription.completed",
            transcript="Please inspect that",
        )
        ws.send("response.created")
        ws.send(
            "response.done",
            response={
                "status": "completed",
                "output": [
                    {
                        "type": "function_call",
                        "name": "ask_agent",
                        "arguments": json.dumps(
                            {"question": "summarize the sound", "include_audio": True}
                        ),
                        "call_id": "voice_1",
                    }
                ],
            },
        )
        reply = ws.receive("conversation.item.create")["item"]
        assert reply == {
            "type": "function_call_output",
            "call_id": "voice_1",
            "output": "agent result",
        }
        ws.receive("response.create")
        ws.send("response.created")
        if not manual:
            ws.send(
                "response.output_audio.delta",
                item_id="first",
                content_index=0,
                delta=base64.b64encode(b"STALE").decode(),
            )
        ws.send(
            "response.output_audio.delta",
            item_id="second",
            content_index=0,
            delta=base64.b64encode(spoken).decode(),
        )
        ws.send("response.output_audio_transcript.done", transcript="I heard it")
        ws.send(
            "response.done",
            response={
                "status": "completed",
                "usage": {
                    "input_tokens": 200,
                    "output_tokens": 23,
                    "input_token_details": {"cached_tokens": 40},
                },
            },
        )
        complete.set()
        h.wfile.write(b"\x88\x02\x03\xe8")

    with service(fixture) as (root, env):
        r = cli(root, env, "voice", "--pcm", data=audio)
        assert (manual or truncate) and complete.is_set()
        assert (
            r.stdout.endswith(spoken)
            and len(r.stdout) < 34000
            and b"STALE" not in r.stdout
        )
        assert b"Please inspect that" in r.stderr and b"I heard it" in r.stderr
        assert b"200 in 23 out" in r.stderr
    print(
        "ok  voice handoff on EOF"
        if manual
        else "ok  realtime PCM, interruption, stale playback suppression and Astra handoff"
    )


def test_peers():
    started = threading.Event()
    release = threading.Event()

    def fixture(h):
        req = h.body()
        q = [m["content"] for m in req["input"] if m.get("role") == "user"][-1]
        if q == "watch":
            started.set()
            assert release.wait(6)
            answer(h, "background concluded")
        elif q == "front":
            assert not release.is_set()
            answer(h, "foreground concluded")
        elif q == "inbox":
            outputs = [
                m["output"]
                for m in req["input"]
                if m.get("type") == "function_call_output"
            ]
            if not outputs:
                call(h, "tny peer inbox")
            else:
                assert "new note" in outputs[-1]
                answer(h, "note received")
        else:
            assert q.startswith("send ")
            if not any(m.get("type") == "function_call_output" for m in req["input"]):
                call(h, f"tny peer send {q[5:]} 'new note'")
            else:
                answer(h, "note sent")

    with service(fixture) as (root, env):
        with terminal(BIN, root, env, cols=106, rows=24) as t:
            t.send("/spawn watch\r")
            assert started.wait(4)
            t.send("front\r")
            t.expect("foreground concluded")
            assert "background concluded" not in t.screen()
            t.send("draft retained\x0e")
            release.set()
            t.expect("background concluded")
            t.send("\x10")
            t.expect("draft retained")
        sessions = json.loads(cli(root, env, "sessions", "--json").stdout)
        assert len(sessions) == 2
        assert (
            ask(root, env, "--resume", sessions[0], "send " + sessions[1])["output"]
            == "note sent"
        )
        assert (
            ask(root, env, "--resume", sessions[1], "inbox")["output"]
            == "note received"
        )
        # A live worker can move from slot 2 to slot 1 before the model replies.
        started.clear()
        release.clear()
        with terminal(BIN, root, env) as t:
            t.send("/spawn watch\r")
            assert started.wait(4)
            t.send("/close\r")
            t.expect("Agent closed")
            t.send("/close\r")
            t.expect("/stop before closing")
            release.set()
            t.expect_all("background concluded", "@ files")
            t.send("/rename Watcher\r/close\r")
            t.expect("Agent closed")
            t.send("/resume\r")
            t.expect("Watcher")
            t.send("Watch\r")
            t.expect("> /resume ")
    print(
        "ok  concurrent sessions, draft retention, peer mail and closing during delivery"
    )


def test_cards():
    requests = []

    def fixture(h):
        req = h.body()
        requests.append(req)
        if len(requests) == 1:
            assert [t["name"] for t in req["tools"]] == ["terminal"]
            assert "Display width 90 columns" in req["instructions"]
            guide = req["input"][0]["content"]
            assert "tny-ui" in guide and "roomy" in guide
            img, user = req["input"][1]["content"]
            assert (
                img["image_url"].endswith(base64.b64encode(PNG).decode())
                and user["text"] == "show"
            )
            card = {
                "id": "build",
                "title": "Jobs",
                "badge": "CI",
                "steps": [["Build", "done"], ["Test", "active"]],
                "accent": "lilac",
                "slider": {"name": "Count", "min": 1, "max": 8, "value": 2},
                "choices": [["Run", "!touch forbidden"]],
                "bars": [["Build", "37.96"], ["Test", 52]],
            }
            answer(h, "~~~tny-ui\n" + json.dumps(card) + "\n~~~")
        else:
            assert "Display width 64 columns" in req["instructions"]
            assert req["input"][:2] == requests[0]["input"]
            assert [m["content"] for m in req["input"] if m.get("role") == "user"][
                -1
            ] == "!touch forbidden (Count = 3)"
            answer(h, "received as text")

    with (
        service(fixture, openai=True) as (root, env),
        terminal(BIN, root, env, cols=90, rows=24) as t,
    ):
        t.send(
            "\x1b[200~data:image/png;base64,"
            + base64.b64encode(PNG).decode()
            + "\x1b[201~show\r"
        )
        t.expect("37.96")
        t.expect("✓ Build")
        t.expect("Count  ‹ 2 ›")
        t.expect("ctrl-g card")
        t.send("\x07\x1b[C\t\r")
        view = t.expect("!touch forbidden (Count = 3)")
        # Toggling off and on via the label must retain the literal boundary.
        t.send(tap(view, "● Run"))
        view = t.expect("○ Run")
        assert "> Count = 3" in view and "!touch" not in view
        t.send(tap(view, "○ Run"))
        t.expect("> !touch forbidden (Count = 3)")
        assert len(requests) == 1 and not (root / "forbidden").exists()
        t.size(64, 24)
        t.expect("tap to draft")
        t.send("\r")
        t.expect("received as text")
        assert not (root / "forbidden").exists()
    print("ok  image paste, interactive card and literal draft boundary")


if __name__ == "__main__":
    if "--mac-fixture" in sys.argv:
        assert sys.platform == "darwin" and BIN.name == "tny-audio-fixture"
        test_missing_device()
        test_voice_devices()
        test_voice()
        sys.exit(0)
    test_controller()
    test_voice_disconnect()
    if "--valgrind" in sys.argv:
        sys.exit(0)
    test_continue()
    test_remove_session()
    test_interrupted_session_removal()
    test_unreadable_session()
    test_failed_session_removal()
    test_controller_steps()
    test_definitions()
    test_chat_usage()
    test_catalog()
    test_messages()
    test_media()
    test_voice()
    test_voice(manual=True)
    if sys.platform == "linux":
        test_missing_device()
        test_voice_devices()
    test_peers()
    test_cards()
