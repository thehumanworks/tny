#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
TNY_DRAIN_TLA="$dir/RustDrain.tla" cargo test --locked --quiet -p tny-kernel drain_observations
TNY_INBOX_TLA="$dir/RustInbox.tla" cargo test --locked --quiet -p tny inbox_observations
TNY_SNAPSHOT_TLA="$dir/RustSnapshot.tla" cargo test --locked --quiet -p tny snapshot_observations
cp tests/formal/Drain.tla tests/formal/Inbox.tla tests/formal/Snapshot.tla "$dir/"
cd "$dir"

# Each model must pass and must reject the previous implementation for
# the specified reason. A syntax error or missing observation fails both.
check() {
    model=$1
    fault=$2
    witness=$3
    for enabled in FALSE TRUE; do
        printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANT %s = %s\n%s\n' \
            "$fault" "$enabled" "$4" > "$model.cfg"
        if tlc -cleanup -workers 1 "$model" > log 2>&1; then
            grep -E 'No error has been found|distinct states found' log
            if [ "$enabled" = TRUE ]; then
                echo "Missing counterexample for $model ($fault)" >&2
                exit 1
            fi
        elif [ "$enabled" = TRUE ] && grep -q "Invariant $witness is violated" log; then
            echo "Witness against $witness ($fault)"
        else
            cat log
            exit 1
        fi
    done
}

check Drain Stale Drained 'INVARIANTS Scope Drained
PROPERTY Terminates'
check Inbox Early Committed 'INVARIANTS Committed Ordered Complete'
check Snapshot Unlocked Consistent 'INVARIANTS Consistent Published'
