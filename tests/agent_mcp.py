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
    tools = client.reply(client.send("tools/list"))["tools"]
    assert {tool["name"] for tool in tools} == {"tny_ask", "tny_job"}
    return client


def ask(client, **arguments):
    return client.reply(client.send("tools/call", name="tny_ask", arguments=arguments))


def test_stdio():
    def fixture(h):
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
            result = ask(client, prompt="follow up", session_id=session)
            assert result["structuredContent"] == {
                "session_id": session,
                "output": "second answer",
            }
            assert ask(client, prompt=" ")["isError"]
            assert ask(client, prompt="read", agent="./file.lua")["isError"]
            assert ask(client, prompt="go", background=True, session_id=session)[
                "isError"
            ]
            assert client.reply(client.send("ping")) == {}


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
        assert ask(client, prompt="run", background=True)["isError"]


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
    test_permissions()
    test_background_and_http()
    print("ok  MCP stdio, session resume, permissions, detached job recovery and HTTP")
