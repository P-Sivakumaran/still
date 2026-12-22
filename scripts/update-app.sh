#!/bin/sh
# Builds this checkout and replaces ~/Applications/Still.app, then opens it. On Windows, it installs what it built.
# From the app, pass --detach so the rebuild survives the running copy quitting.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/nets.sh"
if [ -n "$EXE" ]; then
  "$root/scripts/build-windows.sh"
  exec powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$root/client/target/release/still-windows-x64/install.ps1")"
fi
dest="$HOME/Applications/Still.app"
log="$HOME/Library/Logs/still-update.log"
# An app opened from Finder has a short PATH, without the build tools.
PATH="$PATH:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/local/go/bin"
export PATH

if [ "$(uname)" != "Darwin" ]; then
  echo "update is for the Mac app" >&2
  exit 1
fi

mkdir -p "$(dirname "$log")"

if [ "${1:-}" = "--detach" ]; then
  nohup "$0" --apply >>"$log" 2>&1 &
  exit 0
fi

# Every step that can fail says so itself, because "if apply" turns set -e off in here.
apply() {
  echo "=== $(date) ==="
  "$root/scripts/build-app.sh" || return 1
  mkdir -p "$HOME/Applications" || return 1
  rm -rf "$dest.new" || return 1
  ditto "$root/client/target/release/Still.app" "$dest.new" || return 1
  codesign --verify --strict --deep "$dest.new" || return 1
  # The new copy is complete. Quit the one that is open, then put it in place.
  # The app says which copy it is. From inside the app, pgrep finds no still at all.
  if [ -n "$app" ]; then
    echo "quitting the copy that asked: $app"
    kill "$app" 2>/dev/null || true
    i=0
    while kill -0 "$app" 2>/dev/null && [ "$i" -lt 40 ]; do
      i=$((i + 1))
      sleep 0.25
    done
    kill -9 "$app" 2>/dev/null || true
  elif pgrep -x still >/dev/null 2>&1; then
    killall still || true
    i=0
    while pgrep -x still >/dev/null 2>&1 && [ "$i" -lt 40 ]; do
      i=$((i + 1))
      sleep 0.25
    done
    killall -9 still 2>/dev/null || true
  fi
  rm -rf "$dest" || return 1
  mv "$dest.new" "$dest" || return 1
  open "$dest" || return 1
  echo "opened $dest"
}

# --apply may name the process id of the app that asked.
app=""
if [ "${1:-}" = "--apply" ] && [ -n "${2:-}" ]; then
  case "$2" in
    *[!0-9]*) echo "not a process id: $2" >&2; exit 1 ;;
  esac
  app="$2"
fi

if [ "${1:-}" = "--apply" ]; then
  if apply >>"$log" 2>&1; then
    exit 0
  fi
  osascript -e 'display notification "Update failed. You still have the old version." with title "still"' || true
  exit 1
fi

set -o pipefail
apply 2>&1 | tee -a "$log"
