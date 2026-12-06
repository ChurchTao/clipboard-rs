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
launch=$(xcrun simctl launch "$device" "$bundle")
pid=${launch##* }
# The simulator app is a host process. Only signal this particular test executable.
[[ "$pid" =~ ^[0-9]+$ && "$(ps -p "$pid" -o comm=)" == *"/SessionTest.app/SessionTest" ]]
wait_marker() {
    local file=$1
    for ((i=0; i<90; i++)); do
        if [[ -f "$data/Documents/$file" ]]; then return; fi
        if [[ -f "$data/Documents/result" ]] || ! kill -0 "$pid" 2>/dev/null; then break; fi
        sleep 1
    done
    if [[ -f "$data/Documents/contract.log" ]]; then cat "$data/Documents/contract.log" >&2; fi
    echo "UIKit test did not produce $file" >&2
    return 1
}
wait_marker watching
xcrun --sdk macosx clang suspend-count.c -o "$work/suspend-count"
for cycle in 1 2; do
    xcrun simctl launch "$device" com.apple.Preferences
    wait_marker "background-$cycle"
    # Observe the OS suspend count first. Some simulator runtimes keep the
    # process runnable; in that case exercise a controlled stop and label it.
    mode=controlled
    for ((i=0; i<40; i++)); do
        count=$("$work/suspend-count" "$pid") || break
        if ((count > 0)); then mode=system; break; fi
        sleep .25
    done
    if [[ "$mode" == controlled ]]; then
        kill -STOP "$pid"
        for ((i=0; i<50; i++)); do
            [[ "$(ps -p "$pid" -o state=)" == *T* ]] && break
            sleep .1
        done
        [[ "$(ps -p "$pid" -o state=)" == *T* ]]
    fi
    echo "LIFECYCLE cycle=$cycle suspension=$mode"
    for value in first latest; do
        printf 'clipboard-rs-%s-%s' "$cycle" "$value" | xcrun simctl pbcopy "$device"
    done
    [[ ! -e "$data/Documents/observed-$cycle" ]]
    if [[ "$mode" == system ]]; then
        (( $("$work/suspend-count" "$pid") > 0 ))
    else
        kill -CONT "$pid"
    fi
    resumed=$(xcrun simctl launch "$device" "$bundle")
    [[ "${resumed##* }" == "$pid" ]]
    wait_marker "observed-$cycle"
done
wait_marker result
cat "$data/Documents/contract.log"
result=$(cat "$data/Documents/result")
echo "UIKit clipboard contract: $result"
[[ "$result" == PASS ]]
