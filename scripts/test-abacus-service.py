#!/usr/bin/python3
"""The service of Tabula Abacus, from outside: what goes in, what comes out, and what stops it.

Most of its algebra is tested by `cargo test`, from typed text to written answers. See
src/abacus/examples.txt.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SERVICE = ROOT / "scripts" / "abacus-service.py"


def number(value):
    return ["#", str(value)]


def name(text):
    return ["$", text]


class Helper:
    def __init__(self, seconds="30", **environment):
        self.process = subprocess.Popen(
            [sys.executable, SERVICE], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
            stderr=subprocess.DEVNULL, env={**os.environ, "TABULA_ABACUS_SECONDS": seconds, **environment})

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.stdin.close()
        self.process.wait(5)
        self.process.stdout.close()

    def event(self):
        return json.loads(self.process.stdout.readline())

    def send(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()

    def work(self, expression, identifier=1, angle="radian", values=None, functions=None):
        self.send(json.dumps({"do": "work", "id": identifier, "input": expression, "angle": angle,
                              "values": values or {}, "functions": functions or {}}))


class ServiceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with Helper() as helper:
            if helper.event()["event"] != "ready":
                raise unittest.SkipTest("python3-sympy is not installed")

    def helper(self, *arguments, **environment):
        helper = Helper(*arguments, **environment)
        self.addCleanup(helper.__exit__)
        self.assertEqual(helper.event()["event"], "ready")
        return helper

    def test_an_exact_answer_comes_with_its_decimals(self):
        helper = self.helper()
        helper.work(["+", ["/", number(1), number(3)], ["/", number(1), number(6)]], 7)
        event = helper.event()
        self.assertEqual((event["event"], event["id"], event["decimal"]), ("done", 7, False))
        self.assertEqual(event["exact"], ["/", number(1), number(2)])
        self.assertEqual(event["near"], number("0.5"))
        helper.work(["*", number("0.5"), number(3)])
        self.assertTrue(helper.event()["decimal"])

    def test_what_is_stored_is_used(self):
        helper = self.helper()
        helper.work(["f", name("a")], values={"a": number(4)},
                    functions={"f": [["x"], ["^", name("x"), number(2)]]})
        self.assertEqual(helper.event()["exact"], number(16))
        helper.work(["sin", number(30)], angle="degree")
        self.assertEqual(helper.event()["exact"], ["/", number(1), number(2)])

    def test_functions_that_never_end_are_an_error(self):
        helper = self.helper()
        helper.work(["f", number(1)], functions={"f": [["x"], ["g", name("x")]], "g": [["x"], ["f", name("x")]]})
        self.assertEqual(helper.event()["event"], "failed")
        helper.work(name("a"), values={"a": ["+", name("a"), number(1)]})
        self.assertIn(helper.event()["event"], ("done", "failed"))

    def test_input_is_never_run_as_a_program(self):
        helper = self.helper()
        with tempfile.TemporaryDirectory() as folder:
            mark = Path(folder) / "ran"
            code = f"__import__('os').system('touch {mark}')"
            for expression in (name(code), number(code), [code, number(1)], ["\"", code], ["$", ["#", code]], [], 3, None):
                helper.work(expression)
                self.assertIn(helper.event()["event"], ("done", "failed"))
            self.assertFalse(mark.exists())

    def test_nonsense_does_not_end_it(self):
        helper = self.helper()
        for line in ("nonsense", "{}", "[1]", '{"do": "dance"}'):
            helper.send(line)
        helper.work(["+", number(1), number(1)])
        self.assertEqual(helper.event()["exact"], number(2))

    def test_a_long_calculation_can_be_stopped(self):
        # Two prime numbers that take far longer than a minute to find.
        hard = ["factor", number((10**24 + 7) * (10**25 + 13))]
        helper = self.helper()
        helper.work(hard, 1)
        helper.work(number(1), 2)
        time.sleep(0.5)
        helper.send('{"do": "stop"}')
        event = helper.event()
        self.assertEqual((event["id"], event["event"], event["message"]), (1, "failed", "Stopped."))
        helper.work(["+", number(1), number(1)], 3)
        self.assertEqual(helper.event()["id"], 3)
        helper = self.helper("0.5")
        helper.work(hard)
        self.assertEqual(helper.event()["message"], "This takes too long.")

    def test_it_ends_with_the_shell(self):
        helper = self.helper()
        helper.work(["factor", number((10**24 + 7) * (10**25 + 13))])
        time.sleep(0.3)
        helper.process.stdin.close()
        self.assertEqual(helper.process.wait(5), 0)

    def test_the_catalog_has_no_function_that_is_unknown_here(self):
        catalog = (ROOT / "src/abacus/catalog.rs").read_text()
        offered = set(re.findall(r'entry\("(\w+)"', catalog))
        known = set(json.loads(subprocess.check_output([sys.executable, SERVICE, "--names"], text=True)))
        self.assertGreater(len(offered), 90)
        self.assertEqual(offered - known, set())

    def test_it_says_when_sympy_is_missing(self):
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "sympy.py").write_text("raise ImportError('none')")
            with Helper(PYTHONPATH=folder) as helper:
                event = helper.event()
                self.assertEqual(event["event"], "missing")
                self.assertIn("python3-sympy", event["message"])


if __name__ == "__main__":
    unittest.main()
