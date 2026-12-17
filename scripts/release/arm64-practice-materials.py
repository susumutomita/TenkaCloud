"""Build a pinned public ARM64 material handoff, not a release or source clearance."""

import argparse
import gzip
import subprocess
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tarfile
import tempfile
from zipfile import BadZipFile, ZIP_DEFLATED, ZIP_STORED, ZipFile

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
KNOWN_ROOT = HERE / "arm64-practice-materials-inputs"
WORKFLOW = ".github/workflows/arm64-practice-materials.yml"
JOB = "materialize"
RAW_ARTIFACT = "keep-it-cold-arm64-qualified-public-raw"
KNOWN_LOCK = "e51edf85dbff1c127c096cb45d593a668b5d5ef78fcadc5da1d095e98f1ad267"
KNOWN_SCOPE = "bounded-public-source-materials-review-not-release"
PRODUCT = ("1991c369af9ebc89fb14da8643f819626fd07c50", "685990091560177c24411081ac77c3ab62d1ec77")
SIMULATOR = ("3db2a08c04175af48f28bb7baeb2adcd7fea255f", "36eca85acd6bb6237a8ff640a86ae93ba404b8ef")
EXTERNAL = {"bytes": 848988160, "sha256": "930217fb9e4902196fe15de765afcc086873b91cbb6281301832b474b1650e69"}
PRINCIPALS = {
    "sources/TenkaCloud.tar.gz": ("TenkaCloud", PRODUCT,
        {"bytes": 32984042, "sha256": "aae41bec4ca87a14a6323aff4b58010d3696651a0ae6cfc0ce49290562353cb1"}),
    "sources/TenkaCloudSimulator.tar.gz": ("TenkaCloudSimulator", SIMULATOR,
        {"bytes": 28373091, "sha256": "2a96b6b95fc1b573ec5e3253167c1ec1a78394f8664ee4dae8f9f4adcb504542"}),
}
KNOWN_MEASURED = {"bytes": 90580636, "sha256": "242995e353a4ad739e74a9fe691c39671079d9b40b28b5290a1513acf8361a9b"}
REMAINING = "sources/remaining-sources.tar.gz"
INVENTORY = "SOURCE-INVENTORY.json"
CLOSURE = "CLOSURE-REVIEW.json"
EVIDENCE_LIMIT = 64 * 1024
ORIGINS = {"productCommit": PRODUCT[0], "productTree": PRODUCT[1],
           "simulatorCommit": SIMULATOR[0], "simulatorTree": SIMULATOR[1]}

# CPython origin/artifacts are from Simulator #915 third_party/python.json
# (blob 1347df04d4d88459d96f76f7b114b2b40521c850), also present at fallback 4e8a224.
# The Go family is bound to the measured 101-input lock and exact native tuple.
CPYTHON_WASI_IDENTITY = {
    "family": "browser-cpython-wasi",
    "python": "3.12.16",
    "wasiSdk": "34.0",
    "sqlite": "3.54.1",
    "cpython": "2c2462afc5d978d31f3d073001fc202d269917ff",
    "sqliteCommit": "57520227c95396ce39ba6ecaac8d475b78dd3964",
    "wasiSdkCommit": "5a0bf653a1a06e1c18867567c5937006d3394a69",
    "wasiLibcCommit": "2e6fb9d8ee0cdf9e431fbcabe8af3115de000a13",
    "llvm": "895aa2c896ada719451be2e3673c83da8ddf1141"
}
NCRUCES_WASI_IDENTITY = {
    "family": "ncruces-go-sqlite-wasi",
    "module": "github.com/ncruces/go-sqlite3@v0.30.0",
    "sqlite": "3.51.0",
    "wasiSdk": "27.0",
    "wasiSdkCommit": "fbdec30656d4099da5c7fd7e8275e4af777ca97e",
    "wasiLibcCommit": "3f7eb4c7d6ede4dde3c4bffa6ed14e8d656fe93f",
    "wasiDefinitionsCommit": "59cbe140561db52fc505555e859de884e0ee7f00",
    "wasmSha256": "e0f1c0053503efb82c5e9df1ccfc4a7d6d5c51beac54b9ad9aed27e22e320a81"
}
CPYTHON_EXTERNAL = {
    "upstream/cpython-2c2462afc5d978d31f3d073001fc202d269917ff.tar.gz": {
        "bytes": 27821778,
        "sha256": "0f0c7ecf175ce9bce5aee4e42f0462ee09dace53d9a6bade8e41234cbdbf0336"
    },
    "upstream/sqlite-57520227c95396ce39ba6ecaac8d475b78dd3964.tar.gz": {
        "bytes": 13458547,
        "sha256": "11e88a37e198edb4895357a160651017da0fe9cf83e4a988503e35d9bb2d97b8"
    },
    "upstream/wasi-sdk-5a0bf653a1a06e1c18867567c5937006d3394a69.tar.gz": {
        "bytes": 48817,
        "sha256": "172899bfe69bd163229091fc463dda25b6788fb068a9d0555e39d56866922c9b"
    },
    "upstream/wasi-libc-2e6fb9d8ee0cdf9e431fbcabe8af3115de000a13.tar.gz": {
        "bytes": 2670964,
        "sha256": "f25ccd526235f7b351f9b49451b75fdd8e23250b9ad8fc9f8f2a19f517a4892f"
    },
    "upstream/compiler-rt-895aa2c896ada719451be2e3673c83da8ddf1141.tar.gz": {
        "bytes": 4687365,
        "sha256": "557f1ebd0fd7e66a8ead07795382b2e8ba1a8735792557e553d94d15c93fa58f"
    },
    "upstream/browser-wasi-shim-0.4.2.tgz": {
        "bytes": 31373,
        "sha256": "9c0281520d0e99f027ec7c1c79b4036c0f8168ed9bf98aba19db4737a1333782"
    }
}
CPYTHON_RUNTIME_SHA = {
    "runtime/python.wasm.gz": "6e637be0e159d1430239aa86573c665bd142af43d571b238e6aa43496df5dd72",
    "runtime/PYTHON-NOTICES.txt": "82dad663657a24338a4d4a450d75bc9b0743d99e6e9acdb515a45926145acc14",
}
NCRUCES_PAYLOAD_SHA = "bc0ac6c58c205104f957ceea9ba5ac02bb7f8f21fa0ce5e9e1152eb31c91871a"
NCRUCES_REQUIRED = ('go/modules/github.com/ncruces/go-sqlite3@v0.30.0.zip', 'go/sqlite/sqlite-autoconf-3510000.tar.gz', 'wasi/source/wasi-definitions-59cbe140.tar.gz', 'wasi/source/wasi-libc-3f7eb4c7.tar.gz')
WASI_EVIDENCE = {
    "recovery-wasi": {
        "linked-libc-and-generated-headers": ('external/upstream/wasi-sdk-5a0bf653a1a06e1c18867567c5937006d3394a69.tar.gz', 'external/upstream/wasi-libc-2e6fb9d8ee0cdf9e431fbcabe8af3115de000a13.tar.gz', 'external/upstream/compiler-rt-895aa2c896ada719451be2e3673c83da8ddf1141.tar.gz'),
        "python-wasi-build-and-redistribution": ('external/upstream/cpython-2c2462afc5d978d31f3d073001fc202d269917ff.tar.gz', 'external/upstream/sqlite-57520227c95396ce39ba6ecaac8d475b78dd3964.tar.gz', 'external/upstream/browser-wasi-shim-0.4.2.tgz'),
    },
    "native-go-sqlite": {
        "native-go-and-linked-sqlite-source": ('remaining/go/modules/github.com/ncruces/go-sqlite3@v0.30.0.zip', 'remaining/go/sqlite/sqlite-autoconf-3510000.tar.gz'),
        "wasm-and-native-binary-build-replay": ('remaining/wasi/source/wasi-definitions-59cbe140.tar.gz', 'remaining/wasi/source/wasi-libc-3f7eb4c7.tar.gz'),
    },
}

# Distinct linked/generated-material questions raised by the verified 101-input
# manifest and the fixed Jammy release profile. Cite the actual related shipped
# files and fixed source packs for each. Do not infer rights or closure from
# counts or from package license names.
SLOTS = {
    "unkernel-sdk": {
        "subjects": ("runtime/sdk/unkernel.wasm", "runtime/sdk/virgl.wasm", "runtime/sdk/kwvk-naga.wasm",
                     "runtime/THIRD-PARTY-NOTICES.txt"),
        "packs": ("sources/external-inputs.tar", "sources/build-recipes.tar.gz"),
        "remainingPrefixes": (),
        "questions": ("patched-linker-and-compiler-origins", "sdk-wasm-source-and-rebuild-mapping"),
    },
    "stock-console": {
        "subjects": ("runtime/embedded-console.js", "runtime/embedded-console.css", "runtime/CONSOLE-NOTICES.txt"),
        "packs": ("sources/TenkaCloudSimulator.tar.gz", "sources/build-recipes.tar.gz"),
        "remainingPrefixes": ("console/",),
        "questions": ("exact-preferred-editable-source", "generated-console-and-derived-data-notices"),
    },
    "recovery-wasi": {
        "subjects": ("runtime/python.wasm.gz", "runtime/python-files.json.gz", "runtime/PYTHON-NOTICES.txt",
                     "runtime/package/dist/wasi.js"),
        "packs": ("sources/external-inputs.tar", "sources/build-recipes.tar.gz"),
        "remainingPrefixes": (),
        "questions": ("linked-libc-and-generated-headers", "python-wasi-build-and-redistribution"),
    },
    "native-go-sqlite": {
        "subjects": ("runtime/arm64-assets.json", "runtime/INFO-ZIP-COPYRIGHT.txt"),
        "packs": ("sources/TenkaCloud.tar.gz", "sources/TenkaCloudSimulator.tar.gz", "sources/build-recipes.tar.gz"),
        "remainingPrefixes": ("go/runtime/", "go/sqlite/"),
        "questions": ("native-go-and-linked-sqlite-source", "wasm-and-native-binary-build-replay"),
    },
    "debian-guest": {
        "subjects": ("disk/arm64-disk-manifest.json", "runtime/DEBIAN-AWSCLI-NOTICE.txt", "sources/guest-dpkg.tsv"),
        "packs": ("sources/external-inputs.tar", "sources/build-recipes.tar.gz"),
        "remainingPrefixes": (),
        "questions": ("installed-binary-to-signed-source-coverage", "guest-distribution-notices"),
    },
}


def load_bridge():
    spec = importlib.util.spec_from_file_location("bridge", HERE / "arm64-practice-bridge.py")
    bridge = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bridge)
    return bridge


bridge = load_bridge()
candidate, release = bridge.candidate, bridge.release
require, keys, sane_id, digest = bridge.require, bridge.keys, bridge.number, bridge.digest
read, parse, emit = bridge.read, bridge.parsed, bridge.encoded
MAX_RAW = release.MAX_ARCHIVE + 4 * bridge.MIB
MAX_REMAINING_INFLATED = 256 * bridge.MIB
INPUTS = {"review.json", bridge.TOOLS}


def approval(raw, sha):
    require(0 < len(raw) <= 12 * 1024 and digest(sha) and bridge.sha(raw) == sha,
            "Missing independently reviewed public materializer approval")
    record = parse(raw)
    keys(record, {"format", "scope", "redistribution", "packagerCommit", "packagerTree", "baseRecipeReviewSha256",
                  "remainingInventorySha256", "closureReviewSha256", "toolsLockSha256", "expected", "transport"},
         "materializer plan")
    require(type(record["format"]) is int and record["format"] == 1
            and record["scope"] == "assemble-reviewed-arm64-public-materials"
            and record["redistribution"] == "independently-reviewed-public-actions-artifacts",
            "Raw qualification is not public redistribution approval")
    for field in ("packagerCommit", "packagerTree", "baseRecipeReviewSha256", "remainingInventorySha256",
                  "closureReviewSha256", "toolsLockSha256"):
        require(digest(record[field], release.COMMIT if field.startswith("packager") else release.SHA256),
                "Unpinned materializer field")
    expected = record["expected"]
    keys(expected, {"bytes", "sha256", "manifestSha256", "reviewSha256"}, "sealed-byte approval")
    release.pin(expected, release.MAX_ARCHIVE)
    require(all(digest(expected[k]) for k in ("manifestSha256", "reviewSha256")), "Invalid sealed-byte approval")
    source = record["transport"]
    keys(source, {"runId", "runAttempt", "jobId", "artifactId", "headSha", "workflowPath", "workflowGitBlob",
                  "jobName", "bytes", "sha256"}, "raw material transport")
    require(all(sane_id(source[k]) for k in ("runId", "runAttempt", "jobId", "artifactId"))
            and all(digest(source[k], release.COMMIT) for k in ("headSha", "workflowGitBlob"))
            and type(source["workflowPath"]) is str
            and re.fullmatch(r"\.github/workflows/(?:verify-cold-[a-z0-9-]+|arm64-practice-qualified-inputs)\.yml",
                             source["workflowPath"])
            and type(source["jobName"]) is str and re.fullmatch(r"[A-Za-z0-9 -]{4,80}", source["jobName"]),
            "Unapproved raw qualification workflow or attempt")
    release.pin(source, MAX_RAW)
    return record


def hosted(plan, env):
    require(all(env.get(k) == v for k, v in {
        "GITHUB_ACTIONS": "true", "GITHUB_REPOSITORY": bridge.REPO, "GITHUB_REPOSITORY_ID": str(bridge.REPO_ID),
        "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REF": bridge.MAIN, "GITHUB_REF_PROTECTED": "true",
        "GITHUB_JOB": JOB, "GITHUB_WORKFLOW_REF": f"{bridge.REPO}/{WORKFLOW}@{bridge.MAIN}",
        "GITHUB_SHA": plan["packagerCommit"], "GITHUB_WORKFLOW_SHA": plan["packagerCommit"],
        "ARM64_MATERIALS_MAIN_SHA": plan["packagerCommit"], "RUNNER_OS": "Linux", "RUNNER_ARCH": "X64",
    }.items()), "Materializer requires the approved same-repository protected main dispatch")


def raw_origin(plan, get=release.api_json):
    raw = plan["transport"]
    ref = raw["headSha"]
    # Built-in approved repository API only; workflow path is strongly limited.
    blob = get(f"contents/{raw['workflowPath']}?ref={ref}", auth=True)
    require(blob.get("type") == "file" and blob.get("path") == raw["workflowPath"]
            and blob.get("sha") == raw["workflowGitBlob"], "Raw material qualification workflow differs from its reviewed blob")
    rid, attempt = raw["runId"], raw["runAttempt"]
    bridge.public_run(rid, attempt, raw["workflowPath"], ref, "completed", get)
    job = bridge.public_job(rid, attempt, ref, raw["jobName"], "ubuntu-22.04-arm", "completed", get)
    steps = [s for s in job.get("steps", []) if s.get("name") == "Retain only approved public raw materials"]
    require(job["id"] == raw["jobId"] and len(steps) == 1 and steps[0].get("status") == "completed"
            and steps[0].get("conclusion") == "success", "Raw qualification has no approved full-material upload")
    endpoint = f"actions/artifacts/{raw['artifactId']}"
    row = get(endpoint, auth=True)
    r = row.get("workflow_run", {})
    require(row.get("name") == RAW_ARTIFACT and row.get("id") == raw["artifactId"]
            and row.get("digest") == "sha256:" + raw["sha256"] and row.get("size_in_bytes") == raw["bytes"]
            and row.get("expired") is False and row.get("archive_download_url") == release.API + endpoint + "/zip"
            and r.get("id") == rid and r.get("head_sha") == ref and r.get("head_branch") == "main"
            and r.get("repository_id") == r.get("head_repository_id") == bridge.REPO_ID,
            "Not the independently approved full raw transport")
    return release.API + endpoint + "/zip"


def verified_review(raw, plan):
    reviewed, size = candidate.review(raw, plan["expected"]["reviewSha256"])
    fields = ("packagerCommit", "packagerTree", "baseRecipeReviewSha256")
    require(all(reviewed.get(k) == plan[k] for k in fields)
            and all(reviewed.get(k) == value for k, value in ORIGINS.items()),
            "Wrong origin/packager tuple or independent recipe review")
    require(reviewed["files"].get("sources/external-inputs.tar") == EXTERNAL
            and REMAINING in reviewed["files"]
            and all(reviewed["files"].get(path) == row[2] for path, row in PRINCIPALS.items()),
            "Incomplete external or principal archive pins")
    return reviewed, size


def path_set(root, files):
    dirs = {q.as_posix() for p in files for q in Path(p).parents if q != Path(".")}
    seen_files, seen_dirs = set(), set()
    require(root.resolve() == root and root.is_dir(), "Bad raw material root")
    for p in root.rglob("*"):
        rel = p.relative_to(root).as_posix()
        require(not p.is_symlink() and (p.is_dir() and rel in dirs or p.is_file() and rel in files),
                "Unreviewed or linked local material")
        (seen_dirs if p.is_dir() else seen_files).add(rel)
    require((seen_files, seen_dirs) == (files, dirs), "Complete raw material inventory is not available")


def raw_paths(bom):
    return {"inputs/" + path for path in bom["files"] if path not in PRINCIPALS} | INPUTS


def raw_zip(archive_path, path, plan):
    with archive_path.open("rb") as stream:
        release.verify_stream(stream, plan["transport"])
        stream.seek(0)
        with ZipFile(stream) as archive:
            members = archive.infolist()
            table = {member.filename: member for member in members}
            require(3 <= len(table) == len(members) <= 1402 and INPUTS <= table.keys()
                    and all(non_linked(m) for m in members), "Invalid full-material ZIP inventory")
            require(0 < table["review.json"].file_size <= candidate.REVIEW_LIMIT
                    and 0 < table[bridge.TOOLS].file_size <= bridge.TOOLS_LIMIT, "Oversized raw approval record")
            review, tool = (archive.read(n) for n in ("review.json", bridge.TOOLS))
            bom, _ = verified_review(review, plan)
            bridge.validate_tools(tool, plan["toolsLockSha256"])
            require(table.keys() == raw_paths(bom), "Raw transport has missing or extra reviewed inputs")
            for name, row in sorted(bom["files"].items()):
                if name in PRINCIPALS:
                    continue
                rel = "inputs/" + name
                require(table[rel].file_size == row["bytes"], "Wrong raw transport member size")
                f = path / rel
                f.parent.mkdir(parents=True, exist_ok=True)
                with archive.open(table[rel]) as body:
                    release.verified_write(body, f, row)
            (path / "review.json").write_bytes(review)
            (path / bridge.TOOLS).write_bytes(tool)


def non_linked(member):
    return (member.filename == member.orig_filename and not member.is_dir() and not member.flag_bits & 1
            and stat.S_IFMT(member.external_attr >> 16) in {0, stat.S_IFREG}
            and member.compress_type in {ZIP_DEFLATED, ZIP_STORED})


def known_sources():
    raw = read(KNOWN_ROOT / "remaining-public-inputs.lock.json.orig", candidate.REVIEW_LIMIT)
    require(bridge.sha(raw) == KNOWN_LOCK, "Previously verified 101-source inventory changed")
    old = parse(raw)
    require(old["scope"] == KNOWN_SCOPE and old.get("releaseReady") is False and old["target"] == ORIGINS
            and len(old["inputs"]) == 101, "Incorrect bounded public source evidence")
    return {name: {k: row[k] for k in ("sha256", "bytes")} for name, row in old["inputs"].items()}


def require_noncolliding(names):
    reserved = {INVENTORY, CLOSURE}
    files = set(names)
    require(not files.intersection(reserved), "Unexpected reserved source member")
    files.update(reserved)
    for name in files:
        require(type(name) is str and candidate.base_recipes.valid_name(name), "Invalid USTAR source member path")
        parts = name.split("/")
        require(not any("/".join(parts[:i]) in files for i in range(1, len(parts))),
                "Source inventory contains a file/directory ancestor collision")


def scope_key(slot):
    return "closure-evidence/" + slot + ".json"


def subject_pins(bom, names):
    found = {}
    for path in names:
        row = bom["files"].get(path)
        require(type(row) is dict and {"bytes", "sha256"} <= row.keys(), "Missing profile-bound closure subject")
        found[path] = {key: row[key] for key in ("bytes", "sha256")}
    return found


def wasi_references(slot, record, remaining, subjects, known):
    if slot == "recovery-wasi":
        origin = record["cpythonWasiSources"]
        keys(origin, {"identity", "externalMembers"}, "browser CPython WASI inputs")
        require(origin["identity"] == CPYTHON_WASI_IDENTITY and origin["externalMembers"] == CPYTHON_EXTERNAL
                and all(subjects[name]["sha256"] == digest for name, digest in CPYTHON_RUNTIME_SHA.items())
                and all(name.startswith("wasi/python/") for name in remaining),
                "Browser CPython needs its exact WASI SDK 34 sources and runtime, not Go SDK 27")
        return {"external/" + name for name in CPYTHON_EXTERNAL}
    if slot == "native-go-sqlite":
        origin = record["ncrucesWasiSources"]
        keys(origin, {"identity", "remainingMembers"}, "native ncruces WASI inputs")
        require(all(name in known and name in remaining for name in NCRUCES_REQUIRED)
                and origin["identity"] == NCRUCES_WASI_IDENTITY
                and origin["remainingMembers"] == {name: known[name] for name in NCRUCES_REQUIRED}
                and subjects["runtime/arm64-assets.json"]["sha256"] == NCRUCES_PAYLOAD_SHA,
                "Native ncruces SQLite needs its own WASI SDK 27 sources and payload, not browser CPython")
    return set()


def verify_cpython_external(archive, expected=CPYTHON_EXTERNAL, member_count=556):
    # The caller has already rehashed the full pinned external USTAR. Seek
    # over unrelated members and hash only the six role-mapped CPython inputs.
    found = set()
    count = 0
    with tarfile.open(fileobj=archive, mode="r:") as tar:
        for entry in tar:
            count += 1
            require(count <= member_count and entry.isreg(), "Unexpected external source archive member")
            if entry.name not in expected:
                continue
            row = expected[entry.name]
            require(entry.name not in found and entry.size == row["bytes"], "Wrong CPython external source member")
            with tar.extractfile(entry) as content:
                release.verify_stream(content, row)
            found.add(entry.name)
    require(count == member_count and found == expected.keys(), "Missing mapped CPython external WASI source bytes")


def remaining_closure(raw, plan, bom, rows, known):
    require(bridge.sha(raw) == plan["closureReviewSha256"],
            "No independently pinned exact-profile source closure review")
    doc = parse(raw)
    keys(doc, {"format", "scope", "profile", "target", "baseRecipeReviewSha256", "slots"}, "source closure map")
    target = {**ORIGINS, **{k: plan[k] for k in ("packagerCommit", "packagerTree")}}
    require(type(doc["format"]) is int and doc["format"] == 1
            and doc["scope"] == "independent-arm64-profile-source-closure"
            and doc["profile"] == candidate.PROFILE and doc["target"] == target
            and doc["baseRecipeReviewSha256"] == plan["baseRecipeReviewSha256"],
            "Closure evidence belongs to another release profile, recipe, or commit")
    keys(doc["slots"], set(SLOTS), "required remaining-source slots")
    checks = {}
    mapped = set()
    for name, rule in SLOTS.items():
        row = doc["slots"][name]
        extra = {"recovery-wasi": {"cpythonWasiSources"}, "native-go-sqlite": {"ncrucesWasiSources"}}.get(name, set())
        keys(row, {"runtimeSubjects", "existingPacks", "remainingMembers", "evidence"} | extra, "profile source slot")
        require(row["runtimeSubjects"] == subject_pins(bom, rule["subjects"])
                and row["existingPacks"] == subject_pins(bom, rule["packs"]),
                "Slot coverage is not grounded in the exact runtime and source pack bytes")
        rem = row["remainingMembers"]
        require(type(rem) is dict and len(rem) <= len(rows)
                and all(k in rows and not k.startswith("closure-evidence/") and rows[k] == pin for k, pin in rem.items())
                and all(any(k.startswith(p) for k in rem) for p in rule["remainingPrefixes"]),
                "Missing or substituted source member mapping for a required slot")
        mapped.update(rem)
        evidence = scope_key(name)
        ev = row["evidence"]
        keys(ev, {"member", "bytes", "sha256"}, "slot evidence reference")
        pin = {"bytes": ev["bytes"], "sha256": ev["sha256"]}
        release.pin(pin, EVIDENCE_LIMIT)
        require(ev["member"] == evidence and rows.get(evidence) == pin,
                "Required independent slot evidence is not retained in the exact source inventory")
        refs = set(row["existingPacks"]) | {"remaining/" + member for member in rem}
        refs.update(wasi_references(name, row, rem, row["runtimeSubjects"], known))
        checks[evidence] = (name, set(rule["questions"]), refs, WASI_EVIDENCE.get(name, {}))
    require({path for path in rows if path.startswith("closure-evidence/")} == checks.keys(),
            "Unexpected closure evidence file")
    require(set(rows).difference(known, checks) <= mapped,
            "Additional source members lack an independently reviewed slot assignment")
    return checks


def check_slot_evidence(raw, check):
    slot, questions, references, specific_refs = check
    doc = parse(raw)
    keys(doc, {"format", "scope", "profile", "slot", "findings"}, "slot evidence")
    require(type(doc["format"]) is int and doc["format"] == 1
            and doc["scope"] == "reviewed-arm64-source-slot-evidence"
            and doc["profile"] == candidate.PROFILE and doc["slot"] == slot,
            "Invalid independently reviewed slot evidence identity")
    keys(doc["findings"], questions, "required slot coverage questions")
    for question, row in doc["findings"].items():
        keys(row, {"decision", "materialRefs", "basis"}, "slot coverage finding")
        require(row["decision"] in {"covered-by-reviewed-materials", "covered-with-reviewed-build-only-exclusion"}
                and type(row["materialRefs"]) is list and 0 < len(row["materialRefs"]) <= len(references)
                and all(isinstance(value, str) and value in references for value in row["materialRefs"])
                and set(specific_refs.get(question, ())) <= set(row["materialRefs"])
                and type(row["basis"]) is str and 40 <= len(row["basis"].strip()) <= 2500,
                "Source slot finding does not resolve the known gap with reviewed material references")


def verify_remaining(path, expected, plan, bom, known=None):
    # Exact previously acquired members are required, but their review packet
    # is explicitly not a release BOM and cannot be renamed into one.
    known = known_sources() if known is None else known
    candidate.regular(path, expected["bytes"])
    with path.open("rb") as f:
        release.verify_stream(f, expected)
        f.seek(0)
        with gzip.GzipFile(fileobj=f, mode="rb") as data:
            raw = candidate.read_small_member(data, INVENTORY, candidate.REVIEW_LIMIT)
            require(bridge.sha(raw) == plan["remainingInventorySha256"],
                    "No independent review of the full remaining-source inventory")
            index = parse(raw)
            keys(index, {"format", "scope", "target", "members"}, "remaining-source inventory")
            require(type(index["format"]) is int and index["format"] == 1 and index["target"] == ORIGINS
                    and index["scope"] == "independently-reviewed-public-remaining-sources",
                    "Historical 101-input evidence cannot be used as a full reviewed source pack")
            rows = index["members"]
            require(type(rows) is dict and len(known) <= len(rows) <= 1024
                    and all(rows.get(key) == pin for key, pin in known.items()),
                    "Previously verified source entries were dropped or substituted")
            require_noncolliding(rows)
            raw_closure = candidate.read_small_member(data, CLOSURE, candidate.REVIEW_LIMIT)
            checks = remaining_closure(raw_closure, plan, bom, rows, known)
            used = len(raw) + len(raw_closure)
            for name, row in sorted(rows.items()):
                keys(row, {"bytes", "sha256"}, "source member pin")
                release.pin(row, MAX_REMAINING_INFLATED)
                used += row["bytes"]
                require(used <= MAX_REMAINING_INFLATED, "Inflated remaining sources exceed the reviewed profile budget")
                if name in checks:
                    evidence = candidate.read_small_member(data, name, EVIDENCE_LIMIT)
                    require(len(evidence) == row["bytes"] and bridge.sha(evidence) == row["sha256"],
                            "Independent slot evidence bytes changed")
                    check_slot_evidence(evidence, checks[name])
                else:
                    require(candidate.member_size(data, name, row["bytes"]) == row["bytes"],
                            "Wrong normalized remaining source member header")
                    release.verify_stream(candidate.Checked(data, row["bytes"]), row)
                    candidate.padding(data, row["bytes"])
            candidate.exact_tar_end(data)


def git_principal(repository, prefix, pin, sha_pair, dest):
    commit, tree = sha_pair
    git = candidate.base_recipes.git
    require(candidate.base_recipes.oid(repository, commit + "^{commit}") == commit
            and candidate.base_recipes.oid(repository, commit + "^{tree}") == tree,
            "Principal source commit/tree not locally present")
    require(not any(line.startswith(b"160000 ") for line in git(repository, "ls-tree", "-r", commit).splitlines()),
            "Principal archive cannot carry an unreviewed Git submodule")
    git(repository, "cat-file", "-e", commit + ":LICENSE")
    env = {"PATH": os.environ["PATH"], "LC_ALL": "C", "TZ": "UTC", "GIT_CONFIG_GLOBAL": "/dev/null",
           "GIT_CONFIG_NOSYSTEM": "1", "GIT_NO_LAZY_FETCH": "1", "GIT_TERMINAL_PROMPT": "0"}
    cmd = ["git", "--no-replace-objects", "-C", str(repository), "-c", "tar.umask=0022", "archive",
           "--format=tar", "--prefix=" + prefix + "/", commit]
    with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env) as a:
        with subprocess.Popen(["gzip", "-n", "-6"], stdin=a.stdout, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env) as b:
            a.stdout.close()
            try:
                release.verified_write(b.stdout, dest, pin)
                require(b.wait(timeout=60) == a.wait(timeout=60) == 0, "Could not reproduce the pinned principal")
            finally:
                if b.poll() is None:
                    b.kill()
                if a.poll() is None:
                    a.kill()


def assemble(raw, simulator, output, plan):
    bridge.no_credentials()
    identity = plan["packagerCommit"], plan["packagerTree"]
    require(candidate.packager_identity() == identity, "Wrong clean checkout for sealed material production")
    require(output.parent.resolve() == output.parent and output.parent.is_dir()
            and not output.exists() and not output.is_symlink(), "Expected a fresh materializer output")
    review = read(raw / "review.json", candidate.REVIEW_LIMIT)
    bom, total = verified_review(review, plan)
    tools = read(raw / bridge.TOOLS, bridge.TOOLS_LIMIT)
    bridge.validate_tools(tools, plan["toolsLockSha256"])
    path_set(raw, raw_paths(bom))
    require(shutil.disk_usage(output.parent).free >= total * 2 + 256 * bridge.MIB, "Insufficient materializer scratch")
    # Validate before linking. A complete reviewed source pack is not produced
    # from the historic subset; it comes in as a separately pinned exact asset.
    verify_remaining(raw / "inputs" / REMAINING, bom["files"][REMAINING], plan, bom)
    with tempfile.TemporaryDirectory(dir=output.parent) as d:
        work = Path(d).resolve()
        inputs = work / "inputs"
        for name, row in sorted(bom["files"].items()):
            if name in PRINCIPALS:
                continue
            orig = raw / "inputs" / name
            candidate.regular(orig, row["bytes"])
            with orig.open("rb") as stream:
                release.verify_stream(stream, row)
                if name == "sources/external-inputs.tar":
                    stream.seek(0)
                    verify_cpython_external(stream)
            local = inputs / name
            local.parent.mkdir(parents=True, exist_ok=True)
            os.link(orig, local, follow_symlinks=False)
        for name, (prefix, tuple_pin, pin) in PRINCIPALS.items():
            final = inputs / name
            final.parent.mkdir(parents=True, exist_ok=True)
            repo = ROOT if prefix == "TenkaCloud" else simulator
            git_principal(repo, prefix, pin, tuple_pin, final)
        staged = work / "sealed"
        receipt = bridge.seal(inputs, raw / "review.json", plan["expected"]["reviewSha256"],
                              raw / bridge.TOOLS, plan["toolsLockSha256"], staged)
        require(receipt == {"expected": plan["expected"]}, "Prepared bytes differ from the independent sealed archive approval")
        exact_sealed(staged, plan)
        staged.rename(output)
    return receipt


def exact_sealed(out, plan):
    path_set(out, INPUTS | {bridge.MEMBER})
    expected = plan["expected"]
    verified_review(read(out / "review.json", candidate.REVIEW_LIMIT), plan)
    bridge.validate_tools(read(out / bridge.TOOLS, bridge.TOOLS_LIMIT), plan["toolsLockSha256"])
    candidate.regular(out / bridge.MEMBER, expected["bytes"])
    with (out / bridge.MEMBER).open("rb") as archive:
        release.verify_stream(archive, expected)


def detached(env):
    raw = env.get("ARM64_MATERIALS_APPROVAL", "").encode()
    return approval(raw, env.get("ARM64_MATERIALS_APPROVAL_SHA256"))


def intake(path, plan):
    bridge.verify_head(plan)
    endpoint = raw_origin(plan)
    require(path.resolve() == path and not path.exists() and not path.is_symlink()
            and shutil.disk_usage(path.parent).free >= plan["transport"]["bytes"] + 6 * 1024 * bridge.MIB,
            "Expected fresh scratch for the received pinned raw inputs")
    with tempfile.TemporaryDirectory(dir=path.parent) as folder:
        work = Path(folder).resolve()
        file = work / "transport.zip"
        with release.request(endpoint, auth=True) as response:
            url = release.signed_location(response)
        with release.request(url) as response:
            require(response.status == 200, "Could not read pinned public source transport")
            release.verified_write(response, file, plan["transport"])
        target = work / "raw"
        target.mkdir(mode=0o700)
        raw_zip(file, target, plan)
        target.rename(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)
    sub.add_parser("ci-intake").add_argument("raw", type=Path)
    sub.add_parser("ci-pre-upload").add_argument("output", type=Path)
    for name in ("ci-assemble", "offline"):
        mode = sub.add_parser(name)
        for label in ("raw", "simulator", "output"):
            mode.add_argument(label, type=Path)
        if name == "offline":
            mode.add_argument("approval", type=Path)
            mode.add_argument("approval_sha256")
    args = parser.parse_args()
    if args.mode == "offline":
        plan = approval(read(args.approval.absolute(), 12 * 1024), args.approval_sha256)
    else:
        plan = detached(os.environ)
        hosted(plan, os.environ)
    if args.mode == "ci-intake":
        intake(args.raw.absolute(), plan)
    elif args.mode == "ci-pre-upload":
        exact_sealed(args.output.absolute(), plan)
        bridge.verify_head(plan)
    else:
        print(json.dumps(assemble(args.raw.absolute(), args.simulator.absolute(), args.output.absolute(), plan), sort_keys=True))


if __name__ == "__main__":
    try:
        main()
    except (BadZipFile, EOFError, OSError, ValueError, TypeError, KeyError, tarfile.TarError,
            subprocess.CalledProcessError, subprocess.TimeoutExpired):
        # Public job logs never receive storage redirect details, path values,
        # raw metadata or tool output on failure.
        raise SystemExit("Public ARM64 materializer stopped before the material upload.") from None
