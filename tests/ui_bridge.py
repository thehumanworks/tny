"""Run the shipped CLI as a separate process. No terminal or network needed."""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

UI = Path(sys.argv[1]).resolve()
FIXTURES = Path(__file__).resolve().parents[1] / "crates/ui/examples/documents"
LIMIT = 1 << 20


class Host:
    def __init__(self, home):
        self.child = subprocess.Popen(
            [UI, "bridge", "--stdio"],
            cwd=home,
            env={"HOME": home, "TERM": "xterm-kitty", "KITTY_WINDOW_ID": "42"},
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.seq = 0
        self.address = {}
        hello = self.call("hello")
        assert hello["maxLine"] == LIMIT
        self.address = {
            "session": hello["session"],
            "instance": "m1:block1",
            "revision": 1,
        }

    def line(self, data, ident=None, code=None):
        self.child.stdin.write(data + b"\n")
        self.child.stdin.flush()
        raw = self.child.stdout.readline(LIMIT + 2)
        assert raw.endswith(b"\n") and b"\x1b" not in raw, raw[:100]
        result = json.loads(raw)
        assert result["v"] == 1 and result["id"] == ident
        if code:
            assert result["ok"] is False and result["error"]["code"] == code, result
            return result["error"]
        assert result["ok"] is True, result
        return result["result"]

    def call(self, op, *, code=None, **args):
        self.seq += 1
        msg = {"v": 1, "id": self.seq, "op": op, **self.address, **args}
        return self.line(json.dumps(msg).encode(), msg["id"], code)

    def key(self, kind, code=None, **fields):
        return self.call("input", code=code, event={"type": kind, **fields})

    def end(self, partial=b""):
        self.child.stdin.write(partial)
        self.child.stdin.close()
        assert self.child.wait(3) == 0
        assert self.child.stderr.read() == b""
        assert self.child.stdout.read() == b""


def invoke(*args, stdin=None, ok=True):
    p = subprocess.run(
        [UI, *args], input=stdin, capture_output=True, timeout=5, check=False
    )
    assert p.returncode == (0 if ok else 1), p.stderr
    assert b"\x1b" not in p.stdout + p.stderr
    return p.stdout.decode()


def selection(h):
    values = [10] * 100
    values[42] = 900
    data = ",".join(map(str, values))
    ids = ",".join(f"r{i}" for i in range(100))
    source = f'''---
tny: 1
---
<form id="investigate">
<series id="sample" label="Latency" unit="ms" values="{data}" ids="{ids}" />
<button action="submit">Stage</button>
</form>'''
    h.address["instance"] = "review:chart"
    frame = h.call("open", source=source, viewport={"width": 24, "height": 40})
    assert frame["values"] == {"sample": None}
    h.key("submit", "event")
    h.key("set", "event", id="sample", value="unknown")

    def click(frame, sample):
        hit = next(hit for hit in frame["frame"]["hits"] if hit.get("option") == sample)
        return h.key("pointer", x=hit["x"], y=hit["y"], phase="down")

    selected = click(frame, "r42")
    assert selected["values"]["sample"] == "r42"
    assert click(selected, "r43")["values"]["sample"] == "r43"
    h.key("left")
    assert h.call("render", viewport={"width": 80})["values"] == {"sample": "r42"}
    changed = h.call("replace", source=source.replace("900", "800"), revision=2)
    assert changed["values"] == {"sample": None}
    h.key("submit", "stale")
    h.address["revision"] = 2
    h.key("submit", "event")
    h.key("toggle")
    receipt = h.key("submit")
    assert (
        receipt["outcome"]["values"] == {"sample": "r42"} and receipt["revision"] == 2
    )
    assert "r42" in receipt["draft"] and "800 ms" in receipt["draft"]
    h.key("submit", "inactive")
    h.address.update(instance="review:cancel", revision=1)
    h.call("open", source=source)
    h.key("end")
    cancelled = h.key("cancel")
    assert not cancelled["values"] and not cancelled["draft"]
    assert cancelled["outcome"] == {"status": "cancelled"}
    h.key("submit", "inactive")


def check(home):
    doc = (FIXTURES / "cover.tny.md").read_bytes()
    fence = b"~~~tny-md\n" + doc + b"~~~\n"
    source = (
        "🧪 Release\n".encode()
        + fence
        + b"\n"
        + fence
        + b"~~~tny-md\nbad\n~~~\n~~~tny-md\n"
    )
    a, b, invalid = json.loads(invoke("fences", "-", stdin=source))
    for occurrence in [a, b]:
        assert source[occurrence["start"] : occurrence["end"]] == fence
        assert occurrence["valid"] and occurrence["source"].encode() == doc
    assert b["start"] > a["start"] and not invalid["valid"]
    h = Host(home)
    selection(h)
    series = (FIXTURES / "series.tny.md").read_text()
    for width in [24, 80]:
        h.address["instance"] = f"chart:{width}"
        view = h.call("open", source=series, viewport={"width": width, "height": 50})
        assert not view["interactive"]
        chart = "\n".join(view["plain"])
        assert "▁▁█▁" in chart and "Max 900 ms r3" in chart and "API  -3" in chart
        assert "r3 = 900 ms" in h.call("transcript")["text"]
        h.call("close")
        card = {
            "cards": [
                {
                    "id": "latency",
                    "title": "Latency",
                    "units": {"trend": "ms"},
                    "trend": [10, 12, 900, 11],
                }
            ]
        }
        rendered = invoke(
            "render", "--width", str(width), "-", stdin=json.dumps(card).encode()
        )
        assert "▁▁█▁" in rendered and "900 ms" in rendered and "#3" in rendered
    h.address["instance"] = "invalid"
    h.line(b"{}", code="id")
    h.line(b"{bad", code="json")
    h.line(b"{" + b"x" * LIMIT, code="limit")
    h.call("hello", v=999, code="version")
    h.call("open", source="bogus", code="document")
    h.call("input", event={"type": "activate"}, code="inactive")
    for filename in ("build", "print", "cover", "submit"):
        source = FIXTURES.joinpath(filename + ".tny.md").read_text()
        h.address["instance"] = "message:" + filename
        view = {"width": 72, "height": 100}
        start = h.call("open", source=source, viewport=view)
        assert start["document"] == json.loads(
            invoke("compile", "-", stdin=source.encode())
        )
        expected = invoke("render", "--width", "72", "-", stdin=source.encode())
        assert h.call("transcript")["text"] + "\n" == expected
        assert expected.isascii() and start["plain"]
        assert start["interactive"] and start["frame"]["hits"]
        assert "\x1b" not in json.dumps(start, ensure_ascii=False)
        h.call("open", source=source, instance="unrelated", code="busy")
        h.call("input", instance="other", event={"type": "activate"}, code="stale")
        h.call("input", revision=10, event={"type": "activate"}, code="stale")
        h.call("input", event={"type": "shell"}, code="invalid")
        h.call("replace", source=source, code="stale")
        h.call("render", viewport={"width": 0}, code="viewport")
        if filename == "cover":
            title = "v2 🦀 e\u0301"
            h.key("set", id="title", value=title)
            h.key("set", "event", id="title", value="\x1b]52;c;test\x07")
            h.key("next")
            h.key("toggle")
            h.call("input", id=h.seq, event={"type": "toggle"}, code="duplicate")
            after = h.call("replace", source=source, revision=2)
            assert after["values"] == {"title": title, "credit": True}
            h.key("activate", "stale")
            h.address["revision"] = 2
            h.call("answer", values={"title": "partial"}, code="event")
            h.key("next")
            receipt = h.key("activate")
            assert receipt["outcome"] == {
                "status": "submitted",
                "id": "cover",
                "values": after["values"],
            }
            assert title in receipt["draft"] and not receipt["interactive"]
        elif filename == "print":
            values = {"finish": "matte", "copies": 4, "rush": True}
            assert h.call("answer", values=values)["outcome"]["values"] == values
        elif filename == "submit":
            target = start["frame"]["hits"][0]
            result = h.key("pointer", x=target["x"], y=target["y"], phase="down")
            assert result["outcome"]["status"] == "submitted"
        else:
            h.key("right")
            narrow = h.call("render", viewport={"width": 27})
            assert narrow["values"]["jobs"] == 3
            result = h.key("cancel")
            assert result["outcome"] == {"status": "cancelled"}
            assert result["draft"] is None and not result["values"]
        h.key("activate", "inactive")
        h.call("open", source=source, code="reused")
        h.address["revision"] = 1
    h.address["instance"] = "failed-event"
    empty = doc.decode().replace('value="Last light"', "")
    h.call("open", source=empty, viewport={"ansi": True})
    h.key("next")
    h.key("next")
    for event in [{"type": "activate"}, {"type": "text", "text": "x" * 1025}]:
        error = h.call("input", code="event", event=event)
        assert "state" in error, error
        state = error["state"]
        assert state["focus"] == "title" and state["outcome"] is None
        assert state["ansi"] and state["values"]["title"] == ""
        hit = next(hit for hit in state["frame"]["hits"] if hit["id"] == "credit")
        clicked = h.key("pointer", x=hit["x"], y=hit["y"], phase="down")
        assert clicked["values"]["credit"] != state["values"]["credit"]
        h.key("prev")
    h.key("cancel")
    h.address["instance"] = "read-only"
    h.call("open", source="---\ntny: 1\n---\nStatus")
    h.call("answer", values={}, code="event")
    h.call("close")
    h.key("activate", "inactive")
    h.address["instance"] = "lost"
    h.call("open", source=source)
    h.child.kill()
    h.child.wait(3)
    fresh = Host(home)
    fresh.call("open", source=source, **h.address, code="session")
    fresh.call("input", event={"type": "activate"}, **h.address, code="session")
    fresh.key("activate", "inactive")
    fresh.end(b'{"v":1,"id":99,"op":"hello"}')


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(directory)
    print(
        "Bridge v1 passed for four documents, malformed lines, stale input and lost sessions"
    )
