#!/bin/sh
# The Signal bridge passes its conversion tests, links libsignal built here, and cannot mark a chat read or show typing.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/nets.sh"
(cd "$root/bridges/signal" && CGO_ENABLED=0 go test -count=1 ./convert)
"$root/scripts/build-bridge.sh"
bin="$root/client/target/debug/still-signal$EXE"
symbols=$(go tool nm "$bin")
echo "$symbols" | grep -q 'signalmeow.PerformProvisioning' || { echo "symbol table is missing, so this proves nothing"; exit 1; }
if echo "$symbols" | grep -E 'signalmeow\.(ReadReceptMessageForTimestamps|TypingMessage)$'; then
  echo "the bridge can mark messages read or show typing"; exit 1
fi
if grep -R -n -E 'ReadReceptMessageForTimestamps|TypingMessage' "$root/bridges/signal" --include='*.go'; then
  echo "the bridge source calls read receipts or typing"; exit 1
fi
echo "signal build verification passed"
