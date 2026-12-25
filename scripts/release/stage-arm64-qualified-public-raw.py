"""Locally stage exact reviewed Keep It Cold ARM64 raw inputs. Never upload."""

import argparse
from contextlib import contextmanager
import ctypes
import errno
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("materials", HERE / "arm64-practice-materials.py")
materials = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(materials)
bridge, candidate, release = materials.bridge, materials.candidate, materials.release
require = materials.require
MIB = bridge.MIB
PAYLOAD_PART = 4 * MIB
RENAME_NOREPLACE = 1
LIMIT = 12 * 1024
# Byte identities measured together on Jammy ARM64, run 51733925079.
DISK = {"bytes": 112340992, "sha256": "1ad01b3ef9d310ad603b8d8e4165c8a798ab98c43b3c3b21e16ea886fffee16e"}
PAYLOAD = {"bytes": 3090, "sha256": "f2b005ea66511b38c0ade19ec848ba06448fdf76c7000d051753269d46b5dcb1"}
DPKG = {"bytes": 10734, "sha256": "1fe7a8f09584a278450781c5895ec6781eda07eb4ff5b31e38642460ab309c79"}
DEBIAN_NOTICE = "70f4de4d187527d7b3bc22ffd4b752c95f84310218e3f9d3aa438950f444c3e6"
JAMMY_GPGV = {"name": "jammy-arm64-gpgv",
              "binarySha256": "e8bad70745029fb1e2dc7edfa98cfd68bd6b551e14b1920fbb3d5efeffc01722"}
THIRD_PARTY = "THIRD-PARTY-NOTICES.txt"
THIRD_PARTY_ADDITIONS = Path(__file__).resolve().with_name("arm64-third-party-additions.md")
NOTICE_OVERLAY = {"embedded-console.css.LEGAL.txt", "CONSOLE-NOTICES.txt", THIRD_PARTY, "bundle-digests.json"}
REVIEWED_SOURCES = {"build-recipes.tar.gz", "remaining-sources.tar.gz", "README.md"}
HASH_FIELDS = {"baseRecipeReviewSha256", "remainingInventorySha256", "closureReviewSha256", "toolsLockSha256"}
GIT_FIELDS = {"packagerCommit", "packagerTree"}


def approval(raw, sha):
    require(0 < len(raw) <= LIMIT and bridge.digest(sha) and bridge.sha(raw) == sha,
            "Missing independently pinned raw-staging approval")
    data = bridge.parsed(raw)
    bridge.keys(data, {"format", "scope", "redistribution", "expected", *HASH_FIELDS, *GIT_FIELDS},
                "raw-staging approval")
    require(type(data["format"]) is int and data["format"] == 1
            and data["scope"] == "stage-independently-reviewed-arm64-public-raw"
            and data["redistribution"] == "independently-reviewed-public-actions-artifacts",
            "Raw staging needs independent exact-byte redistribution review")
    require(all(bridge.digest(data[k], release.COMMIT) for k in GIT_FIELDS)
            and all(bridge.digest(data[k]) for k in HASH_FIELDS), "Bad pinned raw-staging field")
    bridge.keys(data["expected"], {"reviewSha256"}, "raw file review pin")
    require(bridge.digest(data["expected"]["reviewSha256"]), "Missing complete independent raw file review")
    return data


@contextmanager
def open_input(path, label):
    try:
        require(path.resolve() == path, "Noncanonical source path: " + label)
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except (OSError, RuntimeError):
        raise ValueError("Missing or inaccessible raw source: " + label) from None
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_size > 0, "Expected regular source: " + label)
        yield stream, info.st_size


def small(path, limit, label):
    with open_input(path, label) as (stream, size):
        require(size <= limit, "Oversized source record: " + label)
        contents = stream.read(limit + 1)
        require(len(contents) == size, "Source record changed: " + label)
        return contents


def pin_fields(row):
    return {key: row[key] for key in ("bytes", "sha256")}


def native_records(qa, measured, files):
    require(pin_fields(files["runtime/arm64-assets.json"]) == PAYLOAD
            and files["sources/guest-dpkg.tsv"] == DPKG
            and files["runtime/DEBIAN-AWSCLI-NOTICE.txt"]["sha256"] == DEBIAN_NOTICE,
            "Reviewed payload, package table, or notice differs from the same-runtime ARM64 qualification")
    disk = bridge.parsed(small(qa / "debian-qa/qa-disk.json", LIMIT, "native disk record"))
    require(disk == {"kind": "qa-only-debian-awscli-arm64", **DISK, "twoIndependentBuildsMatch": True}
            and type(disk["twoIndependentBuildsMatch"]) is bool, "Wrong native Jammy ARM64 disk")
    proof = bridge.parsed(small(measured / "source-only-review.json", LIMIT, "signed source measurement"))
    require(proof.get("releaseReady") is False and proof.get("externalBytes") == materials.EXTERNAL["bytes"]
            and proof.get("externalSha256") == materials.EXTERNAL["sha256"] and proof.get("externalMembers") == 556
            and proof.get("debianGuestNoticeSha256") == DEBIAN_NOTICE and proof.get("metadataVerifier") == JAMMY_GPGV,
            "Source measurement is not the signed same-image Jammy profile")


def source_path(qa, measured, reviewed, name):
    group, leaf = name.split("/", 1)
    # All names come from verified_review; keep explicit transport routes to
    # avoid copying surrounding logs, launch configuration, or guest state.
    if group == "runtime":
        if leaf in NOTICE_OVERLAY:
            return reviewed / "runtime-overlay" / leaf
        return qa / "site/keep-it-cold/practice/arm64-e2e-proof" / leaf
    if group == "disk":
        require(leaf == "arm64-disk-manifest.json" or re.fullmatch(r"arm64-parts/[a-f0-9]{64}\.part", leaf),
                "Unexpected disk member in raw file review")
        return qa / "site/keep-it-cold" / leaf
    if group == "sources":
        if leaf == "external-inputs.tar":
            return measured / leaf
        if leaf == "guest-dpkg.tsv":
            return qa / "debian-qa/after-1.tsv"
        if leaf in REVIEWED_SOURCES:
            return reviewed / "sources" / leaf
    raise ValueError("No reviewed raw source route: " + name)


def require_third_party_notice(qa, reviewed):
    original = small(qa / "site/keep-it-cold/practice/arm64-e2e-proof" / THIRD_PARTY, MIB, "original third-party notice")
    require(small(reviewed / "runtime-overlay" / THIRD_PARTY, MIB, "reviewed third-party notice") ==
            original + THIRD_PARTY_ADDITIONS.read_bytes(),
            "The reviewed third-party notice is not the original notice followed by the packager's additions")


def require_runtime_inventory(rows):
    # Read the actual required Pages set from clean, trusted packager code, not
    # by recursively copying the qualifier's working directory. The only
    # additional file supported in this raw profile is the scoped notice receipt.
    code = '''
        import {requiredArm64PagesFiles} from './scripts/landing/stage-arm64-pages-release.mjs';
        process.stdout.write(JSON.stringify(requiredArm64PagesFiles));
    '''
    expected = subprocess.check_output(
        ["node", "--input-type=module", "-e", code], cwd=materials.ROOT, timeout=15,
        env={"PATH": os.environ["PATH"], "LC_ALL": "C", "TZ": "UTC"},
    )
    required = {name for name in bridge.parsed(expected) if name.startswith("runtime/")}
    seen = {name for name in rows if name.startswith("runtime/")
            and not re.fullmatch(r"runtime/parts/[a-f0-9]{64}\.bin", name)}
    require(bool(required) and required <= seen <= required | {"runtime/bundle-digests.json"},
            "Review must cover the complete qualified Pages runtime and only scoped optional notice metadata")


def offline():
    bridge.no_credentials()
    require(not any(os.environ.get(key) for key in (
        "AWS_SECRET_ACCESS_KEY", "AWS_SECURITY_TOKEN", "AWS_PROFILE", "AWS_DEFAULT_PROFILE",
        "AWS_WEB_IDENTITY_TOKEN_FILE", "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
    )), "Offline staging must not have credentials or cloud identity configuration")


def verify_paths(qa, measured, reviewed, output):
    for directory in (qa, measured, reviewed, output.parent):
        require(directory.resolve() == directory and directory.is_dir(), "Expected canonical input/work directory")
    require(not output.is_relative_to(materials.ROOT), "Raw destination must be outside the packager checkout")
    require(not output.exists() and not output.is_symlink()
            and not any(output.is_relative_to(root) for root in (qa, measured, reviewed)),
            "Raw destination must be fresh and separate from its inputs")


@contextmanager
def directory_fd(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        yield fd
    finally:
        os.close(fd)


def install_new_directory(staged, output):
    # Linux atomically refuses any existing destination, even an empty
    # directory created after verify_paths. There is no weaker fallback.
    require(sys.platform == "linux", "Raw staging requires Linux atomic directory installation")
    rename = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
    require(rename is not None, "Linux renameat2 is unavailable")
    rename.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint)
    rename.restype = ctypes.c_int
    with directory_fd(staged.parent) as src, directory_fd(output.parent) as dst:
        if rename(src, os.fsencode(staged.name), dst, os.fsencode(output.name), RENAME_NOREPLACE) != 0:
            failure = ctypes.get_errno()
            require(failure != errno.EEXIST, "Raw destination already exists")
            raise OSError(failure, "Atomic raw directory installation failed: " + os.strerror(failure))


def verify_runtime_payload(runtime):
    # The BOM alone cannot bind a correctly named chunk or its ordering to the
    # native/browser qualification. Pin the actual manifest, then walk every
    # payload in its declared order, bounding reads to the fixed 4 MiB cadence.
    raw = small(runtime / "arm64-assets.json", 32 * 1024, "runtime payload manifest")
    require(len(raw) == PAYLOAD["bytes"] and bridge.sha(raw) == PAYLOAD["sha256"],
            "Runtime bytes do not match the qualified payload manifest")
    pin_literal = json.dumps(PAYLOAD, separators=(",", ":"))
    require(small(runtime / "runtime-pin.mjs", 4096, "runtime bootstrap pin") ==
            ("export const manifestPin = " + pin_literal + ";\n").encode(),
            "Browser JavaScript runtime pin differs from the qualified payload")
    payload = bridge.parsed(raw)
    bridge.keys(payload, {"format", "files"}, "runtime manifest")
    require(type(payload["format"]) is int and payload["format"] == 2, "Wrong qualified runtime schema")
    bridge.keys(payload["files"], candidate.DEBIAN_PAYLOAD, "Debian CLI runtime payloads")
    for name, row in sorted(payload["files"].items()):
        bridge.keys(row, {"bytes", "sha256", "parts"}, "runtime payload")
        release.pin(row, candidate.RUNTIME_LIMIT)
        total, parts = row["bytes"], row["parts"]
        require(type(parts) is list and len(parts) == (total + PAYLOAD_PART - 1) // PAYLOAD_PART,
                "Wrong runtime part count: " + name)
        whole = hashlib.sha256()
        remaining = total
        for part in parts:
            require(bridge.digest(part), "Invalid runtime part digest: " + name)
            length = min(remaining, PAYLOAD_PART)
            with open_input(runtime / "parts" / (part + ".bin"), f"{name} runtime part") as (stream, size):
                require(size == length, "Wrong qualified runtime part length: " + name)
                checked = candidate.Checked(stream, length)
                while checked.count < length:
                    block = checked.read(MIB)
                    require(block, "Truncated qualified runtime part: " + name)
                    whole.update(block)
                require(checked.digest.hexdigest() == part and not stream.read(1),
                        "Runtime part bytes do not match name: " + name)
            remaining -= length
        require(remaining == 0 and whole.hexdigest() == row["sha256"],
                "Ordered runtime parts do not match the qualified payload: " + name)
    candidate.check_runtime_parts(runtime)


def verify_external_sources(path, bom):
    # The stage's verified_write has already checked the whole pinned tar.
    # Now use the same six real CPython WASI roles required by the materializer.
    with open_input(path, "reviewed external source archive") as (stream, count):
        require(count == materials.EXTERNAL["bytes"], "Wrong verified external archive length")
        candidate.external_profile(stream, bom)
        stream.seek(0)
        materials.verify_cpython_external(stream)


def stage(qa, measured, reviewed, approval_path, approval_sha256, output):
    offline()
    plan = approval(small(approval_path, LIMIT, "raw-staging approval"), approval_sha256)
    identity = (plan["packagerCommit"], plan["packagerTree"])
    require(candidate.packager_identity() == identity, "Wrong clean packager checkout")
    verify_paths(qa, measured, reviewed, output)

    review = small(reviewed / "review.json", candidate.REVIEW_LIMIT, "complete raw file review")
    bom, _ = materials.verified_review(review, plan)
    tools = small(reviewed / bridge.TOOLS, bridge.TOOLS_LIMIT, "browser tool lock")
    bridge.validate_tools(tools, plan["toolsLockSha256"])
    native_records(qa, measured, bom["files"])
    rows = {name: pin_fields(row) for name, row in bom["files"].items() if name not in materials.PRINCIPALS}
    require_runtime_inventory(rows)
    require_third_party_notice(qa, reviewed)
    sources = {name: source_path(qa, measured, reviewed, name) for name in rows}
    for name, path in sorted(sources.items()):
        with open_input(path, name) as (_, size):
            require(size == rows[name]["bytes"], "Wrong reviewed raw input length: " + name)
    total = len(review) + len(tools) + sum(row["bytes"] for row in rows.values())
    require(shutil.disk_usage(output.parent).free >= total + 64 * MIB, "Insufficient scratch to stage reviewed raw files")

    with tempfile.TemporaryDirectory(prefix=".arm64-raw-", dir=output.parent) as temp:
        raw = Path(temp) / "raw"
        raw.mkdir(mode=0o700)
        inputs = raw / "inputs"
        for name, path in sorted(sources.items()):
            dest = inputs / name
            dest.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with open_input(path, name) as (stream, size):
                require(size == rows[name]["bytes"], "Raw input size changed: " + name)
                release.verified_write(stream, dest, rows[name])
        (raw / "review.json").write_bytes(review)
        (raw / bridge.TOOLS).write_bytes(tools)
        materials.path_set(raw, materials.raw_paths(bom))

        runtime = inputs / "runtime"
        candidate.check_profile_runtime(inputs)
        verify_runtime_payload(runtime)
        candidate.check_console_notice_bundle_digest(runtime)
        verify_external_sources(inputs / "sources/external-inputs.tar", bom)
        with (inputs / "sources/build-recipes.tar.gz").open("rb") as stream:
            require(candidate.verify_build_recipes(stream, bom) == DISK,
                    "Independent build recipes did not qualify the replayed disk")
        candidate.verify_qualified_disk(inputs, DISK)
        disk = bridge.parsed(small(inputs / "disk/arm64-disk-manifest.json", 24 * 1024, "disk part manifest"))
        require({name for name in rows if name.startswith("disk/")} ==
                {"disk/arm64-disk-manifest.json", *("disk/arm64-parts/" + item + ".part" for item in disk["hashes"])},
                "Full reviewed disk digest inventory differs")
        materials.verify_remaining(inputs / materials.REMAINING, rows[materials.REMAINING], plan, bom)
        require(candidate.packager_identity() == identity, "Packager checkout changed while staging")
        install_new_directory(raw, output)
    return {"scope": "local-reviewed-arm64-raw-materials-only", "files": len(rows) + 2,
            "inputBytes": total, "uploaded": False, "releaseReady": False}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("qualified_base", "measured_sources", "reviewed_inputs", "approval"):
        cli.add_argument(name, type=Path)
    cli.add_argument("approval_sha256")
    cli.add_argument("output", type=Path)
    args = cli.parse_args()
    os.umask(0o077)
    print(json.dumps(stage(args.qualified_base.absolute(), args.measured_sources.absolute(),
                           args.reviewed_inputs.absolute(), args.approval.absolute(), args.approval_sha256,
                           args.output.absolute()), sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except (EOFError, OSError, ValueError, KeyError, TypeError, tarfile.TarError, subprocess.SubprocessError) as error:
        sys.exit("Raw qualification stopped: " + str(error))
