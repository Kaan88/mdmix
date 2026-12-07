#!/usr/bin/env python3
"""THIRD-PARTY-LICENSES.txt for a release: the crates linked into g6 and g6-gui for one target, then the licence
texts shipped with them, identical texts given once. The same list tools/common.ps1 (Get-ThirdPartyLicenses) makes
for Windows, for the macOS and Linux releases.

Usage: third_party_licenses.py <rust dir> <target triple> [<target triple> ...] > THIRD-PARTY-LICENSES.txt
Several targets (a universal macOS build) are merged into one list.
"""

import json
import os
import re
import subprocess
import sys

LICENCE_FILE = re.compile(r"^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)", re.IGNORECASE)
TOOLKIT = "git+https://github.com/Kaan88/markdown-shared-rs"


def metadata(rust_dir, target):
    out = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target],
        cwd=rust_dir, check=True, capture_output=True, text=True,
    ).stdout
    return json.loads(out)


def linked(meta):
    """Ids of every package g6-cli and g6-gui link (normal and build dependencies), ours left out."""
    pkg = {p["id"]: p for p in meta["packages"]}
    node = {n["id"]: n for n in meta["resolve"]["nodes"]}
    ours = set(meta["workspace_members"])
    todo = [i for i in ours if pkg[i]["name"] in ("g6-cli", "g6-gui")]
    seen = set()
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        for d in node[i]["deps"]:
            if any(k["kind"] in (None, "build") for k in d["dep_kinds"]):
                todo.append(d["pkg"])
    return [pkg[i] for i in seen if i not in ours]


def licence_text(p):
    here = os.path.dirname(p["manifest_path"])
    dirs = [here]
    # A crate of a git repository keeps its licence at the repository root, a level or two up.
    if (p.get("source") or "").startswith("git+"):
        dirs += [os.path.dirname(here), os.path.dirname(os.path.dirname(here))]
    for d in dirs:
        files = []
        if p.get("license_file"):
            f = os.path.join(here, p["license_file"])
            if os.path.isfile(f):
                files.append(f)
        try:
            files += sorted(os.path.join(d, n) for n in os.listdir(d)
                            if LICENCE_FILE.match(n) and os.path.isfile(os.path.join(d, n)))
        except OSError:
            continue
        if files:
            seen, texts = set(), []
            for f in files:
                if f not in seen:
                    seen.add(f)
                    with open(f, encoding="utf-8", errors="replace") as fh:
                        texts.append(fh.read())
            return "\n".join(texts)
    return None


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    rust_dir, targets = sys.argv[1], sys.argv[2:]
    by_key = {}
    for t in targets:
        for p in linked(metadata(rust_dir, t)):
            by_key[(p["name"], p["version"])] = p
    lines, by_text, no_text = [], {}, []
    for key in sorted(by_key):
        p = by_key[key]
        lic = p.get("license")
        source = p.get("source") or ""
        if source.startswith(TOOLKIT):
            lic = "MIT (per the toolkit repository's LICENSE)"
        lic = lic or "(none declared)"
        repo = p.get("repository") or (re.sub(r"[?#].*$", "", source[4:]) if source.startswith("git+")
                                       else "(no repository given)")
        lines.append(f"{p['name']} {p['version']}\n  license:    {lic}\n  repository: {repo}\n")
        text = licence_text(p)
        if text:
            by_text.setdefault(text.strip(), []).append(f"{p['name']} {p['version']}")
        else:
            no_text.append(f"{p['name']} {p['version']} ({lic})")
    out = [f"Third-party crates linked into this build (from cargo metadata, {', '.join(targets)}), then the "
           "licence texts shipped with them. Identical texts are given once.\n\n" + "\n".join(lines)]
    if no_text:
        out.append("\nNo licence file was found for these (their SPDX identifier is above; see "
                   "https://spdx.org/licenses/):\n  " + "\n  ".join(no_text) + "\n")
    for text, users in sorted(by_text.items(), key=lambda kv: kv[1][0]):
        bar = "=" * 78
        out.append(f"\n{bar}\nLicence text used by: {', '.join(users)}\n{bar}\n{text}\n")
    sys.stdout.write("".join(out))


if __name__ == "__main__":
    main()
