"""Goals across the real CLI, terminal, supervisor and v1 socket."""

import json
import pathlib
import subprocess
import sys
import tempfile
import time

from programmable import BIN, answer, ask, call, cli, service
from terminal import terminal

sys.path.insert(
    0, str(pathlib.Path(__file__).resolve().parents[1] / "integrations" / "goals")
)
from tiny import Tiny


def goals(root, env, *args):
    return json.loads(cli(root, env, "goals", "--json", *args).stdout)


def test_delegation():
    requests = []
    replies = [
        '{"steps":[{"task":"write greeting"},{"task":"inspect it","deep":true}]}',
        ("echo Hello > greeting",),
        "created greeting",
        "read greeting",
        '{"verdict":"repair","evidence":"include punctuation"}',
        ("echo 'Hello!' > greeting",),
        "corrected punctuation",
        ("cat greeting",),
        '{"verdict":"pass","evidence":"verified greeting","idea":"localize","memory":{"key":"greeting","text":"Use formal greetings"}}',
    ]

    def fixture(h):
        req = h.body()
        requests.append(req)
        assert [tool["name"] for tool in req["tools"]] == ["terminal"]
        if len(requests) == 1:
            answer(h, "foreground")
            return
        reply = replies.pop(0)
        if isinstance(reply, tuple):
            call(h, reply[0])
        else:
            answer(h, reply)

    with service(fixture) as (root, env):
        env.update(
            OPENAI_MODEL="fast",
            OPENAI_STRONG_MODEL="strong",
            OPENAI_STRONG_EFFORT="high",
        )
        foreground = ask(root, env, "normal session")
        goal = goals(root, env, "add", "write a formal greeting")
        assert goal["phase"] == "queued"
        assert not goals(root.parent, env, "list")["goals"]
        cli(root, env, "goals", "run", "--goal-activity")
        assert "normal session" in json.dumps(requests[1])
        assert "Hello!" in json.dumps(requests[-1])
        result = goals(root, env, "show", goal["id"])
        assert result["phase"] == "done" and result["repairs"] == 1
        assert result["idea"] == "localize"
        assert (root / "greeting").read_text() == "Hello!\n"
        assert len({run["session"] for run in result["runs"]}) == 6
        assert [r["model"] for r in requests] == ["fast"] * 4 + ["strong"] * 6
        assert all(r["reasoning"]["effort"] == "high" for r in requests[4:])
        assert "created greeting" in json.dumps(requests[4])
        assert "include punctuation" in json.dumps(requests[6])
        assert not replies
        assert goals(root, env, "eval")["reviews"] == 2
        assert (
            json.loads(cli(root, env, "session", "last").stdout)["session_id"]
            == foreground["session_id"]
        )
        memory = goals(root, env, "memory")
        assert not memory["saved"]
        candidate = memory["pending"][0]["id"]
        goals(root, env, "keep", candidate)
        assert goals(root, env, "memory")["saved"][0]["goal"] == goal["id"]
        goals(root, env, "forget", candidate)
        assert goals(root, env, "memory") == {"pending": [], "saved": []}
        for flag in [["--ephemeral"], ["--permission-mode", "ask"]]:
            cli(root, env, *flag, "goals", "add", "forbidden", status=1)
        lines = (
            b'bad\n{"v":3,"command":{"op":"list"}}\n{"v":1,"command":{"op":"list"}}\n'
        )
        errors = cli(root, env, "goals", "api", data=lines).stdout.splitlines()
        assert ["error" in json.loads(line) for line in errors] == [True, True, False]
    print("ok  delegation, repair, routing, scoped memory and protocol errors")


def until(f):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if f():
            return
        time.sleep(0.03)
    raise AssertionError("goal did not reach expected state")


def test_service():
    def fixture(h):
        req = h.body()
        assert req["model"] == "pinned" and req["reasoning"]["effort"] == "low"
        content = json.dumps(req["input"])
        if "Plan the requested" in content:
            answer(h, '{"steps":[{"task":"report"}]}')
        elif "Independently check" in content:
            answer(h, '{"verdict":"pass","evidence":"check complete"}')
        else:
            answer(h, "ready")

    with (
        service(fixture) as (root, env),
        tempfile.TemporaryDirectory(dir="/tmp") as sockets,
    ):
        path = pathlib.Path(sockets) / "tiny.sock"
        client = Tiny(path)
        with subprocess.Popen(
            [BIN, "goals", "serve", path], env=env, cwd=root, stdout=subprocess.DEVNULL
        ) as server:
            try:
                until(path.exists)
                assert path.stat().st_mode & 0o077 == 0
                cli(root, env, "goals", "run", status=1)
                options = {
                    "id": "daily",
                    "every": 3600,
                    "model": "pinned",
                    "effort": "low",
                }
                for _ in range(2):
                    client.add("check periodically", **options)
                assert len(client.list()["goals"]) == 1
                until(lambda: client.show("daily")["phase"] == "sleeping")
                assert client.show("daily")["cycle"] == 1
                assert client.cancel("daily")["phase"] == "cancelled"
            finally:
                server.terminate()
                assert server.wait(timeout=10) == 0
        assert not path.exists()
    print("ok  socket SDK, ownership, recurring goals and pinned routes")


def test_tui():
    def fixture(h):
        h.body()
        answer(h, "no structured plan")

    with service(fixture) as (root, env), terminal(BIN, root, env, cols=110) as t:
        t.send("/goal verify docs\r")
        t.expect("queued")
        t.send("/goals start\r")
        t.expect("Supervising workspace")
        t.send("draft stays here")
        t.expect_all("blocked", "invalid plan", "draft stays here")
        t.send("\x03/goals stop\r")
        t.expect("Goal supervisor stopped")
    print("ok  proactive terminal notice preserves an unsent draft")


if __name__ == "__main__":
    test_delegation()
    test_service()
    test_tui()
