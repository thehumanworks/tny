#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cargo run --locked --quiet -p tny-kernel --example goal_transitions > "$dir/RustGoal.tla"
cp tests/formal/Goals.tla "$dir/"
cd "$dir"
check() {
    printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANT Replay = %s\nCONSTANT Bypass = %s\nINVARIANTS Completion Order NoReplay NoOverlap Final Recoverable\n' "$1" "$2" > Goals.cfg
    tlc -cleanup -workers 1 Goals > log 2>&1
}
check FALSE FALSE || { cat log; exit 1; }
grep -E 'No error has been found|distinct states found' log
if check TRUE FALSE || ! grep -q 'Invariant NoReplay is violated' log; then
    cat log
    exit 1
fi
echo "Witness against replaying an interrupted goal"
if check FALSE TRUE || ! grep -q 'Invariant NoOverlap is violated' log; then
    cat log
    exit 1
fi
echo "Witness against dispatch while a surviving command is unresolved"
