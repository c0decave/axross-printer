# Canonical copy: axross-shared ci-kit/clippy_annotate.py (consumers carry it byte-identical as scripts/kit/clippy_annotate.py; change it here).
"""Clippy's findings as GitHub annotations: `python clippy_annotate.py LOG`.

CI keeps the clippy step's output (`--message-format=short`, tee) and runs
this when the step fails, so a lint that only fires on one platform (cfg
code for Windows or macOS) can be read from the check run's annotations
alone - the job's log is not always at hand. Each distinct finding (file,
line, message) becomes an `::error` pointing at its file and line, at most
nine; the tenth names the rest. With no finding in the short format, the
log's first `error` lines become one annotation. Always exits 0: the step's
own status fails the job.

    cargo clippy --all-targets --locked --message-format=short -- -D warnings 2>&1 | tee target/clippy.log \\
        || { python3 -I scripts/kit/clippy_annotate.py target/clippy.log; exit 1; }
"""
import re
import sys

MAX_ERRORS = 9
SHORT = re.compile(r"^(?P<file>[^:\s][^:]*):(?P<line>\d+):(?P<col>\d+): (?P<level>error|warning)(?:\[[^\]]+\])?: (?P<msg>.*)$")


def escape(text):
    """A workflow command's message (%, CR, LF encoded)."""
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def escape_property(text):
    return escape(text).replace(":", "%3A").replace(",", "%2C")


def report(lines):
    seen = []
    other = []
    for raw in lines:
        line = raw.rstrip("\r\n")
        m = SHORT.match(line)
        if m:
            key = (m["file"], m["line"], m["msg"])
            if key not in seen:
                seen.append(key)
        elif line.startswith("error") and "aborting" not in line:
            other.append(line)
    out = []
    for file, line, msg in seen[:MAX_ERRORS]:
        out.append(f"::error file={escape_property(file.replace(chr(92), '/'))},line={line},title=clippy::{escape(msg[:900])}")
    if len(seen) > MAX_ERRORS:
        rest = "; ".join(f"{f}:{l}" for f, l, _ in seen[MAX_ERRORS:])[:900]
        out.append(f"::error title=clippy ({len(seen) - MAX_ERRORS} more)::{escape(rest)}")
    if not seen and other:
        out.append(f"::error title=clippy::{escape(chr(10).join(other[:8])[:900])}")
    return out


def main(path):
    with open(path, encoding="utf-8", errors="replace") as fh:
        for line in report(fh):
            print(line)
    return 0


if __name__ == "__main__":
    # (UTF-8 out on every runner: a Windows runner's code page cannot write
    # every message, and -I ignores PYTHONIOENCODING)
    for _stream in (sys.stdout, sys.stderr):
        if hasattr(_stream, "reconfigure"):
            _stream.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main(sys.argv[1]))
