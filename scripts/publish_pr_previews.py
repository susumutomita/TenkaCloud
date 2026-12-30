"""Trusted default-branch publisher. GitHub artifacts are copied only as data."""

import argparse
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path
from zipfile import BadZipFile

from preview_selection import (
    MAX_PAGE_BYTES,
    MAX_SITE_BYTES,
    extract_page,
    local_pr,
    preview_comment,
    select_run,
    ui_path,
)

ARTIFACT = "pr-preview"
MARKER = "<!-- tenkacloud-pr-preview -->"
WORKFLOW = "preview-build.yml"


def request(endpoint, *, paginate=False, method="GET", body=None):
    args = ["gh", "api", "--method", method, endpoint]
    if paginate:
        args += ["--paginate", "--slurp"]
    if body is not None:
        args += ["--input", "-"]
    result = subprocess.run(
        args,
        input=json.dumps(body) if body is not None else None,
        text=True,
        stdout=subprocess.PIPE,
        check=True,
    )
    return json.loads(result.stdout)


def pages(endpoint, key=None):
    received = request(endpoint, paginate=True)
    return [row for page in received for row in (page[key] if key else page)]


def base(repository):
    return f"repos/{repository}"


def relevant_pulls(repository):
    repo = base(repository)
    for pr in pages(f"{repo}/pulls?state=open&per_page=100"):
        if not local_pr(pr, repository):
            continue
        changes = pages(f"{repo}/pulls/{pr['number']}/files?per_page=100")
        if any(ui_path(path["filename"]) or ui_path(path.get("previous_filename", "")) for path in changes):
            yield pr


def download(artifact, destination, repository):
    # Artifact id and size are returned by the authenticated API, not claimed by the contents.
    if artifact["size_in_bytes"] > MAX_PAGE_BYTES:
        raise ValueError("compressed artifact exceeds budget")
    if not isinstance(artifact["id"], int):
        raise ValueError("invalid artifact identity")
    endpoint = f"{base(repository)}/actions/artifacts/{artifact['id']}/zip"
    with destination.open("xb") as output:
        subprocess.run(["gh", "api", endpoint], stdout=output, check=True)
    if destination.stat().st_size > MAX_PAGE_BYTES:
        raise ValueError("compressed artifact exceeds budget")


def assemble(repository, output, manifest):
    output.mkdir(parents=True, exist_ok=False)
    remaining = MAX_SITE_BYTES
    items = []
    for pr in sorted(relevant_pulls(repository), key=lambda pr: pr["number"], reverse=True):
        repo = base(repository)
        sha = pr["head"]["sha"]
        runs = pages(
            f"{repo}/actions/workflows/{WORKFLOW}/runs?event=pull_request&head_sha={sha}&per_page=100",
            "workflow_runs",
        )
        run = select_run(pr, runs, repository)
        info = {"pr": pr, "run": run, "ready": False}
        items.append(info)
        if not run or run["status"] != "completed" or run["conclusion"] != "success":
            continue
        available = pages(f"{repo}/actions/runs/{run['id']}/artifacts?per_page=100", "artifacts")
        valid = [a for a in available if a["name"] == ARTIFACT and not a["expired"]]
        if len(valid) != 1:
            continue
        page = output / f"pr-{pr['number']}"
        try:
            with tempfile.TemporaryDirectory() as storage:
                archive = Path(storage) / "page.zip"
                download(valid[0], archive, repository)
                remaining -= extract_page(archive, page, remaining)
            # This metadata belongs to the trusted publisher, NOT the artifact.
            (page / "preview.json").write_text(
                json.dumps({"number": pr["number"], "commit": sha}), encoding="utf-8"
            )
            info["ready"] = True
        except (ValueError, OSError, BadZipFile, NotImplementedError, subprocess.CalledProcessError) as error:
            # Do not write attacker-controlled exception strings into comments or workflow commands.
            if page.exists():
                shutil.rmtree(page)
            print(f"Preview #{pr['number']} was not accepted ({type(error).__name__}).")
    (output / "index.html").write_text(
        "<!doctype html><title>TenkaCloud PR previews</title><p>Open a preview from its pull request.</p>",
        encoding="utf-8",
    )
    manifest.write_text(json.dumps(items), encoding="utf-8")


def report(repository, manifest, deployed, page_base):
    if not manifest.exists():
        # A global assembly failure cannot be presented as a completed publication.
        items = [{"pr": pr, "run": None, "ready": False} for pr in relevant_pulls(repository)]
    else:
        items = json.loads(manifest.read_text(encoding="utf-8"))
    for item in items:
        pr = item["pr"]
        number = pr["number"]
        endpoint = f"{base(repository)}/pulls/{number}"
        current = request(endpoint)
        if not local_pr(current, repository) or current["head"]["sha"] != pr["head"]["sha"]:
            # A newer update is responsible for its own comment.
            continue
        published = deployed and item["ready"] and bool(page_base)
        body = preview_comment(
            pr, item["run"], published,
            f"{page_base.rstrip('/')}/pr-{number}/",
            publication_log=(f"https://github.com/{repository}/actions/runs/{os.environ['GITHUB_RUN_ID']}"
                             if os.environ.get("GITHUB_RUN_ID") else None),
        )
        comments = pages(f"{base(repository)}/issues/{number}/comments?per_page=100")
        existing = [
            c for c in comments
            if c["user"]["login"] == "github-actions[bot]" and c["body"].startswith(MARKER)
        ]
        if existing:
            if existing[0]["body"] == body:
                continue
            request(f"{base(repository)}/issues/comments/{existing[0]['id']}", method="PATCH", body={"body": body})
        else:
            request(f"{base(repository)}/issues/{number}/comments", method="POST", body={"body": body})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("stage", choices=["assemble", "report"])
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--published", choices=["true", "false"], default="false")
    parser.add_argument("--page-base", default="")
    args = parser.parse_args()
    repository = os.environ["GITHUB_REPOSITORY"]
    if args.stage == "assemble":
        assemble(repository, args.output, args.manifest)
    else:
        report(repository, args.manifest, args.published == "true", args.page_base)


if __name__ == "__main__":
    main()
