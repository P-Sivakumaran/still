#!/bin/sh
# The Instagram bridge passes its tests, and the binary has no way to mark read, show typing, or accept a request.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/nets.sh"
(cd "$root/bridges/pipe" && go vet ./...)
(cd "$root/bridges/instagram" && go vet ./... && go test -count=1 ./...)
"$root/scripts/build-bridge.sh"
symbols=$(go tool nm "$root/client/target/debug/still-instagram$EXE")
echo "$symbols" | grep -q 'instameow.(\*Client).Connect' || { echo "symbol table is missing, so this proves nothing"; exit 1; }
if echo "$symbols" | grep -E 'instameow\.\(\*Client\)\.(MarkRead[A-Za-z]*|SetTyping|AcceptMessageRequest|DeleteThread|LeaveGroup|SetUserBlocked)$'; then
  echo "the bridge can do more than read and write messages"; exit 1
fi
if (cd "$root/bridges/whatsapp" && go list -deps . | grep mautrix-meta); then
  echo "AGPL code is in the WhatsApp bridge"; exit 1
fi
echo "instagram build verification passed"
