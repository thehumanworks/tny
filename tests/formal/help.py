"""Collect CLI observations for Help.tla without loading user state."""

import json
import re
import subprocess
import sys

COMMANDS = "ask voice login logout status session models delegate __worker"
AGENTS = "list show save define sync extend"
GROUPS = {
    "mcp": "install add list remove trust untrust login logout tools call resources templates read prompts prompt",
    "agent": AGENTS,
    "harness": AGENTS,
    "goals": "add every list show cancel resume serve run api memory keep forget eval",
    "jobs": "list show retry proof diff apply revert remove",
    "sessions": "remove",
    "rex": "install",
}


def cases(paths):
    for path in paths:
        yield [*path, "--help"]
        yield ["--cwd", "jobs", *path, "-h"]
    yield ["--help", "login"]
    yield ["ask", "jobs", "show", "--help"]
    yield ["ask", "--background", "--witness", "jobs", "--witness", "false", "--help"]
    yield ["delegate", "worker", "--background", "--witness", "ask", "-h"]
    yield ["goals", "--model", "show", "every", "60", "work", "--help"]
    yield ["jobs", "--provider", "openai", "apply", "ID", "--help"]
    yield ["agent", "--project", "define", "reviewer", "--help"]
    yield ["agent", "save", "--model=show", "--help"]
    yield ["ask", "--", "--help"]
    yield ["ask", "--", "-h"]
    yield ["jobs", "list"]


def sequence(words):
    return "<<" + ", ".join(map(json.dumps, words)) + ">>"


def strings(words):
    return "{" + ", ".join(map(json.dumps, sorted(set(words)))) + "}"


def observe(argv):
    run = subprocess.run(
        [sys.argv[1], *argv],
        env={"NO_COLOR": "1"},
        stdin=subprocess.DEVNULL,
        check=False,
        capture_output=True,
        text=True,
        timeout=5,
    )
    usage = re.search(r"^Usage: tny((?: [a-z_]+)*)", run.stdout, re.MULTILINE)
    commands = run.stdout.partition("Commands:\n")[2].split("\n\n")[0]
    children = re.findall(r"^  ([a-z_]+)\s", commands, re.MULTILINE)
    flags = re.findall(r"^ *(?:-\w, +)?(--[\w-]+)", run.stdout, re.MULTILINE)
    success = run.returncode == 0 and not run.stderr and usage is not None
    startup = run.returncode == 1 and "HOME required" in run.stderr
    return (
        f"[argv |-> {sequence(argv)}, success |-> {str(success).upper()}, "
        f"startup |-> {str(startup).upper()}, "
        f"usage |-> {sequence(usage[1].split() if usage else [])}, "
        f"children |-> {strings(children)}, flags |-> {strings(flags)}]"
    )


paths = [[]] + [[name] for name in COMMANDS.split()]
for group, actions in GROUPS.items():
    paths.append([group])
    paths.extend([group, action] for action in actions.split())
print("---- MODULE RustHelp ----")
print("Paths == {" + ", ".join(map(sequence, paths)) + "}")
print("Probes == <<\n" + ",\n".join(map(observe, cases(paths))) + "\n>>")
print("====")
