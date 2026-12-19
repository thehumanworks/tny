#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cargo run --locked --quiet -p tny-kernel --example transitions > "$dir/RustEffect.tla"
cp tests/formal/Dispatch.tla "$dir/"
cd "$dir"
check() {
    printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANT Retry = %s\nINVARIANTS %s\n' "$1" "$2" > Dispatch.cfg
    tlc -cleanup -workers 1 Dispatch > log 2>&1 || {
        if [ -z "$3" ] || ! grep -q "Invariant $3 is violated" log; then cat log; exit 1; fi
        echo "Witness against $3 (retry=$1)"
        return
    }
    test -z "$3"
    grep -E 'No error has been found|distinct states found' log
}
check FALSE "AtMostOnce ValidReceipt NoReplay" ""
check TRUE AtMostOnce AtMostOnce
check FALSE UnknownNeverRan UnknownNeverRan
check FALSE UnknownAlreadyRan UnknownAlreadyRan
