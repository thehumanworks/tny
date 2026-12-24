#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cargo run --locked --quiet -p tny-kernel --example goal_transitions > "$dir/RustGoal.tla"
cp tests/formal/Goals.tla "$dir/"
cd "$dir"
check() {
    printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANT Replay = %s\nINVARIANTS Completion Order NoReplay Final Recoverable\n' "$1" > Goals.cfg
    tlc -cleanup -workers 1 Goals > log 2>&1
}
check FALSE || { cat log; exit 1; }
grep -E 'No error has been found|distinct states found' log
if check TRUE || ! grep -q 'Invariant NoReplay is violated' log; then
    cat log
    exit 1
fi
echo "Witness against replaying an interrupted goal"
