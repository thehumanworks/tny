#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
python3 tests/formal/help.py "$1" > "$dir/RustHelp.tla"
cp tests/formal/Help.tla "$dir/"
cd "$dir"
printf 'INIT Init\nNEXT Next\nINVARIANTS EarlyExit RelevantUsage Navigation Scope\n' > Help.cfg
tlc -cleanup -workers 1 Help > log 2>&1 || {
    cat log
    exit 1
}
grep -E 'No error has been found|distinct states found' log
