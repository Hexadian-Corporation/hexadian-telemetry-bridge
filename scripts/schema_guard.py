"""Checks that the vendored telemetry schema is the official one and that a change of it was reviewed.

    python scripts/schema_guard.py            fails on any difference
    python scripts/schema_guard.py --accept   records that the tag and the builds were reviewed

`--accept` is for a person who has run this program against each build in `sdk.toml`.
"""

import hashlib
import json
import re
import sys
import tomllib
import urllib.request
from collections.abc import Callable
from pathlib import Path

SDK = "https://raw.githubusercontent.com/cig-oss/starcitizen-sdk"
PROTOS = ["sc/game/telemetry/v1/api.proto", "sc/game/telemetry/v1/types.proto"]
# Path here, path in the SDK.
COPIES = {
    **{f"crates/schema/proto/{p}": f"crates/sc-telemetry-proto/proto/{p}" for p in PROTOS},
    "licenses/starcitizen-sdk/LICENSE": "LICENSE",
    "licenses/starcitizen-sdk/NOTICE": "NOTICE",
}


def download(tag: str, path: str) -> bytes:
    with urllib.request.urlopen(f"{SDK}/{tag}/{path}", timeout=30) as answer:
        return answer.read()


def fingerprint(sdk: dict) -> str:
    """Of what a person must review: the tag, the schema and the builds."""
    reviewed = json.dumps([sdk["tag"], sdk["schema"], sdk["builds"]])
    return hashlib.sha256(reviewed.encode()).hexdigest()


def problems(root: Path, fetch: Callable[[str, str], bytes] = download) -> list[str]:
    sdk = tomllib.loads((root / "crates/schema/sdk.toml").read_text("utf-8"))
    tag = sdk["tag"]
    found = []

    if not sdk["builds"] or not all(re.fullmatch(r"\d+\.\d+\.\d+", b) for b in sdk["builds"]):
        found.append("sdk.toml: `builds` must be a list of three-number versions")
    if sdk["reviewed"] != fingerprint(sdk):
        found.append("sdk.toml: the tag or the builds changed without a review (--accept)")

    cargo = tomllib.loads((root / "Cargo.toml").read_text("utf-8"))
    for name, source in cargo["workspace"]["dependencies"].items():
        if name.startswith("sc-telemetry-") and source.get("tag") != tag:
            found.append(f"Cargo.toml: {name} is not at the tag {tag}")

    for here, there in COPIES.items():
        ours = (root / here).read_bytes().replace(b"\r\n", b"\n")
        if ours != fetch(tag, there).replace(b"\r\n", b"\n"):
            found.append(f"{here}: differs from the official file at {tag}")

    expected = {root / "crates/schema/proto" / p for p in PROTOS}
    for extra in set((root / "crates/schema/proto").rglob("*.proto")) - expected:
        found.append(f"{extra.relative_to(root).as_posix()}: is not a file of the SDK")
    return found


def accept(root: Path) -> None:
    path = root / "crates/schema/sdk.toml"
    text = path.read_text("utf-8")
    # The comment tells secret scanners that a fingerprint is not a secret.
    line = f'reviewed = "{fingerprint(tomllib.loads(text))}" # pragma: allowlist secret'
    path.write_text(re.sub(r"(?m)^reviewed = .*$", line, text), "utf-8", newline="\n")


def main(arguments: list[str]) -> int:
    root = Path(__file__).resolve().parent.parent
    if arguments == ["--accept"]:
        accept(root)
    elif arguments:
        print(__doc__)
        return 2
    found = problems(root)
    for problem in found:
        print(problem)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
