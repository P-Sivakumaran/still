#!/bin/sh
# The bridge passes its tests, marks read in one place only, and the binary has no way to appear online.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/nets.sh"
(cd "$root/bridges/whatsapp" && go vet ./... && go test ./...)
"$root/scripts/build-bridge.sh"
symbols=$(go tool nm "$root/client/target/debug/still-whatsapp$EXE")
echo "$symbols" | grep -q 'whatsmeow.(\*Client).Connect' || { echo "symbol table is missing, so this proves nothing"; exit 1; }
if echo "$symbols" | grep -E 'whatsmeow\.\(\*Client\)\.(SendPresence|SendChatPresence|SetStatusMessage|JoinGroup[A-Za-z]*|RevokeMessage)$'; then
  echo "the bridge can appear online"; exit 1
fi
# still asks for this only after the person turns it on. The Rust tests check that.
if [ "$(cat "$root"/bridges/whatsapp/*.go "$root"/bridges/pipe/*.go | grep -c '\.MarkRead(')" != 1 ]; then
  echo "the bridge marks read in more than one place"; exit 1
fi
echo "bridge build verification passed"
