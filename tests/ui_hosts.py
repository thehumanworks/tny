"""Verify installed, pinned host binaries without inheriting application profiles."""

import argparse
import hashlib
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / ".cache/ui/hosts"
IGNORE = shutil.ignore_patterns("node_modules", ".cache", "*.tsbuildinfo", "types")


def run(args, env, cwd=ROOT, timeout=420):
    print("+", *map(str, args), flush=True)
    subprocess.run(args, cwd=cwd, env=env, check=True, timeout=timeout)


def install(folder, env):
    """Keep separately locked trees. Never let npm modify a developer install."""
    key = hashlib.sha256()
    for name in ["package.json", "package-lock.json"]:
        key.update((folder / name).read_bytes())
    destination = CACHE / (folder.name + "-" + key.hexdigest()[:16])
    if not destination.is_dir():
        CACHE.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=CACHE) as stage:
            temp = Path(stage) / "install"
            temp.mkdir()
            for name in ["package.json", "package-lock.json"]:
                shutil.copy2(folder / name, temp / name)
            # Honour the machine's normal route to the npm registry during
            # dependency setup. Keep proxy configuration out of the tests.
            npm_env = env.copy()
            for name in (
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "NO_PROXY",
                "http_proxy",
                "https_proxy",
                "no_proxy",
                "NODE_EXTRA_CA_CERTS",
                "npm_config_cafile",
            ):
                if name in os.environ:
                    npm_env[name] = os.environ[name]
            run(
                [
                    "npm",
                    "ci",
                    "--include=dev",
                    "--prefer-offline",
                    "--ignore-scripts",
                    "--no-audit",
                    "--no-fund",
                ],
                npm_env,
                temp,
                timeout=900,
            )
            temp.rename(destination)
    modules = destination / "node_modules"
    if not modules.is_dir():
        raise RuntimeError(
            f"Incomplete install at {destination}. Move it aside and retry."
        )
    return modules


def chromium():
    executable = os.environ.get("CHROMIUM_BIN") or shutil.which("chromium")
    if not executable or not os.access(executable, os.X_OK):
        raise SystemExit(
            "Missing Chromium. Set CHROMIUM_BIN to an installed Chromium executable."
        )
    return str(Path(executable).resolve())


def prepare(home):
    if (platform.system(), platform.machine()) != ("Linux", "x86_64"):
        raise SystemExit(
            "The pinned full host fixture currently requires an x86_64 Linux runner."
        )
    for binary in ["tmux", "node", "npm"]:
        if not shutil.which(binary):
            raise SystemExit(f"Missing {binary}. Use the locked development shell.")
    env = {
        "HOME": str(home),
        "PATH": os.environ["PATH"],
        "LANG": "C.UTF-8",
        "SHELL": "/bin/sh",
        "CHROMIUM_BIN": chromium(),
        "PYTHONDONTWRITEBYTECODE": "1",
        "npm_config_cache": os.environ.get("npm_config_cache", str(CACHE / "npm")),
    }
    for name in [
        "SSL_CERT_FILE",
        "NIX_SSL_CERT_FILE",
        "TERMINFO",
        "TERMINFO_DIRS",
        "npm_config_offline",
    ]:
        if name in os.environ:
            env[name] = os.environ[name]
    tools = install(ROOT / "tests/ui_hosts", env)
    node = tools / "node-linux-x64/bin"
    env["PATH"] = os.pathsep.join([str(node), str(tools / ".bin"), env["PATH"]])
    version = subprocess.check_output(["node", "--version"], text=True, env=env).strip()
    if version != "v26.15.1":
        raise SystemExit(f"Expected Node 26.15.1, found {version}")
    for command in [
        ["node", "--version"],
        ["tmux", "-V"],
        [env["CHROMIUM_BIN"], "--version"],
    ]:
        run(command, env)
    packages = {}
    for plugin in ["editor", "roam"]:
        packages[plugin] = install(ROOT / "integrations" / plugin, env)
    return env, tools, packages


def copies(stage, packages):
    # Preserve repository-relative fixture paths. Do not stage an untracked
    # generated plugin cache or depend on an existing user extension install.
    for name in ["pi", "roam", "editor"]:
        folder = stage / "integrations" / name
        shutil.copytree(ROOT / "integrations" / name, folder, ignore=IGNORE)
        if name in packages:
            (folder / "node_modules").symlink_to(
                packages[name], target_is_directory=True
            )
    docs = Path("crates/ui/examples/documents")
    shutil.copytree(ROOT / docs, stage / docs)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("ui", type=Path)
    parser.add_argument("tiny", type=Path)
    parser.add_argument("--prepare", action="store_true")
    parser.add_argument("--captures", type=Path)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="tny-hosts-") as work:
        stage = Path(work)
        home = stage / "home"
        home.mkdir()
        env, tools, packages = prepare(home)
        cx = tools / "@openai/codex/vendor/x86_64-unknown-linux-musl/bin/codex"
        cc = tools / "@anthropic-ai/claude-code-linux-x64/claude"
        for tool in [cx, cc, tools / ".bin/pi", tools / ".bin/tsc"]:
            if not os.access(tool, os.X_OK):
                raise RuntimeError(f"Required host tool unavailable: {tool}")
        if options.prepare:
            return
        ui = options.ui.resolve(strict=True)
        tiny = options.tiny.resolve(strict=True)
        env["TNY_UI_BIN"] = str(ui)
        captures = (
            ["--captures", options.captures.resolve()] if options.captures else []
        )
        py = [sys.executable, "-u", "-B"]
        copies(stage, packages)
        # Locate the same API types as the pinned Pi installation.
        (stage / "integrations/pi/node_modules").symlink_to(
            tools, target_is_directory=True
        )
        run(
            [
                "tsc",
                "--strict",
                "--noEmit",
                "--module",
                "nodenext",
                "--target",
                "es2023",
                "--allowImportingTsExtensions",
                "--skipLibCheck",
                "index.ts",
            ],
            env,
            stage / "integrations/pi",
        )
        run(["node", "test.mjs", ui, "--textmate"], env, stage / "integrations/editor")
        for script in ["ui_bridge", "ui_view", "ui_mcp", "ui"]:
            run([*py, f"tests/{script}.py", ui], env)
        run([*py, "tests/tiny_ui.py", tiny], env)
        run([*py, "tests/ui_codex.py", ui, "--codex", cx, *captures], env)
        run(
            [*py, "tests/ui_handoff.py", ui, "--codex", cx, "--claude", cc, *captures],
            env,
        )
        run([*py, "tests/ui_claude.py", cc, ui], env, timeout=720)
        run([*py, "tests/ui_pi.py", ui], env, timeout=600)
        run([*py, "tests/ui_install.py", ui, cx, cc], env, timeout=300)
        for command in ["check", "test"]:
            run(["npm", "run", command], env, stage / "integrations/roam")
        print(
            "Verified all pinned hosts. Roam used the SDK and mounted card, without a hosted workspace."
        )


if __name__ == "__main__":
    main()
