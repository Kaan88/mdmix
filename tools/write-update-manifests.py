#!/usr/bin/env python3
"""Write mdshared-app's format-1 manifests beside the update payloads."""

import argparse
import hashlib
from pathlib import Path
import re
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parent.parent
RELEASES = "https://github.com/Kaan88/mdmix/releases"
MAX_FILE_BYTES = 128 * 1024 * 1024  # mdshared-app's per-download cap


def workspace_version():
    """Read the workspace's single version assignment, including on Python 3.10."""
    section = None
    for line in (ROOT / "rust/Cargo.toml").read_text(encoding="utf-8").splitlines():
        header = re.fullmatch(r"\s*\[([^\]]+)\]\s*(?:#.*)?", line)
        if header:
            section = header[1]
        elif section == "workspace.package":
            value = re.fullmatch(r'\s*version\s*=\s*"([^"]+)"\s*(?:#.*)?', line)
            if value:
                return value[1]
    raise ValueError("missing [workspace.package] version in rust/Cargo.toml")

def valid_version(version):
    core, separator, pre = version.partition("-")
    number = r"(?:0|[1-9][0-9]{0,8})"
    if not re.fullmatch(fr"{number}\.{number}\.{number}", core):
        return False
    if not separator:
        return True
    return len(pre) <= 32 and all(
        re.fullmatch(r"[A-Za-z0-9-]+", part)
        and (not part.isdigit() or re.fullmatch(number, part))
        for part in pre.split(".")
    )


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


def check_assets(out, version):
    prefix = f"mdmix-{version}"
    expected = {
        f"{prefix}-windows-x64-setup.exe",
        f"{prefix}-windows-x64.zip",
        "g6-gui.exe",
        "g6.exe",
        f"{prefix}-macos.dmg",
        f"{prefix}-macos-universal.zip",
        f"{prefix}-linux-x64.tar.gz",
        f"{prefix}-linux-x86_64.AppImage",
        "50-soundblaster-x-g6.rules",
        "INSTALL-udev.txt",
        "mdmix-update.txt",
        "mdmix-update-macos.txt",
        "SHA256SUMS.txt",
    }
    entries = list(out.iterdir())
    files = {path.name for path in entries if path.is_file() and not path.is_symlink()}
    missing = expected - files
    unexpected = {path.name for path in entries} - expected
    if missing or unexpected:
        raise ValueError(f"release assets: missing {sorted(missing)}, unexpected {sorted(unexpected)}")
    print(f"verified all {len(expected)} release assets")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, nargs="?", help="directory with the update payloads")
    parser.add_argument("--tag", help="require this release tag to match the workspace version")
    parser.add_argument("--download-base", help="HTTPS directory with the payloads, for testing")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="verify already generated manifests")
    mode.add_argument("--check-assets", action="store_true", help="verify the complete release file list")
    mode.add_argument("--preflight", action="store_true", help="validate the version and any tagged release notes")
    args = parser.parse_args()

    try:
        version = workspace_version()
        # Keep asset names and URLs safe and reject build metadata, which the toolkit cannot parse.
        if not valid_version(version):
            raise ValueError(f"unsupported release version {version}")
        tag = f"v{version}"
        if args.tag is not None and args.tag != tag:
            raise ValueError(f"release tag {args.tag} does not match {tag}")
        if args.preflight:
            if args.tag is not None:
                notes = ROOT / f"doc/releases/{tag}.md"
                if not notes.is_file() or not notes.read_text(encoding="utf-8").strip():
                    raise ValueError(f"missing or empty doc/releases/{tag}.md")
            print(f"release version {version} verified")
            return
        if args.out is None:
            parser.error("out is required when writing or checking release files")
        if args.check_assets:
            check_assets(args.out, version)
            return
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
