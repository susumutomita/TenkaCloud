"""Stage bounded ARM64 evidence offline; never download, build, deploy or approve it."""

import argparse
import difflib
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import zlib

ROOT = Path(__file__).resolve().parents[2]
PROFILES = Path(__file__).resolve().with_name("arm64-base-recipes")
LOCK = "historical.lock.json"
LOCK_PIN = "e9d765beff69ab2245af9c897f65d6c0f32fca9c9047471d9709af2eafa332e9"
INVENTORY = "00-recipe-inventory.json"
RECIPE = "README.md"
EVIDENCE_NAME = "build-recipes-evidence-only.tar.gz"
REVIEWED_NAME = "reviewed-build-recipes.tar.gz"
VERSION = "debian-awscli-2.23.6-1-arm64"
DEBIAN_LOCK = "debian-kit/ci-debian/" + VERSION + ".lock.json"
HEX40 = re.compile(r"[a-f0-9]{40}")
HEX64 = re.compile(r"[a-f0-9]{64}")
NAME = re.compile(r"[-A-Za-z0-9_.@+~]+(?:/[-A-Za-z0-9_.@+~]+)*")
PKG = re.compile(r"[A-Za-z0-9][A-Za-z0-9+.:~_-]*")
MEMBERS = 512
MIB = 1 << 20
FILE_LIMIT = 4 * MIB
LIMIT = 20 * MIB
JAMMY = "qualification/jammy-run-observation.json"
SIMULATOR = ("3db2a08c04175af48f28bb7baeb2adcd7fea255f", "36eca85acd6bb6237a8ff640a86ae93ba404b8ef")
REVIEW = "candidate/independent-recipe-review.json"
ORIGIN_KEYS = ("productCommit", "productTree", "simulatorCommit", "simulatorTree")
PACKAGER_KEYS = ("packagerCommit", "packagerTree")
TARGET_KEYS = (*ORIGIN_KEYS, *PACKAGER_KEYS)
RUNTIME_GRAPH = "proof/product-runtime-graph.json"
# Complete repository subtrees for the first-party exercise and Pages reader.
# The small extra blob list comes from the staged test and serving glue.
GRAPH_OBJECTS = {
    "examples/keep-it-cold": "tree", "functions": "tree",
    "landing/_routes.json": "blob", "landing/_headers": None,
    "packages/web-kit/src/brand/brand.css": "blob",
    "scripts/landing/arm64-practice-release-entry.mjs": "blob",
    "scripts/landing/pack-arm64-practice-payload.mjs": "blob",
    "scripts/landing/stage-arm64-pages-release.mjs": "blob",
    "scripts/landing/stamp-asset-versions.ts": "blob",
    "scripts/landing/keep-it-cold-practice.ts": "blob",
    "scripts/landing/keep-it-cold-release.ts": "blob",
    "wrangler.toml": "blob",
}
PRACTICE = "examples/keep-it-cold/practice/"
SCRIPT_RUNTIME = {
    "runtime/arm64-practice.mjs": "scripts/landing/arm64-practice-release-entry.mjs",
    **{"runtime/" + name: PRACTICE + name for name in (
        "arm64-practice-cli.mjs", "arm64-practice-entry.mjs", "arm64-practice-payload.mjs",
        "arm64-practice-runtime.mjs", "arm64-practice-workspace.mjs", "arm64-game.mjs",
        "arm64-exercise-bootstrap.mjs", "arm64-terminal-view.mjs", "arm64-readback.mjs",
        "arm64-recovery-runner.mjs", "arm64-console.html", "arm64-console-entry.mjs",
        "arm64-console-frame.mjs", "arm64-console-lifecycle.mjs", "arm64-console-logs-request.mjs",
        "arm64-console-iam-request.mjs", "arm64-console-lambda-request.mjs", "arm64-console-session.mjs",
        "arm64-console-trail-request.mjs", "arm64-console-transport.mjs", "parity.mjs", "shared-mounts.mjs",
        "recovery-runtime.mjs", "recovery-worker.mjs",
    )},
}
SOURCE_PAYLOAD = {
    "starter-controller.py": PRACTICE + "guest/seed/controller.py",
    "arm64-practice-aws-config": PRACTICE + "arm64-practice-aws-config",
    "arm64-provision-repair-profile.sh": PRACTICE + "arm64-provision-repair-profile.sh",
}
PENDING_FINAL = (
    "Fresh same-input qualification and actual retained disk, package and source build records",
    "Independent final product/runtime/disk and corresponding sources review",
)
PENDING_ALWAYS = (
    "Full source and distribution-rights review, including materials outside this recipe archive",
    "Independent runtime rebuild, artifact publication and deployment verification",
)
CANDIDATE_FILES = {
    "guest/before-dpkg.tsv", "guest/after-dpkg.tsv", "guest/dpkg-notice-map.json", "guest/qa-disk.json",
    "runtime/arm64-assets.json", "proof/runtime-inputs.json", "proof/source-only-review.json",
    "proof/same-runtime-qualification.json", "proof/toolchain-versions.json", "proof/qualifying-workflow.yml",
    RUNTIME_GRAPH,
}
RUNTIME_FILES = {
    "simulator", "guest-seed", "console-op", "starter-controller.py", "zip-arm64",
    "arm64-practice-aws-config", "arm64-provision-repair-profile.sh",
}


def require(value, error):
    if not value:
        raise ValueError(error)


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "Duplicate JSON key in recipe evidence")
    return result


def parse(raw):
    return json.loads(raw, object_pairs_hook=unique)


def encode(value):
    return (json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def git_blob(data):
    return hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest()


def pin(raw):
    return {"bytes": len(raw), "sha256": digest(raw)}


def valid_hash(value, pattern=HEX64):
    return isinstance(value, str) and pattern.fullmatch(value) is not None


def valid_name(name):
    return (len(name) <= 255 and NAME.fullmatch(name) is not None
            and not {".", ".."}.intersection(name.split("/")))


def read(path, maximum=FILE_LIMIT):
    require(path.resolve() == path and path.is_file() and 0 < path.stat().st_size <= maximum,
            f"Missing or unbounded regular file: {path.name}")
    with path.open("rb") as file:
        raw = file.read(maximum + 1)
    require(0 < len(raw) <= maximum, f"Wrong recipe size: {path.name}")
    return raw


def git(root, *args):
    # Git reads only the local object DB. A protected builder must acquire the
    # exact origin objects in advance; this verifier never fetches promises.
    env = {"PATH": os.environ["PATH"], "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
           "GIT_OPTIONAL_LOCKS": "0", "GIT_NO_LAZY_FETCH": "1", "GIT_TERMINAL_PROMPT": "0"}
    return subprocess.check_output([
        "git", "--no-replace-objects", "-c", "core.fsmonitor=false", "-c", "core.ignoreStat=false",
        "-C", str(root), *args,
    ], env=env, timeout=30)


def oid(root, ref):
    return git(root, "rev-parse", "--verify", ref).decode().strip()


def clean_checkout(root):
    require(Path(git(root, "rev-parse", "--show-toplevel").decode().strip()) == root,
            "Expected packager checkout root")
    marks = git(root, "ls-files", "-v", "-z").split(b"\0")
    require(not any(mark and (mark[:1].islower() or mark.startswith(b"S ")) for mark in marks),
            "Packager checkout uses hidden index flags or sparse paths")
    require(not git(root, "status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=none", "-z"),
            "Packager checkout must be clean")
    return oid(root, "HEAD^{commit}"), oid(root, "HEAD^{tree}")


def require_target(target):
    require(type(target) is dict and target.keys() == set(TARGET_KEYS)
            and all(valid_hash(field, HEX40) for field in target.values())
            and (target["simulatorCommit"], target["simulatorTree"]) == SIMULATOR,
            "Unexpected reviewed origin, packager or Simulator revisions")


def source_objects(root, commit):
    rows = {}
    for line in git(root, "ls-tree", "-z", commit, "--", *GRAPH_OBJECTS).split(b"\0"):
        if line:
            fields, path = line.decode().split("\t", 1)
            mode, kind, object_id = fields.split()
            rows[path] = {"mode": mode, "kind": kind, "object": object_id}
    for path, expected in GRAPH_OBJECTS.items():
        actual = rows.get(path)
        require((actual is None if expected is None else actual is not None and actual["kind"] == expected
                 and actual["mode"] in {"040000", "100644", "100755"} and valid_hash(actual["object"], HEX40)),
                f"Unexpected object on qualified product graph: {path}")
    require(rows.keys() <= GRAPH_OBJECTS.keys(), "Unexpected product graph objects")
    return {name: rows.get(name) for name in GRAPH_OBJECTS}


def file_at(root, commit, path):
    reference = f"{commit}:{path}"
    size = int(git(root, "cat-file", "-s", reference))
    require(0 < size <= FILE_LIMIT, f"Source graph file exceeds byte budget: {path}")
    data = git(root, "cat-file", "blob", reference)
    require(len(data) == size, f"Source graph file size changed: {path}")
    return data


def record_product_graph(root, target):
    require_target(target)
    origin, packager = target["productCommit"], target["packagerCommit"]
    for label, commit in (("product", origin), ("packager", packager)):
        require(oid(root, commit + "^{commit}") == commit and oid(root, commit + "^{tree}") == target[label + "Tree"],
                f"Wrong pinned {label} Git tree")
    original = source_objects(root, origin)
    current = source_objects(root, packager)
    mismatches = [name for name in GRAPH_OBJECTS if original[name] != current[name]]
    require(not mismatches, "Origin and packager app/runtime graph differ: " + ", ".join(mismatches))
    return {
        "format": 1, "scope": "same-first-party-arm64-source-graph-only", "target": target,
        "sourceObjects": original, "releaseReady": False,
        "runtimeFiles": {name: pin(file_at(root, origin, path)) for name, path in SCRIPT_RUNTIME.items()},
        "sourcePayloads": {name: pin(file_at(root, origin, path)) for name, path in SOURCE_PAYLOAD.items()},
    }


def checked_graph(raw, target):
    graph = parse(raw)
    require(type(graph.get("format")) is int and graph["format"] == 1 and graph.get("scope") == "same-first-party-arm64-source-graph-only"
            and graph.get("target") == target and graph.get("releaseReady") is False
            and graph.get("sourceObjects", {}).keys() == GRAPH_OBJECTS.keys(),
            "Missing exact origin/packager graph evidence")
    for key, known in (("runtimeFiles", SCRIPT_RUNTIME), ("sourcePayloads", SOURCE_PAYLOAD)):
        pins = graph.get(key, {})
        require(pins.keys() == known.keys(), "Incomplete qualified first-party source graph")
        for name, value in pins.items():
            require(type(value) is dict and value.keys() == {"bytes", "sha256"} and type(value["bytes"]) is int
                    and 0 < value["bytes"] <= FILE_LIMIT and valid_hash(value["sha256"]),
                    f"Invalid source graph pin: {name}")
    return graph


def fixed_inputs():
    raw = read(PROFILES / LOCK)
    require(digest(raw) == LOCK_PIN, "Historical recipe lock changed")
    lock = parse(raw)
    require(lock["format"] == 1 and lock["scope"] == "historical-public-build-recipe-evidence-only"
            and len(lock["retained"]) < MEMBERS, "Invalid historical recipe inventory")
    return lock["retained"], {LOCK: raw, RECIPE: read(PROFILES / RECIPE)}


def verify_historical(members, expected):
    require(members.keys() == expected.keys(), "Incomplete or unexpected historical recipe materials")
    for name, rec in expected.items():
        raw = members[name]
        require(valid_name(name) and pin(raw) == rec["pin"], f"Wrong historical bytes: {name}")
        if rec["origin"]["kind"] == "git-blob":
            require(git_blob(raw) == rec["origin"]["blob"], f"Wrong Git object: {name}")
    handoff = parse(members["debian-kit/ci-debian/handoff-files.json"])
    require(len(handoff["files"]) == 20 and all(
        pin(members["debian-kit/" + name]) == row for name, row in handoff["files"].items()),
        "Wrong historical Debian build recipe handoff")
    path = "guest/tools/mktree.py"
    original = members["unkernel/" + path]
    workflow = members["qualification/verify-debian-arm64-same-image.yml"]
    edit = b'with tarfile.open(src) as t, tarfile.open(out, "w", format=tarfile.GNU_FORMAT) as o:'
    require(original.count(edit) == workflow.count(edit) == 1, "Wrong historical PAX source edit")
    modified = original.replace(edit, edit.replace(b"GNU_FORMAT", b"PAX_FORMAT"))
    expected_patch = b"".join(difflib.diff_bytes(
        difflib.unified_diff, original.splitlines(keepends=True), modified.splitlines(keepends=True),
        fromfile=("a/" + path).encode(), tofile=("b/" + path).encode(),
    ))
    patch_origin = parse(members["qualification/jammy-mktree-pax-origin.json"])
    require(members["qualification/jammy-mktree-pax.patch"] == expected_patch
            and patch_origin["from"] == {"worktreePath": "unkernel/" + path, "sha256": digest(original)}
            and patch_origin["to"] == {"sha256": digest(modified)}
            and patch_origin["workflowGitBlob"] == git_blob(workflow), "Wrong historical PAX patch provenance")
    series = members["unkernel/kernel/patches/linux/series"].decode().splitlines()
    folder = "unkernel/kernel/patches/linux/"
    require(len(series) == len(set(series)) == 46
            and {folder + path for path in series} ==
            {name for name in expected if name.startswith(folder) and name.endswith(".patch")},
            "Wrong ordered Linux patch set")


def check_review(raw, expected_sha):
    require(valid_hash(expected_sha) and digest(raw) == expected_sha, "Wrong independent recipe review digest")
    review = parse(raw)
    require(type(review) is dict and set(review) == {"format", "scope", "profile", "target", "files"}
            and type(review["format"]) is int and review["format"] == 2
            and review["scope"] == "arm64-recipe-inputs-only" and review["profile"] == VERSION,
            "Missing independent exact build recipe review")
    require_target(review["target"])
    files = review["files"]
    require(type(files) is dict and files.keys() == CANDIDATE_FILES, "Missing actual candidate build records")
    for name, value in files.items():
        require(type(value) is dict and set(value) == {"bytes", "sha256"} and type(value["bytes"]) is int
                and 0 < value["bytes"] <= FILE_LIMIT and valid_hash(value["sha256"]), f"Invalid recipe pin: {name}")
    return review


def dpkg(raw):
    packages = {}
    for line in raw.decode().splitlines():
        fields = line.split("\t")
        require(len(fields) == 6, "Malformed DPKG inventory row")
        state, name, version, architecture, source, source_version = fields
        if state == "ii ":
            require(name not in packages and all(PKG.fullmatch(x) for x in fields[1:]), "Invalid installed package")
            packages[name] = (version, architecture, source, source_version)
        else:
            require(state == "rc ", "Unfinished DPKG package state")
    return packages


def check_dpkg(records, lock):
    before_raw = records["guest/before-dpkg.tsv"]
    after_raw = records["guest/after-dpkg.tsv"]
    before, after = dpkg(before_raw), dpkg(after_raw)
    stock = {name: (source, version) for name, source, version in lock["image"]["installedPackages"]}
    require(len(before) == 151 and {name: row[2:] for name, row in before.items()} == stock,
            "Original DPKG inventory does not match the pinned guest")
    require(len(after) == 186 and all(after.get(name) == row for name, row in before.items()),
            "Final guest replaced or removed a stock package")
    delta = {name.split(":", 1)[0]: row for name, row in after.items() if name not in before}
    wanted = {name: (row["Version"], row["Architecture"], *row["sourcePin"])
              for name, row in lock["candidate"].items()}
    require(len(delta) == 35 and delta == wanted, "Final guest package additions differ from the lock")
    raw = records["guest/dpkg-notice-map.json"]
    notice = parse(raw)
    copyrights = notice.get("packageCopyrights", {})
    require(notice.get("beforeInventorySha256") == digest(before_raw)
            and notice.get("afterInventorySha256") == digest(after_raw)
            and copyrights.keys() == after.keys() and notice.get("commonLicenses")
            and valid_hash(notice.get("noticeSha256")) and notice.get("releaseReady") is False,
            "Guest notice map does not match the two DPKG inventories")
    required = ("version", "architecture", "source", "sourceVersion")
    for name, row in copyrights.items():
        require(tuple(row.get(field) for field in required) == after[name] and valid_hash(row.get("sha256")),
                f"Notice source does not match DPKG: {name}")
    return notice["noticeSha256"]


def check_runtime_tuple(records, target):
    disk = parse(records["guest/qa-disk.json"])
    require(disk.get("kind") == "qa-only-debian-awscli-arm64" and disk.get("twoIndependentBuildsMatch") is True
            and type(disk.get("bytes")) is int and 77791232 < disk["bytes"] <= 160 * MIB
            and valid_hash(disk.get("sha256")), "Expected evidence of two matching native guest builds")
    raw = records["runtime/arm64-assets.json"]
    runtime = parse(raw)
    require(type(runtime.get("format")) is int and runtime["format"] == 2
            and type(runtime.get("files")) is dict and runtime["files"].keys() == RUNTIME_FILES,
            "Wrong ARM64 runtime schema")
    inputs = parse(records["proof/runtime-inputs.json"])
    require(inputs.get("disk") == disk and inputs.get("runtimePayloadManifest") == pin(raw)
            and inputs.get("releaseReady") is False, "Runtime input record does not bind the exact disk and payload")
    binaries = inputs.get("binaries", {})
    require(binaries.keys() == {"simulator", "guest-seed", "console-op"}, "Missing native Go binary measurements")
    for name, row in binaries.items():
        field = "simulatorCommit" if name == "simulator" else "productCommit"
        require(valid_hash(row.get("sha256")) and row["sha256"] == runtime["files"][name].get("sha256")
                and row.get("vcsRevision") == target[field], f"Wrong built revision or payload bytes: {name}")
    return disk, pin(raw)


def check_measurement(records, notice_sha):
    raw = records["proof/source-only-review.json"]
    measured = parse(raw)
    require(measured.get("noticeMapSha256") == digest(records["guest/dpkg-notice-map.json"])
            and measured.get("runtimeInputEvidenceSha256") == digest(records["proof/runtime-inputs.json"])
            and measured.get("debianGuestNoticeSha256") == notice_sha and measured.get("releaseReady") is False
            and measured.get("externalMembers") == 556 and valid_hash(measured.get("externalSha256"))
            and type(measured.get("externalBytes")) is int and 0 < measured["externalBytes"] <= 854568960
            and measured.get("metadataVerifier") == {"name": "jammy-arm64-gpgv",
                "binarySha256": "e8bad70745029fb1e2dc7edfa98cfd68bd6b551e14b1920fbb3d5efeffc01722"},
            "External source measurement does not bind the notice, verifier and runtime records")
    return pin(raw)


def check_qualification(records, target, disk, runtime, measurement, historical):
    proof = parse(records["proof/same-runtime-qualification.json"])
    run, job = proof.get("run"), proof.get("job")
    require(proof.get("kind") == "same-runtime-defensive-qualification-observation"
            and type(run) is int and run > 0 and run != historical["run"]
            and type(job) is int and job > 0 and job != historical["job"]
            and proof.get("repository") == "susumutomita/TenkaCloud" and proof.get("runner") == "ubuntu-22.04-arm"
            and proof.get("conclusion") == "success"
            and proof.get("target") == {name: target[name] for name in ORIGIN_KEYS}
            and valid_hash(proof.get("workflowCommit"), HEX40) and valid_hash(proof.get("workflowGitBlob"), HEX40)
            and proof["workflowGitBlob"] == git_blob(records["proof/qualifying-workflow.yml"])
            and proof.get("diskSha256") == disk["sha256"] and proof.get("runtimePayloadManifest") == runtime
            and proof.get("sourceMeasurement") == measurement and proof.get("releaseReady") is False,
            "Need fresh same-input qualification, not the nonretained historical run")
    toolchain = parse(records["proof/toolchain-versions.json"])
    versions = toolchain.get("versions", {})
    require(toolchain.get("qualification") == {"run": run, "job": job}
            and toolchain.get("runner") == proof["runner"]
            and versions.keys() == {"go", "node", "npm", "python", "gpgv", "zig", "mkfs.erofs"}
            and all(isinstance(value, str) and 0 < len(value) <= 512 and "\n" not in value
                    for value in versions.values()),
            "Missing tool versions from the exact qualifying build")


def check_candidate(records, raw_review, review_sha, historical):
    review = check_review(raw_review, review_sha)
    require(records.keys() == review["files"].keys(), "Missing candidate build evidence")
    for name, row in review["files"].items():
        require(pin(records[name]) == row, f"Wrong candidate build record: {name}")
    graph = checked_graph(records[RUNTIME_GRAPH], review["target"])
    payload = parse(records["runtime/arm64-assets.json"]).get("files", {})
    for name, value in graph["sourcePayloads"].items():
        require(all(payload.get(name, {}).get(key) == item for key, item in value.items()),
                f"Native source-form payload drift: {name}")
    notice_sha = check_dpkg(records, parse(historical[DEBIAN_LOCK]))
    disk, runtime = check_runtime_tuple(records, review["target"])
    measurement = check_measurement(records, notice_sha)
    check_qualification(records, review["target"], disk, runtime, measurement, parse(historical[JAMMY]))
    return review["target"]


def bindings(records):
    measured = parse(records["proof/source-only-review.json"])
    disk = parse(records["guest/qa-disk.json"])
    return {
        "externalInputs": {"bytes": measured["externalBytes"], "sha256": measured["externalSha256"]},
        "guestDpkg": pin(records["guest/after-dpkg.tsv"]),
        "guestNoticeSha256": measured["debianGuestNoticeSha256"],
        "runtimeManifest": pin(records["runtime/arm64-assets.json"]),
        "disk": {"bytes": disk["bytes"], "sha256": disk["sha256"]},
        "productGraph": parse(records[RUNTIME_GRAPH]),
    }


def bundle(historical, trusted, records=None, raw_review=None, review_sha=None):
    partial = raw_review is None
    scope = "historical-build-recipe-evidence-only" if partial else "independently-pinned-candidate-build-recipes"
    materials = {**trusted, **historical}
    historic = parse(historical[JAMMY])
    target = None
    if not partial:
        target = check_candidate(records, raw_review, review_sha, historical)
        materials.update({"candidate/" + name: raw for name, raw in records.items()})
        materials[REVIEW] = raw_review
    materials[INVENTORY] = encode({
        "format": 1, "profile": VERSION, "scope": scope,
        "historicalQualification": {"run": historic["run"], "job": historic["job"], "head": historic["head"],
                                    "product": historic["product"], "simulator": historic["simulator"]},
        "target": target, "independentRecipeReviewSha256": review_sha, "releaseReady": False,
        "candidateBindings": None if partial else bindings(records),
        "pending": list((PENDING_FINAL if partial else ()) + PENDING_ALWAYS),
        "files": {name: pin(raw) for name, raw in sorted(materials.items())},
    })
    return materials


def normalized_tar(files):
    require(0 < len(files) <= MEMBERS and sum(len(data) for data in files.values()) < LIMIT,
            "Empty base recipe archive or exceeded byte budget")
    out = io.BytesIO()
    seen = set()
    with tarfile.open(fileobj=out, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for name, data in sorted(files.items()):
            require(valid_name(name) and 0 < len(data) <= FILE_LIMIT, f"Unexpected recipe member: {name}")
            require(not seen.intersection(name[:i] for i, char in enumerate(name) if char == "/"),
                    "Conflicting file and directory in base recipe tar")
            seen.add(name)
            item = tarfile.TarInfo(name)
            item.mode, item.size = 0o644, len(data)
            tar.addfile(item, io.BytesIO(data))
    return out.getvalue()


def archive(files):
    out = io.BytesIO()
    with gzip.GzipFile(filename="", fileobj=out, mode="wb", compresslevel=6, mtime=0) as gz:
        gz.write(normalized_tar(files))
    return out.getvalue()


def unpack(compressed):
    """Verify normalized archive shape, never extract files or run archive content."""
    require(0 < len(compressed) <= LIMIT, "Compressed base recipe exceeds byte budget")
    decoder = zlib.decompressobj(wbits=31)
    try:
        raw = decoder.decompress(compressed, LIMIT + MIB)
    except zlib.error as error:
        raise ValueError("Invalid base recipe gzip/checksum") from error
    require(decoder.eof and not decoder.unused_data and not decoder.unconsumed_tail
            and len(raw) < LIMIT + MIB, "Incomplete, extra or oversized base recipe gzip")
    files = {}
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as tar:
        for entry in tar:
            require(valid_name(entry.name) and entry.type == tarfile.REGTYPE
                    and 0 < entry.size <= FILE_LIMIT and len(files) < MEMBERS and entry.name not in files,
                    "Invalid bounded recipe member")
            with tar.extractfile(entry) as stream:
                files[entry.name] = stream.read()
    require(normalized_tar(files) == raw, "Recipe tar is not normalized")
    return files


def verify(raw, want_sha, expected, trusted, review_sha=None):
    require(valid_hash(want_sha) and digest(raw) == want_sha, "Wrong recipe archive digest")
    files = unpack(raw)
    historical = {name: files[name] for name in expected if name in files}
    verify_historical(historical, expected)
    review = files.get(REVIEW)
    require((review is None) == (review_sha is None), "Reviewed recipes require an independent review digest")
    records = {name: files["candidate/" + name] for name in CANDIDATE_FILES if "candidate/" + name in files}
    require(bundle(historical, trusted, records, review, review_sha) == files,
            "Recipe inventory does not match known inputs")
    return historical, parse(files[INVENTORY])


def verify_graph_binding(manifest, root, target):
    require(manifest["scope"] == "independently-pinned-candidate-build-recipes" and manifest["target"] == target,
            "Reviewed build recipes do not belong to the candidate checkout")
    bound = manifest["candidateBindings"]
    require(bound["productGraph"] == record_product_graph(root, target),
            "Reviewed first-party runtime graph does not equal the two pinned Git trees")
    return bound


def verify_reviewed_archive(raw, review_sha, target, root=ROOT):
    """Require approved candidate recipe records; evidence-only archives cannot be renamed into them."""
    require(valid_hash(review_sha), "Expected independent candidate recipe review SHA-256")
    expected, trusted = fixed_inputs()
    _, manifest = verify(raw, digest(raw), expected, trusted, review_sha)
    return verify_graph_binding(manifest, root, target)


def emit(path, data):
    require(path.parent.resolve() == path.parent and path.parent.is_dir()
            and not path.exists() and not path.is_symlink(), "Expected a new recipe archive path")
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        file = Path(tmp) / "input"
        file.write_bytes(data)
        os.link(file, path)  # Atomic no-overwrite publication into local scratch only.


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="operation", required=True)
    stage = sub.add_parser("stage-evidence", help="Keep proven historical build materials, never a release recipe")
    stage.add_argument("materials", type=Path)
    stage.add_argument("output_directory", type=Path)
    reviewed = sub.add_parser("stage-reviewed", help="Attach actual fresh candidate evidence and a pinned independent review")
    reviewed.add_argument("archive", type=Path, help="Historical evidence archive")
    reviewed.add_argument("archive_sha256")
    reviewed.add_argument("candidate_materials", type=Path)
    reviewed.add_argument("independent_review", type=Path)
    reviewed.add_argument("independent_review_sha256")
    reviewed.add_argument("output_directory", type=Path)
    graph = sub.add_parser("record-product-graph", help="Compare the exact product origin to the clean packager HEAD")
    for field in TARGET_KEYS:
        graph.add_argument(field)
    graph.add_argument("--repository", type=Path, default=ROOT)
    check = sub.add_parser("verify")
    check.add_argument("archive", type=Path)
    check.add_argument("archive_sha256")
    check.add_argument("--independent-review-sha256")
    args = parser.parse_args()
    if args.operation == "record-product-graph":
        root = args.repository.resolve()
        target = {name: getattr(args, name) for name in TARGET_KEYS}
        require(clean_checkout(root) == tuple(target[name] for name in PACKAGER_KEYS),
                "Wrong clean packager checkout")
        print(encode(record_product_graph(root, target)).decode(), end="")
        return
    expected, trusted = fixed_inputs()
    if args.operation == "stage-evidence":
        historical = {name: read(args.materials.absolute() / name, row["pin"]["bytes"]) for name, row in expected.items()}
        verify_historical(historical, expected)
        files = bundle(historical, trusted)
        filename = EVIDENCE_NAME
    else:
        raw = read(args.archive.absolute(), LIMIT)
        sha = args.independent_review_sha256 if args.operation == "verify" else None
        historical, manifest = verify(raw, args.archive_sha256, expected, trusted, sha)
        if args.operation == "verify":
            if sha is not None:
                verify_graph_binding(manifest, ROOT, manifest["target"])
            print(encode({"archive": pin(raw), "inventory": manifest}).decode(), end="")
            return
        review_raw = read(args.independent_review.absolute())
        review = check_review(review_raw, args.independent_review_sha256)
        require(clean_checkout(ROOT) == tuple(review["target"][key] for key in PACKAGER_KEYS),
                "Wrong clean packager checkout")
        records = {name: read(args.candidate_materials.absolute() / name, row["bytes"])
                   for name, row in review["files"].items()}
        files = bundle(historical, trusted, records, review_raw, args.independent_review_sha256)
        filename = REVIEWED_NAME
    raw = archive(files)
    sha = digest(raw)
    review_sha = args.independent_review_sha256 if args.operation == "stage-reviewed" else None
    _, manifest = verify(raw, sha, expected, trusted, review_sha)
    if review_sha is not None:
        verify_graph_binding(manifest, ROOT, manifest["target"])
    emit(args.output_directory.absolute() / filename, raw)
    print(encode({"archive": {"name": filename, **pin(raw)}, "inventory": manifest}).decode(), end="")


if __name__ == "__main__":
    main()
