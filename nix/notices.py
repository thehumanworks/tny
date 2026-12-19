"""Collect each distinct dependency notice from the locked sources we built."""

import json
import pathlib
import sys
from collections import defaultdict

packages = json.load(sys.stdin)["packages"]
groups = defaultdict(list)
for package in packages:
    if not package["source"]:
        continue
    root = pathlib.Path(package["manifest_path"]).parent
    name = package["name"]
    release = f"{name} {package['version']} ({package['license'] or 'see notice'})"
    for file in sorted(root.iterdir()):
        if (
            file.name.lower().startswith(
                ("license", "licence", "copying", "notice", "copyright")
            )
            and file.is_file()
        ):
            groups[file.read_text(encoding="utf-8", errors="replace").strip()].append(
                release
            )
    if name == "lua-src":
        header = next(root.glob("lua-5.4.*/lua.h"))
        text = header.read_text()
        start = text.index("* Copyright (C) 1994-")
        groups[text[start : text.index("*****/", start)].rstrip("*\n")].append(
            header.parent.name
        )
    if name == "mlua-sys":
        parent = next(p for p in packages if p["name"] == "mlua")
        groups[
            pathlib.Path(parent["manifest_path"])
            .with_name("LICENSE")
            .read_text()
            .strip()
        ].append(release)
    if not any(release in names for names in groups.values()):
        print(release, package["repository"] or package["source"])

for text, releases in groups.items():
    print("\n", "=" * 72, "\n", sep="")
    print(*sorted(set(releases)), sep="\n")
    print("\n" + text)
