"""Produce only a byte-identical, independently reviewed ARM64 Actions candidate."""

import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
from zipfile import BadZipFile, ZIP_DEFLATED, ZIP_STORED, ZipFile

ROOT = Path(__file__).resolve().parents[2]
REPO = "susumutomita/TenkaCloud"
REPO_ID = 1092597640
MAIN = "refs/heads/main"
WORKFLOW = ".github/workflows/ci.yml"
BRIDGE = ".github/workflows/arm64-practice-candidate-inputs.yml"
BRIDGE_JOB = "Qualify sealed ARM64 candidate"
X64_JOB = "Verify sealed ARM64 candidate on x86-64"
X64_RUNNER = "ubuntu-22.04"
X64_STEPS = {
    "Verify final packaged archive from scratch",
    "Verify the complete defensive flow against the sealed candidate in hosted Chromium",
    "Record x86-64 proof of the same sealed archive",
}
BRIDGE_ARTIFACT = "keep-it-cold-arm64-reviewed-inputs"
JOB = "arm64-practice-candidate"
BRIDGE_STEPS = {
    "Verify final packaged archive from scratch",
    "Verify the complete defensive flow against the sealed candidate in hosted Chromium",
    "Retain only the independently reviewed public inputs and final proof",
    "Record exact approved bridge artifact identity",
}
CHECKS = {
    "cold-expanded-exact-archive",
    "actual-routed-https-responses-and-isolation",
    "complete-defensive-browser-journey",
}
SOURCE_REVIEW = "review.json"
FLOW_PROOF = "final-candidate-proof.json"
APPROVAL_LIMIT = 8 * 1024
PROOF_LIMIT = 16 * 1024


def trusted(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).resolve().with_name(filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


candidate = trusted("candidate", "arm64-practice-candidate.py")
release = trusted("release_transport", "arm64-practice-release.py")
MIB = release.CHUNK
MAX_INTAKE = release.MAX_ARCHIVE + 4 * MIB
MEMBER = release.MEMBER


class ProducerGateError(ValueError):
    """Messages written by this script from static, reviewed gate text."""


def require(ok, reason):
    if not ok:
        raise ProducerGateError(reason)


def shape(record, required, name):
    require(type(record) is dict and record.keys() == required, f"Unexpected {name} fields")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def parse(raw):
    return json.loads(raw, object_pairs_hook=release.reject_duplicates)


def digest_field(value, commit=False):
    pattern = release.COMMIT if commit else release.SHA256
    return isinstance(value, str) and pattern.fullmatch(value) is not None


def identifier(value):
    return type(value) is int and 0 < value < 2**53


def read_approval(raw, requested_sha):
    require(0 < len(raw) <= APPROVAL_LIMIT and digest_field(requested_sha) and sha(raw) == requested_sha,
            "Missing independently pinned ARM64 producer approval")
    record = parse(raw)
    shape(record, {"format", "scope", "packagerCommit", "packagerTree",
                   "baseRecipeReviewSha256", "finalProofSha256", "bridge", "expected"}, "producer approval")
    require(type(record["format"]) is int and record["format"] == 1
            and record["scope"] == "reviewed-arm64-main-candidate-only", "Invalid candidate approval scope")
    for name in ("packagerCommit", "packagerTree", "baseRecipeReviewSha256", "finalProofSha256"):
        require(digest_field(record[name], commit=name in {"packagerCommit", "packagerTree"}),
                f"Invalid producer approval pin: {name}")
    bridge = record["bridge"]
    shape(bridge, {"runId", "runAttempt", "jobId", "x64JobId", "artifactId", "workflowGitBlob",
                   "bytes", "sha256"}, "material bridge")
    require(all(identifier(bridge[key]) for key in ("runId", "runAttempt", "jobId", "x64JobId", "artifactId"))
            and bridge["jobId"] != bridge["x64JobId"]
            and digest_field(bridge["workflowGitBlob"], commit=True), "Invalid protected bridge identifiers")
    release.pin(bridge, MAX_INTAKE)
    expected = record["expected"]
    shape(expected, {"bytes", "sha256", "manifestSha256", "reviewSha256"}, "candidate receipt")
    release.pin(expected, release.MAX_ARCHIVE)
    require(all(digest_field(expected[key]) for key in ("manifestSha256", "reviewSha256")),
            "Invalid detached candidate digest")
    return record


def require_main_push(env, approval):
    require(env.get("GITHUB_ACTIONS") == "true" and env.get("GITHUB_REPOSITORY") == REPO
            and env.get("GITHUB_REPOSITORY_ID") == str(REPO_ID) and env.get("GITHUB_EVENT_NAME") == "push"
            and env.get("GITHUB_REF") == MAIN and env.get("GITHUB_REF_PROTECTED") == "true"
            and env.get("GITHUB_JOB") == JOB and env.get("GITHUB_WORKFLOW_REF") == f"{REPO}/{WORKFLOW}@{MAIN}",
            "Candidate uploads are restricted to the protected repository main push CI job")
    require(env.get("GITHUB_SHA") == env.get("ARM64_CANDIDATE_MAIN_SHA") == approval["packagerCommit"],
            "Candidate approval is stale or belongs to another main commit")


def require_live_head(approval, get=release.api_json):
    tip = get("git/ref/heads/main", auth=True)
    require(tip.get("ref") == MAIN and tip.get("object", {}).get("type") == "commit"
            and tip["object"].get("sha") == approval["packagerCommit"],
            "Protected main head has moved past this candidate approval")


def check_bridge_job(rows, job_id, bridge, commit, name, runner, steps):
    attempt = bridge["runAttempt"]
    found = [j for j in rows if j.get("id") == job_id]
    require(len(found) == 1, "The pinned qualification job is missing from the approved attempt")
    job = found[0]
    require(job.get("run_id") == bridge["runId"]
            and job.get("head_sha") == commit and job.get("name") == name and job.get("head_branch") == "main"
            and job.get("status") == "completed" and job.get("conclusion") == "success"
            and job.get("labels") == [runner] and job.get("runner_group_name") == "GitHub Actions"
            and job.get("run_attempt", attempt) == attempt,
            "The pinned hosted qualification job did not complete successfully")
    for step in steps:
        matches = [row for row in job.get("steps", []) if row.get("name") == step]
        require(len(matches) == 1 and matches[0].get("status") == "completed"
                and matches[0].get("conclusion") == "success", f"Missing successful hosted qualification step: {step}")


def check_bridge(approval, get=release.api_json):
    bridge = approval["bridge"]
    commit = approval["packagerCommit"]
    require_live_head(approval, get)
    run = get(f"actions/runs/{bridge['runId']}", auth=True)
    require(run.get("id") == bridge["runId"]
            and all(run.get(field, {}).get("id") == REPO_ID
                    and run[field].get("full_name") == REPO for field in ("repository", "head_repository"))
            and run.get("event") == "workflow_dispatch" and run.get("head_branch") == "main"
            and run.get("head_sha") == commit and run.get("path") in {BRIDGE, BRIDGE + "@main"}
            and run.get("status") == "completed" and run.get("conclusion") == "success",
            "The exact protected material-bridge run is missing or unapproved")
    attempt = run.get("run_attempt")
    require(identifier(attempt) and attempt == bridge["runAttempt"],
            "Protected material-bridge run differs from the approved attempt")
    jobs = get(f"actions/runs/{bridge['runId']}/attempts/{attempt}/jobs", auth=True)
    require(identifier(jobs.get("total_count")) and jobs["total_count"] <= 30
            and isinstance(jobs.get("jobs"), list) and len(jobs["jobs"]) == jobs["total_count"],
            "Unexpected protected material-bridge job inventory")
    check_bridge_job(jobs["jobs"], bridge["jobId"], bridge, commit,
                     BRIDGE_JOB, "ubuntu-22.04-arm", BRIDGE_STEPS)
    check_bridge_job(jobs["jobs"], bridge["x64JobId"], bridge, commit, X64_JOB, X64_RUNNER, X64_STEPS)
    endpoint = f"actions/artifacts/{bridge['artifactId']}"
    artifact = get(endpoint, auth=True)
    origin = artifact.get("workflow_run", {})
    require(artifact.get("id") == bridge["artifactId"] and artifact.get("name") == BRIDGE_ARTIFACT
            and artifact.get("expired") is False and artifact.get("size_in_bytes") == bridge["bytes"]
            and artifact.get("digest") == "sha256:" + bridge["sha256"]
            and artifact.get("archive_download_url") == release.API + endpoint + "/zip"
            and origin.get("id") == bridge["runId"] and origin.get("head_sha") == commit
            and origin.get("head_branch") == "main" and origin.get("repository_id") == REPO_ID
            and origin.get("head_repository_id") == REPO_ID,
            "Protected bridge artifact did not match its pinned provenance")
    return release.API + endpoint + "/zip"


def verify_bridge_workflow(approval):
    try:
        blob = candidate.base_recipes.oid(ROOT, approval["packagerCommit"] + ":" + BRIDGE)
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as exc:
        raise ValueError("Protected material bridge workflow is unavailable at the approved main commit") from exc
    require(blob == approval["bridge"]["workflowGitBlob"],
            "Protected bridge workflow does not match the approved main Git blob")


def fetch_intake(approval, path):
    require(path.parent.resolve() == path.parent and path.parent.is_dir()
            and not path.exists() and not path.is_symlink(), "Expected a fresh intake ZIP path")
    bridge = approval["bridge"]
    require(shutil.disk_usage(path.parent).free >= bridge["bytes"] + 64 * MIB, "Not enough protected intake disk space")
    verify_bridge_workflow(approval)
    endpoint = check_bridge(approval)
    with release.request(endpoint, auth=True) as response:
        location = release.signed_location(response)
    # Do not carry the job token to the signed storage hop, or print its URL.
    with tempfile.TemporaryDirectory(dir=path.parent) as directory:
        incoming = Path(directory) / "intake.zip"
        with release.request(location) as body:
            require(body.status == 200, "Could not read pinned protected bridge artifact")
            release.verified_write(body, incoming, bridge)
        os.link(incoming, path)


def zip_inventory(bundle):
    rows = bundle.infolist()
    require(2 <= len(rows) <= 1402, "Unexpected protected intake ZIP member count")
    index = {}
    for entry in rows:
        name = entry.filename
        kind = stat.S_IFMT(entry.external_attr >> 16)
        require(name == entry.orig_filename and name not in index and not entry.is_dir()
                and (name in {SOURCE_REVIEW, FLOW_PROOF} or name.startswith("inputs/"))
                and kind in {0, stat.S_IFREG} and not entry.flag_bits & 1
                and entry.compress_type in {ZIP_DEFLATED, ZIP_STORED} and entry.file_size > 0,
                "Unexpected ZIP member type or path")
        index[name] = entry
    require({SOURCE_REVIEW, FLOW_PROOF} <= index.keys(), "Missing detached source review or hosted proof")
    return index


def small_zip_member(bundle, info, maximum, pin):
    require(0 < info.file_size <= maximum, "Oversized intake review or hosted proof")
    with bundle.open(info) as stream:
        data = stream.read(maximum + 1)
    require(len(data) == info.file_size and sha(data) == pin, "Intake review or hosted proof digest mismatch")
    return data


def check_final_proof(raw, approval):
    require(0 < len(raw) <= PROOF_LIMIT and sha(raw) == approval["finalProofSha256"],
            "Wrong independently reviewed hosted proof")
    proof = parse(raw)
    shape(proof, {"format", "scope", "repository", "runId", "jobId", "workflowGitBlob", "packagerCommit",
                  "packagerTree", "runner", "conclusion", "checks", "candidate", "releaseReady",
                  "runAttempt", "x64JobId", "x64Runner"}, "hosted proof")
    require(type(proof["format"]) is int and proof["format"] == 2 and proof["scope"] == "sealed-arm64-defensive-proof-only"
            and proof["repository"] == REPO and proof["runner"] == "ubuntu-22.04-arm" and proof["conclusion"] == "success"
            and all(identifier(proof[key]) and proof[key] == approval["bridge"][key]
                    for key in ("runId", "runAttempt", "jobId", "x64JobId"))
            and proof["jobId"] != proof["x64JobId"] and proof["x64Runner"] == X64_RUNNER
            and proof["workflowGitBlob"] == approval["bridge"]["workflowGitBlob"]
            and proof["packagerCommit"] == approval["packagerCommit"] and proof["packagerTree"] == approval["packagerTree"]
            and proof["candidate"] == approval["expected"] and proof["checks"] == sorted(CHECKS)
            and proof["releaseReady"] is False, "Hosted proof is stale, partial, or not for the exact sealed archive")


def stage_intake(archive, approval, work):
    require(archive.resolve() == archive and archive.is_file(), "Expected a regular pinned intake ZIP")
    verify_bridge_workflow(approval)
    with archive.open("rb") as raw:
        require(os.fstat(raw.fileno()).st_size == approval["bridge"]["bytes"], "Wrong protected intake ZIP size")
        release.verify_stream(raw, approval["bridge"])
        raw.seek(0)
        with ZipFile(raw) as bundle:
            rows = zip_inventory(bundle)
            wanted = approval["expected"]["reviewSha256"]
            review_bytes = small_zip_member(bundle, rows[SOURCE_REVIEW], candidate.REVIEW_LIMIT, wanted)
            reviewed, size = candidate.review(review_bytes, wanted)
            require(reviewed["packagerCommit"] == approval["packagerCommit"]
                    and reviewed["packagerTree"] == approval["packagerTree"]
                    and reviewed["baseRecipeReviewSha256"] == approval["baseRecipeReviewSha256"],
                    "Independent source/base recipe review does not match this packaging approval")
            proof = small_zip_member(bundle, rows[FLOW_PROOF], PROOF_LIMIT, approval["finalProofSha256"])
            check_final_proof(proof, approval)
            files = reviewed["files"]
            require(rows.keys() == {SOURCE_REVIEW, FLOW_PROOF, *("inputs/" + name for name in files)},
                    "Protected intake ZIP is missing reviewed entries or includes extra files")
            require(all(rows["inputs/" + name].file_size == row["bytes"] for name, row in files.items()),
                    "Protected intake entry size does not match source review")
            require(shutil.disk_usage(work).free >= 3 * size + 128 * MIB,
                    "Insufficient space to validate and cold-reopen the candidate offline")
            inputs = work / "inputs"
            for name, row in sorted(files.items()):
                # candidate.review has already checked the full relative file allowlist.
                target = inputs / name
                target.parent.mkdir(parents=True, exist_ok=True)
                with bundle.open(rows["inputs/" + name]) as member:
                    release.verified_write(member, target, row)
            review = work / SOURCE_REVIEW
            review.write_bytes(review_bytes)
            return inputs, review


def produce(archive, approval, output):
    require(output.parent.resolve() == output.parent and output.parent.is_dir()
            and not output.exists() and not output.is_symlink(), "Expected a fresh candidate artifact directory")
    require(candidate.packager_identity() == (approval["packagerCommit"], approval["packagerTree"]),
            "Wrong clean packager checkout for the approved intake")
    with tempfile.TemporaryDirectory(dir=output.parent) as directory:
        work = Path(directory).resolve()
        inputs, review = stage_intake(archive, approval, work)
        staging = work / "staged"
        receipt = candidate.build(inputs, review, approval["expected"]["reviewSha256"], staging)
        require(receipt == {"expected": approval["expected"]}, "Freshly assembled archive differs from hosted proof")
        artifact = staging / MEMBER
        require(list(staging.iterdir()) == [artifact] and artifact.resolve() == artifact and artifact.is_file(),
                "Candidate output must be exactly one regular keep-it-cold-arm64.tar.gz")
        with artifact.open("rb") as stream:
            release.verify_stream(stream, approval["expected"])
        output.mkdir(mode=0o700)
        os.link(artifact, output / MEMBER)
    return receipt


def authorize_upload(output, approval, get=release.api_json):
    require(candidate.packager_identity() == (approval["packagerCommit"], approval["packagerTree"]),
            "Wrong clean packager checkout immediately before upload")
    artifact = output / MEMBER
    require(output.resolve() == output and output.is_dir() and list(output.iterdir()) == [artifact]
            and artifact.resolve() == artifact and artifact.is_file(),
            "Upload candidate is not exactly one validated regular archive")
    with artifact.open("rb") as stream:
        release.verify_stream(stream, approval["expected"])
    # Last read before the sole upload. Main and Actions storage do not expose
    # an atomic cross-service compare-and-upload, so do not claim one.
    require_live_head(approval, get)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("mode", choices=("ci-intake", "ci-produce", "ci-pre-upload", "offline"))
    cli.add_argument("path", type=Path)
    cli.add_argument("output", nargs="?", type=Path)
    cli.add_argument("--approval", type=Path, help="Use a detached approval file for local offline rehearsal only")
    cli.add_argument("--approval-sha256")
    args = cli.parse_args()
    if args.mode == "offline":
        require(args.approval is not None and args.output is not None, "Offline rehearsal needs its own approved inputs")
        raw = args.approval.absolute()
        candidate.regular(raw, APPROVAL_LIMIT)
        approval = read_approval(raw.read_bytes(), args.approval_sha256)
    else:
        require(args.approval is None and args.approval_sha256 is None,
                "Main CI may only use the protected environment approval")
        approval = read_approval(os.environ.get("ARM64_CANDIDATE_APPROVAL", "").encode(),
                                 os.environ.get("ARM64_CANDIDATE_APPROVAL_SHA256"))
        require_main_push(os.environ, approval)
    if args.mode == "ci-intake":
        require(args.output is None, "Intake does not upload a candidate")
        require(candidate.packager_identity() == (approval["packagerCommit"], approval["packagerTree"]),
                "Wrong clean packager checkout for protected bridge intake")
        fetch_intake(approval, args.path.absolute())
        print("Verified protected ARM64 input ZIP; no candidate uploaded.")
    elif args.mode == "ci-pre-upload":
        require(args.output is None, "Expected the assembled candidate directory only")
        authorize_upload(args.path.absolute(), approval)
    else:
        require(args.output is not None, "Fresh candidate output path required")
        require(not os.environ.get("GH_TOKEN") and not os.environ.get("GITHUB_TOKEN"),
                "Candidate assembly does not accept GitHub credentials")
        print(json.dumps(produce(args.path.absolute(), approval, args.output.absolute()), sort_keys=True))


def entrypoint():
    try:
        main()
    except ProducerGateError as error:
        raise SystemExit(error.args[0]) from None
    except (BadZipFile, EOFError, OSError, ValueError, TypeError, KeyError,
            subprocess.CalledProcessError, subprocess.TimeoutExpired):
        # In particular an urllib/storage OSError can contain the signed
        # redirect or filename. Never pass raw exception text to Actions.
        raise SystemExit("ARM64 candidate verification failed; no candidate was uploaded.") from None


if __name__ == "__main__":
    entrypoint()
