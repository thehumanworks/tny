"""Stop a reply mid-sentence and inspect real terminal cells and scrollback."""

import json
import queue
import re

from programmable import BIN, service, terminal


class Stream:
    def __init__(self):
        self.data = queue.Queue()

    def __call__(self, h):
        h.body()
        h.send_response(200)
        h.send_header("Content-Type", "text/event-stream")
        h.send_header("Connection", "close")
        h.end_headers()
        h.close_connection = True
        while True:
            chunk = self.data.get(timeout=20)
            event = (
                {"type": "response.output_text.delta", "delta": chunk}
                if chunk is not None
                else {"type": "response.completed", "response": {"status": "completed"}}
            )
            h.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())
            h.wfile.flush()
            if chunk is None:
                break

    def rows(self, start, end):
        self.data.put("".join(f"result-{i:03}\n" for i in range(start, end)))


def history(t):
    return t.tmux("capture-pane", "-p", "-S", "-")


def lines(t, count):
    text = history(t)
    assert re.findall(r"^result-(\d+)$", text, re.MULTILINE) == [
        f"{i:03}" for i in range(count)
    ], text


def test_live():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=90, rows=26) as t:
        t.send("stream a long message\r")
        t.expect("ctrl-c interrupt")
        reply.rows(0, 14)
        reply.data.put("in progr")
        view = t.expect("in progr")
        assert "result-000" in view and "result-013" in view, view
        lines(t, 14)
        reply.data.put("ess\n")
        reply.rows(14, 70)
        view = t.expect("result-069")
        # Fill the pane before scrolling. Early lines must already be in the primary history.
        assert "result-048" in view, view
        lines(t, 70)
        assert "in progress\n" in history(t)
        t.send("/mo")
        t.expect("choose a model")
        t.send("\x03")
        t.expect("ctrl-c interrupt")
        reply.data.put("last wor")
        before = t.expect("last wor").splitlines().index("last wor")
        reply.data.put("d")
        reply.data.put(None)
        t.expect("tok/s")
        after = t.expect("@ files").splitlines().index("last word")
        assert 0 <= before - after <= 2, (before, after)
        lines(t, 70)
        text = history(t)
        assert text.count("last word") == 1 and text.count("in progress") == 1
        assert "ctrl-c interrupt" not in text and "choose a model" not in text
    print(
        "ok  in-flight text fills the pane, scrolls into native history and stays put on completion"
    )


def test_paragraph():
    reply = Stream()
    with service(reply) as (root, env), terminal(BIN, root, env, cols=44, rows=13) as t:
        t.send("wrap a single paragraph\r")
        reply.data.put("".join(f"span{i:03} " for i in range(160)))
        t.expect("span159")
        assert "span000" in history(t)
        t.size(32, 16)
        reply.data.put("".join(f"span{i:03} " for i in range(160, 226)) + "boundary")
        t.expect("boundary")
        reply.data.put("\n" + chr(96) * 3 + "diff\n+plus\n-minus\n")
        t.expect("│ -minus")
        reply.data.put(chr(96) * 3 + "\nall done")
        reply.data.put(None)
        t.expect("@ files")
        text = t.tmux("capture-pane", "-p", "-J", "-S", "-")
        assert re.findall(r"span(\d+)", text) == [f"{i:03}" for i in range(226)], text
        assert text.count("│ +plus") == text.count("│ -minus") == 1
    print("ok  a long paragraph survives a resize and code fences keep their styling")


if __name__ == "__main__":
    test_live()
    test_paragraph()
