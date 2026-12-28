#!/usr/bin/env bash
# Pack a release archive: both programs (the command line and the window) with the licence, the
# third-party licences and (Linux) the desktop entry, the icons and the AppStream data, in a folder
# of its own.
#
# Usage: scripts/pack_release.sh CLI GUI NAME OUTDIR THIRD_PARTY [linux]
#   CLI          the built command line (target/release/axross-printer)
#   GUI          the built window (target/release/axross-printer-gui)
#   NAME         the archive's name without .tar.gz (and its folder's)
#   OUTDIR       where NAME.tar.gz goes
#   THIRD_PARTY  THIRD_PARTY_LICENSES.md made for the binaries' target
#   linux        with the desktop entry, the icon, the metainfo and the man pages
set -euo pipefail

CLI="${1:?usage: pack_release.sh CLI GUI NAME OUTDIR THIRD_PARTY [linux]}"
GUI="${2:?gui}"
NAME="${3:?name}"
OUTDIR="${4:?outdir}"
THIRD="${5:?third-party licences}"
KIND="${6:-}"
HERE="$(cd -- "$(dirname -- "$0")/.." && pwd)"
PKG="$HERE/crates/axross-printer-gui/packaging"
ID=io.github.c0decave.axross-printer

STAGE="$(mktemp -d)"
trap 'rm -rf -- "$STAGE"' EXIT
DIR="$STAGE/$NAME"
mkdir -p -- "$DIR" "$OUTDIR"
install -m 0755 -- "$CLI" "$DIR/axross-printer"
install -m 0755 -- "$GUI" "$DIR/axross-printer-gui"
install -m 0644 -- "$HERE/LICENSE" "$DIR/LICENSE"
install -m 0644 -- "$HERE/NOTICE" "$DIR/NOTICE"
install -m 0644 -- "$HERE/LICENSE-FONTS.txt" "$DIR/LICENSE-FONTS.txt"
install -m 0644 -- "$THIRD" "$DIR/THIRD_PARTY_LICENSES.md"
install -m 0644 -- "$HERE/README.md" "$DIR/README.md"
install -m 0644 -- "$HERE/docs/README-full.md" "$DIR/README-full.md"
if [ "$KIND" = linux ]; then
    install -m 0644 -- "$PKG/$ID.desktop" "$DIR/$ID.desktop"
    install -m 0644 -- "$PKG/$ID.metainfo.xml" "$DIR/$ID.metainfo.xml"
    install -m 0644 -- "$PKG/icons/hicolor/scalable/apps/$ID.svg" "$DIR/$ID.svg"
    install -m 0644 -- "$HERE/packaging/linux/axross-printer.1" "$DIR/axross-printer.1"
    install -m 0644 -- "$HERE/packaging/linux/axross-printer-gui.1" "$DIR/axross-printer-gui.1"
fi
tar -C "$STAGE" -czf "$OUTDIR/$NAME.tar.gz" "$NAME"
echo ">>> $OUTDIR/$NAME.tar.gz"
tar -tzf "$OUTDIR/$NAME.tar.gz"
