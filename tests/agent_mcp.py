"""Exercise the agent MCP server against a local Responses fixture."""

import json
import select
import subprocess
import threading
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
    return tools


def ask(client, **arguments):
    return client.reply(client.send("tools/call", name="tny_ask", arguments=arguments))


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


def test_background_and_http():
    started = threading.Event()
    release = threading.Event()

    def fixture(h):
        request = h.body()
        if "slow task" in str(request["input"]):
            started.set()
            assert release.wait(10)
            answer(h, "job result")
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
            finally:
                http.close()


if __name__ == "__main__":
    test_stdio()
    test_server_modes()
    test_permissions()
    test_background_and_http()
    print("ok  MCP stdio, session resume, permissions, detached job recovery and HTTP")
