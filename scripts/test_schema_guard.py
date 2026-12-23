"""Each kind of change that must not pass unnoticed fails the guard."""

import shutil
import tempfile
import unittest
from pathlib import Path

import schema_guard

ROOT = Path(__file__).resolve().parent.parent
TYPES = "crates/schema/proto/sc/game/telemetry/v1/types.proto"


class Guard(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for path in ["Cargo.toml", "crates/schema/sdk.toml", *schema_guard.COPIES]:
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / path, self.root / path)
        self.upstream = {
            there: (ROOT / here).read_bytes() for here, there in schema_guard.COPIES.items()
        }

    def problems(self) -> list[str]:
        return schema_guard.problems(self.root, lambda _tag, path: self.upstream[path])

    def edit(self, path: str, old: str, new: str) -> None:
        text = (self.root / path).read_text("utf-8")
        self.assertIn(old, text)
        (self.root / path).write_text(text.replace(old, new), "utf-8")

    def test_this_repository_passes(self) -> None:
        self.assertEqual(self.problems(), [])

    def test_line_endings_do_not_matter(self) -> None:
        path = self.root / TYPES
        path.write_bytes(path.read_bytes().replace(b"\r\n", b"\n").replace(b"\n", b"\r\n"))
        self.assertEqual(self.problems(), [])

    def test_an_altered_schema_fails(self) -> None:
        self.edit(TYPES, "uint64 sequence = 1;", "uint64 sequence = 2;")
        self.assertEqual(len(self.problems()), 1)

    def test_a_file_that_is_not_of_the_sdk_fails(self) -> None:
        (self.root / TYPES).with_name("more.proto").write_text("")
        self.assertEqual(len(self.problems()), 1)

    def test_a_new_build_needs_a_review(self) -> None:
        self.edit("crates/schema/sdk.toml", '"5.0.205"', '"5.0.205", "5.0.206"')
        self.assertEqual(len(self.problems()), 1)
        schema_guard.accept(self.root)
        self.assertEqual(self.problems(), [])

    def test_a_new_tag_needs_a_review_and_the_crates(self) -> None:
        self.edit("crates/schema/sdk.toml", 'tag = "sc-5.0.4"', 'tag = "sc-9.9.9"')
        self.assertEqual(len(self.problems()), 4)

    def test_a_build_must_be_three_numbers(self) -> None:
        self.edit("crates/schema/sdk.toml", '"5.0.205"', '"5.0"')
        schema_guard.accept(self.root)
        self.assertEqual(len(self.problems()), 1)


if __name__ == "__main__":
    unittest.main()
