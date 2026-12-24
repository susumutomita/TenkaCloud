"""Assemble or verify a hash-pinned ARM64 candidate offline. Does not publish."""

import argparse
import gzip
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
RECIPE_SPEC = importlib.util.spec_from_file_location("recipes", Path(__file__).with_name("stage-arm64-base-recipes.py"))
base_recipes = importlib.util.module_from_spec(RECIPE_SPEC)
RECIPE_SPEC.loader.exec_module(base_recipes)
MEMBER = "keep-it-cold-arm64.tar.gz"
MIB = 1 << 20
PART = 20 * MIB
RUNTIME_LIMIT, SOURCE_LIMIT = 512 * MIB, 1024 * MIB
REVIEW_LIMIT = 512 * 1024
PROFILE = "debian-awscli-2.23.6-1-arm64"
LOCK_SHA256 = "4ced1fba7abe1dd5125883e8c62a372fd1802ad227c1aeb41d18f8a6685bdd2c"
EXTERNAL = "external-inputs.tar"
UNKERNEL = "8c60aa603a3e57e385b2abc7217702faf9a6cf81"
DEBIAN_PAYLOAD = {"simulator", "guest-seed", "console-op", "starter-controller.py", "zip-arm64",
                  "arm64-practice-aws-config", "arm64-provision-repair-profile.sh"}
PACKS = {EXTERNAL, "TenkaCloud.tar.gz", "TenkaCloudSimulator.tar.gz"}
REMAINING = "remaining-sources.tar.gz"
RECIPES = "build-recipes.tar.gz"
SOURCES = PACKS | {RECIPES, "guest-dpkg.tsv", "README.md"}
NOTICE_RECIPE = "console-notices/console-notice-sources.tar"
BASE_RECIPE = "reviewed-build-recipes.tar.gz"
BASE_RECIPE_LIMIT = base_recipes.LIMIT
# Scoped notices of the pinned stock Simulator console. The independent complete-source
# review still needs the full original source set, not this recipe member.
# New runtime bytes/notices need their own independent review.
NOTICE_SOURCE = {"bytes": 2682880, "sha256": "75b0912720c80119a336772892c1a313026b276b1b898f3f16ba467470ccc353"}
NOTICE_RUNTIME = {
    "runtime/embedded-console.css": {"bytes": 1406579, "sha256": "eb2efac8937c486027947c828880e728d551e7a8a01692d095ed5d0c9a9914ab"},
    "runtime/embedded-console.css.LEGAL.txt": {"bytes": 278, "sha256": "5d7b34a7c4a1cb6a75b516c512a73c5db433f94e029488bd195df50fc74d975a"},
    "runtime/embedded-console.js": {"bytes": 5407592, "sha256": "7c55f497e57402044d2177de3d461197486b7b9cd94b917851229f2f466fb76c"},
    "runtime/embedded-console.js.LEGAL.txt": {"bytes": 1519, "sha256": "14a90f8294b138d228ef0a64656ee4a7e6db34977710e599cc426e71ee3f09af"},
    "runtime/CONSOLE-NOTICES.txt": {"bytes": 116608, "sha256": "4c6f12b6c4da5a8eda042eaff151e779436c8cf8f494b52ed7c0edc22fa5e05f"},
}
SHA = re.compile("[0-9a-f]{64}")
COMMIT = re.compile("[0-9a-f]{40}")
TARGET_KEYS = base_recipes.TARGET_KEYS
# The envelope can only carry the fixed notice, one bounded base, and
# USTAR/gzip framing. Do not allow it to consume the generic source budget.
RECIPE_ENVELOPE_LIMIT = BASE_RECIPE_LIMIT + NOTICE_SOURCE["bytes"] + 256 * 1024


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "Duplicate review key")
    return obj


def regular(path, limit):
    require(path.resolve() == path and path.is_file() and 0 < path.stat().st_size <= limit,
            f"Expected bounded regular file: {path.name}")


def review(raw, pin):
    require(len(raw) <= REVIEW_LIMIT and hashlib.sha256(raw).hexdigest() == pin,
            "Wrong independent ARM64 review digest")
    bom = json.loads(raw, object_pairs_hook=unique)
    keys = {"format", "scope", "profile", "files", "baseRecipeReviewSha256", *TARGET_KEYS}
    require(type(bom) is dict and set(bom) == keys and type(bom["format"]) is int and bom["format"] == 3
            and bom["scope"] == "complete-arm64-corresponding-sources" and bom["profile"] == PROFILE,
            "Expected complete ARM64 source review format 3")
    base_pin = bom["baseRecipeReviewSha256"]
    require(isinstance(base_pin, str) and SHA.fullmatch(base_pin), "Expected independent base recipe review SHA-256")
    for key in TARGET_KEYS:
        require(isinstance(bom[key], str) and COMMIT.fullmatch(bom[key]), f"Invalid {key}")
    files = bom["files"]
    require(type(files) is dict and len(files) <= 1400, "Expected bounded ARM64 inventory")
    source_names = {"sources/" + name for name in SOURCES}
    require(source_names <= files.keys(), "Missing source inputs")
    available = PACKS | ({REMAINING} if f"sources/{REMAINING}" in files else set())
    totals = {"sources": len(raw), "runtime": 0}
    used = set()
    for name, row in files.items():
        source = name in source_names or name == f"sources/{REMAINING}"
        require(source or (len(name) <= 255 and re.fullmatch(r"(runtime|disk)(/[A-Za-z0-9_-][A-Za-z0-9_.-]*){1,5}", name)),
                f"Unexpected ARM64 input: {name}")
        fields = {"bytes", "sha256"} if source else {"bytes", "sha256", "sources"}
        maximum = RECIPE_ENVELOPE_LIMIT if name == f"sources/{RECIPES}" else SOURCE_LIMIT if source else 25 * MIB
        require(type(row) is dict and set(row) == fields and type(row["bytes"]) is int
                and 0 < row["bytes"] <= maximum
                and isinstance(row["sha256"], str) and SHA.fullmatch(row["sha256"]), f"Invalid ARM64 pin: {name}")
        totals["sources" if source else "runtime"] += row["bytes"]
        if not source:
            refs = row["sources"]
            require(isinstance(refs, list) and refs and all(isinstance(ref, str) and ref in available for ref in refs),
                    f"Missing source mapping: {name}")
            used.update(refs)
    require(used == available and totals["sources"] <= SOURCE_LIMIT and totals["runtime"] <= RUNTIME_LIMIT,
            "Unmapped source pack or excessive ARM64 inputs")
    for name, pin in NOTICE_RUNTIME.items():
        row = files.get(name, {})
        require(all(row.get(key) == value for key, value in pin.items()),
                f"Missing reviewed stock console bytes or corrected notice: {name}")
    return bom, sum(totals.values())


def header(name, size):
    info = tarfile.TarInfo(name)
    info.size = size
    info.mode = 0o644
    return info


def member_size(stream, name, maximum):
    """Read a bounded, exact USTAR header. No link or extended metadata support."""
    raw = stream.read(tarfile.BLOCKSIZE)
    member = tarfile.TarInfo.frombuf(raw, "ascii", "strict")
    require(0 < member.size <= maximum and raw == header(name, member.size).tobuf(tarfile.USTAR_FORMAT),
            f"Unexpected normalized source member: {name}")
    return member.size


def padding(stream, size):
    zeroes = b"\0" * (-size % tarfile.BLOCKSIZE)
    require(stream.read(len(zeroes)) == zeroes, "Invalid source member padding")


def read_small_member(stream, name, maximum):
    size = member_size(stream, name, maximum)
    data = stream.read(size)
    require(len(data) == size, f"Incomplete source member: {name}")
    padding(stream, size)
    return data


def external_profile(stream, bom):
    profile = json.loads(read_small_member(stream, "pins/profile.json", REVIEW_LIMIT), object_pairs_hook=unique)
    require(type(profile) is dict and profile.get("profile") == PROFILE
            and profile.get("scope") == "external-inputs-only" and profile.get("releaseReady") is False
            and profile.get("debianCliLock") == LOCK_SHA256 and profile.get("unkernelCommit") == UNKERNEL,
            "Wrong external input profile")
    require(profile.get("simulatorCommit") == bom["simulatorCommit"]
            and profile.get("simulatorTree") == bom["simulatorTree"], "Wrong Simulator source revision")
    lock = read_small_member(stream, f"pins/{PROFILE}.lock.json", REVIEW_LIMIT)
    require(hashlib.sha256(lock).hexdigest() == LOCK_SHA256, "Wrong pinned Debian CLI lock")


def exact_tar_end(stream):
    tail_limit = tarfile.RECORDSIZE + tarfile.BLOCKSIZE
    tail = stream.read(tail_limit + 1)
    require(2 * tarfile.BLOCKSIZE <= len(tail) <= tail_limit and not any(tail),
            "Extra or incomplete corresponding source archive data")


def safe_recipe_name(name):
    return base_recipes.valid_name(name)


def verify_base_recipe_archive(stream):
    # Staging is bounded too. The candidate itself checks the reviewed
    # archive directly (one decompression and normalized USTAR scan).
    raw = stream.read(BASE_RECIPE_LIMIT + 1)
    require(0 < len(raw) <= BASE_RECIPE_LIMIT, "Base recipe exceeds byte budget")
    try:
        base_recipes.unpack(raw)
    except (EOFError, OSError, tarfile.TarError, ValueError) as error:
        raise ValueError("Invalid normalized base recipe tar.gz") from error


def check_bound_base_recipe(raw, bom):
    target = {name: bom[name] for name in TARGET_KEYS}
    bindings = base_recipes.verify_reviewed_archive(raw, bom["baseRecipeReviewSha256"], target)
    files = bom["files"]
    for path, wanted in (
        ("sources/" + EXTERNAL, bindings["externalInputs"]),
        ("sources/guest-dpkg.tsv", bindings["guestDpkg"]),
        ("runtime/arm64-assets.json", bindings["runtimeManifest"]),
        ("runtime/DEBIAN-AWSCLI-NOTICE.txt", {"sha256": bindings["guestNoticeSha256"]}),
        *bindings["productGraph"]["runtimeFiles"].items(),
    ):
        require(all(files.get(path, {}).get(key) == value for key, value in wanted.items()),
                f"Build recipe does not qualify the reviewed file: {path}")
    return bindings["disk"]


def verify_build_recipes(stream, bom):
    with gzip.GzipFile(fileobj=stream, mode="rb") as source:
        materials = read_small_member(source, NOTICE_RECIPE, NOTICE_SOURCE["bytes"])
        require(len(materials) == NOTICE_SOURCE["bytes"]
                and hashlib.sha256(materials).hexdigest() == NOTICE_SOURCE["sha256"],
                "Build recipes do not contain the reviewed scoped console notice materials")
        base = read_small_member(source, BASE_RECIPE, BASE_RECIPE_LIMIT)
        exact_tar_end(source)
        return check_bound_base_recipe(base, bom)


class Parts:
    """Stream the inner gzip directly to consecutive Pages files."""

    def __init__(self, directory):
        self.directory = directory
        directory.mkdir()
        self.digest = hashlib.sha256()
        self.pending = bytearray()
        self.parts = []
        self.size = 0

    def write(self, data):
        self.size += len(data)
        # Reserve space in the source budget for the small part manifest.
        require(self.size <= SOURCE_LIMIT - REVIEW_LIMIT, "Compressed corresponding sources exceed byte budget")
        self.digest.update(data)
        self.pending.extend(data)
        while len(self.pending) >= PART:
            self.emit()
        return len(data)

    def emit(self):
        name = f"source.part-{len(self.parts):03d}"
        block = self.pending[:PART]
        del self.pending[:PART]
        with (self.directory / name).open("xb") as out:
            out.write(block)
        self.parts.append({"file": name, "sha256": hashlib.sha256(block).hexdigest()})

    def finish(self):
        if self.pending:
            self.emit()
        manifest = {"format": 1, "archiveSha256": self.digest.hexdigest(), "parts": self.parts}
        (self.directory / "manifest.json").write_text(json.dumps(manifest, separators=(",", ":")) + "\n")


class Checked:
    def __init__(self, file, limit):
        self.file, self.digest, self.limit, self.count = file, hashlib.sha256(), limit, 0

    def read(self, size):
        data = self.file.read(min(size, self.limit - self.count))
        self.count += len(data)
        self.digest.update(data)
        return data


def add(archive, name, size, stream):
    archive.addfile(header(name, size), stream)


def stage(inputs, tree, raw, bom):
    files = bom["files"]
    parts = Parts(tree / "sources")
    with gzip.GzipFile(filename="", mode="wb", fileobj=parts, mtime=0, compresslevel=6) as gzip_out, \
            tarfile.open(mode="w|", format=tarfile.USTAR_FORMAT, fileobj=gzip_out) as sources:
        add(sources, "review.json", len(raw), io.BytesIO(raw))
        for name, row in sorted(files.items()):
            path = inputs / name
            regular(path, row["bytes"])
            with path.open("rb") as file:
                require(os.fstat(file.fileno()).st_size == row["bytes"], f"Wrong input size: {name}")
                if name == "sources/" + EXTERNAL:
                    external_profile(file, bom)
                    file.seek(0)
                if name == "sources/" + RECIPES:
                    verify_build_recipes(file, bom)
                    file.seek(0)
                elif name.startswith("sources/") and name.endswith(".tar.gz"):
                    require(file.peek(3)[:3] == b"\x1f\x8b\x08", f"Expected gzip source pack: {name}")
                checked = Checked(file, row["bytes"])
                if name.startswith("sources/"):
                    add(sources, path.name, row["bytes"], checked)
                else:
                    target = tree / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    with target.open("xb") as out:
                        shutil.copyfileobj(checked, out, MIB)
                require(checked.count == row["bytes"] and not file.read(1)
                        and checked.digest.hexdigest() == row["sha256"], f"Wrong input bytes: {name}")
    parts.finish()


def validate_pages(tree, pin=None):
    # Only trusted checkout code is executed. Never import the candidate runtime.
    code = """
        import {createArm64PagesManifest, readArm64PagesRelease} from './scripts/landing/stage-arm64-pages-release.mjs';
        const [root, pin] = process.argv.slice(1);
        if (pin) readArm64PagesRelease(root, pin);
        else process.stdout.write(createArm64PagesManifest(root).sha256);
    """
    args = ["node", "--input-type=module", "-e", code, str(tree)]
    return subprocess.check_output(args + ([pin] if pin else []), cwd=ROOT, env={"PATH": os.environ["PATH"]}).decode()


class JoinParts(io.RawIOBase):
    """Sequential read of validated source parts without a full-size copy."""

    def __init__(self, paths):
        super().__init__()
        self.paths = iter(paths)
        self.file = None

    def readable(self):
        return True

    def readinto(self, buf):
        while True:
            if self.file is None:
                path = next(self.paths, None)
                if path is None:
                    return 0
                regular(path, PART)
                self.file = path.open("rb")
            count = self.file.readinto(buf)
            if count:
                return count
            self.file.close()
            self.file = None

    def close(self):
        if self.file is not None:
            self.file.close()
        super().close()


def verify_source_members(sources, bom):
    qualified_disk = None
    for name, row in sorted(bom["files"].items()):
        if not name.startswith("sources/"):
            continue
        local_name = name.split("/")[1]
        size = member_size(sources, local_name, row["bytes"])
        require(size == row["bytes"], f"Wrong source member bytes: {local_name}")
        checked = Checked(sources, size)
        if local_name == EXTERNAL:
            external_profile(checked, bom)
        if local_name == RECIPES:
            qualified_disk = verify_build_recipes(checked, bom)
        elif name.endswith(".tar.gz"):
            require(checked.read(3) == b"\x1f\x8b\x08", f"Expected gzip source pack: {name}")
        while checked.count < size:
            require(checked.read(MIB), f"Incomplete source member: {name}")
        require(checked.digest.hexdigest() == row["sha256"], f"Wrong source member digest: {name}")
        padding(sources, size)
    exact_tar_end(sources)
    require(qualified_disk is not None, "Missing independently reviewed disk")
    return qualified_disk


def verify_qualified_disk(tree, pin):
    # Pages validates each part separately. Reassemble the byte order for the
    # full disk hash from same-candidate native and browser qualification.
    root = tree / "disk"
    data = json.loads((root / "arm64-disk-manifest.json").read_bytes(), object_pairs_hook=unique)
    step = 4 * MIB
    parts = data["hashes"]
    remaining = pin["bytes"]
    require(data["byteLength"] == remaining and len(parts) == (remaining + step - 1) // step
            and remaining > 0, "Disk size differs from the qualified build")
    hashed = hashlib.sha256()
    for part in parts:
        require(isinstance(part, str) and SHA.fullmatch(part), "Invalid qualified disk part")
        path = root / "arm64-parts" / (part + ".part")
        size = min(remaining, step)
        regular(path, size)
        with path.open("rb") as file:
            require(os.fstat(file.fileno()).st_size == size, "Wrong qualified disk part size")
            checked = Checked(file, size)
            while checked.count < size:
                block = checked.read(MIB)
                require(block, "Truncated qualified disk part")
                hashed.update(block)
            require(checked.digest.hexdigest() == part and not file.read(1), "Wrong qualified disk part bytes")
        remaining -= size
    require(remaining == 0 and hashed.hexdigest() == pin["sha256"], "Disk bytes differ from the qualified build")


def verify_sources(tree, pin, packager_commit, packager_tree=None):
    # Call only after the Pages validator checked the exact manifest tree.
    source_root = tree / "sources"
    index = json.loads((source_root / "manifest.json").read_bytes())["parts"]
    names = [f"source.part-{i:03d}" for i in range(len(index))]
    require(len(names) <= 128 and [row["file"] for row in index] == names, "Unordered source parts")
    with io.BufferedReader(JoinParts(source_root / name for name in names)) as parts, \
            gzip.GzipFile(fileobj=parts, mode="rb") as sources:
        bom, _ = review(read_small_member(sources, "review.json", REVIEW_LIMIT), pin)
        require(bom["packagerCommit"] == packager_commit
                and (packager_tree is None or bom["packagerTree"] == packager_tree),
                "Source review belongs to another packager revision")
        disk_pin = verify_source_members(sources, bom)
    reviewed = {name: row for name, row in bom["files"].items() if not name.startswith("sources/")}
    packed = json.loads((tree / "release-manifest.json").read_bytes())["files"]
    require({k: row["sha256"] for k, row in reviewed.items()} ==
            {k: digest for k, digest in packed.items() if not k.startswith("sources/")},
            "Source review does not match the exact runtime/disk release")
    for name, row in reviewed.items():
        require((tree / name).stat().st_size == row["bytes"], f"Wrong reviewed runtime size: {name}")
    check_profile_runtime(tree)
    check_console_notice_bundle_digest(tree / "runtime")
    verify_qualified_disk(tree, disk_pin)


def check_console_notice_bundle_digest(runtime):
    path = runtime / "bundle-digests.json"
    if path.exists():
        regular(path, 4096)
        data = json.loads(path.read_bytes(), object_pairs_hook=unique)
        expected = {name.split("/", 1)[1]: row["sha256"] for name, row in NOTICE_RUNTIME.items()
                    if name != "runtime/CONSOLE-NOTICES.txt"}
        require(data == expected, "Stock console receipt does not match the reviewed assets and CSS notice")


def check_profile_runtime(tree):
    runtime = tree / "runtime"
    payload = json.loads((runtime / "arm64-assets.json").read_bytes())
    require(type(payload.get("format")) is int and payload["format"] == 2
            and set(payload["files"]) == DEBIAN_PAYLOAD
            and (runtime / "DEBIAN-AWSCLI-NOTICE.txt").is_file()
            and not (runtime / "AWS-CLI-THIRD-PARTY-LICENSES.txt").exists(),
            "Expected schema-2 Debian CLI runtime and matching notice, without the vendor installer")


def check_runtime_parts(runtime):
    payload = json.loads((runtime / "arm64-assets.json").read_bytes())
    used = {f"parts/{part}.bin" for file in payload["files"].values() for part in file["parts"]}
    seen = {p.relative_to(runtime).as_posix() for folder in ("parts", "runtime/parts")
            for p in (runtime / folder).rglob("*") if not p.is_dir()}
    require(seen == used, "Unreferenced ARM64 runtime payload")


def pack(tree, output):
    check_profile_runtime(tree)
    check_runtime_parts(tree / "runtime")
    check_console_notice_bundle_digest(tree / "runtime")
    manifest_pin = validate_pages(tree)
    require(SHA.fullmatch(manifest_pin), "ARM64 manifest was not created")
    paths = json.loads((tree / "release-manifest.json").read_bytes())["files"]
    with output.open("xb") as out, gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=0, compresslevel=6) as gz, \
            tarfile.open(mode="w|", format=tarfile.USTAR_FORMAT, fileobj=gz) as tar:
        for name in sorted([*paths, "release-manifest.json"]):
            with (tree / name).open("rb") as file:
                add(tar, name, os.fstat(file.fileno()).st_size, file)
    require(0 < output.stat().st_size <= RUNTIME_LIMIT + SOURCE_LIMIT, "ARM64 archive exceeds transport budget")
    with output.open("rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    return {"bytes": output.stat().st_size, "sha256": digest, "manifestSha256": manifest_pin}


def packager_identity():
    return base_recipes.clean_checkout(ROOT)


def build(inputs, review_path, pin, output):
    regular(review_path, REVIEW_LIMIT)
    raw = review_path.read_bytes()
    bom, size = review(raw, pin)
    commit, tree_sha = packager_identity()
    require((bom["packagerCommit"], bom["packagerTree"]) == (commit, tree_sha), "Wrong clean packager checkout")
    require(inputs.is_dir() and inputs.resolve() == inputs, "Expected a regular ARM64 input directory")
    require(not output.exists() and not output.is_symlink(), "ARM64 output directory must be new")
    # At most one unpacked release plus one archive concurrently, in
    # addition to existing read-only inputs. Reserve metadata/codec slack.
    require(shutil.disk_usage(output.parent).free >= 2 * size + 64 * MIB,
            "Insufficient scratch space for ARM64 packing and cold verification")
    with tempfile.TemporaryDirectory(dir=output.parent) as scratch:
        work = Path(scratch).resolve()
        archive = work / MEMBER
        with tempfile.TemporaryDirectory(dir=work) as staging:
            tree = Path(staging)
            stage(inputs, tree, raw, bom)
            expected = pack(tree, archive)
        cold = work / "cold"
        subprocess.run([sys.executable, "-I", "-B", ROOT / "scripts/landing/prepare-arm64-pages-release.py",
                        archive, expected["sha256"], cold], check=True, env={"PATH": os.environ["PATH"]})
        validate_pages(cold, expected["manifestSha256"])
        verify_sources(cold, pin, commit, tree_sha)
        require(packager_identity() == (commit, tree_sha), "Packager checkout changed while assembling the candidate")
        output.mkdir(mode=0o700)
        archive.rename(output / MEMBER)
    return {"expected": {**expected, "reviewSha256": pin}}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    mode = cli.add_subparsers(dest="mode", required=True)
    pack_cli = mode.add_parser("build")
    pack_cli.add_argument("inputs", type=Path)
    pack_cli.add_argument("review", type=Path)
    pack_cli.add_argument("review_sha256")
    pack_cli.add_argument("output", type=Path)
    verify_cli = mode.add_parser("verify-sources")
    verify_cli.add_argument("tree", type=Path)
    verify_cli.add_argument("review_sha256")
    verify_cli.add_argument("packager_commit")
    args = cli.parse_args()
    if args.mode == "verify-sources":
        verify_sources(args.tree.absolute(), args.review_sha256, args.packager_commit)
    else:
        result = build(args.inputs.absolute(), args.review.absolute(), args.review_sha256, args.output.absolute())
        print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
