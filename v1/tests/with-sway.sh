#!/usr/bin/env bash
# Run a command on a private headless compositor with two independent seats.
set -euo pipefail
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK
cat >"$XDG_RUNTIME_DIR/config" <<'CONF'
xwayland disable
seat seat0 fallback true
seat seat1 fallback false
CONF
sway -c "$XDG_RUNTIME_DIR/config" >"$XDG_RUNTIME_DIR/sway.log" 2>&1 &
pid=$!
cleanup() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    rm -rf "$XDG_RUNTIME_DIR"
}
trap cleanup EXIT
for ((i=0; i<100; i++)); do
    for socket in "$XDG_RUNTIME_DIR"/wayland-*; do
        if [[ -S "$socket" ]] && compgen -G "$XDG_RUNTIME_DIR/sway-ipc.*.sock" >/dev/null; then
            export WAYLAND_DISPLAY="${socket##*/}"
            ipc=( "$XDG_RUNTIME_DIR"/sway-ipc.*.sock )
            export SWAYSOCK="${ipc[0]}"
            swaymsg -s "$SWAYSOCK" seat seat1 attach '*' >/dev/null
            "$@"
            exit
        fi
    done
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.05
done
cat "$XDG_RUNTIME_DIR/sway.log" >&2
exit 1
