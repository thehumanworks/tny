"""Exercise terminal delegation and detached workers with no external service."""

import hashlib
import json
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
        cli(project, env, "jobs", "retry", job)
        done = wait(project, env, job)
        assert done["state"] == "done" and done["attempt"] == 2, done
        assert b"+changed" in cli(project, env, "jobs", "diff", job).stdout
        assert target.read_text() == "uncommitted work\n" and not new.exists()
        cli(project, env, "jobs", "retry", job, status=1)
        target.write_text("concurrent change\n")
        cli(project, env, "jobs", "apply", job, status=1)
        assert target.read_text() == "concurrent change\n" and not new.exists()
        target.write_text("uncommitted work\n")
        cli(project, env, "jobs", "apply", job)
        assert target.read_text() == "changed\n" and new.read_text() == "new\n"
        assert target.stat().st_mode & 0o777 == 0o600
        cli(project, env, "jobs", "revert", job)
        assert target.read_text() == "uncommitted work\n" and not new.exists()

        # Replay the durable state left by an interruption after one rename.
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        data = json.loads(record.read_text())
        data["state"] = "applying"
        record.write_text(json.dumps(data))
        new.write_text("new\n")
        new.chmod(0o600)
        cli(project, env, "jobs", "revert", job)
        assert target.read_text() == "uncommitted work\n" and not new.exists()
        record.write_text(json.dumps(data))
        new.write_text("new\n")
        new.chmod(0o600)
        cli(project, env, "jobs", "apply", job)
        assert target.read_text() == "changed\n"
        cli(project, env, "jobs", "revert", job)
        assert target.read_text() == "uncommitted work\n" and not new.exists()
    print(
        "ok  failed attempt isolation, retry, conflicting edits, atomic apply and revert"
    )


def test_overlapping_jobs():
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        target = project / "file"
        target.write_text("original\n")
        new = project / "added"

        def edit(name, script):
            source = root / f"{name}.lua"
            source.write_text(f"""return function(e)
  if #e.commands > 0 then return {{run=e.commands}} end
  if e.kind == "start" then return {{run={{"{script}"}}}} end
  return {{answer="ok"}}
end""")
            cli(project, env, "agent", "save", name, "--agent", source, "--project")
            result = cli(project, env, "delegate", name, "--background", "edit")
            job = json.loads(result.stdout)["id"]
            assert wait(project, env, job)["changes"]
            record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
            return job, record

        def interrupt(record):
            data = json.loads(record.read_text())
            data["state"] = "applying"
            record.write_text(json.dumps(data))

        first, record = edit("first", "echo 1 > file && echo 1 > added")
        second, _ = edit("second", "echo 2 > file")
        changes = json.loads((record.parent / "files.json").read_text())
        mode = next(c["after"]["mode"] for c in changes if c["path"] == "added")

        def stop_partway():
            interrupt(record)
            new.write_text("1\n")
            new.chmod(mode)

        # The first job stopped after one of its two files.
        stop_partway()
        refused = cli(project, env, "jobs", "apply", second, status=1)
        assert f"tny jobs revert {first}".encode() in refused.stderr, refused.stderr
        assert target.read_text() == "original\n"
        cli(project, env, "jobs", "revert", first)
        assert not new.exists()
        cli(project, env, "jobs", "apply", second)
        assert target.read_text() == "2\n"

        # Earlier versions could apply the second job at that point. Neither
        # command works on the first until the second is reverted.
        stop_partway()
        for command in ["apply", "revert"]:
            cli(project, env, "jobs", command, first, status=1)
        cli(project, env, "jobs", "revert", second)
        cli(project, env, "jobs", "apply", first)
        assert target.read_text() == new.read_text() == "1\n"
    print("ok  a job stopped partway stays recoverable when another edits its files")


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
        cli(root, env, "__worker", job, "1", status=1)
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
    test_recovery()
    test_overlapping_jobs()
    test_interrupted_worker()
