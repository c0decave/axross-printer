# Canonical copy: axross-shared ci-kit/check_gui_thread.py (consumers carry it byte-identical as scripts/kit/check_gui_thread.py; change it here).
"""The freeze rule, checked: code the GUI thread runs draws, reads state and
starts work on workers - it never touches a socket, a file, a process or a
blocking wait itself.

    python3 -I scripts/kit/check_gui_thread.py [--root DIR] [--src DIR ...] [--config FILE]
    python3 -I scripts/kit/check_gui_thread.py --self-test

Every *.rs file under the source folders is scanned. Code that runs on a
worker is left out:

- the body of a closure handed to `.spawn(` (jobs.spawn, thread::Builder);
- the body of a function whose line before `fn` is a comment
  `// gui-worker: <why>` - a reviewer's note that only workers call it;
- `#[cfg(test)]` items (the tests).

Exits 1 and names file, line and the call for every hit (under GitHub
Actions as `::error` annotations pointing at the line). A line may carry
`// gui-ok: <why>` when a reviewer decided the call cannot block (it is
then still printed, as a note).

The checks are textual: FORBIDDEN (regex, what) pairs find calls that may
block, ALLOWED regexes are removed from a line first (calls that look alike
but do not block, e.g. joining strings). Both lists below are generic Rust;
a project adds its own (its blocking APIs, its harmless look-alikes) in the
config.

Options:

--root DIR     the repository (default: the current folder); paths are
               printed from here.
--src DIR      a source folder from --root (repeatable; default: src).
--config FILE  JSON, every key optional:
                 "src": ["src", ...]               (as --src; --src wins)
                 "forbidden_extra": [["regex", "what"], ...]  added to FORBIDDEN
                 "allowed_extra": ["regex", ...]   added to ALLOWED
                 "forbidden": [...], "allowed": [...]  replace the lists
                 "rule": "SPEC section 9"          named in the summary line
--self-test    run the checker on a known text (generic lists only).
"""

import argparse
import json
import os
import re
import sys
from pathlib import Path

# what may block, or scale with the machine, on the GUI thread
FORBIDDEN = [
    (r"\bstd::fs\b|\bfs::(read|write|create|remove|rename|metadata|symlink_metadata|canonicalize|copy|File)", "file system"),
    (r"\bFile::(open|create)\b|\bOpenOptions\b", "file open"),
    (r"\bTcpStream\b|\bTcpListener\b|\bUdpSocket\b|\bUnixStream\b", "socket"),
    (r"\bCommand::new\b|\bprocess::Command\b", "process spawn"),
    (r"\.recv\(\)|\.recv_timeout\(", "blocking channel receive"),
    (r"\.join\(\)", "thread join"),
    (r"\bthread::sleep\b", "sleep"),
    (r"\bread_to_end\b|\bread_to_string\b|\bread_dir\b", "file read"),
    (r"\.lock\(\)", "lock (a worker may hold it)"),
    (r"\bimage::(load|open|ImageReader)\b", "image decode"),
    (r"\.to_socket_addrs\(|\blookup_host\b", "DNS"),
]

# calls that look alike but do not block: the checks above are textual
ALLOWED = [
    r"\.join\(\s*\"",          # [..].join(", ") - joining strings
    r"\.join\(&",              # path.join(&name)
]

STRING = re.compile(r'"(?:\\.|[^"\\])*"')
CHAR = re.compile(r"'(?:\\.|[^'\\])'")


def braces(code: str) -> int:
    """Opening minus closing braces of a line, its strings and chars left out."""
    code = STRING.sub('""', code)
    code = CHAR.sub("''", code)
    code = code.split("//", 1)[0]
    return code.count("{") - code.count("}")


def worker_lines(lines):
    """Line numbers (1-based) inside worker regions."""
    inside = set()
    depth = 0
    regions = []  # the depth each open region started at
    pending = False  # a region starts at the next opening brace
    for n, line in enumerate(lines, 1):
        stripped = line.strip()
        if regions:
            inside.add(n)
        if stripped.startswith("// gui-worker:") or stripped == "#[cfg(test)]":
            # (a noted worker function, or the tests)
            pending = True
            continue
        if ".spawn(" in line and not stripped.startswith("//"):
            pending = True
        before = depth
        delta = braces(line)
        depth += delta
        if pending and depth > before:
            regions.append(before)
            pending = False
            inside.add(n)
        elif pending and stripped.endswith(";"):
            # (a spawn of a named function, no closure body here)
            pending = False
        while regions and depth <= regions[-1]:
            regions.pop()
    return inside


def check(path, root, forbidden=FORBIDDEN, allowed=ALLOWED):
    """[(file, line, what, code)] of the hits in one file; notes printed."""
    hits = []
    lines = path.read_text(encoding="utf-8").splitlines()
    workers = worker_lines(lines)
    name = path.relative_to(root).as_posix()
    for n, line in enumerate(lines, 1):
        if n in workers:
            continue
        code = line.split("//", 1)[0] if "gui-ok:" not in line else line
        stripped = code.strip()
        if stripped.startswith("//") or stripped.startswith("///") or stripped.startswith("use "):
            continue
        scrubbed = code
        for a in allowed:
            scrubbed = re.sub(a, "", scrubbed)
        for pattern, what in forbidden:
            if re.search(pattern, scrubbed):
                if "gui-ok:" in line:
                    print(f"note: {name}:{n}: {what} (allowed: {line.split('gui-ok:', 1)[1].strip()})")
                else:
                    hits.append((name, n, what, line.strip()))
    return hits


def self_test() -> int:
    """The checker on known text: a call on the GUI thread is caught; one in
    a spawned closure or a noted function is not."""
    import tempfile

    text = """
pub fn on_the_gui(jobs: &Jobs) {
    let x = format!("{}", 1);
    let _ = std::fs::read("a");
    jobs.spawn("w", move |jobs| {
        let _ = std::fs::read("b");
        if true { let _ = rx.recv(); }
    });
    let _ = rx.recv_timeout(d);
}

// gui-worker: tests
fn worker() {
    let _ = std::fs::read("c");
}

fn after() {
    std::thread::sleep(d);
}
"""
    with tempfile.TemporaryDirectory() as d:
        p = Path(d) / "ops.rs"
        p.write_text(text, encoding="utf-8")
        hits = check(p, Path(d))
    lines = sorted({h[1] for h in hits})
    want = [4, 9, 18]
    if lines != want:
        print(f"self-test: hits on lines {lines}, want {want}", file=sys.stderr)
        return 1
    print("self-test: ok")
    return 0


def escape_data(text):
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def escape_property(text):
    return escape_data(text).replace(":", "%3A").replace(",", "%2C")


def lists(config):
    forbidden = [tuple(f) for f in config.get("forbidden", FORBIDDEN)]
    forbidden += [tuple(f) for f in config.get("forbidden_extra", [])]
    allowed = list(config.get("allowed", ALLOWED)) + list(config.get("allowed_extra", []))
    return forbidden, allowed


CONFIG_KEYS = {"src", "forbidden", "forbidden_extra", "allowed", "allowed_extra", "rule"}


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--root", default=".")
    ap.add_argument("--src", action="append")
    ap.add_argument("--config", metavar="FILE")
    ap.add_argument("--self-test", dest="self_test", action="store_true")
    a = ap.parse_args(argv)
    if a.self_test:
        return self_test()
    config = {}
    if a.config:
        config = json.loads(Path(a.config).read_text(encoding="utf-8"))
        if not isinstance(config, dict):
            raise SystemExit(f"{a.config}: not a JSON object")
        unknown = set(config) - CONFIG_KEYS
        if unknown:
            raise SystemExit(f"{a.config}: unknown keys {', '.join(sorted(unknown))}")
    root = Path(a.root).resolve()
    forbidden, allowed = lists(config)
    srcs = a.src or config.get("src") or ["src"]
    files = sorted({f for s in srcs for f in (root / s).rglob("*.rs")}, key=lambda p: p.as_posix())
    if not files:
        print(f"no modules found in {', '.join(srcs)}", file=sys.stderr)
        return 1
    hits = [h for f in files for h in check(f, root, forbidden, allowed)]
    actions = "GITHUB_ACTIONS" in os.environ
    for name, n, what, code in hits:
        text = f"{name}:{n}: {what}: {code}"
        if actions:
            print(f"::error file={escape_property(name)},line={n},title=GUI thread::{escape_data(text)}")
        else:
            print(text)
    if hits:
        rule = f" ({config['rule']})" if config.get("rule") else ""
        print(f"{len(hits)} call(s) on the GUI thread that may block{rule}", file=sys.stderr)
        return 1
    print(f"GUI thread: {len(files)} module(s) clean")
    return 0


if __name__ == "__main__":
    # (UTF-8 out on every runner: a Windows runner's code page cannot write
    # every message, and -I ignores PYTHONIOENCODING)
    for _stream in (sys.stdout, sys.stderr):
        if hasattr(_stream, "reconfigure"):
            _stream.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main())
