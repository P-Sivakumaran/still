#!/bin/sh
# Builds the bridges next to the still binary. Pass "release" for the release folder.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/client/target/${1:-debug}"
mkdir -p "$out"
for net in whatsapp instagram messenger; do
  cd "$root/bridges/$net"
  # still/pipe and still/meta are folders here, not downloads, so they alone have no checksum.
  if go mod verify 2>&1 | grep -v -e '^still/pipe v0.0.0: missing ziphash' -e '^still/meta v0.0.0: missing ziphash' -e '^all modules verified$'; then
    echo "a downloaded module does not match its checksum"; exit 1
  fi
  CGO_ENABLED=0 go build -mod=readonly -trimpath -o "$out/still-$net" .
  echo "built $out/still-$net"
done
