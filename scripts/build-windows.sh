#!/bin/sh
# Builds everything still needs on Windows into one folder and a zip of it. Run it in Git's shell.
# docs/building.md says what has to be installed first.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/nets.sh"
if [ -z "$EXE" ]; then
  echo "this builds the Windows app. scripts/build-app.sh builds the Mac's" >&2
  exit 1
fi
# Git comes with a Perl that cannot build OpenSSL. Strawberry's can.
for perl in /c/Strawberry/perl/bin "$HOME/scoop/apps/perl/current/perl/bin"; do
  if [ -x "$perl/perl.exe" ]; then PATH="$perl:$PATH"; fi
done
export PATH
(cd "$root/client" && cargo build --release --locked --features app)
"$root/scripts/build-bridge.sh" release
out="$root/client/target/release"
folder="$out/still-windows-x64"
rm -rf "$folder" "$folder.zip" "$folder.zip.sha256"
mkdir -p "$folder"
for name in still still-app $(for net in $NETS; do echo "still-$net"; done) simplex-chat; do
  cp "$out/$name.exe" "$folder/"
done
cp "$out/libcrypto-3-x64.dll" "$root/scripts/install.ps1" "$root/LICENSE" "$folder/"
powershell -NoProfile -Command "Compress-Archive '$(cygpath -w "$folder")\\*' '$(cygpath -w "$folder.zip")'"
# Installed from here, "update still" builds this checkout again. Installed from the zip, it downloads.
cygpath -w "$root" > "$folder/source.txt"
(cd "$out" && sha256sum still-windows-x64.zip | tr -d '*' > still-windows-x64.zip.sha256)
echo "built $folder.zip"
