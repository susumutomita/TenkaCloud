"""Fetch a reviewed ARM64 Pages pin; reject partial, stale and oversized inputs."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
RELEASES = "https://github.com/susumutomita/TenkaCloud/releases/download"
MAX_ARCHIVE = 1536 * 1024 * 1024
MAX_MANIFEST = 192 * 1024
MAX_PIN = 1024
SHA = re.compile("[a-f0-9]{64}")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def unique(pairs):
    record = dict(pairs)
    require(len(record) == len(pairs), "Duplicate ARM64 Pages pin field")
    return record


def read_bounded(path, limit):
    require(not path.is_symlink() and path.is_file(), "ARM64 input must be a regular file")
    with path.open("rb") as file:
        data = file.read(limit + 1)
    require(0 < len(data) <= limit, "ARM64 input exceeds its metadata byte limit")
    return data


def read_pin(path):
    pin = json.loads(read_bounded(path, MAX_PIN), object_pairs_hook=unique)
    require(type(pin) is dict and set(pin) == {"format", "bytes", "sha256", "manifestSha256"},
            "Unexpected ARM64 Pages pin fields")
    require(type(pin["format"]) is int and pin["format"] == 1, "Unknown ARM64 Pages pin format")
    require(type(pin["bytes"]) is int and 0 < pin["bytes"] <= MAX_ARCHIVE, "Invalid ARM64 Pages archive size")
    for key in ("sha256", "manifestSha256"):
        require(isinstance(pin[key], str) and SHA.fullmatch(pin[key]), f"Invalid ARM64 Pages digest: {key}")
    return pin


def archive_url(sha):
    return f"{RELEASES}/keep-it-cold-arm64-{sha}/keep-it-cold-arm64-inputs-{sha}.tar.gz"


def exact_copy(source, output, remaining):
    while True:
        data = source.read(min(1024 * 1024, remaining + 1))
        if not data:
            break
        require(len(data) <= remaining, "ARM64 download exceeds pinned size")
        remaining -= len(data)
        output.write(data)
    require(remaining == 0, "ARM64 download did not reach pinned size")


def download(pin, archive):
    # The byte counter also covers chunked/unknown-length responses, even
    # on curl versions that did not enforce --max-filesize for those.
    command = ["curl", "-q", "--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https",
               "--max-redirs", "5", "--connect-timeout", "15", "--max-time", "240",
               "--max-filesize", str(pin["bytes"]), "--", archive_url(pin["sha256"])]
    with archive.open("xb") as out, subprocess.Popen(command, stdout=subprocess.PIPE,
                                                    env={"PATH": os.environ["PATH"]}) as curl:
        try:
            exact_copy(curl.stdout, out, pin["bytes"])
        except Exception:
            curl.kill()
            raise
        require(curl.wait() == 0, "Could not fetch the pinned ARM64 Pages archive")


def fetch(pin_path, destination):
    pin = read_pin(pin_path)
    require(not destination.exists() and not destination.is_symlink(), "ARM64 destination must be new")
    with tempfile.TemporaryDirectory(prefix=".arm64-pin-", dir=destination.parent) as work:
        scratch = Path(work)
        archive = scratch / "release.tar.gz"
        tree = scratch / "tree"
        download(pin, archive)
        subprocess.run([sys.executable, "-I", "-B", HERE / "prepare-arm64-pages-release.py",
                        archive, pin["sha256"], tree], check=True, env={"PATH": os.environ["PATH"]})
        manifest = read_bounded(tree / "release-manifest.json", MAX_MANIFEST)
        require(hashlib.sha256(manifest).hexdigest() == pin["manifestSha256"],
                "ARM64 release manifest did not match the pin")
        tree.rename(destination)
    return pin["manifestSha256"]


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("Usage: fetch-arm64-pages-release.py REVIEWED_PIN NEW_DESTINATION")
    try:
        print(fetch(Path(sys.argv[1]), Path(sys.argv[2])))
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit("ARM64 Pages build refused: " + str(error)) from None
