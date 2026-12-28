"""Exercise terminal delegation and detached workers with no external service."""

import fcntl
import hashlib
import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from programmable import (
    BIN,
    answer,
    ask,
    call,
    cli,
    fail_deletion,
    plain_user,
    service,
)
from terminal import terminal


def wait(project, env, job_id):
    deadline = time.monotonic() + 120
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
            busy = cli(root, env, "jobs", "retry", job, status=1)
            assert b"job busy" in busy.stderr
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
        refused = cli(project, env, "jobs", "retry", job, status=1)
        assert b"job already succeeded" in refused.stderr
        target.write_text("concurrent change\n")
        cli(project, env, "jobs", "apply", job, status=1)
        assert target.read_text() == "concurrent change\n" and not new.exists()
        target.write_text("uncommitted work\n")
        cli(project, env, "jobs", "apply", job)
        assert target.read_text() == "changed\n" and new.read_text() == "new\n"
        assert target.stat().st_mode & 0o777 == 0o600
        refused = cli(project, env, "jobs", "retry", job, status=1)
        assert b"job already succeeded" in refused.stderr
        cli(project, env, "jobs", "revert", job)
        assert target.read_text() == "uncommitted work\n" and not new.exists()

        # Replay the durable state left by an interruption after one rename.
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        data = json.loads(record.read_text())
        new.write_text("new\n")
        new.chmod(0o600)

        def refused_retry(state):
            saved = json.dumps({**data, "state": state})
            record.write_text(saved)
            refused = cli(project, env, "jobs", "retry", job, status=1)
            message = refused.stderr.decode()
            assert not refused.stdout and "already succeeded" not in message
            assert f"job {job} stopped while {state}" in message
            assert f"tny jobs show {job}" in message
            assert f"tny jobs diff {job}" in message
            assert f"tny jobs apply {job} to finish applying" in message
            assert f"tny jobs revert {job} to restore" in message
            assert record.read_text() == saved
            assert target.read_text() == "uncommitted work\n"
            assert new.read_text() == "new\n"

        refused_retry("reverting")
        refused_retry("applying")
        cli(project, env, "jobs", "revert", job)
        assert target.read_text() == "uncommitted work\n" and not new.exists()
        record.write_text(json.dumps({**data, "state": "applying"}))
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

        def interrupt(record, state="applying"):
            data = json.loads(record.read_text())
            data["state"] = state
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
        separate, _ = edit("separate", "echo 3 > separate")
        cli(project, env, "jobs", "apply", separate)
        stop_partway()
        for command in ["apply", "revert"]:
            cli(project, env, "jobs", command, first, status=1)
        # Only the originals of the second job can release the first, and a job
        # applied on top of that one can hold it back. So keep them all.
        for applied in [second, separate, first]:
            refused = cli(project, env, "jobs", "remove", applied, status=1)
            message = refused.stderr.decode()
            assert f"job {first} stopped partway in {project.resolve()}" in message
            assert f"conflicting changes in {target.resolve()}" in message
            assert "Then run this command again" in message
        # Restoring the file is the other way out.
        target.write_text("original\n")
        refused = cli(project, env, "jobs", "remove", separate, status=1)
        assert f"job {first} stopped partway".encode() in refused.stderr
        assert b"Apply or revert it first" in refused.stderr
        target.write_text("2\n")
        cli(project, env, "jobs", "revert", second)
        cli(project, env, "jobs", "apply", first)
        assert target.read_text() == new.read_text() == "1\n"
        cli(project, env, "jobs", "remove", second)
        cli(project, env, "jobs", "remove", separate)

        # A job that can still be finished or undone comes first.
        third, record = edit("third", "echo 3 > file")
        spare, _ = edit("spare", "echo 4 > spare")
        for state in ["applying", "reverting"]:
            interrupt(record, state)
            refused = cli(project, env, "jobs", "remove", first, status=1)
            assert f"job {third} stopped partway".encode() in refused.stderr
            assert b"Apply or revert it first" in refused.stderr
        # A job that was never applied holds nothing that another one needs.
        cli(project, env, "jobs", "remove", spare)
        cli(project, env, "jobs", "revert", third)
        cli(project, env, "jobs", "remove", first)
        assert target.read_text() == new.read_text() == "1\n"
    print("ok  a job stopped partway stays recoverable when another edits its files")


def edit(project, env, script):
    """Run a background job that edits its copy with a shell script."""
    source = project.parent / "edit.lua"
    source.write_text(f"""return function(e)
  if #e.commands > 0 then return {{run=e.commands}} end
  if e.kind == "start" then return {{run={{"{script}"}}}} end
  return {{answer="ok"}}
end""")
    cli(project, env, "agent", "save", "editor", "--agent", source, "--global")
    result = cli(project, env, "delegate", "editor", "--background", "edit")
    job = json.loads(result.stdout)["id"]
    done = wait(project, env, job)
    assert done["state"] == "done" and done["changes"], done
    return job


def test_executable_bits():
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        target = project / "run.sh"
        target.write_text("exit\n")
        # Everyone who may read the file may run it. The rest of the mode stays.
        cases = [("-x", 0o750, 0o640), ("+x", 0o640, 0o750), ("+x", 0o654, 0o755)]
        for change, before, after in cases:
            target.chmod(before)
            job = edit(project, env, f"chmod {change} run.sh")
            for action, mode in [("apply", after), ("revert", before)]:
                cli(project, env, "jobs", action, job)
                assert target.stat().st_mode & 0o777 == mode, (change, action)
    print("ok  a job can add and remove the executable bit")


def test_refused_edits():
    with service(None) as (root, env):
        project = root / "project"
        (project / "sub").mkdir(parents=True)
        (project / "sub/file").write_text("original\n")
        # A copy of the workspace must not reach files outside it.
        (project / "out").symlink_to(root)
        cli(project, env, "agent", "define", "worker", "Review", "--global")
        result = cli(project, env, "delegate", "worker", "--background", "review")
        failed = wait(project, env, json.loads(result.stdout)["id"])
        assert "link outside job workspace: out" in failed["result"], failed
        (project / "out").unlink()

        job = edit(project, env, "rm sub/file")
        if command := plain_user():
            (project / "sub").chmod(0o555)
            run = subprocess.run(
                [*command, "jobs", "apply", job],
                cwd=project,
                env=env,
                capture_output=True,
                timeout=15,
                check=False,
            )
            (project / "sub").chmod(0o755)
            assert run.returncode == 1 and b"Permission denied" in run.stderr
            assert b"conflicting" not in run.stderr
        assert (project / "sub/file").exists()
    print("ok  links out of the workspace and refused edits are reported")


def test_delegate_asks():
    def fixture(h):
        items = h.body()["input"]
        done = any(item.get("type") == "function_call_output" for item in items)
        child = "child task" in str([i for i in items if i.get("role") == "user"])
        if done:
            answer(h, "child done" if child else "parent done")
        else:
            call(h, "touch made" if child else "tny delegate worker 'child task'")

    with service(fixture) as (root, env):
        cli(root, env, "agent", "define", "worker", "Work")
        with terminal(BIN, root, env, "--permission-mode", "ask") as t:
            t.send("go\r")
            for command in ["tny delegate worker", "touch made"]:
                t.expect(f"Allow?  {command}", 20)
                t.send("y")
            t.expect("parent done", 20)
        assert (root / "made").exists()
    print("ok  a delegate asks the user before it runs a command")


def test_two_partway_jobs():
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        paths = [project / "one", project / "two"]
        for path in paths:
            path.write_text("original\n")
        jobs = [edit(project, env, f"echo job > {path.name}") for path in paths]
        third = edit(project, env, "echo job > third")
        for job in jobs:
            record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
            data = json.loads(record.read_text())
            record.write_text(json.dumps({**data, "state": "applying"}))
        # Either job can come first in their folder, so each conflicts once. The
        # other one can still be finished and must hold the third back.
        for path, other in zip(paths, reversed(jobs), strict=True):
            path.write_text("mine\n")
            refused = cli(project, env, "jobs", "apply", third, status=1).stderr
            assert f"job {other} stopped partway".encode() in refused, refused
            assert not (project / "third").exists()
            path.write_text("original\n")
        # If both conflict, neither holds anything back.
        for path in paths:
            path.write_text("mine\n")
        cli(project, env, "jobs", "apply", third)
    print("ok  every job that stopped partway is checked, not only the first")


def test_renamed_partway_job():
    """A partway job holds back the others whatever its folder is called."""
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        target = project / "file"
        target.write_text("original\n")
        first = edit(project, env, "echo first > file")
        cli(project, env, "jobs", "apply", first)
        second = edit(project, env, "echo second > file")
        third = edit(project, env, "echo third > other")
        folder = next((root / ".tny").glob(f"workspaces/*/jobs/{second}"))
        record = folder / "job.json"
        data = {**json.loads(record.read_text()), "state": "applying"}
        whole = json.dumps(data)

        def refused(action, job, expected):
            error = cli(project, env, "jobs", action, job, status=1).stderr
            assert expected in error, error

        for name in ("renamed", f"{second}.bak", f"{second} (copy)"):
            moved = folder.with_name(name)
            for text, expected in ((whole, b"stopped partway"), (whole[:20], b"")):
                record.write_text(text)
                folder.rename(moved)
                refused("remove", first, expected)
                refused("apply", third, expected)
                moved.rename(folder)
        # A copy of the bare record leads to the job it came from.
        record.write_text(json.dumps({**data, "state": "done"}))
        copy = folder.with_name("record")
        copy.mkdir()
        (copy / "job.json").write_text(whole)
        refused("apply", third, f"job {second} stopped partway".encode())
        shutil.rmtree(copy)
        # The originals that the first job needs are still there.
        cli(project, env, "jobs", "revert", first)
        assert target.read_text() == "original\n"
    print("ok  a partway job in a renamed or copied folder holds back the others")


def test_partway_conflict():
    with service(None) as (root, env):
        project = root.resolve() / "project"
        (project / "folder").mkdir(parents=True)
        paths = [project / name for name in ["edited", "gone", "folder/file"]]
        edited, gone, nested = paths
        folder, added = nested.parent, project / "added"

        def reset():
            shutil.rmtree(project)
            folder.mkdir(parents=True)
            for path in paths:
                path.write_text("original\n")
            nested.chmod(0o640)

        def replace_with_link():
            folder.rename(root / "elsewhere")
            folder.symlink_to(root / "elsewhere")

        reset()
        job = edit(
            project,
            env,
            "echo job > edited; rm gone; echo job > added; echo job > folder/file",
        )
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        data = json.loads(record.read_text())
        record.write_text(json.dumps({**data, "state": "applying"}))

        def refusal():
            return cli(project, env, "jobs", "remove", job, status=1).stderr.decode()

        # Following the message works for whatever is in the way.
        for path, blocker, breaks in [
            (edited, edited, [lambda: edited.write_text("mine\n")]),
            (edited, edited, [lambda: edited.chmod(0o600)]),
            (edited, edited, [edited.unlink, edited.mkdir]),
            (edited, None, [edited.unlink]),
            (gone, gone, [lambda: gone.write_text("mine\n")]),
            (added, added, [lambda: added.write_text("mine\n")]),
            (nested, None, [lambda: shutil.rmtree(folder)]),
            (nested, folder, [lambda: shutil.rmtree(folder), folder.touch]),
            (nested, folder, [replace_with_link]),
        ]:
            for version in [0, 1]:
                reset()
                for step in breaks:
                    step()
                text = refusal()
                problem, _, advice = text.partition(". ")
                assert f"job {job} stopped partway" in problem
                assert str(path) in problem or path == nested and str(folder) in problem
                assert advice.endswith("Then run this command again.\n"), text
                away = re.search(r"Move (\S+) away\.", advice)
                assert (away and away[1]) == (blocker and str(blocker)), text
                if away:
                    blocker.rename(root / "away")
                copies = re.search(
                    r"Copy (\S+) \(original, mode (\d+)\) or (\S+) "
                    r"\(job's version, mode (\d+)\) to (\S+)\.",
                    advice,
                )
                assert bool(copies) == (path not in [gone, added]), text
                if copies:
                    assert copies[5] == str(path)
                    path.parent.mkdir(exist_ok=True)
                    shutil.copyfile(copies[1 + 2 * version], path)
                    path.chmod(int(copies[2 + 2 * version], 8))
                    assert path.read_text() == ["original\n", "job\n"][version]
                assert "Apply or revert it first" in refusal()
                for left in [root / "away", root / "elsewhere"]:
                    if left.is_dir() and not left.is_symlink():
                        shutil.rmtree(left)
                    else:
                        left.unlink(missing_ok=True)

        # Running it again names the next file, until none is in the way.
        reset()
        for path in [edited, nested]:
            path.write_text("mine\n")
        for path in [edited, nested]:
            text = refusal()
            assert f"conflicting changes in {path}" in text, text
            assert text.endswith("Then run this command again.\n"), text
            path.write_text("original\n")
        assert "Apply or revert it first" in refusal()
        cli(project, env, "jobs", "revert", job)
        assert all(path.read_text() == "original\n" for path in paths)
        assert not added.exists()
    print("ok  a file that blocks a partway job can be replaced as the message says")


def test_agent_removal():
    """An agent can follow a refusal however it reached the job's workspace."""
    commands = []

    def fixture(h):
        h.body()
        if commands:
            call(h, commands.pop())
        else:
            answer(h, "ok")

    with service(fixture) as (root, env):
        env["PATH"] = f"{BIN.parent}:{env['PATH']}"
        project, other = root / "its project", root / "other"
        project.mkdir()
        other.mkdir()
        job = edit(project, env, "echo job > added")
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        data = json.loads(record.read_text())
        for cwd, options, command in [
            (project, [], "tny jobs"),
            (root, ["--cwd", project], "tny jobs"),
            (other, [], f"tny --cwd '{project}' jobs"),
            (other, [], f"cd '{project}' && tny jobs"),
            (project, [], f"cd '{other}' && tny --cwd '{project}' jobs"),
        ]:

            def run(action, cwd=cwd, options=options, command=command):
                commands.append(f"{command} {action} {job}")
                (reply,) = ask(cwd, env, *options, "go")["tool_calls"]
                return reply["output"]

            for state, expected in [
                ("queued", "retry it in auto permission mode"),
                ("applying", "Apply or revert it first"),
            ]:
                record.write_text(json.dumps({**data, "state": state}))
                refused = run("remove")
                assert expected in refused, refused
                # A command would need the workspace, in a form for this caller.
                assert "tny jobs" not in refused, refused
            assert '"state":"done"' in run("revert")

        # Only auto permission mode can retry, as the refusal says.
        record.write_text(json.dumps({**data, "state": "queued"}))
        retry = ["jobs", "retry", job]
        cli(project, env, "--permission-mode", "ask", *retry, status=1)
        cli(project, env, *retry)
        wait(project, env, job)
        cli(project, env, "jobs", "remove", job)
    print("ok  an agent can follow the advice of a refused job removal")


def pause(project, env, job, action, ready, early, prepare=lambda: None):
    """Start a job action and stop its process once ready() and still early().

    Every try starts from the same files and folders and calls prepare() first.
    """
    folders = {path for path in project.rglob("*") if path.is_dir()}
    while True:
        prepare()
        process = subprocess.Popen(
            [BIN, "jobs", action, job],
            cwd=project,
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        while process.poll() is None and not ready():
            pass
        if process.poll() is None:
            process.send_signal(signal.SIGSTOP)
            _, status = os.waitpid(process.pid, os.WUNTRACED)
            if os.WIFSTOPPED(status):
                if early():
                    return process
                process.send_signal(signal.SIGCONT)
        # A busy machine let it run on. Undo that and try again.
        with process:
            assert process.wait(30) == 0, process.stderr.read()
        cli(project, env, "jobs", "revert" if action == "apply" else "apply", job)
        # Undoing an apply leaves the folders it made.
        made = {path for path in project.rglob("*") if path.is_dir()} - folders
        for path in sorted(made, reverse=True):
            path.rmdir()


def test_busy():
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        target = project / "file"
        target.write_text("original\n")
        job = edit(project, env, "echo changed > file")
        path = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/lock"))
        with path.open("a") as lock:
            # Another reader, then a worker that has just reported its result.
            for mode in (fcntl.LOCK_SH, fcntl.LOCK_EX):
                fcntl.flock(lock, mode)
                assert b"+changed" in cli(project, env, "jobs", "diff", job).stdout
            with subprocess.Popen(
                [BIN, "jobs", "apply", job],
                cwd=project,
                env=env,
                stdout=subprocess.DEVNULL,
            ) as process:
                time.sleep(0.3)
                assert process.poll() is None and target.read_text() == "original\n"
                fcntl.flock(lock, fcntl.LOCK_UN)
                assert process.wait(10) == 0
            assert target.read_text() == "changed\n"
            # A suspended process can hold the lock for ever.
            fcntl.flock(lock, fcntl.LOCK_EX)
            for action in ["apply", "revert", "remove"]:
                start = time.monotonic()
                busy = cli(project, env, "jobs", action, job, status=1)
                assert 1 < time.monotonic() - start < 10
                assert b"job busy" in busy.stderr and b"try again" in busy.stderr
            assert target.read_text() == "changed\n"
    print(
        "ok  diff needs no lock and other actions wait briefly for a worker to finish"
    )


def test_apply_after_wait():
    """An apply that waited for another one must see the state that it left."""
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        target = project / "file"
        target.write_text("original\n")
        job = edit(project, env, "echo changed > file")
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        cli(project, env, "jobs", "apply", job)
        applied = record.read_bytes()
        cli(project, env, "jobs", "revert", job)
        done = record.read_bytes()
        fresh = record.with_name("fresh")
        command = [BIN, "jobs", "apply", job]
        options = {"cwd": project, "env": env, "capture_output": True, "timeout": 30}
        # A slow machine can use up the two seconds that an apply waits.
        for _ in range(20):
            target.write_text("original\n")
            os.mkfifo(fresh)
            fresh.rename(record)
            with (
                ThreadPoolExecutor(1) as pool,
                (record.parent / "lock").open("a") as lock,
            ):
                fcntl.flock(lock, fcntl.LOCK_EX)
                apply = pool.submit(subprocess.run, command, check=False, **options)
                # Every read before the lock is free gets the old state.
                limit = None
                while limit is None or time.monotonic() < limit:
                    assert limit or not apply.done(), apply.result()
                    time.sleep(0.01)
                    try:
                        # This fails unless the apply has the pipe open.
                        pipe = os.open(record, os.O_WRONLY | os.O_NONBLOCK)
                    except OSError:
                        continue
                    # The next read gets a pipe of its own, so none sees two records.
                    os.mkfifo(fresh)
                    fresh.rename(record)
                    os.write(pipe, done)
                    os.close(pipe)
                    limit = limit or time.monotonic() + 0.5
                # The other apply finishes and lets go of the job.
                target.write_text("changed\n")
                fresh.write_bytes(applied)
                fresh.rename(record)
                fcntl.flock(lock, fcntl.LOCK_UN)
                error = apply.result().stderr
            if b"job busy" not in error:
                break
        assert b"job already in requested state" in error, error
        assert target.read_text() == "changed\n"
    print("ok  an apply that waited for another one reads the job again")


def test_edits_while_applying():
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        before = {
            "a": b"a\n",
            # Copying and comparing this takes long enough to stop in between.
            "big": b"x\n" * 20_000_000,
            "c": b"c\n",
        }
        for name, data in before.items():
            (project / name).write_bytes(data)
        job = edit(
            project,
            env,
            "for f in a big c; do echo job >> $f; done; "
            "mkdir -p new/deep; echo job > added; echo job > new/deep/file",
        )
        after = {name: data + b"job\n" for name, data in before.items()}
        after.update({"added": b"job\n", "new/deep/file": b"job\n"})

        def files():
            found = (p for p in project.rglob("*") if p.is_file())
            return {str(p.relative_to(project)): p.read_bytes() for p in found}

        def state():
            return json.loads(cli(project, env, "jobs", "show", job).stdout)["state"]

        def same(found, expected):
            # Keep the large file out of a failure message.
            wrong = [n for n in {*found, *expected} if found.get(n) != expected.get(n)]
            assert not wrong, wrong

        def staged():
            return list(project.glob(".stage-*"))

        for action, old, new, saved in [
            ("apply", before, after, "done"),
            ("revert", after, before, "applied"),
        ]:

            def replaced(new=new):
                return (project / "a").read_bytes() == new["a"]

            for ready, victims in [
                (staged, ["c"]),
                (staged, ["big"]),
                (replaced, ["big"]),
                (replaced, ["c"]),
                # The edit to a comes after its replacement, so it stays too.
                (replaced, ["a", "big"]),
            ]:

                def early(old=old, name=victims[-1]):
                    return (project / name).read_bytes() == old[name]

                process = pause(project, env, job, action, ready, early)
                for name in victims:
                    (root / "mine").write_bytes(b"mine\n")
                    (root / "mine").rename(project / name)
                process.send_signal(signal.SIGCONT)
                _, error = process.communicate(timeout=30)
                assert process.returncode == 1, (action, victims)
                same(files(), {**old, **dict.fromkeys(victims, b"mine\n")})
                assert state() == saved
                assert b"conflicting changes in" in error, error
                stays = f"You changed {project / 'a'} after it was replaced".encode()
                assert (stays in error) == ("a" in victims), error
                if action == "apply":
                    assert not (project / "new").exists()
                for name in victims:
                    (project / name).write_bytes(old[name])
            # An editor that had the file open writes to the one swapped out.
            (project / "a").write_bytes(old["a"])
            opened = []

            def prepare(opened=opened):
                opened.append(os.open(project / "a", os.O_WRONLY | os.O_APPEND))

            process = pause(project, env, job, action, replaced, early, prepare)
            os.write(opened[-1], b"mine\n")
            for late in opened:
                os.close(late)
            process.send_signal(signal.SIGCONT)
            _, error = process.communicate(timeout=30)
            same(files(), {**old, "a": old["a"] + b"mine\n"})
            assert process.returncode == 1 and state() == saved, error
            assert b"conflicting changes in" in error, error
            # The same again, but the file is also saved by its name.
            (project / "a").write_bytes(old["a"])
            process = pause(project, env, job, action, replaced, early)
            with (project / f".stage-{job}-0").open("ab") as late:
                late.write(b"mine\n")
            (project / "a").write_bytes(b"newest\n")
            process.send_signal(signal.SIGCONT)
            _, error = process.communicate(timeout=30)
            (other,) = project.glob("a.saved-*")
            assert str(other).encode() in error, error
            same(files(), {**old, "a": b"newest\n", other.name: old["a"] + b"mine\n"})
            assert process.returncode == 1 and state() == saved, error
            other.unlink()
            (project / "a").write_bytes(old["a"])
            # The refusals above leave nothing to repair.
            cli(project, env, "jobs", action, job)
            same(files(), new)
    print("ok  an edit saved during apply or revert survives and nothing else changes")


def test_changes_around_apply():
    with service(None) as (root, env):
        project = root / "project"
        (project / "kept").mkdir(parents=True)
        (project / "kept/file").write_text("a\n")
        big = project / "z"
        original = b"x\n" * 20_000_000
        big.write_bytes(original)
        job = edit(
            project,
            env,
            "echo job >> kept/file; mkdir made; echo job > made/file; echo job >> z",
        )
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        made = project / "made"
        # Without permission to list a directory, it cannot be synced.
        (project / "kept").chmod(0o311)

        jobs = record.parents[1]

        def during(change):
            process = pause(
                project,
                env,
                job,
                "apply",
                (made / "file").exists,
                lambda: big.read_bytes() == original,
            )
            # A new job copies the workspace under this lock, so that it never
            # sees half of an edit.
            with (jobs / "lock").open("a") as lock:
                try:
                    fcntl.flock(lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
                except BlockingIOError:
                    pass
                else:
                    raise AssertionError("a job can start during an apply")
            change()
            process.send_signal(signal.SIGCONT)
            _, error = process.communicate(timeout=30)
            return process.returncode, error.decode()

        def state():
            return json.loads(cli(project, env, "jobs", "show", job).stdout)["state"]

        def conflict():
            shutil.rmtree(made)
            (root / "mine").write_text("mine\n")
            (root / "mine").rename(big)

        code, error = during(conflict)
        assert code == 1 and "conflicting changes" in error and state() == "done", error
        assert big.read_text() == "mine\n" and not made.exists()
        assert (project / "kept/file").read_text() == "a\n"
        big.write_bytes(original)

        code, error = during(lambda: made.rename(root / "made"))
        assert code == 0 and state() == "applied" and not made.exists(), error
        (root / "made").rename(made)
        cli(project, env, "jobs", "revert", job)
        made.rmdir()

        # An edit is in a folder that cannot be read for a while. The link to
        # itself stops every user, unlike permissions.
        kept = project / "kept"
        copy = kept / f".stage-{job}-0"

        def hide():
            with copy.open("ab") as late:
                late.write(b"mine\n")
            kept.rename(root / "kept")
            kept.symlink_to(kept)

        code, error = during(hide)
        kept.unlink()
        (root / "kept").rename(kept)
        assert code == 1 and "stopped partway" in error and state() == "applying", error
        assert copy.read_text() == "a\nmine\n"
        refused = cli(project, env, "jobs", "revert", job, status=1).stderr
        assert f"{copy} is not Tiny's copy".encode() in refused, refused
        copy.rename(root / "edit")
        cli(project, env, "jobs", "revert", job)
        assert (kept / "file").read_text() == "a\n" and state() == "done"

        # A link could lead the job to files outside the workspace.
        kept.rename(root / "kept")
        kept.symlink_to(root / "kept")
        refused = cli(project, env, "jobs", "apply", job, status=1).stderr
        assert b"symlink in job path" in refused, refused
        assert (root / "kept/file").read_text() == "a\n" and state() == "done"
        kept.unlink()
        (root / "kept").rename(kept)

        # The files are in place, but their record cannot be replaced.
        saved = root / "saved.json"

        def block():
            record.rename(saved)
            record.mkdir()

        code, error = during(block)
        record.rmdir()
        saved.rename(record)
        assert code == 1 and big.read_bytes() != original
        assert f"Run tny jobs apply {job} again to finish" in error, error
        cli(project, env, "jobs", "apply", job)
        assert state() == "applied"
        cli(project, env, "jobs", "revert", job)
        assert big.read_bytes() == original
        (project / "kept").chmod(0o755)
    print("ok  deleted folders and a failed record leave a job that can go on")


def test_killed_apply():
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        target = project / "big"
        original = b"x\n" * 20_000_000
        target.write_bytes(original)
        job = edit(project, env, "echo job >> big")
        mine = {project / name for name in [".stage-1-0", f".stage-{job}-x"]}
        for path in mine:
            path.write_text("mine\n")

        def staged():
            return set(project.glob(".stage-*")) - mine

        def early():
            return target.read_bytes() == original

        for action, data in [("apply", original + b"job\n"), ("revert", original)]:
            with pause(project, env, job, "apply", staged, early) as process:
                process.kill()
            (left,) = staged()
            assert target.read_bytes() == original
            # A file Tiny did not write stays, even under that name.
            copy = left.read_bytes()
            left.write_text("mine\n")
            refused = cli(project, env, "jobs", action, job, status=1)
            assert left.name.encode() in refused.stderr, refused.stderr
            assert left.read_text() == "mine\n" and target.read_bytes() == original
            left.write_bytes(copy)
            cli(project, env, "jobs", action, job)
            assert target.read_bytes() == data and not staged()
            if action == "apply":
                cli(project, env, "jobs", "revert", job)
        assert all(path.read_text() == "mine\n" for path in mine)

        # Killed just after it swapped out an edit, before it could look at it.
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        data = json.loads(record.read_text())
        copy = project / f".stage-{job}-0"
        for content, mode in [(b"", 0o644), (original[:-2], 0o644), (original, 0o755)]:
            cli(project, env, "jobs", "apply", job)
            record.write_text(json.dumps({**data, "state": "applying"}))
            copy.write_bytes(content)
            copy.chmod(mode)
            for action in ["apply", "revert"]:
                refused = cli(project, env, "jobs", action, job, status=1)
                assert copy.name.encode() in refused.stderr, refused.stderr
                assert copy.read_bytes() == content
                assert copy.stat().st_mode & 0o777 == mode
            copy.unlink()
            cli(project, env, "jobs", "revert", job)
    print("ok  the next apply or revert removes what a killed one left")


def test_remove():
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        source = root / "edit.lua"
        source.write_text("""return function(e)
  if #e.commands > 0 then return {run=e.commands} end
  if e.kind == "start" then return {run={"echo new > added"}} end
  return {answer="ok"}
end""")
        cli(project, env, "agent", "save", "worker", "--agent", source, "--project")
        result = cli(project, env, "delegate", "worker", "--background", "edit")
        job = json.loads(result.stdout)["id"]
        assert wait(project, env, job)["changes"]
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        directory, data = record.parent, json.loads(record.read_text())

        def refused(expected, target=job, cwd=project):
            run = cli(cwd, env, "jobs", "remove", target, status=1)
            assert expected.encode() in run.stderr, run.stderr
            assert not run.stdout and record.exists()

        for name in ["missing", job[:6], "all", "last", "*", f"../jobs/{job}"]:
            refused("", name)
        refused("unknown job", cwd=root)
        for state, expected in [
            ("queued", "If it stays queued, retry it"),
            ("applying", "Apply or revert it first"),
            ("reverting", "Apply or revert it first"),
        ]:
            record.write_text(json.dumps({**data, "state": state}))
            refused(expected)
        record.write_text(json.dumps({**data, "state": "running"}))
        with (directory / "lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            refused("is running")
        record.write_text(json.dumps(data))
        for path, mode, expected in [
            (directory / "lock", fcntl.LOCK_EX, "job busy"),
            (directory.parent / "lock", fcntl.LOCK_SH, "starting, changing or being"),
        ]:
            with path.open("a") as lock:
                fcntl.flock(lock, mode)
                refused(expected)

        cli(project, env, "jobs", "apply", job)
        run = cli(project, env, "jobs", "remove", job)
        assert run.stdout == f"removed job {job}\n".encode()
        assert not directory.exists() and (project / "added").read_text() == "new\n"
        assert json.loads(cli(project, env, "jobs", "list").stdout) == []
        for command in ["remove", "show", "revert"]:
            cli(project, env, "jobs", command, job, status=1)

        # A deletion that stopped after the record leaves nothing to list, and
        # running it again finishes it. A failed job and one whose worker died
        # are both removable.
        directory.mkdir()
        (directory / "lock").touch()
        (directory.parent / ".DS_Store").touch()
        assert json.loads(cli(project, env, "jobs", "list").stdout) == []
        cli(project, env, "jobs", "show", job, status=1)
        cli(project, env, "jobs", "remove", job)
        assert not directory.exists()

        # A listing that comes before the record skips the job, also when the
        # record appears a moment later. The pipe holds one that reads too early.
        directory.mkdir()
        os.mkfifo(record)
        with subprocess.Popen(
            [BIN, "jobs", "list"], cwd=project, env=env, stdout=subprocess.PIPE
        ) as process:
            while process.poll() is None:
                try:
                    pipe = os.open(record, os.O_WRONLY | os.O_NONBLOCK)
                except OSError:
                    time.sleep(0.01)
                    continue
                (root / "record").write_text(json.dumps(data))
                (root / "record").rename(record)
                os.close(pipe)
                break
            assert json.load(process.stdout) == []
        assert process.returncode == 0
        record.unlink()

        for state in ["failed", "running", "done"]:
            directory.mkdir(exist_ok=True)
            record.write_text(json.dumps({**data, "state": state}))
            cli(project, env, "jobs", "remove", job)
            assert not directory.exists()
    print("ok  job removal refuses live and partial work and keeps applied changes")


def test_remove_waits():
    with service(None) as (root, env):
        project = root / "project"
        project.mkdir()
        job = edit(project, env, "echo new > added")
        record = next((root / ".tny").glob(f"workspaces/*/jobs/{job}/job.json"))
        directory, data = record.parent, record.read_text()

        def save(text):
            (root / "record").write_text(text)
            (root / "record").rename(record)

        def state(name):
            save(json.dumps({**json.loads(data), "state": name}))

        # Deleting a link would leave the data that it leads to.
        directory.rename(root / "moved")
        directory.symlink_to(root / "moved")
        refused = cli(project, env, "jobs", "remove", job, status=1)
        assert b"is a link" in refused.stderr and record.read_text() == data
        assert b"with its folder, then" in refused.stderr
        directory.unlink()
        (root / "moved").rename(directory)

        # A worker holds the lock for a moment after it reported its result. In
        # that time the job can also start a new run or stop partway.
        for change, held, expected in [
            ("running", True, "is running"),
            ("applying", False, "stopped partway"),
            # Another process can be in the middle of applying it.
            ("applying", True, "job busy"),
            (None, False, ""),
        ]:
            save(data)
            with (directory / "lock").open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                process = subprocess.Popen(
                    [BIN, "jobs", "remove", job],
                    cwd=project,
                    env=env,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.PIPE,
                )
                time.sleep(0.5)
                assert process.poll() is None, process.stderr.read()
                if change:
                    state(change)
                if not held:
                    fcntl.flock(lock, fcntl.LOCK_UN)
                _, error = process.communicate(timeout=3)
                assert process.returncode == bool(change), error
                assert expected.encode() in error, error
                assert record.exists() == bool(change)
        assert not directory.exists()

        # A deletion that fails is reported, and running it again finishes it.
        # That holds for a full limit as for a command that still writes there.
        directory.mkdir()
        save(data)
        stuck = directory / "work-1"
        error = fail_deletion(project, env, stuck, "jobs", "remove", job)
        assert "Wait for it or fix the cause, then run this command again" in error
        assert json.loads(cli(project, env, "jobs", "list").stdout) == []
        cli(project, env, "jobs", "remove", job)
        assert not directory.exists()

        # Two removals that meet both succeed. Only Linux can show that both wait.
        if sys.platform == "linux":
            directory.mkdir()
            save(data)
            path = directory / "lock"
            with path.open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                command = [BIN, "jobs", "remove", job]
                quiet = {"cwd": project, "env": env, "stdout": subprocess.DEVNULL}
                both = [subprocess.Popen(command, **quiet) for _ in "12"]
                for process in both:
                    fds = pathlib.Path(f"/proc/{process.pid}/fd")
                    while not any(fd.resolve() == path for fd in fds.iterdir()):
                        assert process.poll() is None
                        time.sleep(0.01)
                fcntl.flock(lock, fcntl.LOCK_UN)
                assert [process.wait(10) for process in both] == [0, 0]
    print("ok  job removal waits for a finishing worker but not for a new run")


def test_remove_read_only():
    command = plain_user()
    if not command:
        return

    def fixture(h):
        h.body()
        answer(h, "ok")

    with service(fixture) as (root, env):
        cli(root, env, "agent", "define", "worker", "Review")
        result = cli(root, env, "delegate", "worker", "--background", "review")
        job = json.loads(result.stdout)["id"]
        wait(root, env, job)
        directory = next((root / ".tny").glob(f"workspaces/*/jobs/{job}"))
        outside = root / "outside"
        cache = directory / "work-1/cache"
        sealed = cache / "sealed"
        for path in [outside, sealed]:
            path.mkdir(parents=True)
            (path / "file").write_text("kept")
        for path in [directory / "work-1/link", cache / "link"]:
            path.symlink_to(outside)
        sealed.chmod(0)
        other = directory.parent / "other"
        other.mkdir()
        for path in [cache, outside, other]:
            path.chmod(0o555)
        run = subprocess.run(
            [*command, "jobs", "remove", job],
            cwd=root,
            env=env,
            capture_output=True,
            timeout=15,
            check=False,
        )
        assert run.returncode == 0, run.stderr
        assert not directory.exists()
        for path in [outside, other]:
            assert path.stat().st_mode & 0o777 == 0o555
        assert (outside / "file").read_text() == "kept"
    print("ok  job removal opens read-only directories and leaves linked ones alone")


def test_interrupted_worker(witnessed=False):
    started = threading.Event()
    release = threading.Event()

    def fixture(h):
        request = h.body()
        if not release.is_set():
            started.set()
            release.wait(15)
            h.close_connection = True
        elif witnessed and not any(
            i.get("type") == "function_call_output" for i in request["input"]
        ):
            call(h, "touch recovered")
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
                    **({"witnesses": ["test -e recovered"]} if witnessed else {}),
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
        if witnessed:
            assert [r["verdict"] for r in failed["evidence"]] == ["baseline"]
            assert done["previous_attempt"]["evidence"] == failed["evidence"]
            assert [r["verdict"] for r in done["evidence"]] == ["baseline", "accept"]
            assert not (directory / "work-2").exists()
    print("ok  stale attempt rejected and killed worker retryable after restart")


if __name__ == "__main__":
    test_delegation()
    test_launch_failure()
    test_recovery()
    test_overlapping_jobs()
    test_executable_bits()
    test_refused_edits()
    test_delegate_asks()
    test_two_partway_jobs()
    test_renamed_partway_job()
    test_partway_conflict()
    test_agent_removal()
    test_busy()
    test_apply_after_wait()
    test_edits_while_applying()
    test_changes_around_apply()
    test_killed_apply()
    test_remove()
    test_remove_waits()
    test_remove_read_only()
    test_interrupted_worker()
