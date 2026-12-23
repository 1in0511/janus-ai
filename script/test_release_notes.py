"""python3 -m unittest discover -s script"""
import unittest

from release_notes import section, shorten

CHANGELOG = """# Changelog

## 1.10.0

- The latest.

## 1.1.0 (2026-01-02)

### Added

- One thing,
  on two lines.
- Another.

## 1.0.0

- The first.
"""


class ReleaseNotes(unittest.TestCase):
    def test_a_section_goes_up_to_the_next_version(self):
        self.assertEqual(section(CHANGELOG, "1.10.0"), "- The latest.")
        self.assertEqual(
            section(CHANGELOG, "1.1.0"),
            "### Added\n\n- One thing,\n  on two lines.\n- Another.",
        )
        self.assertEqual(section(CHANGELOG, "1.0.0"), "- The first.")

    def test_a_version_without_a_section_has_none(self):
        self.assertIsNone(section(CHANGELOG, "1.1"))
        self.assertIsNone(section(CHANGELOG, "2.0.0"))

    def test_long_notes_end_after_a_whole_entry_with_a_link(self):
        notes = "\n".join(f"- Entry {i},\n  which goes on." for i in range(100))
        self.assertEqual(shorten(notes, len(notes), "rest"), notes)
        for limit in range(60, len(notes)):
            shown = shorten(notes, limit, "The rest: link")
            self.assertLessEqual(len(shown), limit)
            entries, link = shown.rsplit("\n\n", 1)
            self.assertEqual(link, "The rest: link")
            self.assertTrue(entries.endswith("which goes on."), shown)
            self.assertTrue(notes.startswith(entries + "\n"), shown)

    def test_one_endless_entry_leaves_the_link(self):
        self.assertEqual(shorten("- " + "x" * 500, 100, "The rest: link"), "The rest: link")


if __name__ == "__main__":
    unittest.main()
