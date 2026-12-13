"""Write the licenses of every crate shipped in the Janus binary to one text file.

Only normal dependencies reachable from the janus package on the target platform are
listed (build scripts and test-only crates are not shipped). Each license text found
in a crate's source (LICENSE*, LICENCE*, COPYING*, NOTICE*, COPYRIGHT*) is included
once, under the list of crates that carry it word for word.

    python3 script/third_party_licenses.py OUTPUT [--target TRIPLE]
"""

import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LICENSE_FILE = re.compile(r"^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT)", re.IGNORECASE)
# Licenses kept below a crate's top folder for what it builds into the binary: egui's
# fonts, the Unicode tables of regex, and code crates copied from elsewhere. A file a
# later version no longer has is passed over.
NESTED_LICENSE_FILES = {
    "epaint_default_fonts": [
        "fonts/UFL.txt", "fonts/OFL.txt", "fonts/Hack-Regular.txt",
        "fonts/emoji-icon-font-mit-license.txt",
    ],
    "regex-syntax": ["src/unicode_tables/LICENSE-UNICODE"],
    "ring": ["third_party/fiat/LICENSE", "src/polyfill/once_cell/LICENSE-MIT"],
    "tracing-core": ["src/spin/LICENSE"],
    "ureq": ["src/chunked/LICENSE-MIT"],
    "wayland-protocols": ["protocols/COPYING"],
}


def host_target():
    output = subprocess.run(
        ["rustc", "-vV"], check=True, capture_output=True, text=True, encoding="utf-8"
    ).stdout
    return next(line.split(": ", 1)[1] for line in output.splitlines() if line.startswith("host: "))


def shipped_packages(target):
    metadata = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        # Crate descriptions hold any text; Windows would read it in its own code page.
        cwd=ROOT, check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout)
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    root = next(
        package["id"] for package in metadata["packages"]
        if package["name"] == "janus" and package["source"] is None
    )
    seen, stack = set(), [root]
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dependency in nodes[current]["deps"]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                stack.append(dependency["pkg"])
    seen.discard(root)
    return sorted((packages[id] for id in seen), key=lambda p: (p["name"], p["version"]))


def license_texts(package):
    directory = Path(package["manifest_path"]).parent
    texts = []
    for path in sorted(directory.iterdir()):
        if path.is_file() and LICENSE_FILE.match(path.name):
            try:
                texts.append(path.read_text(encoding="utf-8", errors="replace").strip())
            except OSError:
                pass
    if package.get("license_file"):
        path = directory / package["license_file"]
        if path.is_file():
            text = path.read_text(encoding="utf-8", errors="replace").strip()
            if text not in texts:
                texts.append(text)
    return texts


def nested_license_texts(package):
    directory = Path(package["manifest_path"]).parent
    texts = []
    for relative in NESTED_LICENSE_FILES.get(package["name"], []):
        path = directory / relative
        if path.is_file():
            texts.append(path.read_text(encoding="utf-8", errors="replace").strip())
    return texts


def digest(text):
    return hashlib.sha256(" ".join(text.split()).encode()).hexdigest()


MIT_TEMPLATE = """MIT License

Copyright (c) {holders}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""


def standard_text(package):
    """For a crate published without a license file: the standard text of a license its
    expression offers (Apache-2.0 is included once, from this repository's LICENSE), or
    None when its license asks for no text in a binary (CC0, BSL) or only for a pointer
    to its source (MPL)."""
    expression = package.get("license") or ""
    licenses = set(re.findall(r"[A-Za-z0-9.\-]+", expression))
    if "Apache-2.0" in licenses:
        return "Apache-2.0", (ROOT / "LICENSE").read_text(encoding="utf-8").strip()
    if "MIT" in licenses:
        holders = ", ".join(
            re.sub(r"\s*<[^>]*>", "", author) for author in package.get("authors") or []
        ) or f"the {package['name']} authors"
        return package["id"], MIT_TEMPLATE.format(holders=holders)
    return None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    parser.add_argument("--target", default=None)
    args = parser.parse_args()
    packages = shipped_packages(args.target or host_target())

    groups = {}
    order = []
    summary = []
    pointers = []

    def add(key, text, name):
        if key not in groups:
            groups[key] = (text, [])
            order.append(key)
        groups[key][1].append(name)

    for package in packages:
        name = f"{package['name']} {package['version']}"
        expression = package.get("license") or "see license file"
        source = f" {package['repository']}" if package.get("repository") else ""
        summary.append(f"{name} ({expression}){source}")
        texts = license_texts(package)
        for text in texts:
            add(digest(text), text, name)
        if not texts:
            standard = standard_text(package)
            if standard:
                add(*standard, name)
            else:
                pointers.append(f"{name}: {expression}; source and license at{source or ' crates.io'}")
        for text in nested_license_texts(package):
            add(digest(text), text, name)

    lines = [
        "Third-party software in Janus",
        "",
        f"Janus includes the following {len(packages)} crates, each under the license named",
        "beside it. Their license texts follow, each once, after the crates that carry it.",
        "",
        *summary,
    ]
    for key in order:
        text, names = groups[key]
        lines += ["", "=" * 78, "", "Used by: " + ", ".join(names), "", text]
    if pointers:
        lines += ["", "=" * 78, "", "Published without a license file; under these licenses:", "", *pointers]
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{args.output}: {len(packages)} crates, {len(order)} distinct license texts")


if __name__ == "__main__":
    main()
