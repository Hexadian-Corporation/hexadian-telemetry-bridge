import contextlib
import copy
import io
import json
import pathlib
import re
import tempfile
import tomllib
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


    def test_only_the_last_class_takes_the_rest(self):
        rest, named = '[[classes]]\nname = "rest"\n', '[[classes]]\nname = "named"\ntests = "x"\n'
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / "plan.toml"
            path.write_text(named + rest, encoding="utf-8")
            self.assertEqual(len(test_plan.load(path)["classes"]), 2)
            for wrong in (rest + named, named, rest + rest):
                path.write_text(wrong, encoding="utf-8")
                with self.assertRaisesRegex(test_plan.PlanError, "only the last"):
                    test_plan.load(path)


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
        self.assertEqual(test_plan.coverage([]), 0)

    def test_the_command_fails_with_what_is_missing(self):
        with tempfile.TemporaryDirectory() as folder:
            root = pathlib.Path(folder)
            (root / "plan.json").write_text(json.dumps(self.planned), encoding="utf-8")
            (root / "r" / "s").mkdir(parents=True)
            both, low = ["a one", "a two"], "DA:2,0"
            for tests, lines, code, words in (
                (both, "", 0, "Coverage of all lines: 100.0 %"), (["a one"], "", 1, "did not run: a two"),
                (both, low, 1, "coverage of 50.0 %, under 85 %"), ([], None, 1, "did not run: a one"),
            ):
                (root / "r" / "s" / "lcov.info").write_text("" if lines is None else f"SF:a\nDA:1,1\n{lines}", encoding="utf-8")
                (root / "r" / "s" / "junit.xml").write_text(report(tests), encoding="utf-8")
                said = io.StringIO()
                with contextlib.redirect_stdout(said):
                    self.assertEqual(test_plan.main(["gate", "--plan", str(root / "plan.json"), "--results", str(root / "r")]), code)
                self.assertIn(words, said.getvalue())


CARGO_TESTS = re.compile(r"\bcargo\s(?:.*\s)?(?:test|t|bench|nextest|llvm-cov)(?:\s|$)")
OTHER_TESTS = re.compile(r"unittest|pytest|\bscripts/test_(?!plan\.py)\w+")
SHARD = "cargo llvm-cov nextest --archive-file "
ALLOWED = (
    SHARD, "cargo llvm-cov nextest-archive ", "cargo nextest list ",
    # The tests of the scripts, which the plan cannot hold, and the one of the installed package, which
    # changes the computer where it runs.
    "python3 -m unittest discover -s scripts", "scripts/test_install.ps1 ",
)
LABELS = ("windows-latest", "ubuntu-latest", "${{ matrix.shard.runs_on }}")


def stray(text: str) -> list[str]:
    """The lines of a workflow that run tests outside the plan."""
    lines = text.replace("\\\n", " ").splitlines()
    return [line for line in lines if (CARGO_TESTS.search(line) or OTHER_TESTS.search(line)) and not any(one in line for one in ALLOWED)]


def loose(text: str) -> list[str]:
    """The lines of a workflow that a public repository cannot have."""
    words = ("pull_request_target", "max-parallel", "self-hosted", "secrets.", "secrets:", "secrets[")
    used = re.compile(r"uses: (actions/[a-z-]+@[0-9a-f]{40} # v\S+|\./\.github/actions/[a-z-]+)$")
    return [
        line for line in text.splitlines()
        if any(word in line for word in words)
        or ("runs-on" in line and line.strip() not in [f"runs-on: {label}" for label in LABELS])
        or ("uses:" in line and not used.search(line))
    ]


def permissions(text: str) -> list[str]:
    """Each block of permissions, with its lines joined: everything that is deeper than its first line."""
    found: list[str] = []
    depth = None
    for line in re.sub(r"(?m)(^|\s)#.*$", "", text).splitlines():
        indent = len(line) - len(line.lstrip())
        if re.match(r"\s*[\"']?permissions\b", line):
            depth = indent
            found.append(line.strip())
        elif depth is not None and line.strip():
            if indent > depth:
                found[-1] += f" {line.strip()}"
            else:
                depth = None
    return found


class Workflows(unittest.TestCase):
    """The rules that keep the tests inside the plan, and this public repository apart from everything else."""

    workflows = {path.name: path.read_text(encoding="utf-8") for path in (ROOT / ".github" / "workflows").glob("*.y*ml")}
    files = workflows | {
        path.parent.name: path.read_text(encoding="utf-8") for path in (ROOT / ".github" / "actions").rglob("action.y*ml")
    }

    def test_the_configuration_is_valid(self):
        self.assertGreaterEqual(test_plan.load()["changed_lines"], 90)

    def test_no_test_runs_outside_the_plan(self):
        for name, text in self.files.items():
            self.assertEqual(stray(text), [], name)
            self.assertEqual(text.count(SHARD), 1 if name == "ci.yml" else 0, name)

    def test_the_guard_of_the_plan_sees_every_way(self):
        for line in (
            "cargo test", "cargo t", "cargo --locked test -p x", "cargo +stable test", "cargo nextest run", "cargo nextest r",
            "cargo llvm-cov --locked --lcov --output-path lcov.info", "cargo llvm-cov --workspace", "cargo \\\n  test",
            "python -m pytest", "python3 -m unittest x", "scripts/test_other.ps1",
        ):
            self.assertEqual(len(stray(f"run: {line}")), 1, line)
        for line in ("cargo clippy --all-targets", "cargo fmt --check", "python3 scripts/test_plan.py plan", "cargo-nextest.zip"):
            self.assertEqual(stray(f"run: {line}"), [], line)

    def test_the_plan_has_every_kind_of_test(self):
        # The plan comes from cargo nextest, which does not see the examples of the documentation.
        for crate in (ROOT / "crates").glob("*/Cargo.toml"):
            library = tomllib.loads(crate.read_text(encoding="utf-8")).get("lib", {})
            self.assertIs(library.get("doctest"), False, crate.parent.name)

    def test_nothing_private_and_nothing_loose(self):
        for name, text in self.files.items():
            self.assertEqual(loose(text), [], name)
        for kind in test_plan.load()["classes"]:
            self.assertIn(kind["runs_on"], LABELS[:2])
        for line in (
            "runs-on:", "runs-on: [self-hosted]", "runs-on: other", 'runs-on: "windows-latest"', "- uses: actions/checkout@v7",
            "- uses: someone/action@" + "a" * 40 + " # v1", "X: ${{ secrets.X }}", "secrets: inherit", "pull_request_target:",
        ):
            self.assertEqual(len(loose(f"    {line}\n")), 1, line)

    def test_only_a_release_may_write(self):
        reads = "permissions: contents: read"
        self.assertEqual({name: permissions(text) for name, text in self.workflows.items()}, {
            "ci.yml": [reads],
            "release.yml": [reads, f"{reads} id-token: write attestations: write", "permissions: contents: write"],
        })
        for hidden in ("  # why\n  contents: write", "  contents: read # why\n  contents: write", "  'contents': write", "\n  contents: write"):
            self.assertIn("write", permissions(f"permissions:\n{hidden}\njobs:\n")[0], hidden)
        self.assertEqual(permissions("    permissions: write-all\n"), ["permissions: write-all"])

    def test_the_gate_needs_every_job(self):
        text = self.workflows["ci.yml"]
        jobs = re.findall(r"(?m)^  ([\w-]+):(?:\s+#.*)?$", text[text.index("\njobs:\n"):])
        needs = re.search(r"(?m)^    needs: \[(.+)\]$", text[text.index("\n  test:\n"):])[1].split(", ")
        self.assertEqual(sorted([*needs, "test"]), sorted(jobs))
        self.assertTrue(text.endswith('''
      - name: Everything before ended well
        if: always()
        env:
          RESULTS: ${{ toJSON(needs) }}
        run: |
          jq -r 'to_entries[] | "\\(.key): \\(.value.result)"' <<< "$RESULTS" | tee results.txt
          if grep -v ': success$' results.txt; then exit 1; fi
'''))

    def test_a_release_refuses_what_is_not_ready(self):
        text = self.workflows["release.yml"]
        self.assertIn('package.py --store --tag "$GITHUB_REF_NAME" ', text)
        self.assertRegex(text, r'if ! git merge-base --is-ancestor "\$GITHUB_SHA" origin/main; then\n.+\n +exit 1\n')


if __name__ == "__main__":
    unittest.main()
