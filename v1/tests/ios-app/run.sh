#!/usr/bin/env bash
# Build and launch a real UIKit application in an isolated simulator.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d)
device=""
cleanup() {
    if [[ -n "$device" ]]; then
        xcrun simctl shutdown "$device" >/dev/null 2>&1 || true
        xcrun simctl delete "$device" || true
    fi
    rm -r "$work"
}
trap cleanup EXIT
target=aarch64-apple-ios-sim
export IPHONEOS_DEPLOYMENT_TARGET=15.0
cargo build --target "$target" --target-dir "$work/build"
app="$work/SessionTest.app"
mkdir "$app"
cp Info.plist "$app/"
xcrun --sdk iphonesimulator clang -target arm64-apple-ios15.0-simulator \
    -isysroot "$(xcrun --sdk iphonesimulator --show-sdk-path)" -fobjc-arc -fblocks main.m \
    "$work/build/$target/debug/libios_session_test.a" -framework UIKit -framework Foundation \
    -framework CoreFoundation -o "$app/SessionTest"
codesign --force --sign - "$app"
pair=$(xcrun simctl list devices available -j | python3 -c '
import json, sys
groups = json.load(sys.stdin)["devices"]
for runtime in sorted((r for r in groups if ".iOS-" in r), key=lambda r: tuple(map(int, r.split(".iOS-")[1].split("-"))), reverse=True):
    for device in groups[runtime]:
        if device["name"].startswith("iPhone"):
            print(runtime, device["deviceTypeIdentifier"])
            sys.exit(0)
sys.exit("No installed iPhone Simulator runtime")')
read -r runtime model <<<"$pair"
device=$(xcrun simctl create "clipboard-rs contract" "$model" "$runtime")
xcrun simctl boot "$device"
xcrun simctl bootstatus "$device" -b
xcrun simctl install "$device" "$app"
bundle=org.clipboard-rs.session-test
data=$(xcrun simctl get_app_container "$device" "$bundle" data)
xcrun simctl launch "$device" "$bundle"
for ((i=0; i<90; i++)); do
    if [[ -f "$data/Documents/result" ]]; then
        if [[ -f "$data/Documents/contract.log" ]]; then cat "$data/Documents/contract.log"; fi
        result=$(cat "$data/Documents/result")
        echo "UIKit clipboard contract: $result"
        [[ "$result" == PASS ]]
        exit
    fi
    sleep 1
done
if [[ -f "$data/Documents/contract.log" ]]; then cat "$data/Documents/contract.log" >&2; fi
echo "UIKit test application did not finish" >&2
exit 1
