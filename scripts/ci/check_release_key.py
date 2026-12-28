#!/usr/bin/env python3
"""The release key is a real one: python3 -I scripts/ci/check_release_key.py [--self-test]

Fails (exit 1) when the key pinned in the program (UPDATE_PUBLIC_KEY, in whatever form the bytes are
written: 32 literals, `[0; 32]`, `[0u8; 32]`) is all zero or not 32 bytes, when release.toml's
field_keys still holds a placeholder (REPLACE, an all-zero key, a key that is not base64 of 32 bytes),
or when the two do not name the same key. Weak keys of small order are the business of
crates/axross-printer-update/tests/weak_keys.rs and of the signer; this is the guard that the
placeholder never gets released.
"""
import base64
import binascii
import re
import sys
import unittest

LIB = "crates/axross-printer-update/src/lib.rs"
TOML = "release.toml"


def pinned_key(source):
    """The bytes of UPDATE_PUBLIC_KEY in Rust source, or an error text."""
    m = re.search(r"pub\s+const\s+UPDATE_PUBLIC_KEY\s*:\s*\[\s*u8\s*;\s*32\s*\]\s*=\s*(\[.*?\])\s*;", source, re.S)
    if not m:
        return None, "UPDATE_PUBLIC_KEY is not found"
    body = re.sub(r"//[^\n]*", "", m.group(1))[1:-1]
    rep = re.fullmatch(r"\s*(0x[0-9a-fA-F]+|\d+)\s*(?:u8)?\s*;\s*(\d+)\s*", body)
    if rep:
        n = int(rep.group(1), 0)
        return bytes([n]) * int(rep.group(2)) if n < 256 else None, "a repeated byte"
    items = [x.strip() for x in body.split(",") if x.strip()]
    try:
        values = [int(re.sub(r"u8$", "", x), 0) for x in items]
    except ValueError:
        return None, "UPDATE_PUBLIC_KEY is not written as byte literals"
    if any(not 0 <= v < 256 for v in values):
        return None, "a byte out of range"
    return bytes(values), ""


def field_keys(text):
    m = re.search(r"^field_keys\s*=\s*\[(.*?)\]", text, re.S | re.M)
    return re.findall(r'"([^"]*)"', m.group(1)) if m else None


def problems(lib_source, toml_text):
    out = []
    key, why = pinned_key(lib_source)
    if key is None:
        out.append(why)
    elif len(key) != 32:
        out.append(f"UPDATE_PUBLIC_KEY is {len(key)} bytes, not 32")
    elif not any(key):
        out.append("UPDATE_PUBLIC_KEY is still the all-zero placeholder")
    keys = field_keys(toml_text)
    if not keys:
        out.append("release.toml has no field_keys")
        return out
    for k in keys:
        if "REPLACE" in k.upper() or not k.strip():
            out.append(f"release.toml field_keys holds a placeholder ({k!r})")
            continue
        try:
            raw = base64.b64decode(k, validate=True)
        except (binascii.Error, ValueError):
            out.append(f"release.toml field_keys: {k!r} is not base64")
            continue
        if len(raw) != 32:
            out.append(f"release.toml field_keys: {len(raw)} bytes, not 32")
        elif not any(raw):
            out.append("release.toml field_keys holds the all-zero key")
    if key is not None and len(key) == 32 and key not in [_try(k) for k in keys]:
        out.append("the key pinned in the program is not among release.toml's field_keys")
    return sorted(set(out))


def _try(k):
    try:
        return base64.b64decode(k, validate=True)
    except (binascii.Error, ValueError):
        return None


def main(argv):
    if "--self-test" in argv:
        unittest.main(argv=[argv[0]], module=sys.modules[__name__], exit=True)
    try:
        lib = open(LIB, encoding="utf-8").read()
        toml = open(TOML, encoding="utf-8").read()
    except OSError as e:
        print(f"::error::{e}")
        return 1
    found = problems(lib, toml)
    for p in found:
        print(f"::error::{p} (RELEASING.md, 'The key')")
    return 1 if found else 0


GOOD = bytes(range(1, 33))
GOOD_RS = "pub const UPDATE_PUBLIC_KEY: [u8; 32] = [\n    " + ", ".join(f"0x{b:02x}" for b in GOOD) + ",\n];\n"
GOOD_B64 = base64.b64encode(GOOD).decode()


def toml(*keys):
    return 'field_keys = [' + ", ".join(f'"{k}"' for k in keys) + ']\n'


class Guard(unittest.TestCase):
    def test_a_real_key_passes(self):
        self.assertEqual(problems(GOOD_RS, toml(GOOD_B64)), [])

    def test_every_form_of_the_zero_key_is_caught(self):
        for src in [
            "pub const UPDATE_PUBLIC_KEY: [u8; 32] = [0; 32];",
            "pub const UPDATE_PUBLIC_KEY: [u8; 32] = [0u8; 32];",
            "pub const UPDATE_PUBLIC_KEY: [u8; 32] = [0x00; 32];",
            "pub const UPDATE_PUBLIC_KEY: [u8; 32] = [" + ", ".join(["0x00"] * 32) + "];",
            "pub const UPDATE_PUBLIC_KEY: [u8; 32] = [\n" + ",\n".join(["0"] * 32) + ",\n];",
        ]:
            found = problems(src, toml(GOOD_B64))
            self.assertTrue(any("all-zero" in p for p in found), (src, found))

    def test_the_replace_placeholder_and_a_zero_toml_key_are_caught(self):
        self.assertTrue(any("placeholder" in p for p in problems(GOOD_RS, toml("REPLACE_WITH_BASE64"))))
        self.assertTrue(any("placeholder" in p for p in problems(GOOD_RS, toml("replace me"))))
        zero = base64.b64encode(bytes(32)).decode()
        self.assertTrue(any("all-zero" in p for p in problems(GOOD_RS, toml(zero))))

    def test_a_missing_or_mismatched_key_is_caught(self):
        self.assertTrue(problems("const X: u8 = 1;", toml(GOOD_B64)))
        other = base64.b64encode(bytes(range(2, 34))).decode()
        self.assertTrue(problems(GOOD_RS, toml(other)))
        self.assertTrue(problems(GOOD_RS, "[keys]\n"))
        self.assertTrue(problems(GOOD_RS, toml("not base64!")))

    def test_the_real_files_pass_when_run_from_the_root(self):
        import os
        if os.path.exists(LIB) and os.path.exists(TOML):
            self.assertEqual(problems(open(LIB).read(), open(TOML).read()), [])


if __name__ == "__main__":
    sys.exit(main(sys.argv))
