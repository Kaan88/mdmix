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
# Crates that build bundled code (a native C library, a vendored crate) whose notices live below the crate root:
# crate name -> folders (relative to the crate root) whose licence files are added to the crate's text.
# check_native() fails the run if a linked crate has licence files in a folder not listed here.
# A listed folder covers its subfolders. Keep NATIVE and NOT_LINKED in step with tools/common.ps1.
NATIVE = {
    "hidapi": ["etc/hidapi"],  # the HIDAPI C library it compiles
    "tracing-core": ["src/spin"],  # a vendored copy of the spin crate
    "wayland-protocols": ["protocols"],  # the protocol XML its code is generated from
    "wayland-protocols-plasma": ["plasma-wayland-protocols"],  # the KDE protocol XML its code is generated from
}
# Folders with licence files that are not part of the crate itself: content not built into the binaries
# (petgraph's logo images), or another crate from the same git checkout that is listed with its own licence
# (winit's dpi, with winit taken from a git fork).
NOT_LINKED = {"petgraph": ["assets/images"], "winit": ["dpi"]}
SKIP_DIRS = {".git", "target", "tests", "benches", "examples"}
# Below the crate root a licence document counts (LICENSE-bsd.txt, COPYING.LIB), not a source file (copying.rs),
# and every file in a REUSE-style LICENSES folder counts.
NESTED_LICENCE_FILE = re.compile(r"^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)([-_][^.]*)?(\.[A-Za-z0-9]+)?$", re.IGNORECASE)
SOURCE_EXT = {".rs", ".c", ".h", ".cc", ".cpp", ".hpp", ".m", ".py", ".js", ".ts", ".go", ".java", ".swift"}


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
    # The AccessKit crate archives omit these upstream notices.
    accesskit = ("accesskit", "accesskit_consumer", "accesskit_windows")
    if p["name"] in (*accesskit, "accesskit_winit"):
        root = os.path.join(os.path.dirname(__file__), "..", "doc", "licenses", "accesskit")
        names = ("LICENSE-APACHE", "LICENSE-MIT", "LICENSE.chromium") if p["name"] in accesskit else ("LICENSE-APACHE",)
        texts = []
        for name in names:
            with open(os.path.join(root, name), encoding="utf-8") as f:
                texts.append(f.read())
        return "\n".join(texts)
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


def is_licence_file(d, n):
    if os.path.basename(os.path.normpath(d)) == "LICENSES":
        return True
    return bool(NESTED_LICENCE_FILE.match(n)) and os.path.splitext(n)[1].lower() not in SOURCE_EXT


def files_in(d):
    try:
        return sorted(os.path.join(d, n) for n in os.listdir(d)
                      if os.path.isfile(os.path.join(d, n)) and is_licence_file(d, n))
    except OSError:
        return []


def native_text(p):
    """Licence texts of the code the crate bundles (NATIVE), or None. Fails if a listed folder has none."""
    here = os.path.dirname(p["manifest_path"])
    texts = []
    for rel in NATIVE.get(p["name"], []):
        files = []
        for d, subdirs, _ in os.walk(os.path.join(here, rel)):
            subdirs[:] = sorted(x for x in subdirs if x not in SKIP_DIRS)
            files += files_in(d)
        if not files:
            sys.exit(f"{p['name']} {p['version']}: no licence file in {rel} (its bundled code)")
        for f in files:
            name = os.path.relpath(f, here).replace(os.sep, "/")
            with open(f, encoding="utf-8", errors="replace") as fh:
                texts.append(f"--- {name} (bundled code) ---\n" + fh.read())
    return "\n".join(texts) or None


def check_native(p):
    """Fail if the crate has licence files below its root (bundled code, as a rule) not in NATIVE."""
    here = os.path.dirname(p["manifest_path"])
    listed = {os.path.normpath(os.path.join(here, r))
              for r in NATIVE.get(p["name"], []) + NOT_LINKED.get(p["name"], [])}
    for d, subdirs, _ in os.walk(here):
        subdirs[:] = [s for s in subdirs if s not in SKIP_DIRS]
        if os.path.normpath(d) == os.path.normpath(here):
            continue
        if any(os.path.normpath(d) == l or os.path.normpath(d).startswith(l + os.sep) for l in listed):
            continue
        if files_in(d):
            rel = os.path.relpath(d, here).replace(os.sep, "/")
            sys.exit(f"{p['name']} {p['version']}: licence files in {rel} are not covered; add the folder to NATIVE "
                     "(or NOT_LINKED) here and in tools/common.ps1")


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
        check_native(p)
        text = "\n".join(t for t in (licence_text(p), native_text(p)) if t) or None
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
