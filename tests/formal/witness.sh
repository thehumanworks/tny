#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
TNY_WITNESS_TLA="$dir/RustWitness.tla" cargo test --locked --quiet -p tny witness_transitions
test -s "$dir/RustWitness.tla"
cp tests/formal/Witness.tla "$dir/"
cd "$dir"
check() {
    printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANT Design = "%s"\nINVARIANT %s\nPROPERTY Settles\n' "$1" "$2" > Witness.cfg
    if tlc -cleanup -workers 1 Witness > log 2>&1; then
        test "$1" = actual
        grep -E 'No error has been found|distinct states found' log
    else
        if [ "$1" = actual ] || ! grep -q "Invariant $2 is violated" log; then
            cat log
            exit 1
        fi
        echo "Counterexample for $1 violates $2"
    fi
}
check actual "OneTree Reproduced NoRegression Baseline Complete Stable Bounded CleanStart"
check skip Reproduced
check pool OneTree
check trade NoRegression
check trust OneTree
check stale CleanStart
