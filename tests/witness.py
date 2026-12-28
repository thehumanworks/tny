"""Black-box verification of the host's decisions, including dishonest answers."""

import json
import os
import shlex
import signal
import subprocess
import time

from agent_mcp import ask as mcp_ask
from agent_mcp import connect, refused, server
from agent_mcp import job as mcp_job
from delegation import test_interrupted_worker, wait
from programmable import answer, ask, call, cli, service


def test_repairs():
    # Two fixes and a regression guard. The second proposal trades one fix
    # for another. Starting round three from that proposal would lose work.
    scripts = [
        "test ! -e residue && echo fixed > first && mkdir __pycache__ && touch __pycache__/first.pyc",
        "echo broken > first && echo fixed > second && touch rejected",
        (
            "grep -qx fixed first && grep -qx broken second && test ! -e rejected "
            "&& echo fixed > second && echo added > addition && chmod +x addition"
        ),
    ]
    proposals = []

    def fixture(h):
        request = h.body()
        items = request["input"]
        if any(i.get("type") == "function_call_output" for i in items):
            answer(h, "all checks passed")
            return
        assert "private probe text" not in str(items)
        assert "first needs repair" in str(items)
        proposals.append(items)
        call(h, scripts[len(proposals) - 1])

    with service(fixture) as (root, env):
        subprocess.run(["git", "init", "-q"], cwd=root, env=env, check=True)
        for name in ["first", "second"]:
            (root / name).write_text("broken\n")
        (root / "guard").write_text("original\n")
        subprocess.run(["git", "add", "first"], cwd=root, env=env, check=True)
        index = (root / ".git/index").read_bytes()
        checks = [
            (
                "test ! -e residue || exit 2; touch residue; "
                "grep -qx fixed first || { echo 'first needs repair'; exit 1; }"
            ),
            "grep -qx fixed second # private probe text",
            'grep -qx original guard && test ! -e __pycache__ && test ! -e rejected && test ! -e residue && test -z "$OPENAI_API_KEY"',
        ]
        args = [part for check in checks for part in ("--witness", check)]
        queued = ask(root, env, "--background", *args, "repair both")
        job = wait(root, env, queued["id"])
        assert job["state"] == "done" and job["changes"], job
        assert job["witnesses"] == checks and len(proposals) == 3
        rows = job["evidence"]
        assert [r["verdict"] for r in rows] == [
            "baseline",
            "advance",
            "reject",
            "reject",
            "accept",
        ]
        assert rows[0]["parent"] is None
        assert rows[1]["parent"] == rows[0]["tree"]
        assert rows[2]["parent"] == rows[3]["parent"] == rows[1]["tree"]
        assert rows[2]["exits"] == [[1, 1], [0, 0], [1, 1]]
        assert rows[3]["recombined_from"] == rows[2]["tree"]
        assert rows[3]["exits"] == [[0, 0], [0, 0], [1, 1]]
        assert rows[4]["parent"] == rows[1]["tree"]
        assert rows[4]["exits"] == [[0, 0]] * 3
        assert rows[4]["control"]["tree"] == rows[0]["tree"]
        assert rows[4]["control"]["exits"] == rows[0]["exits"]
        assert (root / "first").read_text() == "broken\n"
        diff = cli(root, env, "jobs", "diff", job["id"]).stdout
        assert all(
            name not in diff for name in (b"rejected", b"residue", b"__pycache__")
        )
        cli(root, env, "jobs", "apply", job["id"])
        assert (
            (root / "first").read_text() == (root / "second").read_text() == "fixed\n"
        )
        assert (root / "addition").stat().st_mode & 0o100
        assert not (root / "rejected").exists() and not (root / "residue").exists()
        cli(root, env, "jobs", "revert", job["id"])
        assert (
            (root / "first").read_text() == (root / "second").read_text() == "broken\n"
        )
        assert not (root / "addition").exists()
        assert index == (root / ".git/index").read_bytes()


def test_recombination():
    scripts = [
        "rm 'obsolete *' && chmod +x run && touch ':new'",
        "touch 'obsolete *' && chmod -x run && rm ':new' && echo fixed > second && git add -A",
    ]

    def fixture(h):
        if any(i.get("type") == "function_call_output" for i in h.body()["input"]):
            answer(h, "untrusted answer")
        else:
            call(h, scripts.pop(0))

    with service(fixture) as (root, env):
        (root / "obsolete *").write_bytes(b"\x00test")
        (root / "run").touch()
        (root / "second").write_text("broken\n")
        cli(root, env, "agent", "define", "worker", "Make repairs")
        queued = cli(
            root,
            env,
            "delegate",
            "worker",
            "--background",
            "--witness",
            "test ! -e 'obsolete *' && test -x run && test -e ':new'",
            "--witness",
            "grep -qx fixed second",
            "repair both",
        )
        job = wait(root, env, json.loads(queued.stdout)["id"])
        assert job["state"] == "done" and not scripts, job
        rows = job["evidence"]
        assert [r["verdict"] for r in rows] == [
            "baseline",
            "advance",
            "reject",
            "accept",
        ]
        assert rows[-1]["recombined_from"] == rows[2]["tree"]
        assert rows[-1]["control"]["exits"] == rows[0]["exits"]
        proof = cli(root, env, "jobs", "proof", job["id"]).stdout.decode()
        assert "✓  ×  advance" in proof and "×  ✓  reject" in proof, proof
        assert f"✓  ✓  accept + {rows[2]['tree'][:8]}" in proof
        assert f"{rows[0]['tree'][:8]}  ×  ×  reproduced" in proof
        assert rows[-1]["exits"] == [[0, 0]] * 2 and "combined patch" in job["result"]
        cli(root, env, "jobs", "apply", job["id"])
        assert not (root / "obsolete *").exists() and (root / ":new").exists()
        assert (root / "run").stat().st_mode & 0o100
        assert (root / "second").read_text() == "fixed\n"
        cli(root, env, "jobs", "revert", job["id"])
        assert (root / "obsolete *").read_bytes() == b"\x00test"
        assert (
            not (root / ":new").exists() and not (root / "run").stat().st_mode & 0o100
        )


def test_rejections():
    with service(None) as (root, env):
        for args in (
            ["--witness", "true"],
            ["--background", "--witness", "   "],
            ["--background", "--witness", "false", "--witness", "false"],
            ["--background", "--permission-mode", "ask", "--witness", "false"],
            ["--background", "--ephemeral", "--witness", "false"],
            ["--background", "--witness", "false", "--continue"],
        ):
            cli(root, env, "ask", *args, "fix", status=2 if len(args) == 2 else 1)
        marker = shlex.quote(str(root / "flip"))
        for command, expected in (
            ("true", [0, 0]),
            ("exit 127", [127, 127]),
            (f"test -f {marker} || {{ touch {marker}; exit 1; }}", [1, 0]),
        ):
            job = ask(root, env, "--background", "--witness", command, "fix")
            failed = wait(root, env, job["id"])
            assert failed["state"] == "failed" and not failed["changes"], failed
            assert failed["evidence"][0]["verdict"] == "stop"
            assert failed["evidence"][0]["exits"] == [expected]
            cli(root, env, "jobs", "apply", job["id"], status=1)


def test_same_tree_drift():
    def fixture(h):
        h.body()
        answer(h, "fixed without edits")

    with service(fixture) as (root, env):
        marker = shlex.quote(str(root / "external-count"))
        check = f"echo run >> {marker}; test $(wc -l < {marker}) -gt 2"
        job = ask(root, env, "--background", "--witness", check, "repair")
        failed = wait(root, env, job["id"])
        assert failed["state"] == "failed" and not failed["changes"]
        before, after = failed["evidence"]
        assert before["tree"] == after["tree"]
        assert before["exits"] == [[1, 1]] and after["exits"] == [[0, 0]]
        assert after["verdict"] == "stop"


def test_false_repair_from_shared_state():
    def fixture(h):
        items = h.body()["input"]
        if any(i.get("type") == "function_call_output" for i in items):
            answer(h, "fixed")
        else:
            call(h, "touch unrelated")

    with service(fixture) as (root, env):
        # A shared cache warms up after two reads, even on the broken tree.
        marker = shlex.quote(str(root / "external-count"))
        check = f"echo run >> {marker}; test $(wc -l < {marker}) -gt 2"
        job = ask(root, env, "--background", "--witness", check, "repair")
        failed = wait(root, env, job["id"])
        assert failed["state"] == "failed" and not failed["changes"], failed
        before, after = failed["evidence"]
        assert before["tree"] != after["tree"]
        assert before["exits"] == [[1, 1]] and after["exits"] == [[0, 0]]
        assert after["verdict"] == "stop"
        assert after["control"]["tree"] == before["tree"]
        assert after["control"]["exits"] == [[0, 0]]
        proof = cli(root, env, "jobs", "proof", job["id"]).stdout.decode()
        assert "✓  stop" in proof and "✓  drift" in proof, proof
        cli(root, env, "jobs", "apply", job["id"], status=1)


def test_mcp_and_retry():
    attempts = []

    def fixture(h):
        items = h.body()["input"]
        if any(i.get("type") == "function_call_output" for i in items):
            answer(h, "done")
            return
        attempts.append(items)
        if len(attempts) <= 3:
            call(h, "touch unrelated")
        else:
            call(h, "touch repaired")

    with service(fixture) as (root, env):
        check = "test -e repaired"
        with server(root, env) as process:
            client = connect(process)
            assert mcp_ask(client, prompt="repair", witnesses=[check])["isError"]
            job = mcp_ask(client, prompt="repair", background=True, witnesses=[check])[
                "structuredContent"
            ]
        failed = wait(root, env, job["id"])
        assert failed["state"] == "failed" and not failed["changes"], failed
        assert len(attempts) == 3
        assert [e["verdict"] for e in failed["evidence"]] == ["baseline"] + [
            "reject"
        ] * 3
        cli(root, env, "jobs", "diff", job["id"], status=1)
        (root / "new-base").touch()
        cli(root, env, "jobs", "retry", job["id"])
        done = wait(root, env, job["id"])
        assert done["state"] == "done" and done["attempt"] == 2, done
        assert len(done["evidence"]) == 2 and done["witnesses"] == [check]
        assert done["evidence"][-1]["control"]["tree"] == done["evidence"][0]["tree"]
        assert done["previous_attempt"]["evidence"] == failed["evidence"]
        assert done["evidence"][0]["tree"] != failed["evidence"][0]["tree"]
        with server(root, env) as process:
            client = connect(process)
            assert mcp_job(client, job["id"])["structuredContent"] == done
            patch = mcp_job(client, job["id"], action="diff")["structuredContent"]
            assert "b/repaired" in patch["patch"] and "unrelated" not in patch["patch"]
            applied = mcp_job(client, job["id"], action="apply")["structuredContent"]
            assert applied["state"] == "applied" and (root / "repaired").exists()
        # Nobody can approve a witness over MCP, so ask mode only reads.
        with server(root, env, "--permission-mode", "ask") as process:
            client = connect(process)
            status = mcp_job(client, job["id"])["structuredContent"]
            assert status == {**done, "state": "applied"}
            for action in ("apply", "revert", "retry"):
                result = mcp_job(client, job["id"], action=action)
                refused(result, f"--permission-mode ask refuses job {action}")
            result = mcp_ask(client, prompt="fix", background=True, witnesses=[check])
            refused(result, "auto permission mode")
        # Removal takes the evidence of every attempt with it.
        directory = next((root / ".tny").glob(f"workspaces/*/jobs/{job['id']}"))
        assert (directory / "attempt-1.json").exists()
        cli(root, env, "jobs", "remove", job["id"])
        assert not directory.exists() and (root / "repaired").exists()


def test_options():
    """A call's step limit covers all proposals together, on a retry too."""
    seen = []

    def fixture(h):
        request = h.body()
        seen.append(request["model"])
        answer(h, "nothing to do")

    with service(fixture) as (root, env):
        with server(root, env) as process:
            call = {"model": "gpt-5.5", "max_steps": 2, "context_window": 9000}
            check = "test -e repaired"
            client = connect(process)
            result = mcp_ask(
                client, prompt="repair", background=True, witnesses=[check], **call
            )
            job = result["structuredContent"]["id"]
            failed = wait(root, env, job)
            assert failed["result"] == "step limit reached", failed
            assert seen == ["gpt-5.5"] * 2
            mcp_job(client, job, action="retry")
            again = wait(root, env, job)
            assert again["attempt"] == 2 and again["result"] == "step limit reached"
            assert again["witnesses"] == [check] and seen == ["gpt-5.5"] * 4
        # The retry command can set another limit. The witnesses stay.
        cli(root, env, "jobs", "retry", job, "--max-steps", "0")
        last = wait(root, env, job)
        assert "in 3 proposals" in last["result"], last
        assert last["witnesses"] == [check] and seen == ["gpt-5.5"] * 7


def test_busy_while_checking():
    with service(None) as (root, env):
        started, release = root / "started", root / "release"
        # The shell's parent is the worker.
        check = (
            f"echo $PPID > {shlex.quote(str(started))}; "
            f"until test -e {shlex.quote(str(release))}; do sleep 0.05; done; exit 1"
        )
        job = ask(root, env, "--background", "--witness", check, "fix")["id"]
        try:
            deadline = time.monotonic() + 15
            while not started.exists() or not started.read_text().strip():
                assert time.monotonic() < deadline
                time.sleep(0.02)
            for action, reason in (
                ("remove", b"is running"),
                ("retry", b"job busy"),
                ("apply", b"no published changes"),
            ):
                run = cli(root, env, "jobs", action, job, status=1)
                assert reason in run.stderr, run.stderr
            os.kill(int(started.read_text()), signal.SIGKILL)
            failed = wait(root, env, job)
            assert failed["state"] == "failed" and "interrupted" in failed["result"]
        finally:
            release.touch()
        directory = next((root / ".tny").glob(f"workspaces/*/jobs/{job}"))
        assert (directory / "work-1/probe").is_dir()
        cli(root, env, "jobs", "remove", job)
        assert not directory.exists()


def test_internal_and_budget():
    def fixture(h):
        req = h.body()
        if "private worker" in req["instructions"]:
            if any(i.get("type") == "function_call_output" for i in req["input"]):
                answer(h, "done")
            else:
                call(h, "touch only-one")
        elif any(i.get("type") == "function_call_output" for i in req["input"]):
            answer(h, "queued")
        else:
            call(
                h,
                "tny delegate repair --background --witness 'test -e only-one' --witness 'test -e two' 'repair both'",
            )

    with service(fixture) as (root, env):
        cli(root, env, "agent", "define", "repair", "private worker")
        result = ask(root, env, "--max-steps", "2", "delegate")
        job = json.loads(result["tool_calls"][0]["output"].split("\n", 1)[1])
        failed = wait(root, env, job["id"])
        assert failed["state"] == "failed" and "step limit" in failed["result"], failed
        assert [e["verdict"] for e in failed["evidence"]] == ["baseline", "advance"]
        assert not failed["changes"]


if __name__ == "__main__":
    test_repairs()
    test_recombination()
    test_rejections()
    test_same_tree_drift()
    test_false_repair_from_shared_state()
    test_interrupted_worker(witnessed=True)
    test_mcp_and_retry()
    test_options()
    test_busy_while_checking()
    test_internal_and_budget()
    print(
        "ok  isolated witnesses, monotone repairs, bounded retries and exact publication"
    )
