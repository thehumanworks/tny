#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
# The generator also fails when the layout's states don't close. Show TLC's
# trace for that first.
generated=0
TNY_SCREEN_TLA="$dir/RustScreen.tla" cargo test --locked --quiet -p tny screen_transitions \
    > "$dir/cargo.log" 2>&1 || generated=$?
test -s "$dir/RustScreen.tla" || { cat "$dir/cargo.log"; exit 1; }
cp tests/formal/Screen.tla "$dir/"
cd "$dir"
check() {
    printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANT Layout = "%s"\nINVARIANTS %s\n' "$1" "$2" > Screen.cfg
    tlc -cleanup -workers 1 Screen > log 2>&1 || {
        if [ -z "$3" ] || ! grep -q "Invariant $3 is violated" log; then cat log; exit 1; fi
        echo "Witness against $3 ($1)"
        return
    }
    test -z "$3"
    grep -E 'No error has been found|distinct states found' log
}
check Flow "InputVisible BlockWhole ExactlyOnce Tight NoBlankScreen" ""
check Flow NeverPushed NeverPushed
# The 1.1.0 layout: a resize leaves blank rows on screen and the intro in history.
check Pinned NoBlankScreen NoBlankScreen
if [ "$generated" -ne 0 ]; then cat cargo.log; exit 1; fi
