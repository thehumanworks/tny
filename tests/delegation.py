"""Exercise terminal delegation and detached workers with no external service."""

import hashlib
import itertools
import json
import shutil
import subprocess
import threading
import time

from programmable import BIN, answer, ask, call, cli, service


def wait(project, env, job_id):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        info = json.loads(cli(project, env, "jobs", "show", job_id).stdout)
        if info["state"] not in ("queued", "running"):
            return info
        time.sleep(0.02)
    raise AssertionError(info)


def test_delegation():
    started = threading.Event()
    release = threading.Event()

    def fixture(h):
        req = h.body()
        guide = req["instructions"]
        outputs = [
            item["output"]
            for item in req["input"]
            if item.get("type") == "function_call_output"
        ]
        if "Analyze graphs" in guide:
            assert "Check cycles" in guide
            assert "tny delegate NAME" not in guide
            if "slow task" in str(req["input"]):
                started.set()
                assert release.wait(10)
                answer(h, "background result")
            elif not outputs:
                call(h, "tny delegate analyst recursive")
            else:
                assert "workers cannot delegate" in outputs[-1]
                answer(h, "sync result")
        elif not outputs:
            assert "Do simple tasks directly" in guide
            assert "tny agent define" in guide and "tny delegate NAME" in guide
            call(h, "tny delegate analyst 'look for cycles'")
        elif len(outputs) == 1:
            assert "sync result" in outputs[0]
            call(h, "tny delegate analyst --background 'slow task'", "second")
        else:
            answer(h, "parent finished")

    with service(fixture) as (root, env):
        cli(root, env, "agent", "define", "analyst", "Analyze graphs")
        cli(root, env, "agent", "sync", "analyst")
        cli(root, env, "agent", "extend", "analyst", "Check cycles")
        try:
            report = ask(root, env, "review")
            assert report["output"] == "parent finished"
            status = json.loads(report["tool_calls"][1]["output"].split("\n", 1)[1])
            job = status["id"]
            assert started.wait(5)
            assert (
                json.loads(cli(root, env, "jobs", "list").stdout)[0]["state"]
                == "running"
            )
            cli(root, env, "jobs", "retry", job, status=1)
        finally:
            release.set()
        done = wait(root, env, job)
        assert done["state"] == "done" and not done["changes"], done
        assert done["result"] == "background result"
        assert json.loads(cli(root, env, "sessions", "--json").stdout) == [
            report["session_id"]
        ]
        for options in [["--ephemeral"], ["--permission-mode", "ask"]]:
            cli(
                root,
                env,
                *options,
                "delegate",
                "analyst",
                "--background",
                "slow task",
                status=1,
            )
    print(
        "ok  synchronous and detached specialist calls, caller exit, recursion and permission guards"
    )


def test_launch_failure():
    requests = []

    def fixture(h):
        requests.append(h.body())
        answer(h, "recovered")

    with service(fixture) as (root, env):
        cli(root, env, "agent", "define", "worker", "Review")
        # JSON accepts NUL, but the worker's --model argument cannot contain it.
        settings = root / ".tny/settings.json"
        settings.write_text(json.dumps({"openai": {"model": "bad\0model"}}))

        def failed_launch(attempt, *args):
            status = json.loads(cli(root, env, *args, status=1).stdout)
            assert status["state"] == "failed" and status["attempt"] == attempt
            assert status["result"].startswith("worker launch failed:")
            shown = json.loads(cli(root, env, "jobs", "show", status["id"]).stdout)
            assert shown == {**status, "task": "review"}
            assert json.loads(cli(root, env, "jobs", "list").stdout) == [status]
            return status["id"]

        job = failed_launch(1, "delegate", "worker", "--background", "review")
        assert failed_launch(2, "jobs", "retry", job) == job
        assert not requests
        settings.unlink()
        queued = json.loads(cli(root, env, "jobs", "retry", job).stdout)
        assert queued["id"] == job and queued["state"] == "queued"
        done = wait(root, env, job)
        assert done["state"] == "done" and done["attempt"] == 3, done
        assert done["result"] == "recovered" and len(requests) == 1
    print("ok  launch failures report saved status and retry once")


def test_recovery():
    with service(None) as (root, env):
        # Selecting a subdirectory must not cause Git to silently skip paths.
        subprocess.run(["git", "init", "-q", root], env=env, check=True)
        project = root / "project"
        project.mkdir()
        target = project / "file"
        target.write_text("uncommitted work\n")
        target.chmod(0o600)
        new = project / "added"
        source = project / "test.lua"
        source.write_text("""return function(e)
  if #e.commands > 0 then return {run=e.commands} end
  if e.kind == "start" then
    return {run={"echo changed > file && echo new > added && test -e ready"}}
  end
  return {answer=e.outputs[1] or "ok"}
end""")
        cli(project, env, "agent", "save", "worker", "--agent", source, "--project")
        result = cli(project, env, "delegate", "worker", "--background", "change files")
        job = json.loads(result.stdout)["id"]
        failed = wait(project, env, job)
        assert failed["state"] == "failed" and not failed["changes"], failed
        assert target.read_text() == "uncommitted work\n" and not new.exists()
        cli(project, env, "jobs", "apply", job, status=1)
        cli(root, env, "jobs", "show", job, status=1)
        # A retry pins the submitted agent and starts with a fresh workspace.
        cli(project, env, "agent", "define", "worker", "replacement", "--project")
        (project / "ready").touch()
        # Probe the actual Git read, without racing a fast git add. Concurrent
        # snapshots can enter, but a patch writer must see the workspace busy.
        git = root / "git"
        git.write_text("""#!/usr/bin/env python3
import fcntl, os, pathlib, sys
if "--work-tree" in sys.argv:
    jobs = next(pathlib.Path.home().glob(".tny/workspaces/*/jobs"))
    with (jobs / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
        fcntl.flock(lock, fcntl.LOCK_UN)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            (jobs / "snapshot-locked").touch()
os.execv(os.environ["REAL_GIT"], sys.argv)
""")
        git.chmod(0o700)
        probe = dict(env, REAL_GIT=shutil.which("git"), PATH=f"{root}:{env['PATH']}")
        cli(project, probe, "jobs", "retry", job)
        done = wait(project, env, job)
        assert list((root / ".tny").glob("workspaces/*/jobs/snapshot-locked"))
        assert done["state"] == "done" and done["attempt"] == 2, done
        assert b"+changed" in cli(project, env, "jobs", "diff", job).stdout
        assert target.read_text() == "uncommitted work\n" and not new.exists()
        cli(project, env, "jobs", "retry", job, status=1)
        target.write_text("concurrent change\n")
        cli(project, env, "jobs", "apply", job, status=1)
        assert target.read_text() == "concurrent change\n" and not new.exists()
        target.write_text("uncommitted work\n")
        # Matching the target by chance is a conflict without durable intent.
        new.write_text("new\n")
        new.chmod(0o600)
        cli(project, env, "jobs", "apply", job, status=1)
        assert target.read_text() == "uncommitted work\n" and new.exists()
        new.unlink()
        cli(project, env, "jobs", "apply", job)
        assert target.read_text() == "changed\n" and new.read_text() == "new\n"
        new.unlink()
        cli(project, env, "jobs", "revert", job, status=1)
        assert target.read_text() == "changed\n" and not new.exists()
        new.write_text("new\n")
        new.chmod(0o600)
        assert target.stat().st_mode & 0o777 == 0o600
        cli(project, env, "jobs", "revert", job)
        assert target.read_text() == "uncommitted work\n" and not new.exists()

        # Replay both intents with every combination of completed writes,
        # including a crash after the last rename but before the final save.
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        data = json.loads(record.read_text())
        for phase, action, created, changed in itertools.product(
            ("applying", "reverting"), ("apply", "revert"), (False, True), (False, True)
        ):
            data["state"] = phase
            record.write_text(json.dumps(data))
            if created:
                new.write_text("new\n")
                new.chmod(0o600)
            else:
                new.unlink(missing_ok=True)
            target.write_text("changed\n" if changed else "uncommitted work\n")
            cli(project, env, "jobs", action, job)
            saved = json.loads(record.read_text())
            if action == "apply":
                assert saved["state"] == "applied"
                assert target.read_text() == "changed\n" and new.read_text() == "new\n"
            else:
                assert saved["state"] == "done"
                assert target.read_text() == "uncommitted work\n" and not new.exists()
            assert target.stat().st_mode & 0o777 == 0o600

        new.unlink(missing_ok=True)
        for phase in ("applying", "reverting"):
            data["state"] = phase
            record.write_text(json.dumps(data))
            target.write_text("outside edit\n")
            for action in ("apply", "revert", "retry"):
                cli(project, env, "jobs", action, job, status=1)
                assert json.loads(record.read_text()) == data
                assert target.read_text() == "outside edit\n" and not new.exists()
    print("ok  failed attempt isolation, retry, conflicts and interrupted apply/revert")


def test_interrupted_worker():
    started = threading.Event()
    release = threading.Event()

    def fixture(h):
        h.body()
        if not release.is_set():
            started.set()
            release.wait(15)
            h.close_connection = True
        else:
            answer(h, "recovered")

    with service(fixture) as (root, env):
        cli(root, env, "agent", "define", "worker", "Review")
        # A queue record can outlive both the submitting process and the worker.
        home = root / ".tny"
        source = cli(root, env, "agent", "show", "worker").stdout.decode()
        workspace = json.dumps([str(root.resolve()), None, None], separators=(",", ":"))
        key = hashlib.sha256(workspace.encode()).hexdigest()[:24]
        job = "deadbeef"
        directory = home / "workspaces" / key / "jobs" / job
        directory.mkdir(parents=True)
        (directory / "job.json").write_text(
            json.dumps(
                {
                    "id": job,
                    "agent": "worker",
                    "source": source,
                    "task": "check",
                    "attempt": 2,
                    "state": "queued",
                    "result": "",
                    "changes": False,
                }
            )
        )
        record = directory / "job.json"
        queued = record.read_bytes()
        cli(root, env, "__worker", job, "1", status=1)
        assert record.read_bytes() == queued
        # Never wrap a ticket or remove the old workspace on exhaustion.
        exhausted = dict(json.loads(queued), attempt=2**32 - 1)
        work = directory / f"work-{exhausted['attempt']}"
        work.mkdir()
        record.write_text(json.dumps(exhausted))
        error = cli(root, env, "jobs", "retry", job, status=1)
        assert b"attempts exhausted" in error.stderr
        assert work.is_dir() and json.loads(record.read_text()) == exhausted
        record.write_bytes(queued)
        with subprocess.Popen(
            [BIN, "__worker", job, "2"], cwd=root, env=env
        ) as process:
            try:
                assert started.wait(8)
                cli(root, env, "jobs", "retry", job, status=1)
            finally:
                process.kill()
                process.wait()
                release.set()
        failed = wait(root, env, job)
        assert failed["state"] == "failed" and "interrupted" in failed["result"]
        cli(root, env, "jobs", "retry", job)
        done = wait(root, env, job)
        assert done["attempt"] == 3 and done["result"] == "recovered", done
    print("ok  stale attempt rejected and killed worker retryable after restart")


if __name__ == "__main__":
    test_delegation()
    test_launch_failure()
    test_recovery()
    test_interrupted_worker()
