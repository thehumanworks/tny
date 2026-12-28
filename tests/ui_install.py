"""Exercise only disposable profiles. Never launch the user's configured servers."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from terminal import Terminal
from ui_pi import PROVIDER, environment, log

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "integrations/pi-inline"


def invoke(home, env, *args, success=True):
    run = subprocess.run(
        args, check=False, env=env, cwd=home, capture_output=True, text=True, timeout=60
    )
    assert (run.returncode == 0) == success, (args, run.stdout, run.stderr)
    return run.stdout


def basic(ui):
    with tempfile.TemporaryDirectory() as folder:
        home = Path(folder)
        env = environment(home) | {"PATH": str(home)}

        def install(*args, success=True):
            return invoke(home, env, ui, "install", *args, success=success)

        for agent in ("codex", "claude", "pi"):
            assert "mcp" in install("--agent", agent, "--dry-run")
        for bad in (
            [],
            ["--agent", "unknown"],
            ["--agent", "pi", "--agent", "codex"],
            ["--agent", "pi", "--mcp-only", "--extension-only"],
            ["--agent", "claude", "--extension-only"],
        ):
            install(*bad, success=False)
        assert not list(home.iterdir())
        path = home / ".pi/agent/extensions/tny-inline.ts"
        install("--agent", "pi", success=False)
        assert not path.exists()
        install("--agent", "pi", "--extension-only")
        original = path.read_bytes()
        assert (
            b"registerMarkdownTransformer" in original and b"__BINARY__" not in original
        )
        assert not (home / ".pi/agent/mcp.json").exists()
        install("--agent", "pi", success=False)
        assert path.read_bytes() == original
        path.write_text("personal extension")
        install("--agent", "pi", "--extension-only", success=False)
        assert path.read_text() == "personal extension"
        path.unlink()
        # The entry holds the path that the user ran, not the file that it leads to.
        link = home / "linked"
        link.symlink_to(ui)
        plan = invoke(home, env, link, "install", "--agent", "codex", "--dry-run")
        assert f'"{link}"' in plan, plan
        mcp = home / ".pi/agent/mcp.json"
        for data in ["bad json", '{"mcpServers":{"tny":{"command":"different"}}}']:
            mcp.write_text(data)
            install("--agent", "pi", success=False)
            assert not path.exists() and mcp.read_text() == data
    print(
        "Install preview, invalid options, extension-only, rollback and conflicts passed"
    )


def interactive(home, env, mode):
    store = home / "sessions"
    store.mkdir()
    args = [
        "pi",
        "--offline",
        "--no-approve",
        "--no-context-files",
        "--no-builtin-tools",
        "-e",
        PROVIDER,
        "--model",
        "tny-local/script",
        "--tui-mode",
        mode,
        "--session-dir",
        store,
    ]
    env = env | {"TNY_PI_DASHBOARD": (EXAMPLE / "dashboard.txt").read_text()}
    for replay in [False, True]:
        term = Terminal(home, home, env)
        term.tmux(
            "new-session",
            "-d",
            "-x",
            "96",
            "-y",
            "32",
            *args,
            *(["--continue"] if replay else ["dashboard please"]),
        )
        try:
            term.expect("One suite remains.", 45)
            for width in (96, 44, 84):
                term.size(width, 32)
                # Pi reserves two margins and the transformer leaves a spare cell.
                view = term.expect_all(
                    "Build status for Zürich 界",
                    "Release checks",
                    "75%",
                    "One suite remains.",
                    "╭" + "─" * (width - 5) + "╮",
                    timeout=12,
                )
                assert view.count("Release checks") == 1 and "<box" not in view
                assert (
                    view.index("Build status")
                    < view.index("75%")
                    < view.index("One suite")
                )
            term.send("still typing")
            term.expect("still typing")
            events = [e for e in log(home) if e["event"] == "provider"]
            assert len(events) == 1 and "mcp__tny__tiny_ui" in events[0]["tools"], (
                events
            )
            assert any("<box" in f.read_text() for f in store.rglob("*.jsonl"))
        finally:
            subprocess.run(
                ["tmux", "-S", home / "sock", "kill-server"],
                check=False,
                stderr=subprocess.DEVNULL,
                **term.options,
            )
    print("Auto-loaded Pi dashboard, direct MCP, resize and replay passed", mode)


def hosts(ui, codex, claude):
    with tempfile.TemporaryDirectory(prefix="tny setup 界 ") as tmp:
        root = Path(tmp)
        binary = root / "tny-ui"
        shutil.copy2(ui, binary)
        (root / "codex").symlink_to(codex)
        (root / "claude").symlink_to(claude)
        for mode in ["regular", "fullscreen"]:
            home = root / mode
            home.mkdir()
            env = environment(home) | {
                "PATH": str(root) + os.pathsep + os.environ["PATH"],
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
            }
            if mode == "fullscreen":
                env["PI_CODING_AGENT_DIR"] = str(home / "custom pi")
            else:
                for agent in ("claude", "codex"):
                    for _ in range(2):
                        invoke(home, env, binary, "install", "--agent", agent)
                cx = json.loads(
                    invoke(home, env, "codex", "mcp", "get", "tny", "--json")
                )["transport"]
                cc = json.loads((home / ".claude.json").read_text())["mcpServers"][
                    "tny"
                ]
                for server in (cx, cc):
                    assert server["command"] == str(binary) and server["args"] == [
                        "mcp",
                        "--prompt",
                        "auto",
                    ]
                print(
                    "Real Codex and Claude Code global registrations and repeat installs passed"
                )
            pi = Path(env.get("PI_CODING_AGENT_DIR", home / ".pi/agent"))
            pi.mkdir(parents=True, exist_ok=True)
            config = pi / "mcp.json"
            config.write_text(
                '{"mcpServers":{"other":{"enabled":false,"command":"never-run"}}}'
            )
            extension = pi / "extensions/tny-inline.ts"
            invoke(home, env, binary, "install", "--agent", "pi", "--mcp-only")
            assert not extension.exists()
            invoke(home, env, binary, "install", "--agent", "pi")
            saved = config.read_bytes()
            invoke(home, env, binary, "install", "--agent", "pi")
            assert saved == config.read_bytes()
            servers = json.loads(saved)["mcpServers"]
            assert servers["other"]["enabled"] is False
            assert servers["tny"] == {
                "command": str(binary),
                "args": ["mcp"],
                "exposure": "direct",
            }
            assert "tiny_ui" in invoke(home, env, "pi", "mcp", "list")
            invoke(EXAMPLE, env, "node", "checks.mjs", extension)
            interactive(home, env, mode)


if __name__ == "__main__":
    program = Path(sys.argv[1]).resolve(strict=True)
    basic(program)
    if len(sys.argv) > 2:
        hosts(program, *(Path(x).resolve(strict=True) for x in sys.argv[2:]))
