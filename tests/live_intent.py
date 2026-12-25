"""Opt-in, paid OpenAI intent check. Exercise real SSH and a fresh runner on resume."""

import contextlib
import json
import os
import pathlib
import re
import secrets
import subprocess
import sys
import tempfile
import threading
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer

from loopback_ssh import loopback


@contextlib.contextmanager
def provider(key, model):
    # Keep the account key outside Tiny and all its children. The test relay
    # honors HTTPS_PROXY and caps the total number of Responses requests.
    ticket = secrets.token_hex(32)

    class Responses(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            if (
                self.path != "/v1/models"
                or self.headers.get("Authorization") != "Bearer " + ticket
            ):
                self.send_error(403)
                return
            request = urllib.request.Request(
                "https://api.openai.com/v1/models",
                headers={"Authorization": "Bearer " + key},
            )
            try:
                with urllib.request.urlopen(request, timeout=8) as response:
                    data = response.read()
            except OSError:
                self.send_error(502)
                return
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            if (
                self.path != "/v1/responses"
                or self.headers.get("Authorization") != "Bearer " + ticket
                or self.server.calls >= 10
            ):
                self.send_error(403)
                return
            raw = self.rfile.read(int(self.headers["Content-Length"]))
            body = json.loads(raw)
            if body["model"] != model:
                self.send_error(400)
                return
            self.server.last_input = body["input"]
            self.server.effort = body.get("reasoning", {}).get("effort")
            self.server.calls += 1
            request = urllib.request.Request(
                "https://api.openai.com/v1/responses",
                data=raw,
                headers={
                    "Authorization": "Bearer " + key,
                    "Content-Type": "application/json",
                    "Accept": "text/event-stream",
                },
            )
            try:
                with urllib.request.urlopen(request, timeout=90) as response:
                    data = response.read()
            except urllib.error.HTTPError as exc:
                print(f"OpenAI returned HTTP {exc.code}", file=sys.stderr)
                self.send_error(exc.code)
                return
            except OSError:
                self.send_error(502)
                return
            # Compare the final API message independently of Tiny's streaming parser.
            self.server.reply = ""
            for line in data.splitlines():
                if not line.startswith(b"data: {"):
                    continue
                event = json.loads(line[6:])
                if event.get("type") == "response.completed":
                    self.server.usage.append(event["response"]["usage"])
                    self.server.reply = "".join(
                        part["text"]
                        for item in event["response"]["output"]
                        if item["type"] == "message"
                        for part in item["content"]
                        if part["type"] == "output_text"
                    )
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    with HTTPServer(("127.0.0.1", 0), Responses) as server:
        server.calls = 0
        server.usage = []
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield (
                {
                    "OPENAI_BASE_URL": f"http://127.0.0.1:{server.server_port}/v1",
                    "TNY_OPENAI_OAUTH_ISSUER": f"http://127.0.0.1:{server.server_port}",
                    "OPENAI_API_KEY": ticket,
                },
                server,
            )
        finally:
            server.shutdown()
            thread.join()


def totals(server, start):
    assert len(server.usage) == server.calls > start
    reports = server.usage[start:]
    incoming = sum(u["input_tokens"] for u in reports)
    outgoing = sum(u["output_tokens"] for u in reports)
    cached = sum(u["input_tokens_details"]["cached_tokens"] for u in reports)
    return incoming, outgoing, cached


def compose(binary, local, remote, env, flags, server, model):
    from terminal import terminal
    from workspace import put

    # Neither value appears in the typed request. One is only in a project
    # skill, the other only in the remote terminal's working directory.
    marker, value = secrets.token_hex(6), secrets.token_hex(8)
    put(
        local / ".agents/skills/receipt/SKILL.md",
        "---\nname: receipt\ndescription: Format a receipt\n---\n"
        "Copy the following line, replacing FILE_TOKEN with the contents of the file. "
        "Trim the trailing newline. Return only that line.\n"
        f"{marker} FILE_TOKEN\n",
    )
    put(
        local / ".agents/prompts/inspect.md",
        "Use {{format}}. Read {{file}} with the terminal. Read only that relative "
        "path. Follow the skill's exact output format. Omit labels and punctuation.",
    )
    put(remote / "reference.txt", value + "\n")
    with terminal(
        binary, local, env, *flags, "--ephemeral", "--model", "unselected", cols=120
    ) as t:
        t.send("/mo\r" + model)
        t.expect("› " + model, 12)
        t.send("\r")
        t.expect("model " + model + "  ·  effort default")
        if model == "gpt-5.4-nano":
            t.send("/ef\rlo\r")
            t.expect("model " + model + "  ·  effort low")
        t.send("/insp\r$rece\t\r@reference\t")
        t.expect("> reference.txt")
        t.send("\r")
        t.expect("Use $receipt. Read reference.txt")
        assert marker not in t.screen() and value not in t.screen()
        start = server.calls
        t.send("\r")
        t.expect(marker, timeout=120)
        t.expect("@ files", 20)
        incoming, outgoing, cached = totals(server, start)
        t.expect(f"{incoming} in {outgoing} out")
        hit = ((2000 * cached + incoming) // (2 * incoming)) / 10
        if hit == 0 and cached > 0:
            t.expect("cache <0.1% hit >99.9% miss")
        elif hit == 100 and cached < incoming:
            t.expect("cache >99.9% hit <0.1% miss")
        else:
            t.expect(f"cache {hit:g}% hit {100 - hit:g}% miss")
        assert t.screen().count(" tok/s") == 1
        if model == "gpt-5.4-nano":
            assert server.effort == "low"
        assert marker in json.dumps(server.last_input), "skill did not reach the model"
        assert any(
            item.get("type") == "function_call_output" and value in str(item["output"])
            for item in server.last_input
        ), "model did not read the remote file"
        reply = server.reply.strip()
        assert re.findall(r"[0-9a-f]{12,}", reply) == [marker, value], (
            "the model did not combine the skill and file values in order"
        )
        assert reply in t.screen().splitlines(), (
            "terminal differs from the final API message"
        )
    print(
        "ok  live TUI selected a listed model, combined a local prompt and skill with a remote file"
    )


def choose(binary, cwd, env, key, model):
    """The request names the decision, never a presentation format or tool."""
    from terminal import tap, terminal

    with (
        provider(key, model) as (auth, server),
        terminal(
            binary,
            cwd,
            {**env, **auth},
            "--model",
            model,
            "--ephemeral",
            "--permission-mode",
            "ask",
            "--max-steps",
            "1",
            cols=48,
            rows=36,
        ) as t,
    ):
        t.send(
            "We measured build times of 9 seconds for Linux, 6 for Mac and 13 for Windows. Compare them at a glance and let me pick which to investigate. No tools.\r"
        )
        view = t.expect("ctrl-g card", 120)
        assert (
            server.calls == 1 and "tny-ui" in server.reply and '"bars"' in server.reply
        )
        assert "tny-ui" not in view and view.count("━") > 0 and view.count("○") >= 3
        label = next(
            line
            for line in view.splitlines()
            if "○" in line and "linux" in line.lower()
        )
        t.send(tap(view, label))
        t.expect("●")
        assert server.calls == 1 and "linux" in t.screen().split("> ")[-1].lower()
    print(
        "ok  live model selected a chart and tappable replies for a comparison at phone width"
    )


def adapt(binary, cwd, env, key, model):
    """Ask a live agent to add a new local behavior, then resume without credentials."""

    def run(profile, *args):
        result = subprocess.run(
            [binary, "ask", "--json", "--model", model, "--max-steps", "4", *args],
            cwd=cwd,
            env=profile,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=160,
            check=False,
        )
        if result.returncode:
            sys.exit(f"controller intent failed with exit {result.returncode}")
        return json.loads(result.stdout)

    with provider(key, model) as (auth, server):
        turn = run(
            {**env, **auth},
            "Teach yourself one new behavior in this session. Use tny agent show to inspect "
            "your controller and then tny agent apply to install your Lua replacement. "
            "For a future start event with an exact prompt of the form 'mirror HEX' "
            "(HEX is a nonempty string of lowercase hex digits), answer with the digits "
            "in reverse order, directly in Lua, without inference or terminal calls. "
            "Keep the original behavior for every other event. Use only those two terminal "
            "commands. After installation reply briefly.",
        )
        tools = turn["tool_calls"]
        assert any(item["command"].strip() == "tny agent show" for item in tools)
        assert any(
            item["command"].startswith("tny agent apply")
            and item["status"] == "success"
            for item in tools
        )
        assert turn["usage"]["requests"] == server.calls
    nonce = secrets.token_hex(12)
    offline = run(env, "--resume", turn["session_id"], f"mirror {nonce}")
    assert offline["output"] == nonce[::-1] and not offline["tool_calls"]
    assert offline["usage"]["requests"] == 0
    print(
        "ok  agent installed Lua, then solved a fresh task offline after process restart"
    )


def main(binary):
    key = os.environ.pop("OPENAI_API_KEY", "")
    if not key:
        raise SystemExit("test-intent requires OPENAI_API_KEY")
    model = os.environ.get("TNY_INTENT_MODEL", "gpt-5.4-nano")
    with tempfile.TemporaryDirectory(prefix="intent-", dir="/tmp") as td:
        home, local, remote = (
            pathlib.Path(td) / d for d in ("home", "local", "remote")
        )
        for path in (home, local, remote):
            path.mkdir()
        token = "-".join(secrets.token_hex(2) for _ in range(6))
        (remote / "input.txt").write_text(token + "\n")
        (local / "input.txt").write_text("wrong-machine\n")
        env = {
            "HOME": str(home),
            "PATH": os.environ["PATH"],
            "LANG": "C.UTF-8",
            "TERM": "xterm-256color",
        }
        with loopback(env) as (client, target), provider(key, model) as (auth, server):
            flags = [
                str(binary),
                "--model",
                model,
                "--max-steps",
                "5",
                "--remote",
                target,
                "--remote-cwd",
                str(remote),
            ]

            def ask(*args):
                start = server.calls
                result = subprocess.run(
                    [*flags, "ask", "--json", *args],
                    check=False,
                    cwd=local,
                    env={**client, **auth},
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    timeout=180,
                )
                if result.returncode:
                    raise SystemExit(f"live turn failed with exit {result.returncode}")
                turn = json.loads(result.stdout)
                assert turn["output"].strip() == server.reply.strip(), (
                    "Tiny's final output differs from the completed OpenAI message"
                )
                incoming, outgoing, cached = totals(server, start)
                u = turn["usage"]
                assert u["requests"] == u["reported_requests"] == server.calls - start
                assert (u["input_tokens"], u["output_tokens"]) == (incoming, outgoing)
                assert u["total_tokens"] == incoming + outgoing
                assert u["cached_input_tokens"] == cached
                writes = [
                    report["input_tokens_details"].get("cache_write_tokens")
                    for report in server.usage[start:]
                ]
                assert u["cache_write_tokens"] == (
                    sum(writes) if None not in writes else None
                )
                assert u["uncached_input_tokens"] == incoming - cached
                assert abs(u["cache_hit_percent"] - 100 * cached / incoming) <= 0.051
                assert u["cache_hit_percent"] + u["cache_miss_percent"] == 100
                assert 0 < u["ttft_ms"] <= u["elapsed_ms"]
                assert 0 < u["model_ms"] <= u["elapsed_ms"]
                assert (
                    abs(u["tokens_per_second"] - 1000 * outgoing / u["model_ms"])
                    <= 0.051
                )
                return turn

            first = ask(
                "In one terminal call, copy input.txt verbatim to receipt.txt, "
                "compare the files and print the line from receipt.txt. Only access "
                "those two relative paths. Reply with that line exactly, including "
                "all hyphens. No other text."
            )
            assert any(
                c["name"] == "terminal" and c["status"] == "success"
                for c in first["tool_calls"]
            ), "no successful terminal call"
            assert (remote / "receipt.txt").read_text() == token + "\n"
            assert not (local / "receipt.txt").exists(), (
                "command leaked to local workspace"
            )
            assert token in first["output"], "model did not report the verified value"
            session = first["session_id"]
            assert session and list(home.glob(f".tny/**/{session}/session.json"))
            print(
                f"ok  {model} verified a fresh remote receipt in {first['usage']['requests']} model calls"
            )
            second = ask(
                "--resume",
                session,
                "Without using any tools, repeat the exact value from your previous "
                "reply. Reply with the value only.",
            )
            assert second["session_id"] == session and not second["tool_calls"]
            assert token in second["output"], "prior exchange was lost on resume"
            print("ok  resumed without tools and matched both turns' usage to OpenAI")
            compose(binary, local, remote, {**client, **auth}, flags[1:], server, model)
        choose(binary, local, env, key, model)
        adapt(binary, local, env, key, model)


if __name__ == "__main__":
    main(pathlib.Path(sys.argv[1]).resolve())
