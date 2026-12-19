#!/usr/bin/env python3
"""Write mdshared-app's format-1 manifests beside the update payloads."""

import argparse
import hashlib
from pathlib import Path
import re
import tomllib
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parent.parent
RELEASES = "https://github.com/Kaan88/mdmix/releases"
MAX_FILE_BYTES = 128 * 1024 * 1024  # mdshared-app's per-download cap


def fingerprint(path):
    """Return the digest and byte count of the same file stream."""
    with path.open("rb") as asset:
        size = path.stat().st_size
        if not 0 < size <= MAX_FILE_BYTES:
            raise ValueError(f"{path}: expected 1 to {MAX_FILE_BYTES} bytes, got {size}")
        digest = hashlib.sha256()
        read = 0
        while chunk := asset.read(1024 * 1024):
            digest.update(chunk)
            read += len(chunk)
    if read != size:
        raise ValueError(f"{path}: size changed while hashing")
    return digest.hexdigest(), size


def manifest(out, version, base, assets):
    lines = ["manifest: 1", f"version: {version}"]
    for platform, filename, engine in assets:
        digest, size = fingerprint(out / filename)
        lines.extend([
            f"{platform}.asset: {filename}",
            f"{platform}.url: {base}/{filename}",
            f"{platform}.sha256: {digest}",
            f"{platform}.size: {size}",
        ])
        if engine:
            digest, _ = fingerprint(out / engine)
            lines.extend([
                f"{platform}.engine.url: {base}/{engine}",
                f"{platform}.engine.sha256: {digest}",
            ])
    return ("\n".join(lines) + "\n").encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="directory with the update payloads")
    parser.add_argument("--tag", help="require this release tag to match the workspace version")
    parser.add_argument("--download-base", help="HTTPS directory with the payloads, for testing")
    parser.add_argument("--check", action="store_true", help="verify already generated manifests")
    args = parser.parse_args()

    try:
        with (ROOT / "rust/Cargo.toml").open("rb") as cargo:
            version = tomllib.load(cargo)["workspace"]["package"]["version"]
        # Keep asset names and URLs safe and reject build metadata, which the toolkit cannot parse.
        if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]{1,32})?", version):
            raise ValueError(f"unsupported release version {version}")
        tag = f"v{version}"
        if args.tag is not None and args.tag != tag:
            raise ValueError(f"release tag {args.tag} does not match {tag}")
        base = (args.download_base or f"{RELEASES}/download/{tag}").rstrip("/")
        url = urlsplit(base)
        if (url.scheme != "https" or not url.hostname or url.username is not None
                or "?" in base or "#" in base or not base.isascii()
                or any(ord(c) <= 32 or ord(c) == 127 for c in base)
                or len(base) + 129 > 512):
            raise ValueError("expected an HTTPS download directory without credentials, query or fragment")

        linux = f"mdmix-{version}-linux-x86_64.AppImage"
        mac = f"mdmix-{version}-macos-universal.zip"
        manifests = {
            "mdmix-update.txt": manifest(args.out, version, base, [
                ("windows-x86_64", "g6-gui.exe", "g6.exe"),
                ("linux-x86_64", linux, None),
            ]),
            "mdmix-update-macos.txt": manifest(args.out, version, base, [
                ("macos-aarch64", mac, None),
                ("macos-x86_64", mac, None),
            ]),
        }
        for name, contents in manifests.items():
            path = args.out / name
            if not args.check:
                path.write_bytes(contents)
            if path.read_bytes() != contents:
                raise ValueError(f"{path}: does not match the release payloads")
            print(f"{'verified' if args.check else 'wrote'} {path}")
    except (OSError, ValueError) as error:
        parser.exit(1, f"write-update-manifests: {error}\n")


if __name__ == "__main__":
    main()
