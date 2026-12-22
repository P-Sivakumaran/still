#!/bin/sh
# Builds simplex-chat from the pinned stable commit. Nothing is downloaded prebuilt.
# simplex-chat.patch makes it take a database key, and a password for its socket, on stdin.
# The compiler and the result stay under client/target, which is not committed.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
cache="$root/client/target/simplex"
. "$root/scripts/nets.sh"
commit=67637ca92d2e171d705c81ae871e154016707f4e
# Paths get long in here, and Windows has a limit. STILL_SIMPLEX_WORK moves the work to a short one.
work="${STILL_SIMPLEX_WORK:-$cache}"
src="$work/src"
out="$cache/bin/simplex-chat$EXE"
patch="$root/scripts/simplex-chat.patch"
if [ -n "$EXE" ]; then sum=sha256sum; else sum="shasum -a 256"; fi
made="$commit $($sum "$patch" | cut -d " " -f 1)"
ghcup="$cache/.ghcup"
if [ -f "$cache/COMMIT" ] && [ "$(cat "$cache/COMMIT")" = "$made" ] && [ -x "$out" ]; then
  exit 0
fi
if [ -n "$EXE" ]; then
  msys="${MSYS2_ROOT:-/c/msys64}"
  ghcup=$(command -v ghcup || echo /c/ghcup/bin/ghcup)
  if [ ! -x "$msys/usr/bin/bash.exe" ] || ! "$ghcup" --version >/dev/null 2>&1; then
    echo "install MSYS2 (msys2.org) and GHCup (haskell.org/ghcup) first; SimpleX is written in Haskell" >&2
    exit 1
  fi
fi
# Homebrew is in /opt/homebrew on Apple silicon and in /usr/local on Intel.
openssl=$(PATH="/opt/homebrew/bin:/usr/local/bin:$PATH" brew --prefix openssl@3 2>/dev/null || true)
if [ -z "$EXE" ] && { [ -z "$openssl" ] || [ ! -d "$openssl/include" ]; }; then
  echo "brew install openssl@3 first; SimpleX will not build against LibreSSL" >&2
  exit 1
fi
mkdir -p "$cache" "$work"
free=$(df -k "$root" | awk 'NR==2 {print $4}')
if [ "$free" -lt 8000000 ]; then
  echo "need about 8 GB free to compile simplex-chat; $free KB free" >&2
  exit 1
fi
if [ ! -d "$src/.git" ]; then
  echo "still: cloning simplex-chat $commit"
  git clone -c core.autocrlf=false -c core.longpaths=true --filter=blob:none --no-checkout https://github.com/simplex-chat/simplex-chat.git "$src"
fi
if [ "$(git -C "$src" rev-parse HEAD 2>/dev/null || true)" != "$commit" ]; then
  git -C "$src" fetch --depth 1 origin "$commit"
  git -C "$src" checkout --detach FETCH_HEAD
fi
# Clean first, so a changed patch never lands on top of an old one.
git -C "$src" checkout --force "$commit" -- apps/simplex-chat
git -C "$src" apply "$patch"
if [ -n "$EXE" ]; then
  # MSYS2 has the C compiler and the tools OpenSSL is built with.
  mkdir -p "$cache/bin"
  MSYSTEM=UCRT64 CHERE_INVOKING=1 GHCUP="$(cygpath -w "$ghcup")" "$msys/usr/bin/bash.exe" -l "$(cygpath -m "$root/scripts/build-simplex-windows.sh")" "$(cygpath -m "$src")" "$(cygpath -m "$work")" "$(cygpath -m "$cache/bin")"
  [ -x "$out" ]
  printf '%s\n' "$made" > "$cache/COMMIT"
  echo "STILL_SIMPLEX_BUILD_OK $out"
  exit 0
fi
export GHCUP_INSTALL_BASE_PREFIX="$cache"
export PATH="$ghcup/bin:$PATH"
if [ ! -x "$ghcup/bin/ghcup" ]; then
  echo "still: installing ghcup"
  curl --proto '=https' --tlsv1.2 -fsSL https://get-ghcup.haskell.org -o "$cache/ghcup-install.sh"
  # MINIMAL installs ghcup only. Leaving ADJUST_BASHRC unset keeps the shell config alone.
  BOOTSTRAP_HASKELL_NONINTERACTIVE=1 \
  BOOTSTRAP_HASKELL_MINIMAL=1 \
  BOOTSTRAP_HASKELL_INSTALL_NO_STACK=1 \
    sh "$cache/ghcup-install.sh"
fi
if [ ! -x "$ghcup/bin/ghc" ] || ! "$ghcup/bin/ghc" --numeric-version | grep -q '^9.6.3$'; then
  echo "still: installing ghc 9.6.3"
  ghcup install ghc 9.6.3
  ghcup set ghc 9.6.3
fi
# SimpleX documents 3.10.1.0. Hackage no longer verifies with that release, so this is the oldest one that does.
if [ ! -x "$ghcup/bin/cabal" ] || ! "$ghcup/bin/cabal" --numeric-version | grep -q '^3\.10\.2\.0$'; then
  echo "still: installing cabal 3.10.2.0"
  ghcup install cabal 3.10.2.0
  ghcup set cabal 3.10.2.0
fi
export CABAL_DIR="$cache/cabal"
cd "$src"
cp scripts/cabal.project.local.mac cabal.project.local
sed -i '' "s|/opt/homebrew/opt/openssl@3.0|$openssl|g" cabal.project.local
echo "still: compiling simplex-chat"
cabal update
cabal install exe:simplex-chat --installdir="$cache/bin" --install-method=copy --overwrite-policy=always
[ -x "$out" ]
printf '%s\n' "$made" > "$cache/COMMIT"
echo "STILL_SIMPLEX_BUILD_OK $out"
