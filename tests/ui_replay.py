"""Replay the same decisions through the bridge, standalone PTY, CLI and MCP."""

import json
import tempfile
from itertools import product

from ui_bridge import Host, invoke
from ui_mcp import AUTO, server
from ui_view import SOURCE, review


def conformance(home):
    source = SOURCE.encode()
    cli = invoke("render", "-", stdin=source)
    nodes = json.loads(invoke("compile", "-", stdin=source))
    h = Host(home)
    view = h.call("open", source=SOURCE)
    assert view["document"] == nodes and h.call("transcript")["text"] + "\n" == cli
    title = "Proof e\u0301 🪴"
    for event in [
        {"type": "text", "text": title},
        {"type": "next"},
        {"type": "toggle"},
        {"type": "next"},
        {"type": "activate"},
    ]:
        reached = h.call("input", event=event)
    decision = reached["outcome"]
    assert decision == {
        "id": "review",
        "status": "submitted",
        "values": {"title": title, "credit": True},
    }
    h.key("activate", "inactive")
    h.address["instance"] = "cancel"
    h.call("open", source=SOURCE)
    h.key("text", text=title)
    cancelled = h.key("cancel")["outcome"]
    assert cancelled == {"status": "cancelled"}
    h.key("submit", "inactive")
    h.end()

    for cancel in (False, True):
        with review(home, "-", data=source) as t:
            t.expect(b"Submit")
            t.send(b"\x1b[200~" + title.encode() + b"\x1b[201~")
            t.expect(title.encode())
            t.send(b"\x03" if cancel else b"\t \t\r\r")
            result = t.finish()
            if not cancel:
                assert result.pop("draft") == reached["draft"]
            assert result == (cancelled if cancel else decision)
    with server(*AUTO, caps={"elicitation": {"form": {}}}) as c:
        for cancel in (False, True):
            ident = c.call(SOURCE)
            question = c.receive()
            assert question["method"] == "elicitation/create"
            if cancel:
                c.write(id=question["id"], result={"action": "cancel"})
            else:
                c.accept(question["id"], decision["values"])
            result = c.reply(ident)["structuredContent"]
            assert result == (cancelled if cancel else decision)
            c.accept(question["id"], decision["values"])
            assert c.reply(c.send("ping")) == {}
    print("One Unicode approval and cancellation match across CLI, PTY, bridge and MCP")


def histories(home):
    h = Host(home)
    history = []
    trace = []
    actions = ["toggle", "replace", "reword", "stale", "cancel", "submit"]
    base = '---\ntny: 1\n---\n<form id="r"><check id="ok">{}</check><button action="submit">Send</button></form>'
    try:
        for index, history in enumerate(product(actions, repeat=3)):
            label = "Add credit"
            h.address.update(instance=f"occurrence-{index}", revision=1)
            h.call("open", source=base.format(label))
            selected = False
            review_needed = False
            closed = False
            trace = []
            for kind in history:
                trace.append(kind)
                if closed:
                    h.key("submit", "inactive")
                    continue
                if kind == "stale":
                    h.call(
                        "input",
                        event={"type": "submit"},
                        revision=h.address["revision"] + 1,
                        code="stale",
                    )
                    # A stale message must not affect the current answer.
                    state = h.call("render", viewport={"width": 29, "height": 6})
                elif kind == "cancel":
                    assert h.key(kind)["outcome"] == {"status": "cancelled"}
                    closed = True
                    continue
                elif kind == "submit":
                    if review_needed:
                        state = h.key(kind, "event")["state"]
                        assert state["focus"] == "ok"
                    else:
                        outcome = h.key(kind)["outcome"]
                        assert outcome == {
                            "status": "submitted",
                            "id": "r",
                            "values": {"ok": selected},
                        }
                        closed = True
                        continue
                elif kind == "toggle":
                    selected = not selected
                    review_needed = False
                    state = h.key("set", id="ok", value=selected)
                    h.call(
                        "input", id=h.seq, event={"type": "toggle"}, code="duplicate"
                    )
                else:
                    if kind == "reword":
                        label = "Publish now" if label == "Add credit" else "Add credit"
                        selected = False
                        review_needed = True
                    h.address["revision"] += 1
                    state = h.call("replace", source=base.format(label))
                assert state["values"] == {"ok": selected} and state["outcome"] is None
            if not closed:
                if review_needed:
                    h.key("submit", "event")
                    h.key("activate")
                assert h.key("submit")["outcome"]["values"] == {"ok": selected}
            h.key("submit", "inactive")
            h.call("open", source=base.format(label), code="reused")
        h.end()
    except Exception as e:
        h.child.kill()
        h.child.wait(3)
        raise AssertionError(
            f"Reproduce bridge history {history!r}, failing prefix {trace!r}"
        ) from e
    print(
        f"All {len(actions) ** 3} bounded helper histories preserved review, revision and one-shot completion"
    )


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as home:
        conformance(home)
        histories(home)
