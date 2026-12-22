# The bridges still builds and ships, one per network. Sourced by the other scripts.
# Adding a network means adding it here and as a Net in client/src/whatsapp.rs.
NETS="whatsapp instagram messenger signal simplex"
# To leave some out while working on something else: STILL_WITHOUT="signal simplex"
for net in ${STILL_WITHOUT:-}; do NETS=$(echo " $NETS " | sed "s/ $net / /"); done
# Programs end in .exe on Windows, where these scripts run in Git's shell.
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) EXE=.exe ;;
  *) EXE= ;;
esac
