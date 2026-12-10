#!/bin/sh
# The Telegram bridge passes its tests, and the binary has no way to mark read, show typing, or say you are online.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
(cd "$root/bridges/telegram" && go vet ./... && go test -count=1 ./...)
"$root/scripts/build-bridge.sh"
symbols=$(go tool nm "$root/client/target/debug/still-telegram")
echo "$symbols" | grep -q 'tg.(\*Client).MessagesSendMessage' || { echo "symbol table is missing, so this proves nothing"; exit 1; }
# The client methods, and the request types, so a request sent another way is caught too.
banned='MessagesReadHistory|ChannelsReadHistory|MessagesReadMessageContents|ChannelsReadMessageContents|MessagesSetTyping|AccountUpdateStatus|MessagesReadMentions|MessagesReadReactions|MessagesSetEncryptedTyping|MessagesReadDiscussion|MessagesReadSavedHistory|MessagesReadEncryptedHistory|MessagesReadFeaturedStickers|StoriesReadStories|MessagesReadQuickReply'
if echo "$symbols" | grep -E "tg\.\(\*Client\)\.($banned)\$|tg\.\(\*($banned)Request\)\.Encode\$"; then
  echo "the bridge can do more than read and write messages"; exit 1
fi
echo "telegram build verification passed"
