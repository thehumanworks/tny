"""Black box MCP negotiation and one-use responses. No hosted model required."""

import contextlib
import json
import select
import subprocess
import sys
import tempfile
from pathlib import Path

UI = Path(sys.argv[1]).resolve()
DOCS = Path(__file__).resolve().parents[1] / "crates/ui/examples/documents"
FORM = """---
tny: 1
---
## Review the proof
Only a draft will be returned.
<form id="proof">
  <input id="title" label="Title" required />
  <check id="credit">Add photo credit</check>
  <choice id="finish" label="Finish" value="matte">
    <option value="matte">Matte</option>
    <option value="gloss">Gloss</option>
  </choice>
  <slider id="copies" label="Copies" min="1" max="10" value="3" />
  <button action="submit">Submit</button>
</form>
"""
VALID = {"title": "Last light", "copies": 3, "finish": "matte", "credit": False}
AUTO = ["--prompt", "auto"]


class Client:
    def __init__(self, process):
        self.p = process
        self.i = 0

    def write(self, **msg):
        data = json.dumps({"jsonrpc": "2.0", **msg}).encode() + b"\n"
        self.p.stdin.write(data)
        self.p.stdin.flush()

    def send(self, method, **params):
        self.i += 1
        self.write(method=method, id=self.i, params=params)
        return self.i

    def receive(self):
        assert select.select([self.p.stdout], [], [], 6)[0], "no MCP response"
        raw = self.p.stdout.readline()
        assert b"\x1b" not in raw
        msg = json.loads(raw)
        assert msg["jsonrpc"] == "2.0"
        return msg

    def reply(self, ident):
        msg = self.receive()
        assert msg.get("id") == ident and "result" in msg, msg
        return msg["result"]

    def call(self, source=FORM, **extra):
        return self.send(
            "tools/call", name="tiny_ui", arguments={"source": source, **extra}
        )

    def prompt(self, source=FORM):
        ident = self.call(source)
        msg = self.receive()
        assert msg.get("method") == "elicitation/create", msg
        assert "Review the proof" in msg["params"]["message"]
        return ident, msg["id"], msg["params"]

    def accept(self, q, data):
        self.write(id=q, result={"action": "accept", "content": data})


@contextlib.contextmanager
def server(*args, caps=None, version="2025-06-18"):
    with (
        tempfile.TemporaryDirectory() as home,
        subprocess.Popen(
            [UI, "mcp", *args],
            env={"HOME": home, "TERM": "xterm-kitty"},
            cwd=home,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            bufsize=0,
        ) as p,
    ):
        try:
            c = Client(p)
            hello = c.reply(
                c.send("initialize", protocolVersion=version, capabilities=caps or {})
            )
            assert hello["protocolVersion"] == version
            c.write(method="notifications/initialized")
            tool = c.reply(c.send("tools/list"))["tools"][0]
            assert tool["name"] == "tiny_ui"
            assert "source" in tool["inputSchema"]["properties"]
            yield c
        finally:
            p.stdin.close()
            code = p.wait(5)
            stderr = p.stderr.read()
            assert code == 0 and not stderr, (code, stderr)


def check():
    forms = {"elicitation": {"form": {}, "url": {}}}
    for options, caps, version in [
        ([], forms, "2025-06-18"),
        (AUTO, {}, "2025-06-18"),
        (AUTO, {"elicitation": {"url": {}}}, "2025-11-25"),
        (AUTO, forms, "2024-11-05"),
    ]:
        with server(*options, caps=caps, version=version) as c:
            result = c.reply(c.call())["structuredContent"]
            assert result["status"] == "preview" and "values" not in result
            assert "Title" in result["text"]
    with server(*AUTO, caps=forms) as c:
        tool = c.reply(c.send("tools/list"))["tools"][0]
        assert len(json.dumps(tool, separators=(",", ":")).encode()) <= 4340
        example = tool["description"].split("\n", 1)[1].split("</form>")[0] + "</form>"
        for source in (FORM, example):
            subprocess.run(
                [UI, "check", "--target", "mcp", "-"],
                input=source,
                text=True,
                check=True,
                capture_output=True,
            )
        request = c.call(example)
        prompt = c.receive()
        assert prompt["method"] == "elicitation/create"
        c.accept(prompt["id"], {"x": "A title"})
        assert c.reply(request)["structuredContent"]["values"] == {"x": "A title"}
        for name in ("cover", "build", "print", "submit", "series"):
            path = DOCS / f"{name}.tny.md"
            result = c.reply(c.call(path.read_text()))["structuredContent"]
            assert result["status"] == "preview" and "values" not in result, name
            check = subprocess.run(
                [UI, "check", "--target", "mcp", "--json", path],
                check=False,
                capture_output=True,
                text=True,
            )
            assert check.returncode == 1
            report = json.loads(check.stdout)
            assert result["reason"] == report["reason"]
            assert result["next"] == report["next"]
        assert c.reply(c.call("<script>"))["isError"]
        assert c.reply(c.call(FORM, cards=[]))["isError"]
        ident, q, params = c.prompt()
        schema = params["requestedSchema"]
        assert set(schema["required"]) == set(VALID)
        assert schema["properties"]["finish"]["enum"][:2] == ["matte", "gloss"]
        assert schema["properties"]["copies"]["maximum"] == 10
        assert "UTF-8 bytes" in schema["properties"]["title"]["description"]
        assert c.reply(c.send("ping")) == {}
        assert c.reply(c.call())["isError"]
        c.accept(q, VALID)
        assert c.reply(ident)["structuredContent"] == {
            "status": "submitted",
            "id": "proof",
            "values": VALID,
        }
        c.accept(q, VALID)
        assert c.reply(c.send("ping")) == {}
        ident, q, _ = c.prompt()
        c.accept(q, {**VALID, "title": "Я" * 512})
        assert c.reply(ident)["structuredContent"]["values"]["title"] == "Я" * 512
        ident, q, _ = c.prompt()
        c.accept(q, {**VALID, "title": "Я" * 513})
        failure = c.reply(ident)
        assert failure["isError"]
        assert "title exceeds 1,024 UTF-8 bytes" in failure["content"][0]["text"]
        assert "fresh review" in failure["content"][0]["text"]
        for invalid in [
            {**VALID, "finish": "Matte"},
            {**VALID, "title": "\x1b[2J"},
            {**VALID, "title": "  "},
            {**VALID, "copies": 12},
            {**VALID, "extra": "ignored?"},
            {**VALID, "credit": "yes"},
            {**VALID, "title": "🦀" * 257},
            {"title": "missing"},
        ]:
            ident, q, _ = c.prompt()
            c.accept(q, invalid)
            assert c.reply(ident)["isError"]
        for action, status in [("decline", "declined"), ("cancel", "cancelled")]:
            ident, q, _ = c.prompt()
            c.write(id=q, result={"action": action, "content": VALID})
            assert c.reply(ident)["structuredContent"] == {"status": status}
        ident, q, _ = c.prompt()
        c.write(id=q, error={"code": -32601, "message": "unsupported"})
        assert c.reply(ident)["structuredContent"]["status"] == "preview"
        ident, q, _ = c.prompt()
        c.write(method="notifications/cancelled", params={"requestId": ident})
        assert c.receive()["params"]["requestId"] == q
        ident2, q2, _ = c.prompt()
        assert q2 != q
        c.accept(q, VALID)
        assert c.reply(c.send("ping")) == {}
        c.accept(q2, {**VALID, "title": "new"})
        assert c.reply(ident2)["structuredContent"]["values"]["title"] == "new"
        c.prompt()  # Closing stdin with a pending question must stop promptly.
    with server(*AUTO, "--timeout", "1", caps={"elicitation": {}}) as c:
        ident, q, _ = c.prompt()
        assert c.receive()["params"]["requestId"] == q
        assert c.reply(ident)["structuredContent"] == {"status": "timeout"}
        c.accept(q, VALID)
        assert c.reply(c.send("ping")) == {}
    with server(*AUTO, caps=forms, version="2025-11-25") as c:
        ident, q, params = c.prompt()
        assert params["mode"] == "form"
        no_choice = params["requestedSchema"]["properties"]["finish"]["enum"][-1]
        c.accept(q, {**VALID, "finish": no_choice})
        assert c.reply(ident)["structuredContent"]["values"]["finish"] is None
    print(
        "MCP preview, forms, exact values, cancellation, decline, expiry, replay and disconnect passed"
    )


if __name__ == "__main__":
    check()
