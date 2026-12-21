"""Emulate Kitty over a real PTY. Assert bytes in both directions."""

import base64
import contextlib
import os
import pty
import re
import select
import subprocess
import sys
import termios
import time

from loopback_ssh import loopback
from programmable import BIN, PNG, answer, call, service


def fixture(h):
    messages = h.body()["input"]
    result = next(
        (m.get("output") for m in messages if m.get("type") == "function_call_output"),
        None,
    )
    if result:
        assert result == "exit: 0\nimage ready", result
        answer(h, "image received")
        return
    img, text = messages[0]["content"]
    assert base64.b64decode(img["image_url"].split(",")[1]) == PNG
    assert text["text"] == "look"
    call(h, "tny display 'test sample.png'")


def read(fd, token):
    deadline = time.monotonic() + 10
    data = bytearray()
    while time.monotonic() < deadline:
        if select.select([fd], [], [], 0.1)[0]:
            data.extend(os.read(fd, 65536))
            if token in data:
                assert not re.search(rb"\033\[(?:\?(47|1047|1049)[lh]|[23]J)", data)
                return data
    raise AssertionError((token, data[-250:]))


def packet(status, data=None):
    body = b"\033]5522;type=read:status=" + status
    if data is not None:
        body += (
            b":mime=" + base64.b64encode(b"image/png") + b";" + base64.b64encode(data)
        )
    return body + b"\033\\"


with service(fixture) as (root, env), contextlib.ExitStack() as stack:
    args = ["--fullscreen"]
    cwd = root
    if "--ssh" in sys.argv:
        env, target = stack.enter_context(loopback(env))
        cwd = root / "remote"
        cwd.mkdir()
        (root / "test sample.png").write_bytes(b"wrong host")
        args = ["--remote", target, "--remote-cwd", str(cwd)]
    (cwd / "test sample.png").write_bytes(PNG)
    master, slave = pty.openpty()
    try:
        mode = termios.tcgetattr(slave)
        with subprocess.Popen(
            [BIN, "--ephemeral", *args],
            stdin=slave,
            stdout=slave,
            stderr=slave,
            cwd=root,
            # Keep the PTY session alive for the final tcgetattr on Darwin.
            # Isolate signals without making the tested process its session leader.
            process_group=0,
            env=dict(env, TERM="xterm-kitty", KITTY_WINDOW_ID="1"),
        ) as proc:
            try:
                intro = read(master, b"@ files")
                if "--fullscreen" in args:
                    assert b"\033[?1000h\033[?1006h" in intro
                    # The visible cursor sits on the wide character, not a painted copy.
                    os.write(master, "a界\033[D".encode())
                    seen = b""
                    while "a界".encode() not in seen or not seen.endswith(
                        b"\033[5G\033[?25h\033[?7h\033[?2026l"
                    ):
                        seen += read(master, b"\033[?2026l")
                    assert b"\033[7m" not in seen
                    os.write(master, b"\x15\033[102:70;5:1u\033[102:70;5:3u")
                    read(master, b"\033[?1000l\033[?1006l")
                    os.write(master, b"\033[27;5;102~")
                    read(master, b"\033[?1000h\033[?1006h")
                assert b"\033]11;?" in intro and b"\033[?2031h" in intro
                os.write(master, b"\033]11;rgb:ffff/ffff/ffff\033\\")
                read(master, b"38;2;69;88;107m")
                os.write(master, b"\033[?997;1n")
                read(master, b"\033]11;?")
                os.write(master, b"\033]11;rgb:11/17/22\007")
                read(master, b"38;2;146;161;178m")
                # A delayed clipboard reply must never attach to a replacement session.
                os.write(master, b"\033[118;5u")
                read(master, b"5522;type=read;")
                os.write(master, b"/new\r")
                read(master, b"New conversation")
                os.write(master, packet(b"OK") + packet(b"DATA", PNG) + packet(b"DONE"))
                os.write(master, b"\033[118;5u")
                request = read(master, b"5522;type=read;")
                assert b"image/png" not in request and b"\033_Ga=T" not in request
                mime = re.search(rb"5522;type=read;([a-zA-Z0-9+/=]+)", request)[1]
                assert b"image/png" in base64.b64decode(mime)
                os.write(
                    master,
                    packet(b"OK")
                    + packet(b"DATA", PNG[:13])
                    + packet(b"DATA", PNG[13:])
                    + packet(b"DONE"),
                )
                reply = read(master, b"image/png")
                chunks = re.findall(
                    rb"\033_G((?:a=T,t=d,f=100,q=2,c=\d+,r=\d+,)?m=[01]);([a-zA-Z0-9+/=]+)\033\\",
                    reply,
                )
                assert chunks and chunks[0][0].startswith(b"a=T")
                assert chunks[-1][0].endswith(b"m=0")
                assert all(len(chunk) <= 4096 for _, chunk in chunks)
                assert base64.b64decode(
                    b"".join(chunk for _, chunk in chunks)
                ).startswith(b"\x89PNG")
                os.write(master, b"\033[Olook\r")
                ready = read(master, b"\033]99;")
                assert b"image received" in ready
                assert b"\033_Ga=T,t=d,f=100" in ready and b"image ready" in ready
                assert (
                    b"answer ready"
                    in base64.b64decode(
                        re.search(rb"\033\]99;[^;]+;([a-zA-Z0-9+/=]+)", ready)[1]
                    ).lower()
                )
                if "--fullscreen" in args:
                    os.write(master, b"\033[I/help\r")
                    read(master, b"pgup/pgdn scroll")
                    os.write(master, b"\033[5~")
                    read(master, b"scrollback")
                    proc.terminate()
                else:
                    os.write(master, b"\033[I\x04")
                restored = read(master, b"\033[?2004l")
                assert b"\033[?1004l" in restored and b"\033[?2031l" in restored
                if "--fullscreen" in args:
                    assert b"\033[?1000l\033[?1006l" in restored
                assert proc.wait(timeout=5) == 0
                # An interactive shell must see its original mode immediately.
                after = termios.tcgetattr(slave)
                assert mode == after, (mode, after)
                os.write(master, b"back")
                assert not select.select([slave], [], [], 0.02)[0]
                os.write(master, b"\r")
                assert select.select([slave], [], [], 2)[0]
                assert os.read(slave, 64) == b"back\n"
                assert mode == termios.tcgetattr(slave)
            finally:
                if proc.poll() is None:
                    proc.kill()
    finally:
        os.close(master)
        os.close(slave)
    print(
        "ok  Kitty keyboard, theme switching, OSC 5522 clipboard, rendered PNG, focus notifications and terminal restore"
    )
