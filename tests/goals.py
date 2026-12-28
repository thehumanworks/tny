"""Goals across the real CLI, terminal, supervisor and v1 socket."""

import fcntl
import hashlib
import json
import pathlib
import subprocess
import sys
import tempfile
import threading
import time

from loopback_ssh import loopback
from programmable import BIN, answer, ask, call, cli, service
from terminal import terminal

sys.path.insert(
    0, str(pathlib.Path(__file__).resolve().parents[1] / "integrations" / "goals")
)
from tiny import Tiny


def goals(root, env, *args):
    return json.loads(cli(root, env, "goals", "--json", *args).stdout)


def test_foreground_goals():
    requests = []
    commands = [
        "tny goals list",
        "tny goals add 'Finish the migration and verify the schema'",
        "tny goals every 3600 'Report failed imports'",
    ]

    def fixture(h):
        req = h.body()
        requests.append(req)
        assert [tool["name"] for tool in req["tools"]] == ["terminal"]
        if commands:
            call(h, commands.pop(0), f"call_{len(requests)}")
        else:
            answer(h, "done")

    with service(fixture) as (root, env):
        # Host commands must work even when the shell cannot find Tiny.
        env["PATH"] = str(root)
        report = ask(
            root,
            env,
            "--model",
            "fast",
            "Finish the migration after I disconnect and report failed imports hourly.",
        )
        guide = requests[0]["instructions"]
        assert "proactively queue" in guide and "supervisor" in guide
        assert "tny goals add" in guide and "tny goals every" in guide
        assert all(t["status"] == "success" for t in report["tool_calls"])
        routine, once = goals(root, env, "list")["goals"]
        assert routine["every"] == 3600 and routine["text"] == "Report failed imports"
        added = json.loads(report["tool_calls"][2]["output"].split("\n", 1)[1])
        assert added == goals(root, env, "show", routine["id"])
        assert once["every"] is None and once["phase"] == "queued"
        assert once["id"] in report["tool_calls"][1]["output"]
        commands.append(f"tny goals show {once['id']}")
        report = ask(root, env, "What did you queue for the migration?")
        detail = json.loads(report["tool_calls"][0]["output"].split("\n", 1)[1])
        assert detail == goals(root, env, "show", once["id"])
        assert detail["pins"]["model"] == "fast"
        commands.append("tny goals every 1h 'Private task text'")
        failed = ask(root, env, "Schedule a routine")["tool_calls"][0]
        assert failed["status"] == "error"
        assert "whole seconds" in failed["output"] and "e.g. 3600" in failed["output"]
        assert "Private task text" not in failed["output"]
        for flags in (["--ephemeral"], ["--permission-mode", "ask"]):
            commands.append("tny goals add forbidden")
            report = ask(root, env, *flags, "continue after I leave")
            assert "tny goals add" not in requests[-1]["instructions"]
            assert report["tool_calls"][0]["status"] in ("error", "denied")
        assert len(goals(root, env, "list")["goals"]) == 2
    print("ok  foreground goals use the workspace ledger and session permissions")


def test_goal_steps():
    requests = 0
    efforts = set()

    def fixture(h):
        nonlocal requests
        efforts.add(json.dumps(h.body().get("reasoning")))
        requests += 1
        if requests == 1:
            answer(h, '{"steps":[{"task":"inspect"}]}')
        elif requests <= 17:
            call(h, "tny agent show", f"call_{requests}")
        elif requests == 18:
            answer(h, '{"status":"complete","report":"inspected"}')
        else:
            answer(h, '{"verdict":"pass","evidence":"verified"}')

    with service(fixture) as (root, env):
        goal = goals(root, env, "add", "long worker")
        agent = root / "worker.lua"
        agent.write_bytes(cli(root, env, "agent", "show").stdout + b"\n-- worker")
        cli(root, env, "goals", "run", "--agent", agent)
        done = goals(root, env, "show", goal["id"])
        assert done["phase"] == "done"
        assert requests == 19
        # Only the worker runs the given controller, and no stage changes it.
        plan, work, check = (run["metrics"] for run in done["runs"])
        given = hashlib.sha256(agent.read_bytes()).hexdigest()
        assert work["controller"] == given != plan["controller"] == check["controller"]
        assert not any(m["changed"] for m in (plan, work, check))
        # A compatible endpoint gets no automatic effort upgrade.
        assert len(efforts) == 1, efforts

        requests = 0
        goal = goals(root, env, "add", "limited worker")
        cli(root, env, "goals", "run", "--max-steps", "2")
        result = goals(root, env, "show", goal["id"])
        assert result["phase"] == "blocked" and "step limit reached" in result["update"]
        assert requests == 3
        resumed = goals(root, env, "resume", goal["id"], "keep", "going")
        assert (resumed["phase"], resumed["guidance"]) == ("queued", "keep going")
    print("ok  goal workers can exceed 16 requests and inherit the supervisor limit")


def test_delegation():
    requests = []
    replies = [
        '{"steps":[{"task":"write greeting"},{"task":"inspect it","deep":true}]}',
        ("echo Hello > greeting",),
        '{"status":"complete","report":"created greeting"}',
        '{"status":"complete","report":"read greeting"}',
        '{"verdict":"repair","evidence":"include punctuation"}',
        ("echo 'Hello!' > greeting",),
        '{"status":"complete","report":"corrected punctuation"}',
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
        instructions = "Stable project instructions.\n" * 200
        (root / "AGENTS.md").write_text(instructions)
        foreground = ask(root, env, "normal session")
        goal = goals(root, env, "add", "write a formal greeting")
        assert goal["phase"] == "queued"
        assert not goals(root.parent, env, "list")["goals"]
        cli(root, env, "goals", "run", "--agent", "missing", status=1)
        cli(root, env, "goals", "run", "--goal-activity")
        assert "normal session" in json.dumps(requests[1])
        assert "Hello!" in json.dumps(requests[-1])
        result = goals(root, env, "show", goal["id"])
        assert result["phase"] == "done" and result["repairs"] == 1
        assert result["idea"] == "localize"
        assert (root / "greeting").read_text() == "Hello!\n"
        assert len({run["session"] for run in result["runs"]}) == 6
        prefix = requests[1]["instructions"]
        assert "tny goals add" not in prefix and "tny delegate NAME" not in prefix
        assert "Recent session titles" not in json.dumps(requests[2:])
        assert instructions.strip() in prefix
        assert all(req["instructions"] == prefix for req in requests[1:])
        shared = requests[1]["input"][0]["content"].split("</tny-context>")[0]
        assert "write a formal greeting" in shared
        assert all(
            req["input"][0]["content"].startswith(shared) for req in requests[1:]
        )
        for run, index in zip(result["runs"], [1, 2, 4, 5, 6, 8], strict=True):
            assert run["session"] in json.dumps(requests[index]["input"])
            assert run["session"] not in prefix
        assert [r["model"] for r in requests] == ["fast"] * 4 + ["strong"] * 6
        assert all(r["reasoning"]["effort"] == "high" for r in requests[4:])
        assert "created greeting" in json.dumps(requests[4])
        assert "include punctuation" in json.dumps(requests[6])
        assert not replies
        # Resuming a stage by ID still uses its saved goal assignment.
        replies.extend([("tny goals add localize",), "suggestion only"])
        resumed = ask(root, env, "--resume", result["runs"][-1]["session"], "continue")
        assert "tny goals add" not in requests[-1]["instructions"]
        assert "goal sessions cannot manage goals" in resumed["tool_calls"][0]["output"]
        assert len(goals(root, env, "list")["goals"]) == 1
        assert goals(root, env, "eval")["reviews"] == 2
        assert (
            json.loads(cli(root, env, "session", "last").stdout)["session_id"]
            == foreground["session_id"]
        )
        replies.append("foreground again")
        continued = ask(root, env, "--continue", "back to normal")
        assert continued["session_id"] == foreground["session_id"]
        # A finished goal no longer needs its sessions.
        cli(root, env, "sessions", "remove", result["runs"][0]["session"])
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
        lines = b'{"v":1,"command":{"op":"add","text":"no"}}\n{"v":1,"command":{"op":"list"}}\n'
        replies = cli(root, env, "goals", "api", "--permission-mode", "ask", data=lines)
        assert [
            "error" in json.loads(line) for line in replies.stdout.splitlines()
        ] == [True, False]
    print("ok  delegation, repair, routing, scoped memory and protocol errors")


def until(f):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if f():
            return
        time.sleep(0.03)
    raise AssertionError("goal did not reach expected state")


def inspect_command(root, env, output, prefix):
    command = next(line.strip() for line in output.splitlines() if prefix in line)
    assert command.startswith(prefix)
    return subprocess.check_output(
        ["/bin/sh", "-c", command],
        cwd=root,
        env={**env, "PATH": f"{BIN.parent}:{env['PATH']}"},
        text=True,
        timeout=15,
    )


def check_pause(root, env, goal, stderr, *options):
    planner, worker = goal["runs"]
    command = f"tny session {worker['session']}"
    before = goals(root, env, "list", *options)
    assert before["reconcile"] == goal["id"]
    assert "tny session" not in json.dumps(before)
    listing = cli(root, env, "goals", "list", *options).stdout.decode()
    with terminal(BIN, root, env, *options, cols=220, rows=35) as t:
        notice = t.expect_all("Workspace paused", command)
        t.send("/goals\r")
        view = t.expect("queued")
        assert view.count(command) == 2, view
    for output in (stderr.decode(), listing, notice, view):
        assert command in output and planner["session"] not in output, output
        session = json.loads(inspect_command(root, env, output, command))
        assert session["session_id"] == worker["session"]
        if goal["phase"] == "cancelled":
            assert "cancel that goal again" in output and "resume" not in output
    assert goals(root, env, "list", *options) == before


def check_missing_session(root, env, goal, *options):
    session = goal["runs"][-1]["session"]
    (root / ".tny/runs" / session).rename(root / "missing")
    fallback = f"tny goals show {goal['id']}"
    listing = cli(root, env, "goals", "list", *options).stdout.decode()
    with terminal(BIN, root, env, *options, cols=220) as t:
        notice = t.expect(fallback)
    for output in (listing, notice):
        assert "tny session" not in output
        details = inspect_command(root, env, output, fallback)
        assert goal["id"] in details and session in details, details


def test_interrupted_worker(cancel=False):
    requests = []

    def fixture(h):
        requests.append(h.body())
        if len(requests) == 1:
            answer(h, '{"steps":[{"task":"record one delivery"}]}')
        elif len(requests) == 2:
            call(h, "echo delivered >> deliveries && sleep 2 && touch finished")
        else:
            answer(h, "unexpected replay")

    with service(fixture) as (root, env):
        goal = goals(root, env, "add", "Deliver once")
        with subprocess.Popen(
            [BIN, "goals", "run"], env=env, cwd=root, stdout=subprocess.DEVNULL
        ) as supervisor:
            try:
                until((root / "deliveries").exists)
                assert not (root / "finished").exists()
            finally:
                supervisor.kill()
        second = goals(root, env, "add", "wait for reconciliation")
        if cancel:
            goals(root, env, "cancel", goal["id"])
            session = goals(root, env, "show", goal["id"])["runs"][-1]["session"]
            kept = cli(root, env, "sessions", "remove", session, status=1)
            assert b"start it if it is not running" in kept.stderr, kept.stderr
        restart = cli(root, env, "goals", "run")
        assert goals(root, env, "list")["reconcile"] == goal["id"]
        assert goals(root, env, "show", second["id"])["phase"] == "queued"
        recovered = goals(root, env, "show", goal["id"])
        check_pause(root, env, recovered, restart.stderr)
        # Run from the workspace, the command needs no --cwd.
        command = f"tny session {recovered['runs'][-1]['session']}"
        assert command in restart.stderr.decode().splitlines()
        # The pause keeps the interrupted run, even once the goal is cancelled.
        session = recovered["runs"][-1]["session"]
        kept = cli(root, env, "sessions", "remove", session, status=1)
        action = b"cancel it again" if cancel else b"the user has cancelled it"
        assert goal["id"].encode() in kept.stderr, kept.stderr
        assert action in kept.stderr, kept.stderr
        # Cancelling is enough now, and works while a supervisor is running.
        assert b"start it" not in kept.stderr, kept.stderr
        # An agent can see this too, and it may not cancel or run goals.
        assert b"tny goals" not in kept.stderr, kept.stderr
        assert (root / ".tny/runs" / session / "session.json").exists()
        if cancel:
            assert recovered["phase"] == "cancelled"
        else:
            assert recovered["phase"] == "blocked" and "unknown" in recovered["update"]
            check_missing_session(root, env, recovered)
        until((root / "finished").exists)
        assert len(requests) == 2
        assert (root / "deliveries").read_text() == "delivered\n"
        goals(root, env, "cancel", goal["id"])
        assert goals(root, env, "list")["reconcile"] is None
        if cancel:
            cli(root, env, "sessions", "remove", session)
        else:
            # The blocked case moved its journal away above.
            planner = recovered["runs"][0]["session"]
            cli(root, env, "sessions", "remove", planner)
    print("ok  killing a supervisor after a terminal effect blocks replay on restart")


def test_unknown_remote():
    requests = []

    def fixture(h):
        requests.append(h.body())
        if len(requests) == 1:
            answer(h, '{"steps":[{"task":"deliver"}]}')
        else:
            # OpenSSH reserves this status for an unknown remote outcome.
            call(h, "echo delivered >> receipt; exit 255")

    with service(fixture) as (root, env), loopback(env) as (client, target):
        cwd = root / "worker's $project"
        cwd.mkdir()
        options = ("--cwd", cwd, "--remote", target, "--remote-cwd", cwd)

        def remote(*args):
            return goals(root, client, *options, *args)

        first = remote("add", "Deliver once")
        second = remote("add", "Wait for reconciliation")
        run = cli(root, client, "goals", "run", *options)
        assert remote("list")["reconcile"] == first["id"]
        recovered = remote("show", first["id"])
        assert recovered["phase"] == "blocked"
        check_pause(root, client, recovered, run.stderr, *options)
        check_missing_session(root, client, recovered, *options)
        assert remote("show", second["id"])["phase"] == "queued"
        assert len(requests) == 2 and (cwd / "receipt").read_text() == "delivered\n"
        remote("cancel", first["id"])
        assert remote("list")["reconcile"] is None
    print("ok  unknown SSH outcome pauses the whole queue with a live supervisor")


def test_effort():
    requests = []

    def fixture(h):
        request = h.body()
        requests.append(request)
        content = json.dumps(request["input"])
        if "Plan the requested" in content:
            answer(h, '{"steps":[{"task":"report","deep":true}]}')
        elif "Independently check" in content:
            answer(h, '{"verdict":"pass","evidence":"checked"}')
        else:
            answer(h, '{"status":"complete","report":"ready"}')

    with service(fixture, openai=True) as (root, env):
        goals(root, env, "add", "legacy", "--model", "gpt-4.1")
        cli(root, env, "goals", "run")
        assert len(requests) == 3
        assert all("reasoning" not in req for req in requests)
        requests.clear()
        intent = "release checklist " * 600
        goals(root, env, "add", intent)
        cli(root, env, "goals", "run")
        assert len(requests) == 3
        prefix = requests[0]["input"][:2]
        assert prefix[0]["role"] == "developer"
        shared = prefix[1]["content"].split("</tny-context>")[0]
        assert intent in shared
        for req in requests[1:]:
            assert req["input"][0] == prefix[0]
            assert req["input"][1]["content"].startswith(shared)
            assert req["reasoning"]["effort"] == "high"
        requests.clear()
        env["OPENAI_EFFORT"] = "xhigh"
        goals(root, env, "add", "deep work")
        cli(root, env, "goals", "run")
        assert len(requests) == 3
        assert all(req["reasoning"]["effort"] == "xhigh" for req in requests)
        with terminal(BIN, root, env, cols=110) as t:
            t.expect_all("done", "deep work", "checked")
        with terminal(BIN, root, env, cols=110) as t:
            t.send("new draft")
            assert "deep work" not in t.expect("new draft")
    print("ok  model-aware effort and stable developer and goal prefixes")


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
            answer(h, '{"status":"complete","report":"ready"}')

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


def test_cancel_running_turn():
    started, release = threading.Event(), threading.Event()

    def fixture(h):
        h.body()
        started.set()
        release.wait(30)
        h.close_connection = True

    with service(fixture) as (root, env):
        goal = goals(root, env, "add", "wait for the model")
        with subprocess.Popen(
            [BIN, "goals", "run"], env=env, cwd=root, stdout=subprocess.DEVNULL
        ) as supervisor:
            try:
                assert started.wait(10)
                goals(root, env, "cancel", goal["id"])
                # The model has not answered, and will not for a while.
                assert supervisor.wait(timeout=10) == 0
            finally:
                supervisor.kill()
                release.set()
    print("ok  cancelling a goal ends the turn that is running it")


def test_cancel_warning():
    with service(None) as (root, env):
        goal = goals(root, env, "add", "review releases")
        goal_id = goal["id"]
        path = next(root.glob(".tny/workspaces/*/goals-v1/ledger.json"))
        board = json.loads(path.read_text())
        current = board["goals"][0]
        session = "0123456789abcdef"
        warning = "Warning: Cancelled during execution."

        def render(action):
            return cli(root, env, "goals", action, goal_id).stdout.decode()

        assert warning not in render("cancel")
        for stage in ("planning", "working", "verifying"):
            run = {"session": session, "stage": stage, "started": 1, "report": ""}
            current.update(phase=stage, runs=[run])
            path.write_text(json.dumps(board))
            cancelled = render("cancel")
            saved = json.loads(path.read_text())["goals"][0]
            assert goals(root, env, "show", goal_id) == saved
            assert goals(root, env, "cancel", goal_id) == saved
            for output in (cancelled, render("show")):
                assert warning in output and f"Session: {session}" in output
                assert output.count("possible effects") == 1
            assert warning not in cli(root, env, "goals", "list").stdout.decode()
            path.write_text(json.dumps(board))
            for action in ("cancel", "show"):
                with terminal(BIN, root, env, cols=130) as t:
                    t.send(f"/goals {action} {goal_id}\r")
                    t.expect_all(warning, "possible effects", f"Session: {session}")

        latest = saved["runs"][-1]
        current.update(phase="cancelled", update=saved["update"])
        current["runs"] = [latest, dict(latest, session="")]
        path.write_text(json.dumps(board))
        output = render("cancel")
        assert warning in output and session not in output and "Session:" not in output

        for update, report in [
            (saved["update"], "unrelated"),
            ("unrelated", saved["update"]),
            ("arbitrary question", "arbitrary question"),
        ]:
            current.update(update=update, runs=[latest, dict(latest, report=report)])
            path.write_text(json.dumps(board))
            for action in ("cancel", "show"):
                output = render(action)
                assert warning not in output and "arbitrary question" not in output
    print("ok  cancellation warnings identify only the interrupted run")


def test_invalid_intervals():
    text = "Report failed imports"
    syntax = "whole seconds from 60 to 31536000 inclusive (e.g. 3600)"
    bounds = "interval must be 60–31536000 seconds"
    with service(None) as (root, env):
        for seconds, expected in [
            ("1h", syntax),
            ("18446744073709551616", syntax),
            ("59", bounds),
            ("31536001", bounds),
        ]:
            args = ("every", seconds, text)
            error = cli(root, env, "goals", *args, status=1).stderr.decode()
            assert expected in error, error
            with terminal(BIN, root, env) as t:
                t.send("/goals " + " ".join(args) + "\r")
                t.expect(expected)
        assert goals(root, env, "list")["goals"] == []
    print("ok  CLI and TUI explain invalid intervals without queuing goals")


def test_goal_objectives():
    prefix = "Check " + "x" * 64
    with service(None) as (root, env):
        objectives = {}
        for ending in ("東京", "Zürich"):
            text = prefix + "\n\x1b[2J\t" + ending
            goal = goals(root, env, "add", text)
            objectives[goal["id"]] = (text, prefix + " ?[2J " + ending)

        listing = cli(root, env, "goals", "list").stdout.decode().splitlines()
        summaries = [f"{key}  queued  {prefix[:69]}…" for key in objectives]
        assert sorted(listing) == sorted(summaries)
        with terminal(BIN, root, env, cols=130) as t:
            t.send("/goals list\r")
            t.expect_all(*summaries)
            for goal_id, (raw, safe) in objectives.items():
                expected = f"{goal_id}  queued  {safe}"
                shown = cli(root, env, "goals", "show", goal_id)
                assert shown.stdout.decode() == expected + "\n"
                t.send(f"/goals show {goal_id}\r")
                t.expect(expected)
                assert goals(root, env, "show", goal_id)["text"] == raw
    print("ok  only goal details show the full sanitized objective in CLI and TUI")


def test_queued_intervals():
    text = "Report failed imports"
    for seconds in (None, 3600, 61, 60, 31536000):
        add = ("every", str(seconds), text) if seconds else ("add", text)
        with service(None) as (root, env):
            queued = cli(root, env, "goals", *add)
            assert b"tny goals serve" in queued.stderr
            listing = goals(root, env, "list")
            goal_id = listing["goals"][0]["id"]
            detail = goals(root, env, "show", goal_id)
            assert detail["every"] == seconds and detail["text"] == text
            outputs = [queued.stdout.decode()]
            for args in [("list",), ("show", goal_id)]:
                outputs.append(cli(root, env, "goals", *args).stdout.decode())
                with terminal(BIN, root, env) as t:
                    t.send("/goals " + " ".join(args) + "\r")
                    outputs.append(t.expect_all(goal_id, "queued", text))
            assert goals(root, env, "list") == listing
            assert goals(root, env, "show", goal_id) == detail
            with terminal(BIN, root, env) as t:
                t.send("/goals " + " ".join(add) + "\r")
                outputs.append(t.expect_all("queued", text, "/goals start"))
            saved = goals(root, env, "list")["goals"]
            assert [goal["every"] for goal in saved] == [seconds, seconds]
            for output in outputs:
                assert "queued" in output and "  due  " not in output
                if seconds:
                    interval = f"repeat  {seconds} seconds after each pass"
                    assert output.count(interval) == 1
                else:
                    assert "repeat" not in output
    print("ok  CLI and TUI confirm stored intervals before supervision")


def test_routine_due():
    with service(None) as (root, env):
        routine = goals(root, env, "every", "28800", "review releases")
        goal_id = routine["id"]
        listing = goals(root, env, "list")
        detail = goals(root, env, "show", goal_id)
        path = next(root.glob(".tny/workspaces/*/goals-v1/ledger.json"))
        board = json.loads(path.read_text())
        for goal in (board["goals"][0], listing["goals"][0], detail):
            goal.update(phase="sleeping", due=946746600)
        path.write_text(json.dumps(board))
        # Suppress the proactive notice so only the requested view can match.
        (path.parents[1] / "goal-notices.json").write_text(json.dumps({goal_id: 0}))
        expected = "2000-01-01 17:10:00 UTC (overdue)"
        interval = "28800 seconds after each pass"
        for args, raw in [(("list",), listing), (("show", goal_id), detail)]:
            assert goals(root, env, *args) == raw
            output = cli(root, env, "goals", *args).stdout.decode()
            assert output.count(expected) == output.count(interval) == 1
            with terminal(BIN, root, env) as t:
                t.send("/goals " + " ".join(args) + "\r")
                screen = t.expect_all("sleeping", expected, interval)
                assert screen.count(expected) == screen.count(interval) == 1
    print("ok  sleeping routine due in CLI and TUI, raw timestamps in JSON")


def test_previous_cycle(acknowledged=False):
    replies = iter(
        [
            '{"steps":[{"task":"report"}]}',
            '{"status":"complete","report":"ready"}',
            '{"verdict":"pass","evidence":"release checked","idea":"tag release"}',
            "invalid plan",
        ]
    )

    def fixture(h):
        h.body()
        answer(h, next(replies))

    with service(fixture) as (root, env):
        goal_id = goals(root, env, "every", "3600", "review releases")["id"]
        cli(root, env, "goals", "run")
        passed = goals(root, env, "show", goal_id)
        assert passed["phase"] == "sleeping" and passed["idea"] == "tag release"
        assert passed["due"] == passed["runs"][-1]["finished"] + 3600
        if acknowledged:
            with terminal(BIN, root, env, cols=110) as t:
                t.expect_all("sleeping", "release checked", "tag release")

        # Advance the schedule without waiting for the next hour.
        path = next(root.glob(".tny/workspaces/*/goals-v1/ledger.json"))
        board = json.loads(path.read_text())
        board["goals"][0]["due"] = 0
        path.write_text(json.dumps(board))
        cli(root, env, "goals", "run")
        blocked = goals(root, env, "show", goal_id)
        assert blocked["runs"][:-1] == passed["runs"]
        for goal in (blocked, goals(root, env, "list")["goals"][0]):
            assert goal["phase"] == "blocked" and goal["cycle"] == 2
            assert goal["every"] == 3600 and "invalid plan" in goal["update"]
            assert goal["idea"] is None
            assert goal["last_pass"] == {
                "cycle": 1,
                "update": "release checked",
                "idea": "tag release",
            }
        previous = ("Previous cycle 1", "release checked", "tag release")
        for args in [("list",), ("show", goal_id)]:
            output = cli(root, env, "goals", *args).stdout.decode()
            assert "blocked" in output and "invalid plan" in output
            assert all(text not in output for text in previous)

        if not acknowledged:
            with terminal(BIN, root, env, cols=110) as t:
                screen = t.expect_all("invalid plan", *previous)
                assert all(screen.count(text) == 1 for text in previous)
                assert screen.index("Previous cycle 1") < screen.index("tag release")
        with terminal(BIN, root, env, cols=110) as t:
            t.expect_all("blocked", "invalid plan")
            t.send("/goals list\r")
            screen = t.expect("3600 seconds after each pass")
            assert all(text not in screen for text in previous)
    print(f"ok  previous suggestion stays with its cycle (acknowledged={acknowledged})")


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


def test_tui_reopen():
    def fixture(h):
        h.body()
        answer(h, "invalid plan")

    with service(fixture) as (root, env):
        goal = goals(root, env, "add", "check outstanding question")
        cli(root, env, "goals", "run")
        lock = next(root.glob(".tny/workspaces/*/goals-v1/edit.lock"))
        with terminal(BIN, root, env, cols=110) as t:
            t.expect_all("blocked", "invalid plan")
            t.send(f"/goals cancel \x1b[200~{goal['id']}\x1b[201~\r")
            t.expect("Press Enter again")
            with lock.open() as file:
                fcntl.flock(file, fcntl.LOCK_EX)
                t.send("\rstill typing")
                t.expect("still typing")
            t.expect_all("cancelled", "still typing")
        assert goals(root, env, "show", goal["id"])["phase"] == "cancelled"
    print(
        "ok  offline question, pasted goal ID and responsive edits during lock contention"
    )


if __name__ == "__main__":
    if "--ssh" in sys.argv:
        test_unknown_remote()
        sys.exit(0)
    test_invalid_intervals()
    test_goal_objectives()
    test_queued_intervals()
    test_foreground_goals()
    test_goal_steps()
    test_delegation()
    test_interrupted_worker()
    test_interrupted_worker(cancel=True)
    test_effort()
    test_service()
    test_cancel_running_turn()
    test_cancel_warning()
    test_routine_due()
    test_previous_cycle()
    test_previous_cycle(acknowledged=True)
    test_tui()
    test_tui_reopen()
