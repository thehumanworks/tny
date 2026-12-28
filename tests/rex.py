"""Exercise the extension inside the released Rex server on a private socket."""

import json
import os
import re
import subprocess
import time

from programmable import BIN, answer, call, cli, service
from streaming import Stream
from terminal import tap

form = Stream()


def fixture(h):
    request = h.body()
    assert h.path == "/v1/responses"
    if any(item.get("content") == "Phone card" for item in request["input"]):
        answer(
            h,
            '~~~tny-ui\n{"id":"help","choices":[["Explore","Explore"],'
            '["Review","Review"]]}\n~~~\n',
        )
    elif any(item.get("content") == "Show controls" for item in request["input"]):
        # The first controls must work over Rex before the record closes.
        form.data.put(
            '~~~tny-ui\n{"id":"settings","title":"Settings",'
            '"slider":{"name":"Jobs","min":1,"max":10,"value":2},'
            '"checks":[{"id":"lint","label":"Lint","checked":false}'
        )
        form.respond(h)
    elif any(item.get("type") == "function_call_output" for item in request["input"]):
        answer(h, "Task finished")
    else:
        call(h, "printf 'verified'")


def wait_for(get, predicate):
    deadline = time.monotonic() + 6
    while time.monotonic() < deadline:
        value = get()
        if predicate(value):
            return value
        time.sleep(0.03)
    raise AssertionError(value)


def phone(rex, env):
    """Start fullscreen with the iPhone keyboard already open, then toggle it."""
    created = json.loads(rex("new", "phone", "--shell=none", "--json", "--", "/bin/sh"))
    session = created["session_id"]
    block = created["initial_windows"][0]["block_ids"][0]

    def term(name, payload=None):
        args = ["-s", session, "do", "-b", block, "com.superlogical.terminal." + name]
        if payload is not None:
            args += ["--args", json.dumps(payload)]
        return json.loads(rex(*args, "--json"))

    def state():
        rows = term("size")["rows"]
        # Escape-sequence capture keeps trailing blank rows. Text capture does not.
        vt = term("format", {"format": "vt"})["content"]
        everything = re.sub(r"\x1b\[[0-9;:?]*[A-Za-z]", "", vt).split("\r\n")
        shown = 25 in {m["number"] for m in term("modes")["modes"] if m["set"]}
        return everything, everything[len(everything) - rows :], shown

    def settled(columns, rows):
        term("resize", {"columns": columns, "rows": rows})
        last = [None]

        def ready(value):
            # Accept only a quiet frame. A stale frame can match before the redraw.
            previous, last[0] = last[0], value
            _, screen, shown = value
            return value == previous and len(screen) == rows and shown

        everything, screen, _ = wait_for(state, ready)
        rule = next(i for i, row in enumerate(screen) if row.startswith(" ╭─"))
        top = next(i for i, row in enumerate(screen) if "▞▚" in row)
        # The input box sits below the intro, which ends with one blank row.
        # Blank rows only follow the input box. tmux checks the cursor row.
        assert screen[rule + 1].startswith(" > "), screen
        assert screen[rule + 2].startswith(" @ files"), screen
        assert (
            screen[rule - 2].strip() == "local" and "test  ·  default" in screen[rule]
        ), screen
        assert not screen[rule - 1].strip(), screen
        assert top < rule and sum("▞▚" in row for row in everything) == 1, everything
        assert all(not row.strip() for row in screen[rule + 3 :]), screen

    term("resize", {"columns": 46, "rows": 22})
    term("write", {"data": "echo shell line\r"})
    term(
        "write",
        {
            "data": f"exec {BIN} --fullscreen --provider local --wire-api responses"
            f" --base-url {env['OPENAI_BASE_URL']} --model test\r"
        },
    )
    # Keyboard open at launch, closed, open again, then another client takes over.
    for columns, rows in [(46, 22), (46, 43), (46, 22), (46, 43), (80, 24), (46, 43)]:
        settled(columns, rows)

    # An open card used to hide the real cursor above the choices. Rex can
    # report its exact position, including when the keyboard overlays the pane.
    term("write", {"data": "Phone card\r"})

    def check_card(rows, draft=""):
        term("resize", {"columns": 46, "rows": rows})

        def in_draft(value):
            _, screen, shown = value
            return (
                shown
                and len(screen) == rows
                and "○ Explore" in "\n".join(screen)
                and screen[-2].rstrip() == (" > " + draft).rstrip()
                and "tap to draft" in screen[-1]
            )

        _, view, _ = wait_for(state, in_draft)
        wait_for(
            lambda: term("format", {"format": "vt", "extra_cursor": True})["content"],
            lambda vt: vt.endswith(f"\x1b[{rows - 1};{4 + len(draft)}H"),
        )
        return "\n".join(view)

    check_card(37)
    view = check_card(19)
    term("write", {"data": tap(view, "○ Review", 4)})
    for rows in (19, 37, 19):
        check_card(rows, "Review")
    rex("kill", session)
    print("ok  Rex phone keyboard keeps the header and input box visible in fullscreen")


with service(fixture) as (root, env):
    env.update(SHELL="/bin/sh", PATH=str(BIN.parent) + os.pathsep + env["PATH"])
    path = root / ".config/rex/init.lua"
    path.parent.mkdir(parents=True)
    path.write_text("this is not lua\n")
    cli(root, env, "rex", "install", status=1)
    assert path.read_text() == "this is not lua\n"
    path.write_text("-- before\n")
    cli(root, env, "rex", "install")
    installed = path.read_text()
    assert installed.startswith("-- before\n")
    assert cli(root, env, "rex").stdout.decode() in installed
    cli(root, env, "rex", "install")
    assert path.read_text() == installed

    previous = (
        installed.replace('tiny("f", "Fullscreen", "f")\n', "").replace(
            '{ ["--fullscreen"] = "keep" }', "{}"
        )
        + "-- after\n"
    )
    customized = previous.replace('"Next agent"', '"My next agent"')
    path.write_text(customized)
    cli(root, env, "rex", "install", status=1)
    assert path.read_text() == customized
    path.write_text(previous)
    cli(root, env, "rex", "install")
    assert path.read_text() == installed + "-- after\n"

    def rex(*args):
        return subprocess.check_output(
            ["rex", *args], env=env, cwd=root, text=True, timeout=10
        )

    report = json.loads(rex("config", "check", "--json"))
    assert report["bindings"] == 9 and len(report["actions"]) == 9
    assert not report.get("warnings") and not report.get("errors")
    rex("server", "start", "--restore=true")
    try:
        rex(
            "new",
            "tiny",
            "--shell=none",
            "--",
            str(BIN),
            "--fullscreen",
            "--provider",
            "local",
            "--wire-api",
            "responses",
            "--base-url",
            env["OPENAI_BASE_URL"],
            "--model",
            "test",
            "--permission-mode",
            "ask",
        )
        block = json.loads(rex("block", "list", "--json"))["blocks"][0]["block_id"]

        def do(action, *args):
            return rex("do", "-b", block, action, *args, "--json")

        def records(name):
            return json.loads(do("com.superlogical.terminal." + name))["records"]

        def screen(text):
            return wait_for(
                lambda: rex("capture", "-b", block, "--trim"),
                lambda value: text in value,
            )

        def send(*keys):
            rex("send-key", "-b", block, *keys)

        def status(state):
            return wait_for(
                lambda: records("program_status"),
                lambda r: (
                    len(r) == 2
                    and all(a["app"] == "tny" and a["state"] == state for a in r)
                ),
            )

        status("idle")
        screen("ctrl-f inline")
        do("com.superlogical.terminal.write", "data=keep this draft")
        screen("> keep this draft")
        do("tny_f")
        wait_for(
            lambda: screen("> keep this draft"),
            lambda view: "ctrl-f inline" not in view,
        )
        do("tny_f")
        assert "> keep this draft" in screen("ctrl-f inline")
        do("tny_a")
        screen("/agents")
        send("escape")
        screen("> keep this draft")
        do("tny_e")
        screen("/effort")
        send("down", "enter")
        assert "effort none" in screen("> keep this draft")
        send("enter")
        pending = status("blocked")
        assert all(r.get("kind") == "permission" for r in pending)
        assert "printf" in screen("Allow?")
        send("y")
        screen("Task finished")
        status("done")
        record = wait_for(lambda: records("program_resume_records"), bool)[0]
        assert record["chosen"] and record["trusted"] and record["rule"] == "tny"
        command = record["command"]
        assert command[:2] == ["tny", "--resume"] and "--permission-mode" in command
        assert command[command.index("--permission-mode") + 1] == "ask"
        assert (
            "--fullscreen" in command and "--fullscreen" in record["reported_command"]
        )
        assert (root / ".tny/runs" / command[2] / "events.jsonl").is_file()
        assert "keep this draft" not in str(record)

        do("com.superlogical.terminal.write", "data=/spawn Second review\r")
        wait_for(
            lambda: records("program_status"),
            lambda r: any(a.get("id") == "job2" and a["state"] == "blocked" for a in r),
        )
        do("com.superlogical.terminal.write", "data=/close\r")
        screen("Allow?")
        assert {a.get("id") or "" for a in status("blocked")} == {"", "job2"}
        send("y")
        status("done")
        resumed = wait_for(
            lambda: records("program_resume_records"),
            lambda r: r and r[0]["command"][2] != command[2],
        )[0]
        assert resumed["trusted"] and "Second review" not in str(resumed)

        do("com.superlogical.terminal.write", "data=/help\r/help\r")
        screen("pgup/pgdn scroll")
        do("com.superlogical.terminal.write", "data=preserve this draft")
        screen("> preserve this draft")
        do("com.superlogical.terminal.write", "data=\x1b[5~")
        screen("scrollback")
        do("com.superlogical.terminal.write", "data=\x1b[F")
        screen("> preserve this draft")
        print(
            "ok  Rex extension, scope, draft restoration, permission, activity and trusted resume"
        )

        # Rex capture trims blank lines. Keep them when calculating touch coordinates.
        def term(name, *args):
            return json.loads(do("com.superlogical.terminal." + name, *args))

        def frame():
            vt = term("format", "format=vt")["content"]
            return "\n".join(re.sub(r"\x1b\[[0-9;:]*m", "", vt).split("\r\n")[-height:])

        def visible(text):
            return wait_for(frame, lambda view: text in view)

        def tap_label(label, col=3):
            term("write", "data=" + tap(visible(label), label, col))

        def modes():
            return {m["number"] for m in term("modes")["modes"] if m["set"]}

        height = 38
        term("resize", "columns=48", f"rows={height}")
        term("write", "data=\x15Show controls\r")
        visible("ctrl-g card")
        assert {1002, 1006} <= modes()
        tap_label("☐ Lint")
        visible("☑ Lint")
        tap_label("‹ 2 ›", 45)
        visible("> Jobs = 10 · Lint")
        form.data.put('],"choices":[["Inspect","/inspect"]]}\n~~~\nSettings ready\n')
        view = visible("Settings ready")
        assert "> Jobs = 10 · Lint" in view and "○ Inspect" in view
        form.data.put(None)
        status("done")
        do("tny_f")
        height = 20
        term("resize", "columns=35", f"rows={height}")
        visible("tap · ctrl-g card")
        tap_label("○ Inspect", 12)
        visible("> /inspect (Jobs = 10 · Lint)")
        do("tny_g")
        visible("↑↓ choose")
        send("up", "up", "left", "enter")
        visible("‹ 9 ›")
        term("write", "data=\x15/new\r")
        view = visible("New conversation")
        # Archived frames still need clicks until their Copy buttons scroll
        # out of view. Drag reporting belongs only to the live controls.
        assert 1002 not in modes()
        assert "[Copy]" in view
        assert {1000, 1006} <= modes()
        term("write", "data=/help\r/help\r")
        wait_for(frame, lambda view: "pgup/pgdn" in view and "[Copy]" not in view)
        assert not modes().intersection({1000, 1002, 1006})
        print(
            "ok  Rex button events, phone resize, live controls, keyboard and pointer release"
        )
        phone(rex, env)
    finally:
        rex("server", "stop")
