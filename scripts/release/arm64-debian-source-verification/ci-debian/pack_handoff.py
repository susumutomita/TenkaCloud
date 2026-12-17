#!/usr/bin/env python3
"""Hash (or write) only the reviewed small CI recipe handoff. No downloads."""
import argparse
from hashlib import sha256
import io
import json
from pathlib import Path, PurePosixPath
import tarfile
import contextlib

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = "ci-debian/handoff-files.json"
BUDGET = 512 << 10


def safe(root, path):
    p = PurePosixPath(path)
    if str(p) != path or p.is_absolute() or ".." in p.parts or p.suffix not in (".md", ".json", ".py") or \
            not path.startswith(("ci/", "ci-debian/")):
        raise ValueError("Invalid small handoff path "+path)
    f = root/path
    if f.resolve() != f or not f.is_file() or f.stat().st_size > BUDGET:
        raise ValueError("Expected a bounded regular file "+path)
    return f.read_bytes()


def parts(manifest_sha256):
    manifest = safe(ROOT, MANIFEST)
    if sha256(manifest).hexdigest() != manifest_sha256:
        raise ValueError("Unexpected handoff file manifest")
    files = json.loads(manifest)["files"]
    if MANIFEST in files or not (4 <= len(files) <= 24):
        raise ValueError("Unexpected handoff file set")
    yield MANIFEST, manifest
    total = len(manifest)
    for path, pin in sorted(files.items()):
        data = safe(ROOT, path)
        if (len(data),sha256(data).hexdigest()) != (pin["bytes"],pin["sha256"]):
            raise ValueError("Handoff file changed: "+path)
        total += len(data)
        if total > BUDGET:
            raise ValueError("Small handoff budget exceeded")
        yield path, data


class Sink:
    def __init__(self, file=None):
        self.f, self.h, self.n = file, sha256(), 0

    def write(self, data):
        self.n += len(data)
        self.h.update(data)
        if self.f is not None:
            self.f.write(data)
        return len(data)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--manifest-sha256", required=True)
    p.add_argument("--output", type=Path, help="Omit for a hash-only check")
    a = p.parse_args()
    entries = list(parts(a.manifest_sha256))
    with a.output.open("xb") if a.output else contextlib.nullcontext() as f:
        sink = Sink(f)
        with tarfile.open(fileobj=sink, mode="w|", format=tarfile.USTAR_FORMAT) as writer:
            for name, data in entries:
                member = tarfile.TarInfo(name)
                member.mode, member.size = 0o644, len(data)
                writer.addfile(member, io.BytesIO(data))
    print(json.dumps({"scope":"recipe-files-only-not-runtime-source-archive","files":len(entries),
                      "bytes":sink.n,"sha256":sink.h.hexdigest()}))


if __name__ == "__main__":
    main()
