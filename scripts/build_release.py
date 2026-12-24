"""Builds the program that is released, the same bytes on any computer with the same tools, and checks it.

    python scripts/build_release.py --out <folder>
"""

import argparse
import hashlib
import os
import pathlib
import re
import shutil
import struct
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TRIPLE = "x86_64-pc-windows-msvc"
PROGRAM = "hexadian-telemetry-bridge.exe"
TOOLS = "BUILT-WITH.txt"
KITS = pathlib.Path("C:/Program Files (x86)/Windows Kits/10/Lib")
SYSTEM_FOLDER_ONLY = 0x800  # LOAD_LIBRARY_SEARCH_SYSTEM32
LOAD_CONFIG = 10
IMPORTS = 1


def flags(root: pathlib.Path, target: pathlib.Path, home: pathlib.Path, rustup: pathlib.Path) -> list[str]:
    """What makes the bytes depend on the sources alone. Of two rules for a path, the last one wins."""
    remaps = [(rustup, "/rustup"), (home, "/cargo"), (root, "/source"), (target, "/target")]
    return [
        *(f"--remap-path-prefix={path}={name}" for path, name in remaps),
        "-Ctarget-feature=+crt-static",  # nothing to install beside the program
        "-Clink-arg=/Brepro",  # a hash of the contents instead of the time
        "-Clink-arg=/PDBALTPATH:%_PDB%",
        f"-Clink-arg=/DEPENDENTLOADFLAG:{SYSTEM_FOLDER_ONLY:#x}",  # no library from the folder of the program
    ]


class BuildError(Exception):
    """What was used to build cannot be known."""


class Program:
    """The few parts of a 64-bit Windows program that the checks look at."""

    def __init__(self, data: bytes):
        self.data = data
        pe = struct.unpack_from("<I", data, 0x3C)[0]
        if data[:2] != b"MZ" or data[pe : pe + 4] != b"PE\0\0":
            raise ValueError("not a Windows program")
        count, size = struct.unpack_from("<H12xH", data, pe + 6)
        optional = pe + 24
        if struct.unpack_from("<H", data, optional)[0] != 0x20B:
            raise ValueError("not a 64-bit program")
        self.linker = (data[optional + 2], data[optional + 3])
        self.directories = optional + 112
        self.sections = [struct.unpack_from("<4I", data, optional + size + 40 * i + 8) for i in range(count)]

    def _offset(self, address: int) -> int:
        for _, start, length, raw in self.sections:
            if start <= address < start + length:
                return raw + address - start
        raise ValueError("an address outside the program")

    def _directory(self, index: int) -> int | None:
        address = struct.unpack_from("<I", self.data, self.directories + 8 * index)[0]
        return self._offset(address) if address else None

    def load_flags(self) -> int:
        at = self._directory(LOAD_CONFIG)
        return struct.unpack_from("<H", self.data, at + 0x4E)[0] if at else 0

    def libraries(self) -> list[str]:
        names, at = [], self._directory(IMPORTS)
        while at and (name := struct.unpack_from("<I", self.data, at + 12)[0]):
            start = self._offset(name)
            names.append(self.data[start : self.data.index(b"\0", start)].decode().lower())
            at += 20
        return names


LOCAL_PATH = re.compile(rb"(?i)[a-z]:[\\/](?:users|a|actions-runner|_work)[\\/][^\0]{0,60}|[\\/]users[\\/][^\0]{0,60}")


def problems(data: bytes, private: list[str]) -> list[str]:
    """Why this program cannot be released. It never repeats a path that it finds."""
    program = Program(data)
    found = []
    if program.load_flags() != SYSTEM_FOLDER_ONLY:
        found.append("it would load libraries from other folders than the one of the system")
    if extra := [name for name in program.libraries() if name.startswith(("vcruntime", "msvcp", "ucrtbase", "api-ms-win-crt"))]:
        found.append(f"it needs {', '.join(extra)}")
    lower = data.lower()
    paths = {form.lower().encode() for path in private for form in (path, path.replace("\\", "/"))}
    if LOCAL_PATH.search(data) or any(path in lower for path in paths):
        found.append("it holds a path of the computer that built it")
    # The first proves that the search finds the calls that are there.
    if b"GameTelemetryService/TelemetryStream" not in data:
        found.append("the call that reads the game is not found")
    if b"GameTelemetryService/TriggerGameAction" in data:
        found.append("it could make the game act")
    return found


def linkers() -> list[str]:
    """The versions of the linker that are installed."""
    finder = pathlib.Path(os.environ.get("ProgramFiles(x86)", "C:/Program Files (x86)")) / "Microsoft Visual Studio/Installer/vswhere.exe"
    if not finder.exists():
        raise BuildError("the finder of Visual Studio is not installed")
    pattern = "VC/Tools/MSVC/*/bin/Hostx64/x64/link.exe"
    found = subprocess.run([finder, "-latest", "-products", "*", "-find", pattern], capture_output=True, text=True, check=False)
    if found.returncode:
        raise BuildError(f"the finder of Visual Studio failed: {found.stdout}{found.stderr}")
    return re.findall(r"MSVC\\([\d.]+)\\", found.stdout)


def used(linker: tuple[int, int], installed: list[str]) -> str:
    """The whole version of the linker that a program says that made it: it changes the bytes."""
    found = [version for version in installed if version.split(".")[:2] == [str(linker[0]), f"{linker[1]:02}"]]
    if len(found) != 1:
        raise BuildError(f"the linker {linker[0]}.{linker[1]:02} is not one of the installed ones: {', '.join(installed)}")
    return found[0]


def windows_sdk(kits: pathlib.Path) -> str:
    """The version of the Windows SDK, whose C library is linked into the program: the newest is used."""
    found = [path.parts[-4] for path in kits.glob("10.*/ucrt/x64/libucrt.lib")]
    if not found:
        raise BuildError("the Windows SDK is not installed")
    return max(found, key=lambda version: [int(part) for part in version.split(".")])


def said(*command: str) -> str:
    """What a tool says its version is."""
    return subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=pathlib.Path, required=True)
    options = parser.parse_args()
    target = ROOT / "target"
    if "VCINSTALLDIR" in os.environ:
        print("build: a prompt of Visual Studio chooses other tools: use a normal one", file=sys.stderr)
        return 1
    user = pathlib.Path.home()
    home = pathlib.Path(os.environ.get("CARGO_HOME", user / ".cargo")).resolve()
    rustup = pathlib.Path(os.environ.get("RUSTUP_HOME", user / ".rustup")).resolve()
    environment = {name: value for name, value in os.environ.items() if name != "RUSTFLAGS"}
    environment["CARGO_HOME"] = str(home)
    environment["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags(ROOT, target, home, rustup))
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--target", TRIPLE, "--target-dir", str(target), "-p", "hexadian-telemetry-bridge"],
        cwd=ROOT, env=environment, check=True,
    )
    built = target / TRIPLE / "release" / PROGRAM
    data = built.read_bytes()
    if found := problems(data, [str(path) for path in (ROOT, target, home, rustup, user)]):
        print("\n".join(f"not releasable: {problem}" for problem in found), file=sys.stderr)
        return 1
    options.out.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(built, options.out / PROGRAM)
    try:
        sdk = windows_sdk(KITS)
        linker = used(Program(data).linker, linkers())
    except BuildError as error:
        print(f"build: {error}", file=sys.stderr)
        return 1
    tools = [said("rustc", "--version"), said(os.environ.get("PROTOC", "protoc"), "--version"), f"linker of Visual Studio {linker}", f"Windows SDK {sdk}"]
    (options.out / TOOLS).write_text("\n".join(tools) + "\n", encoding="utf-8", newline="\n")
    print("\n".join(tools))
    print(f"{hashlib.sha256(data).hexdigest()}  {PROGRAM}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
