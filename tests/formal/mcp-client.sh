#!/bin/sh
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
TNY_MCP_TLA="$dir/RustMcp.tla" cargo test --locked --quiet -p tny mcp_identity_observations
test -s "$dir/RustMcp.tla"
cp tests/formal/McpClient.tla "$dir/"
cd "$dir"
check() {
    printf 'SPECIFICATION Spec\nCONSTANT Design = "%s"\nINVARIANT %s\n' "$1" "$2" > McpClient.cfg
    if tlc -cleanup -workers 1 McpClient > log 2>&1; then
        test "$1" = actual
        grep -E 'No error has been found|distinct states found' log
    elif [ "$1" != actual ] && grep -q "Invariant $2 is violated" log; then
        echo "Counterexample for $1 violates $2"
    else
        cat log
        exit 1
    fi
}
check actual "Approved Permission Bound Current FreshAuth AtMostOnce"
check name Approved
check bypass Permission
check leak Bound
check reuse Current
check logout FreshAuth
check retry AtMostOnce
