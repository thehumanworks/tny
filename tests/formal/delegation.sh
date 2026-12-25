#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
TNY_JOB_TLA="$dir/RustJob.tla" cargo test --quiet --locked -p tny delegation_transitions
test -s "$dir/RustJob.tla"
cp tests/formal/Delegation.tla tests/formal/Recovery.tla "$dir/"
cd "$dir"

# Fault checks must fail on the named invariant, never on a tool error.
check() {
    printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANT Fault = "%s"\nINVARIANTS %s\n' \
        "$2" "$3" > "$1.cfg"
    if tlc -cleanup -workers 1 "$1" > log 2>&1; then
        if [ -n "$4" ]; then cat log; echo "Missing witness for $3 ($2)"; exit 1; fi
        grep -E 'No error has been found|distinct states found' log
    elif [ -n "$4" ] && grep -q "Invariant $3 is violated" log; then
        echo "Witness against $3 ($2)"
    else
        cat log
        exit 1
    fi
}
check Delegation None "CurrentOwner Tickets Final Recoverable" ""
check Delegation Stale CurrentOwner witness
check Delegation BusyRetry CurrentOwner witness
check Delegation None NoRetrySuccess witness
check Recovery None "NoClobber Preflight Fresh Complete Ordered Recoverable" ""
check Recovery NoPreflight Preflight witness
check Recovery NoRecheck NoClobber witness
check Recovery EarlyCommit Complete witness
check Recovery OneWay Recoverable witness
check Recovery None NoPartialRevert witness
