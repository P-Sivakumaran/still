#!/bin/sh
# A failed build leaves the installed app alone, and a good one replaces it. Everything here is pretend.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/scripts" "$tmp/bin" "$tmp/home/Applications/Still.app" "$tmp/client/target/release/Still.app"
cp "$root/scripts/update-app.sh" "$tmp/scripts/"
echo old > "$tmp/home/Applications/Still.app/copy"
echo new > "$tmp/client/target/release/Still.app/copy"
for name in killall open codesign osascript; do
  printf '#!/bin/sh\necho %s >> "%s/ran"\n' "$name" "$tmp" > "$tmp/bin/$name"
done
printf '#!/bin/sh\nexit 1\n' > "$tmp/bin/pgrep"
printf '#!/bin/sh\nexit 1\n' > "$tmp/scripts/build-app.sh"
chmod +x "$tmp"/bin/* "$tmp"/scripts/*
update() { HOME="$tmp/home" PATH="$tmp/bin:/usr/bin:/bin" "$tmp/scripts/update-app.sh" --apply; }
if update; then echo "a failed build was not reported"; exit 1; fi
[ "$(cat "$tmp/home/Applications/Still.app/copy")" = old ] || { echo "a failed build replaced the app"; exit 1; }
[ "$(cat "$tmp/ran")" = osascript ] || { echo "a failed build did more than say so"; exit 1; }
printf '#!/bin/sh\nexit 0\n' > "$tmp/scripts/build-app.sh"
update
[ "$(cat "$tmp/home/Applications/Still.app/copy")" = new ] || { echo "the new app is not in place"; exit 1; }
# The app names itself, because from inside it pgrep finds nothing.
sleep 60 &
stand_in=$!
HOME="$tmp/home" PATH="$tmp/bin:/usr/bin:/bin" "$tmp/scripts/update-app.sh" --apply "$stand_in"
if kill -0 "$stand_in" 2>/dev/null; then kill "$stand_in"; echo "the copy that asked stayed open"; exit 1; fi
if HOME="$tmp/home" PATH="$tmp/bin:/usr/bin:/bin" "$tmp/scripts/update-app.sh" --apply "1;rm" 2>/dev/null; then echo "a bad process id was used"; exit 1; fi
echo "update verification passed"
