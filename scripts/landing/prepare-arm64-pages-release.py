"""Unpack a separately pinned ARM64 release without following archive links."""
from __future__ import annotations

import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import sys
import tarfile
import tempfile

MAX_ASSET = 25 * 1024 * 1024
MAX_RUNTIME_BYTES = 512 * 1024 * 1024
MAX_SOURCE_BYTES = 1024 * 1024 * 1024
MAX_BYTES = MAX_RUNTIME_BYTES + MAX_SOURCE_BYTES
MAX_FILES = 1401
SHA = re.compile(r"^[0-9a-f]{64}$")
RETIRED_RUNTIME_FILES = {"runtime/aws-dist.tar.gz", "runtime/AWS-CLI-THIRD-PARTY-LICENSES.txt"}


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for part in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(part)
    return digest.hexdigest()


def allowed_name(raw: str) -> bool:
    if raw == "release-manifest.json":
        return True
    name = PurePosixPath(raw)
    return (
        raw == str(name)
        and raw not in RETIRED_RUNTIME_FILES
        and not raw.startswith("runtime/runtime/parts/")
        and len(raw) < 300
        and len(name.parts) > 1
        and name.parts[0] in {"runtime", "disk", "sources"}
        and all(re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]*", part) for part in name.parts)
    )


def prepare(source: Path, archive_pin: str, destination: Path) -> None:
    if not SHA.fullmatch(archive_pin) or not source.is_file() or source.stat().st_size > MAX_BYTES:
        raise ValueError("Expected a bounded ARM64 archive and its pinned SHA-256")
    if sha256(source) != archive_pin:
        raise ValueError("ARM64 archive checksum mismatch")
    if destination.exists() or destination.is_symlink():
        raise ValueError("ARM64 staging destination must be new")
    with tempfile.TemporaryDirectory(prefix=".arm64-", dir=destination.parent) as temporary:
        staging = Path(temporary) / "files"
        staging.mkdir()
        totals = {"runtime": 0, "sources": 0}
        paths: set[str] = set()
        with tarfile.open(source, mode="r|gz") as archive:
            for member in archive:
                # CI packaging emits regular files, not directory records,
                # and writes explicit normalized POSIX names.
                if (
                    not member.isfile()
                    or not allowed_name(member.name)
                    or member.name in paths
                    or member.size < 1
                    or member.size > MAX_ASSET
                    or len(paths) >= MAX_FILES
                ):
                    raise ValueError("Unsupported member in the ARM64 archive")
                scope = "sources" if member.name.startswith("sources/") else "runtime"
                totals[scope] += member.size
                limit = MAX_SOURCE_BYTES if scope == "sources" else MAX_RUNTIME_BYTES
                if totals[scope] > limit:
                    raise ValueError("ARM64 " + scope + " files exceed their byte budget")
                payload = archive.extractfile(member)
                if payload is None:
                    raise ValueError("Could not read ARM64 archive entry")
                output = staging / member.name
                output.parent.mkdir(parents=True, exist_ok=True)
                with output.open("xb") as handle, payload:
                    shutil.copyfileobj(payload, handle)
                if output.stat().st_size != member.size:
                    raise ValueError("ARM64 archive entry size mismatch")
                paths.add(member.name)
        if "release-manifest.json" not in paths:
            raise ValueError("ARM64 archive does not contain its release manifest")
        os.rename(staging, destination)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("Usage: prepare-arm64-pages-release.py ARCHIVE PINNED_SHA256 NEW_DESTINATION")
    prepare(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]))
