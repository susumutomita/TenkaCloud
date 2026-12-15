#!/usr/bin/env python3
"""Build the public Keep It Cold Pages input from reviewed, immutable inputs."""

import gzip
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]
PRACTICE = ROOT / "examples/keep-it-cold/practice"
REPOSITORY = "susumutomita/TenkaCloud"
SIMULATOR = "https://github.com/susumutomita/TenkaCloudSimulator.git"
PREFIX = "keep-it-cold-practice-"
MAX_ARCHIVE = 350 * 1024**2
PART_BYTES = 20 * 1024**2


def run(*args, cwd=ROOT, env=None, **kwargs):
    return subprocess.run(args, cwd=cwd, env=env, check=True, **kwargs)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def matches(pattern, value):
    return type(value) is str and re.fullmatch(pattern, value) is not None


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_file(path, receipt):
    require(path.is_file() and path.stat().st_size == receipt["bytes"], "Archive size mismatch")
    require(digest(path) == receipt["sha256"], "Archive SHA-256 mismatch")


def artifact_receipt(record, keys=()):
    require(type(record) is dict and set(record) == {"bytes", "sha256", *keys}, "Invalid receipt")
    require(type(record["bytes"]) is int and 0 < record["bytes"] <= MAX_ARCHIVE, "Invalid archive size")
    require(matches(r"[0-9a-f]{64}", record["sha256"]), "Invalid archive SHA-256")


def load_request(path):
    request = json.loads(path.read_text())
    require(type(request) is dict and set(request) == {"base", "simulator", "expected"}, "Invalid release request fields")
    base = request["base"]
    artifact_receipt(base, ("suffix",))
    require(matches(r"[a-f0-9]{7,64}", base["suffix"]), "Invalid existing release tag suffix")
    simulator = request["simulator"]
    require(type(simulator) is dict and set(simulator) == {"commit", "sourceSha256", "binarySha256", "binaryBytes"}, "Invalid Simulator pins")
    require(matches(r"[0-9a-f]{40}", simulator["commit"]), "Invalid Simulator commit")
    require(matches(r"[0-9a-f]{64}", simulator["sourceSha256"]), "Invalid Simulator source SHA-256")
    artifact_receipt({"bytes": simulator["binaryBytes"], "sha256": simulator["binarySha256"]})
    if request["expected"] is not None:
        artifact_receipt(request["expected"])
    return request


def download(base, archive):
    suffix = base["suffix"]
    url = f"https://github.com/{REPOSITORY}/releases/download/{PREFIX}{suffix}/{PREFIX}inputs-{suffix}.tar.gz"
    run("curl", "-qfsSL", "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "5",
        "--max-time", "240", "--connect-timeout", "15", "--retry", "3", "--retry-max-time", "240",
        "--max-filesize", str(base["bytes"]), "-o", str(archive), url)
    verify_file(archive, base)


def unpack(archive, target, roots, limit):
    """Refuse unfamiliar paths, special files, duplicates and extraction bombs."""
    seen = set()
    total = 0
    target.mkdir()
    with tarfile.open(archive, "r:gz") as tar:
        for member in tar:
            path = PurePosixPath(member.name)
            require(
                member.name.rstrip("/") == str(path)
                and not path.is_absolute()
                and path.parts and path.parts[0] in roots
                and ".." not in path.parts and str(path) not in seen
                and (member.isfile() or member.isdir()),
                f"Unexpected archive member: {member.name}",
            )
            seen.add(str(path))
            total += member.size
            require(len(seen) <= 4096 and total <= limit, "Archive exceeds extraction bounds")
            tar.extract(member, target, filter="data")


def normalized_pack(target, directory, *names):
    with tempfile.NamedTemporaryFile(dir=target.parent) as tar:
        run("tar", "--format=gnu", "--sort=name", "--mtime=@0", "--owner=0", "--group=0",
            "--numeric-owner", "--mode=u+rwX,go+rX,go-w", "-cf", tar.name, "-C", str(directory), "--", *names)
        with target.open("xb") as out:
            run("gzip", "-n", "-6", "-c", tar.name, stdout=out)


def combine_parts(source, combined):
    # Validation of hashes, order, bounds and exact format already ran in verify.
    with combined.open("wb") as output:
        for path in sorted(source.glob("corresponding-sources.part-??")):
            with path.open("rb") as stream:
                shutil.copyfileobj(stream, output)


def write_parts(combined, directory):
    for path in directory.glob("corresponding-sources.part-??"):
        path.unlink()
    lines = []
    with combined.open("rb") as stream:
        for index in range(16):
            block = stream.read(PART_BYTES)
            if not block:
                break
            name = f"corresponding-sources.part-{index:02d}"
            (directory / name).write_bytes(block)
            lines.append(f"{hashlib.sha256(block).hexdigest()}  {name}\n")
        require(not stream.read(1), "Too many corresponding source parts")
    (directory / "SHA256SUMS.parts").write_text("".join(lines))
    digest_value = digest(combined)
    (directory / "SHA256SUMS.archive").write_text(f"{digest_value}  corresponding-sources.tar.gz\n")
    return digest_value


def check_launcher_pins(simulator):
    launcher = (PRACTICE / "shared-practice.mjs").read_text()
    size = re.findall(r'data\.length\s*!==\s*(\d+)\)\s*throw Error\("Simulator size"\)', launcher)
    hashes = re.findall(r'!==\s*"([0-9a-f]{64})"\)\s*throw Error\("Simulator hash"\)', launcher)
    require(size == [str(simulator["binaryBytes"])] and hashes == [simulator["binarySha256"]],
            "Release pins do not match the browser launcher")
    console = (PRACTICE / "bundle-console.sh").read_text()
    require(f"expected={simulator['commit']}\n" in console and
            f"source_hash={simulator['sourceSha256']}\n" in console,
            "Release pins do not match the console source")


def rebuild_simulator(simulator, sources, release, go, work):
    prefix = simulator["commit"][:7]
    target = sources / f"simulator-{prefix}.tar.gz"
    existing_receipt = sources / "simulator-build-receipt.txt"
    existing_patch = sources / "simulator-i686.patch"
    current_patch = PRACTICE / "build/simulator-i686.patch"
    # Fast path: preserve the immutable binary only if the complete matching
    # source, compiler receipt, patch and uncompressed bytes all check out.
    if (
        target.exists() and digest(target) == simulator["sourceSha256"]
        and (not existing_receipt.exists() or existing_receipt.read_text().startswith(f"commit {simulator['commit']}\n"))
        and existing_patch.read_bytes() == current_patch.read_bytes()
    ):
        with gzip.open(release / "simulator-386.gz", "rb") as stream:
            output = work / "base-simulator-386"
            with output.open("wb") as out:
                shutil.copyfileobj(stream, out)
        verify_file(output, {"bytes": simulator["binaryBytes"], "sha256": simulator["binarySha256"]})
        if not existing_receipt.exists():
            existing_receipt.write_text(
                f"commit {simulator['commit']}\n"
                "Reused verified binary and matching source from the pinned public release.\n"
                f"{simulator['binarySha256']}  simulator-386\n"
                f"{simulator['sourceSha256']}  {target.name}\n"
                f"{digest(existing_patch)}  simulator-i686.patch\n"
            )
        return target

    checkout = work / "simulator-upstream"
    checkout.mkdir()
    run("git", "init", "-q", cwd=checkout)
    run("git", "remote", "add", "origin", SIMULATOR, cwd=checkout)
    run("git", "fetch", "--depth=1", "--no-tags", "origin", simulator["commit"], cwd=checkout)
    run("git", "checkout", "--detach", "-q", "FETCH_HEAD", cwd=checkout)
    require(run("git", "rev-parse", "HEAD", cwd=checkout, capture_output=True, text=True).stdout.strip()
            == simulator["commit"], "Simulator checkout changed")
    for old in sources.glob("simulator-*.tar.gz"):
        old.unlink()
    raw = work / "upstream.tar"
    run("git", "archive", "--format=tar", "--prefix=simulator/", "-o", str(raw), "HEAD", cwd=checkout)
    with target.open("xb") as out:
        run("gzip", "-n", "-6", "-c", str(raw), stdout=out)
    require(digest(target) == simulator["sourceSha256"], "Simulator source archive SHA-256 mismatch")
    shutil.copyfile(current_patch, existing_patch)
    run("git", "apply", str(existing_patch), cwd=checkout)
    binary = work / "simulator-386"
    env = {**os.environ, "GOOS": "linux", "GOARCH": "386", "GO386": "softfloat",
           "CGO_ENABLED": "0", "GOTOOLCHAIN": "local", "GOWORK": "off", "GOFLAGS": "-mod=readonly"}
    flags = ["-buildvcs=false", "-trimpath", "-ldflags=-s -w"]
    run(go, "build", *flags, "-o", str(binary), "./cmd/simulator", cwd=checkout, env=env)
    verify_file(binary, {"bytes": simulator["binaryBytes"], "sha256": simulator["binarySha256"]})
    with (release / "simulator-386.gz").open("wb") as out:
        run("gzip", "-n", "-6", "-c", str(binary), stdout=out)
    run("python3", str(PRACTICE / "build/package-recovery-runtime.py"), str(checkout), str(release))
    tree = run("git", "rev-parse", "HEAD^{tree}", cwd=checkout, capture_output=True, text=True).stdout.strip()
    existing_receipt.write_text(f"commit {simulator['commit']}\ntree {tree}\n"
                                "go version go1.26.3 linux/amd64\n"
                                "GOOS=linux GOARCH=386 GO386=softfloat CGO_ENABLED=0 "
                                "go build -buildvcs=false -trimpath -ldflags=-s -w ./cmd/simulator\n"
                                f"{digest(existing_patch)}  simulator-i686.patch\n")
    return target


def main(request_path, output):
    request = load_request(request_path)
    check_launcher_pins(request["simulator"])
    output.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="cold-practice-") as directory:
        work = Path(directory).resolve()
        archive, base, combined, sources = [work / name for name in ("base.tar.gz", "base", "source.tar.gz", "sources")]
        download(request["base"], archive)
        unpack(archive, base, {"release", "release-sources"}, 470 * 1024**2)
        run("bun", "scripts/release/verify-practice-pack.ts", str(base))
        release, parts = base / "release", base / "release-sources"
        combine_parts(parts, combined)
        unpack(combined, sources, {"README.txt", "boot-source", "runtime-source"}, 470 * 1024**2)
        combined.unlink()
        runtime = sources / "runtime-source"
        go = str(Path(run("go", "env", "GOROOT", cwd=PRACTICE / "guest",
                         env={**os.environ, "GOTOOLCHAIN": "go1.26.3"},
                         capture_output=True, text=True).stdout.strip()) / "bin/go")
        upstream = rebuild_simulator(request["simulator"], runtime, release, go, work)
        workspace = work / "console"
        run("bash", str(PRACTICE / "bundle-console.sh"), "--source-archive", str(upstream), str(workspace),
            env={**os.environ, "GO": go})
        for name in ("console-ui.js", "console-ui.css", "console-ui.js.LEGAL.txt", "console-ui.css.LEGAL.txt",
                     "console-contract.mjs", "guest-seed", "starter-controller.py", "console-op-386"):
            shutil.copyfile(workspace / name, release / name)
        run("sh", str(PRACTICE / "build/build-guest-tools.sh"), str(workspace), env={**os.environ, "GO": go})
        shutil.copyfile(workspace / "guest-health", release / "guest-health")
        for name in ("shared-practice.mjs", "shared-mounts.mjs", "serial-display.mjs", "parity.mjs",
                     "console-mailbox.mjs", "recovery-runtime.mjs", "recovery-worker.mjs"):
            shutil.copyfile(PRACTICE / name, release / name)
        # Include only Git-tracked, reviewed exercise source, not build outputs or QA uploads.
        run("git", "diff", "--quiet", "HEAD", "--", "examples/keep-it-cold", "scripts/landing")
        first_party = work / "first-party"
        first_party.mkdir()
        snapshot = work / "first-party.tar"
        run("git", "archive", "--format=tar", "-o", str(snapshot), "HEAD", "examples/keep-it-cold",
            "scripts/landing/keep-it-cold-practice.ts", "scripts/landing/keep-it-cold-release.ts",
            "scripts/landing/stamp-asset-versions.ts", "scripts/landing/stamp-pages-assets.sh")
        with tarfile.open(snapshot) as tar:
            tar.extractall(first_party, filter="data")
        first_party_archive = runtime / "tenkacloud-practice-source.tar.gz"
        for old in runtime.glob("tenkacloud-practice*.tar.gz"):
            old.unlink()
        normalized_pack(first_party_archive, first_party, "examples", "scripts")
        parts_manifest = runtime / "SHA256SUMS"
        parts_manifest.write_text("".join(f"{digest(p)}  {p.name}\n"
                                          for p in sorted(runtime.iterdir()) if p != parts_manifest))
        normalized_pack(combined, sources, "README.txt", "boot-source", "runtime-source")
        source_hash = write_parts(combined, parts)
        notices = release / "THIRD_PARTY_NOTICES.txt"
        edited, count = re.subn(r"(?m)^Source archive SHA-256: [0-9a-f]{64}$",
                               f"Source archive SHA-256: {source_hash}", notices.read_text())
        require(count == 1, "Base notices must pin one corresponding source archive")
        notices.write_text(edited)
        (release / "manifest.json").unlink()
        run("bun", str(PRACTICE / "build/create-asset-manifest.ts"), str(release))
        run("bun", "scripts/release/verify-practice-pack.ts", str(base))
        staged = output / "bundle.tar.gz"
        normalized_pack(staged, base, "release", "release-sources")
        measured = {"bytes": staged.stat().st_size, "sha256": digest(staged)}
        artifact_receipt(measured)
        if request["expected"] is not None:
            verify_file(staged, request["expected"])
        suffix = measured["sha256"]
        staged.rename(output / f"{PREFIX}inputs-{suffix}.tar.gz")
        (output / "receipt.json").write_text(json.dumps(measured) + "\n")
        print(json.dumps(measured))


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("Usage: practice-bundle.py REQUEST_JSON OUT_DIRECTORY")
    main(Path(sys.argv[1]), Path(sys.argv[2]).resolve())
