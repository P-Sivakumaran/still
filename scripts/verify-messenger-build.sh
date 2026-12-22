#!/bin/sh
# The Messenger bridge passes its tests, and does not mark read, show typing, accept requests, or go online for others.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/nets.sh"
(cd "$root/bridges/meta" && go vet ./... && go test -count=1 ./...)
(cd "$root/bridges/messenger" && go vet ./... && go test -race -count=1 ./...)
"$root/scripts/build-bridge.sh"
symbols=$(go tool nm "$root/client/target/debug/still-messenger$EXE")
echo "$symbols" | grep -q 'messagix.(\*Client).Connect' || { echo "symbol table is missing, so this proves nothing"; exit 1; }
if echo "$symbols" | grep -E 'socket\.\(\*(ThreadMarkReadTask|UpdatePresenceTask)\)|whatsmeow\.\(\*Client\)\.(MarkRead|SendPresence|SendChatPresence)$'; then
  echo "the bridge can mark read or show you online"; exit 1
fi
if grep -nE 'ThreadMarkReadTask|UpdatePresenceTask|ReportAppStateTask|SendPresence|MarkRead|SendChatPresence|AcceptMessageRequest|ToMeta' "$root"/bridges/messenger/*.go "$root"/bridges/meta/*.go; then
  echo "the bridge can do more than read and write messages"; exit 1
fi
if [ "$(grep -c 'RegisterE2EE(' "$root/bridges/messenger/main.go")" != 1 ]; then
  echo "a device is registered in more than one place"; exit 1
fi
if (cd "$root/bridges/whatsapp" && go list -deps . | grep -e mautrix-meta -e still/meta); then
  echo "AGPL code is in the WhatsApp bridge"; exit 1
fi
echo "messenger build verification passed"
