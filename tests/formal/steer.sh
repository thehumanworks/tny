#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cargo run --locked --quiet -p tny-kernel --example waiting > "$dir/RustWaiting.tla"
cp tests/formal/Steer.tla "$dir/"
cd "$dir"
# check DESIGN SPECIFICATION INVARIANT|PROPERTY NAMES [WITNESS]
check() {
    printf 'SPECIFICATION %s\nCHECK_DEADLOCK FALSE\nCONSTANT Design = "%s"\n%s %s\n' \
        "$2" "$1" "$3" "$4" > Steer.cfg
    tlc -cleanup -workers 1 Steer > log 2>&1 || {
        case "$3" in
            INVARIANT) reason="Invariant ${5-} is violated" ;;
            *) reason="Temporal properties were violated" ;;
        esac
        if [ -z "${5-}" ] || ! grep -q "$reason" log; then
            cat log
            exit 1
        fi
        echo "Witness against $5 ($1)"
        return
    }
    test -z "${5-}"
    grep -E 'No error has been found|distinct states found' log
}
check Join Spec INVARIANT "Conserved Answered Redirected Separate Paired Ordered NothingLeft"
check Join Endless PROPERTY SteeringArrives
check Join Spec INVARIANT NeverJoined NeverJoined
check Join Spec PROPERTY AllArrive
# Queued work waits for a turn that never ends. Steering does not.
check Join Endless PROPERTY AllArrive AllArrive
# Taking steering with the results lets a controller answer without it.
check Eager Spec INVARIANT Answered Answered
# A stopped turn that still accepts steering takes the redirect with it.
check Open Spec INVARIANT Redirected Redirected
# A turn that owns its steering loses what arrives after its last request.
check Owned Spec INVARIANT Conserved Conserved
