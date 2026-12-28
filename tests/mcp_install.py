"""Register Tiny with stand-ins for claude, codex and pi in a disposable home.

The stand-ins behave as Claude Code 2.1.358, Codex 0.179.0 and Pi 1.11.0 do. Claude Code
refuses a name that is taken. Codex and Pi replace its entry without asking, so only Tiny
can protect it.
"""

import argparse
import ctypes
import json
import os
import random
import re
import select
import shlex
import shutil
import subprocess
import sys
import tempfile
from contextlib import contextmanager
from pathlib import Path

import tomllib
from agent_mcp import ask, connect
from programmable import BIN, answer, call, cli, service

HOSTS = ("claude", "codex", "pi")
ADD = {
    "claude": ["claude", "mcp", "add", "--scope", "user", "tiny", "--"],
    "codex": ["codex", "mcp", "add", "tiny", "--"],
    "pi": ["pi", "mcp", "add", "tiny", "--exposure", "direct", "--"],
}
REMOVE = {
    "claude": "claude mcp remove --scope user tiny",
    "codex": "codex mcp remove tiny",
    "pi": "pi mcp remove tiny",
}
FILE = {"claude": ".claude.json", "codex": ".codex/config.toml", "pi": "agent/mcp.json"}
FOLDER = {
    "claude": "CLAUDE_CONFIG_DIR",
    "codex": "CODEX_HOME",
    "pi": "PI_CODING_AGENT_DIR",
}
# The program a user could have in a folder with an awkward name.
FOLDER_NAME = """it's "my" $HOME `x` \\ 界"""

HOST = r"""
import json, os, re, sys, tomllib
from pathlib import Path

name, args, here = Path(sys.argv[0]).name, sys.argv[1:], Path(sys.argv[0]).parent
with (here / "calls").open("a") as log:
    print(json.dumps([name, *args]), file=log)
key, usual, file = {
    "claude": ("CLAUDE_CONFIG_DIR", "", ".claude.json"),
    "codex": ("CODEX_HOME", ".codex", "config.toml"),
    "pi": ("PI_CODING_AGENT_DIR", ".pi/agent", "mcp.json"),
}[name]
if name == "codex" and not os.environ.get(key, "").isprintable():
    del os.environ[key]  # Codex ignores one that is not UTF-8
path = Path(os.environ.get(key) or Path(os.environ["HOME"]) / usual) / file
if name == "claude":
    folder = Path(os.environ.get(key) or Path(os.environ["HOME"]) / ".claude")
    if (folder / ".config.json").exists():
        path = folder / ".config.json"
if name == "codex" and os.environ.get(key) and not path.parent.is_dir():
    sys.exit(f"Error: CODEX_HOME points to {str(path.parent)!r}, which does not exist")
if (here / "broken").exists():
    sys.exit("the host has a problem")
try:
    text = path.read_text() if path.exists() else ""
    config = tomllib.loads(text) if name == "codex" else json.loads(text or "{}")
except (OSError, ValueError) as error:
    sys.exit(f"cannot load {path}: {error}")
servers = config.setdefault("mcp_servers" if name == "codex" else "mcpServers", {})


def save(entry):
    path.parent.mkdir(parents=True, exist_ok=True)
    if name != "codex":
        servers.pop("tiny", None)
        if entry:
            servers["tiny"] = entry
        path.write_text(json.dumps(config, indent=2, ensure_ascii=False))
        return
    kept = re.sub(r"(?ms)^\[mcp_servers\.tiny\]\n.*?(?=^\[|\Z)", "", text)
    if entry:
        kept += "" if kept.endswith("\n") or not kept else "\n"
        kept += "[mcp_servers.tiny]\n"
        kept += "".join(
            f"{k} = {json.dumps(v, ensure_ascii=False)}\n" for k, v in entry.items()
        )
    path.write_text(kept)


if name == "codex":
    # Servers of a project count if it is trusted. A folder's own trust wins over its parents'.
    trust = config.get("projects", {})
    if args[:3] == ["mcp", "list", "--json"] and args[3:]:
        assert args[3] == "-c", args
        trust |= tomllib.loads(args[4])["projects"]
    for folder in [Path.cwd(), *Path.cwd().parents]:
        levels = [trust[str(p)] for p in [folder, *folder.parents] if str(p) in trust]
        project = folder / ".codex/config.toml"
        if project.exists() and levels and levels[0]["trust_level"] == "trusted":
            text_there = project.read_text()
            try:
                servers |= tomllib.loads(text_there)["mcp_servers"]
            except ValueError as error:
                cause = f"Caused by:\n    {project}: {error}\n{text_there}"
                sys.exit(f"Error: failed to load bootstrap configuration\n\n{cause}")

if args[:3] == ["mcp", "list", "--json"] and name == "codex":
    print("WARNING: a note that is not part of the list", file=sys.stderr)
    # Codex keeps helpers and locks in its folder.
    for folder in ("tmp", "mcp-oauth-locks"):
        (path.parent / folder).mkdir(parents=True, exist_ok=True)
        (path.parent / folder / "file").touch()
    notes = path.parent / config.get("model_instructions_file", "")
    if not notes.exists():
        sys.exit(f"Error: failed to load configuration\n\nCaused by: no {notes}")
    listed = []
    for server, entry in servers.items():
        kind = {"type": "stdio", "args": [], "env": None, "cwd": None}
        if "url" in entry:
            kind = {"type": "streamable_http"}
        enabled = entry.pop("enabled", True)
        listed.append(
            {"name": server, "enabled": enabled, "transport": {**kind, **entry}}
        )
    print(json.dumps(listed))
elif args[:2] == ["mcp", "add"] and "--" in args:
    split = args.index("--")
    command, *rest = args[split + 1 :]
    entry = {"command": command, "args": rest}
    if name == "claude":
        if "tiny" in servers:
            sys.exit("MCP server tiny already exists in user config")
        entry = {"type": "stdio", **entry, "env": {}}
    if name == "pi":
        entry["exposure"] = args[args.index("--exposure") + 1]
    save(entry)
elif args[:2] == ["mcp", "remove"] and "tiny" in args:
    if "tiny" not in servers and name != "codex":
        sys.exit("no MCP server named tiny")
    save(None)
else:
    sys.exit(f"unexpected arguments: {args}")
"""


class Setup:
    """A home, the hosts on PATH and one host whose settings a test looks at."""

    def __init__(self, root, host, custom=False):
        self.root, self.host = root, host
        self.bin = root / "bin"
        self.home = root / "home"
        self.bin.mkdir()
        self.home.mkdir(exist_ok=True)
        for name in HOSTS:
            program = self.bin / name
            program.write_text(f"#!{sys.executable}\n{HOST}")
            program.chmod(0o755)
        self.env = {
            "HOME": str(self.home),
            "PATH": str(self.bin),
            "LANG": "C.UTF-8",
        }
        base = self.home / (".pi" if host == "pi" else "")
        self.settings = base / FILE[host]
        if custom:
            folder = self.home / "custom settings"
            self.env[FOLDER[host]] = str(folder)
            self.settings = folder / Path(FILE[host]).name
            if host == "codex":
                # Codex refuses a CODEX_HOME that does not exist.
                folder.mkdir()

    def write(self, text):
        self.settings.parent.mkdir(parents=True, exist_ok=True)
        self.settings.write_text(text)

    def config(self):
        """Everything but our entry, then our entry."""
        text = self.settings.read_text() if self.settings.exists() else ""
        load = tomllib.loads if self.host == "codex" else json.loads
        config = load(text) if text else {}
        servers = config.get("mcp_servers" if self.host == "codex" else "mcpServers")
        entry = servers.pop("tiny", None) if servers else None
        return {k: v for k, v in config.items() if v != {}}, entry

    def files(self):
        """All in the home but the working files that Codex writes even to list servers."""
        folder = self.settings.parent
        own = [folder / "tmp", folder / "mcp-oauth-locks"] * (self.host == "codex")
        return {
            str(path): path.read_bytes() if path.is_file() else None
            for path in self.home.rglob("*")
            if not (own and path == folder)
            and not any(path == file or file in path.parents for file in own)
        }

    def calls(self):
        """The changes asked of a host since the last look. Codex may also list."""
        log = self.bin / "calls"
        calls = [json.loads(line) for line in log.open()] if log.exists() else []
        log.unlink(missing_ok=True)
        return [c for c in calls if c[:4] != ["codex", "mcp", "list", "--json"]]

    def tiny(self, *args, status=0, program=BIN, cwd=None, **more):
        run = subprocess.run(
            [program, *args],
            check=False,
            cwd=cwd or self.root,
            env=self.env,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=20,
            **more,
        )
        assert run.returncode == status, (args, run.returncode, run.stdout, run.stderr)
        return run

    def install(self, *options, dry=False, **more):
        words = ["mcp", "install", "--agent", self.host, *["--dry-run"] * dry]
        return self.tiny(*words, *(["--", *options] if options else []), **more)

    def shell(self, command):
        """Paste a printed command into a shell."""
        env = {**self.env, "PATH": f"{self.bin}:/usr/bin:/bin"}
        subprocess.run(
            ["/bin/sh", "-c", command], check=True, env=env, capture_output=True
        )


@contextmanager
def setup(host, **more):
    with tempfile.TemporaryDirectory(prefix="tny-install-") as folder:
        yield Setup(Path(folder).resolve(), host, **more)


def toml(value):
    if isinstance(value, dict):
        return f"{{{', '.join(f'{toml(k)} = {toml(v)}' for k, v in value.items())}}}"
    return json.dumps(value, ensure_ascii=False)


def settings(host, servers, extra=None):
    """Settings text with these servers and other values that belong to the user."""
    if host != "codex":
        config = {**(extra or {"theme": "dark", "nested": {"a": [1, None]}})}
        if servers:
            config["mcpServers"] = servers
        # An indent the hosts do not use shows any needless rewrite.
        return json.dumps(config, indent=3, ensure_ascii=False)
    lines = ["# my notes", *(f"{k} = {toml(v)}" for k, v in (extra or {}).items())]
    for name, entry in servers.items():
        lines += [f"[mcp_servers.{toml(name) if name != 'tiny' else name}]"]
        lines += [f"{k} = {toml(v)}" for k, v in entry.items()]
    return "\n".join(lines) + "\n"


OTHER = {"other": {"command": "never-run", "args": ["a b"], "enabled": False}}


def test_register(program):
    options = ["--permission-mode", "ask", "--model", 'it\'s "$HOME" `x` \\ 界']
    for host in HOSTS:
        with setup(host) as s:
            s.write(settings(host, OTHER))
            original, before = s.config()[0], s.files()
            dry = s.install(*options, dry=True, program=program)
            plan = dry.stdout.splitlines()
            assert len(plan) == 1, plan
            head, _, command = plan[0].partition(": ")
            assert head == "Would register MCP server", plan
            assert s.files() == before and s.calls() == []

            run = s.install(*options, program=program)
            # The host may print lines of its own first.
            assert run.stdout.splitlines()[-3:] == [
                f"MCP server tiny configured for {host}",
                f"Restart {host} to load the changes.",
                f"To remove it, run: {REMOVE[host]}",
            ]
            added = [[*ADD[host], str(program), "mcp", *options]]
            assert s.calls() == added
            others, entry = s.config()
            assert others == original
            assert entry["command"] == str(program)
            assert entry["args"] == ["mcp", *options]

            before = s.files()
            for dry in (False, True):
                run = s.install(*options, dry=dry, program=program)
                assert run.stdout.splitlines() == [
                    f"MCP server tiny is already configured for {host}",
                    f"To remove it, run: {REMOVE[host]}",
                ]
                assert s.files() == before and s.calls() == []

            s.shell(REMOVE[host])
            assert s.config() == (original, None)
            s.calls()
            # The plan is a command that has the same effect when pasted.
            s.shell(command)
            assert s.calls() == added and s.config() == (original, entry)
    print("ok  MCP registration, exact preview, repeat and removal in each host")


def test_first_settings():
    """A host that has no settings file yet, and Tiny's own folder stays unborn."""
    for host in HOSTS:
        with setup(host) as s:
            s.install(dry=True)
            assert s.files() == {} and s.calls() == []
            s.install()
            assert s.config()[1]["args"] == ["mcp"]
            assert not (s.home / ".tny").exists()
    print("ok  MCP registration in a new home")


def test_claude_old_settings():
    """Claude Code reads and writes .config.json instead, wherever that exists."""
    for custom in (False, True):
        with setup("claude", custom=custom) as s:
            unused = s.settings
            folder = unused.parent if custom else s.home / ".claude"
            s.settings = folder / ".config.json"
            for servers in ({}, {"tiny": {"command": "x"}}, {"tiny": ours("claude")}):
                s.settings = unused
                s.write(settings("claude", servers))
                original = unused.read_bytes()
                s.settings = folder / ".config.json"
                s.write(settings("claude", OTHER))
                assert s.install(dry=True).stdout.startswith("Would register")
                s.install()
                assert s.config()[1] == ours("claude")
                assert "already configured" in s.install().stdout
                assert unused.read_bytes() == original
            s.write("{")
            for dry in (True, False):
                assert str(s.settings) in s.install(dry=dry, status=1).stderr
    print("ok  MCP registration in Claude Code's older settings file")


def test_user_settings():
    """What users may do to the settings themselves."""
    for host in HOSTS:
        with setup(host) as s:
            # Their own variables for the server.
            s.write(settings(host, {"tiny": {**ours(host), "env": {"A": "b"}}}))
            before = s.files()
            assert "already configured" in s.install().stdout
            assert s.files() == before
            # A link to a file that they keep elsewhere.
            s.write(settings(host, OTHER))
            s.settings.rename(s.root / "kept")
            s.settings.symlink_to(s.root / "kept")
            assert s.install(dry=True).stdout.startswith("Would register")
            s.install()
            assert s.config()[1] == ours(host) and s.settings.is_symlink()
            assert "already configured" in s.install().stdout
    # Claude Code keeps the servers of a project in the same file.
    for entry in (ours("claude"), {"command": "x"}):
        with setup("claude") as s:
            project = {str(s.root): {"mcpServers": {"tiny": entry}}}
            s.write(settings("claude", OTHER, {"projects": project}))
            assert s.install(dry=True).stdout.startswith("Would register")
            s.install()
            others, added = s.config()
            assert added == ours("claude") and others["projects"] == project
    print("ok  MCP registration beside what users put in the settings")


def test_host_talks():
    """A host, or what starts it, may ask something. Only Codex speaks up at the end."""
    for host in HOSTS:
        with setup(host) as s:
            wrapper = s.root / "wrapper" / host
            wrapper.parent.mkdir()
            wrapper.write_text(
                '#!/bin/sh\ncase "$*" in "mcp add"*)\n'
                'echo "Which profile?" >&2; read -r name; echo "Using $name";;\nesac\n'
                f'exec {shlex.quote(str(s.bin / host))} "$@"\n'
            )
            wrapper.chmod(0o755)
            s.env["PATH"] = str(wrapper.parent)
            with subprocess.Popen(
                [BIN, "mcp", "install", "--agent", host],
                cwd=s.root,
                env=s.env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            ) as run:
                if host != "codex":
                    asked = select.select([run.stderr], [], [], 20)[0]
                    assert asked, f"the question of {host} did not arrive"
                out, err = run.communicate("work\n", timeout=20)
            assert run.returncode == 0 and err == "Which profile?\n", err
            assert out.startswith("Using work\n"), out
            assert s.config()[1] == ours(host)
    print("ok  MCP registration leaves the terminal to the host")


def test_program_path():
    """The entry holds what the user ran, which stays when an upgrade moves the program."""
    for host in HOSTS:
        with setup(host) as s:
            profile, tiny = s.root / "profile", s.root / "profile/tny"
            profile.mkdir()
            for version in ("1", "2"):
                store = s.root / version
                store.mkdir()
                shutil.copy2(BIN, store / "tny")
            entry = ours(host, tiny)

            def again(program, s=s, profile=profile, **more):
                run = s.install(program=program, cwd=profile, **more)
                assert "already configured" in run.stdout, run.stdout

            tiny.symlink_to("../1/tny")
            s.install(program=tiny)
            assert s.config()[1] == entry
            tiny.unlink()
            shutil.rmtree(s.root / "1")
            tiny.symlink_to("../2/tny")
            again(tiny)
            again("./tny")
            s.env["PATH"] = f"{profile}:{s.bin}"
            again("tny")

            # A wrapper like that of the Nix package, which passes its own name on.
            tiny.unlink()
            real = s.root / "2/tny"
            folder = str(real.parent)
            tiny.write_text(
                f"#!{sys.executable}\nimport os, sys\n"
                f"os.execv({folder!r} + '/tny', sys.argv)\n"
            )
            tiny.chmod(0o755)
            again(tiny)
            again("tny")
            # A shell skips a wrapper that is switched off.
            off = s.root / "off"
            off.mkdir()
            shutil.copy(tiny, off)
            (off / "tny").chmod(0o644)
            s.env["PATH"] = f"{off}:{s.env['PATH']}"
            again("tny", executable=tiny)

            # A name that leads to another program, or nowhere.
            s.shell(REMOVE[host])
            (s.bin / "other").symlink_to(sys.executable)
            for name in (str(s.bin / "other"), "other", "missing/tny", ""):
                s.install(program=name, executable=real)
                assert s.config()[1] == ours(host, real)

            # A folder that is a link itself, such as ~/.nix-profile/bin.
            s.shell(REMOVE[host])
            (s.root / "linked").symlink_to("profile")
            s.install(program=s.root / "linked/tny")
            assert s.config()[1] == ours(host, s.root / "linked/tny")
    print("ok  MCP registration holds the path that the user ran")


def test_serves_project():
    """Start what the settings say as a client does, in another folder and PATH."""

    def fixture(h):
        request = h.body()
        if any(i.get("type") == "function_call_output" for i in request["input"]):
            answer(h, "done")
        else:
            # The controller's instructions arrive only with --agent reviewer.
            call(h, "touch reviewed" if "Carefully" in str(request) else "touch plain")

    for host in HOSTS:
        with service(fixture) as (root, env):
            s = Setup(root, host)
            cli(root, env, "agent", "define", "reviewer", "Carefully")
            here, project = root / "install here", root / "my project"
            here.mkdir()
            project.mkdir()
            (here / "tny").symlink_to(BIN)

            def turn(s=s, project=project, env=env):
                """Ask once. Return what is in the project then and the session ID."""
                _, entry = s.config()
                command = [entry["command"], *entry["args"]]
                assert Path(command[0]).is_absolute() and BIN.samefile(command[0])
                with subprocess.Popen(
                    command,
                    cwd=project,
                    env={**env, "HOME": str(s.home), "PATH": "/usr/bin:/bin"},
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    bufsize=0,
                ) as process:
                    result = ask(connect(process), prompt="go")
                    process.stdin.close()
                    assert process.wait(timeout=5) == 0, process.stderr.read()
                assert result["structuredContent"]["output"] == "done", result
                files = [path.name for path in project.iterdir()]
                return files, result["structuredContent"]["session_id"]

            shutil.move(root / ".tny", s.home / ".tny")
            s.install(program="./tny", cwd=here)
            files, session = turn()
            assert files == ["plain"], files
            assert list(s.home.glob(f".tny/runs/{session}"))
            (project / "plain").unlink()
            s.shell(REMOVE[host])

            s.install("--agent", "reviewer", program="../install here/tny", cwd=here)
            assert turn()[0] == ["reviewed"]
            (project / "reviewed").unlink()
            s.shell(REMOVE[host])

            runs = len(list(s.home.glob(".tny/runs/*")))
            s.install(
                "--permission-mode", "ask", "--ephemeral", program="./tny", cwd=here
            )
            assert turn()[0] == []
            assert len(list(s.home.glob(".tny/runs/*"))) == runs
            assert [path.name for path in here.iterdir()] == ["tny"]
    print(
        "ok  MCP server from the settings serves the client's project with its options"
    )


def ours(host, program=BIN, options=()):
    entry = {"command": str(program), "args": ["mcp", *options]}
    if host == "claude":
        return {"type": "stdio", **entry, "env": {}}
    return {**entry, "exposure": "direct"} if host == "pi" else entry


def conflicts(host, program=BIN, options=()):
    """Entries under our name that do something else."""
    entry = ours(host, program, options)
    yield {**entry, "command": "tny"}
    yield {**entry, "command": "/somewhere/else/tny"}
    yield {**entry, "command": "tny", "env": {"TOKEN": "sk-secret"}}
    yield {**entry, "args": ["mcp", *options, "--effort", "high"]}
    yield {**entry, "args": [*options, "mcp", "mcp"]}
    yield {**entry, "args": entry["args"][:-1]}
    yield {**entry, "enabled": False}
    yield {"url": "https://example.com/mcp"}
    # The same command, but elsewhere, or in a form that the host rejects.
    yield {**entry, "cwd": "/usr"}
    if host == "pi":
        yield {k: v for k, v in entry.items() if k != "exposure"}
        yield {**entry, "exposure": "codemode"}
    if host != "codex":
        yield {**entry, "type": "http"}
        yield {**entry, "url": "https://example.com/mcp"}
        yield {**entry, "enabled": "no"}
        yield {**entry, "env": {"A": 5}}
        yield None
        yield "tny mcp"
        yield {**entry, "args": "mcp"}


def broken(host):
    if host == "codex":
        return ["not toml", "[mcp_servers", "a = 1\na = 2\n", 'a = "sk-secret\n']
    wrong = ["[]", "null", '"text"', '{"mcpServers": []}', '{"mcpServers": "x"}']
    secret = '{"mcpServers": {"gh": {"env": {"TOKEN": "sk-secret }}}}'
    return ["", "{", '{"mcpServers": {}', "// a comment\n{}", secret, *wrong]


def test_refusals():
    for host in HOSTS:
        with setup(host) as s:

            def refused(*expected, s=s):
                before = s.files()
                for dry in (True, False):
                    run = s.install(dry=dry, status=1)
                    for text in expected:
                        assert text in run.stderr, (text, run.stderr)
                    assert "sk-secret" not in run.stderr, run.stderr
                    assert run.stdout == "", run.stdout
                    assert s.files() == before and s.calls() == []

            for entry in conflicts(host):
                s.write(settings(host, {**OTHER, "tiny": entry}))
                # Say how to look at the entry and how to make room.
                refused(f"{host} mcp list", REMOVE[host])
            for text in broken(host):
                s.write(text)
                refused(str(s.settings))
            s.settings.unlink()
            s.settings.mkdir()
            refused(str(s.settings))
            s.settings.rmdir()
            # As after "sudo claude": the file is there, but another user's.
            s.write(settings(host, {**OTHER, "tiny": ours(host, "/my/own/server")}))
            before = s.files()
            s.settings.chmod(0)
            if allowed(s.settings, os.R_OK):
                print("SKIPPED  settings that may not be read: root reads all here")
                continue
            for dry in (True, False):
                run = s.install(dry=dry, status=1, preexec_fn=drop_override)
                assert str(s.settings) in run.stderr and run.stdout == "", run
                assert s.calls() == []
            s.settings.chmod(0o600)
            assert s.files() == before
    print("ok  MCP registration refuses other entries and settings it cannot read")


def drop_override():
    """Make file modes count for root too, as they do for anyone else, if Linux allows it."""
    if sys.platform == "linux":
        PR_CAPBSET_DROP, CAP_DAC_OVERRIDE, CAP_DAC_READ_SEARCH = 24, 1, 2
        for privilege in (CAP_DAC_OVERRIDE, CAP_DAC_READ_SEARCH):
            ctypes.CDLL(None).prctl(PR_CAPBSET_DROP, privilege, 0, 0, 0)


def allowed(path, mode):
    """Whether the system lets us run or read it without that privilege."""
    code = "import os, sys; sys.exit(not os.access(sys.argv[1], int(sys.argv[2])))"
    command = [sys.executable, "-c", code, path, str(mode)]
    run = subprocess.run(command, check=False, preexec_fn=drop_override)
    return run.returncode == 0


def test_host_path():
    """PATH can hold a relative folder, such as node_modules/.bin, and a stale host."""
    for host in HOSTS:
        with setup(host) as s:
            s.env["PATH"] = "missing:bin"
            assert s.install(dry=True).stdout.startswith("Would register")
            s.install()
            assert s.config()[1] == ours(host)
            assert "already configured" in s.install().stdout
            # An empty entry of PATH is the current folder.
            s.shell(REMOVE[host])
            s.env["PATH"] = "missing:"
            assert s.install(dry=True, cwd=s.bin).stdout.startswith("Would register")
            s.install(cwd=s.bin)
            assert s.config()[1] == ours(host)
            # No PATH can hold the absolute path of this folder.
            s.shell(REMOVE[host])
            s.env["PATH"] = "../bin"
            folder = s.root / "a:b"
            folder.mkdir()
            s.install(cwd=folder)
            assert "already configured" in s.install(cwd=folder).stdout
            # Starting a script fails if its interpreter is gone. The next folder may help.
            s.shell(REMOVE[host])
            old = s.root / "old" / host
            old.parent.mkdir()
            old.write_text("#!/missing/node\n")
            old.chmod(0o755)
            s.env["PATH"] = "old:bin"
            assert s.install(dry=True).stdout.startswith("Would register")
            s.install()
            assert s.config()[1] == ours(host)
    print(
        "ok  MCP registration finds the host past a stale one and in a relative folder"
    )


def test_host_errors():
    for host in HOSTS:
        with setup(host) as s:
            s.write(settings(host, OTHER))
            before = s.files()
            (s.bin / "broken").touch()
            run = s.install(status=1)
            assert "the host has a problem" in run.stderr, run.stderr
            assert f"tny: {'could not' if host == 'codex' else host}" in run.stderr
            assert "configured" not in run.stdout and s.files() == before
            (s.bin / "broken").unlink()

            program = s.bin / host
            # In turn: not executable, executable for others only, a folder and missing.
            for change in (
                lambda program=program: program.chmod(0o644),
                lambda program=program: program.chmod(0o611),
                lambda program=program: (program.unlink(), program.mkdir()),
                lambda program=program: program.rmdir(),
            ):
                change()
                if program.is_file() and allowed(program, os.X_OK):
                    continue  # Only root that keeps its privilege may run it for others.
                for dry in (True, False):
                    run = s.install(dry=dry, status=1, preexec_fn=drop_override)
                    assert f"could not run {host}" in run.stderr, run.stderr
                    assert run.stdout == "" and s.files() == before

    # A list in another shape tells nothing about the entries.
    with setup("codex") as s:
        for listed in ("{}", "[{}]", "nonsense", ""):
            script = f'#!/bin/sh\necho "$*" >> "$0.log"\necho \'{listed}\'\n'
            (s.bin / "codex").write_text(script)
            s.install(status=1)
            log = s.bin / "codex.log"
            asked = log.read_text().splitlines()
            assert len(asked) == 1 and asked[0].startswith("mcp list --json"), asked
            log.unlink()

        # What Codex says about bad settings can quote them, secrets included.
        said = (
            "Error: failed to load configuration\n\nCaused by:\n    0: line 1\n    1: "
        )
        (s.bin / "codex").write_text(
            f"#!/bin/sh\nprintf '{said}key = \"sk-secret\n' >&2\nexit 1\n"
        )
        for dry in (True, False):
            run = s.install(dry=dry, status=1)
            assert "failed to load configuration" in run.stderr, run.stderr
            assert str(s.settings) in run.stderr, run.stderr
            assert "codex mcp list" in run.stderr, run.stderr
            assert "sk-secret" not in run.stderr, run.stderr
    print("ok  MCP registration reports a missing or failing host")


def test_expansion():
    """Some hosts replace parts of an entry, so the server would not get what was typed."""
    expanded = {
        "claude": [["--model", "a${HOME}b"], ["--model=${NONE:-x}"]],
        "codex": [],
        "pi": [["--model", "~/x"], ["--model", "~"]],
    }
    cases = [options for some in expanded.values() for options in some]
    cases += [["--model", "$HOME ${ $(id)"], ["--model=~/x"], ["--model", "a~/x"]]
    cases += [["--model", "~anthropic/claude"]]
    for host in HOSTS:
        with setup(host) as s:
            folder = s.root / "a${HOME}b"
            folder.mkdir()
            shutil.copy2(BIN, folder / "tny")
            for program, options in [
                *[(BIN, options) for options in cases],
                (folder / "tny", []),
            ]:
                bad = options in expanded[host] or (host == "claude" and not options)
                for dry in (True, False):
                    run = s.install(*options, dry=dry, program=program, status=int(bad))
                    if bad:
                        assert f"{host} may expand" in run.stderr, run.stderr
                        assert s.config()[1] is None and s.calls() == []
                if not bad:
                    assert s.config()[1] == ours(host, program, options)
                    s.settings.unlink()
                    s.calls()
    print("ok  MCP registration refuses what the host would expand")


def test_codex_project():
    """Codex also lists the servers of a trusted project, which are not the user's."""
    with setup("codex") as s:
        project = s.root / 'my "project" 界'
        (project / "sub").mkdir(parents=True)
        (project / ".codex").mkdir()
        listed = settings("codex", {"tiny": ours("codex")})
        (project / ".codex/config.toml").write_text(listed)
        trust = f'[projects.{toml(str(project))}]\ntrust_level = "trusted"\n'
        for folder in (project, project / "sub"):
            s.write(trust)
            plan = s.install(dry=True, cwd=folder).stdout
            assert plan.startswith("Would register"), plan
            s.install(cwd=folder)
            assert s.config()[1] == ours("codex")
            assert "already configured" in s.install(cwd=folder).stdout
        assert (project / ".codex/config.toml").read_text() == listed
        # The list leaves the project out, but adding a server reads its settings.
        (project / ".codex/config.toml").write_text('env = { TOKEN = "sk-secret }\n')
        s.write(trust)
        s.calls()
        run = s.install(cwd=project, status=1)
        assert "codex mcp add failed (exit status: 1)" in run.stderr, run.stderr
        assert "failed to load bootstrap" in run.stderr, run.stderr
        assert "--dry-run" in run.stderr and "sk-secret" not in run.stderr, run.stderr
        assert len(s.calls()) == 1 and run.stdout == "", run.stdout
        assert s.settings.read_text() == trust
    print("ok  MCP registration ignores the servers of a Codex project")


def test_version_manager():
    """A version manager can offer the host in the user's folder alone."""
    for host in HOSTS:
        with setup(host) as s:
            project = s.root / "project"
            project.mkdir()
            (project / ".node-version").touch()
            (s.bin / "real").mkdir()
            (s.bin / host).rename(s.bin / "real" / host)
            (s.bin / host).write_text(
                f"#!/bin/sh\n[ -f .node-version ] || exit 127\n"
                f'exec "{s.bin}/real/{host}" "$@"\n'
            )
            (s.bin / host).chmod(0o755)
            assert s.install(dry=True, cwd=project).stdout.startswith("Would register")
            s.install(cwd=project)
            assert s.config()[1] == ours(host)
            assert "already configured" in s.install(cwd=project).stdout
    print("ok  MCP registration runs the host in the user's folder")


def test_codex_folder():
    """Codex takes a relative folder, but only one that exists."""
    with setup("codex") as s:
        s.env["CODEX_HOME"] = "relative"
        for dry in (True, False):
            assert "CODEX_HOME" in s.install(dry=dry, status=1).stderr
        s.settings = s.root / "relative/config.toml"
        s.write(settings("codex", OTHER))
        assert s.install(dry=True).stdout.startswith("Would register")
        s.install()
        assert s.config()[1] == ours("codex")
        assert "already configured" in s.install().stdout
        if sys.platform == "linux":  # macOS has no such names
            folder = s.root / os.fsdecode(b"caf\xe9")
            s.settings = folder / "relative/config.toml"
            s.write(settings("codex", {"tiny": {"command": "/my/own/server"}}))
            before = s.settings.read_bytes()
            for dry in (True, False):
                run = s.install(dry=dry, cwd=folder, status=1)
                assert "different settings" in run.stderr, run.stderr
            assert s.settings.read_bytes() == before
        del s.env["CODEX_HOME"]
        s.env["HOME"] = "home"
        s.settings = s.home / ".codex/config.toml"
        s.install()
        assert s.config()[1] == ours("codex")
        assert "already configured" in s.install().stdout
    print("ok  MCP registration in a relative Codex folder")


def test_settings_folder():
    """Tiny has to look where the host will write, or refuse."""
    latin = os.fsdecode(b"caf\xe9")  # not UTF-8
    for host in HOSTS:
        with setup(host) as s:
            for change, expected in (
                (
                    {FOLDER[host]: str(s.root / latin)},
                    "expected a UTF-8 settings folder",
                ),
                ({"HOME": str(s.root / latin)}, "expected a UTF-8 settings folder"),
                ({"HOME": ""}, "HOME is empty"),
                # Codex resolves its folder itself. The others drop "link/.." from the text.
                *[
                    (change, "expected an absolute settings folder")
                    for change in (
                        {FOLDER[host]: "~/settings"},
                        {FOLDER[host]: f"{s.root}/link/../settings"},
                        {"HOME": f"{s.root}/link/../home"},
                    )
                    if host != "codex"
                ],
            ):
                usual = dict(s.env)
                s.env.update(change)
                for dry in (True, False):
                    run = s.install(dry=dry, status=1)
                    assert expected in run.stderr and run.stdout == "", run
                assert s.calls() == [], change
                s.env = usual
            # Dots within a name and a link are fine.
            (s.root / "real").mkdir()
            (s.root / "a..b").symlink_to("real")
            usual = s.env, s.settings
            s.env = s.env | {FOLDER[host]: f"{s.root}/a..b"}
            s.settings = s.root / "real" / Path(FILE[host]).name
            s.install()
            assert s.config()[1] == ours(host)
            assert "already configured" in s.install().stdout
            s.env, s.settings = usual
            # An empty variable counts as none.
            s.env[FOLDER[host]] = ""
            s.install()
            assert s.config()[1] == ours(host)
            assert "already configured" in s.install().stdout
        with setup(host, custom=True) as s:
            s.env["HOME"] = ""
            s.install()
            assert s.config()[1] == ours(host)
            assert "already configured" in s.install().stdout
    print(
        "ok  MCP registration refuses a settings folder that hosts may read otherwise"
    )


def test_codex_preview():
    """Codex lists its servers with the user's own settings. The preview changes none."""
    with setup("codex") as s:
        # A setting that names a file outside the folder of config.toml.
        s.write(settings("codex", OTHER, {"model_instructions_file": "../notes.md"}))
        (s.home / "notes.md").touch()
        before = s.files()
        assert s.install(dry=True).stdout.startswith("Would register")
        assert s.files() == before and s.calls() == []
        s.install()
        assert s.config()[1] == ours("codex")
    print("ok  MCP preview for Codex changes no settings")


def test_arguments():
    with setup("claude") as s:
        agent = ["mcp", "install", "--agent", "claude"]

        def refused(*args, expected="", status=1):
            for dry in ([], ["--dry-run"]):
                run = s.tiny(*args[:2], *dry, *args[2:], status=status)
                assert expected in run.stderr, (args, run.stderr)
                assert run.stdout == "" and s.files() == {} and s.calls() == [], args

        refused("mcp", "install", expected="--agent pi|claude|codex")
        refused("mcp", "install", "claude", expected="--agent pi|claude|codex")
        refused("mcp", "install", "--agent", "reviewer", expected="pi|claude|codex")
        # An option for the server must not get lost, least of all this first one.
        for stray in (
            ["--permission-mode", "ask"],
            ["--ephemeral"],
            ["--cwd", "."],
            ["--provider=anthropic"],
            ["--max-steps", "0"],
        ):
            refused(*agent, *stray, expected="after --")
        # Nor may a client get a server that cannot start or never speaks stdio.
        for options in (
            ["--permission-mod", "ask"],
            ["--permission-mode", "maybe"],
            ["--agent"],
            ["--http"],
            ["--url", "https://example.invalid/mcp"],
            ["--resume", "last"],
            ["--continue"],
            ["--ui"],
            ["--attach", "file.png"],
            ["--dry-run"],
            ["--background"],
            ["--background", "--witness", "true"],
            ["--help"],
            ["extra"],
            ["--base-url", "example.com/v1"],
            ["--base-url=https://user:key@example.com/v1"],
            ["--context-window", "0"],
            ["--provider", "open ai"],
            ["--cwd", str(s.root / "missing")],
            ["--cwd", str(BIN)],
            ["--remote-cwd", "src"],
            ["--remote=-oProxyCommand=x"],
        ):
            refused(*agent, "--", *options, expected="tny mcp --help")

        run = s.tiny("mcp", "install", "--dry-run", "--agent=claude")
        assert run.stdout.startswith("Would register"), run.stdout

        page = s.tiny("mcp", "install", "--help").stdout
        for text in ("--agent", "pi|claude|codex", "--dry-run", "-- "):
            assert text in page, page
        # Where a preview means nothing, it must not run the real thing instead.
        for words in (["mcp"], ["sessions", "remove", "ID"], ["rex"]):
            run = subprocess.run(
                [BIN, *words, "--dry-run"],
                check=False,
                env=s.env,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert run.returncode and not run.stdout, (words, run.stdout)
            assert "dry-run" in run.stderr, (words, run.stderr)
    print("ok  MCP registration arguments")


WORDS = ["a b", "it's", '"', "\\", "$HOME", "`id`", "界", "--", "#", "é\u0301", "*"]


def generated(rng, program, seed):
    """One home, one command. Compare what happens to the rules below."""
    host = rng.choice(HOSTS)

    def word():
        return "x" + "".join(rng.sample(WORDS, rng.randint(0, 3)))

    options = []
    for name in rng.sample(
        ["--model", "--agent", "--cwd", "--effort"], rng.randint(0, 3)
    ):
        options += [f"{name}={word()}"] if rng.random() < 0.5 else [name, word()]
    options += rng.sample(["--ephemeral", "--permission-mode=ask"], rng.randint(0, 2))

    others = {
        name: rng.choice(
            [
                {"command": word(), "args": [word(), word()]},
                {"url": "https://example.com/" + str(rng.randrange(99))},
                {**ours(host, program, options), "enabled": False},
            ]
        )
        for name in rng.sample(
            ["tny", "Tiny", "tiny2", "ti-ny", "other"], rng.randint(0, 4)
        )
    }
    extra = {f"key{i}": rng.choice([word(), [word()], 7, True]) for i in range(3)}
    # What the name tiny holds already, and so what has to happen.
    kind = rng.choice(["none", "none", "same", "more", "conflict", "broken", "absent"])
    servers = dict(others)
    if kind == "same":
        servers["tiny"] = ours(host, program, options)
    elif kind == "more":
        servers["tiny"] = {**ours(host, program, options), "startup_timeout_sec": 30}
    elif kind == "conflict":
        servers["tiny"] = rng.choice(list(conflicts(host, program, options)))
    entries = list(servers.items())
    rng.shuffle(entries)
    text = settings(host, dict(entries), extra)
    if kind == "broken":
        text = text.rstrip()[:-1] if host != "codex" else text + "bad = [\n"

    with setup(host, custom=rng.random() < 0.5) as s:
        if kind != "absent":
            s.write(text)
        before = s.files()
        status = 1 if kind in ("conflict", "broken") else 0
        original = None if kind == "broken" else s.config()
        context = (seed, host, kind, options, text)

        plan = s.install(*options, dry=True, program=program, status=status).stdout
        assert s.files() == before and s.calls() == [], context
        run = s.install(*options, program=program, status=status)
        calls, after = s.calls(), s.files()
        if kind in ("none", "absent"):
            command = shlex.split(plan.partition(": ")[2])
            assert calls == [command], context
            assert command == [*ADD[host], str(program), "mcp", *options], context
            others, entry = s.config()
            assert others == (original[0] if kind == "none" else {}), context
            assert entry == ours(host, program, options), context
            changed = {path for path in after if before.get(path) != after[path]}
            assert changed == {str(s.settings)}, (context, changed)
        else:
            assert after == before and calls == [], context
            assert plan == run.stdout, context
        if not status:
            again = s.install(*options, program=program).stdout
            assert re.match("MCP server tiny is already configured", again), context
            assert s.files() == after and s.calls() == [], context


def test_rules(program, first, seeds):
    """Rules that hold for any settings and any options.

    1. Whatever the settings held stays as it was. Tiny only ever adds the entry tiny,
       through the host's own command.
    2. A command either ends with exactly the requested entry or fails and changes nothing.
    3. A preview changes nothing, succeeds exactly when the real command does and shows
       the command that it runs.
    4. After a success, the same command changes nothing.
    5. The entry holds the absolute path of this program and the options as typed.
    """
    for seed in range(first, first + seeds):
        generated(random.Random(seed), program, seed)
    print(f"ok  MCP registration rules over {seeds} generated settings")


if __name__ == "__main__":
    if not sys.flags.utf8_mode:
        # In another locale Python would encode paths, arguments and output differently.
        os.execv(sys.executable, [sys.executable, "-Xutf8", *sys.orig_argv[1:]])
    parser = argparse.ArgumentParser()
    parser.add_argument("binary")
    parser.add_argument("--first", type=int, default=0)
    parser.add_argument("--seeds", type=int, default=60)
    chosen = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="tny-install-") as place:
        awkward = Path(place).resolve() / FOLDER_NAME / "tny"
        awkward.parent.mkdir()
        shutil.copy2(BIN, awkward)
        test_register(awkward)
        test_first_settings()
        test_claude_old_settings()
        test_user_settings()
        test_host_talks()
        test_program_path()
        test_serves_project()
        test_refusals()
        test_host_errors()
        test_host_path()
        test_expansion()
        test_codex_project()
        test_version_manager()
        test_codex_folder()
        test_settings_folder()
        test_codex_preview()
        test_arguments()
        test_rules(awkward, chosen.first, chosen.seeds)
