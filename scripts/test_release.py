import contextlib
import io
import pathlib
import re
import struct
import tempfile
import tomllib
import unittest
import unittest.mock
from xml.etree import ElementTree

import build_release
import package

ROOT = pathlib.Path(__file__).resolve().parent.parent
TEMPLATE = (ROOT / "packaging" / "AppxManifest.xml").read_text(encoding="utf-8")
IDENTITY = {"store": True, "name": "A.B", "publisher": 'CN="A & B"', "publisher_name": "A & B"}
NAMES = {
    "": "http://schemas.microsoft.com/appx/manifest/foundation/windows10",
    "uap3": "http://schemas.microsoft.com/appx/manifest/uap/windows10/3",
}


def program(text: bytes = b"", library: bytes = b"KERNEL32.dll", load_flags: int = 0x800) -> bytes:
    """The smallest thing that looks like a program with one section."""
    data = bytearray(0x600)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 0x80)
    data[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<H12xH", data, 0x86, 1, 240)
    optional = 0x98
    struct.pack_into("<H", data, optional, 0x20B)
    struct.pack_into("<I", data, optional + 112 + 8, 0x1000)
    struct.pack_into("<I", data, optional + 112 + 80, 0x1100)
    struct.pack_into("<4I", data, optional + 240 + 8, 0x400, 0x1000, 0x400, 0x200)
    struct.pack_into("<I", data, 0x200 + 12, 0x1080)
    data[0x280 : 0x280 + len(library)] = library
    struct.pack_into("<H", data, 0x300 + 0x4E, load_flags)
    return bytes(data) + b"/sc.GameTelemetryService/TelemetryStream\0" + text


class Build(unittest.TestCase):
    def test_a_good_program(self):
        self.assertEqual(build_release.problems(program(), ["C:\\Somewhere\\else"]), [])

    def test_what_is_not_released(self):
        for data, words in (
            (program(b"D:\\a\\bridge\\src\\main.rs"), "holds a path"),
            (program(b"c:/users/someone/.cargo"), "holds a path"),
            (program(b"E:/Work/bridge/src"), "holds a path"),
            (program(load_flags=0), "other folders"),
            (program(library=b"VCRUNTIME140.dll"), "needs vcruntime140.dll"),
            (program(b"GameTelemetryService/TriggerGameAction"), "act"),
            (program().replace(b"TelemetryStream", b"Something"), "not found"),
        ):
            found = build_release.problems(data, ["e:\\work"])
            self.assertEqual(len(found), 1, found)
            self.assertIn(words, found[0])
            self.assertNotIn("someone", found[0])

    def test_something_else_is_not_a_program(self):
        with self.assertRaises(ValueError):
            build_release.Program(b"\0" * 200)

    def test_the_linker_that_was_used(self):
        installed = ["14.29.30133", "14.44.35207"]
        made = bytearray(program())
        made[0x98 + 2 : 0x98 + 4] = 14, 44
        self.assertEqual(build_release.used(build_release.Program(bytes(made)).linker, installed), "14.44.35207")
        for linker, among in (((14, 50), installed), ((14, 44), []), ((14, 44), ["14.44.1", "14.44.2"])):
            with self.assertRaises(build_release.BuildError):
                build_release.used(linker, among)

    def test_the_newest_windows_sdk(self):
        with tempfile.TemporaryDirectory() as folder:
            kits = pathlib.Path(folder)
            with self.assertRaises(build_release.BuildError):
                build_release.windows_sdk(kits)
            for version in ("10.0.9600.0", "10.0.26100.0"):
                (kits / version / "ucrt" / "x64").mkdir(parents=True)
                (kits / version / "ucrt" / "x64" / "libucrt.lib").touch()
            self.assertEqual(build_release.windows_sdk(kits), "10.0.26100.0")

    def test_the_most_exact_path_wins(self):
        path = pathlib.Path
        remaps = [flag for flag in build_release.flags(path("r"), path("r/target"), path("h"), path("u")) if "remap" in flag]
        self.assertTrue(remaps[-1].endswith("=/target"))


class Package(unittest.TestCase):
    def test_the_manifest_is_filled_and_valid(self):
        text = package.manifest(TEMPLATE, IDENTITY, "1.2.3", store=True)
        self.assertIsNone(re.search(r"\{\w+\}", text))
        root = ElementTree.fromstring(text)
        identity = root.find("Identity", NAMES).attrib
        self.assertEqual((identity["Name"], identity["Publisher"], identity["Version"]), ("A.B", 'CN="A & B"', "1.2.3.0"))
        protocol = root.find(".//uap3:Protocol", NAMES).attrib
        self.assertEqual(protocol, {"Name": "hexadian-telemetry", "Parameters": '"%1"'})

    def test_a_tag_is_the_version(self):
        package.check_tag("v1.2.3", "1.2.3")
        for tag in ("v1.2.4", "1.2.3", "v1.2.3-rc1", ""):
            with self.assertRaisesRegex(package.PackageError, "is not v1.2.3"):
                package.check_tag(tag, "1.2.3")
        said = io.StringIO()
        with contextlib.redirect_stderr(said):
            self.assertEqual(package.main(["--program", "x", "--out", "y", "--tag", "v0.0.0"]), 1)
        self.assertIn("the tag v0.0.0 is not", said.getvalue())

    def test_it_only_installs_a_program_of_the_user(self):
        for word in ("allowElevation", "windows.service", "startupTask", "customInstall", "firewall"):
            self.assertNotIn(word, TEMPLATE)
        self.assertEqual(re.findall(r'Capability Name="(\w+)"', TEMPLATE), ["runFullTrust"])
        self.assertEqual(re.findall(r'Category="([\w.]+)"', TEMPLATE), ["windows.protocol"])

    def test_tests_and_drafts_do_not_reach_the_store(self):
        tests = tomllib.loads((ROOT / "packaging" / "identity.toml").read_text(encoding="utf-8")) | {"store": False}
        for identity, version in ((tests, "1.0.0"), (IDENTITY, "0.9.0"), (IDENTITY, "1.0"), (IDENTITY, "1.0.0-rc1")):
            with self.assertRaises(package.PackageError):
                package.manifest(TEMPLATE, identity, version, store=True)
        package.manifest(TEMPLATE, tests, "0.1.0", store=False)

    def test_the_version_of_the_workspace_can_go_to_the_store(self):
        identity = tomllib.loads((ROOT / "packaging" / "identity.toml").read_text(encoding="utf-8"))
        version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
        root = ElementTree.fromstring(package.manifest(TEMPLATE, identity, version, store=True))
        self.assertEqual(root.find("Identity", NAMES).attrib["Name"], "Naldwax.HexadianTelemetryBridge")

    def test_the_licences_of_what_is_linked(self):
        with tempfile.TemporaryDirectory() as folder:
            def crate(name, source="registry", licence="MIT", text=None):
                root = pathlib.Path(folder) / name
                root.mkdir()
                if text:
                    (root / "LICENSE-MIT").write_text(text, encoding="utf-8")
                return {"id": name, "name": name, "version": "1.0.0", "source": source, "license": licence, "license_file": None, "repository": None, "manifest_path": str(root / "Cargo.toml")}
            packages = [crate(package.CRATE, source=None), crate("one", text="same"), crate("two", text="same"), crate("three"), crate("tool", text="x")]
            depends = lambda name, kind=None: {"pkg": name, "dep_kinds": [{"kind": kind}]}
            nodes = {package.CRATE: [depends("one"), depends("three"), depends("tool", "build")], "one": [depends("two")]}
            metadata = {"packages": packages, "resolve": {"nodes": [{"id": p["id"], "deps": nodes.get(p["id"], [])} for p in packages]}}
            linked = package.linked(metadata)
            self.assertEqual([p["name"] for p in linked], ["one", "three", "two"])
            with self.assertRaisesRegex(package.PackageError, "three 1.0.0 brings no licence"):
                package.third_party(linked)
            others = pathlib.Path(folder) / "others"
            (others / "three").mkdir(parents=True)
            (others / "three" / "LICENSE").write_text("of its repository", encoding="utf-8")
            with unittest.mock.patch.object(package, "OTHERS", others):
                text = package.third_party(linked)
            self.assertIn("one 1.0.0, two 1.0.0", text)
            self.assertIn("three 1.0.0\n" + "=" * 80 + "\n\nof its repository", text)
            linked[1] |= {"license": None, "license_file": "../two/LICENSE-MIT"}
            self.assertIn("one 1.0.0, three 1.0.0, two 1.0.0", package.third_party(linked))

    def test_the_package_holds_the_terms_and_nothing_of_the_game(self):
        with tempfile.TemporaryDirectory() as folder:
            root = pathlib.Path(folder)
            (root / "program").write_bytes(b"x")
            (root / "rust").write_bytes(b"y")
            package.payload(root / "p", root / "program", "manifest", "licences", root / "rust")
            files = {path.relative_to(root / "p").as_posix() for path in (root / "p").rglob("*") if path.is_file()}
        self.assertEqual(files, {
            "AppxManifest.xml", "LICENSE.txt", "NOTICE.txt", "RUST-LIBRARY.html", "THIRD-PARTY.txt", "hexadian-telemetry-bridge.exe",
            "images/medium.png", "images/small.png", "images/store.png",
            "licenses/starcitizen-sdk/LICENSE", "licenses/starcitizen-sdk/NOTICE",
            "licenses/third-party/tonic-prost/LICENSE",
        })


if __name__ == "__main__":
    unittest.main()
