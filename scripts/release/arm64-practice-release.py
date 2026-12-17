"""Verify and publish only an independently reviewed ARM64 Pages archive."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener
from zipfile import BadZipFile, ZipFile

ROOT = Path(__file__).resolve().parents[2]
REPO = "susumutomita/TenkaCloud"
API = f"https://api.github.com/repos/{REPO}/"
RECEIPT = "scripts/release/arm64-practice-release-request.json"
WORKFLOW = ".github/workflows/ci.yml"
ARTIFACT = "keep-it-cold-arm64-candidate"
MEMBER = "keep-it-cold-arm64.tar.gz"
PREFIX = "keep-it-cold-arm64-"
SHA256 = re.compile(r"[a-f0-9]{64}")
COMMIT = re.compile(r"[a-f0-9]{40}")
MAX_ARCHIVE = (512 + 1024) << 20
MAX_ZIP = MAX_ARCHIVE + (1 << 20)
CHUNK = 1 << 20


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


HTTP = build_opener(NoRedirect())


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def reject_duplicates(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "Duplicate ARM64 release receipt field")
        result[key] = value
    return result


def fields(value, expected):
    require(type(value) is dict and set(value) == expected, "Invalid ARM64 release receipt fields")


def pin(value, limit):
    require(type(value["bytes"]) is int and 0 < value["bytes"] <= limit, "Invalid ARM64 release size")
    require(type(value["sha256"]) is str and SHA256.fullmatch(value["sha256"]), "Invalid ARM64 release digest")


def load_receipt(path):
    require(path.is_file() and not path.is_symlink() and path.stat().st_size <= 8192, "Invalid ARM64 release receipt")
    receipt = json.loads(path.read_bytes(), object_pairs_hook=reject_duplicates)
    fields(receipt, {"format", "source", "expected"})
    require(type(receipt["format"]) is int and receipt["format"] == 1, "Unknown ARM64 release receipt format")
    source = receipt["source"]
    fields(source, {"runId", "artifactId", "headSha", "bytes", "sha256"})
    for key in ("runId", "artifactId"):
        require(type(source[key]) is int and 0 < source[key] < 2**53, "Invalid Actions identifier")
    require(type(source["headSha"]) is str and COMMIT.fullmatch(source["headSha"]), "Invalid candidate commit")
    pin(source, MAX_ZIP)
    expected = receipt["expected"]
    fields(expected, {"bytes", "sha256", "manifestSha256", "reviewSha256"})
    pin(expected, MAX_ARCHIVE)
    for key in ("manifestSha256", "reviewSha256"):
        require(type(expected[key]) is str and SHA256.fullmatch(expected[key]), f"Invalid ARM64 digest: {key}")
    return receipt


def request(url, *, auth=False, method="GET"):
    headers = {"Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2026-03-10"}
    if auth:
        require(url.startswith(API) and os.environ.get("GH_TOKEN"), "A scoped Actions token is required")
        headers["Authorization"] = "Bearer " + os.environ["GH_TOKEN"]
    try:
        return HTTP.open(Request(url, headers=headers, method=method), timeout=30)
    except HTTPError as response:
        return response


def api_json(path, *, auth=False, allow_absent=False):
    with request(API + path, auth=auth) as response:
        if allow_absent and response.status == 404:
            return None
        require(response.status == 200, f"GitHub metadata returned HTTP {response.status}")
        body = response.read(CHUNK + 1)
        require(len(body) <= CHUNK, "GitHub metadata exceeds its size bound")
        return json.loads(body)


def verify_stream(stream, expected, sink=None):
    digest = hashlib.sha256()
    count = 0
    for block in iter(lambda: stream.read(CHUNK), b""):
        count += len(block)
        require(count <= expected["bytes"], "ARM64 artifact exceeded the reviewed size")
        digest.update(block)
        if sink is not None:
            sink.write(block)
    require(count == expected["bytes"] and digest.hexdigest() == expected["sha256"],
            "ARM64 artifact bytes do not match the reviewed receipt")


def verified_write(stream, output, expected):
    with output.open("xb") as sink:
        verify_stream(stream, expected, sink)


def signed_location(response):
    values = response.headers.get_all("Location") or []
    require(response.status == 302 and len(values) == 1, "Missing GitHub asset download redirect")
    target = urlsplit(values[0])
    host = target.hostname or ""
    require(target.scheme == "https" and target.username is None and target.password is None
            and target.port in {None, 443} and not target.fragment
            and (host == "release-assets.githubusercontent.com" or host.endswith(".blob.core.windows.net")
                 or host.endswith(".actions.githubusercontent.com")),
            "Unexpected GitHub asset download destination")
    return target.geturl()


def check_artifact(source):
    run = api_json(f"actions/runs/{source['runId']}", auth=True)
    repo = run.get("repository", {})
    head = run.get("head_repository", {})
    require(run.get("id") == source["runId"] and repo.get("full_name") == REPO and head.get("full_name") == REPO
            and type(repo.get("id")) is int and head.get("id") == repo["id"]
            and run.get("event") == "push" and run.get("head_branch") == "main"
            and run.get("head_sha") == source["headSha"] and run.get("path") in {WORKFLOW, WORKFLOW + "@main"}
            and run.get("status") == "completed" and run.get("conclusion") == "success",
            "Candidate must come from the approved successful main CI run")
    endpoint = f"actions/artifacts/{source['artifactId']}"
    artifact = api_json(endpoint, auth=True)
    origin = artifact.get("workflow_run", {})
    require(artifact.get("id") == source["artifactId"] and artifact.get("name") == ARTIFACT
            and artifact.get("expired") is False and artifact.get("size_in_bytes") == source["bytes"]
            and artifact.get("digest") == "sha256:" + source["sha256"]
            and artifact.get("archive_download_url") == API + endpoint + "/zip"
            and origin.get("id") == source["runId"] and origin.get("head_sha") == source["headSha"]
            and origin.get("head_branch") == "main" and origin.get("repository_id") == repo["id"]
            and origin.get("head_repository_id") == repo["id"], "Candidate artifact does not match the scoped receipt")
    return API + endpoint + "/zip"


def unpack_candidate(archive, output, expected):
    with ZipFile(archive) as bundle:
        files = bundle.infolist()
        require(len(files) == 1, "Candidate artifact must contain one ARM64 archive")
        member = files[0]
        kind = stat.S_IFMT(member.external_attr >> 16)
        require(member.filename == MEMBER and member.orig_filename == MEMBER and not member.is_dir()
                and kind in {0, stat.S_IFREG} and not member.flag_bits & 1 and member.file_size == expected["bytes"],
                "Candidate artifact member is not the reviewed ARM64 archive")
        with bundle.open(member) as stream:
            verified_write(stream, output, expected)


def verify_packed_sources(tree, expected, source, env):
    subprocess.run([sys.executable, "-I", "-B", ROOT / "scripts/release/arm64-practice-candidate.py",
                    "verify-sources", tree, expected["reviewSha256"], source["headSha"]],
                   check=True, env=env, cwd=ROOT)


def check_capacity(work, zip_bytes, archive_bytes):
    # The ZIP + archive, then the archive + expanded tree. No second
    # archive is saved for public verification; public bytes are streamed.
    require(shutil.disk_usage(work).free >= archive_bytes + max(zip_bytes, MAX_ARCHIVE) + 64 * CHUNK,
            "Insufficient scratch space for ARM64 candidate verification")


def validate_candidate(receipt, work):
    source, expected = receipt["source"], receipt["expected"]
    check_capacity(work, source["bytes"], expected["bytes"])
    endpoint = check_artifact(source)
    with request(endpoint, auth=True) as response:
        location = signed_location(response)
    archive = work / "artifact.zip"
    # The scoped token is never forwarded to this signed storage URL.
    with request(location) as response:
        require(response.status == 200, f"Candidate artifact returned HTTP {response.status}")
        verified_write(response, archive, source)
    target = work / asset_name(receipt)
    unpack_candidate(archive, target, expected)
    archive.unlink()
    env = {"PATH": os.environ["PATH"]}
    with tempfile.TemporaryDirectory(dir=work) as staging:
        tree = Path(staging) / "verified"
        subprocess.run([sys.executable, "-I", "-B", ROOT / "scripts/landing/prepare-arm64-pages-release.py",
                        target, expected["sha256"], tree], check=True, env=env, cwd=ROOT)
        subprocess.run(["node", "--input-type=module", "-e", "import {readArm64PagesRelease} "
                        "from './scripts/landing/stage-arm64-pages-release.mjs'; "
                        "readArm64PagesRelease(process.argv[1], process.argv[2]);",
                        tree, expected["manifestSha256"]], check=True, env=env, cwd=ROOT)
        verify_packed_sources(tree, expected, source, env)
    return target


def tag_name(receipt):
    return PREFIX + receipt["expected"]["sha256"]


def asset_name(receipt):
    return PREFIX + "inputs-" + receipt["expected"]["sha256"] + ".tar.gz"


def public_url(receipt):
    return f"https://github.com/{REPO}/releases/download/{tag_name(receipt)}/{asset_name(receipt)}"


def assert_asset(release, receipt):
    expected = receipt["expected"]
    assets = release.get("assets")
    require(type(assets) is list and len(assets) == 1, "ARM64 release must have exactly one attachment")
    asset = assets[0]
    require(asset.get("name") == asset_name(receipt) and asset.get("digest") == "sha256:" + expected["sha256"]
            and asset.get("size") == expected["bytes"] and asset.get("state") == "uploaded",
            "ARM64 release has a conflicting attachment")


def public_status(receipt, *, verify_bytes=False):
    release = api_json("releases/tags/" + tag_name(receipt), allow_absent=True)
    if release is None:
        return 44
    require(release.get("tag_name") == tag_name(receipt) and release.get("draft") is False
            and release.get("immutable") is True and release.get("prerelease") is False,
            "ARM64 release is not public and immutable")
    assert_asset(release, receipt)
    url = public_url(receipt)
    require(release["assets"][0].get("browser_download_url") == url, "Unexpected public ARM64 archive URL")
    method = "GET" if verify_bytes else "HEAD"
    with request(url, method=method) as response:
        if response.status == 200:
            if verify_bytes:
                verify_stream(response, receipt["expected"])
            return 0
        location = signed_location(response)
    with request(location, method=method) as response:
        require(response.status == 200, f"Public ARM64 archive returned HTTP {response.status}")
        if verify_bytes:
            verify_stream(response, receipt["expected"])
    return 0


def gh(*args, capture_output=False):
    env = {**os.environ, "GH_HOST": "github.com", "GH_PROMPT_DISABLED": "1", "GH_NO_UPDATE_NOTIFIER": "1"}
    return subprocess.run(["gh", *args], env=env, cwd=ROOT, stdout=subprocess.PIPE if capture_output else None,
                          stderr=subprocess.PIPE, text=True, check=True).stdout


def lookup_release(tag):
    rows = gh("api", "--hostname", "github.com", "--paginate",
              f"repos/{REPO}/releases?per_page=100", "--jq", ".[]", capture_output=True)
    matches = [release for line in rows.splitlines() if (release := json.loads(line)).get("tag_name") == tag]
    require(len(matches) <= 1, "Ambiguous ARM64 release tag")
    return matches[0] if matches else None


def assert_draft(release, source, title, notes):
    require(release is not None and release.get("draft") is True and release.get("target_commitish") == source
            and release.get("author", {}).get("login") == "github-actions[bot]"
            and release.get("name") == title and release.get("body") == notes,
            "ARM64 release draft belongs to another request or publisher")


def require_immutable_repository():
    # A legacy immutable asset is not evidence of the current repo setting:
    # repository policy can change without changing older releases.
    try:
        setting = api_json("immutable-releases", auth=True)
    except (ValueError, OSError):
        raise ValueError("Current GitHub release immutability could not be verified; no publication allowed") from None
    require(setting.get("enabled") is True, "The repository must enforce immutable releases before publication")


def publish(receipt, source, work):
    tag = tag_name(receipt)
    title = f"Keep It Cold ARM64 assets ({receipt['expected']['sha256'][:12]})"
    notes = (f"Reviewed ARM64 browser practice archive. SHA-256: {receipt['expected']['sha256']}\n"
             f"Manifest SHA-256: {receipt['expected']['manifestSha256']}\n"
             f"Corresponding source review SHA-256: {receipt['expected']['reviewSha256']}\n"
             f"Candidate CI run: {receipt['source']['runId']}, source: {receipt['source']['headSha']}")
    release = lookup_release(tag)
    if release is not None and release.get("draft") is False:
        require(public_status(receipt) == 0, "The ARM64 release is not accessible")
        return
    require_immutable_repository()
    if release is not None:
        assert_draft(release, source, title, notes)
        if release.get("assets") != []:
            assert_asset(release, receipt)
    # A pre-existing tag without its verified public release must not be reused.
    require(api_json("git/ref/tags/" + tag, auth=True, allow_absent=True) is None,
            "ARM64 release tag already exists without its matching public asset")
    target = validate_candidate(receipt, work)
    if release is None:
        gh("release", "create", tag, str(target), "--repo", REPO, "--draft", "--latest=false",
           "--target", source, "--title", title, "--notes", notes)
    elif release.get("assets") == []:
        gh("release", "upload", tag, str(target), "--repo", REPO)
    draft = lookup_release(tag)
    assert_draft(draft, source, title, notes)
    assert_asset(draft, receipt)
    require_immutable_repository()
    gh("release", "edit", tag, "--repo", REPO, "--draft=false", "--latest=false")
    require(public_status(receipt, verify_bytes=True) == 0, "Published ARM64 archive is not accessible")
    print("Verified public Pages input:", public_url(receipt))


def assert_reviewer_checkout(path, commit):
    require(os.environ.get("GITHUB_REPOSITORY") == REPO and os.environ.get("GITHUB_REF") == "refs/heads/main"
            and os.environ.get("GITHUB_EVENT_NAME") == "push" and os.environ.get("GH_TOKEN")
            and COMMIT.fullmatch(os.environ.get("GITHUB_SHA", "")), "ARM64 publication requires the scoped main push job")
    require(COMMIT.fullmatch(commit or "") and path.resolve() == ROOT / RECEIPT, "Use the reviewed request and commit")
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    require(head == os.environ["GITHUB_SHA"], "Use the current main workflow checkout")
    reviewed = subprocess.check_output(["git", "log", "-1", "--first-parent", "--full-history",
                                        "--format=%H", head, "--", RECEIPT], cwd=ROOT, text=True).strip()
    require(commit == reviewed, "ARM64 publication must use the reviewed request revision")
    committed = subprocess.check_output(["git", "show", f"{reviewed}:{RECEIPT}"], cwd=ROOT)
    require(committed == path.read_bytes(), "ARM64 release receipt does not match the reviewed revision")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["probe", "verify", "publish"])
    parser.add_argument("receipt", type=Path)
    parser.add_argument("reviewed_commit", nargs="?")
    args = parser.parse_args()
    receipt = load_receipt(args.receipt)
    if args.mode == "probe":
        return public_status(receipt)
    if args.mode == "publish":
        assert_reviewer_checkout(args.receipt, args.reviewed_commit)
    with tempfile.TemporaryDirectory(prefix="arm64-practice-release-") as temp:
        work = Path(temp)
        if args.mode == "verify":
            validate_candidate(receipt, work)
        else:
            publish(receipt, args.reviewed_commit, work)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ValueError, OSError, BadZipFile, subprocess.SubprocessError, KeyError, TypeError, AttributeError) as error:
        # A TLS/storage failure can carry its signed URL or request headers;
        # report the error class rather than printing that exception verbatim.
        message = str(error) if type(error) is ValueError else type(error).__name__
        raise SystemExit("ARM64 release refused: " + message)
