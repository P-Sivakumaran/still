#!/bin/sh
# Builds the bridges next to the still binary. Pass "release" for the release folder.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/client/target/${1:-debug}"
mkdir -p "$out"
. "$root/scripts/nets.sh"
# The Windows download is large, so what only a debugger reads stays out of it.
strip=
if [ -n "$EXE" ] && [ "${1:-}" = release ]; then strip="-s -w"; fi
for net in $NETS; do
  cd "$root/bridges/$net"
  # still/... modules are folders here, not downloads, so they alone have no checksum.
  if go mod verify 2>&1 | grep -v -e '^still/[a-z]* v0.0.0: missing ziphash' -e '^all modules verified$'; then
    echo "a downloaded module does not match its checksum"; exit 1
  fi
  if [ "$net" = signal ]; then
    # libsignal is C. The other bridges stay without cgo, and this env does not leak.
    (
      "$root/scripts/build-libsignal.sh"
      cache="$root/client/target/libsignal"
      export CGO_ENABLED=1
      export LIBRARY_PATH="$cache"
      if [ -n "$EXE" ]; then
        export CC=gcc
        export CGO_LDFLAGS="-L$(cygpath -m "$cache") -static -lws2_32 -lbcrypt -luserenv -lntdll -lcrypt32 -lsecur32 -lncrypt"
      else
        export CGO_LDFLAGS="-L$cache -lc++ -framework CoreFoundation -framework Security -framework SystemConfiguration"
      fi
      go build -mod=readonly -trimpath -ldflags="$strip" -o "$out/still-$net$EXE" .
    )
  else
    if [ "$net" = simplex ]; then
      "$root/scripts/build-simplex.sh"
      cp "$root/client/target/simplex/bin/simplex-chat$EXE" "$out/simplex-chat$EXE"
      if [ -n "$EXE" ]; then cp "$root/client/target/simplex/bin/libcrypto-3-x64.dll" "$out/"; fi
    fi
    CGO_ENABLED=0 go build -mod=readonly -trimpath -ldflags="$strip" -o "$out/still-$net$EXE" .
  fi
  echo "built $out/still-$net"
done
