#!/usr/bin/env bash
# End-to-end test of the desktop mode's clipboard watcher on a display without a screen:
#   x11   Xvfb, copied with xclip (XFixes events)
#   sway  sway --headless, copied with wl-copy (wlr-data-control)
# Usage: scripts/clipboard-e2e.sh <haul binary> x11|sway
# Needs: xvfb xclip (x11), sway wl-clipboard (sway), curl, python3. Starts its own display and
# its own Haul on port 18500 in a temporary folder; never touches the user's desktop.
set -euo pipefail

HAUL=$(realpath "$1")
MODE=$2
WORK=$(mktemp -d)
export XDG_RUNTIME_DIR="$WORK/run"
mkdir -m 700 "$XDG_RUNTIME_DIR"
unset DISPLAY WAYLAND_DISPLAY
PIDS=()
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$WORK"
}
trap cleanup EXIT
fail() {
  echo "FAIL ($MODE): $*" >&2
  echo "--- Haul log:" >&2
  sed 's/\x1b\[[0-9;]*m//g' "$WORK/haul.log" >&2 || true
  exit 1
}

case $MODE in
  x11)
    Xvfb :87 -screen 0 1024x768x24 >"$WORK/display.log" 2>&1 &
    PIDS+=($!)
    export DISPLAY=:87
    for _ in $(seq 50); do [ -e /tmp/.X11-unix/X87 ] && break; sleep 0.1; done
    copy() { printf '%s' "$1" | xclip -selection clipboard -i; }
    VIA=x11
    ;;
  sway)
    printf 'xwayland disable\n' >"$WORK/sway.cfg"
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
      sway -c "$WORK/sway.cfg" >"$WORK/display.log" 2>&1 &
    PIDS+=($!)
    for _ in $(seq 50); do
      WAYLAND_DISPLAY=$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -name 'wayland-[0-9]' -printf '%f\n' | head -1)
      [ -n "$WAYLAND_DISPLAY" ] && break
      sleep 0.1
    done
    [ -n "$WAYLAND_DISPLAY" ] || { cat "$WORK/display.log" >&2; exit 1; }
    export WAYLAND_DISPLAY
    copy() { printf '%s' "$1" | wl-copy; }
    VIA=wayland
    ;;
  *) echo "usage: $0 <haul> x11|sway" >&2; exit 2 ;;
esac

# Copied before Haul starts: must not be taken
copy "https://rapidgator.net/file/before000000/before.rar"

DATA="$WORK/data"
HAUL_CONFIG_DIR="$DATA" HAUL_DONE_DIR="$WORK/done" HAUL_CNL_LISTEN=off HAUL_YTDLP_RELEASE=off \
  HAUL_BROWSER=/bin/true RUST_LOG=haul=trace "$HAUL" desktop --hidden --port 18500 >"$WORK/haul.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 100); do [ -s "$DATA/instance.json" ] && break; sleep 0.1; done
read -r PORT TOKEN < <(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["port"], d["token"])' "$DATA/instance.json")
API="http://127.0.0.1:$PORT/api"
curl -sf -c "$WORK/cookie" -H 'content-type: application/json' -d "{\"token\":\"$TOKEN\"}" "$API/auth/desktop" >/dev/null
api() { curl -sf -b "$WORK/cookie" "$@"; }

state=""
for _ in $(seq 50); do
  state=$(api "$API/settings" | python3 -c 'import json,sys; c=json.load(sys.stdin)["clipboard"]; print(c["state"], c.get("via",""))')
  [ "$state" != "starting " ] && break
  sleep 0.1
done
[ "$state" = "watching $VIA" ] || fail "watcher: $state"

collected() {
  api "$API/packages?view=collector" | python3 -c 'import json,sys
for p in json.load(sys.stdin):
    for d in p["downloads"]: print(p["source"], d["url"])'
}
wait_for() { # <count> of collected links
  for _ in $(seq 40); do [ "$(collected | wc -l)" -ge "$1" ] && return 0; sleep 0.1; done
  return 1
}

SECRET="Tr0ub4dor-e2e-geheim"
copy "$SECRET"
sleep 0.5
copy "Teil 1 https://rapidgator.net/file/aaaaaaaaaaaa/Film.part1.rar
Teil 2 https://rapidgator.net/file/bbbbbbbbbbbb/Film.part2.rar
Passwort: $SECRET, mehr unter https://example.org/x"
wait_for 2 || fail "the copied links did not arrive: $(collected)"
# The same link once more: known already
copy "https://rapidgator.net/file/aaaaaaaaaaaa/Film.part1.rar"
sleep 1
got=$(collected)
[ "$(echo "$got" | wc -l)" -eq 2 ] || fail "expected 2 links, got: $got"
echo "$got" | grep -qv '^clipboard ' && fail "source is not clipboard: $got"
echo "$got" | grep -q before.rar && fail "took what was copied before the start"

# Turned off: not taken
api -X PUT -H 'content-type: application/json' -d '{"enabled":false}' "$API/desktop/clipboard" >/dev/null
copy "https://rapidgator.net/file/cccccccccccc/off.rar"
sleep 1
collected | grep -q off.rar && fail "took a link while turned off"

# The text that was no link: neither in the log (traced at every level) nor in the database
grep -q "$SECRET" "$WORK/haul.log" && fail "the copied password is in the log"
cat "$DATA"/*.db* 2>/dev/null | grep -aq "$SECRET" && fail "the copied password is in the database"
grep -q "links added to the Linksammler" "$WORK/haul.log" || fail "no log line for the added links"

echo "ok ($MODE): copied links in the Linksammler, duplicates and other text left out"
