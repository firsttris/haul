#!/bin/sh
# A browser profile of its own for developing hoster plugins: starts a Chromium browser (Brave,
# Chrome, Chromium, Edge, Vivaldi; native, Flatpak or macOS) with a separate profile and remote
# debugging on 127.0.0.1 only. The user logs in to the hosters there; the agent's Playwright MCP
# (server `haul-browser` in .mcp.json) connects over CDP (http://127.0.0.1:<port>).
# Chrome no longer allows remote debugging of the everyday profile, hence a profile of its own.
#
#   scripts/browser-profile.sh start  [--browser brave] [--name haul] [--port 9225]
#   scripts/browser-profile.sh status [--port 9225]
#   scripts/browser-profile.sh detect          # list the browsers found
#   scripts/browser-profile.sh desktop [...]   # add a launcher to the app menu (Linux)
set -eu

cmd=${1:-start}
[ $# -gt 0 ] && shift
browser=""
name=haul
port=9225
while [ $# -gt 0 ]; do
  case $1 in
    --browser) browser=$2; shift 2 ;;
    --name) name=$2; shift 2 ;;
    --port) port=$2; shift 2 ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
done

# Known browsers: short name | native commands | Flatpak ID | profile folder under ~/.var/app/<ID>/config
known="brave|brave-browser brave|com.brave.Browser|BraveSoftware
chrome|google-chrome-stable google-chrome|com.google.Chrome|google-chrome
chromium|chromium chromium-browser|org.chromium.Chromium|chromium
edge|microsoft-edge-stable microsoft-edge|com.microsoft.Edge|microsoft-edge
vivaldi|vivaldi-stable vivaldi|com.vivaldi.Vivaldi|vivaldi"

mac_app() {
  case $1 in
    brave) echo "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser" ;;
    chrome) echo "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" ;;
    chromium) echo "/Applications/Chromium.app/Contents/MacOS/Chromium" ;;
    edge) echo "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge" ;;
    vivaldi) echo "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi" ;;
  esac
}

has_flatpak() { command -v flatpak >/dev/null 2>&1 && flatpak info "$1" >/dev/null 2>&1; }

# Sets kind (native|flatpak|mac), exe and profile for browser $1
resolve() {
  line=$(printf '%s\n' "$known" | grep "^$1|") || { echo "Unknown browser: $1" >&2; exit 2; }
  cmds=$(echo "$line" | cut -d'|' -f2)
  app=$(echo "$line" | cut -d'|' -f3)
  dir=$(echo "$line" | cut -d'|' -f4)
  mac=$(mac_app "$1")
  if [ -n "$mac" ] && [ -x "$mac" ]; then
    kind=mac; exe=$mac
    profile="$HOME/Library/Application Support/Haul/profiles/$1-$name"
    return 0
  fi
  for c in $cmds; do
    if command -v "$c" >/dev/null 2>&1; then
      kind=native; exe=$(command -v "$c")
      profile="${XDG_CONFIG_HOME:-$HOME/.config}/haul/profiles/$1-$name"
      return 0
    fi
  done
  if has_flatpak "$app"; then
    # The Flatpak sandbox may only write to its own folder
    kind=flatpak; exe=$app
    profile="$HOME/.var/app/$app/config/$dir/Haul-$name"
    return 0
  fi
  return 1
}

detect() {
  printf '%s\n' "$known" | cut -d'|' -f1 | while read -r b; do
    if resolve "$b" 2>/dev/null; then echo "$b ($kind: $exe)"; fi
  done
}

pick() {
  if [ -n "$browser" ]; then
    resolve "$browser" || { echo "$browser is not installed" >&2; exit 1; }
    return
  fi
  for b in brave chrome chromium edge vivaldi; do
    if resolve "$b" 2>/dev/null; then browser=$b; return; fi
  done
  echo "No Chromium browser found (Brave, Chrome, Chromium, Edge, Vivaldi)" >&2
  exit 1
}

alive() { curl -sf "http://127.0.0.1:$port/json/version" >/dev/null 2>&1; }

case $cmd in
  detect) detect ;;
  status)
    if alive; then
      curl -s "http://127.0.0.1:$port/json/version" | grep -E '"Browser"' || true
      echo "CDP: http://127.0.0.1:$port"
    else
      echo "No browser on port $port"; exit 1
    fi
    ;;
  start)
    if alive; then echo "Already running: http://127.0.0.1:$port"; exit 0; fi
    pick
    mkdir -p "$profile"
    set -- --remote-debugging-address=127.0.0.1 --remote-debugging-port="$port" \
      --user-data-dir="$profile" --no-first-run --no-default-browser-check \
      --class="haul-$name"
    case $kind in
      flatpak) setsid flatpak run --branch=stable "$exe" "$@" </dev/null >/dev/null 2>&1 & ;;
      *) setsid "$exe" "$@" </dev/null >/dev/null 2>&1 & ;;
    esac
    i=0
    while [ $i -lt 40 ]; do
      if alive; then
        echo "$browser with profile $profile"
        echo "CDP: http://127.0.0.1:$port"
        exit 0
      fi
      sleep 0.5; i=$((i + 1))
    done
    echo "The browser did not open port $port (is the same profile already running without it?)" >&2
    exit 1
    ;;
  desktop)
    pick
    script=$(cd "$(dirname "$0")" && pwd)/browser-profile.sh
    file="${XDG_DATA_HOME:-$HOME/.local/share}/applications/haul-$name.desktop"
    mkdir -p "$(dirname "$file")"
    cat >"$file" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Haul browser ($browser, $name)
Comment=Browser profile for developing Haul plugins (CDP port $port)
Exec=$script start --browser $browser --name $name --port $port
Icon=web-browser
StartupWMClass=haul-$name
Categories=Network;WebBrowser;
DESKTOP
    echo "$file"
    ;;
  *) echo "Unknown command: $cmd (start, status, detect, desktop)" >&2; exit 2 ;;
esac
