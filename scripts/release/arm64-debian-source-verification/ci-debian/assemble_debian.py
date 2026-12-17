#!/usr/bin/env python3
"""Generate external-only source materials for the Debian AWS CLI ARM64 variant.

Minimum entry-point: python3 -B assemble_debian.py --plan (offline).
For a real candidate, see README.md. This tool never approves/publishes a release.
"""
import argparse
import contextlib
from pathlib import Path
import json
import os
import tempfile
import sys
import tarfile

sys.dont_write_bytecode = True

import core
from core import add, git, verify
from normalize import MIB, require
from source_pins import (BASE_IMAGE, INDEX, JAMMY_GPGV_ARM64_SHA256, LOCK_FILE, LOCK_HASH,
                         NOBLE_GPGV_ARM64_SHA256, PROFILE, SIMULATOR, SIMULATOR_TREE, SNAPSHOT,
                         TOOL_PINS, UNKERNEL, canonical, checked_index, descriptor_check, digest, load_lock, poolpath)
from verify_debian_release_gpgv import sha256_stream

HERE = Path(__file__).resolve().parent
REVIEW = HERE.parent
PREFIX = "debian-source-metadata/"
PRIOR_SHA = "78334801225e86c833f07e938b8a21f8d920362f9a9f08e9fb083c901e323469"
LEGACY_ORIGINS = ("aws-cli-2.31.0.tar.gz", "AWS-CLI-LICENSE.txt", "AWS-CLI-THIRD-PARTY-LICENSES.txt")
NOTICE = "DEBIAN-AWSCLI-NOTICE.txt"


def inputs():
    raw, lock, source_delta = load_lock(HERE)
    base_dir = REVIEW/"ci"
    locks = {}
    for name, expected in sorted(core.LOCKS.items()):
        data = (base_dir/name).read_bytes()
        require(digest(data) == expected, "Prior upstream lock changed: " + name)
        locks[name] = data
    old = json.loads(locks["source-inputs.json"])
    notices = json.loads(locks["notice-inputs.json"])
    removed = old.pop(LEGACY_ORIGINS[0])
    require(removed["sha256"] == "5a05d5f7eb73d3a27720af798fd6c8bca9e75db9cff66d2b694480c0cd5b6bc0",
            "Expected old AWS installer source not pinned")
    before = notices["notices"].pop(LEGACY_ORIGINS[1])
    notice = notices["notices"].pop(LEGACY_ORIGINS[2])
    require(before["archive"] == LEGACY_ORIGINS[0] and notice["runtime"] == LEGACY_ORIGINS[2],
            "Expected old AWS installer notices not pinned")
    require(not any(x.get("archive") == LEGACY_ORIGINS[0] for x in notices["notices"].values()),
            "An obsolete installer source remains")
    require(len(old) == 63 and len(notices["notices"]) == 46 and len(json.loads(locks["debian-inputs.json"])) == 354,
            "Unexpected retained inputs")
    locks["source-inputs.json"] = canonical(old)
    locks["notice-inputs.json"] = canonical(notices)
    profile = {
        "profile": PROFILE,
        "format": 1,
        "scope": "external-inputs-only",
        "releaseReady": False,
        "stockDisk": BASE_IMAGE,
        "debianSnapshot": SNAPSHOT,
        "debianCliLock": LOCK_HASH,
        "priorReviewArchive": PRIOR_SHA,
        "simulatorCommit": SIMULATOR,
        "simulatorTree": SIMULATOR_TREE,
        "unkernelCommit": UNKERNEL,
        "retainedLockSha256": {k: digest(v) for k,v in sorted(locks.items())},
        "overlayHostToolSources": TOOL_PINS,
    }
    return raw, lock, source_delta, locks, profile


def report():
    raw, lock, source_delta, locks, profile = inputs()
    shapes = {
        "sourcePairs": [106, 28, 134],
        "debianBinaryCount": [151, 35, 186],
        "debianSourceFiles": [354, 81, 435],
        "upstreamFiles": 63,
        "retainedNoticeFiles": 46,
        "hostToolSources": len(TOOL_PINS),
        "newImageDeprecations": list(LEGACY_ORIGINS),
        "newGuestNotice": NOTICE,
        "unsignedArchiveChecksum": None,
        "debianDeltaMetadataBytes": sum(p["bytes"] for p in INDEX.values()),
        "expectedFiles": 3 + 354 + 63 + 46 + 2 + len(INDEX) + len(TOOL_PINS) + len(source_delta) + 1,
    }
    return {**profile, **shapes}


class CountingTar:
    """Fixed inventory; only trusted recipe, lock and reviewed input files."""
    def __init__(self, tar):
        self.tar = tar
        self.names = set()

    def addfile(self, info, file):
        require(info.name not in self.names, "Duplicate archive entry: " + info.name)
        self.names.add(info.name)
        self.tar.addfile(info, file)


def candidate(runtime, simulator, tree):
    require(tree == SIMULATOR_TREE and git(simulator, "rev-parse", "HEAD").strip().decode() == SIMULATOR and
            git(simulator, "rev-parse", "HEAD^{tree}").strip().decode() == tree and
            not git(simulator, "status", "--porcelain=v1", "--untracked-files=no").strip(),
            "Use the exact independently verified clean Simulator #915 merge checkout")
    require(not (runtime/LEGACY_ORIGINS[2]).exists(), "Legacy Amazon installer notice must not ship")
    manifest = json.loads((runtime/"arm64-assets.json").read_bytes())
    expect = {"simulator", "guest-seed", "console-op", "starter-controller.py", "zip-arm64",
              "arm64-practice-aws-config", "arm64-provision-repair-profile.sh"}
    require(manifest["format"] == 2 and set(manifest["files"]) == expect, "Expected exact Debian CLI payload schema")


def stream(tar, read, base_lock, runtime, simulator, metadata, notice):
    raw, lock, source_delta, locks, profile = base_lock
    add(tar, "pins/profile.json", canonical(profile))
    add(tar, "pins/" + LOCK_FILE, raw)
    core.assemble(tar, read, runtime, simulator, lock_bytes=locks)
    for k, blob in sorted(metadata.items()):
        add(tar, PREFIX + k, blob)
    for name, pin in sorted(TOOL_PINS.items()):
        add(tar, "build-tool-sources/"+name, verify(name, read(name,pin), pin))
    for name, record in sorted(source_delta.items()):
        row = {**record, "mirror": "https://deb.debian.org/debian/" + poolpath(record["url"])}
        # The mirror is only a fallback for this exact hash; no apt resolution.
        blob = verify(name, read(name, row), row)
        path = "debian-awscli/" + name
        if name.endswith(".dsc"):
            src = name.split("/", 1)[0]
            descriptor_check(blob, src, lock["source"]["packages"][src], source_delta)
        add(tar, path, blob)
    add(tar, "notices/"+NOTICE, notice)


def run():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--plan", action="store_true", help="Offline lock/count verification")
    p.add_argument("--runtime", type=Path)
    p.add_argument("--simulator", type=Path)
    p.add_argument("--simulator-tree")
    p.add_argument("--debian-keyring-dir", type=Path, default=Path("/usr/share/keyrings"))
    p.add_argument("--guest-notice-sha256")
    selection = p.add_mutually_exclusive_group()
    selection.add_argument("--noble-gpgv", type=Path,
                           help="Select the exact reviewed Ubuntu 24.04 ARM64 gpgv binary (default: sqv)")
    selection.add_argument("--jammy-gpgv", type=Path,
                           help="Select the exact reviewed Ubuntu 22.04 ARM64 gpgv binary (default: sqv)")
    p.add_argument("--output", type=Path, help="New external-only tar; omission streams checksum with no output file")
    args = p.parse_args()
    base_lock = inputs()
    if args.plan:
        print(json.dumps(report(), indent=2, sort_keys=True))
        return
    for field in ("runtime", "simulator", "simulator_tree", "guest_notice_sha256"):
        require(getattr(args, field) is not None, "Release rehearsal needs --" + field.replace("_", "-"))
    candidate(args.runtime, args.simulator, args.simulator_tree)
    notice = args.runtime/NOTICE
    require(notice.is_file() and not notice.is_symlink() and 1 <= notice.stat().st_size <= 8*MIB,
            "Expected bounded notice generated from the exact candidate guest")
    notice = verify(NOTICE, notice.read_bytes(), {"bytes": notice.stat().st_size, "sha256": args.guest_notice_sha256})
    metadata = checked_index(core.upstream, base_lock[1], args.debian_keyring_dir,
                             noble_gpgv=args.noble_gpgv, jammy_gpgv=args.jammy_gpgv)
    verifier = {"name": "sqv"}
    if args.noble_gpgv is not None:
        verifier = {"name": "noble-arm64-gpgv", "binarySha256": NOBLE_GPGV_ARM64_SHA256}
    elif args.jammy_gpgv is not None:
        verifier = {"name": "jammy-arm64-gpgv", "binarySha256": JAMMY_GPGV_ARM64_SHA256}

    # Stage inside the chosen output directory; only link the previously validated
    # new file into place. A failed run never creates a misleading output.
    with tempfile.TemporaryDirectory(dir=args.output.parent) if args.output else contextlib.nullcontext() as tmp:
        path = Path(tmp)/"external.tmp" if tmp else None
        with path.open("xb") if path else contextlib.nullcontext() as file:
            sink = core.Sink(file)
            with tarfile.open(fileobj=sink, mode="w|", format=tarfile.USTAR_FORMAT, bufsize=MIB) as writer:
                tar = CountingTar(writer)
                stream(tar, core.upstream, base_lock, args.runtime, args.simulator, metadata, notice)
            files = len(tar.names)
            require(files == report()["expectedFiles"], "Unverified source archive file count")
            receipt = {"scope": "external-inputs-only", "profile": PROFILE, "releaseReady": False,
                       "files": files, "bytes": sink.n, "sha256": sink.sha.hexdigest(), "metadataVerifier": verifier}
        if path is not None:
            with path.open("rb") as check:
                require(sha256_stream(check, receipt["bytes"]) == receipt["sha256"], "Archive output mismatch")
            os.link(path, args.output)
        print(json.dumps(receipt))


if __name__ == "__main__":
    run()
