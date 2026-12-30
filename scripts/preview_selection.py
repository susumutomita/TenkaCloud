"""Pure selection rules and bounded data extraction for PR previews.

Only GitHub API records determine the PR number, head SHA, and run identity.
The zip is untrusted data, never executable input for the publishing job.
"""

import re
import shutil
import stat
from pathlib import PurePosixPath
from zipfile import ZipFile

MAX_PAGE_BYTES = 96 * 1024 * 1024
MAX_SITE_BYTES = 900 * 1024 * 1024
MAX_FILES = 3000


def local_pr(pr, repository):
    """An open PR whose head and base both belong to this repository."""
    return (
        pr.get("state") == "open"
        and ((pr.get("head") or {}).get("repo") or {}).get("full_name") == repository
        and ((pr.get("base") or {}).get("repo") or {}).get("full_name") == repository
        and isinstance(pr.get("number"), int)
        and pr["number"] > 0
        and re.fullmatch(r"[a-f0-9]{40}", pr["head"].get("sha", "")) is not None
    )


def ui_path(path):
    """Changes to browser, screen, page builders, or assets that affect a preview."""
    if path.endswith(".md") or "/tests/" in path or "/examples/" in path:
        return False
    return path == "Makefile" or path == "catalog-sources.json" or path.startswith(
        (
            "rust/crates/browser/",
            "rust/crates/build/src/wasm.rs",
            "rust/crates/console/",
            "rust/crates/portal/",
            "rust/crates/ui/",
            "rust/crates/cli/src/cloud/page.rs",
            "rust/crates/cli/src/cloud.rs",
            "rust/crates/cli/src/http/",
            "rust/crates/cli/src/server.rs",
            "rust/crates/core/src/front.rs",
            "rust/crates/worker/src/service.rs",
            "rust/crates/worker/js/",
            "rust/Cargo.",
        )
    )


def select_run(pr, runs, repository):
    """Return only an exact-head run from the designated workflow's API collection.

    A failed or unfinished latest run is not replaced with an older success.
    """
    if not local_pr(pr, repository):
        return None
    head = pr["head"]
    matches = (
        run
        for run in runs
        if run.get("event") == "pull_request"
        and (run.get("head_repository") or {}).get("full_name") == repository
        and run.get("head_sha") == head["sha"]
        and run.get("head_branch") == head["ref"]
        and (not run.get("pull_requests") or any(
            linked["number"] == pr["number"] for linked in run["pull_requests"]
        ))
    )
    return max(
        matches,
        key=lambda r: (r.get("run_number", 0), r.get("run_attempt", 0), r["id"]),
        default=None,
    )


def preview_comment(pr, run, published, page_url, publication_log=None):
    """A single evolving bot comment, never claim the previous artifact is current."""
    number = pr["number"]
    sha = pr["head"]["sha"]
    prefix = "<!-- tenkacloud-pr-preview -->\n"
    heading = f"**Preview of PR #{number} · `{sha[:12]}`**\n\n"
    if published:
        return (
            prefix + heading
            + f"[Open this commit on your phone]({page_url})\n\n"
            + "Runs in your browser with compatible catalog challenges only. "
            + "Docker and live cloud resources are unavailable. Use sample data only.\n\n"
            + f"[Build record]({run['html_url']})"
        )
    if publication_log and (run is None or run.get("conclusion") == "success"):
        return prefix + heading + f"Preview not published. [Publication record]({publication_log})"
    if run is None:
        return prefix + heading + "Preview not built for this commit yet."
    return (
        prefix + heading
        + "Preview unavailable for this commit. An older page is not the latest result.\n\n"
        + f"[Build record]({run['html_url']})"
    )


def extract_page(archive, destination, budget=MAX_PAGE_BYTES):
    """Extract an artifact into a new, isolated directory after validating every entry."""
    if destination.exists():
        raise ValueError("destination already exists")
    limit = min(budget, MAX_PAGE_BYTES)
    with ZipFile(archive) as source:
        entries = source.infolist()
        if not entries or len(entries) > MAX_FILES:
            raise ValueError("unexpected file count")
        total = 0
        names = set()
        files = []
        for entry in entries:
            name = entry.filename.removesuffix("/")
            path = PurePosixPath(name)
            mode = stat.S_IFMT(entry.external_attr >> 16)
            if (
                not name
                or path.is_absolute()
                or "\\" in entry.filename
                or any(part in ("", ".", "..") or part.startswith(".") for part in name.split("/"))
                or any(ord(ch) < 32 or ord(ch) == 127 for ch in name)
                or mode not in (0, stat.S_IFREG, stat.S_IFDIR)
                or path.parts[0] == "preview.json"
                or name in names
                or entry.flag_bits & 1
            ):
                raise ValueError("unsafe artifact path or entry")
            names.add(name)
            if entry.is_dir():
                if mode not in (0, stat.S_IFDIR):
                    raise ValueError("unexpected directory mode")
                continue
            if mode not in (0, stat.S_IFREG):
                raise ValueError("unexpected file mode")
            total += entry.file_size
            if total > limit:
                raise ValueError("preview exceeds publication budget")
            files.append((entry, path))
        if not any(path == PurePosixPath("index.html") for _, path in files):
            raise ValueError("preview index missing")
        file_names = {path for _, path in files}
        if any(parent in file_names for path in file_names for parent in path.parents):
            raise ValueError("file/directory collision")
        destination.mkdir(parents=True)
        try:
            actual = 0
            for entry, path in files:
                output = destination.joinpath(*path.parts)
                output.parent.mkdir(parents=True, exist_ok=True)
                with source.open(entry) as reader, output.open("xb") as writer:
                    while chunk := reader.read(64 * 1024):
                        actual += len(chunk)
                        if actual > limit:
                            raise ValueError("preview exceeds publication budget")
                        writer.write(chunk)
            if actual != total:
                raise ValueError("artifact size differs from metadata")
        except Exception:
            shutil.rmtree(destination)
            raise
    return total
