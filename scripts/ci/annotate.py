#!/usr/bin/env python3
"""Turn what a failed CI step printed into GitHub annotations, so the failure
can be read from the check run alone (the job's log is not always at hand).

    annotate.py clippy LOG      LOG: `cargo clippy --message-format=json` output
                                (stdout and stderr together; plain lines are fine)
    annotate.py tests  LOG      LOG: `cargo test` output (failing tests with the
                                first lines of the panic, compile errors, crashes)
    annotate.py ippeve DIR      DIR: what scripts/ci/ippeve.sh kept (printer.log,
                                client.log, ipptool.log, spool.txt, step.txt)

At most MAX_ANNOTATIONS per call, each message under MAX_MESSAGE characters; the
last one names what did not fit. Always exits 0: the step's own status fails the
job. Standard library only; the same text on every OS.
"""
import json
import os
import re
import sys

MAX_ANNOTATIONS = 30
MAX_MESSAGE = 900


def escape(text):
    """A workflow command's message (%, CR, LF encoded)."""
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def escape_property(text):
    return escape(text).replace(":", "%3A").replace(",", "%2C")


def error(title, message, file=None, line=None):
    props = []
    if file:
        props.append("file=" + escape_property(file.replace("\\", "/")))
        if line:
            props.append(f"line={int(line)}")
    props.append("title=" + escape_property(title[:200]))
    return "::error " + ",".join(props) + "::" + escape(message[:MAX_MESSAGE])


def cap(items, noun):
    """The first MAX_ANNOTATIONS-1 items, then one annotation naming the rest."""
    if len(items) <= MAX_ANNOTATIONS:
        return items
    rest = len(items) - (MAX_ANNOTATIONS - 1)
    return items[: MAX_ANNOTATIONS - 1] + [error(f"{noun} ({rest} more)", "more findings than annotations: see the job log")]


def read_lines(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            return [ln.rstrip("\r\n") for ln in fh]
    except OSError:
        return []


# ----------------------------------------------------------------- clippy


def clippy(lines):
    seen, out, plain = set(), [], []
    for raw in lines:
        raw = raw.strip()
        if not raw.startswith("{"):
            if raw.startswith("error") and "aborting due to" not in raw and "could not compile" not in raw:
                plain.append(raw)
            continue
        try:
            msg = json.loads(raw)
        except ValueError:
            continue
        if msg.get("reason") != "compiler-message":
            continue
        m = msg.get("message") or {}
        if m.get("level") not in ("error", "warning"):
            continue
        if "aborting due to" in m.get("message", "") or m.get("message", "").startswith("could not compile"):
            continue
        spans = [s for s in m.get("spans", []) if s.get("is_primary")] or m.get("spans", [])
        sp = spans[0] if spans else {}
        code = (m.get("code") or {}).get("code") or m.get("level")
        text = m.get("message", "")
        # the rendered form carries the help lines; keep its first few
        rendered = (m.get("rendered") or "").splitlines()
        extra = [ln.strip() for ln in rendered if ln.strip().startswith(("= help", "= note", "help:", "note:"))][:3]
        key = (sp.get("file_name"), sp.get("line_start"), text)
        if key in seen:
            continue
        seen.add(key)
        body = text + ("\n" + "\n".join(extra) if extra else "")
        out.append(error(f"clippy: {code}", body, sp.get("file_name"), sp.get("line_start")))
    if not out and plain:
        out.append(error("clippy", "\n".join(plain[:8])))
    return cap(out, "clippy")


# ------------------------------------------------------------------ tests

PANIC = re.compile(r"^thread '(?P<thread>[^']*)'(?: \(\d+\))? panicked at (?P<file>[^:]+(?::[^:\d][^:]*)*):(?P<line>\d+):(?P<col>\d+):?$")
BLOCK = re.compile(r"^---- (?P<name>.+) stdout ----$")
RUSTC_ERR = re.compile(r"^error(?:\[(?P<code>E\d+)\])?: (?P<msg>.+)$")
ARROW = re.compile(r"^\s*--> (?P<file>.+?):(?P<line>\d+):(?P<col>\d+)$")


def tests(lines):
    out = []
    i = 0
    seen = set()
    while i < len(lines):
        ln = lines[i]
        b = BLOCK.match(ln)
        if b:
            name = b["name"]
            j = i + 1
            panic = None
            body = []
            while j < len(lines) and not BLOCK.match(lines[j]) and lines[j] != "failures:":
                pm = PANIC.match(lines[j])
                if pm and panic is None:
                    panic = pm
                    k = j + 1
                    while k < len(lines) and lines[k].strip() and not lines[k].startswith("note: run with") and len(body) < 8:
                        body.append(lines[k])
                        k += 1
                    j = k
                    continue
                j += 1
            if name not in seen:
                seen.add(name)
                if panic:
                    out.append(error(f"test failed: {name}", "\n".join(body) or "panicked", panic["file"], panic["line"]))
                else:
                    out.append(error(f"test failed: {name}", "no panic message was printed"))
            i = j
            continue
        e = RUSTC_ERR.match(ln)
        if e and "could not compile" not in ln and "aborting due to" not in ln and "test failed, to rerun" not in ln:
            # a compile error: the next lines hold `--> file:line:col`
            for k in range(i + 1, min(i + 4, len(lines))):
                a = ARROW.match(lines[k])
                if a:
                    key = (a["file"], a["line"], e["msg"])
                    if key not in seen:
                        seen.add(key)
                        label = e["code"] or "error"
                        out.append(error(f"rustc: {label}", e["msg"], a["file"], a["line"]))
                    break
        elif "process didn't exit successfully" in ln or ln.startswith("error: test failed, to rerun"):
            if ln not in seen:
                seen.add(ln)
                out.append(error("test run", ln.strip()))
        i += 1
    # a summary the reader would otherwise have to count
    failed = [ln for ln in lines if ln.startswith("test result: FAILED")]
    if failed:
        out.append(error("tests", "\n".join(failed[:6])))
    if not out:
        tail = [ln for ln in lines if ln.strip()][-8:]
        out.append(error("tests failed", "no failing test was found in the output; its last lines:\n" + "\n".join(tail)))
    return cap(out, "tests")


# ----------------------------------------------------------------- ippeve


def tail(path, n, width=170):
    lines = [ln[:width] for ln in read_lines(path) if ln.strip()]
    return lines[-n:]


def ippeve(d):
    out = []
    step = " ".join(read_lines(os.path.join(d, "step.txt"))) or "unknown step"
    out.append(error("ippeve: failed", f"step: {step}"))
    sections = [
        ("ippeveprinter said (printer.log)", "printer.log", 14),
        ("axross-printer said (client.log)", "client.log", 14),
        ("ipptool asked the printer (ipptool.log)", "ipptool.log", 14),
        ("what the printer received (spool.txt)", "spool.txt", 12),
        ("the printer's attributes (info.txt)", "info.txt", 14),
    ]
    for title, name, n in sections:
        t = tail(os.path.join(d, name), n)
        if t:
            out.append(error("ippeve: " + title, "\n".join(t)))
    return cap(out, "ippeve")


def main(argv):
    if len(argv) != 3 or argv[1] not in ("clippy", "tests", "ippeve"):
        print(__doc__, file=sys.stderr)
        return 2
    mode, target = argv[1], argv[2]
    lines = ippeve(target) if mode == "ippeve" else (clippy if mode == "clippy" else tests)(read_lines(target))
    for line in lines:
        print(line)
    return 0


if __name__ == "__main__":
    for _stream in (sys.stdout, sys.stderr):
        if hasattr(_stream, "reconfigure"):
            _stream.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main(sys.argv))
