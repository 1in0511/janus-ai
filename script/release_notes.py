#!/usr/bin/env python3
"""Print the notes of one release: the section of CHANGELOG.md headed with its version,
such as "## 1.2.0", up to the next version's heading.

GitHub refuses notes of more than about 125,000 characters. Longer ones end at the last
whole entry that fits, with a link to the rest.
"""
import argparse
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LIMIT = 120_000


def section(changelog, version):
    """The lines under the heading of `version`, or None without such a heading. What
    follows the version there, such as a date, is no part of it."""
    lines = None
    for line in changelog.splitlines():
        if line.startswith("## "):
            if lines is not None:
                break
            if line[3:].split()[:1] == [version]:
                lines = []
        elif lines is not None:
            lines.append(line)
    return None if lines is None else "\n".join(lines).strip("\n")


def shorten(notes, limit, rest):
    """`notes`, or as many of its entries as fit `limit` characters with `rest` after them."""
    if len(notes) <= limit:
        return notes
    kept = notes[: max(0, limit - len(rest) - 2)]
    # An entry starts at the margin; its further lines are indented.
    end = max(kept.rfind("\n- "), kept.rfind("\n#"), kept.rfind("\n\n"))
    return f"{kept[: max(end, 0)].rstrip()}\n\n{rest}".lstrip("\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("version", help="the version, with or without the v of its tag")
    parser.add_argument("--changelog", type=Path, default=ROOT / "CHANGELOG.md")
    parser.add_argument("--limit", type=int, default=LIMIT, help="most characters to print")
    options = parser.parse_args()
    version = options.version.removeprefix("v")
    notes = section(options.changelog.read_text(encoding="utf-8"), version)
    if not (notes or "").strip():
        sys.exit(f"{options.changelog.name} has no section headed \"## {version}\", or it is empty.")
    repository = os.environ.get("GITHUB_REPOSITORY", "1in0511/janus-ai")
    rest = (f"These notes were cut to fit. All of them: https://github.com/{repository}/blob/"
            f"v{version}/CHANGELOG.md")
    shown = shorten(notes, options.limit, rest)
    if shown != notes:
        print(f"The notes of {version} have {len(notes)} characters; {len(shown)} are shown.",
              file=sys.stderr)
    print(shown)


if __name__ == "__main__":
    main()
