"""Exercise the agent MCP server against a local Responses fixture."""

import fcntl
import json
import re
import select
import subprocess
import threading
import time
from contextlib import contextmanager
from http.client import HTTPConnection
from urllib.parse import urlsplit

from delegation import wait
from programmable import BIN, answer, call, cli, service
from ui_mcp import Client

HELLO = {
    "protocolVersion": "2025-11-25",
    "capabilities": {},
    "clientInfo": {"name": "test", "version": "1"},
}


@contextmanager
def server(root, env, *args):
    with subprocess.Popen(
        [BIN, "mcp", *args],
        cwd=root,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        bufsize=0,
    ) as process:
        try:
            yield process
        finally:
            process.stdin.close()
            if "--http" in args:
                process.terminate()
            try:
                code = process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                raise
            if "--http" not in args:
                assert code == 0, process.stderr.read()


def connect(process):
    client = Client(process)
    hello = client.reply(client.send("initialize", **HELLO))
    assert hello["serverInfo"]["name"] == "tny"
    assert hello["protocolVersion"] == HELLO["protocolVersion"]
    client.write(method="notifications/initialized")
    return client


def check_tools(listing):
    tools = {tool["name"]: tool for tool in listing["tools"]}
    assert set(tools) == {"tny_ask", "tny_job"}
    description = tools["tny_ask"]["description"]
    assert "Can execute commands and edit files" in description
    assert "ephemeral mode" in description and "session_id is null" in description
    assert "cannot resume" in description
    requirement = "a saved local workspace in auto permission mode"
    assert requirement in description
    schema = tools["tny_ask"]["inputSchema"]
    assert schema["required"] == ["prompt"]
    props = schema["properties"]
    assert set(props) == {"prompt", "background", "agent", "session_id", "witnesses"}
    assert "background=true" in props["witnesses"]["description"]
    assert props["witnesses"]["default"] == []
    assert props["background"]["default"] is False
    prompt = props["prompt"]["description"]
    assert "nonblank" in prompt and "at most 4 MiB in UTF-8 bytes" in prompt
    agent = props["agent"]["description"]
    assert "Saved agent name" in agent and "not a file path" in agent
    background = props["background"]["description"]
    assert "private Git snapshot" in background and "job ID for tny_job" in background
    assert requirement in background
    resume = props["session_id"]["description"]
    assert "foreground" in resume and "explicit saved session ID" in resume
    assert 'not "last" or a job ID' in resume
    assert "Omit agent" in resume and "background unset or false" in resume
    assert "Omit session_id to start fresh" in resume
    assert "ephemeral mode" in resume and "cannot resume" in resume
    job = tools["tny_job"]["inputSchema"]
    assert job["required"] == ["id"] and job["additionalProperties"] is False
    assert set(job["properties"]) == {"id", "action"}
    action = job["properties"]["action"]
    assert action["enum"] == ["show", "diff", "apply", "revert", "retry"]
    assert action["default"] == "show"
    assert "Review the diff before you apply" in action["description"]
    assert "action=diff before action=apply" in tools["tny_job"]["description"]
    return tools


def ask(client, **arguments):
    return client.reply(client.send("tools/call", name="tny_ask", arguments=arguments))


def watch(client, token, **arguments):
    """Ask with a progress token. Return the progress messages and the result."""
    ident = client.send(
        "tools/call",
        name="tny_ask",
        arguments=arguments,
        _meta={"progressToken": token},
    )
    messages, values = [], []
    while (message := client.receive()).get("method") == "notifications/progress":
        params = message["params"]
        assert set(params) == {"progressToken", "progress", "message"}, params
        assert params["progressToken"] == token
        values.append(params["progress"])
        messages.append(params["message"])
    assert message.get("id") == ident and "result" in message, message
    assert values == sorted(set(values)), values
    # Nothing may trail the response.
    assert client.reply(client.send("ping")) == {}
    return messages, message["result"]


def job(client, job_id, **arguments):
    arguments["id"] = job_id
    return client.reply(client.send("tools/call", name="tny_job", arguments=arguments))


def refused(result, message):
    assert result["isError"] and message in result["content"][0]["text"], result


def test_stdio():
    turns = 0

    def fixture(h):
        nonlocal turns
        turns += 1
        request = h.body()
        assert "Review carefully" in request["instructions"]
        if "follow up" in str(request["input"]):
            assert "first answer" in str(request["input"])
            answer(h, "second answer")
        else:
            answer(h, "first answer")

    with service(fixture) as (root, env):
        cli(root, env, "agent", "define", "reviewer", "Review carefully")
        with server(root, env) as process:
            client = connect(process)
            first = ask(client, prompt="review", agent="reviewer")["structuredContent"]
            assert first["output"] == "first answer"
            session = first["session_id"]
            assert session
            # Finder can leave this file beside the saved sessions.
            (root / ".tny/runs/.DS_Store").touch()
            assert session.encode() in cli(root, env, "sessions").stdout
            assert b"first answer" in cli(root, env, "session", session).stdout
            unknown = ask(client, prompt="go", session_id="missing")
            assert unknown["isError"]
            assert "unknown session for this workspace" in str(unknown["content"])
            result = ask(
                client, prompt="follow up", session_id=session, background=False
            )
            assert result["structuredContent"] == {
                "session_id": session,
                "output": "second answer",
            }
            assert ask(client, prompt=" ")["isError"]
            oversized = "x" * ((4 << 20) - 1) + "é"
            assert ask(client, prompt=oversized)["isError"]
            assert ask(client, prompt="read", agent="./file.lua")["isError"]
            for args in (
                {"session_id": "last"},
                {"session_id": session, "agent": "reviewer"},
                {"session_id": session, "background": True},
            ):
                assert ask(client, prompt="go", **args)["isError"]
            assert turns == 2
            assert json.loads(cli(root, env, "jobs", "list").stdout) == []
            assert client.reply(client.send("ping")) == {}


def test_server_modes():
    turns = 0

    def fixture(h):
        nonlocal turns
        turns += 1
        h.body()
        answer(h, "done")

    with service(fixture) as (root, env):
        with server(root, env) as process:
            saved = ask(connect(process), prompt="save")["structuredContent"]
            assert saved["session_id"]
        with server(root, env, "--ephemeral") as process:
            client = connect(process)
            fresh = ask(client, prompt="one turn")
            assert fresh["structuredContent"] == {"output": "done", "session_id": None}
            resume = ask(client, prompt="continue", session_id=saved["session_id"])
            assert resume["isError"]
            assert "cannot resume in ephemeral mode" in str(resume["content"])
        for args in (
            ("--ephemeral",),
            ("--permission-mode", "ask"),
            ("--remote", "host"),
        ):
            with server(root, env, *args) as process:
                result = ask(connect(process), prompt="task", background=True)
                assert result["isError"]
                assert "saved local workspace in auto permission mode" in str(
                    result["content"]
                )
        assert turns == 2
        assert not list(root.glob(".tny/workspaces/*/jobs/*"))


def test_progress():
    commands = {
        "echo one": "$ echo one",
        "printf '\x1b\t\r'\necho two\u2028three": "$ printf '? ?' echo two three",
        # Byte 200 falls inside a character, which is left out whole.
        "true " + "é" * 300: "$ true " + "é" * 97 + "…",
    }
    # A controller can start its largest batch all at once.
    batch = """
return function(e)
  if #e.commands > 0 then return {run=e.commands} end
  if e.kind == "results" then return {answer="batch done"} end
  local commands = {}
  for i = 1, 32 do commands[i] = "echo " .. i end
  return {run=commands, parallel=true}
end"""

    def fixture(h):
        request = h.body()
        done = sum(i.get("type") == "function_call_output" for i in request["input"])
        if "sleep" in str(request["input"]):
            call(h, "sleep 30", "slow")
        elif done < len(commands):
            call(h, list(commands)[done], f"terminal_{done}")
        else:
            answer(h, "model text stays private")

    with service(fixture) as (root, env), server(root, env) as process:
        client = connect(process)
        for token in ("tok", 7):
            messages, result = watch(client, token, prompt="run")
            assert result["structuredContent"]["output"] == "model text stays private"
            assert messages == list(commands.values()), messages
        session = result["structuredContent"]["session_id"]
        # Without a token the response is the only traffic.
        again = ask(client, prompt="run")["structuredContent"]
        assert again["session_id"] != session
        assert client.reply(client.send("ping")) == {}

        ident = client.send(
            "tools/call",
            name="tny_ask",
            arguments={"prompt": "sleep"},
            _meta={"progressToken": "stop"},
        )
        assert client.receive()["params"]["message"] == "$ sleep 30"
        client.write(method="notifications/cancelled", params={"requestId": ident})
        assert client.reply(client.send("ping")) == {}

        (root / "batch.lua").write_text(batch)
        with server(root, env, "--agent", "./batch.lua") as process:
            messages, result = watch(connect(process), "tok", prompt="run")
        assert result["structuredContent"]["output"] == "batch done"
        assert messages == [f"$ echo {i}" for i in range(1, 33)], messages


def test_delegate():
    """A long delegate is one command of its parent, so its own must be heard too."""

    def fixture(h):
        items = h.body()["input"]
        done = sum(i.get("type") == "function_call_output" for i in items)
        if "child task" in str([i for i in items if i.get("role") == "user"]):
            commands, text = ["echo one", "echo two"], "child done"
        else:
            commands = ["tny delegate worker 'child task'", "echo after"]
            text = "parent done"
        if done < len(commands):
            call(h, commands[done], f"terminal_{done}")
        else:
            answer(h, text)

    with service(fixture) as (root, env):
        cli(root, env, "agent", "define", "worker", "Work")
        with server(root, env) as process:
            messages, result = watch(connect(process), "tok", prompt="run")
    assert result["structuredContent"]["output"] == "parent done", result
    assert messages == [
        "$ tny delegate worker 'child task'",
        "$ echo one",
        "$ echo two",
        "$ echo after",
    ], messages


# The prompt is how many full batches to start. Built-in commands finish without ever
# letting other work run in between.
BURST = """
return function(e)
  if #e.commands > 0 then return {run=e.commands} end
  local batches = tonumber(e.text) or 0
  if e.step == batches then return {run={"touch ended"}} end
  if e.step > batches then return {answer="done"} end
  local commands = {}
  for i = 1, 32 do commands[i] = "tny context list " .. e.step * 32 + i end
  return {run=commands}
end"""
# The server queues this many updates for a client that has fallen behind.
QUEUE = 4096


@contextmanager
def burst():
    with service(lambda h: None) as (root, env):
        (root / "burst.lua").write_text(BURST)
        with server(root, env, "--ephemeral", "--agent", "./burst.lua") as process:
            yield connect(process), root / "ended"


def announced(batches):
    commands = [f"$ tny context list {i}" for i in range(1, batches * 32 + 1)]
    return [*commands, "$ touch ended"]


def test_quick_commands():
    """A client that keeps up hears of every command, however quickly they start."""
    asks, batches = 6, 4
    with burst() as (client, _):
        # Far more than the queue holds, so the updates must go out during the turn.
        messages, result = watch(client, "alone", prompt="150")
        assert result["structuredContent"]["output"] == "done", result
        assert messages == announced(150), len(messages)

        waiting = {}
        for token in range(asks):
            ident = client.send(
                "tools/call",
                name="tny_ask",
                arguments={"prompt": str(batches)},
                _meta={"progressToken": token},
            )
            waiting[ident] = token
        updates = {token: [] for token in range(asks)}
        while waiting:
            message = client.receive()
            if message.get("method") == "notifications/progress":
                params = message["params"]
                assert params["progressToken"] in waiting.values(), message
                updates[params["progressToken"]].append(params["message"])
            else:
                result = message["result"]["structuredContent"]
                assert result["output"] == "done", message
                token = waiting.pop(message["id"])
                assert updates[token] == announced(batches), len(updates[token])
        assert client.reply(client.send("ping")) == {}


def test_full_queue():
    """A stuck client misses updates past a full queue, and the turn still ends."""
    batches = QUEUE // 32 + 4
    with burst() as (client, ended):
        # Unread listings fill the pipe ahead of the updates.
        listings = {client.send("tools/list") for _ in range(100)}
        ident = client.send(
            "tools/call",
            name="tny_ask",
            arguments={"prompt": str(batches)},
            _meta={"progressToken": "tok"},
        )
        deadline = time.monotonic() + 120
        while not ended.exists():
            assert time.monotonic() < deadline, "the turn waits for its client"
            time.sleep(0.05)
        updates = []
        while (message := client.receive()).get("id") != ident:
            if message.get("method") == "notifications/progress":
                updates.append(message["params"]["message"])
            else:
                listings.remove(message["id"])
        assert message["result"]["structuredContent"]["output"] == "done", message
        assert updates == announced(batches)[: len(updates)]
        assert QUEUE <= len(updates) < batches * 32, len(updates)
        assert not listings and client.reply(client.send("ping")) == {}


def test_stuck_client():
    """A client that stops reading must not hold up a turn or its cancellation."""
    steps = 40
    reached = threading.Event()

    def fixture(h):
        request = h.body()
        done = sum(i.get("type") == "function_call_output" for i in request["input"])
        if "resume" in str(request["input"]):
            answer(h, "resumed")
        elif "sleep" in str(request["input"]) and done:
            # The test cancels at once, which would break an unfinished reply.
            call(h, "sleep 30", "slow")
            reached.set()
        elif done < steps:
            call(h, f"echo {done}", f"terminal_{done}")
        else:
            reached.set()
            answer(h, "finished")

    with service(fixture) as (root, env), server(root, env) as process:
        client = connect(process)

        def start(prompt):
            reached.clear()
            ident = client.send(
                "tools/call",
                name="tny_ask",
                arguments={"prompt": prompt},
                _meta={"progressToken": prompt},
            )
            assert reached.wait(10)
            return ident

        def released():
            """Wait until another process can take the latest session."""
            deadline = time.monotonic() + 10
            while subprocess.run(
                [BIN, "ask", "--continue", "resume"],
                cwd=root,
                env=env,
                capture_output=True,
                check=False,
            ).returncode:
                assert time.monotonic() < deadline, "the turn still holds its session"
                time.sleep(0.05)

        # Unread listings fill the pipe ahead of everything below.
        listings = {client.send("tools/list") for _ in range(100)}
        finished = start("run")
        released()
        cancelled = start("sleep")
        client.write(method="notifications/cancelled", params={"requestId": cancelled})
        released()

        # Reading again finds every update, then the response, and nothing for the
        # cancelled call.
        last = client.send("ping")
        updates, answered = [], set()
        while not {finished, last} <= answered:
            message = client.receive()
            if message.get("method") == "notifications/progress":
                assert finished not in answered, message
                assert message["params"]["progressToken"] == "run", message
                updates.append(message["params"]["message"])
            else:
                answered.add(message["id"])
        assert answered == {*listings, finished, last}, answered
        assert updates == [f"$ echo {i}" for i in range(steps)], updates
        assert client.reply(client.send("ping")) == {}


def test_cancel_between_commands():
    """A cancel during a built-in command keeps the rest of its reply from starting."""
    commands = []

    def fixture(h):
        items = h.body()["input"]
        if any(i.get("type") == "function_call_output" for i in items):
            answer(h, "resumed")
        elif "edit task" in str(items):
            call(h, "echo changed > file")
        else:
            calls = [
                {
                    "type": "function_call",
                    "call_id": f"terminal_{i}",
                    "name": "terminal",
                    "arguments": json.dumps({"command": command}),
                }
                for i, command in enumerate(commands)
            ]
            h.reply({"status": "completed", "output": calls})

    with service(fixture) as (root, env):
        project = root / "project"
        project.mkdir()
        target = project / "file"
        target.write_text("original\n")
        with server(project, env) as process:
            client = connect(process)
            queued = ask(client, prompt="edit task", background=True)
            name = queued["structuredContent"]["id"]
            assert wait(project, env, name)["changes"]
            commands += [
                f"tny jobs apply {name}",
                "tny memory set late yes",
                "touch late",
            ]

            def events(kind):
                lines = journal.read_text().splitlines(keepends=True)
                items = [json.loads(line) for line in lines if line.endswith("\n")]
                return [item for item in items if item["event"] == kind]

            def until(ready):
                limit = time.monotonic() + 30
                while not (found := ready()):
                    assert time.monotonic() < limit, "the turn did not get there"
                    time.sleep(0.01)
                return found

            def journals():
                return set(root.glob(".tny/runs/*/events.jsonl"))

            for _ in range(5):
                before = journals()
                with next(root.glob(f".tny/**/jobs/{name}/lock")).open("a") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX)
                    arguments = {"prompt": "run"}
                    turn = client.send(
                        "tools/call", name="tny_ask", arguments=arguments
                    )
                    (journal,) = until(lambda seen=before: journals() - seen)
                    until(lambda: events("dispatch"))
                    client.write(
                        method="notifications/cancelled", params={"requestId": turn}
                    )
                    ping = client.send("ping")
                    while client.receive()["id"] != ping:
                        pass
                    # The apply gives up after two seconds. On a very slow machine
                    # that can come before the cancel, which then proves nothing,
                    # or just before the lock is free, so that nothing changes.
                    roles = [event["message"]["role"] for event in events("message")]
                until(lambda: events("finish"))
                if "tool" not in roles and target.read_text() == "changed\n":
                    break
            assert "tool" not in roles, "no cancel reached a waiting apply"

            assert [event["command"] for event in events("dispatch")] == commands[:1]
            # The command in progress did finish, and the session can go on.
            assert target.read_text() == "changed\n"
            session = journal.parent.name
            # The turn lets go of the session just after its last record.
            until(lambda: "resumed" in str(ask(client, prompt="x", session_id=session)))
            text = cli(project, env, "session", session).stdout.decode()
            assert text.count("interrupted (not started)") == 2, text


def test_permissions():
    def fixture(h):
        request = h.body()
        if any(i.get("type") == "function_call_output" for i in request["input"]):
            answer(h, "finished")
        else:
            call(h, "touch forbidden")

    with (
        service(fixture) as (root, env),
        server(root, env, "--permission-mode", "ask") as process,
    ):
        client = connect(process)
        assert ask(client, prompt="run")["structuredContent"]["output"] == "finished"
        assert not (root / "forbidden").exists()
        # A denied command never starts, so there is nothing to report.
        messages, result = watch(client, "tok", prompt="run")
        assert messages == [] and result["structuredContent"]["output"] == "finished"
        assert not (root / "forbidden").exists()


def test_job_actions():
    def fixture(h):
        request = h.body()
        done = any(i.get("type") == "function_call_output" for i in request["input"])
        prompt = str(request["input"])
        if "edit task" in prompt and not done:
            call(h, r"echo changed > file && printf 'caf\351\n' > latin1")
        elif (name := re.search(r"apply task (\w+)", prompt)) and not done:
            call(h, f"tny jobs apply {name[1]}")
        else:
            answer(h, "job result")

    with service(fixture) as (root, env):
        project = root / "project"
        project.mkdir()
        target = project / "file"
        target.write_text("original\n")
        latin1 = project / "latin1"

        def start(client, prompt):
            queued = ask(client, prompt=prompt, background=True)["structuredContent"]
            return wait(project, env, queued["id"])

        with server(project, env) as process:
            client = connect(process)
            edited = start(client, "edit task")
            assert edited["state"] == "done" and edited["changes"], edited
            plain = start(client, "read task")
            assert plain["state"] == "done" and not plain["changes"], plain
            name = edited["id"]
            for arguments in ({}, {"action": "show"}):
                assert job(client, name, **arguments)["structuredContent"] == edited
            diff = job(client, name, action="diff")["structuredContent"]
            assert set(diff) == {"id", "patch"} and diff["id"] == name
            assert "-original\n+changed\n" in diff["patch"]
            # Text that is not UTF-8 must stay reviewable, and apply must keep its bytes.
            assert "+caf\ufffd\n" in diff["patch"]
            shown = cli(project, env, "jobs", "diff", name).stdout.decode()
            assert "+caf\ufffd\n" in shown
            assert target.read_text() == "original\n" and not latin1.exists()

            refused(job(client, "missing", action="apply"), "unknown job")
            for action in ("diff", "apply", "revert"):
                result = job(client, plain["id"], action=action)
                refused(result, "job has no published changes")
            refused(job(client, name, action="retry"), "job already succeeded")
            refused(job(client, name, action={"apply": None}), "expected a string")
            assert target.read_text() == "original\n"

            target.write_text("mine\n")
            refused(job(client, name, action="apply"), "conflicting changes in")
            assert target.read_text() == "mine\n"
            target.write_text("original\n")

            applied = job(client, name, action="apply")["structuredContent"]
            assert applied["id"] == name and applied["state"] == "applied"
            assert target.read_text() == "changed\n"
            assert latin1.read_bytes() == b"caf\xe9\n"
            result = job(client, name, action="apply")
            refused(result, "job already in requested state")
            reverted = job(client, name, action="revert")["structuredContent"]
            assert reverted["id"] == name and reverted["state"] == "done"
            assert target.read_text() == "original\n" and not latin1.exists()

            # Another job that stopped partway must be finished or undone first.
            record = next(root.glob(f".tny/**/jobs/{plain['id']}/job.json"))
            saved = record.read_text()
            record.write_text(json.dumps({**json.loads(saved), "state": "applying"}))
            (record.parent / "files.json").write_text("[]")
            result = job(client, name, action="apply")
            refused(result, f"job {plain['id']} stopped partway")
            record.write_text(saved)

            # The server answers while more actions wait for a job than it has
            # threads.
            waiting = set()
            with next(root.glob(f".tny/**/jobs/{name}/lock")).open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                for _ in range(8):
                    arguments = {"id": name, "action": "apply"}
                    params = {"name": "tny_job", "arguments": arguments}
                    waiting.add(client.send("tools/call", **params))
                # The first ones can get through before every thread is taken.
                for _ in range(8):
                    ping = client.send("ping")
                    assert client.receive()["id"] == ping
                    time.sleep(0.05)
            done = [client.receive() for _ in waiting]
            assert {message["id"] for message in done} == waiting
            assert sum(not message["result"].get("isError") for message in done) == 1
            job(client, name, action="revert")
            assert target.read_text() == "original\n"

            # The same goes for agents that run the command in their turns.
            with next(root.glob(f".tny/**/jobs/{name}/lock")).open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                turns = {
                    client.send(
                        "tools/call",
                        name="tny_ask",
                        arguments={"prompt": f"apply task {name}"},
                        _meta={"progressToken": token},
                    )
                    for token in range(3)
                }
                for _ in turns:
                    progress = client.receive()
                    assert progress.get("method") == "notifications/progress", progress
                    message = progress["params"]["message"]
                    assert message == f"$ tny jobs apply {name}"
                for _ in range(8):
                    ping = client.send("ping")
                    assert client.receive()["id"] == ping
                    time.sleep(0.05)
            assert {client.receive()["id"] for _ in turns} == turns
            assert target.read_text() == "changed\n"
            job(client, name, action="revert")
            assert target.read_text() == "original\n"

        with server(project, env, "--permission-mode", "ask") as process:
            client = connect(process)
            assert job(client, name)["structuredContent"] == edited
            assert job(client, name, action="diff")["structuredContent"] == diff
            for action in ("apply", "revert", "retry"):
                result = job(client, name, action=action)
                refused(result, f"--permission-mode ask refuses job {action}")
            assert target.read_text() == "original\n"
            assert job(client, name)["structuredContent"] == edited

        with server(project, env, "--ephemeral") as process:
            client = connect(process)
            for action in ("show", "diff", "apply"):
                result = job(client, name, action=action)
                refused(result, "jobs disabled in ephemeral mode")

        # JSON accepts NUL, but the worker's --model argument cannot contain it.
        settings = root / ".tny/settings.json"
        settings.write_text(json.dumps({"openai": {"model": "bad\0model"}}))
        with server(project, env) as process:
            client = connect(process)
            failed = ask(client, prompt="read task", background=True)
            assert failed["isError"]
            name = failed["structuredContent"]["id"]
            result = job(client, name, action="retry")
            assert result["isError"]
            status = result["structuredContent"]
            assert status["id"] == name and status["state"] == "failed"
            assert status["attempt"] == 2
            assert status["result"].startswith("worker launch failed:")
        settings.unlink()
        with server(project, env) as process:
            client = connect(process)
            result = job(client, name, action="retry")
            assert not result["isError"], result
            status = result["structuredContent"]
            assert status["id"] == name and status["state"] == "queued"
            done = wait(project, env, name)
            assert done["state"] == "done" and done["attempt"] == 3, done


def test_background_and_http():
    started = threading.Event()
    release = threading.Event()

    def fixture(h):
        request = h.body()
        if "slow task" in str(request["input"]):
            started.set()
            assert release.wait(10)
            answer(h, "job result")
        elif "hello" in str(request["input"]) and not any(
            i.get("type") == "function_call_output" for i in request["input"]
        ):
            call(h, "echo hello")
        else:
            answer(h, "HTTP result")

    with service(fixture) as (root, env):
        try:
            with server(root, env) as process:
                client = connect(process)
                stdio_tools = check_tools(client.reply(client.send("tools/list")))
                queued = ask(client, prompt="slow task", background=True)[
                    "structuredContent"
                ]
                assert queued["state"] == "queued"
                assert started.wait(5)
        finally:
            release.set()
        job = wait(root, env, queued["id"])
        assert job["result"] == "job result", job
        assert (
            b"TNY_MCP_TOKEN"
            in cli(
                root, env, "mcp", "--http", "--host", "0.0.0.0", "--port", "0", status=1
            ).stderr
        )
        with server(
            root,
            {**env, "TNY_MCP_TOKEN": "fixture"},
            "--http",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
        ) as process:
            assert select.select([process.stderr], [], [], 5)[0]
            url = urlsplit(process.stderr.readline().decode().strip().split()[-1])
            assert url.hostname == "127.0.0.1" and url.port and url.path == "/mcp"
            http = HTTPConnection(url.hostname, url.port, timeout=5)
            headers = {
                "Connection": "close",
                "Content-Type": "application/json",
                "Accept": "application/json, text/event-stream",
            }

            def post(method, params, status=200, **extra):
                message = {"jsonrpc": "2.0", "method": method, "params": params}
                if not method.startswith("notifications/"):
                    message["id"] = 1
                http.request(
                    "POST", url.path, json.dumps(message), {**headers, **extra}
                )
                response = http.getresponse()
                body = response.read()
                assert response.status == status, (response.status, body)
                if status == 200:
                    return json.loads(body)["result"]

            try:
                post("initialize", HELLO, 401)
                headers["Authorization"] = "Bearer fixture"
                post("initialize", HELLO, 403, Origin="https://untrusted.example")
                post("initialize", HELLO, 403, Host="untrusted.example")
                assert post("initialize", HELLO)["serverInfo"]["name"] == "tny"
                post("notifications/initialized", {}, 202)
                assert check_tools(post("tools/list", {})) == stdio_tools
                status = post(
                    "tools/call", {"name": "tny_job", "arguments": {"id": job["id"]}}
                )
                assert status["structuredContent"] == job
                result = post(
                    "tools/call", {"name": "tny_ask", "arguments": {"prompt": "hello"}}
                )
                assert result["structuredContent"]["output"] == "HTTP result"
                # post() parses one JSON body, so an event stream would fail here.
                result = post(
                    "tools/call",
                    {
                        "name": "tny_ask",
                        "arguments": {"prompt": "hello"},
                        "_meta": {"progressToken": "tok"},
                    },
                )
                assert result["structuredContent"]["output"] == "HTTP result"
            finally:
                http.close()


if __name__ == "__main__":
    test_stdio()
    test_server_modes()
    test_progress()
    test_delegate()
    test_quick_commands()
    test_full_queue()
    test_stuck_client()
    test_cancel_between_commands()
    test_permissions()
    test_job_actions()
    test_background_and_http()
    print(
        "ok  MCP stdio, session resume, progress, delegates, full queues, stuck clients, cancelled batches, permissions, job review and apply, detached job recovery and HTTP"
    )
