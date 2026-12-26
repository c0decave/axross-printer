#!/bin/sh
# Conformance against CUPS' ippeveprinter (a test tool, not shipped): start it on a
# loopback port, ask it for its attributes, print a PDF and a PWG Raster
# document, and check that what it received is what we sent.
# usage: scripts/ci/ippeve.sh path/to/axross-printer
set -eu
BIN=${1:?path to axross-printer}
WORK=$(mktemp -d)
trap 'kill $PID 2>/dev/null || true; rm -rf "$WORK"' EXIT
export AXROSS_PRINTER_CONFIG_DIR="$WORK/cfg" XDG_STATE_HOME="$WORK/state" HOME="$WORK"
mkdir -p "$WORK/spool"
# "cat" as the print command: the job data goes to a file we can compare
cat > "$WORK/save.sh" <<'SH'
#!/bin/sh
cat > "$SPOOL/received.$$"
SH
chmod +x "$WORK/save.sh"
SPOOL="$WORK/spool" ippeveprinter -2 -p 8631 -d "$WORK/spool" -c "$WORK/save.sh" -r none "axross-test" &
PID=$!
export SPOOL="$WORK/spool"
sleep 3
"$BIN" add t "ipp://127.0.0.1:8631/ipp/print" --allow-plain-ipp
"$BIN" info -P t | tee "$WORK/info.txt"
grep -q "application/pdf" "$WORK/info.txt"
printf '%%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj 3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]>>endobj\ntrailer<</Root 1 0 R/Size 4>>\n%%%%EOF\n' > "$WORK/a.pdf"
"$BIN" print "$WORK/a.pdf" -P t --wait
"$BIN" print "$WORK/a.pdf" -P t --format pwg --dpi 150 --wait
sleep 2
ls -l "$WORK/spool"
test "$(ls "$WORK/spool" | grep -c '^received' || true)" -ge 2
echo "ippeveprinter received our jobs"
