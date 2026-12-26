#!/usr/bin/env python3
# Canonical copy: axross-shared ci-kit/check_gate_pin.py (consumers carry it byte-identical as scripts/kit/check_gate_pin.py; change it here).
"""Every checkout of the supply-chain gate pins the one shared commit.

The Rust and Python CIs of the axross projects check out the gate (the
public axross repository's ``security/``) at a pinned commit. One commit
for all of them is kept in ``gate-pin.txt`` (axross-shared ci-kit,
copied into each repository with kit_sync): this check fails when a
workflow checks the gate out at any other ref, so the pins move together.

    python3 -I scripts/kit/check_gate_pin.py [--pin scripts/kit/gate-pin.txt] [--root .] [--expect 1]

``gate-pin.txt``::

    # comment lines
    repository c0decave/axross
    ref <40-hex commit>

Files read: ``.github/workflows/*.yml|yaml``, composite actions
(``.github/actions/**/action.yml|yaml``) and every local action or workflow
they use (``uses: ./path``, wherever it lies, followed through the files it
reaches), as check_pins.py reads them.

A step counts as a gate checkout when it ``uses: actions/checkout@...``
(owner and name in any case; keys and values may be quoted) and the
step's own ``with:`` mapping - not ``env:``, not a line inside a block
scalar such as ``sparse-checkout: |`` - has ``repository:`` the pinned
repository (in any case: GitHub's names are case-insensitive). Its single
``ref:`` in that same ``with:`` must be the pinned commit. The step is
found from its ``uses:`` line by indentation, so a ``- `` line inside a
block scalar does not cut it short. ``with:`` may be a block mapping or a
one-line flow mapping (``with: {repository: ..., ref: ...}``).

Findings (one ``::error`` line each):

- a gate checkout with another ``ref:``, or none, or more than one;
- a ``repository:`` (of any checkout) or a gate checkout's ``ref:`` the
  check cannot read for sure: an expression (``${{ ... }}``), an escape in a
  double-quoted value (``"c0decave/\\x61xross"``), a value going on to
  the next line, an alias (``*x``), a tag, a block scalar; a merge key
  (``<<:``) in ``with:``;
- a step written in flow style on one line (``- {uses: ..., with: ...}``)
  that checks out a repository: write it in block style;
- any other mention of the pinned repository (a ``git clone``, a
  ``uses: <repository>/...@...``, a download URL), also with double-quoted
  escapes decoded and a backslash line continuation joined. Lines are read
  whole: only a line that is entirely a comment, outside a block scalar, is
  skipped (a `` #`` can sit in a quoted value or a shell script);
- the repository put together from a variable: ``$O/axross``,
  ``${O}/axross``, ``${{ ... }}/axross``, ``%O%/axross``, ``c0decave/$N``;
- a local ``uses: ./path`` with no action.yml/action.yaml or workflow there
  in the repository (an action from another checkout cannot be read);
- no workflow file found (a wrong ``--root`` must not pass);
- fewer gate checkouts than ``--expect`` (default 1; ``--expect 0`` for a
  repository that may have none; a negative N is a usage error).

Known limits: this reads YAML line by line, it is no YAML parser. A
repository name assembled from several variables or by a program
(``$A/$B``, ``printf``, base64), or fetched by another tool than a checkout
or a URL naming it, is not seen.

Options:

--pin FILE     the pin file (default: gate-pin.txt beside this script).
--root DIR     the repository (default: the current folder).
--expect N     the least number of gate checkouts (default 1, 0 or more).

Stdlib only, Python 3.9+. Exit status: 0 every gate checkout uses the pin,
1 a finding, 2 usage (a bad pin file, a negative --expect).
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

_HEX40 = re.compile(r"[0-9a-f]{40}")
_KEY = re.compile(r"""^\s*(?:-\s+)?(?:"([^"]*)"|'([^']*)'|([^\s:'"#{}\[\],&*!|>][^:#]*?))\s*:(?:\s+(.*))?$""")
_CHECKOUT_VALUE = re.compile(r"""^['"]?actions/checkout@""", re.I)
_FLOW_STEP = re.compile(r"^\s*-?\s*\{.*\}\s*(?:#.*)?$")
_BLOCK_SCALAR = re.compile(r"""^\s*(?:-\s+)?(?:(?:"[^"]*"|'[^']*'|[^\s#'"][^:#]*?)\s*:\s+)?(?:[&!][^\s]+\s+)*[|>][-+0-9]*\s*(?:#.*)?$""")


def escape(text: str, prop: bool = False) -> str:
    text = text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    return text.replace(":", "%3A").replace(",", "%2C") if prop else text


def read_pin(path: Path):
    repo = ref = None
    for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        key, _, value = line.partition(" ")
        value = value.strip()
        if key == "repository" and re.fullmatch(r"[A-Za-z0-9-]+/[A-Za-z0-9._-]+", value):
            repo = value
        elif key == "ref" and _HEX40.fullmatch(value):
            ref = value
        else:
            raise ValueError(f"{path}:{n}: not 'repository OWNER/NAME' or 'ref <40-hex>'")
    if repo is None or ref is None:
        raise ValueError(f"{path}: needs a repository line and a ref line")
    return repo, ref


def local_targets(text: str):
    """The local actions and reusable workflows a file uses (``uses: ./path``)."""
    code = "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))
    return re.findall(r"""(?:^|[\s{,-])["']?uses["']?\s*:\s*["']?\.(/[^\s"'#,}]*)""", code, re.M)


def workflow_files(root: Path, problems=None):
    """The workflows, the composite actions under .github/actions, and every
    local action or workflow they use (``uses: ./path``, followed through
    the files it reaches), as check_pins.py reads them. A local ``uses:``
    whose target is not in the repository is put in *problems*."""
    github = root / ".github"
    files = sorted(github.glob("workflows/*.yml")) + sorted(github.glob("workflows/*.yaml"))
    actions = [p for p in github.glob("actions/**/action.y*ml") if p.name in ("action.yml", "action.yaml")]
    files += sorted(actions, key=lambda p: p.as_posix())
    seen = {p.resolve() for p in files}
    todo = list(files)
    base = root.resolve()
    while todo:
        path = todo.pop(0)
        for target in local_targets(path.read_text(encoding="utf-8")):
            where = (root / target.lstrip("/")).resolve()
            found = None
            if base in where.parents or where == base:
                if where.is_file() and where.suffix in (".yml", ".yaml"):
                    found = where
                elif where.is_dir():
                    found = next((where / n for n in ("action.yml", "action.yaml") if (where / n).is_file()), None)
            if found is None:
                if problems is not None:
                    problems.append((path, f"uses: .{target}: no action.yml/action.yaml or workflow there in the repository"))
                continue
            if found not in seen:
                seen.add(found)
                files.append(found)
                todo.append(found)
    return files


def indent(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def key_column(line: str) -> int:
    """The column of a line's first mapping key (after any ``- ``)."""
    return len(re.match(r"^\s*(?:-\s+)?", line).group(0))


def is_comment(line: str) -> bool:
    return line.lstrip().startswith("#")


def key_of(line: str):
    """(key, raw value) of a ``key: value`` line (the key unquoted), or None."""
    m = _KEY.match(line)
    if not m:
        return None
    key = next(g for g in m.groups()[:3] if g is not None)
    return key.strip(), (m.group(4) or "")


def scalar_lines(lines):
    """Indexes of the lines that are block-scalar content (``run: |`` ...):
    text, not YAML - a ``#`` there is no comment, a ``ref:`` there no key."""
    inside = set()
    i = 0
    while i < len(lines):
        line = lines[i]
        if not is_comment(line) and _BLOCK_SCALAR.match(line):
            col = key_column(line) if key_of(line) or line.lstrip().startswith("- ") else indent(line)
            j = i + 1
            while j < len(lines) and (not lines[j].strip() or indent(lines[j]) > col):
                inside.add(j)
                j += 1
            i = j
            continue
        i += 1
    return inside


_ESCAPES = {"0": "\0", "a": "\a", "b": "\b", "t": "\t", "\t": "\t", "n": "\n", "v": "\v", "f": "\f",
            "r": "\r", "e": "\x1b", " ": " ", '"': '"', "/": "/", "\\": "\\", "N": "\x85",
            "_": "\xa0", "L": "\u2028", "P": "\u2029"}


def unescape(text: str) -> str:
    """YAML double-quoted escapes decoded (\\x61, \\u0061, \\t ...)."""
    def one(m):
        e = m.group(1)
        if e[0] in "xuU":
            try:
                return chr(int(e[1:], 16))
            except ValueError:
                return m.group(0)
        return _ESCAPES.get(e, m.group(0))
    return re.sub(r"\\(x[0-9A-Fa-f]{2}|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8}|.)", one, text)


def scalar(raw: str):
    """(value, problem) of a one-line YAML scalar as a key's value. A value
    the check cannot read for sure - an escape, a continuation, an alias, a
    tag, a block scalar, a flow collection - comes back as a problem."""
    raw = raw.strip()
    while raw.startswith("&"):
        parts = raw.split(None, 1)
        raw = parts[1] if len(parts) > 1 else ""
    if not raw or raw.startswith("#"):
        return "", None
    if raw[0] == "*":
        return None, "an alias"
    if raw[0] == "!":
        return None, "a tag"
    if raw[0] in "|>":
        return None, "a block scalar"
    if raw[0] in "{[":
        return None, "a flow collection"
    if raw[0] == '"':
        m = re.match(r'"((?:[^"\\]|\\.)*)"\s*(?:#.*)?$', raw)
        if not m:
            return None, "a double-quoted value that goes on to the next line"
        if "\\" in m.group(1):
            return None, f"an escape in a double-quoted value (\"{m.group(1)}\" reads as \"{unescape(m.group(1))}\")"
        return m.group(1), None
    if raw[0] == "'":
        m = re.match(r"'((?:[^']|'')*)'\s*(?:#.*)?$", raw)
        if not m:
            return None, "a single-quoted value that goes on to the next line"
        return m.group(1).replace("''", "'"), None
    return re.split(r"\s#", raw, 1)[0].strip(), None


def flow_mapping(raw: str):
    """{key: raw value} of a one-line flow mapping ``{a: b, c: d}``, or None
    when it nests or cannot be read."""
    raw = raw.strip()
    m = re.match(r"^\{(.*)\}\s*(?:#.*)?$", raw)
    if not m or re.search(r"[{}\[\]]", m.group(1)):
        return None
    out = {}
    for part in re.findall(r"""(?:"(?:[^"\\]|\\.)*"|'(?:[^']|'')*'|[^,])+""", m.group(1)):
        k = key_of(part.strip())
        if k is None:
            if part.strip():
                return None
            continue
        out.setdefault(k[0], []).append(k[1])
    return out


def mentions(repo: str):
    """A regex finding *repo* (any case) as a whole name, not a prefix of a longer one."""
    return re.compile(r"(?<![A-Za-z0-9_.-])" + re.escape(repo) + r"(?![A-Za-z0-9_-]|\.(?!git\b)[A-Za-z0-9])", re.I)


def assembled(repo: str):
    """A regex finding the repository put together from a variable: an owner
    from a variable before ``/name`` (``$O/axross``, ``${{ x }}/axross``,
    ``%O%/axross``), or the owner before a variable (``c0decave/$N``)."""
    owner, name = repo.split("/", 1)
    var = r"(?:\$\{\{[^}]*\}\}|\$\{?[A-Za-z_][A-Za-z0-9_]*\}?|%[A-Za-z_][A-Za-z0-9_]*%)"
    return re.compile(var + r"/" + re.escape(name) + r"(?![A-Za-z0-9_-])|(?<![A-Za-z0-9_.-])"
                      + re.escape(owner) + r"/" + var, re.I)


def step_of(lines, i, scalars=frozenset()):
    """(first, end) line indexes of the step whose ``uses:`` is line *i*."""
    col = key_column(lines[i])
    start = i
    if not re.match(r"^\s*-\s", lines[i]):
        j = i - 1
        while j >= 0:
            line = lines[j]
            if j in scalars or not line.strip() or is_comment(line) or indent(line) > col:
                j -= 1  # (blank, comment, or nested content: with: values, block scalars)
                continue
            if indent(line) == col and not line.lstrip().startswith("- "):
                j -= 1  # (a sibling key of the same step)
                continue
            if line.lstrip().startswith("- ") and key_column(line) == col:
                start = j
            break
    # (the step's keys sit at its key column, their values deeper; the next
    # step's "- " or anything else less indented ends it)
    end = start + 1
    while end < len(lines):
        line = lines[end]
        if end not in scalars and line.strip() and not is_comment(line) and indent(line) < col:
            break
        end += 1
    return start, end, col


def with_of(lines, start, end, col, scalars):
    """{key: [(line index, raw value)]} of the step's own ``with:`` mapping
    (nothing under env: or other keys, nothing in a block scalar), and the
    problems found reading it as [(line index, text)]."""
    keys, problems = {}, []
    for k in range(start, end):
        if k in scalars or is_comment(lines[k]) or key_column(lines[k]) != col:
            continue
        kv = key_of(lines[k])
        if not kv or kv[0] != "with":
            continue
        value = kv[1].split(" #", 1)[0].strip() if not kv[1].lstrip().startswith("{") else kv[1].strip()
        value = re.sub(r"^&\S+\s*", "", value)
        if value.startswith("{"):
            flow = flow_mapping(value)
            if flow is None:
                problems.append((k, "with: in a flow mapping that nests: write it in block style"))
            else:
                for key, raws in flow.items():
                    keys.setdefault(key, []).extend((k, raw) for raw in raws)
            continue
        if value:
            problems.append((k, f"with: {value}: not a mapping the check can read"))
            continue
        wcol, last = None, None
        for m in range(k + 1, end):
            line = lines[m]
            if not line.strip() or (m not in scalars and is_comment(line)):
                continue
            if m not in scalars and indent(line) <= col:
                break
            if wcol is None:
                wcol = indent(line)
            if m not in scalars and indent(line) == wcol:
                kv2 = key_of(line)
                if kv2 is None:
                    problems.append((m, "with: holds a line the check cannot read"))
                    last = None
                    continue
                last = kv2[0]
                keys.setdefault(last, []).append((m, kv2[1]))
            elif m not in scalars and indent(line) < wcol:
                problems.append((m, "with: holds a line the check cannot read"))
            elif last in ("repository", "ref") and m not in scalars:
                # (a plain or quoted value folded onto the next line)
                problems.append((m, f"{last}: goes on to the next line: write it on one line"))
    return keys, problems


def scan(text: str, repo: str):
    """(checkouts, findings): checkouts as (line, ref or None); findings as
    (line, message) for what cannot be a pinned gate checkout."""
    lines = text.splitlines()
    scalars = scalar_lines(lines)
    named, built = mentions(repo), assembled(repo)
    checkouts, findings, accounted = [], [], set()
    for i, line in enumerate(lines):
        if i in scalars or is_comment(line):
            continue
        if _FLOW_STEP.match(line) and re.search(r"""\b["']?uses["']?\s*:""", line):
            if re.search(r"actions/checkout@", line, re.I) and re.search(r"""\b["']?repository["']?\s*:""", line):
                findings.append((i + 1, "a checkout of another repository written in flow style on one line: "
                                        "write it in block style"))
                accounted.add(i)
            continue
        kv = key_of(line)
        if not kv or kv[0] != "uses" or not _CHECKOUT_VALUE.match(kv[1].strip()):
            continue
        start, end, col = step_of(lines, i, scalars)
        keys, problems = with_of(lines, start, end, col, scalars)
        repos = []
        for k, raw in keys.get("repository", []):
            value, problem = scalar(raw)
            if problem:
                findings.append((k + 1, f"repository: {problem}: the checkout cannot be checked"))
                accounted.add(k)
            elif "${{" in value:
                findings.append((k + 1, f"repository: {value} is an expression: the checkout cannot be checked"))
                accounted.add(k)
            else:
                repos.append((k, value))
        if "<<" in keys:
            findings.append((keys["<<"][0][0] + 1, "with: holds a merge key (<<): the checkout cannot be checked"))
        # (a repository: the check cannot read is a finding on any checkout)
        findings.extend((k + 1, text_) for k, text_ in problems if text_.startswith("repository:"))
        if not any(value.lower() == repo.lower() for _, value in repos):
            continue
        findings.extend((k + 1, text_) for k, text_ in problems if not text_.startswith("repository:"))
        accounted.update(k for k, value in repos if value.lower() == repo.lower())
        refs = []
        for k, raw in keys.get("ref", []):
            value, problem = scalar(raw)
            if problem:
                findings.append((k + 1, f"ref: {problem}: the checkout cannot be checked"))
                value = None
            refs.append(value)
        checkouts.append((start + 1, refs[0] if len(refs) == 1 and refs[0] is not None else None))
    for i, line in enumerate(lines):
        if i in accounted or (i not in scalars and is_comment(line)):
            continue
        # (the line as it is, with its double-quoted escapes decoded and a
        # backslash continuation joined: a mention must not hide behind them)
        joined = line
        if line.rstrip().endswith("\\") and i + 1 < len(lines):
            joined = line.rstrip()[:-1] + lines[i + 1].lstrip()
        for text_ in (line, unescape(joined)):
            if named.search(text_):
                findings.append((i + 1, f"{repo} named outside a recognised gate checkout"))
                break
            if built.search(text_):
                findings.append((i + 1, f"{repo} put together from a variable: the check cannot follow it"))
                break
    return checkouts, sorted(set(findings))


def gate_checkouts(text: str, repo: str):
    """``(line number, ref or None)`` of each step that checks *repo* out."""
    return scan(text, repo)[0]


def non_negative(text: str) -> int:
    value = int(text)
    if value < 0:
        raise argparse.ArgumentTypeError("must be 0 or more")
    return value


def main(argv=None) -> int:
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8", errors="replace")
    here = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--pin", type=Path, default=here / "gate-pin.txt")
    parser.add_argument("--root", type=Path, default=Path("."))
    parser.add_argument("--expect", type=non_negative, default=1, metavar="N",
                        help="the least number of gate checkouts (default 1, 0 or more)")
    args = parser.parse_args(argv)
    try:
        repo, ref = read_pin(args.pin)
    except (OSError, ValueError) as exc:
        print(f"::error title=check_gate_pin::{escape(str(exc))}")
        return 2
    local = []
    files = workflow_files(args.root, local)
    findings = checkouts = 0

    def error(message, rel=None, line=None):
        where = f"file={escape(rel, True)}," if rel else ""
        where += f"line={line}," if line else ""
        print(f"::error {where}title=check_gate_pin::{escape(message)}")

    def relative(path):
        try:
            return path.resolve().relative_to(args.root.resolve()).as_posix()
        except ValueError:
            return path.as_posix()

    if not files:
        findings += 1
        error(f"no workflow files under {args.root.as_posix()}/.github (the wrong --root?)")
    for path, message in local:
        findings += 1
        error(message, relative(path))
    for path in files:
        rel = relative(path)
        found, other = scan(path.read_text(encoding="utf-8"), repo)
        for line, got in found:
            checkouts += 1
            if got != ref:
                findings += 1
                what = "no single ref:" if got is None else f"ref {got}"
                error(f"the gate checkout of {repo} has {what}, not the shared pin {ref} (gate-pin.txt)", rel, line)
        for line, message in other:
            findings += 1
            error(message, rel, line)
    if files and checkouts < args.expect:
        findings += 1
        error(f"{checkouts} gate checkout(s) of {repo} found, at least {args.expect} expected")
    if findings:
        return 1
    print(f"check_gate_pin: {checkouts} gate checkout(s) of {repo} pin {ref[:12]}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
