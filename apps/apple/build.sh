#!/bin/bash
# Run from any directory. Prefer the Xcode SDK for Swift and the active
# Cargo toolchain for Rust (including a locked Nix shell on macOS).
set -euo pipefail
cd "$(dirname "$0")/../.."
apple=apps/apple
out="${CARGO_TARGET_DIR:-target}"
mode=${1:-mac}
case "$mode" in
    ios)
        # Separate arm64 device and simulator archives. Xcode selects one by SDK.
        cargo build --locked -p tny-apple --target-dir target \
            --target aarch64-apple-ios --target aarch64-apple-ios-sim
        xcodegen generate --spec "$apple/project.yml"
        exit 0
        ;;
    mac|test) ;;
    *) echo "usage: $0 [mac|test|ios]" >&2; exit 2 ;;
esac

if [[ -z "${TNY_BIN:-}" ]]; then
    cargo build --locked -p tny --bin tny
    TNY_BIN=$out/debug/tny
fi
cargo build --locked -p tny-apple
app="$out/Tiny.app"
bin="$app/Contents/MacOS"
mkdir -p "$bin"
cp "$apple/Info.plist" "$app/Contents/"
install -m755 "$TNY_BIN" "$bin/tny"
# Nix supplies a separate SDK for Rust. Swift needs its own matching SDK.
if [[ ${DEVELOPER_DIR:-} == /nix/store/* ]]; then unset DEVELOPER_DIR; fi
unset SDKROOT
export SDKROOT
SDKROOT=$(/usr/bin/xcrun --sdk macosx --show-sdk-path)
swift=(/usr/bin/xcrun --sdk macosx swiftc -swift-version 6 -parse-as-library
    -target "$(uname -m)-apple-macos14" -import-objc-header "$apple/Bridge.h"
    "$out/debug/libtny_apple.a")
"${swift[@]}" "$apple"/Sources/*.swift -o "$bin/Tiny"
codesign --force --sign - "$app"
codesign --verify --deep "$app"
echo "Built $app"
if [[ "$mode" == test ]]; then
    "${swift[@]}" "$apple"/Sources/{Reply,Conversation,LocalAgent,Controls,ReplyView}.swift \
        "$apple"/Tests/*.swift -o "$out/apple-tests"
    python3 -B tests/apple.py "$bin/tny" "$out/apple-tests"
fi
