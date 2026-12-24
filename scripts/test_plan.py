"""Splits the tests into shards, and judges what the shards did.

    test_plan.py builds                         the ways of compiling, as a matrix
    test_plan.py changed-lines                  the coverage that the changed lines need
    test_plan.py plan --lists <folder>          the shards, from the `<build>.json` lists of cargo nextest
    test_plan.py filter --plan <file> --shard X the tests of a shard, for cargo nextest
    test_plan.py gate --plan <file> --results <folder>
                                                fails unless every planned test ran and passed

`.github/test-plan.toml` is the configuration.
"""

import argparse
import json
import math
import pathlib
import re
import sys
import tomllib
import xml.etree.ElementTree as ElementTree

CONFIG = pathlib.Path(__file__).resolve().parent.parent / ".github" / "test-plan.toml"


class PlanError(Exception):
    """The tests cannot be planned, or did not do what was planned."""


def load(path: pathlib.Path = CONFIG) -> dict:
    config = tomllib.loads(path.read_text(encoding="utf-8"))
    classes = config["classes"]
    if [one["name"] for one in classes if "tests" not in one] != [classes[-1]["name"]]:
        raise PlanError("only the last class has no `tests`, and takes the rest")
    return config


def collected(listing: dict) -> dict[str, bool]:
    """Every test of a list of cargo nextest, and whether it is marked `#[ignore]`."""
    return {
        f"{binary} {test}": case["ignored"]
        for binary, suite in listing["rust-suites"].items()
        for test, case in suite["testcases"].items()
    }


def plan(config: dict, lists: dict[str, dict]) -> dict:
    """The shards of each build. The same tests always give the same plan."""
    if set(lists) != set(config["builds"]):
        raise PlanError("there is not one list of tests for each build")
    shards, skipped = [], {}
    everything = set()
    for build, listing in sorted(lists.items()):
        groups: dict[tuple[str, str], list[str]] = {}
        tests = collected(listing)
        everything |= set(tests)
        for test, ignored in sorted(tests.items()):
            if test in config["skips"]:
                skipped[f"{build}: {test}"] = config["skips"][test]
                continue
            kind = next(one for one in config["classes"] if re.search(one.get("tests", ""), test))
            if ignored and not kind.get("ignored"):
                raise PlanError(f"{test} is marked `#[ignore]`: the class {kind['name']} does not run it, and [skips] does not say why")
            groups.setdefault((test.split("::")[0].split(" ")[0], kind["name"]), []).append(test)
        for (family, name), members in sorted(groups.items()):
            kind = next(one for one in config["classes"] if one["name"] == name)
            count = math.ceil(len(members) * config["seconds_per_test"] / config["target_seconds"])
            for number in range(count):
                shards.append({
                    "id": f"{build}-{family.removeprefix('hexadian-telemetry-')}-{name}-{number + 1}",
                    "build": build,
                    "runs_on": kind["runs_on"],
                    "threads": kind.get("threads", 0),
                    "tests": members[number::count],
                })
    if unknown := set(config["skips"]) - everything:
        raise PlanError(f"[skips] names tests that do not exist: {sorted(unknown)}")
    if not shards:
        raise PlanError("there are no tests")
    return {"shards": shards, "skipped": skipped}


def expression(shard: dict) -> str:
    """The tests of a shard as a filter of cargo nextest."""
    binaries: dict[str, list[str]] = {}
    for test in shard["tests"]:
        binary, name = test.split(" ", 1)
        binaries.setdefault(binary, []).append(f"test(={name})")
    return " | ".join(f"(binary_id(={binary}) & ({' | '.join(names)}))" for binary, names in sorted(binaries.items()))


def ran(report: str) -> tuple[set[str], set[str]]:
    """The tests that a JUnit report says that passed, and the ones that did not."""
    good, bad = set(), set()
    for suite in ElementTree.fromstring(report).iter("testsuite"):
        for case in suite.iter("testcase"):
            failed = any(case.find(kind) is not None for kind in ("failure", "error", "skipped"))
            (bad if failed else good).add(f"{suite.get('name')} {case.get('name')}")
    return good, bad


def judge(planned: dict, reports: dict[str, str]) -> list[str]:
    """What the shards did not do as planned."""
    found = []
    for shard in planned["shards"]:
        if shard["id"] not in reports:
            found.append(f"{shard['id']}: it left no report")
            continue
        good, bad = ran(reports[shard["id"]])
        wanted = set(shard["tests"])
        found += [f"{shard['id']}: did not pass: {test}" for test in sorted(bad)]
        found += [f"{shard['id']}: did not run: {test}" for test in sorted(wanted - good - bad)]
        found += [f"{shard['id']}: was not planned: {test}" for test in sorted((good | bad) - wanted)]
    if extra := set(reports) - {shard["id"] for shard in planned["shards"]}:
        found.append(f"reports of nobody: {sorted(extra)}")
    return found


def coverage(reports: list[str]) -> float:
    """The part of the lines that some shard ran, in percent."""
    lines: dict[tuple[str, str], int] = {}
    for report in reports:
        source = ""
        for row in report.splitlines():
            if row.startswith("SF:"):
                source = row[3:].replace("\\", "/")
            elif row.startswith("DA:"):
                line, hits = row[3:].split(",")[:2]
                lines[source, line] = max(lines.get((source, line), 0), int(hits))
    if not lines:
        raise PlanError("no coverage was measured")
    return 100 * sum(hits > 0 for hits in lines.values()) / len(lines)


def summary(planned: dict, percent: float, found: list[str]) -> str:
    rows = [f"| {shard['id']} | {shard['runs_on']} | {len(shard['tests'])} |" for shard in planned["shards"]]
    skipped = [f"- {test}: {why}" for test, why in planned["skipped"].items()] or ["- none"]
    problems = [f"- {problem}" for problem in found] or ["- none"]
    return "\n".join([
        "## Tests", "", "| Shard | Runs on | Tests |", "|---|---|---|", *rows, "",
        f"Coverage of all lines: {percent:.1f} %", "", "Skipped on purpose:", "", *skipped, "", "Problems:", "", *problems, "",
    ])


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("builds")
    commands.add_parser("changed-lines")
    make = commands.add_parser("plan")
    make.add_argument("--lists", type=pathlib.Path, required=True)
    pick = commands.add_parser("filter")
    pick.add_argument("--shard", required=True)
    gate = commands.add_parser("gate")
    gate.add_argument("--results", type=pathlib.Path, required=True)
    for command in (pick, gate):
        command.add_argument("--plan", type=pathlib.Path, required=True)
    options = parser.parse_args(arguments)
    try:
        config = load()
        if options.command == "builds":
            print(json.dumps([{"name": name, "arguments": " ".join(build["arguments"])} for name, build in config["builds"].items()]))
        elif options.command == "changed-lines":
            print(config["changed_lines"])
        elif options.command == "plan":
            lists = {path.stem: json.loads(path.read_text(encoding="utf-8")) for path in options.lists.glob("*.json")}
            print(json.dumps(plan(config, lists)))
        else:
            planned = json.loads(options.plan.read_text(encoding="utf-8"))
            if options.command == "filter":
                print(expression(next(shard for shard in planned["shards"] if shard["id"] == options.shard)))
                return 0
            read = {
                suffix: {path.parent.name: path.read_text(encoding="utf-8") for path in options.results.glob(f"*/{suffix}")}
                for suffix in ("junit.xml", "lcov.info")
            }
            found = judge(planned, read["junit.xml"])
            percent = coverage(list(read["lcov.info"].values()))
            if percent < config["floor"]:
                found.append(f"coverage of {percent:.1f} %, under {config['floor']} %")
            print(summary(planned, percent, found))
            return 1 if found else 0
    except PlanError as error:
        print(f"test plan: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
