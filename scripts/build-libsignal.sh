#!/bin/sh
# Builds libsignal from the commit mautrix-signal is pinned to. Nothing is downloaded prebuilt.
# The result is cached under client/target, which is not committed.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
cache="$root/client/target/libsignal"
commit=10415b1cce9e96880e6c0161d0380ec133790efc
src="$cache/src"
. "$root/scripts/nets.sh"
# Go links C with MinGW on Windows, so the library has to be built for that too.
target=
[ -z "$EXE" ] || target=x86_64-pc-windows-gnu
out="$cache/libsignal_ffi.a"
stdcxx="$cache/libstdc++.a"
if [ -f "$cache/COMMIT" ] && [ "$(cat "$cache/COMMIT")" = "$commit" ] && [ -f "$out" ] && { [ -n "$EXE" ] || [ -f "$stdcxx" ]; }; then
  exit 0
fi
mkdir -p "$cache"
if [ ! -d "$src/.git" ]; then
  git clone --filter=blob:none --no-checkout https://github.com/signalapp/libsignal.git "$src"
fi
if [ "$(git -C "$src" rev-parse HEAD)" != "$commit" ]; then
  git -C "$src" fetch --depth 1 origin "$commit"
  git -C "$src" checkout --detach FETCH_HEAD
fi
export CARGO_TARGET_DIR="$cache/cargo"
export RUSTC_WRAPPER=""
if [ -n "$target" ]; then
  export CMAKE_GENERATOR=Ninja
  (cd "$src" && rustup target add "$target" && cargo build -p libsignal-ffi --release --target "$target")
  cp "$cache/cargo/$target/release/libsignal_ffi.a" "$out"
  # The Go binding asks for libdl, which Windows has no use for.
  "$(dirname "$(command -v gcc)")/ar" cr "$cache/libdl.a"
  printf '%s\n' "$commit" > "$cache/COMMIT"
  echo "built $out"
  exit 0
fi
export RUSTFLAGS="-Ctarget-feature=-crt-static"
(cd "$src" && cargo build -p libsignal-ffi --release)
cp "$cache/cargo/release/libsignal_ffi.a" "$out"
# The Go binding asks for libstdc++, which macOS does not ship. This archive
# satisfies the name. The real C++ runtime is libc++, passed at link time.
printf '%s\n' 'void __still_libstdcxx_placeholder(void) {}' | clang -c -x c -o "$cache/placeholder.o" -
libtool -static -o "$stdcxx" "$cache/placeholder.o"
rm -f "$cache/placeholder.o"
printf '%s\n' "$commit" > "$cache/COMMIT"
echo "built $out"
