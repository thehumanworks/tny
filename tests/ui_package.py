"""Audit, extract, test and dry-run exactly one tny-ui archive. Never upload it."""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.request
from pathlib import Path, PurePosixPath

import tomllib

ROOT = Path(__file__).resolve().parents[1]
REPORT = ROOT / ".cache/ui/package"
TARGET = ROOT / ".cache/ui/package-target"
NAME = "tny-ui"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"][
    "version"
]
STEM = f"{NAME}-{VERSION}"


def require(ok, detail):
    if not ok:
        raise ValueError(detail)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def verify_dry_run_archives(copies, expected):
    require(isinstance(copies, dict) and copies, "No dry-run archives found")
    for name, checksum in copies.items():
        path = PurePosixPath(name)
        require(
            path.parts[:1] == ("package",)
            and ".." not in path.parts
            and path.as_posix() == name
            and path.suffix == ".crate"
            and checksum == expected,
            f"Invalid dry-run archive or digest: {name}",
        )


def dry_run(run, flags, root, archive, expected):
    # Cargo may leave only intermediate copies under package/tmp-*.
    # A fresh target prevents an earlier package from satisfying this gate.
    target = root / "dry-run"
    target.mkdir()
    run("cargo", "publish", "--dry-run", *flags, target=target)
    require(digest(archive) == expected, "Inspected archive changed during dry run")
    copies = {}
    for copy in sorted((target / "package").rglob("*.crate")):
        require(
            copy.is_file() and not copy.is_symlink() and not copy.samefile(archive),
            "Expected a new dry-run archive",
        )
        copies[copy.relative_to(target).as_posix()] = digest(copy)
    verify_dry_run_archives(copies, expected)
    return copies


def environment(folder):
    # Use the existing public registry cache, with no credential/config files
    # and no inherited provider or registry tokens.
    home = folder / "home"
    cargo = home / ".cargo"
    cargo.mkdir(parents=True)
    cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    if (cache / "registry").is_dir():
        (cargo / "registry").symlink_to(cache / "registry", target_is_directory=True)
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(home),
        "LANG": "C.UTF-8",
        "CARGO_HOME": str(cargo),
        "CARGO_TARGET_DIR": str(TARGET),
        "CARGO_BUILD_JOBS": os.environ.get("CARGO_BUILD_JOBS", "3"),
        "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
        "PYTHONDONTWRITEBYTECODE": "1",
    }
    for name in (
        "SSL_CERT_FILE",
        "NIX_SSL_CERT_FILE",
        "CARGO_HTTP_CAINFO",
        "TMPDIR",
        "http_proxy",
        "https_proxy",
        "no_proxy",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "NIX_CC",
        "NIX_BINTOOLS",
        "NIX_CFLAGS_COMPILE",
        "NIX_LDFLAGS",
        "NIX_HARDENING_ENABLE",
        "NIX_ENFORCE_PURITY",
        "NIX_DONT_SET_RPATH",
        "NIX_DONT_SET_RPATH_FOR_BUILD",
    ):
        if name in os.environ:
            env[name] = os.environ[name]
    return env


def registered():
    req = urllib.request.Request(
        "https://crates.io/api/v1/crates/tny-ui",
        headers={
            "User-Agent": "tny-ui local packaging check (https://github.com/thehumanworks/tny)"
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as response:
            data = json.load(response)
    except urllib.error.HTTPError as error:
        if error.code != 404 or b"does not exist" not in error.read(2048):
            raise
        return "No crate listed at check time. Name and permission to publish remain unconfirmed."
    versions = [v["num"] for v in data["versions"]]
    require(VERSION not in versions, "This crate version already exists.")
    return "Name already registered. Verify ownership before any publication."


def files(archive, folder, listed):
    expected = {
        "Cargo.toml",
        "Cargo.toml.orig",
        "Cargo.lock",
        "README.md",
        "BRIDGE.md",
        "LICENSE",
    }
    for stem in ["src", "examples", "tests"]:
        for path in (ROOT / "crates/ui" / stem).rglob("*"):
            if not path.is_file():
                continue
            relative = path.relative_to(ROOT / "crates/ui").as_posix()
            require(
                path.suffix in (".rs", ".json", ".txt", ".png", ".md")
                or relative in {"src/install/pi.ts", "src/install/inline.wasm.gz"},
                f"Unexpected input {relative}",
            )
            expected.add(relative)
    expected_with_git = expected | {".cargo_vcs_info.json"}
    require(
        listed in (expected, expected_with_git),
        f"Unexpected package files {listed ^ expected}",
    )
    with tarfile.open(archive, mode="r:gz") as tar:
        actual = set()
        for member in tar:
            path = PurePosixPath(member.name)
            require(
                member.isfile()
                and not path.is_absolute()
                and path.parts[0] == STEM
                and ".." not in path.parts,
                f"Invalid archive entry {member.name}",
            )
            name = path.relative_to(STEM).as_posix()
            require(
                name in listed and name not in actual,
                f"Unexpected or repeated file {name}",
            )
            actual.add(name)
            destination = folder / path
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(tar.extractfile(member).read())
    require(actual == listed, "Archive differs from cargo package --list")
    crate = folder / STEM
    for item in actual - {"Cargo.lock", "Cargo.toml", ".cargo_vcs_info.json"}:
        source = ROOT / "crates/ui" / item
        if item == "LICENSE":
            source = ROOT / "LICENSE"
        if item == "Cargo.toml.orig":
            source = ROOT / "crates/ui/Cargo.toml"
        require(
            digest(source) == digest(crate / item),
            f"File changed during packaging: {item}",
        )
    manifest = tomllib.loads((crate / "Cargo.toml").read_text())
    package = manifest["package"]
    require(
        package["name"] == NAME and package["version"] == VERSION,
        "Incorrect package identity",
    )
    require(
        package.get("publish") == ["crates-io"],
        "Use the crates.io-only publication scope.",
    )
    require(
        package["license-file"] == "LICENSE" and package["readme"] == "README.md",
        "Incomplete metadata",
    )
    require(
        not {"tny", "tny-kernel"}.intersection(manifest["dependencies"]),
        "Unexpected Tiny dependency",
    )
    require(
        all(
            not isinstance(dep, dict) or "path" not in dep
            for dep in manifest["dependencies"].values()
        ),
        "A workspace path escaped into the package.",
    )
    return crate


def main():
    REPORT.mkdir(parents=True, exist_ok=True)
    report = REPORT / "receipt.json"
    report.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(prefix="tny-package-") as work:
        root = Path(work)
        env = environment(root)

        def run(*cmd, cwd=ROOT, capture=False, target=None):
            print("+", *cmd, flush=True)
            return subprocess.run(
                cmd,
                cwd=cwd,
                env=env if target is None else {**env, "CARGO_TARGET_DIR": str(target)},
                text=True,
                stdout=subprocess.PIPE if capture else None,
                check=True,
            ).stdout

        status = registered()
        print("crates.io", status, flush=True)
        flags = ["--locked", "--allow-dirty", "--registry", "crates-io", "-p", NAME]
        listed = set(
            run("cargo", "package", *flags, "--list", capture=True).splitlines()
        )
        (REPORT / "files.txt").write_text("\n".join(sorted(listed)) + "\n")
        run("cargo", "package", *flags)
        archive = TARGET / "package" / f"{STEM}.crate"
        before = digest(archive)
        crate = files(archive, root, listed)
        print(f"Inspected {len(listed)} files, SHA-256 {before}", flush=True)
        for features in [[], ["--no-default-features"]]:
            run("cargo", "test", "--frozen", *features, cwd=crate)
        prefix = root / "install"
        prefix.mkdir()
        run(
            "cargo",
            "install",
            "--offline",
            "--locked",
            "--path",
            ".",
            "--root",
            prefix,
            "--target-dir",
            TARGET,
            cwd=crate,
        )
        cli = prefix / "bin" / NAME
        require(
            run(cli, "--version", cwd=root, capture=True).strip()
            == f"{NAME} {VERSION}",
            "Installed version mismatch",
        )
        run(
            cli,
            "check",
            *sorted((crate / "examples/documents").glob("*.tny.md")),
            cwd=root,
        )
        run(
            sys.executable,
            "-B",
            ROOT / "tests/ui_consumer.py",
            crate,
            cli,
            crate / "Cargo.lock",
            cwd=root,
        )
        for script in ["ui_bridge", "ui_view", "ui_mcp", "ui_replay"]:
            run(sys.executable, "-B", ROOT / f"tests/{script}.py", cli, cwd=root)
        copies = dry_run(run, flags, root, archive, before)
        artifact = REPORT / archive.name
        shutil.copy2(archive, artifact)
        require(digest(artifact) == before, "Archive copy changed")
        value = {
            "archive": archive.name,
            "sha256": before,
            "files": len(listed),
            "bytes": artifact.stat().st_size,
            "version": VERSION,
            "registry": status,
            "installation": "isolated local prefix",
            "published": False,
            "dry_run": "passed",
            "dry_run_archives": copies,
            "cli_sha256": digest(cli),
        }
        report.write_text(json.dumps(value, indent=2) + "\n")
        print(json.dumps(value), flush=True)


if __name__ == "__main__":
    main()
