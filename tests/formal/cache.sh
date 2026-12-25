#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
TNY_CACHE_TLA="$dir/RustCache.tla" cargo test --locked --quiet -p tny cache_observations
TNY_ROUTES_TLA="$dir/Routes.tla" node tests/signin.mjs "$1"
cp tests/formal/Cache.tla "$dir/"
cd "$dir"
printf 'INIT Init\nNEXT Next\nINVARIANTS Routing Policy Replay Counts Display\n' > Cache.cfg
tlc -cleanup -workers 1 Cache > log 2>&1 || {
    cat log
    exit 1
}
grep 'No error has been found' log
grep 'distinct states found' log
