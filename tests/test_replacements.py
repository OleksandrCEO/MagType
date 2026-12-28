import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from core.replacements import apply_replacements  # noqa: E402


class ReplacementsTest(unittest.TestCase):
    def replace(self, rules: str | bytes, text: str) -> str:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "replacements.txt"
            path.write_bytes(rules if isinstance(rules, bytes) else rules.encode())
            return apply_replacements(text, path)

    def test_whole_words_in_any_case(self) -> None:
        rules = "# comment\n\nClaude Code: клуткод, клод  код\n"
        self.assertEqual(self.replace(rules, "Клуткод, клод\nКод. Клуткодер!"), "Claude Code, Claude Code. Клуткодер!")

    def test_longest_variant_wins_and_results_stay(self) -> None:
        rules = "Claude: клод\nClaude Code: клод код\nwrong: claude"
        self.assertEqual(self.replace(rules, "клод код і клод"), "Claude Code і Claude")

    def test_special_characters_are_literal(self) -> None:
        self.assertEqual(self.replace(r"\1 C++: сі++, a.b", "сі++ a.b axb"), r"\1 C++ \1 C++ axb")

    def test_bad_input_never_loses_the_text(self) -> None:
        with mock.patch("builtins.print") as warned:
            self.assertEqual(self.replace("no colon\n: empty\nx:\ncat: кіт", "x кіт"), "x cat")
            self.assertEqual(self.replace(b"\xff\xfe\x00", "текст"), "текст")
        self.assertEqual(warned.call_count, 4)
        self.assertEqual(apply_replacements("текст", Path("/nonexistent/replacements.txt")), "текст")


if __name__ == "__main__":
    unittest.main()
