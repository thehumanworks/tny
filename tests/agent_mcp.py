"""Exercise the agent MCP server against a local Responses fixture."""

import fcntl
import hashlib
import itertools
import json
import os
import random
import re
import select
import shutil
import subprocess
import threading
import time
from contextlib import contextmanager
from datetime import datetime, timezone
from http.client import HTTPConnection
from urllib.parse import urlsplit

from delegation import wait
from programmable import BIN, answer, call, cli, plain_user, service
from ui_mcp import Client

HELLO = {
    "protocolVersion": "2025-11-25",
    "capabilities": {},
    "clientInfo": {"name": "test", "version": "1"},
}


@contextmanager
def server(root, env, *args, command=(BIN,)):
    with subprocess.Popen(
        [*command, "mcp", *args],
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
    assert set(tools) == {"tny_ask", "tny_job", "tny_list"}
    description = tools["tny_ask"]["description"]
    assert "Can execute commands and edit files" in description
    assert "ephemeral mode" in description and "session_id is null" in description
    assert "cannot resume" in description
    requirement = "a saved local workspace in auto permission mode"
    assert requirement in description
    schema = tools["tny_ask"]["inputSchema"]
    assert schema["required"] == ["prompt"]
    props = schema["properties"]
    assert set(props) == {"prompt", "background", "agent", "session_id"}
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
    check_list_tool(tools)
    return tools


def check_list_tool(tools):
    # Clients may run a read-only tool without asking, so the others must not claim it.
    for name, tool in tools.items():
        read_only = tool.get("annotations", {}).get("readOnlyHint", False)
        assert read_only == (name == "tny_list"), tool
    # A model that lost an ID learns here where to find it.
    assert "tny_list" in str(
        tools["tny_ask"]["inputSchema"]["properties"]["session_id"]
    )
    assert "tny_list" in str(tools["tny_job"]["inputSchema"]["properties"]["id"])
    tool = tools["tny_list"]
    for word in ("tny_ask", "session_id", "tny_job", "idle", "unfinished"):
        assert word in tool["description"], word
    assert "not instructions" in tool["description"]
    # Strict validators refuse formats that they do not know, such as uint.
    assert "format" not in str((tool["inputSchema"], tool["outputSchema"]))
    schema = tool["inputSchema"]
    assert set(schema["properties"]) == {"offset"} and not schema.get("required")
    assert schema["additionalProperties"] is False
    offset = schema["properties"]["offset"]
    assert offset["default"] == 0 and offset["minimum"] == 0
    assert "next_offset" in offset["description"]
    output = tool["outputSchema"]
    assert set(output["properties"]) == {"items", "next_offset", "warning"}
    assert set(output["required"]) == {"items", "next_offset"}
    item = output["properties"]["items"]["items"]
    if "$ref" in item:
        item = output["$defs"][item["$ref"].split("/")[-1]]
    assert set(item["properties"]) == set(item["required"]) == ITEM
    for state in (*JOB_STATES, "unreadable", "idle", "unfinished"):
        assert state in str(output), state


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


PAGE = 20
ITEM = {"kind", "id", "title", "state", "updated"}
JOB_STATES = (
    "queued",
    "running",
    "failed",
    "done",
    "applying",
    "applied",
    "reverting",
)


def listing(client, **arguments):
    """One page of earlier sessions and jobs."""
    result = client.reply(
        client.send("tools/call", name="tny_list", arguments=arguments)
    )
    assert not result.get("isError"), result
    page = result["structuredContent"]
    assert json.loads(result["content"][0]["text"]) == page
    assert {"items", "next_offset"} <= set(page) <= {"items", "next_offset", "warning"}
    assert len(page["items"]) <= PAGE
    for item in page["items"]:
        assert set(item) == ITEM, item
    return page


def everything(client):
    """The items of all pages, following next_offset as a client would."""
    items, offset = [], 0
    while offset is not None:
        page = listing(client, offset=offset)
        items += page["items"]
        assert page["next_offset"] in (None, offset + PAGE), page
        offset = page["next_offset"]
    return items


def states(items):
    found = {item["id"]: item["state"] for item in items}
    assert len(found) == len(items), items
    return found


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


def compact(value):
    """JSON as Tiny writes it."""
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False)


def utc(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def snapshot(root):
    """Everything under root that a reader must leave alone."""
    found = {}
    for path in [root, *root.rglob("*")]:
        info = path.lstat()
        text = path.read_bytes() if path.is_file() else None
        found[path] = (info.st_mode, info.st_ino, info.st_mtime_ns, text)
    return found


# How a journal can end, with the state of its session. The last complete record
# counts, and these come long before the next one or never.
MESSAGE = {"event": "message", "message": {"role": "user", "text": "more"}}
LONG = {"event": "message", "message": {"role": "user", "text": "x" * 200_000}}
DISPATCH = {"event": "dispatch", "id": "a", "command": "sleep 30"}
FINISH = {"event": "finish", "usage": {"model": "test"}}
FOCUS = {"event": "focus", "keep": [], "note": ""}
INSTALL = {"event": "install", "source": "--" + "x" * 200_000}
TAILS = [
    ([FINISH], "", "idle"),
    ([FINISH, FOCUS], "", "idle"),
    ([FINISH, INSTALL], "", "idle"),
    # A forked session starts like this.
    ([{"event": "import", "messages": []}], "", "idle"),
    ([FINISH], '{"event":"mess', "idle"),
    ([FINISH, MESSAGE], "", "unfinished"),
    ([FINISH, LONG], "", "unfinished"),
    ([FINISH, MESSAGE, DISPATCH], "", "unfinished"),
    ([FINISH, MESSAGE], '{"event":"fin', "unfinished"),
    # These two say nothing about the turn.
    ([FINISH, MESSAGE, INSTALL], "", "unfinished"),
    ([FINISH, MESSAGE, DISPATCH, FOCUS], "", "unfinished"),
]


class Saved:
    """Copies a real session and a real job of one workspace into new records."""

    def __init__(self, root, env, cwd):
        cwd.mkdir(exist_ok=True)
        with server(cwd, env) as process:
            client = connect(process)
            run = ask(client, prompt="seed")["structuredContent"]["session_id"]
            queued = ask(client, prompt="seed", background=True)["structuredContent"]
            wait(cwd, env, queued["id"])
        self.runs = root / ".tny/runs"
        self.info = json.loads((self.runs / run / "session.json").read_text())
        digest = hashlib.sha256(self.info["workspace"].encode()).hexdigest()
        self.jobs = root / ".tny/workspaces" / digest[:24] / "jobs"
        self.data = json.loads((self.jobs / queued["id"] / "job.json").read_text())

    def clear(self):
        for path in (self.runs, self.jobs):
            shutil.rmtree(path, ignore_errors=True)
            path.mkdir()

    def session(self, name, seconds, title="a session", tail=TAILS[0], **more):
        """Write a session like a real one: the journal, then its metadata at once."""
        records, torn, _ = tail
        path = self.runs / name
        path.mkdir()
        text = "".join(compact(record) + "\n" for record in [MESSAGE, *records])
        (path / "events.jsonl").write_text(text + torn)
        info = {"id": name, "title": title, "updated": int(seconds * 1_000_000)}
        (path / ".stage-1").write_text(compact({**self.info, **info, **more}))
        (path / ".stage-1").rename(path / "session.json")
        return path

    def job(self, name, seconds, task="a job", state="done"):
        path = self.jobs / name
        path.mkdir()
        (path / "lock").touch()
        data = {"id": name, "task": task, "state": state}
        (path / ".stage-1").write_text(compact({**self.data, **data}))
        os.utime(path / ".stage-1", (seconds, seconds))
        (path / ".stage-1").rename(path / "job.json")
        return path


def done(h):
    h.body()
    answer(h, "done")


def test_list():
    """A new client finds the work of an earlier one and goes on with it."""
    started = threading.Semaphore(0)
    release = threading.Event()

    def fixture(h):
        if "slow" in str(h.body()["input"]):
            started.release()
            assert release.wait(60)
        answer(h, "the result stays out of the list")

    odd = "odd \x1b[31m\u202e\t" + "é" * 200
    cut = ("odd ?[31m?\t" + "é" * 200)[:80]
    empty = {"items": [], "next_offset": None}
    with service(fixture) as (root, env):
        project = root / "project"
        (project / "sub").mkdir(parents=True)
        with server(project, env) as process:
            client = connect(process)
            before = snapshot(root)
            assert listing(client) == empty
            assert snapshot(root) == before
            begun = time.time()

            def start(prompt, **arguments):
                result = ask(client, prompt=prompt, **arguments)["structuredContent"]
                return result["id" if arguments else "session_id"]

            session = start("Review the staged changes\nand the hidden second line")
            strange = start(odd)
            job_id = start("Add a regression test\nhidden too", background=True)
            strange_job = start(odd, background=True)
            for name in (job_id, strange_job):
                assert wait(project, env, name)["state"] == "done"
            slow_job = start("slow job", background=True)
            assert started.acquire(timeout=60)
            arguments = {"prompt": "slow question"}
            ident = client.send("tools/call", name="tny_ask", arguments=arguments)
            assert started.acquire(timeout=60)

            try:
                # The server that runs the work and one that knows nothing of it agree.
                page = listing(client)
                with server(project, env, "--permission-mode", "ask") as other:
                    assert listing(connect(other)) == page
                ended = time.time()
                assert "hidden" not in str(page) and "result" not in str(page), page
                assert page["next_offset"] is None and "warning" not in page
                items = {item["id"]: item for item in page["items"]}
                (slow,) = set(items) - {session, strange, job_id, strange_job, slow_job}
                found = {
                    name: (item["kind"], item["title"], item["state"])
                    for name, item in items.items()
                }
                assert found == {
                    session: ("session", "Review the staged changes", "idle"),
                    strange: ("session", cut, "idle"),
                    job_id: ("job", "Add a regression test", "done"),
                    strange_job: ("job", cut, "done"),
                    slow_job: ("job", "slow job", "running"),
                    slow: ("session", "slow question", "unfinished"),
                }
                for item in items.values():
                    assert utc(begun - 1) <= item["updated"] <= utc(ended + 1), item
                assert page["items"][0]["id"] == slow
            finally:
                # A server only ends once its turns have.
                release.set()
            assert client.receive()["id"] == ident
            assert wait(project, env, slow_job)["state"] == "done"
            now = states(listing(client)["items"])
            assert now[slow] == "idle" and now[slow_job] == "done"

        with server(project, env) as process:
            client = connect(process)
            for item in listing(client)["items"]:
                if item["kind"] == "job":
                    status = job(client, item["id"])["structuredContent"]
                    assert status["state"] == item["state"]
                else:
                    result = ask(client, prompt="go on", session_id=item["id"])
                    assert result["structuredContent"]["session_id"] == item["id"]
                    # Its last prompt is now the newest, and its title stays.
                    first = listing(client)["items"][0]
                    assert first["id"] == item["id"], first
                    assert first["title"] == item["title"], first
            known = set(states(listing(client)["items"]))

        with server(project, env, "--ephemeral") as process:
            arguments = {"name": "tny_list", "arguments": {}}
            client = connect(process)
            result = client.reply(client.send("tools/call", **arguments))
            refused(result, "ephemeral mode")

        # Neither the folder above, one below nor the same path on another host
        # shares anything with the project.
        for cwd, args in (
            (root, ()),
            (project / "sub", ()),
            (project, ("--remote", "host")),
        ):
            with server(cwd, env, *args) as process:
                client = connect(process)
                assert listing(client) == empty
                if not args:
                    own = ask(client, prompt="own")["structuredContent"]["session_id"]
                    assert set(states(listing(client)["items"])) == {own}
        with server(project, env) as process:
            assert set(states(listing(connect(process))["items"])) == known


def test_list_pages():
    with service(done) as (root, env):
        saved = Saved(root, env, root / "project")
        saved.clear()
        with server(root / "project", env) as process:
            client = connect(process)
            # Many have the same time, which must not repeat or lose one.
            times = {f"{i:016x}": 1_700_000_000 + i // 7 for i in range(2 * PAGE)}
            for i, (name, seconds) in enumerate(times.items()):
                (saved.job if i % 3 else saved.session)(name, seconds)
            first = listing(client)
            assert len(first["items"]) == PAGE and first["next_offset"] == PAGE
            assert listing(client, offset=0) == first
            second = listing(client, offset=PAGE)
            # The last page is full, and nothing says there is another.
            assert len(second["items"]) == PAGE and second["next_offset"] is None
            items = first["items"] + second["items"]
            assert set(states(items)) == set(times)
            shown = [item["updated"] for item in items]
            assert shown == sorted(map(utc, times.values()), reverse=True)
            assert everything(client) == items
            saved.job("one-more", 1)
            assert listing(client, offset=PAGE)["next_offset"] == 2 * PAGE
            (last,) = listing(client, offset=2 * PAGE)["items"]
            assert last["id"] == "one-more"
            for offset in (2 * PAGE + 1, 2**63):
                beyond = listing(client, offset=offset)
                assert beyond == {"items": [], "next_offset": None}
            for arguments in ({"offset": -1}, {"limit": 100}):
                params = {"name": "tny_list", "arguments": arguments}
                assert client.reply(client.send("tools/call", **params))["isError"]


def test_list_only_reads():
    """Listing works beside every state on disk, and leaves all of them alone."""
    with service(done) as (root, env):
        saved = Saved(root, env, root / "project")
        saved.clear()
        expected = {}
        for i, tail in enumerate(TAILS):
            saved.session(f"s{i}", 100 + i, tail=tail)
            expected[f"s{i}"] = tail[2]
        saved.session("goal", 150, goal="g")
        expected["goal"] = "idle"
        # A running job that lost its worker is one for tny_job to settle.
        for i, state in enumerate(JOB_STATES):
            saved.job(f"j{i}", 200 + i, state=state)
            expected[f"j{i}"] = state
        (saved.job("unlocked", 300, state="running") / "lock").unlink()
        expected["unlocked"] = "running"
        # Not started yet, or partly removed.
        for name in ("empty", "starting"):
            (saved.runs / name).mkdir()
            (saved.jobs / name).mkdir()
        (saved.runs / "starting/events.jsonl").touch()
        (saved.runs / "starting/.stage-1").write_text('{"id":"star')
        saved.session("unprompted", 0)
        (saved.session("half", 400) / "events.jsonl").unlink()
        (saved.jobs / "starting/lock").touch()
        (saved.jobs / "starting/.stage-1").write_text('{"id":"star')
        for path in (saved.runs, saved.jobs):
            (path / ".DS_Store").touch()
        (saved.jobs / "lock").touch()

        with server(root / "project", env) as process:
            client = connect(process)
            before = snapshot(root)
            items = everything(client)
            assert states(items) == expected
            assert snapshot(root) == before
            # The same answer comes while others hold every lock, so it neither
            # waits for one nor tries one to learn about the owner.
            held = []
            try:
                for path in [
                    *saved.runs.glob("*/events.jsonl"),
                    *saved.jobs.rglob("lock"),
                ]:
                    held.append(path.open("a"))
                    fcntl.flock(held[-1], fcntl.LOCK_EX)
                assert everything(client) == items
            finally:
                for lock in held:
                    lock.close()
            assert snapshot(root) == before


def test_list_unreadable():
    with service(done) as (root, env):
        saved = Saved(root, env, root / "project")
        good = {saved.info["id"]: "idle", saved.data["id"]: "done"}
        # The CLI lists a session with a time that no clock shows, too.
        saved.session("future", 2**44)
        good["future"] = "idle"
        broken = {
            "cut": '{"id":"cut","agent":',
            "binary": b"\xff\xfe",
            "newer": compact({**saved.data, "id": "newer", "state": "paused"}),
        }
        for i, (name, text) in enumerate(broken.items()):
            record = saved.job(name, 100 + i) / "job.json"
            record.write_bytes(text if isinstance(text, bytes) else text.encode())
            os.utime(record, (100 + i, 100 + i))
        with server(root / "project", env) as process:
            client = connect(process)
            page = listing(client)
            assert "warning" not in page, page
            found = states(page["items"])
            assert found == {**good, **dict.fromkeys(broken, "unreadable")}
            for item in page["items"]:
                if item["id"] in broken:
                    i = list(broken).index(item["id"])
                    assert item["kind"] == "job" and item["title"] == "", item
                    assert item["updated"] == utc(100 + i), item
                    # This says what is wrong with it.
                    assert job(client, item["id"])["isError"]

            def reported(name, expected):
                """Both list the job beside the others, and naming it says why."""
                found[name] = "unreadable"
                items = listing(client)["items"]
                assert states(items) == found
                jobs = {item["id"] for item in items if item["kind"] == "job"}
                shown = json.loads(cli(root / "project", env, "jobs", "list").stdout)
                assert states(shown) == {name: found[name] for name in jobs}
                assert {"id": name, "state": "unreadable"} in shown, shown
                assert expected in str(job(client, name)["content"])
                error = cli(root / "project", env, "jobs", "show", name, status=1)
                assert expected in error.stderr.decode(), error

            # These cannot even be opened as a file.
            for i, name in enumerate(("folder", "loop")):
                record = saved.job(name, 100 + i) / "job.json"
                record.unlink()
                if name == "folder":
                    record.mkdir()
                else:
                    record.symlink_to(record)
                reported(name, "job.json")
            (saved.jobs / "ring").symlink_to("ring")
            reported("ring", "symbolic link")

            # Whose session this is cannot be known, so its ID stays out.
            for name in ("lost-text", "lost-file", "lost-folder"):
                path = saved.session(name, 500) / "session.json"
                path.unlink()
                if name == "lost-text":
                    path.write_text('{"id":"lost-text","work')
                elif name == "lost-file":
                    path.write_bytes(b"\xff\xfe")
                else:
                    path.mkdir()
                page = listing(client)
                assert states(page["items"]) == found
                assert "session" in page["warning"], page
                assert "lost-" not in str(page), page

            # What is listed still works.
            session = saved.info["id"]
            result = ask(client, prompt="go on", session_id=session)
            assert not result.get("isError"), result
            result = job(client, saved.data["id"])
            assert result["structuredContent"]["state"] == "done", result
            unknown = str(ask(client, prompt="go on", session_id="missing"))
            assert "unknown session" in unknown and "lost-" not in unknown, unknown


def test_list_without_permission():
    """A journal that may not be read is reported, as its state is not known."""
    if not (command := plain_user()):
        return
    with service(done) as (root, env):
        saved = Saved(root, env, root / "project")
        saved.clear()
        (saved.session("closed", 100) / "events.jsonl").chmod(0)
        with server(root / "project", env, command=command) as process:
            client = connect(process)
            page = listing(client)
            assert states(page["items"]) == {"closed": "idle"}
            assert "session" in page["warning"], page
            reason = str(ask(client, prompt="go on", session_id="closed"))
            assert "Permission denied" in reason, reason
        # The worker of this job is gone, but nobody may record that here.
        stuck = saved.job("stuck", 100, state="running")
        stuck.chmod(0o500)
        jobs = subprocess.check_output(
            [*command, "jobs", "list"], cwd=root / "project", env=env
        )
        assert json.loads(jobs) == [{"id": "stuck", "state": "running"}]


def test_list_copied_job():
    """A job folder copied by hand is a job of its own, if its name can be an ID."""
    with service(done) as (root, env):
        saved = Saved(root, env, root / "project")
        saved.clear()
        saved.job("original", 100, state="failed")
        for name in ("copied", "original copy"):
            shutil.copytree(saved.jobs / "original", saved.jobs / name)
        with server(root / "project", env) as process:
            client = connect(process)
            expected = {"original": "failed", "copied": "failed"}
            assert states(listing(client)["items"]) == expected
            jobs = json.loads(cli(root / "project", env, "jobs", "list").stdout)
            assert len(jobs) == 2 and states(jobs) == expected
            shutil.rmtree(saved.jobs / "original")
            shown = job(client, "copied")["structuredContent"]
            assert shown["id"] == "copied" and shown["state"] == "failed", shown


def test_list_while_changing():
    """Records that come and go never disturb the ones that stay."""
    with service(done) as (root, env):
        saved = Saved(root, env, root / "project")
        saved.clear()
        stay = {}
        for i in range(2):
            saved.session(f"s{i}", 1000 + i)
            saved.job(f"j{i}", 1000 + i)
            stay |= {f"s{i}": "idle", f"j{i}": "done"}
        stop = threading.Event()
        failures = []

        def churn():
            try:
                for i in itertools.count():
                    if stop.is_set():
                        break
                    runs = [saved.session(f"run{i}-{n}", 10) for n in range(5)]
                    jobs = [saved.job(f"job{i}-{n}", 10) for n in range(30)]
                    # Removal deletes what makes a record count first.
                    for path in runs:
                        (path / "events.jsonl").unlink()
                    for path in jobs:
                        (path / "job.json").unlink()
                    for path in runs + jobs:
                        shutil.rmtree(path)
            except OSError as error:
                failures.append(error)

        thread = threading.Thread(target=churn)
        with server(root / "project", env) as process:
            client = connect(process)
            thread.start()
            try:
                for _ in range(300):
                    page = listing(client)
                    found = states(page["items"])
                    assert stay.items() <= found.items(), page
                    assert "unreadable" not in found.values(), page
                    assert "warning" not in page, page
            finally:
                stop.set()
                thread.join()
        assert not failures, failures


def test_list_matches_cli():
    """MCP and the CLI say the same about random records of two workspaces."""
    alphabet = ["a", "Z", " ", "é", "漢", "👍", "\t", "\r", "\x1b", "\x85", "\x00"]
    alphabet += ["\u2028", "\u202e", "\u2066", '"', "\\", "|", "<"]

    def shown(text):
        """The first line of a prompt, cut and cleaned as tny sessions prints it."""
        line, end, _ = text.partition("\n")
        line = line.removesuffix("\r") if end else line
        return re.sub(
            "[\x00-\x08\x0b-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]", "?", line[:80]
        )

    def check(client, cwd, env, expected):
        items = everything(client)
        assert items == sorted(expected, key=lambda i: i["updated"], reverse=True)
        sessions = [item for item in items if item["kind"] == "session"]
        lines = "".join(f"{item['id']}  |  {item['title']}\n" for item in sessions)
        assert cli(cwd, env, "sessions").stdout.decode() == lines
        # The CLI settles a running job whose worker is gone. Then both say so.
        listed = states(json.loads(cli(cwd, env, "jobs", "list").stdout))
        assert listed == {
            item["id"]: "failed" if item["state"] == "running" else item["state"]
            for item in items
            if item["kind"] == "job"
        }
        again = [item for item in everything(client) if item["kind"] == "job"]
        assert states(again) == listed

    with service(done) as (root, env):
        project = root / "project"
        places = [(cwd, Saved(root, env, cwd)) for cwd in (project, project / "sub")]
        with server(project, env) as first, server(project / "sub", env) as second:
            clients = [connect(first), connect(second)]
            for seed in range(12):
                rng = random.Random(seed)
                for _, saved in places:
                    saved.clear()
                times = iter(rng.sample(range(1_000_000_000, 2_000_000_000), 100))
                expected = ([], [])
                for i in range(rng.choice([0, 3, 20, 60])):
                    side = rng.randrange(2)
                    saved, seconds, name = places[side][1], next(times), f"{i:016x}"
                    text = "".join(rng.choices([*alphabet, "\n"], k=rng.randrange(150)))
                    if rng.random() < 0.5:
                        kind, tail = "session", rng.choice(TAILS)
                        title, state = text.split("\n")[0][:80], tail[2]
                        saved.session(name, seconds, title, tail)
                        title = shown(title)
                    else:
                        kind, state = "job", rng.choice(JOB_STATES)
                        title = shown(text)
                        path = saved.job(name, seconds, text, state)
                        if seed % 3 == 0 and rng.random() < 0.2:
                            (path / "job.json").write_text("{")
                            os.utime(path / "job.json", (seconds, seconds))
                            title, state = "", "unreadable"
                    expected[side].append(
                        {
                            "kind": kind,
                            "id": name,
                            "title": title,
                            "state": state,
                            "updated": utc(seconds),
                        }
                    )
                try:
                    for (cwd, _), client, items in zip(
                        places, clients, expected, strict=True
                    ):
                        check(client, cwd, env, items)
                except AssertionError as error:
                    raise AssertionError(f"seed {seed}") from error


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
                page = post("tools/call", {"name": "tny_list", "arguments": {}})
                (item,) = page["structuredContent"]["items"]
                assert item["kind"] == "job" and item["id"] == job["id"], item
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
    test_list()
    test_list_pages()
    test_list_only_reads()
    test_list_unreadable()
    test_list_without_permission()
    test_list_copied_job()
    test_list_while_changing()
    test_list_matches_cli()
    test_background_and_http()
    print(
        "ok  MCP stdio, session resume, progress, delegates, full queues, stuck clients, cancelled batches, permissions, job review and apply, finding earlier work, detached job recovery and HTTP"
    )
