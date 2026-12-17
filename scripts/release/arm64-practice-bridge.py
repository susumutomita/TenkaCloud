"""Verify an approved public sealed ARM64 package; never publish or deploy it."""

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
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
from urllib.parse import urlsplit
from zipfile import BadZipFile, ZIP_DEFLATED, ZIP_STORED, ZipFile

ROOT = Path(__file__).resolve().parents[2]
REPO = "susumutomita/TenkaCloud"
REPO_ID = 1092597640
MAIN = "refs/heads/main"
BRIDGE = ".github/workflows/arm64-practice-candidate-inputs.yml"
JOB = "qualify"
JOB_NAME = "Qualify sealed ARM64 candidate"
MATERIAL_WORKFLOW = ".github/workflows/arm64-practice-materials.yml"
MATERIAL_JOB = "Assemble reviewed public materials"
MATERIAL_UPLOAD = "Retain the approved public sealed materials"
MATERIAL_ARTIFACT = "keep-it-cold-arm64-sealed-materials"
BRIDGE_ARTIFACT = "keep-it-cold-arm64-reviewed-inputs"
RUNNER = "ubuntu-22.04-arm"
X64_JOB = "qualify-x64"
X64_JOB_NAME = "Verify sealed ARM64 candidate on x86-64"
X64_RUNNER = "ubuntu-22.04"
X64_STEP = "Record x86-64 proof of the same sealed archive"
LANES = {JOB: (JOB_NAME, RUNNER, "ARM64"), X64_JOB: (X64_JOB_NAME, X64_RUNNER, "X64")}
REVIEW = "review.json"
TOOLS = "browser-package-lock.json"
TOOLS_LIMIT = 512 << 10
APPROVAL_LIMIT = 8 << 10
TOOLS_DEPENDENCIES = {"playwright": "1.62.0", "wrangler": "4.173.1"}
CHECKS = ["actual-routed-https-responses-and-isolation", "cold-expanded-exact-archive", "complete-defensive-browser-journey"]


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(filename))
    script = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(script)
    return script


candidate = load("arm64_candidate", "arm64-practice-candidate.py")
release = load("arm64_release", "arm64-practice-release.py")
MIB = release.CHUNK
MAX_INTAKE = release.MAX_ARCHIVE + 4 * MIB
MEMBER = release.MEMBER


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def keys(value, fields, label):
    require(type(value) is dict and value.keys() == fields, f"Unexpected {label} fields")


def read(path, maximum=APPROVAL_LIMIT):
    candidate.regular(path, maximum)
    with path.open("rb") as source:
        data = source.read(maximum + 1)
    require(0 < len(data) <= maximum, "Missing or oversized bridge record")
    return data


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def parsed(raw):
    return json.loads(raw, object_pairs_hook=release.reject_duplicates)


def small_json(path):
    return parsed(read(path))


def encoded(obj):
    return (json.dumps(obj, sort_keys=True, separators=(",", ":")) + "\n").encode()


def digest(value, kind=release.SHA256):
    return isinstance(value, str) and kind.fullmatch(value) is not None


def number(value):
    return type(value) is int and 0 < value < 2**53


def read_approval(data, pin):
    require(0 < len(data) <= APPROVAL_LIMIT and digest(pin) and sha(data) == pin,
            "Missing or changed detached public-material approval")
    plan = parsed(data)
    keys(plan, {"format", "scope", "redistribution", "packagerCommit", "packagerTree", "baseRecipeReviewSha256",
                "expected", "material", "toolsLockSha256", "chromiumTreeSha256", "chromiumX64TreeSha256"}, "material bridge approval")
    require(type(plan["format"]) is int and plan["format"] == 1
            and plan["scope"] == "sealed-arm64-public-materials-only"
            and plan["redistribution"] == "independently-reviewed-public-actions-artifacts",
            "This public repository cannot carry privately restricted materials")
    for k in ("packagerCommit", "packagerTree", "baseRecipeReviewSha256", "toolsLockSha256",
              "chromiumTreeSha256", "chromiumX64TreeSha256"):
        require(digest(plan[k], release.COMMIT if k.startswith("packager") else release.SHA256), "Invalid bridge digest")
    require(plan["chromiumTreeSha256"] != plan["chromiumX64TreeSha256"],
            "ARM64 and x86-64 require separately reviewed Chromium trees")
    expected = plan["expected"]
    keys(expected, {"bytes", "sha256", "manifestSha256", "reviewSha256"}, "sealed candidate")
    release.pin(expected, release.MAX_ARCHIVE)
    require(all(digest(expected[k]) for k in ("manifestSha256", "reviewSha256")), "Invalid sealed candidate pin")
    material = plan["material"]
    keys(material, {"runId", "runAttempt", "jobId", "artifactId", "workflowGitBlob", "bytes", "sha256"}, "sealed transport")
    require(all(number(material[k]) for k in ("runId", "runAttempt", "jobId", "artifactId"))
            and digest(material["workflowGitBlob"], release.COMMIT), "Invalid public material attempt pin")
    release.pin(material, MAX_INTAKE)
    return plan


def hosted(env, plan):
    lane = LANES.get(env.get("GITHUB_JOB"))
    require(lane is not None, "Qualification is restricted to the pinned protected main jobs")
    require(all(env.get(k) == v for k, v in {
        "GITHUB_ACTIONS": "true", "GITHUB_REPOSITORY": REPO, "GITHUB_REPOSITORY_ID": str(REPO_ID),
        "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REF": MAIN, "GITHUB_REF_PROTECTED": "true",
        "GITHUB_WORKFLOW_REF": f"{REPO}/{BRIDGE}@{MAIN}",
        "RUNNER_OS": "Linux", "RUNNER_ARCH": lane[2],
        "GITHUB_SHA": plan["packagerCommit"], "GITHUB_WORKFLOW_SHA": plan["packagerCommit"],
        "ARM64_CANDIDATE_INPUTS_MAIN_SHA": plan["packagerCommit"],
    }.items()), "Qualification is restricted to the selected same-repository protected main workflow")
    run_id, attempt = (env.get(k, "") for k in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"))
    require(all(re.fullmatch(r"[1-9][0-9]{0,15}", v) and number(int(v)) for v in (run_id, attempt)),
            "Missing hosted qualification attempt")
    return int(run_id), int(attempt)


def verify_head(plan, get=release.api_json):
    require(candidate.packager_identity() == (plan["packagerCommit"], plan["packagerTree"]),
            "Wrong clean bridge checkout")
    tip = get("git/ref/heads/main", auth=True)
    require(tip.get("ref") == MAIN and tip.get("object", {}).get("type") == "commit"
            and tip["object"].get("sha") == plan["packagerCommit"], "Bridge approval is not for the current main head")


def public_run(run_id, attempt, path, sha_value, status, get):
    run = get(f"actions/runs/{run_id}", auth=True)
    require(run.get("id") == run_id and run.get("run_attempt") == attempt
            and all(run.get(field, {}).get("id") == REPO_ID and run[field].get("full_name") == REPO
                    for field in ("repository", "head_repository"))
            and run.get("event") == "workflow_dispatch" and run.get("head_branch") == "main"
            and run.get("head_sha") == sha_value and run.get("path") in {path, path + "@main"}
            and run.get("status") == status and (status != "completed" or run.get("conclusion") == "success"),
            "Missing exact same-repository protected workflow attempt")


def public_job(run_id, attempt, head, name, label, status, get):
    jobs = get(f"actions/runs/{run_id}/attempts/{attempt}/jobs", auth=True)
    rows = jobs.get("jobs")
    require(number(jobs.get("total_count")) and jobs["total_count"] <= 30 and isinstance(rows, list)
            and len(rows) == jobs["total_count"], "Unexpected pinned workflow job inventory")
    found = [row for row in rows if row.get("name") == name]
    require(len(found) == 1, "Pinned workflow must contain exactly one named evidence job")
    job = found[0]
    require(number(job.get("id")) and job.get("run_id") == run_id and job.get("head_branch") == "main"
            and job.get("head_sha") == head and job.get("run_attempt", attempt) == attempt
            and job.get("labels") == [label] and job.get("runner_group_name") == "GitHub Actions"
            and job.get("status") == status and (status != "completed" or job.get("conclusion") == "success"),
            "Pinned job did not run on the expected GitHub-hosted runner and attempt")
    return job


def verify_material_origin(plan, get=release.api_json):
    pin = plan["material"]
    head = plan["packagerCommit"]
    try:
        blob = candidate.base_recipes.oid(ROOT, head + ":" + MATERIAL_WORKFLOW)
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        raise ValueError("No reviewed full-material builder on the selected main commit") from error
    require(blob == pin["workflowGitBlob"], "Material-builder workflow does not match its reviewed Git blob")
    run_id, attempt = pin["runId"], pin["runAttempt"]
    public_run(run_id, attempt, MATERIAL_WORKFLOW, head, "completed", get)
    job = public_job(run_id, attempt, head, MATERIAL_JOB, "ubuntu-24.04", "completed", get)
    matches = [row for row in job.get("steps", []) if row.get("name") == MATERIAL_UPLOAD]
    require(job["id"] == pin["jobId"] and len(matches) == 1 and matches[0].get("status") == "completed"
            and matches[0].get("conclusion") == "success", "Approved material job did not complete its named upload")
    endpoint = f"actions/artifacts/{pin['artifactId']}"
    row = get(endpoint, auth=True)
    origin = row.get("workflow_run", {})
    require(row.get("id") == pin["artifactId"] and row.get("name") == MATERIAL_ARTIFACT
            and row.get("expired") is False and row.get("size_in_bytes") == pin["bytes"]
            and row.get("digest") == "sha256:" + pin["sha256"]
            and row.get("archive_download_url") == release.API + endpoint + "/zip"
            and origin.get("id") == run_id and origin.get("head_sha") == head and origin.get("head_branch") == "main"
            and origin.get("repository_id") == origin.get("head_repository_id") == REPO_ID,
            "Material artifact is not the reviewed public transport")
    return release.API + endpoint + "/zip"


def hosted_identity(env, plan, get=release.api_json):
    run_id, attempt = hosted(env, plan)
    head = plan["packagerCommit"]
    public_run(run_id, attempt, BRIDGE, head, "in_progress", get)
    name, runner, _ = LANES[env["GITHUB_JOB"]]
    job = public_job(run_id, attempt, head, name, runner, "in_progress", get)
    blob = candidate.base_recipes.oid(ROOT, head + ":" + BRIDGE)
    require(digest(blob, release.COMMIT), "Expected the exact bridge workflow Git blob")
    return {"runId": run_id, "runAttempt": attempt, "jobId": job["id"], "workflowGitBlob": blob}


def validate_tools(raw, pin):
    require(0 < len(raw) <= TOOLS_LIMIT and digest(pin) and sha(raw) == pin,
            "Expected the independently reviewed browser-tool NPM lock")
    lock = parsed(raw)
    packages = lock.get("packages")
    require(lock.get("lockfileVersion") == 3 and lock.get("requires") is True and type(packages) is dict
            and 3 <= len(packages) <= 350 and packages.get("", {}).get("dependencies") == TOOLS_DEPENDENCIES
            and not packages[""].get("devDependencies") and not packages[""].get("workspaces"),
            "Unexpected browser tool dependency lock")
    for name, version in TOOLS_DEPENDENCIES.items():
        require(packages.get("node_modules/" + name, {}).get("version") == version, "Incorrect exact proof tool")
    for path, row in packages.items():
        if path == "":
            continue
        allowed = r"(?:node_modules/(?:@[a-z0-9_-]+/)?[a-z0-9_.-]+)(?:/node_modules/(?:@[a-z0-9_-]+/)?[a-z0-9_.-]+)*"
        require(len(path) <= 220 and re.fullmatch(allowed, path) and not {"..", "."}.intersection(path.split("/"))
                and type(row) is dict and not row.get("link"), "Invalid browser tool dependency path")
        prefix = path.rsplit("node_modules/", 1)[1]
        version = row.get("version", "")
        require(isinstance(version, str) and re.fullmatch(r"[0-9][0-9A-Za-z.+-]{1,60}", version)
                and re.fullmatch(r"sha512-[A-Za-z0-9+/]{86}==", row.get("integrity", "")),
                "Browser-tool dependency lacks strong integrity")
        url = urlsplit(row.get("resolved", ""))
        require(url.scheme == "https" and url.netloc == "registry.npmjs.org" and not url.query and not url.fragment
                and url.path == f"/{prefix}/-/{prefix.split('/')[-1]}-{version}.tgz",
                "Non-registry source in browser-tool dependency lock")


def material_zip(path, plan, work):
    transport = plan["material"]
    candidate.regular(path, MAX_INTAKE)
    with path.open("rb") as source:
        release.verify_stream(source, transport)
        source.seek(0)
        with ZipFile(source) as archive:
            rows = archive.infolist()
            require(len(rows) == 3 and {row.filename for row in rows} == {MEMBER, REVIEW, TOOLS},
                    "Public transport must contain only the sealed archive, source review and reviewed tool lock")
            for row in rows:
                require(row.filename == row.orig_filename and not row.is_dir() and not row.flag_bits & 1
                        and stat.S_IFMT(row.external_attr >> 16) in {0, stat.S_IFREG}
                        and row.compress_type in {ZIP_STORED, ZIP_DEFLATED}, "Unexpected sealed transport entry")
            require(archive.getinfo(MEMBER).file_size == plan["expected"]["bytes"]
                    and 0 < archive.getinfo(REVIEW).file_size <= candidate.REVIEW_LIMIT
                    and 0 < archive.getinfo(TOOLS).file_size <= TOOLS_LIMIT, "Invalid material transport entry size")
            review = archive.read(REVIEW)
            bom, _ = candidate.review(review, plan["expected"]["reviewSha256"])
            require(all(bom[k] == plan[k] for k in ("packagerCommit", "packagerTree", "baseRecipeReviewSha256")),
                    "Sealed materials disagree with independent recipe or packager review")
            lock = archive.read(TOOLS)
            validate_tools(lock, plan["toolsLockSha256"])
            with archive.open(MEMBER) as member:
                release.verified_write(member, work / MEMBER, plan["expected"])
            (work / REVIEW).write_bytes(review)
            (work / TOOLS).write_bytes(lock)


def approval_anchor(work):
    return work.with_name(work.name + "-approval")


def store_anchor(work, raw, identity):
    target = approval_anchor(work)
    require(not target.exists() and not target.is_symlink(), "Expected a fresh independent approval anchor")
    with tempfile.TemporaryDirectory(dir=target.parent) as scratch:
        staged = Path(scratch) / "approval"
        staged.mkdir(mode=0o700)
        for name, data in (("plan.json", raw), ("identity.json", encoded(identity))):
            record = staged / name
            record.write_bytes(data)
            record.chmod(0o400)
        staged.rename(target)
    target.chmod(0o500)


def anchor_file(work, name):
    directory = approval_anchor(work)
    path = directory / name
    require(directory.resolve() == directory and directory.is_dir()
            and not directory.stat().st_mode & 0o222 and path.resolve() == path
            and path.is_file() and not path.stat().st_mode & 0o222,
            "Bridge review anchor is not a read-only regular file")
    return path


def intake(work, plan, env, approval_raw):
    verify_head(plan)
    identity = hosted_identity(env, plan)
    endpoint = verify_material_origin(plan)
    wanted = plan["material"]
    require(work.resolve() == work and not work.exists()
            and shutil.disk_usage(work.parent).free >= wanted["bytes"] + 7 * 1024 * MIB,
            "Need fresh private scratch with at least 7 GiB beyond the downloadable transport")
    work.mkdir(mode=0o700)
    try:
        archive = work / "transport.zip"
        with release.request(endpoint, auth=True) as response:
            location = release.signed_location(response)
        # Authenticated metadata only. No token, raw URL or input to logs.
        with release.request(location) as response:
            require(response.status == 200, "Could not download the reviewed material artifact")
            release.verified_write(response, archive, wanted)
        material_zip(archive, plan, work)
        archive.unlink()
        store_anchor(work, approval_raw, identity)
    except BaseException:
        shutil.rmtree(work)
        raise


def no_credentials():
    require(not any(os.environ.get(key) for key in (
        "GH_TOKEN", "GITHUB_TOKEN", "CLOUDFLARE_API_TOKEN", "AWS_ACCESS_KEY_ID", "AWS_SESSION_TOKEN", "ACTIONS_RUNTIME_TOKEN",
    )), "Offline archive and browser steps must not have access to tokens")


def identity_from(work, plan):
    value = small_json(anchor_file(work, "identity.json"))
    keys(value, {"runId", "runAttempt", "jobId", "workflowGitBlob"}, "hosted bridge identity")
    run, attempt = hosted(os.environ, plan)
    require(value["runId"] == run and value["runAttempt"] == attempt and number(value["jobId"])
            and value["workflowGitBlob"] == candidate.base_recipes.oid(ROOT, plan["packagerCommit"] + ":" + BRIDGE)
            and candidate.packager_identity() == (plan["packagerCommit"], plan["packagerTree"]),
            "Bridge job identity or clean packager checkout changed")
    return value


def get_plan(work, independent_sha256):
    data = read(anchor_file(work, "plan.json"))
    # The pin is re-supplied by the protected job environment, never derived
    # from the plan bytes that a later phase is asked to trust.
    return read_approval(data, independent_sha256)


def cold_expand(work, plan):
    target = work / "cold"
    archive = work / MEMBER
    expected = plan["expected"]
    require(not target.exists(), "Cold verification must use a new unpack directory")
    candidate.regular(archive, expected["bytes"])
    with archive.open("rb") as stream:
        release.verify_stream(stream, expected)
    subprocess.run([sys.executable, "-I", "-B", ROOT / "scripts/landing/prepare-arm64-pages-release.py",
                    archive, expected["sha256"], target], check=True, env={"PATH": os.environ["PATH"]},
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    candidate.validate_pages(target, expected["manifestSha256"])
    candidate.verify_sources(target, expected["reviewSha256"], plan["packagerCommit"], plan["packagerTree"])



def verify_fallback_recipe(stamp, mirror):
    """Compare reviewed shell text only; never dynamically execute extracted source."""
    legacy = read(stamp, 16 * 1024).decode()
    proof = read(mirror, 16 * 1024).decode()
    pins = r"^readonly archive_(?:url|sha256|bytes)=.+$"
    require(len(re.findall(pins, legacy, re.MULTILINE)) == 3
            and re.findall(pins, proof, re.MULTILINE) == re.findall(pins, legacy, re.MULTILINE),
            "The bridge fallback must use the ordinary Pages release pins")
    first = 'echo "Downloading Keep It Cold practice assets"'
    end = 'if [[ -n "$arm64_work" ]]; then'
    require(legacy.count(first) == 1 and proof.count(first) == 1
            and end in legacy.split(first, 1)[1]
            and legacy.split(first, 1)[1].split(end, 1)[0].rstrip() == proof.split(first, 1)[1].rstrip(),
            "The bridge fallback recipe must match ordinary Pages preparation exactly")

def browser_tree(path):
    require(path.resolve() == path and path.is_dir(), "Expected a non-linked Chromium tree")
    rows, total = [], 0
    for parent, dirs, files in os.walk(path):
        require(not any((Path(parent) / name).is_symlink() for name in dirs),
                "Unexpected symlink in Chromium tree")
        for name in files:
            file = Path(parent) / name
            rel = file.relative_to(path).as_posix()
            require(re.fullmatch(r"[-a-zA-Z0-9_./+]{1,160}", rel) and len(rows) < 250
                    and stat.S_ISREG(file.lstat().st_mode), "Unexpected Chromium file")
            with file.open("rb") as stream:
                size = os.fstat(stream.fileno()).st_size
                total += size
                require(total <= 640 * MIB, "Chromium tree exceeds the proof byte budget")
                hashed = hashlib.sha256()
                for block in iter(lambda: stream.read(MIB), b""):
                    hashed.update(block)
                rows.append([rel, size, hashed.hexdigest()])
    require(bool(rows), "No Chromium tree files")
    return sha(encoded(sorted(rows)))


def browser_receipt(plan):
    return {"candidate": plan["expected"], "checks": CHECKS, "releaseReady": False}


def verify_browser_pass(work, plan, host):
    require(small_json(work / "browser-pass.json") == {
        **browser_receipt(plan), "hostArch": host, "guestArch": "aarch64",
    }, "Missing same-archive routed HTTPS and defensive browser proof")
    archive = work / MEMBER
    candidate.regular(archive, plan["expected"]["bytes"])
    with archive.open("rb") as stream:
        release.verify_stream(stream, plan["expected"])


def x64_binding(plan, identity):
    # Both lanes include the exact material, archive, manifest, reviewed browser
    # pins and immutable attempt. The sibling job IDs are deliberately not equal.
    keys_to_share = ("runId", "runAttempt", "workflowGitBlob")
    return sha(encoded({"approval": plan, **{key: identity[key] for key in keys_to_share}}))


def x64_pass(work, plan, identity, env):
    require(env.get("GITHUB_JOB") == X64_JOB, "Expected the read-only x86-64 qualification lane")
    verify_browser_pass(work, plan, "x86_64")
    with Path(env["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
        output.write(f"binding={x64_binding(plan, identity)}\njob-id={identity['jobId']}\n")


def bound_x64_job(plan, identity, env):
    raw = env.get("ARM64_X64_JOB_ID", "")
    require(re.fullmatch(r"[1-9][0-9]{0,15}", raw) and number(int(raw))
            and int(raw) != identity["jobId"]
            and env.get("ARM64_X64_BINDING") == x64_binding(plan, identity),
            "Missing same-attempt x86-64 proof of the identical sealed archive and approval")
    return int(raw)


def verify_x64_origin(plan, identity, x64_job, get=release.api_json):
    job = public_job(identity["runId"], identity["runAttempt"], plan["packagerCommit"],
                     X64_JOB_NAME, X64_RUNNER, "completed", get)
    step = [step for step in job.get("steps", []) if step.get("name") == X64_STEP]
    require(job["id"] == x64_job and len(step) == 1 and step[0].get("status") == "completed"
            and step[0].get("conclusion") == "success", "Missing exact hosted x86-64 proof job")


def raw_inputs(cold, bundle, review, bom):
    index = parsed(read(cold / "sources/manifest.json", candidate.REVIEW_LIMIT))["parts"]
    paths = [cold / "sources" / f"source.part-{i:03d}" for i in range(len(index))]
    require(0 < len(paths) <= 128 and [p.name for p in paths] == [row["file"] for row in index],
            "Unexpected source part order")
    inputs = bundle / "inputs"
    with io.BufferedReader(candidate.JoinParts(paths)) as parts, gzip.GzipFile(fileobj=parts) as src:
        require(candidate.read_small_member(src, REVIEW, candidate.REVIEW_LIMIT) == review,
                "Outer independent source review differs from the sealed review")
        for name, row in sorted(bom["files"].items()):
            target = inputs / name
            target.parent.mkdir(parents=True, exist_ok=True)
            if name.startswith("sources/"):
                size = candidate.member_size(src, Path(name).name, row["bytes"])
                require(size == row["bytes"], "Source pack length changed since cold verification")
                bounded = candidate.Checked(src, size)
                release.verified_write(bounded, target, row)
                candidate.padding(src, size)
            else:
                file = cold / name
                candidate.regular(file, row["bytes"])
                with file.open("rb") as stream:
                    release.verify_stream(stream, row)
                os.link(file, target, follow_symlinks=False)
        candidate.exact_tar_end(src)


def final_proof(plan, identity, x64_job):
    return {**browser_receipt(plan), "format": 2, "scope": "sealed-arm64-defensive-proof-only",
            "repository": REPO, "runId": identity["runId"], "runAttempt": identity["runAttempt"],
            "jobId": identity["jobId"], "x64JobId": x64_job, "x64Runner": X64_RUNNER,
            "workflowGitBlob": identity["workflowGitBlob"], "packagerCommit": plan["packagerCommit"],
            "packagerTree": plan["packagerTree"], "runner": RUNNER, "conclusion": "success"}


def verify_upload_set(out, plan, identity, x64_job):
    require(out.resolve() == out and out.is_dir(), "Expected only the exact reviewed artifact directory")
    review = read(out / REVIEW, candidate.REVIEW_LIMIT)
    bom, _ = candidate.review(review, plan["expected"]["reviewSha256"])
    require(all(bom[k] == plan[k] for k in ("packagerCommit", "packagerTree", "baseRecipeReviewSha256")),
            "Reviewed upload no longer matches its independent recipe and commit")
    require(read(out / "final-candidate-proof.json") == encoded(final_proof(plan, identity, x64_job)),
            "Reviewed upload is missing exact final hosted proof")
    wanted = {REVIEW, "final-candidate-proof.json", *("inputs/" + name for name in bom["files"])}
    dirs = {q.as_posix() for path in wanted for q in Path(path).parents if q != Path(".")}
    files, seen_dirs = set(), set()
    for item in out.rglob("*"):
        require(not item.is_symlink(), "Reviewed artifact cannot carry unresolved links")
        name = item.relative_to(out).as_posix()
        if item.is_dir():
            seen_dirs.add(name)
        else:
            require(item.is_file() and name in wanted, "Unexpected entry in the reviewed artifact directory")
            files.add(name)
    require(files == wanted and seen_dirs == dirs, "Reviewed artifact changed after the browser check")
    for name, row in bom["files"].items():
        src = out / "inputs" / name
        candidate.regular(src, row["bytes"])
        with src.open("rb") as stream:
            release.verify_stream(stream, row)


def retain(work, plan, identity, x64_job):
    verify_browser_pass(work, plan, "aarch64")
    expected = plan["expected"]
    review = read(work / REVIEW, candidate.REVIEW_LIMIT)
    bom, _ = candidate.review(review, expected["reviewSha256"])
    out = work / "reviewed"
    require(not out.exists() and not out.is_symlink(), "Expected fresh upload staging")
    with tempfile.TemporaryDirectory(dir=work) as scratch:
        staged = Path(scratch) / "reviewed"
        staged.mkdir(mode=0o700)
        raw_inputs(work / "cold", staged, review, bom)
        (staged / REVIEW).write_bytes(review)
        (staged / "final-candidate-proof.json").write_bytes(encoded(final_proof(plan, identity, x64_job)))
        staged.rename(out)


def record_upload(work, plan, identity, x64_job, env, get=release.api_json):
    artifact_id = env.get("EXACT_BRIDGE_ARTIFACT_ID", "")
    upload_digest = env.get("EXACT_BRIDGE_ARTIFACT_DIGEST", "").removeprefix("sha256:")
    require(re.fullmatch(r"[1-9][0-9]{0,15}", artifact_id) and number(int(artifact_id)) and digest(upload_digest),
            "The sole reviewed-input upload did not return an immutable artifact identity")
    proof = read(work / "reviewed/final-candidate-proof.json")
    require(proof == encoded(final_proof(plan, identity, x64_job)),
            "Hosted proof no longer identifies both exact jobs and the sealed archive")
    row = None
    endpoint = "actions/artifacts/" + artifact_id
    for _ in range(10):
        row = get(endpoint, auth=True, allow_absent=True)
        if row is not None:
            break
        time.sleep(2)
    require(type(row) is dict, "The exact upload is not visible to the repository API")
    origin = row.get("workflow_run", {})
    require(row.get("id") == int(artifact_id) and row.get("name") == BRIDGE_ARTIFACT
            and row.get("digest") == "sha256:" + upload_digest and row.get("expired") is False
            and number(row.get("size_in_bytes")) and row["size_in_bytes"] <= MAX_INTAKE
            and row.get("archive_download_url") == release.API + endpoint + "/zip"
            and origin.get("id") == identity["runId"] and origin.get("head_sha") == plan["packagerCommit"]
            and origin.get("head_branch") == "main" and origin.get("repository_id") == origin.get("head_repository_id") == REPO_ID,
            "Upload provenance did not match the exact bridge outcome")
    record = {"runId": identity["runId"], "jobId": identity["jobId"], "runAttempt": identity["runAttempt"],
              "artifactId": int(artifact_id), "bytes": row["size_in_bytes"], "sha256": upload_digest,
              "workflowGitBlob": identity["workflowGitBlob"], "finalProofSha256": sha(proof),
               "x64JobId": x64_job, "archiveSha256": plan["expected"]["sha256"]}
    with Path(env["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as summary:
        summary.write("### Reviewed public ARM64 inputs (not a release)\n\n")
        summary.write("```json\n" + json.dumps(record, indent=2, sort_keys=True) + "\n```\n")

def seal(inputs, review_path, review_pin, lock_path, lock_pin, dest):
    """Prepare a locally reviewed public material directory, without an API upload."""
    no_credentials()
    lock = read(lock_path, TOOLS_LIMIT)
    validate_tools(lock, lock_pin)
    review = read(review_path, candidate.REVIEW_LIMIT)
    candidate.review(review, review_pin)
    require(dest.parent.resolve() == dest.parent and not dest.exists() and not dest.is_symlink(),
            "Expected fresh sealed-material output directory")
    with tempfile.TemporaryDirectory(dir=dest.parent) as work:
        staged = Path(work) / "out"
        receipt = candidate.build(inputs, review_path, review_pin, staged)
        (staged / REVIEW).write_bytes(review)
        (staged / TOOLS).write_bytes(lock)
        staged.rename(dest)
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)
    for action in ("intake", "expand", "x64-pass", "retain", "pre-upload", "record-upload"):
        sub.add_parser(action).add_argument("work", type=Path)
    tree = sub.add_parser("browser-tree")
    tree.add_argument("root", type=Path)
    sub.add_parser("verify-fallback-recipe")
    prepare = sub.add_parser("seal")
    prepare.add_argument("inputs", type=Path)
    prepare.add_argument("review", type=Path)
    prepare.add_argument("review_sha256")
    prepare.add_argument("tool_lock", type=Path)
    prepare.add_argument("tool_lock_sha256")
    prepare.add_argument("destination", type=Path)
    args = parser.parse_args()
    if args.mode == "seal":
        print(json.dumps(seal(args.inputs.absolute(), args.review.absolute(), args.review_sha256,
                              args.tool_lock.absolute(), args.tool_lock_sha256, args.destination.absolute()), sort_keys=True))
        return
    if args.mode == "browser-tree":
        no_credentials()
        print(browser_tree(args.root.absolute()))
        return
    if args.mode == "verify-fallback-recipe":
        no_credentials()
        verify_fallback_recipe(ROOT / "scripts/landing/stamp-pages-assets.sh",
                               ROOT / "scripts/release/arm64-practice-bridge/fetch-fallback.sh")
        return
    work = args.work.absolute()
    if args.mode == "intake":
        data = os.environ.get("ARM64_CANDIDATE_INPUTS_APPROVAL", "").encode()
        plan = read_approval(data, os.environ.get("ARM64_CANDIDATE_INPUTS_APPROVAL_SHA256"))
        hosted(os.environ, plan)
        intake(work, plan, os.environ, data)
        return
    plan = get_plan(work, os.environ.get("ARM64_CANDIDATE_INPUTS_APPROVAL_SHA256"))
    identity = identity_from(work, plan)
    if args.mode == "expand":
        no_credentials()
        cold_expand(work, plan)
        return
    if args.mode == "x64-pass":
        no_credentials()
        x64_pass(work, plan, identity, os.environ)
        return
    require(os.environ.get("GITHUB_JOB") == JOB, "Only the pinned ARM64 qualification lane may retain or upload")
    x64_job = bound_x64_job(plan, identity, os.environ)
    if args.mode == "pre-upload":
        verify_upload_set(work / "reviewed", plan, identity, x64_job)
        require(hosted_identity(os.environ, plan) == identity,
                "Only the pinned qualification attempt may upload reviewed inputs")
        verify_x64_origin(plan, identity, x64_job)
        verify_head(plan)
        return
    if args.mode == "record-upload":
        require(hosted_identity(os.environ, plan) == identity, "Unmatched upload attempt")
        record_upload(work, plan, identity, x64_job, os.environ)
        return
    no_credentials()
    retain(work, plan, identity, x64_job)


def entrypoint():
    try:
        main()
    except (BadZipFile, EOFError, OSError, ValueError, TypeError, KeyError, tarfile.TarError,
            subprocess.CalledProcessError, subprocess.TimeoutExpired):
        # Do not print exception payloads: URLs, temp paths, tool output and
        # signed redirects need not be safe to surface on a public repository.
        if sys.argv[1:2] == ["record-upload"]:
            raise SystemExit("Could not verify the bridge upload identity; a public artifact may already exist. "
                             "Do not approve it for candidate intake.") from None
        raise SystemExit("ARM64 public material bridge failed before upload.") from None


if __name__ == "__main__":
    entrypoint()
