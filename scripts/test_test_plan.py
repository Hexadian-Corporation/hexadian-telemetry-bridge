import contextlib
import copy
import io
import json
import pathlib
import re
import tempfile
import unittest

import test_plan

ROOT = pathlib.Path(__file__).resolve().parent.parent
CONFIG = {
    "target_seconds": 1, "seconds_per_test": 0.5, "floor": 50, "changed_lines": 90,
    "builds": {"released": {"arguments": []}},
    "classes": [
        {"name": "alone", "runs_on": "one", "tests": "::program ", "threads": 1, "ignored": True},
        {"name": "windows", "runs_on": "other"},
    ],
    "skips": {},
}


def listing(tests: dict[str, bool]) -> dict:
    suites: dict = {}
    for test, ignored in tests.items():
        binary, name = test.split(" ", 1)
        suites.setdefault(binary, {"testcases": {}})["testcases"][name] = {"ignored": ignored}
    return {"rust-suites": suites}


TESTS = {f"a {name}": False for name in ("one", "two", "three")} | {"a::program real": True, "b x::y": False}


def report(tests: list[str], inside: str = "") -> str:
    cases = "".join(f'<testsuite name="{t.split(" ")[0]}"><testcase name="{t.split(" ")[1]}">{inside}</testcase></testsuite>' for t in tests)
    return f"<testsuites>{cases}</testsuites>"


class Plan(unittest.TestCase):
    def setUp(self):
        self.config = copy.deepcopy(CONFIG)

    def plan(self, tests=TESTS):
        return test_plan.plan(self.config, {"released": listing(tests)})

    def test_every_test_is_in_one_shard_of_its_family_and_class(self):
        planned = self.plan()
        self.assertEqual({s["id"]: (s["runs_on"], s["tests"]) for s in planned["shards"]}, {
            "released-a-alone-1": ("one", ["a::program real"]),
            "released-a-windows-1": ("other", ["a one", "a two"]),
            "released-a-windows-2": ("other", ["a three"]),
            "released-b-windows-1": ("other", ["b x::y"]),
        })
        self.assertEqual(planned, self.plan(dict(reversed(TESTS.items()))), "the order of the list changes nothing")

    def test_an_ignored_test_needs_a_class_or_a_reason(self):
        with self.assertRaisesRegex(test_plan.PlanError, "a four is marked"):
            self.plan(TESTS | {"a four": True})
        self.config["skips"] = {"a four": "it needs the game"}
        self.assertEqual(self.plan(TESTS | {"a four": True})["skipped"], {"released: a four": "it needs the game"})
        with self.assertRaisesRegex(test_plan.PlanError, "do not exist"):
            self.plan()

    def test_what_cannot_be_planned_is_refused(self):
        with self.assertRaisesRegex(test_plan.PlanError, "no tests"):
            self.plan({})
        with self.assertRaisesRegex(test_plan.PlanError, "one list"):
            test_plan.plan(self.config, {})

    def test_the_filter_names_each_test_exactly(self):
        shard = {"tests": ["a one", "a two", "b x::y"]}
        self.assertEqual(test_plan.expression(shard), "(binary_id(=a) & (test(=one) | test(=two))) | (binary_id(=b) & (test(=x::y)))")


class Gate(unittest.TestCase):
    planned = {"shards": [{"id": "s", "runs_on": "x", "tests": ["a one", "a two"]}], "skipped": {}}

    def test_only_what_was_planned_and_passed_is_accepted(self):
        judge = lambda reports: test_plan.judge(self.planned, reports)
        self.assertEqual(judge({"s": report(["a one", "a two"])}), [])
        self.assertEqual(judge({}), ["s: it left no report"])
        self.assertEqual(judge({"s": report(["a one"])}), ["s: did not run: a two"])
        self.assertEqual(judge({"s": report(["a one", "a two", "a more"])}), ["s: was not planned: a more"])
        self.assertIn("reports of nobody", judge({"s": report(["a one", "a two"]), "t": report([])})[0])
        for kind in ("failure", "error", "skipped"):
            self.assertEqual(len(judge({"s": report(["a one", "a two"], f"<{kind}/>")})), 2, kind)

    def test_a_line_counts_if_any_shard_ran_it(self):
        self.assertEqual(test_plan.coverage(["SF:a\\b\nDA:1,0\nDA:2,1", "SF:a/b\nDA:1,3\nDA:3,0\nDA:4,0"]), 50)
        with self.assertRaises(test_plan.PlanError):
            test_plan.coverage([])

    def test_the_command_fails_with_what_is_missing(self):
        with tempfile.TemporaryDirectory() as folder:
            root = pathlib.Path(folder)
            (root / "plan.json").write_text(json.dumps(self.planned), encoding="utf-8")
            (root / "r" / "s").mkdir(parents=True)
            (root / "r" / "s" / "lcov.info").write_text("SF:a\nDA:1,1", encoding="utf-8")
            for tests, code in ((["a one", "a two"], 0), (["a one"], 1)):
                (root / "r" / "s" / "junit.xml").write_text(report(tests), encoding="utf-8")
                said = io.StringIO()
                with contextlib.redirect_stdout(said):
                    self.assertEqual(test_plan.main(["gate", "--plan", str(root / "plan.json"), "--results", str(root / "r")]), code)
                self.assertIn("Coverage of all lines: 100.0 %", said.getvalue())


class Workflows(unittest.TestCase):
    """The rules that keep the tests inside the plan, and this public repository apart from everything else."""

    files = {path.name: path.read_text(encoding="utf-8") for path in (ROOT / ".github" / "workflows").glob("*.yml")}

    def test_the_configuration_is_valid(self):
        self.assertGreaterEqual(test_plan.load()["changed_lines"], 90)

    def test_no_test_runs_outside_the_plan(self):
        # The tests of the planner itself, which the plan cannot hold.
        own = "python3 -m unittest discover -s scripts"
        runs = re.compile(r"cargo (?:llvm-cov )?(?:test|nextest run|nextest --)|cargo llvm-cov (?!nextest-archive|--)|unittest|pytest")
        for name, text in self.files.items():
            shard = "cargo llvm-cov nextest --archive-file"
            lines = [line for line in text.splitlines() if runs.search(line) and own not in line]
            self.assertEqual([line for line in lines if shard not in line], [], name)
            self.assertEqual(len(lines), 1 if name == "ci.yml" else 0, name)

    def test_nothing_private_and_nothing_loose(self):
        for name, text in self.files.items():
            for word in ("pull_request_target", "max-parallel", "self-hosted", "secrets.", "secrets:"):
                self.assertNotIn(word, text, name)
            for label in re.findall(r"runs-on: (.+)", text):
                self.assertRegex(label, r"^(windows-latest|ubuntu-latest|\$\{\{ matrix\.shard\.runs_on \}\})$", name)
            for used in re.findall(r"uses: (.+)", text):
                self.assertRegex(used, r"^(actions/[a-z-]+@[0-9a-f]{40} # v\S+|\./\.github/actions/[a-z-]+)$", name)
            self.assertRegex(text, r"(?m)^permissions:\n  contents: read$", name)
        for kind in test_plan.load()["classes"]:
            self.assertIn(kind["runs_on"], ("windows-latest", "ubuntu-latest"))


if __name__ == "__main__":
    unittest.main()
