#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
TNY_JOBS_TLA="$dir/RustJobs.tla" cargo test --locked --quiet -p tny job_transitions \
    > "$dir/cargo.log" 2>&1 || { cat "$dir/cargo.log"; exit 1; }
test -s "$dir/RustJobs.tla"
cp tests/formal/Jobs.tla "$dir/"
cd "$dir"
# check DESIGN BASE UPGRADE INVARIANT|PROPERTY NAMES [WITNESS]
check() {
    printf 'SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\nCONSTANTS Design = "%s"\nBase = "%s"\nUpgrade = %s\n%s %s\n' \
        "$1" "$2" "$3" "$4" "$5" > Jobs.cfg
    tlc -cleanup -workers 1 Jobs > log 2>&1 || {
        case "$4" in
            INVARIANT) reason="Invariant ${6-} is violated" ;;
            *) reason="Temporal properties were violated" ;;
        esac
        if [ -z "${6-}" ] || ! grep -q "$reason" log; then
            cat log
            exit 1
        fi
        echo "Witness against $6 ($1, $2)"
        return
    }
    test -z "${6-}"
    grep -E 'No error has been found|distinct states found' log
}
for base in Same Chain; do
    check Guard "$base" FALSE INVARIANT "Conforms Resolvable Whole"
    check Guard "$base" TRUE INVARIANT "Conforms Whole"
    check Guard "$base" TRUE PROPERTY Untangles
    # Without a guard, another job can overwrite a file that recovery needs.
    check None "$base" FALSE INVARIANT Resolvable Resolvable
done
# Refusing every other job also refuses the revert that would release them.
check Strict Same TRUE PROPERTY Untangles Untangles
