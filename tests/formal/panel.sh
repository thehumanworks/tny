#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

check() {
    module="$1"
    cargo run --locked --quiet -p tny-ui --example "$2" > "$dir/Rust$module.tla"
    cp "tests/formal/$module.tla" "$dir/"
    printf 'SPECIFICATION Spec\nINVARIANTS %s\n' "$3" > "$dir/$module.cfg"
    echo "Checking $module"
    (cd "$dir" && tlc -cleanup -workers 1 "$module") > "$dir/log" 2>&1 || {
        cat "$dir/log"
        exit 1
    }
    grep -E 'No error has been found|distinct states found' "$dir/log"
}

check Panel panel_transitions "Conforms OneAnswer NoClosedDrag"
check Live live_transitions "IdentityPreserved NoPhantomSelection"
