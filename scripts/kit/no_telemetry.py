# Canonical copy: axross-shared ci-kit/no_telemetry.py (consumers carry it byte-identical as scripts/kit/no_telemetry.py; change it here).
"""No crate that sends data off the machine (a denylist of crate-name
patterns) in Cargo.lock - every package of every feature and platform, as
the lock holds them all. Exit 1 naming each one found.

    python3 -I scripts/kit/no_telemetry.py [Cargo.lock] [denylist]

Arguments (paths from the current folder):

Cargo.lock  the lock to read (default: Cargo.lock).
denylist    the patterns (default: security/telemetry-denylist.txt): one
            fnmatch pattern per line (`sentry*`, `opentelemetry-*`), `#`
            starts a comment line. Names match in any case and with `-`
            and `_` as one, as crates.io treats them.

Reading nothing (no crate, no pattern) is an error too: an empty check must
not pass.
"""

import fnmatch
import pathlib
import re
import sys


def norm(s: str) -> str:
    # (crates.io takes a name in any case, and `-` and `_` as one: so does
    # this - sentry_x and Sentry-X match sentry-*)
    return s.lower().replace("_", "-")


def find(names, patterns):
    """(crate, pattern) for each crate a pattern matches."""
    return [(n, p) for n in names for p in patterns if fnmatch.fnmatchcase(norm(n), norm(p))]


def main(argv=None) -> int:
    argv = sys.argv[1:] if argv is None else list(argv)
    lock = pathlib.Path(argv[0]) if len(argv) > 0 else pathlib.Path("Cargo.lock")
    deny = pathlib.Path(argv[1]) if len(argv) > 1 else pathlib.Path("security") / "telemetry-denylist.txt"
    patterns = [
        line.strip()
        for line in deny.read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]
    names = sorted(set(re.findall(r'^name = "([^"]+)"$', lock.read_text(encoding="utf-8"), re.M)))
    if not names or not patterns:
        print(f"no_telemetry: nothing read ({len(names)} crates, {len(patterns)} patterns)")
        return 1
    found = find(names, patterns)
    for n, p in found:
        message = f"{n}: a crate that sends data off the machine ({p} in {deny.name})"
        print("::error::" + message.replace("%", "%25"))
    if found:
        return 1
    print(f"no_telemetry: {len(names)} crates in {lock.name}, none of {len(patterns)} patterns")
    return 0


if __name__ == "__main__":
    # (UTF-8 out on every runner: a Windows runner's code page cannot write
    # every message, and -I ignores PYTHONIOENCODING)
    for _stream in (sys.stdout, sys.stderr):
        if hasattr(_stream, "reconfigure"):
            _stream.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main())
