"""Makes the package that Windows installs, from a program of `build_release.py`.

    python scripts/package.py --program <file> --out <folder> [--version 1.2.3] [--store] [--tag v1.2.3]

`--store` refuses the values for tests and a version 0, which the Store does not take. `--tag` refuses a
tag that is not the version. The package is not signed: the Store signs it.
"""

import argparse
import json
import pathlib
import re
import shutil
import subprocess
import sys
import tomllib
from xml.sax.saxutils import escape

ROOT = pathlib.Path(__file__).resolve().parent.parent
KITS = pathlib.Path("C:/Program Files (x86)/Windows Kits/10/bin")
LICENCES = re.compile(r"(?i)^(licen[cs]e|copying|notice|copyright)")
OTHERS = ROOT / "licenses" / "third-party"
CRATE = "hexadian-telemetry-bridge"


class PackageError(Exception):
    """The package cannot be made."""


def check_tag(tag: str, version: str) -> None:
    if tag != f"v{version}":
        raise PackageError(f"the tag {tag} is not v{version}, the version of Cargo.toml")


def manifest(template: str, identity: dict, version: str, store: bool) -> str:
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise PackageError("the version is not three numbers")
    if store and not identity["store"]:
        raise PackageError("packaging/identity.toml still has the values for tests")
    if store and version.startswith("0."):
        raise PackageError("the Store takes no version 0")
    values = {key: identity[key] for key in ("name", "publisher", "publisher_name")} | {"version": f"{version}.0"}
    for key, value in values.items():
        template = template.replace(f"{{{key}}}", escape(value, {'"': "&quot;"}))
    return template


def linked(metadata: dict) -> list[dict]:
    """The packages of others whose code is in the program."""
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    waiting = [key for key, package in packages.items() if package["name"] == CRATE]
    seen = set(waiting)
    while waiting:
        for dependency in nodes[waiting.pop()]["deps"]:
            normal = any(kind["kind"] is None for kind in dependency["dep_kinds"])
            if normal and dependency["pkg"] not in seen:
                seen.add(dependency["pkg"])
                waiting.append(dependency["pkg"])
    others = [packages[key] for key in seen if packages[key]["source"]]
    return sorted(others, key=lambda package: (package["name"], package["version"]))


def third_party(packages: list[dict]) -> str:
    """The licences of those packages, each text once."""
    texts: dict[str, list[str]] = {}
    for package in packages:
        name = f"{package['name']} {package['version']}"
        folder = pathlib.Path(package["manifest_path"]).parent
        files = {path for path in folder.iterdir() if path.is_file() and LICENCES.match(path.name)}
        if package["license_file"]:
            files.add((folder / package["license_file"]).resolve())
        if not files:  # it forgot to bring it: the one of its repository is here
            files = set((OTHERS / package["name"]).glob("*"))
        if not files:
            raise PackageError(f"{name} brings no licence: add the one of its repository to licenses/third-party/{package['name']}")
        for path in sorted(files):
            text = path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
            texts.setdefault(text, []).append(name)
    line = "=" * 80
    return "\n\n".join(f"{line}\n{', '.join(names)}\n{line}\n\n{text}" for text, names in texts.items()) + "\n"


def library() -> pathlib.Path:
    """The licences of the standard library of Rust, which is linked too. The compiler brings them."""
    root = subprocess.run(["rustc", "--print", "sysroot"], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()
    path = pathlib.Path(root) / "share/doc/rust/COPYRIGHT-library.html"
    if not path.is_file():
        raise PackageError("this compiler does not bring the licences of its library")
    return path


def payload(folder: pathlib.Path, program: pathlib.Path, manifest_text: str, licences: str, rust: pathlib.Path) -> None:
    """Every file of the package, and no other."""
    shutil.copytree(ROOT / "packaging" / "images", folder / "images")
    shutil.copytree(ROOT / "licenses", folder / "licenses")
    for name in ("LICENSE", "NOTICE"):
        shutil.copyfile(ROOT / name, folder / f"{name}.txt")
    (folder / "THIRD-PARTY.txt").write_text(licences, encoding="utf-8", newline="\n")
    (folder / "AppxManifest.xml").write_text(manifest_text, encoding="utf-8", newline="\n")
    shutil.copyfile(rust, folder / "RUST-LIBRARY.html")
    shutil.copyfile(program, folder / f"{CRATE}.exe")


def tool(name: str) -> pathlib.Path:
    found = sorted(KITS.glob(f"10.*/x64/{name}"), key=lambda path: [int(part) for part in path.parts[-3].split(".")])
    if not found:
        raise PackageError(f"{name} of the Windows SDK is not installed")
    return found[-1]


def main(arguments: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--program", type=pathlib.Path, required=True)
    parser.add_argument("--out", type=pathlib.Path, required=True)
    parser.add_argument("--version")
    parser.add_argument("--store", action="store_true")
    parser.add_argument("--tag")
    options = parser.parse_args(arguments)
    try:
        cargo = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        version = options.version or cargo["workspace"]["package"]["version"]
        if options.tag is not None:
            check_tag(options.tag, version)
        identity = tomllib.loads((ROOT / "packaging" / "identity.toml").read_text(encoding="utf-8"))
        template = (ROOT / "packaging" / "AppxManifest.xml").read_text(encoding="utf-8")
        text = manifest(template, identity, version, options.store)
        metadata = json.loads(subprocess.run(
            ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"],
            cwd=ROOT, check=True, stdout=subprocess.PIPE,
        ).stdout)
        folder = options.out / f"payload-{version}"
        folder.mkdir(parents=True)
        payload(folder, options.program, text, third_party(linked(metadata)), library())
        package = options.out / f"{CRATE}-{version}.msix"
        done = subprocess.run([tool("makeappx.exe"), "pack", "/d", folder, "/p", package, "/o"], capture_output=True, text=True, check=False)
        if done.returncode:
            raise PackageError(f"makeappx refused the package:\n{done.stdout[-2000:]}{done.stderr[-2000:]}")
        print(package)
        return 0
    except (PackageError, subprocess.CalledProcessError) as error:
        print(f"package: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
