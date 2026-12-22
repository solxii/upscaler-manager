#!/usr/bin/env python3
# Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
"""Writes THIRD-PARTY-NOTICES.txt, which travels in every release zip.

The list comes from the locked dependency tree of every platform a release is built
for, and the texts from the sources cargo downloaded for it, plus the few things in
the binaries that are not crates. Run it after any dependency change:

    python3 scripts/third-party-notices.py           write the file
    python3 scripts/third-party-notices.py --check   fail if it is out of date
"""

import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "THIRD-PARTY-NOTICES.txt")
TARGETS = [
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
]
NOTICE_FILE = re.compile(r"^(licen[sc]e|copying|notice|unlicense|copyright)", re.I)
RULE = "-" * 78

MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def cargo(*args):
    return subprocess.run(
        ["cargo", *args, "--locked"], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        lines = f.read().replace("\r\n", "\n").split("\n")
    return "\n".join(line.rstrip() for line in lines).strip("\n")


def shipped_crates():
    """The registry crates that any release is built from."""
    names = set()
    for target in TARGETS:
        tree = cargo(
            "tree", "--workspace", "--target", target, "--edges", "normal",
            "--prefix", "none", "--format", "{p}",
        )
        for line in tree.splitlines():
            parts = line.split()
            if len(parts) >= 2:
                names.add((parts[0], parts[1].lstrip("v")))
    packages = json.loads(cargo("metadata", "--format-version", "1"))["packages"]
    by_name = {(p["name"], p["version"]): p for p in packages}
    return [by_name[n] for n in sorted(names) if by_name[n]["source"]]


def notices():
    crates = shipped_crates()
    texts = {}  # text -> who it covers
    listed = []
    apache = None
    without_file = []
    for p in crates:
        who = f"{p['name']} {p['version']}"
        source = p["repository"] or f"https://crates.io/crates/{p['name']}/{p['version']}"
        listed.append(f"{who}\n    {p['license']}\n    {source}")
        folder = os.path.dirname(p["manifest_path"])
        files = sorted(
            f for f in os.listdir(folder)
            if NOTICE_FILE.match(f) and os.path.isfile(os.path.join(folder, f))
        )
        for f in files:
            text = read(os.path.join(folder, f))
            texts.setdefault(text, []).append(who)
            if apache is None and "TERMS AND CONDITIONS FOR USE, REPRODUCTION" in text \
                    and "Apache License" in text[:300]:
                apache = text
        if not files:
            without_file.append(p)

    # Some crates name a licence and ship no copy of it: give the standard text.
    for p in without_file:
        who = f"{p['name']} {p['version']}"
        licence = p["license"] or ""
        authors = ", ".join(p["authors"]) or f"the {p['name']} authors"
        if "Apache-2.0" in licence:
            texts.setdefault(apache, []).append(who)
        elif "MIT" in licence:
            texts.setdefault(f"MIT License\n\nCopyright (c) {authors}\n\n{MIT}", []).append(who)
        elif licence.startswith(("GPL-3.0", "BSL-1.0")):
            # GPL-3.0 is this app's own LICENSE; BSL-1.0 asks nothing of a binary.
            pass
        else:
            sys.exit(f"{who} ({licence}) ships no licence text; handle it in this script.")

    out = [
        "Third-party notices for Upscaler Manager",
        "",
        "Upscaler Manager is GPL-3.0-or-later (see LICENSE). Its release binaries also",
        "contain the work listed here, under the licences and notices below. Not every",
        "crate is in every platform's build. Slint is used under GPL-3.0.",
        "",
        "Made by scripts/third-party-notices.py; do not edit by hand.",
    ]

    def section(title, body):
        out.extend(["", RULE, title, RULE, "", body])

    fonts = os.path.join(ROOT, "crates", "upscaler-manager", "fonts")
    section("Inter (font, inside the app)", read(os.path.join(fonts, "Inter-OFL.txt")))
    section("IBM Plex Mono (font, inside the app)",
            read(os.path.join(fonts, "IBMPlexMono-OFL.txt")))
    header = read(os.path.join(ROOT, "native", "omniloader", "third_party", "ffx_api.h"))
    comment = []
    for line in header.split("\n"):
        if not line.startswith("//"):
            break
        comment.append(line[2:].strip())
    section("AMD FidelityFX SDK, ffx_api.h (the omniloader is built with it)",
            "\n".join(comment).strip())
    section("MinGW-w64", read(os.path.join(ROOT, "scripts", "notices", "mingw-w64.txt")))
    section(
        "Rust standard library and SQLite",
        "The binaries contain the Rust standard library (MIT OR Apache-2.0,\n"
        "https://github.com/rust-lang/rust) and SQLite, which is in the public domain\n"
        "(https://sqlite.org/copyright.html).",
    )
    section("Crates", "\n".join(listed))
    for text, users in sorted(texts.items(), key=lambda t: (t[1][0], t[0])):
        covered, line = [], "Used by:"
        for who in users:
            if len(line) + len(who) > 76:
                covered.append(line)
                line = "   "
            line += f" {who},"
        covered.append(line.rstrip(","))
        out.extend(["", RULE, *covered, RULE, "", text])
    return "\n".join(out) + "\n"


def main():
    made = notices()
    if sys.argv[1:] == ["--check"]:
        current = ""
        if os.path.exists(OUT):
            with open(OUT, encoding="utf-8") as f:
                current = f.read()
        if current != made:
            sys.exit("THIRD-PARTY-NOTICES.txt is out of date: run "
                     "python3 scripts/third-party-notices.py and commit the result.")
        return
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(made)


if __name__ == "__main__":
    main()
