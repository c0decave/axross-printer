#!/usr/bin/env bash
# Build axross-printer.app and a DMG holding it (and the licences).
#
# Usage: scripts/build_macos_app.sh GUI CLI VERSION OUTDIR THIRD_PARTY [NAME]
#   GUI          the macOS window (arm64, x86_64 or a universal one)
#   CLI          the macOS command line (put beside the window inside the .app: `axross-printer gui` finds it)
#   VERSION      0.1.0
#   OUTDIR       where axross-printer.app and NAME.dmg go
#   THIRD_PARTY  THIRD_PARTY_LICENSES.md made for macOS
#   NAME         the DMG's name (default axross-printer-VERSION-macos)
# APP_ONLY=1 builds the .app alone (no hdiutil: for a check on any system). The icon is the
# packaging folder's .icns.
set -euo pipefail

GUI="${1:?usage: build_macos_app.sh GUI CLI VERSION OUTDIR THIRD_PARTY [NAME]}"
CLI="${2:?cli}"
VERSION="${3:?version}"
OUTDIR="${4:?outdir}"
THIRD="${5:?third-party licences}"
NAME="${6:-axross-printer-$VERSION-macos}"
HERE="$(cd -- "$(dirname -- "$0")/.." && pwd)"
PKG="$HERE/crates/axross-printer-gui/packaging"
ID=io.github.c0decave.axross-printer

APP="$OUTDIR/axross-printer.app"
rm -rf -- "$APP"
mkdir -p -- "$APP/Contents/MacOS" "$APP/Contents/Resources"
install -m 0755 -- "$GUI" "$APP/Contents/MacOS/axross-printer-gui"
install -m 0755 -- "$CLI" "$APP/Contents/MacOS/axross-printer"
install -m 0644 -- "$HERE/LICENSE" "$APP/Contents/Resources/LICENSE"
install -m 0644 -- "$HERE/NOTICE" "$APP/Contents/Resources/NOTICE"
install -m 0644 -- "$HERE/LICENSE-FONTS.txt" "$APP/Contents/Resources/LICENSE-FONTS.txt"
install -m 0644 -- "$THIRD" "$APP/Contents/Resources/THIRD_PARTY_LICENSES.md"
install -m 0644 -- "$PKG/icons/$ID.icns" "$APP/Contents/Resources/axross-printer.icns"
sed -e "s/@VERSION@/$VERSION/g" -- "$PKG/macos/Info.plist" > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
echo ">>> $APP"
if [ "${APP_ONLY:-0}" = 1 ]; then
    exit 0
fi
STAGE="$(mktemp -d)"
cp -R -- "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
cp -- "$HERE/LICENSE" "$STAGE/LICENSE"
cp -- "$HERE/NOTICE" "$STAGE/NOTICE"
cp -- "$THIRD" "$STAGE/THIRD_PARTY_LICENSES.md"
hdiutil create -volname "axross-printer $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$OUTDIR/$NAME.dmg"
rm -rf -- "$STAGE"
echo ">>> $OUTDIR/$NAME.dmg"
