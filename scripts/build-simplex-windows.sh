#!/bin/bash
# The part of build-simplex.sh that needs MSYS2. It follows what SimpleX does for its own Windows build.
set -euo pipefail
src=$(cygpath -u "$1")
work=$(cygpath -u "$2")
bin=$(cygpath -u "$3")
ghcup=$(cygpath -u "$4")
openssl_tag=openssl-3.5.9
openssl_commit=45e844fa2a14ec92d146bd8f5778ac130b6625fb
pacman -S --noconfirm --needed git perl make mingw-w64-ucrt-x86_64-toolchain
for tool in "ghc 9.6.3" "cabal 3.10.2.0"; do
  # shellcheck disable=SC2086
  "$ghcup" install $tool
done
ghc=$(cygpath -u "$("$ghcup" whereis ghc 9.6.3 | tr -d '\r')")
cabal=$(cygpath -u "$("$ghcup" whereis cabal 3.10.2.0 | tr -d '\r')")
PATH="$(dirname "$ghc"):$(dirname "$cabal"):$PATH"
export PATH
export CABAL_DIR
CABAL_DIR=$(cygpath -w "$work/cabal")

ssl="$work/openssl"
if [ ! -f "$ssl/BUILT" ]; then
  rm -rf "$ssl"
  git clone -q --depth 1 -b "$openssl_tag" https://github.com/openssl/openssl.git "$ssl"
  if [ "$(git -C "$ssl" rev-parse HEAD)" != "$openssl_commit" ]; then
    echo "OpenSSL's $openssl_tag is not the commit it was" >&2
    exit 1
  fi
  (cd "$ssl" && ./Configure mingw64 no-tests no-docs no-apps && make -j"$(nproc)")
  touch "$ssl/BUILT"
fi

cd "$src"
where=$(cygpath -w "$ssl")
cat > cabal.project.local <<END
ignore-project: False
package direct-sqlcipher
    flags: +openssl
    extra-include-dirs: $where\\include
    extra-lib-dirs: $where
END
# Windows has no unix package. SimpleX's own build takes it out the same way.
sed -i 's/, unix /--, unix /' simplex-chat.cabal
echo "still: compiling simplex-chat"
# Not in here, because it would fetch the sources, and cabal cannot delete those again on Windows.
(cd "$work" && "$cabal" update)
rm -rf dist-newstyle/src
"$cabal" build -j exe:simplex-chat
# Asking cabal where it is would make it fetch the sources again.
cp "$(find dist-newstyle/build -name simplex-chat.exe -type f | head -n 1)" "$bin/simplex-chat.exe"
strip "$bin/simplex-chat.exe"
# It loads OpenSSL from beside it. Everything else it needs comes with Windows.
cp "$ssl/libcrypto-3-x64.dll" "$bin/"
strip --strip-unneeded "$bin/libcrypto-3-x64.dll"
if objdump -p "$bin"/* | sed -n 's/.*DLL Name: //p' | grep -v -i -E '^(api-ms-win-.*|libcrypto-3-x64)\.dll$' | while read -r name; do
  [ -f "$(cygpath -S)/$name" ] || echo "$name"
done | sort -u | grep .; then
  echo "simplex-chat needs these, and they are not part of Windows" >&2
  exit 1
fi
