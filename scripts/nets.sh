# The bridges still builds and ships, one per network. Sourced by the other scripts.
# Adding a network means adding it here and as a Net in client/src/whatsapp.rs.
NETS="whatsapp instagram messenger signal simplex"
# Programs end in .exe on Windows, where these scripts run in Git's shell.
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) EXE=.exe ;;
  *) EXE= ;;
esac
