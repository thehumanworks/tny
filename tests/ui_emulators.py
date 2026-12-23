"""Check real terminal pixels on a private X server, including image removal."""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve()
LAKE = HERE.parents[1] / "crates/ui/examples/documents/lake.png"
FORM = """---
tny: 1
---
## Your cover
<form id="cover">
  <check id="show" checked>Include preview</check>
  <when for="show"><image ref="lake" alt="Sunset over a lake" /></when>
  <button action="submit">Use this setting</button>
</form>
"""


def check(*args):
    return subprocess.check_output(args, timeout=10)


def wait_for(predicate, child, what):
    start = time.monotonic()
    while child.poll() is None and time.monotonic() - start < 20:
        if predicate():
            return
        time.sleep(0.12)
    raise RuntimeError(f"Failed waiting for {what}, emulator status {child.poll()}")


def exercise(binary, emulator, plain=False):
    label = emulator + ("-plain" if plain else "")
    name = "tny-test-" + label
    if emulator == "kitty":
        args = ["kitty", "--config", "NONE", "--title", name]
        for setting in [
            "linux_display_server=x11",
            "shell_integration=disabled",
            "remember_window_size=no",
            "initial_window_width=74c",
            "initial_window_height=30c",
            "font_size=12",
        ]:
            args.extend(["-o", setting])
    else:
        args = [
            "xterm",
            "-T",
            name,
            "-geometry",
            "74x30",
            "-fa",
            "monospace",
            "-bg",
            "white",
            "-fg",
            "black",
            "-fs",
            "12",
            "-tn",
            "xterm-256color",
            "-u8",
            "-e",
        ]
    work = Path.cwd() / label
    work.mkdir()
    (work / "review.tny.md").write_text(FORM)
    # Keep the real PTY for the viewer. The form never contains a path or
    # command. Variables in the script are ordinary positional arguments.
    args.extend(
        [
            "/bin/sh",
            "-c",
            (
                'printf "\\033[41m     \\033[0m\\n"; touch ready; '
                'while [ ! -f start ]; do sleep 0.1; done; exec "$@" >answer.json'
            ),
            "viewer",
            binary,
            "view",
            "review.tny.md",
            "--asset",
            f"lake={LAKE}",
        ]
    )
    env = {**os.environ, "NO_COLOR": "1"} if plain else os.environ
    proc = subprocess.Popen(args, cwd=work, env=env)
    try:
        wait_for((work / "ready").is_file, proc, label)
        window = (
            check("xdotool", "search", "--sync", "--onlyvisible", "--name", f"^{name}$")
            .strip()
            .decode()
        )
        check("xdotool", "windowfocus", window)

        def key(*keys):
            check("xdotool", "key", "--delay", "90", *keys)

        def capture():
            raw = check("import", "-window", window, "-depth", "8", "rgb:-")
            rgb = set(zip(raw[::3], raw[1::3], raw[2::3], strict=True))
            # Classic should fill its screen. NO_COLOR should leave the
            # deliberately light xterm background alone.
            canvas = b"\xff\xff\xff" if plain else b"\0\0\0"
            return rgb, raw.count(canvas) > len(raw) // 6

        def visible(want, previous=None):
            colors = 0
            filled = False

            def painted():
                nonlocal colors, filled
                # Only the lake has colour in the Classic theme. Our 74x30
                # fixture has at most 74*9*2 sampled Unicode colours.
                rgb, filled = capture()
                colors = sum(max(c) - min(c) > 25 for c in rgb)
                if colors == previous or not filled:
                    return False
                if not want:
                    return colors == 0 and len(rgb) > 20
                if emulator == "kitty":
                    return colors > 1500
                return 5 < colors < 1500

            try:
                wait_for(painted, proc, f"{label} visible={want}")
            except RuntimeError as error:
                raise RuntimeError(
                    f"{label} has {colors} chromatic colours and canvas match={filled}"
                ) from error
            print(
                f"{label} visible={want}, {colors} distinct chromatic colours",
                flush=True,
            )
            return colors

        # A red band proves the emulator can draw before the graphics probe.
        # Its disappearance also distinguishes the text-only UI from startup.
        wait_for(
            lambda: any(r > b + 70 and r > g + 70 for r, g, b in capture()[0]),
            proc,
            f"{label} prompt",
        )
        (work / "start").touch()
        visible(not plain)
        key("space")
        visible(False)
        if not plain:
            key("space")
            original = visible(True)
            check("xdotool", "windowsize", "--sync", window, "660", "625")
            visible(True, original)
        key("Tab", "Return")
        assert proc.wait(timeout=20) == 0
        result = json.loads((work / "answer.json").read_text())
        assert result["status"] == "submitted" and result["values"] == {
            "show": not plain
        }, result
        print(f"{label} submitted the expected value", flush=True)
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=10)


def suite(binary):
    exercise(binary, "kitty")
    exercise(binary, "xterm")
    exercise(binary, "xterm", plain=True)


def main():
    # Never send keys to a developer's display or reuse their app profiles.
    with tempfile.TemporaryDirectory(prefix="tny-emulators-") as home:
        env = {"HOME": home, "LANG": "C.UTF-8", "PATH": os.environ["PATH"]}
        for key in [
            "LD_LIBRARY_PATH",
            "LIBGL_DRIVERS_PATH",
            "LIBGL_ALWAYS_SOFTWARE",
            "__GLX_VENDOR_LIBRARY_NAME",
            "FONTCONFIG_FILE",
        ]:
            if key in os.environ:
                env[key] = os.environ[key]
        if "UI_TEST_GL" in os.environ:
            env.update(
                LD_LIBRARY_PATH=os.environ["UI_TEST_GL"],
                LIBGL_DRIVERS_PATH=os.environ["UI_TEST_DRI"],
                FONTCONFIG_FILE=os.environ["UI_TEST_FONTS"],
                LIBGL_ALWAYS_SOFTWARE="1",
                __GLX_VENDOR_LIBRARY_NAME="mesa",
            )
        subprocess.run(
            [
                "xvfb-run",
                "-a",
                "-s",
                "-screen 0 1280x900x24 -noreset",
                sys.executable,
                "-I",
                "-B",
                "-c",
                'import runpy,sys; runpy.run_path(sys.argv[1])["suite"](sys.argv[2])',
                HERE,
                Path(sys.argv[1]).resolve(strict=True),
            ],
            cwd=home,
            env=env,
            check=True,
            timeout=240,
        )


if __name__ == "__main__":
    main()
