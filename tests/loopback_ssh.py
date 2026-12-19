"""An unprivileged, key-only OpenSSH server for end-to-end terminal checks."""

import contextlib
import os
import pathlib
import pwd
import shlex
import shutil
import socket
import subprocess
import tempfile
import time


@contextlib.contextmanager
def loopback(env, addr="127.0.0.1"):
    # StrictModes checks the ancestors of AuthorizedKeysFile up to the
    # login home. A shared /tmp fails that check even for a private subdir.
    account = pwd.getpwuid(os.getuid())
    with tempfile.TemporaryDirectory(prefix=".tny-ssh-", dir=account.pw_dir) as td:
        root = pathlib.Path(td)
        with socket.socket(socket.AF_INET6 if ":" in addr else socket.AF_INET) as sock:
            sock.bind((addr, 0))
            port = sock.getsockname()[1]
        # Use only the temporary keys, host file and configuration on both sides.
        minimal = {"PATH": env["PATH"], "HOME": td, "LANG": "C"}
        for key in ("host", "client"):
            subprocess.run(
                ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", root / key],
                check=True,
                env=minimal,
            )
        user = account.pw_name
        server = root / "server.conf"
        server.write_text(
            f"""ListenAddress {addr}
Port {port}
PidFile "{root}/pid"
HostKey "{root}/host"
AuthorizedKeysFile "{root}/client.pub"
StrictModes yes
AllowUsers {user}
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
DisableForwarding yes
LogLevel ERROR
PermitUserRC no
SetEnv PATH={env["PATH"]}
"""
        )
        host = (root / "host.pub").read_text().split()
        (root / "known").write_text(f"[{addr}]:{port} {host[0]} {host[1]}\n")
        config = root / "client.conf"
        config.write_text(
            f"""Host *
    IdentityFile "{root}/client"
    IdentitiesOnly yes
    IdentityAgent none
    UserKnownHostsFile "{root}/known"
    GlobalKnownHostsFile /dev/null
    StrictHostKeyChecking yes
    BatchMode yes
    ConnectTimeout 5
"""
        )
        ssh = shutil.which("ssh", path=env["PATH"])
        wrapper = root / "ssh"
        wrapper.write_text(
            f'#!/bin/sh\nexec {shlex.quote(ssh)} -F {shlex.quote(str(config))} "$@"\n'
        )
        wrapper.chmod(0o700)
        sshd = shutil.which("sshd", path=env["PATH"])
        if not sshd:
            raise RuntimeError("sshd missing · run in nix develop")
        with subprocess.Popen([sshd, "-D", "-e", "-f", server], env=minimal) as daemon:
            literal = f"[{addr}]" if ":" in addr else addr
            client = dict(env, PATH=f"{root}:{env['PATH']}")
            try:
                for _ in range(250):
                    if daemon.poll() is not None:
                        raise RuntimeError("sshd failed to start")
                    if (root / "pid").exists():
                        break
                    time.sleep(0.02)
                else:
                    raise RuntimeError("sshd did not become ready")
                yield client, f"{user}@{literal}:{port}"
            finally:
                daemon.terminate()
