"""Pin a real Codex terminal to a local Responses stream and the shipped MCP binary."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from terminal import Terminal
from ui_mcp import DOCS, FORM, VALID


class Responses(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        data = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        if not self.path.endswith("/responses"):
            return self.send_error(404)
        body = json.loads(data)
        self.server.calls.append(body)
        n = len(self.server.calls)
        response = {
            "id": f"resp_{n}",
            "object": "response",
            "status": "in_progress",
            "output": [],
            "model": body.get("model", "gpt-5.4"),
        }
        sequence = []

        def event(name, **kwargs):
            sequence.append({"type": name, "sequence_number": len(sequence), **kwargs})

        event("response.created", response=response.copy())
        if n == 1 and self.server.source is not None:
            arguments = json.dumps({"source": self.server.source})
            item = {
                "type": "function_call",
                "id": "fc_1",
                "call_id": "call_review",
                "name": "mcp__tny__tiny_ui",
                "arguments": arguments,
                "status": "completed",
            }
            for tool in body.get("tools", []):
                if tool["type"] == "namespace" and any(
                    t.get("name") == "tiny_ui" for t in tool.get("tools", [])
                ):
                    item.update(name="tiny_ui", namespace=tool["name"])
                elif tool["type"] == "function" and tool["name"].endswith("tiny_ui"):
                    item.update(name=tool["name"])
            event(
                "response.output_item.added",
                output_index=0,
                item={**item, "status": "in_progress", "arguments": ""},
            )
            event(
                "response.function_call_arguments.delta",
                item_id=item["id"],
                output_index=0,
                delta=arguments,
            )
        else:
            part = {
                "type": "output_text",
                "text": "Local fixture complete.",
                "annotations": [],
            }
            item = {
                "type": "message",
                "id": "msg_1",
                "role": "assistant",
                "content": [part],
                "status": "completed",
            }
            event(
                "response.output_item.added",
                output_index=0,
                item={**item, "content": [], "status": "in_progress"},
            )
            event(
                "response.output_text.delta",
                item_id=item["id"],
                output_index=0,
                content_index=0,
                delta=part["text"],
            )
        event("response.output_item.done", output_index=0, item=item)
        response.update(
            status="completed",
            output=[item],
            usage={
                "input_tokens": 10,
                "input_tokens_details": {"cached_tokens": 0},
                "output_tokens": 5,
                "output_tokens_details": {"reasoning_tokens": 0},
                "total_tokens": 15,
            },
        )
        event("response.completed", response=response)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        for evt in sequence:
            self.wfile.write(
                (
                    "event: " + evt["type"] + "\ndata: " + json.dumps(evt) + "\n\n"
                ).encode()
            )
        self.wfile.flush()


def paths(root):
    return {
        "HOME": str(root / "home"),
        "TMPDIR": str(root / "tmp"),
        "CODEX_HOME": str(root / "cx"),
        "PATH": os.environ["PATH"],
        "SHELL": "/bin/sh",
        "LANG": "C.UTF-8",
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
    }


@contextmanager
def codex(binary, ui, source=None, visual=None, launcher=()):
    with (
        tempfile.TemporaryDirectory(dir="/tmp") as directory,
        ThreadingHTTPServer(("127.0.0.1", 0), Responses) as server,
    ):
        root = Path(directory)
        project = root / "project"
        for leaf in ("home", "tmp", "cx", "project"):
            (root / leaf).mkdir()
        server.calls = []
        server.source = source
        server.root = root
        env = paths(root)
        if visual:
            env["VISUAL"] = str(visual)
        version = subprocess.check_output(
            [binary, "--version"], text=True, cwd=project, env=env, timeout=15
        )
        assert "0.179.0" in version, version
        config = f"""
model = "gpt-5.4"
model_provider = "loopback"
check_for_update_on_startup = false
[model_providers.loopback]
name = "Local verification"
base_url = "http://127.0.0.1:{server.server_port}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
[analytics]
enabled = false
[feedback]
enabled = false
[projects.{json.dumps(str(project))}]
trust_level = "trusted"
"""
        args = [
            *map(str, launcher),
            str(binary),
            "--no-daemon",
            "--sandbox",
            "read-only",
            "-C",
            str(project),
        ]
        if source is not None:
            trace = Path(__file__).with_name("ui_mcp_trace.py").resolve()
            mcp_args = [str(trace), str(ui), str(root / "mcp")]
            config += f"""
[mcp_servers.tny]
command = {json.dumps(sys.executable)}
args = {json.dumps(mcp_args)}
startup_timeout_sec = 15
tool_timeout_sec = 60
"""
            args.append("Review this form with tiny_ui.")
        (root / "cx/config.toml").write_text(config)
        t = Terminal(root, project, env)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            t.tmux("new-session", "-d", "-x", "104", "-y", "42", *args)
            yield t, server
        finally:
            subprocess.run(
                ["tmux", "-S", root / "sock", "kill-server"],
                stderr=subprocess.DEVNULL,
                check=False,
                **t.options,
            )
            server.shutdown()
            worker.join(3)


def messages(server, suffix):
    path = server.root / ("mcp." + suffix)
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text().splitlines()]


def run(binary, ui, action, snapshots):
    source = FORM if action != "preview" else (DOCS / "cover.tny.md").read_text()
    with codex(binary, ui, source) as (t, server):

        def capture(name):
            if snapshots:
                snapshots.mkdir(parents=True, exist_ok=True)
                (snapshots / f"codex-{name}.txt").write_text(t.screen())

        try:
            if action != "preview":
                t.expect_all("Field 1/4", "Server: tny", timeout=30)
                capture("form")
                if action == "accept":
                    for field in range(2, 5):
                        t.tmux("send-keys", "C-n")
                        t.expect(f"Field {field}/4")
                    t.send("Last light")
                    t.expect("Last light")
                    # Codex buffers printable bursts. Commit the field with
                    # the client's own navigation and assert it survived.
                    t.tmux("send-keys", "C-p")
                    t.expect("Field 3/4")
                    t.tmux("send-keys", "C-n")
                    t.expect_all("Field 4/4", "Last light", "enter to submit all")
                    capture("answer")
                    # Codex treats Enter immediately after a terminal burst
                    # as a pasted newline. Allow its paste window to close.
                    time.sleep(0.5)
                    t.tmux("send-keys", "Enter")
                elif action == "cancel":
                    t.tmux("send-keys", "Escape")
                else:
                    t.tmux("send-keys", "F6")
            t.expect("Local fixture complete.", 25)
            capture(action)
            incoming = messages(server, "in")
            outgoing = messages(server, "out")
            params = next(
                m["params"] for m in incoming if m.get("method") == "initialize"
            )
            assert "form" in params["capabilities"]["elicitation"]
            assert params["clientInfo"]["version"] == "0.179.0"
            prompts = [m for m in outgoing if m.get("method") == "elicitation/create"]
            assert len(prompts) == (0 if action == "preview" else 1)
            receipt = next(
                m["result"]["structuredContent"]
                for m in outgoing
                if "structuredContent" in m.get("result", {})
            )
            if action == "accept":
                assert receipt == {
                    "status": "submitted",
                    "id": "proof",
                    "values": VALID,
                }, receipt
            elif action == "preview":
                assert (
                    receipt["status"] == "preview"
                    and "Sunset over a lake" in receipt["text"]
                )
            else:
                assert receipt == {
                    "status": "cancelled" if action == "cancel" else "declined"
                }, receipt
            # Codex can issue an additional title-generation request. Count
            # actual user interactions and correlated tool results instead.
            assert sum(m.get("method") == "tools/call" for m in incoming) == 1
            returned = [
                item
                for req in server.calls[1:]
                for item in req.get("input", [])
                if isinstance(item, dict)
                and item.get("type") == "function_call_output"
                and item.get("call_id") == "call_review"
            ]
            assert returned and receipt["status"] in str(returned[0]), returned
            print(
                f"Codex {params['clientInfo']['version']} MCP {params['protocolVersion']} "
                f"elicitation.form, {action} → {receipt['status']}",
                flush=True,
            )
        except Exception:
            capture("failure")
            print("Provider calls", len(server.calls))
            print(
                "MCP",
                [
                    x.get("method", x.get("result", {}).get("action"))
                    for x in messages(server, "in")
                ],
            )
            print("Last response", str(messages(server, "out")[-1:])[:380])
            raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("ui", type=Path)
    parser.add_argument("--codex", default=shutil.which("codex"))
    parser.add_argument("--captures", type=Path)
    args = parser.parse_args()
    for action in ("accept", "decline", "cancel", "preview"):
        run(args.codex, args.ui.resolve(), action, args.captures)
