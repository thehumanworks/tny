#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
TNY_JOBS_TLA="$dir/RustJobs.tla" cargo test --locked --quiet -p tny job_transitions \
    > "$dir/cargo.log" 2>&1 || { cat "$dir/cargo.log"; exit 1; }
test -s "$dir/RustJobs.tla"
cp tests/formal/Jobs.tla "$dir/"
cd "$dir"
# check DESIGN BASE UPGRADE EDITS INVARIANT|PROPERTY NAMES [WITNESS]
check() {
    printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANTS Design = "%s"\nBase = "%s"\nUpgrade = %s\nEdits = %s\n%s %s\n' \
        "$1" "$2" "$3" "$4" "$5" "$6" > Jobs.cfg
    tlc -cleanup -workers 1 Jobs > log 2>&1 || {
        case "$5" in
            INVARIANT) reason="Invariant ${7-} is violated" ;;
            *) reason="Temporal properties were violated" ;;
        esac
        if [ -z "${7-}" ] || ! grep -q "$reason" log; then
            cat log
            exit 1
        fi
        echo "Witness against $7 ($1, $2)"
        return
    }
    test -z "${7-}"
    grep -E 'No error has been found|^[0-9]+ states generated' log
}
for base in Same Chain; do
    check Guard "$base" FALSE FALSE INVARIANT "Conforms Replaces Restores Resolvable Whole Unchanged Settles Tidy"
    check Guard "$base" FALSE TRUE INVARIANT "Conforms Replaces Restores Kept Stays Unchanged Settles Tidy"
    check Guard "$base" TRUE FALSE INVARIANT "Conforms Whole Tidy"
    check Guard "$base" TRUE FALSE PROPERTY Untangles
    # Without a look at what was swapped out, a command deletes a late edit.
    check Blind "$base" FALSE TRUE INVARIANT Kept Kept
    # So does one that takes every copy left by a crash for its own.
    check Careless "$base" FALSE TRUE INVARIANT Kept Kept
    # Stopping at a conflict without undoing leaves a job that cannot go on.
    check Stop "$base" FALSE TRUE INVARIANT Settles Settles
    # So does one that leaves an edit it cannot put back in the copy.
    check Leave "$base" FALSE TRUE INVARIANT Settles Settles
    # Without a guard, another job can overwrite a file that recovery needs.
    check None "$base" FALSE FALSE INVARIANT Resolvable Resolvable
done
# Refusing every other job also refuses the revert that would release them.
check Strict Same TRUE FALSE PROPERTY Untangles Untangles
