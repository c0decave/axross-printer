#!/usr/bin/env bash
# Build axross-printer-gui's AppImage from a release binary.
#
# Usage: scripts/build_appimage.sh BINARY VERSION OUTDIR [TOOLS]
#   BINARY   target/release/axross-printer-gui (built on an old enough glibc: the release workflow
#            builds in AlmaLinux 9, glibc 2.34)
#   VERSION  0.1.0
#   OUTDIR   where axross-printer-gui-VERSION-x86_64.AppImage goes
#   TOOLS    where the pinned appimagetool and runtime are (fetched there, verified by SHA-256, by
#            scripts/fetch_appimagetool.sh)
#
# The AppDir holds the window, the desktop entry and the icon from the packaging folder, LICENSE and
# THIRD_PARTY_LICENSES.md (usr/share/doc). No library is bundled: the binary needs glibc 2.34 or later
# and opens X11 / Wayland and GL at run time from the system, as any desktop program.
# AppDirOnly=1 builds the AppDir alone (no download: for a local check).
set -euo pipefail

BINARY="${1:?usage: build_appimage.sh BINARY VERSION OUTDIR [TOOLS]}"
VERSION="${2:?version}"
OUTDIR="${3:?outdir}"
TOOLS="${4:-$OUTDIR/tools}"
HERE="$(cd -- "$(dirname -- "$0")/.." && pwd)"
PKG="$HERE/crates/axross-printer-gui/packaging"
ID=io.github.c0decave.axross-printer

APPDIR="$OUTDIR/axross-printer-gui.AppDir"
rm -rf -- "$APPDIR"
mkdir -p -- "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps"
install -m 0755 -- "$BINARY" "$APPDIR/usr/bin/axross-printer-gui"
install -m 0644 -- "$PKG/$ID.desktop" "$APPDIR/usr/share/applications/$ID.desktop"
install -m 0644 -- "$PKG/icons/hicolor/scalable/apps/$ID.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/$ID.svg"
# (the licences: the program's and those of what it is built from)
mkdir -p -- "$APPDIR/usr/share/doc/axross-printer"
install -m 0644 -- "$HERE/LICENSE" "$APPDIR/usr/share/doc/axross-printer/LICENSE"
install -m 0644 -- "$HERE/NOTICE" "$APPDIR/usr/share/doc/axross-printer/NOTICE"
install -m 0644 -- "$HERE/LICENSE-FONTS.txt" "$APPDIR/usr/share/doc/axross-printer/LICENSE-FONTS.txt"
install -m 0644 -- "$HERE/THIRD_PARTY_LICENSES.md" "$APPDIR/usr/share/doc/axross-printer/THIRD_PARTY_LICENSES.md"
# (appimagetool wants the entry and the icon at the AppDir's top as well)
cp -- "$APPDIR/usr/share/applications/$ID.desktop" "$APPDIR/$ID.desktop"
cp -- "$APPDIR/usr/share/icons/hicolor/scalable/apps/$ID.svg" "$APPDIR/$ID.svg"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/axross-printer-gui" "$@"
RUN
chmod 0755 -- "$APPDIR/AppRun"
echo ">>> AppDir: $APPDIR"
if [ "${AppDirOnly:-0}" = 1 ]; then
    exit 0
fi

"$HERE/scripts/fetch_appimagetool.sh" "$TOOLS/appimagetool-x86_64.AppImage"
"$HERE/scripts/fetch_appimagetool.sh" "$TOOLS/runtime-x86_64" --runtime
OUT="$OUTDIR/axross-printer-gui-$VERSION-x86_64.AppImage"
# (extracted, not mounted: no FUSE needed on the build machine)
( cd -- "$TOOLS" && rm -rf squashfs-root && ./appimagetool-x86_64.AppImage --appimage-extract >/dev/null )
ARCH=x86_64 "$TOOLS/squashfs-root/AppRun" --no-appstream \
    --runtime-file "$TOOLS/runtime-x86_64" "$APPDIR" "$OUT"
echo ">>> $OUT"
