#!/bin/bash
# The Windows download installs, links in its sandbox, hides what it saves, and removes itself.
# It deletes every still account on the PC, so it runs only on GitHub's.
set -euo pipefail
if [ "${GITHUB_ACTIONS:-}" != true ]; then
  echo "this deletes still's messages from the PC it runs on. GitHub runs it" >&2
  exit 1
fi
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/nets.sh"
local=$(cygpath -u "$LOCALAPPDATA")
programs="$local/Programs/still"
data="$local/still"
work=$(mktemp -d)
fail() { echo "$1" >&2; exit 1; }
ps() { powershell -NoProfile -ExecutionPolicy Bypass "$@"; }

(cd "$root/client/target/release" && sha256sum -c still-windows-x64.zip.sha256)
ps -Command "Expand-Archive '$(cygpath -w "$root/client/target/release/still-windows-x64.zip")' '$(cygpath -w "$work")'"
ps -File "$(cygpath -w "$work/install.ps1")"
sleep 5
[ -n "$(ps -Command "Get-Process still-app -ErrorAction SilentlyContinue")" ] || fail "still did not open after installing"
ps -Command "Stop-Process -Name still-app -Force"
menu=$(cygpath -u "$(ps -Command "[Environment]::GetFolderPath('Programs')" | tr -d '\r')")
[ -f "$menu/still.lnk" ] || fail "still is not in the Start menu"

# A code is what a phone would scan. Nobody scans these, and they end by themselves.
for net in $NETS; do
  case $net in instagram | messenger) says="Sign in to the window" ;; *) says="48;2;255;255;255m" ;; esac
  began=$SECONDS
  timeout 200 "$programs/still.exe" "--$net" link < /dev/null > "$work/$net.txt" 2>&1 &
  reader=$!
  for _ in $(seq 190); do
    if grep -q "$says" "$work/$net.txt" || ! kill -0 $reader 2>/dev/null; then break; fi
    sleep 1
  done
  took=$((SECONDS - began))
  grep -q "$says" "$work/$net.txt" || { cut -c1-200 "$work/$net.txt" | head -20; fail "$net did not get as far as linking"; }
  ps -Command "Get-Process | Where-Object { \$_.Path -like '$(cygpath -w "$programs")\\*' } | Stop-Process -Force -ErrorAction SilentlyContinue" || true
  wait $reader || true
  sleep 1
  [ -z "$(ps -Command "Get-Process still-$net,simplex-chat -ErrorAction SilentlyContinue")" ] || fail "the $net bridge stayed open without still"
  if head -c 15 "$data/$net/session.db" | grep -q 'SQLite format 3'; then fail "$net's login is not encrypted"; fi
  echo "$net got as far as linking, inside its sandbox, in $((took))s"
done
if head -c 15 "$data/messages.db" | grep -q 'SQLite format 3'; then fail "messages are not encrypted"; fi
for file in "$data"/simplex/chat_*.db; do
  if head -c 15 "$file" | grep -q 'SQLite format 3'; then fail "$file is not encrypted"; fi
done

ps -File "$(cygpath -w "$programs/install.ps1")" -Remove -Messages
[ ! -e "$programs" ] && [ ! -e "$data" ] && [ ! -e "$menu/still.lnk" ] || fail "something of still is left"
if cmdkey //list | grep -q 'still\.'; then fail "a key is left"; fi
rm -rf "$work"
echo "windows verification passed"
