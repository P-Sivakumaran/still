#!/bin/sh
# The SimpleX bridge answers its localhost socket, and its source does not mark chats read or send activity.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
(cd "$root/bridges/simplex" && CGO_ENABLED=0 go test -count=1 -timeout 120s .)
if grep -n -E -i -- 'mark-read|typing|presence' "$root/bridges/simplex/main.go" "$root/bridges/simplex/chat.go"; then
  echo "the bridge source marks chats read or sends activity"
  exit 1
fi
echo "simplex build verification passed"
