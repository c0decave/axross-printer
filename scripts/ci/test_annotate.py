#!/usr/bin/env python3
"""Tests of annotate.py: python3 -I scripts/ci/test_annotate.py"""
import json
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import annotate  # noqa: E402


def msg(level, text, file, line, code="clippy::needless_return", rendered=""):
    return json.dumps({
        "reason": "compiler-message",
        "message": {"level": level, "message": text, "code": {"code": code},
                    "spans": [{"file_name": file, "line_start": line, "is_primary": True}],
                    "rendered": rendered or text},
    })


class Clippy(unittest.TestCase):
    def test_findings_become_annotations_with_file_and_line(self):
        lines = [
            '{"reason":"compiler-artifact","package_id":"x"}',
            msg("error", "unneeded `return` statement", "crates\\a\\src\\b.rs", 481,
                rendered="error: x\n  = help: remove `return`\n  = note: `-D x` implied"),
            msg("error", "unneeded `return` statement", "crates\\a\\src\\b.rs", 481),
            "error: could not compile `a` (lib) due to 1 previous error",
        ]
        out = annotate.clippy(lines)
        self.assertEqual(len(out), 1, out)
        self.assertIn("file=crates/a/src/b.rs,line=481", out[0])
        self.assertIn("title=clippy%3A clippy%3A%3Aneedless_return", out[0])
        self.assertIn("help: remove", out[0].replace("= ", ""))

    def test_plain_errors_are_kept_when_there_is_no_json(self):
        out = annotate.clippy(["error: no matching package named `x` found", "error: aborting due to 1 previous error"])
        self.assertEqual(len(out), 1)
        self.assertIn("no matching package", out[0])

    def test_at_most_thirty_and_each_short(self):
        lines = [msg("error", "m" * 3000, "f.rs", i, code=f"c{i}") for i in range(80)]
        out = annotate.clippy(lines)
        self.assertEqual(len(out), annotate.MAX_ANNOTATIONS)
        self.assertIn("more", out[-1])
        self.assertTrue(all(len(o) < 1300 for o in out), max(len(o) for o in out))


LOG = """\
running 3 tests
test a ... ok
test files_tests::one ... FAILED
test b ... ok

failures:

---- files_tests::one stdout ----

thread 'files_tests::one' (2871404) panicked at crates/axross-printer-gui/src/files_tests.rs:642:5:
[] print dialog open: true
second line
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- other::two stdout ----
thread 'other::two' panicked at C:\\work\\x.rs:7:9:
assertion `left == right` failed
  left: 1
 right: 2


failures:
    files_tests::one
    other::two

test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s

error: test failed, to rerun pass `-p axross-printer-gui --bin axross-printer-gui`
"""


class Tests(unittest.TestCase):
    def test_failing_tests_with_their_panic(self):
        out = annotate.tests(LOG.splitlines())
        first = [o for o in out if "files_tests%3A%3Aone" in o][0]
        self.assertIn("file=crates/axross-printer-gui/src/files_tests.rs,line=642", first)
        self.assertIn("print dialog open: true", first)
        self.assertIn("second line", first)
        self.assertNotIn("RUST_BACKTRACE", first)
        second = [o for o in out if "other%3A%3Atwo" in o][0]
        self.assertIn("file=C%3A/work/x.rs,line=7", second)
        self.assertIn("left: 1", second)
        self.assertTrue(any("test result: FAILED" in o for o in out))

    def test_compile_errors(self):
        log = ["error[E0425]: cannot find value `x` in this scope", "   --> crates/a/src/lib.rs:12:5", "    |",
               "error: could not compile `a` (lib) due to 1 previous error"]
        out = annotate.tests(log)
        self.assertEqual(len(out), 1, out)
        self.assertIn("file=crates/a/src/lib.rs,line=12", out[0])
        self.assertIn("E0425", out[0])

    def test_an_unreadable_failure_still_says_something(self):
        out = annotate.tests(["Running x", "Segmentation fault"])
        self.assertEqual(len(out), 1)
        self.assertIn("Segmentation fault", out[0])

    def test_cap(self):
        log = []
        for i in range(60):
            log += [f"---- t{i} stdout ----", f"thread 't{i}' panicked at f.rs:{i + 1}:1:", "boom", ""]
        out = annotate.tests(log)
        self.assertEqual(len(out), annotate.MAX_ANNOTATIONS)


class Ippeve(unittest.TestCase):
    def test_what_the_printer_and_the_client_said(self):
        with tempfile.TemporaryDirectory() as d:
            def w(name, text):
                with open(os.path.join(d, name), "w") as fh:
                    fh.write(text)
            w("step.txt", "print a.pdf (exit 6)")
            w("printer.log", "\n".join(f"line {i}" for i in range(40)) + "\nUnable to open listen socket\n")
            w("client.log", "axross-printer: conversion failed: x\n")
            w("spool.txt", "total 0\n")
            out = annotate.ippeve(d)
            self.assertEqual(len(out), 4, out)
            self.assertIn("print a.pdf (exit 6)", out[0])
            self.assertIn("Unable to open listen socket", out[1])
            self.assertNotIn("line 0\n", out[1])
            self.assertIn("conversion failed", out[2])


class Escape(unittest.TestCase):
    def test_escape(self):
        self.assertEqual(annotate.escape("a\nb%\r"), "a%0Ab%25%0D")
        self.assertEqual(annotate.escape_property("a:b,c"), "a%3Ab%2Cc")


if __name__ == "__main__":
    unittest.main()
