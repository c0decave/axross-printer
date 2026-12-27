#!/bin/sh
# Conformance against CUPS' ippeveprinter (a test tool, not shipped): start it on a
# loopback port, ask it for its attributes, print a PDF and a PWG Raster document,
# and check that what it received is what we sent.
#
# usage: scripts/ci/ippeve.sh path/to/axross-printer
#
# What ippeveprinter does that this script depends on (CUPS 2.4, Ubuntu 24.04):
#   * it advertises the formats given with -f (without it the list depends on the
#     build, so the test names them: a PDF printer and a raster printer);
#   * -c COMMAND is run for each job with the job FILE as its argument (not on
#     stdin); -k keeps the job files in the spool directory (-d), named
#     JOBID-NAME.EXT;
#   * -r off: no DNS-SD (a runner has no Avahi); -n localhost: the name it listens on
#     and puts in its printer URI (an address as the name has no IPv6 twin and it ends);
#   * -vvv: what it logs about each request.
# When a step fails, the logs are turned into annotations (scripts/ci/annotate.py)
# so the failure can be read from the check run without the job's log.
set -eu
BIN=${1:?path to axross-printer}
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PORT=${IPPEVE_PORT:-8631}
WORK=$(mktemp -d)
LOGS="$WORK/logs"
SPOOL="$WORK/spool"
mkdir -p "$LOGS" "$SPOOL"
: > "$LOGS/client.log"
PID=
STEP="start"
export AXROSS_PRINTER_CONFIG_DIR="$WORK/cfg" XDG_STATE_HOME="$WORK/state" HOME="$WORK" SPOOL

finish() {
    rc=$?
    if [ -n "$PID" ]; then kill "$PID" 2>/dev/null || true; fi
    if [ "$rc" -ne 0 ]; then
        echo "$STEP (exit $rc)" > "$LOGS/step.txt"
        { echo "spool:"; ls -l "$SPOOL"; } > "$LOGS/spool.txt" 2>&1 || true
        echo "::group::ippeve logs"
        for f in printer.log client.log ipptool.log spool.txt info.txt; do
            [ -s "$LOGS/$f" ] && { echo "--- $f"; tail -n 60 "$LOGS/$f"; }
        done
        echo "::endgroup::"
        PYTHON=$(command -v python3 || command -v python || true)
        [ -n "$PYTHON" ] && "$PYTHON" -I "$HERE/annotate.py" ippeve "$LOGS" || true
    fi
    rm -rf "$WORK"
    exit "$rc"
}
trap finish EXIT

step() {
    STEP=$1
    echo "== $1"
}

# run axross-printer, keep what it printed for the annotations
client() {
    echo "\$ axross-printer $*" >> "$LOGS/client.log"
    set +e
    "$BIN" "$@" > "$WORK/out.tmp" 2>&1
    crc=$?
    set -e
    cat "$WORK/out.tmp"
    cat "$WORK/out.tmp" >> "$LOGS/client.log"
    return $crc
}

PYTHON=$(command -v python3 || command -v python)

step "write the print command (it saves the job file it is given)"
cat > "$WORK/save.sh" <<'SH'
#!/bin/sh
# ippeveprinter passes the job file as $1; a command that reads stdin is a fallback
if [ -n "${1:-}" ] && [ -f "$1" ]; then
    cp "$1" "$SPOOL/received.$$"
else
    cat > "$SPOOL/received.$$"
fi
SH
chmod +x "$WORK/save.sh"

step "start ippeveprinter on 127.0.0.1:$PORT"
ippeveprinter --version > "$LOGS/printer.log" 2>&1 || true
# ippeveprinter makes an IPv4 and an IPv6 listener for the host name it is given: with
# -n 127.0.0.1 there is no IPv6 address for that name and it ends ("Unable to create
# IPv6 listener"). -n localhost has both (::1 and 127.0.0.1); make sure the runner's
# loopback has IPv6, and without -n as the second try.
sudo -n sysctl -w net.ipv6.conf.lo.disable_ipv6=0 >> "$LOGS/printer.log" 2>&1 || true
listening() {
    "$PYTHON" -c "import socket; socket.create_connection(('127.0.0.1', $PORT), 1).close()" 2>/dev/null
}
PID=
for NAMEARG in "-n localhost" ""; do
    echo "== ippeveprinter ${NAMEARG:-without -n}" >> "$LOGS/printer.log"
    # shellcheck disable=SC2086
    ippeveprinter -p "$PORT" $NAMEARG -d "$SPOOL" -c "$WORK/save.sh" -k -r off -vvv \
        -f application/pdf,image/pwg-raster,image/urf,image/jpeg "axross-test" >> "$LOGS/printer.log" 2>&1 &
    PID=$!
    i=0
    while [ "$i" -lt 20 ]; do
        kill -0 "$PID" 2>/dev/null || break
        listening && break
        i=$((i + 1))
        sleep 0.5
    done
    if kill -0 "$PID" 2>/dev/null && listening; then
        break
    fi
    kill "$PID" 2>/dev/null || true
    PID=
done
if [ -z "$PID" ]; then
    echo "ippeveprinter did not start (see its log)"
    exit 1
fi

step "what the printer reports (ipptool, for the log only)"
ipptool -tv "ipp://127.0.0.1:$PORT/ipp/print" get-printer-attributes.test > "$LOGS/ipptool.log" 2>&1 || true

step "add the printer and read its attributes"
client add t "ipp://127.0.0.1:$PORT/ipp/print" --allow-plain-ipp
client info -P t | tee "$LOGS/info.txt"
grep -q "application/pdf" "$LOGS/info.txt"

step "make a PDF"
"$PYTHON" - "$WORK/a.pdf" <<'PY'
import sys
content = b"BT /F1 24 Tf 72 700 Td (axross-printer ippeve) Tj ET"
objs = [
    b"<</Type/Catalog/Pages 2 0 R>>",
    b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
    b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>",
    b"<</Length %d>>\nstream\n%s\nendstream" % (len(content), content),
    b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
]
out = bytearray(b"%PDF-1.4\n")
offs = []
for n, o in enumerate(objs, 1):
    offs.append(len(out))
    out += b"%d 0 obj\n" % n + o + b"\nendobj\n"
xref = len(out)
out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)
for o in offs:
    out += b"%010d 00000 n \n" % o
out += b"trailer\n<</Root 1 0 R/Size %d>>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, xref)
open(sys.argv[1], "wb").write(out)
PY

step "print the PDF as it is (the printer takes PDF)"
client print "$WORK/a.pdf" -P t --wait

step "print it again as PWG Raster (our renderer and encoder)"
client print "$WORK/a.pdf" -P t --format pwg --dpi 150 --wait

step "wait for both job files"
i=0
while [ "$i" -lt 30 ]; do
    pdfs=0
    pwgs=0
    for f in "$SPOOL"/*; do
        [ -f "$f" ] || continue
        if cmp -s "$WORK/a.pdf" "$f"; then pdfs=$((pdfs + 1)); fi
        if [ "$(head -c 4 "$f" 2>/dev/null)" = "RaS2" ]; then pwgs=$((pwgs + 1)); fi
    done
    if [ "$pdfs" -ge 1 ] && [ "$pwgs" -ge 1 ]; then break; fi
    i=$((i + 1))
    sleep 0.5
done
ls -l "$SPOOL"
step "the PDF the printer received is byte for byte ours ($pdfs file) and the raster is PWG ($pwgs file)"
[ "$pdfs" -ge 1 ]
[ "$pwgs" -ge 1 ]
step "done"
echo "ippeveprinter received our jobs"
