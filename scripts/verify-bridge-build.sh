#!/bin/sh
# The bridge passes its tests, and the binary has no way to mark read, or appear online.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
(cd "$root/bridges/whatsapp" && go vet ./... && go test ./...)
"$root/scripts/build-bridge.sh"
symbols=$(go tool nm "$root/client/target/debug/still-whatsapp")
echo "$symbols" | grep -q 'whatsmeow.(\*Client).Connect' || { echo "symbol table is missing, so this proves nothing"; exit 1; }
if echo "$symbols" | grep -E 'whatsmeow\.\(\*Client\)\.(MarkRead|SendPresence|SendChatPresence|SetStatusMessage|JoinGroup[A-Za-z]*|RevokeMessage)$'; then
  echo "the bridge can mark read or appear online"; exit 1
fi
echo "bridge build verification passed"
