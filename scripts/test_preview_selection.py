import json
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile
from unittest.mock import patch

import publish_pr_previews as publisher

from preview_selection import extract_page, local_pr, preview_comment, select_run, ui_path

REPO = "owner/project"
SHA = "a" * 40


def pull(repository=REPO, state="open"):
    return {
        "state": state,
        "number": 1,
        "head": {"repo": {"full_name": repository}, "sha": SHA, "ref": "feature"},
        "base": {"repo": {"full_name": REPO}},
    }


def run(number, sha=SHA, repository=REPO, conclusion="success"):
    return {
        "id": number,
        "run_number": number,
        "run_attempt": 1,
        "head_sha": sha,
        "head_branch": "feature",
        "head_repository": {"full_name": repository},
        "event": "pull_request",
        "status": "completed",
        "conclusion": conclusion,
        "html_url": f"https://github.com/{REPO}/actions/runs/{number}",
    }


class PreviewSelectionTests(unittest.TestCase):
    def test_only_same_repository_open_pr(self):
        self.assertTrue(local_pr(pull(), REPO))
        self.assertFalse(local_pr(pull("outside/project"), REPO))
        self.assertFalse(local_pr(pull(state="closed"), REPO))
        deleted = pull()
        deleted["head"]["repo"] = None
        self.assertFalse(local_pr(deleted, REPO))

    def test_latest_exact_head_is_not_replaced_by_old_success(self):
        current = run(3, conclusion="failure")
        runs = [run(1), run(2, "b" * 40), current, run(4, repository="outside/project")]
        self.assertEqual(select_run(pull(), runs, REPO), current)
        self.assertIsNone(select_run(pull(), [run(2, "b" * 40)], REPO))
        self.assertIsNone(select_run(pull("outside/project"), runs, REPO))

    def test_no_screen_change_for_docs(self):
        self.assertFalse(ui_path("docs/guide.md"))
        self.assertFalse(ui_path("rust/crates/portal/README.md"))
        self.assertTrue(ui_path("rust/crates/portal/src/play.rs"))

    def test_comment_identifies_commit_and_failure(self):
        good = preview_comment(pull(), run(1), True, "https://example.invalid/pr-1/")
        bad = preview_comment(pull(), run(2, conclusion="failure"), False, "")
        self.assertIn(SHA[:12], good)
        self.assertIn(SHA[:12], bad)
        self.assertIn("Open this commit", good)
        self.assertNotIn("Open this commit", bad)
        self.assertIn("actions/runs/2", bad)
        self.assertEqual(good.splitlines()[0], bad.splitlines()[0])

    def test_extract_regular_page_with_budget(self):
        with tempfile.TemporaryDirectory() as root:
            archive = Path(root) / "page.zip"
            output = Path(root) / "page"
            with ZipFile(archive, "w") as zipfile:
                zipfile.writestr("index.html", "<p>Preview</p>")
                zipfile.writestr("assets/page.css", "body{}")
            self.assertEqual(extract_page(archive, output), 20)
            self.assertEqual((output / "assets/page.css").read_text(), "body{}")
            with self.assertRaises(ValueError):
                extract_page(archive, Path(root) / "too-small", budget=8)
            self.assertFalse((Path(root) / "too-small").exists())

    def test_assembly_keeps_only_current_open_matching_preview_and_report_updates(self):
        current, failed, outdated, closed, docs = [pull() for _ in range(5)]
        for number, pr in enumerate([current, failed, outdated, closed, docs], start=1):
            pr["number"] = number
            pr["head"] = dict(pr["head"], sha=str(number) * 40, ref=f"branch-{number}")
        closed["state"] = "closed"
        outside = pull("outside/project")
        outside["number"] = 6

        def build(pr, conclusion="success"):
            return dict(run(pr["number"], pr["head"]["sha"], conclusion=conclusion),
                        head_branch=pr["head"]["ref"])

        def api_pages(endpoint, key=None):
            if "/pulls?" in endpoint:
                return [current, failed, outdated, closed, docs, outside]
            if "/files?" in endpoint:
                return [{"filename": "docs/guide.md" if "/5/" in endpoint else "rust/crates/ui/src/lib.rs"}]
            if "head_sha=" in endpoint:
                if "head_sha=" + current["head"]["sha"] in endpoint:
                    return [build(current)]
                if "head_sha=" + failed["head"]["sha"] in endpoint:
                    return [build(failed, "failure")]
                return []
            if "/artifacts?" in endpoint:
                return [{"id": 1, "name": publisher.ARTIFACT, "expired": False, "size_in_bytes": 100}]
            if "/comments?" in endpoint:
                return [{"id": 7, "user": {"login": "github-actions[bot]"}, "body": publisher.MARKER}]
            raise AssertionError(endpoint)

        def archive(_artifact, destination, _repository):
            with ZipFile(destination, "w") as source:
                source.writestr("index.html", "<p>Actual build output</p>")

        with tempfile.TemporaryDirectory() as root:
            output, manifest = Path(root) / "site", Path(root) / "manifest.json"
            with patch.object(publisher, "pages", side_effect=api_pages), patch.object(
                publisher, "download", side_effect=archive
            ):
                publisher.assemble(REPO, output, manifest)
                self.assertEqual(sorted(path.name for path in output.iterdir()), ["index.html", "pr-1"])
                self.assertEqual(json.loads((output / "pr-1" / "preview.json").read_text())["commit"], current["head"]["sha"])

                updates = []

                def request(endpoint, method="GET", body=None):
                    if method == "GET":
                        return next(pr for pr in [current, failed, outdated] if endpoint.endswith(f"/{pr['number']}"))
                    updates.append((endpoint, method, body))

                with patch.object(publisher, "request", side_effect=request):
                    publisher.report(REPO, manifest, True, "https://example.invalid/project/")
                self.assertEqual(len(updates), 3)
                self.assertTrue(all(method == "PATCH" for _, method, _ in updates))
                self.assertEqual(sum("Open this commit" in body["body"] for _, _, body in updates), 1)

    def test_requires_index_and_a_fresh_destination(self):
        with tempfile.TemporaryDirectory() as root:
            archive = Path(root) / "page.zip"
            with ZipFile(archive, "w") as zipfile:
                zipfile.writestr("style.css", "body{}")
            with self.assertRaises(ValueError):
                extract_page(archive, Path(root) / "page")
            with self.assertRaises(ValueError):
                extract_page(archive, Path(root))


if __name__ == "__main__":
    unittest.main()
