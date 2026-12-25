"""Print only the byte counts and SHA-256 values of one qualified build."""

import argparse
import hashlib
import json
from pathlib import Path

MIB = 1024 * 1024


def pin(path):
    digest, size = hashlib.sha256(), 0
    if path.is_symlink() or not path.is_file():
        raise SystemExit("Expected a regular file: " + path.name)
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(MIB), b""):
            size += len(block)
            digest.update(block)
    return {"bytes": size, "sha256": digest.hexdigest()}


def below(root, prefix):
    return {prefix + path.relative_to(root).as_posix(): path for path in root.rglob("*") if not path.is_dir()}


def inventory(base, measured):
    game = base / "site/keep-it-cold"
    files = {
        **below(game / "practice/arm64-e2e-proof", "runtime/"),
        "disk/arm64-disk-manifest.json": game / "arm64-disk-manifest.json",
        **below(game / "arm64-parts", "disk/arm64-parts/"),
        "disk/whole": base / "debian-qa/debian-awscli.erofs",
        "guest/before-dpkg.tsv": base / "debian-qa/before-1.tsv",
        "guest/after-dpkg.tsv": base / "debian-qa/after-1.tsv",
        "guest/qa-disk.json": base / "debian-qa/qa-disk.json",
        **below(base / "input", "payload/"),
        **below(base / "console", "console/"),
    }
    if measured is not None:
        files |= {
            "sources/external-inputs.tar": measured / "external-inputs.tar",
            "guest/dpkg-notice-map.json": measured / "notices/dpkg-notice-map.json",
            "proof/runtime-inputs.json": measured / "runtime-inputs.json",
            "proof/source-only-review.json": measured / "source-only-review.json",
        }
    return files


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("base", type=Path)
    cli.add_argument("--measured", type=Path, help="source measurement directory")
    args = cli.parse_args()
    for name, path in sorted(inventory(args.base, args.measured).items()):
        print(json.dumps({"path": name, **pin(path)}))


if __name__ == "__main__":
    main()
