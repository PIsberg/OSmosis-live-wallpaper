#!/usr/bin/env bash
# Smoke test of the Linux desktop host, with no real desktop: preview and wallpaper on a virtual X
# server with an EWMH window manager (Xvfb + openbox), and wallpaper on a headless wlroots
# compositor (sway), which speaks wlr-layer-shell. Screenshots go to OUT for a human to look at.
#
#   scripts/linux-desktop-smoke.sh [binary] [out-dir]
#
# Needs: xvfb openbox x11-utils xdotool wmctrl xterm xfonts-base imagemagick sway grim libgtk-layer-shell0
# and a D-Bus session (run it under dbus-run-session). Exits non-zero if any check fails.
set -u
BIN=${1:-target/release/osmosis}
OUT=${2:-/tmp/osmosis-smoke}
mkdir -p "$OUT"
fail=0
pass() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fail=1; }
check() { if eval "$2"; then pass "$1"; else bad "$1"; fi; }
# a screenshot that is more than a flat fill: the page rendered something
rendered() { [ "$(identify -format %k "$1" 2>/dev/null || echo 0)" -gt 50 ]; }

echo "== X11 (Xvfb + openbox)"
Xvfb :99 -screen 0 1600x900x24 >/dev/null 2>&1 &
XV=$!
export DISPLAY=:99
sleep 1
openbox >/dev/null 2>&1 &
OB=$!
sleep 1

"$BIN" preview --provider mock --duration 10 >"$OUT/preview.log" 2>&1 &
P=$!
sleep 8
import -window root "$OUT/x11-preview.png"
check "preview: window exists" "xdotool search --onlyvisible --name '^OSmosis$' >/dev/null"
check "preview: page rendered" "rendered '$OUT/x11-preview.png'"
wait $P
rc=$?
check "preview: exits 0 after --duration (rc=$rc)" "[ $rc -eq 0 ]"

"$BIN" wallpaper --provider mock --duration 24 >"$OUT/wallpaper.log" 2>&1 &
W=$!
sleep 8
# --onlyvisible: GTK also creates a hidden 10x10 client-leader window with the same name
WID=$(xdotool search --onlyvisible --name '^OSmosis$' | head -1)
check "wallpaper: window type is DESKTOP" "xprop -id '$WID' _NET_WM_WINDOW_TYPE | grep -q _NET_WM_WINDOW_TYPE_DESKTOP"
check "wallpaper: covers the screen" "xwininfo -id '$WID' | grep -q 'Width: 1600' && xwininfo -id '$WID' | grep -q 'Height: 900'"
import -window root "$OUT/x11-wallpaper.png"
check "wallpaper: page rendered" "rendered '$OUT/x11-wallpaper.png'"
xterm -title cover &
XT=$!
sleep 2
# xterm exits at once when it has no font (xfonts-base); without it the next checks mean nothing
check "wallpaper: covering xterm is up" "xdotool search --onlyvisible --name '^cover$' >/dev/null"
wmctrl -r cover -b add,maximized_vert,maximized_horz
sleep 3
check "wallpaper: a maximized window occludes" "grep -q 'desktop visibility: occluded' '$OUT/wallpaper.log'"
kill $XT
sleep 3
check "wallpaper: closing it shows the desktop again" "grep -q 'desktop visibility: visible' '$OUT/wallpaper.log'"
wait $W
rc=$?
check "wallpaper: exits 0 after --duration (rc=$rc)" "[ $rc -eq 0 ]"
kill $OB $XV 2>/dev/null
wait $OB $XV 2>/dev/null
unset DISPLAY

echo "== Wayland (headless sway)"
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
chmod 700 "$XDG_RUNTIME_DIR"
printf 'output HEADLESS-1 resolution 1600x900\n' >"$XDG_RUNTIME_DIR/sway.conf"
WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
    sway -c "$XDG_RUNTIME_DIR/sway.conf" >"$OUT/sway.log" 2>&1 &
SW=$!
sleep 3
WAYLAND_DISPLAY=$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* 2>/dev/null | grep -v lock | head -1)")
export WAYLAND_DISPLAY
check "sway: compositor is up" "[ -n '$WAYLAND_DISPLAY' ]"
"$BIN" wallpaper --provider mock --duration 14 >"$OUT/wayland.log" 2>&1 &
W=$!
sleep 10
grim "$OUT/wayland-wallpaper.png"
check "wayland: wlr-layer-shell background surface" "grep -q 'wlr-layer-shell background layer' '$OUT/wayland.log'"
check "wayland: page rendered" "rendered '$OUT/wayland-wallpaper.png'"
wait $W
rc=$?
check "wayland: exits 0 after --duration (rc=$rc)" "[ $rc -eq 0 ]"
kill $SW 2>/dev/null

exit $fail
