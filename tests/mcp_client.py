"""Offline MCP client checks. This file doubles as a small independent stdio peer."""

import base64
import hashlib
import json
import os
import select
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit
from urllib.request import urlopen

from agent_mcp import server
from programmable import BIN, answer, ask, call, cli, service

HERE = str(Path(__file__).resolve())


def result(message):
    method = message["method"]
    params = message.get("params", {})
    match method:
        case "initialize":
            return {
                "protocolVersion": "2025-11-25",
                "capabilities": {"tools": {}, "prompts": {}, "resources": {}},
                "serverInfo": {"name": "fixture", "version": "1"},
            }
        case "tools/list":
            tool = {
                "name": "echo",
                "description": "Echo a value",
                "inputSchema": {"type": "object"},
            }
            if params.get("cursor") == "later":
                return {"tools": [dict(tool, name="second")]}
            return {"tools": [tool], "nextCursor": "later"}
        case "tools/call":
            if params["name"] == "disconnect":
                with Path("effect").open("a") as f:
                    f.write("x")
                sys.exit(0)
            if params["name"] == "hang":
                time.sleep(10)
            return {
                "content": [
                    {"type": "text", "text": params["arguments"].get("value", "hello")}
                ],
                "isError": params["name"] == "fail",
            }
        case "resources/list":
            return {"resources": [{"name": "note", "uri": "file:///note"}]}
        case "resources/templates/list":
            return {
                "resourceTemplates": [{"name": "note", "uriTemplate": "file:///{name}"}]
            }
        case "resources/read":
            return {"contents": [{"uri": params["uri"], "text": "read me"}]}
        case "prompts/list":
            return {"prompts": [{"name": "draft"}]}
        case "prompts/get":
            return {
                "messages": [
                    {
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": params["arguments"]["input"],
                        },
                    }
                ]
            }
        case _:
            raise AssertionError(method)


def stdio():
    assert "OPENAI_API_KEY" not in os.environ
    assert os.getenv("LABEL") == "spaced value"
    with open("launches", "a") as log:
        print(os.getpid(), file=log)
    for line in sys.stdin:
        message = json.loads(line)
        if "id" in message:
            print(
                json.dumps(
                    {"jsonrpc": "2.0", "id": message["id"], "result": result(message)}
                ),
                flush=True,
            )


def mcp(root, env, *args, **kwargs):
    return cli(root, env, "mcp", *args, **kwargs)


def test_config():
    with service(None) as (root, env):
        root = root / "project"
        root.mkdir()
        env["LABEL_SOURCE"] = "spaced value"
        env["XDG_CONFIG_HOME"] = str(root / "xdg")
        local = root / ".mcp.json"
        cfg = {
            "servers": {
                "sample": {
                    "command": sys.executable,
                    "cwd": "${workspaceFolder}",
                    "args": [HERE, "stdio"],
                    "env": {"LABEL": "${env:LABEL_SOURCE}"},
                }
            },
            "inputs": [],
        }
        local.write_text(json.dumps(cfg))
        mcp(
            root,
            env,
            "add",
            "sample",
            "--url",
            "https://example.invalid/mcp?key=private",
        )
        default = root / "xdg/tny/mcp.json"
        assert default.stat().st_mode & 0o777 == 0o600
        assert b"private" not in mcp(root, env, "list", "--global").stdout
        listing = json.loads(mcp(root, env, "list", "--json").stdout)
        assert (
            listing[0]["status"] == "needs trust" and listing[0]["scope"] == "project"
        )
        mcp(root, env, "tools", "sample", status=1)
        assert not (root / "launches").exists()
        mcp(root, env, "trust", "sample")
        sub = root / "src"
        sub.mkdir()
        tools = json.loads(mcp(sub, env, "tools", "sample", "--json").stdout)
        assert [t["name"] for t in tools] == ["echo", "second"]
        assert len((root / "launches").read_text().splitlines()) == 1
        cfg["servers"]["sample"]["args"].append("changed")
        local.write_text(json.dumps(cfg))
        mcp(root, env, "tools", "sample", status=1)
        assert len((root / "launches").read_text().splitlines()) == 1
        mcp(root, env, "remove", "sample", "--project")
        assert json.loads(local.read_text()) == {"servers": {}, "inputs": []}
        assert b"user" in mcp(root, env, "list", "--json").stdout
        mcp(root, env, "remove", "sample")
        assert json.loads(mcp(root, env, "list", "--json").stdout) == []
        mcp(root, env, "add", "tiny", "--", str(BIN), "mcp")
        tools = json.loads(mcp(root, env, "tools", "tiny", "--json").stdout)
        assert {t["name"] for t in tools} == {"tny_job", "tny_ask", "tny_list"}
        page = json.loads(mcp(root, env, "call", "tiny", "tny_list", "--json").stdout)
        assert page["structuredContent"] == {"items": [], "next_offset": None}
        mcp(root, env, "add", "tiny", "--", "ignored", status=1)
        assert b"tny_job" in mcp(root, env, "tools", "tiny").stdout
        mcp(root, env, "remove", "tiny")
        local.write_text("broken")
        mcp(root, env, "add", "bad", "--project", "--", "true", status=1)
        assert local.read_text() == "broken"
    print(
        "ok  XDG, project precedence, approval changes, sibling fields, nested discovery, Tiny as peer"
    )


def add_stdio(root, env):
    mcp(
        root,
        env,
        "add",
        "sample",
        "--scope",
        "project",
        "--env",
        "LABEL=${UNSET:-spaced value}",
        "--",
        sys.executable,
        HERE,
        "stdio",
        "--literal",
    )


def test_portable_names_and_unicode():
    with service(None) as (root, env):
        name = "Team Docs/v2"
        definition = {
            "command": sys.executable,
            "args": [HERE, "stdio"],
            "env": {"LABEL": "spaced value"},
        }
        path = root / ".mcp.json"
        path.write_text(json.dumps({"mcpServers": {name: definition}}))
        assert json.loads(mcp(root, env, "list", "--json").stdout)[0]["name"] == name
        assert b"trust 'Team Docs/v2'" in mcp(root, env, "tools", name, status=1).stderr
        mcp(root, env, "trust", name)
        assert b"second" in mcp(root, env, "tools", name).stdout
        value = "a\u2067שלום\u2069b \u009b \u202a"
        output = mcp(
            root, env, "call", name, "echo", json.dumps({"value": value}), "--json"
        ).stdout
        assert json.loads(output)["content"][0]["text"] == value
        assert "\u2067".encode() not in output and "\u009b".encode() not in output
        mcp(root, env, "remove", name)
        assert json.loads(path.read_text()) == {"mcpServers": {}}
    print("ok  quoted imported names and lossless terminal-safe JSON")


def test_stdio():
    with service(None) as (root, env):
        add_stdio(root, env)
        for args, text in [
            (["resources"], "file:///note"),
            (["templates"], "uriTemplate"),
            (["read", "file:///note"], "read me"),
            (["prompts"], "draft"),
            (["prompt", "draft", '{"input":"literal"}'], "literal"),
        ]:
            assert text.encode() in mcp(root, env, args[0], "sample", *args[1:]).stdout
        echo = mcp(
            root,
            env,
            "call",
            "sample",
            "echo",
            "-",
            "--json",
            data=b'{"value":"two words"}',
        )
        assert json.loads(echo.stdout)["content"][0]["text"] == "two words"
        failed = mcp(root, env, "call", "sample", "fail", status=1)
        assert json.loads(failed.stdout)["isError"]
        mcp(root, env, "call", "sample", "echo", "[]", status=1)
        unknown = mcp(root, env, "call", "sample", "disconnect", status=1)
        assert b"unknown" in unknown.stdout and (root / "effect").read_text() == "x"
        mcp(root, env, "untrust", "sample")
        mcp(root, env, "tools", "sample", status=1)
    print(
        "ok  stdio pagination, tools, resources, templates, prompts, errors and no replay"
    )


def test_agent():
    messages = []

    def respond(h):
        request = h.body()
        messages.append(request)
        assert "Configured MCP servers: sample" in str(request)
        if len(messages) == 1:
            call(h, "tny mcp tools sample", "first")
        elif len(messages) == 2 and "permission denied" not in str(request):
            assert "second" in str(request)
            call(h, """tny mcp call sample echo '{"value":"success value"}'""", "next")
        else:
            answer(h, "finished")

    with service(respond) as (root, env):
        add_stdio(root, env)
        done = ask(root, env, "use the sample tool")
        assert (
            len(done["tool_calls"]) == 2
            and "success value" in done["tool_calls"][1]["output"]
        )
        assert len((root / "launches").read_text().splitlines()) == 1
        messages.clear()
        denied = ask(root, env, "--permission-mode", "ask", "use the sample tool")
        assert denied["tool_calls"][0]["status"] == "denied"
        assert len((root / "launches").read_text().splitlines()) == 1
    print("ok  agent discovery, shared turn session, journal and denial before launch")


def test_timeout_and_paths():
    with service(None) as (root, env):
        project = root / "repo"
        project.mkdir()
        config = project / "mcp.json"
        config.write_text(
            json.dumps(
                {
                    "mcpServers": {
                        "slow": {
                            "command": sys.executable,
                            "args": [HERE, "stdio"],
                            "env": {"LABEL": "spaced value"},
                            "timeout": 1500,
                        }
                    }
                }
            )
        )
        mcp(project, env, "trust", "slow")
        run = mcp(project, env, "call", "slow", "hang", status=1)
        assert b"timed out" in run.stdout and b"unknown" in run.stdout, run
        pid = int((project / "launches").read_text().strip())
        deadline = time.monotonic() + 5
        while True:
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                break
            assert time.monotonic() < deadline, "MCP server survived timeout"
            time.sleep(0.03)
        config.rename(project / ".mcp.json")
        mcp(project, env, "tools", "slow", status=1)
        for directory in [
            root / ".config",
            root / ".tny",
            project / "config",
            project / ".vscode",
            project / ".cursor",
            project / ".tny",
        ]:
            directory.mkdir(exist_ok=True)
            path = directory / "mcp.json"
            path.write_text(
                json.dumps(
                    {"mcpServers": {"test": {"command": "unused", "disabled": True}}}
                )
            )
            listing = json.loads(mcp(project, env, "list", "--json").stdout)
            row = next(row for row in listing if row["name"] == "test")
            assert row["source"] == str(path) and row["status"] == "disabled"
            path.unlink()
    print(
        "ok  timeout closes child, approvals bind paths and disabled servers stay offline"
    )


def test_http():
    with (
        service(None) as (root, env),
        server(
            root, {**env, "TNY_MCP_TOKEN": "local-fixture"}, "--http", "--port", "0"
        ) as peer,
    ):
        assert select.select([peer.stderr], [], [], 5)[0]
        url = peer.stderr.readline().decode().strip().split()[-1]
        env["LOCAL_BEARER"] = "local-fixture"
        mcp(
            root,
            env,
            "add",
            "remote",
            "--transport",
            "http",
            url,
            "--bearer-token-env-var",
            "LOCAL_BEARER",
        )
        assert b"tny_ask" in mcp(root, env, "tools", "remote").stdout
        mcp(
            root,
            env,
            "add",
            "custom",
            "--url",
            url,
            "--header",
            "Authorization: Bearer ${LOCAL_BEARER}",
        )
        assert b"tny_job" in mcp(root, env, "tools", "custom").stdout
        assert b"local-fixture" not in mcp(root, env, "list", "--json").stdout
        env["LOCAL_BEARER"] = "invalid"
        mcp(root, env, "tools", "remote", status=1)
    print("ok  streamable HTTP bearer and custom header against Tiny")


def test_credential_transport():
    with service(None) as (root, env):
        url = "http://example.invalid/mcp"
        for option in [
            ["--bearer-token-env-var", "FIXTURE_TOKEN"],
            ["--header", "aUtHoRiZaTiOn: Bearer test"],
        ]:
            failure = mcp(root, env, "add", "unsafe", "--url", url, *option, status=1)
            assert b"HTTPS" in failure.stderr
        # Manually edited configurations also go through the transport check.
        path = root / ".tny/mcp.json"
        path.parent.mkdir(exist_ok=True)
        path.write_text(
            json.dumps(
                {
                    "mcpServers": {
                        "edited": {"url": url, "bearerTokenEnvVar": "UNSET_TOKEN"}
                    }
                }
            )
        )
        assert b"HTTPS" in mcp(root, env, "tools", "edited", status=1).stderr
        mcp(
            root,
            env,
            "add",
            "local6",
            "--url",
            "http://[::1]/mcp",
            "--bearer-token-env-var",
            "FIXTURE_TOKEN",
        )
        mcp(root, env, "add", "public", "--url", url)
    print("ok  cleartext bearer credentials rejected before lookup except on loopback")


class BrokenStream(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.headers.get("Last-Event-ID"):
            self.server.resumes += 1
            self.send_error(404)
        else:
            self.send_error(405)

    def do_POST(self):
        msg = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if msg["method"] == "initialize":
            self.send_response(200)
            self.send_header("Mcp-Session-Id", "fixture")
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(
                json.dumps(
                    {"jsonrpc": "2.0", "id": msg["id"], "result": result(msg)}
                ).encode()
            )
        elif msg["method"] == "tools/call":
            self.server.effects += 1
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            # The action completed. Only the stream's first event survives.
            self.wfile.write(b"id: first\nretry: 10\n\n")
        else:
            self.send_response(202)
            self.end_headers()


def test_lost_reply():
    def respond(h):
        if any(
            item.get("type") == "function_call_output" for item in h.body()["input"]
        ):
            answer(h, "check the action")
        else:
            call(h, "tny mcp call broken run")

    with (
        service(respond) as (root, env),
        ThreadingHTTPServer(("127.0.0.1", 0), BrokenStream) as peer,
    ):
        peer.effects = peer.resumes = 0
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        try:
            mcp(
                root,
                env,
                "add",
                "broken",
                "--url",
                f"http://127.0.0.1:{peer.server_port}/mcp",
            )
            report = ask(root, env, "run the action once")
            receipt = report["tool_calls"][0]
            assert peer.resumes == peer.effects == 1
            assert (
                receipt["status"] == "unknown"
                and "outcome unknown" in receipt["output"]
            ), receipt
        finally:
            peer.shutdown()
    print("ok  expired event stream after a tool effect stays unknown with no replay")


class Issuer(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, data, status=200, challenge=None):
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        if challenge:
            self.send_header("WWW-Authenticate", challenge)
        self.end_headers()
        if data is not None:
            self.wfile.write(json.dumps(data).encode())

    def do_GET(self):
        base = self.server.base
        self.server.requests.append((self.path, self.headers.get("Authorization")))
        if self.server.challenge and self.path == "/mcp":
            return self.reply(None, 405)
        if self.server.challenge and "oauth-protected-resource" in self.path:
            return self.reply({}, 404)
        if (
            self.path == "/meta"
            or self.path == "/.well-known/oauth-protected-resource/mcp"
        ):
            return self.reply(
                {
                    "resource": base + "/mcp",
                    "authorization_servers": [base],
                    "scopes_supported": ["read", "write"],
                }
            )
        if self.path == "/.well-known/oauth-authorization-server":
            return self.reply(
                {
                    "issuer": base,
                    "authorization_endpoint": base + "/authorize",
                    "registration_endpoint": base + "/register",
                    "token_endpoint": base + "/token",
                    "response_types_supported": ["code"],
                    "code_challenge_methods_supported": ["S256"],
                    "authorization_response_iss_parameter_supported": True,
                }
            )
        if self.path == "/mcp":
            return self.reply({}, 401)
        self.reply({}, 404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path == "/register":
            request = json.loads(body)
            self.server.registrations.append(request)
            return self.reply(
                {"client_id": "generated", "redirect_uris": request["redirect_uris"]},
                201,
            )
        if self.path == "/token":
            params = parse_qs(body.decode())
            expected = base64.b64encode(b"private:local-fixture").decode()
            self.server.client_auth.append(
                self.headers.get("Authorization") == f"Basic {expected}"
            )
            self.server.grants.append(params)
            refresh = params["grant_type"] == ["refresh_token"]
            return self.reply(
                {
                    "access_token": "new-fixture" if refresh else "initial-fixture",
                    "token_type": "Bearer",
                    "expires_in": 3600 if refresh else 0,
                    "refresh_token": "rotate-fixture",
                }
            )
        if (
            self.path == "/mcp"
            and self.headers.get("Authorization") == "Bearer new-fixture"
        ):
            msg = json.loads(body)
            if "id" not in msg:
                return self.reply(None, 202)
            if msg["method"] == "tools/call":
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                response = json.dumps(
                    {"jsonrpc": "2.0", "id": msg["id"], "result": result(msg)}
                )
                self.wfile.write(f"event: message\ndata: {response}\n\n".encode())
                return
            return self.reply(
                {"jsonrpc": "2.0", "id": msg["id"], "result": result(msg)}
            )
        if self.path == "/mcp" and self.server.challenge:
            return self.reply(
                {},
                401,
                f'Bearer resource_metadata="{self.server.base}/meta", scope="read"',
            )
        self.do_GET()


def browser(root, env, issuer, name, client_id, wrong_issuer=False):
    with subprocess.Popen(
        [BIN, "mcp", "login", name, "--no-browser", "--scopes", "read,write"],
        env=env,
        cwd=root,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as process:
        try:
            assert select.select([process.stdout], [], [], 8)[0]
            header = process.stdout.readline()
            assert "Authorize" in header, process.stderr.read()
            link = urlsplit(process.stdout.readline().strip())
            query = parse_qs(link.query)
            assert link.path == "/authorize"
            assert query["client_id"] == [client_id]
            assert query["code_challenge_method"] == ["S256"]
            assert query["resource"] == [issuer.base + "/mcp"]
            assert set(query["scope"][0].split()) == {"read", "write"}
            callback = query["redirect_uri"][0]
            assert callback.startswith("http://127.0.0.1:")
            try:
                urlopen(callback + "?code=test&state=wrong", timeout=3)
                raise AssertionError("accepted invalid state")
            except HTTPError as e:
                assert e.code == 400
            issuer_url = issuer.base + "/unexpected" if wrong_issuer else issuer.base
            with urlopen(
                callback
                + "?code=test&state="
                + query["state"][0]
                + "&iss="
                + issuer_url,
                timeout=3,
            ) as response:
                assert response.status == 200
            stdout, stderr = process.communicate(timeout=8)
            assert process.returncode == int(wrong_issuer), stderr
            assert "fixture" not in stdout + stderr
            if not wrong_issuer:
                grant = issuer.grants[-1]
                assert grant["code"] == ["test"] and grant["redirect_uri"] == [callback]
                challenge = hashlib.sha256(grant["code_verifier"][0].encode()).digest()
                assert query["code_challenge"] == [
                    base64.urlsafe_b64encode(challenge).decode().rstrip("=")
                ]
        finally:
            if process.poll() is None:
                process.kill()


def test_oauth():
    with (
        service(None) as (root, env),
        ThreadingHTTPServer(("127.0.0.1", 0), Issuer) as issuer,
    ):
        issuer.base = f"http://127.0.0.1:{issuer.server_port}"
        issuer.requests = []
        issuer.registrations = []
        issuer.grants = []
        issuer.client_auth = []
        issuer.challenge = True
        threading.Thread(target=issuer.serve_forever, daemon=True).start()
        try:
            url = issuer.base + "/mcp"
            mcp(root, env, "add", "auto", "--url", url)
            assert b"login" in mcp(root, env, "tools", "auto", status=1).stderr
            browser(root, env, issuer, "auto", "generated", wrong_issuer=True)
            assert not issuer.grants
            browser(root, env, issuer, "auto", "generated")
            assert issuer.registrations[-1]["token_endpoint_auth_method"] == "none"
            assert ("/meta", None) in issuer.requests
            saved = list((root / ".tny/mcp-state").glob("*/credentials.json"))
            assert len(saved) == 1 and saved[0].stat().st_mode & 0o777 == 0o600
            for _ in range(2):
                assert b"second" in mcp(root, env, "tools", "auto").stdout
            assert len(issuer.grants) == 2
            assert b"hello" in mcp(root, env, "call", "auto", "echo").stdout
            assert issuer.grants[-1]["refresh_token"] == ["rotate-fixture"]
            assert all(grant["resource"] == [url] for grant in issuer.grants)
            path = root / ".config/tny/mcp.json"
            original = path.read_text()
            path.write_text(original.replace("/mcp", "/changed"))
            mcp(root, env, "tools", "auto", status=1)
            assert ("/changed", "Bearer new-fixture") not in issuer.requests
            path.write_text(original)
            mcp(root, env, "logout", "auto")
            assert not saved[0].exists()
            mcp(root, env, "tools", "auto", status=1)
            registrations = len(issuer.registrations)
            issuer.challenge = False
            mcp(root, env, "add", "known", "--url", url, "--client-id", "registered")
            browser(root, env, issuer, "known", "registered")
            assert (
                "/.well-known/oauth-protected-resource/mcp",
                None,
            ) in issuer.requests
            assert len(issuer.registrations) == registrations
            assert b"echo" in mcp(root, env, "tools", "known").stdout
            mcp(root, env, "remove", "known")
            assert not list((root / ".tny/mcp-state").glob("*/credentials.json"))
            confidential = [
                "--url",
                url,
                "--client-id",
                "private",
                "--client-secret-env",
                "CLIENT_FIXTURE",
            ]
            assert (
                b"issuer"
                in mcp(root, env, "add", "missing", *confidential, status=1).stderr
            )
            env["CLIENT_FIXTURE"] = "local-fixture"
            mcp(
                root,
                env,
                "add",
                "wrong",
                *confidential,
                "--issuer",
                issuer.base + "/different",
            )
            exchanges = len(issuer.grants)
            denied = mcp(root, env, "login", "wrong", "--no-browser", status=1)
            assert b"issuer" in denied.stderr and not denied.stdout
            assert len(issuer.grants) == exchanges
            mcp(root, env, "add", "private", *confidential, "--issuer", issuer.base)
            browser(root, env, issuer, "private", "private")
            assert b"echo" in mcp(root, env, "tools", "private").stdout
            assert issuer.client_auth[exchanges:] == [True, True]
            assert all(
                b"local-fixture" not in file.read_bytes()
                for file in root.rglob("*.json")
            )
        finally:
            issuer.shutdown()
    print(
        "ok  OAuth discovery, DCR, pre-registration, PKCE, state, issuer, refresh, endpoint changes and logout"
    )


if __name__ == "__main__":
    if sys.argv[1] == "stdio":
        stdio()
    else:
        test_config()
        test_portable_names_and_unicode()
        test_stdio()
        test_http()
        test_credential_transport()
        test_lost_reply()
        test_agent()
        test_timeout_and_paths()
        test_oauth()
