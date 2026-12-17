"""Offline checks for the ARM64 release lane's pinned inputs and write guards."""
import copy
from contextlib import redirect_stdout
from email.message import Message
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("arm64_release", HERE / "arm64-practice-release.py")
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)
FIXTURES = importlib.util.spec_from_file_location("candidate_fixtures", HERE / "arm64-practice-candidate-test.py")
fixtures = importlib.util.module_from_spec(FIXTURES)
FIXTURES.loader.exec_module(fixtures)
COMMIT = "a" * 40


def pin(data):
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def receipt(data=b"reviewed bytes"):
    return {"format": 1,
            "source": {"runId": 123, "artifactId": 456, "headSha": COMMIT, **pin(data)},
            "expected": {**pin(data), "manifestSha256": "d" * 64, "reviewSha256": "e" * 64}}


class Response(io.BytesIO):
    def __init__(self, status, payload=b"", location=None):
        super().__init__(payload)
        self.status = status
        self.headers = Message()
        if location is not None:
            self.headers["Location"] = location


class Arm64ReleaseTests(unittest.TestCase):
    def test_strict_receipt_shape(self):
        with tempfile.TemporaryDirectory() as path:
            file = Path(path) / "request.json"
            valid = receipt()
            file.write_text(json.dumps(valid))
            self.assertEqual(release.load_receipt(file), valid)
            for section, key, value in (
                ("source", "runId", True), ("source", "artifactId", "456"),
                ("source", "headSha", "main"), ("source", "path", "other-workflow"),
                ("expected", "bytes", release.MAX_ARCHIVE + 1),
                ("expected", "bytes", 10.0), ("expected", "manifestSha256", "x"),
                ("expected", "reviewSha256", ""),
            ):
                edited = copy.deepcopy(valid)
                edited[section][key] = value
                file.write_text(json.dumps(edited))
                with self.assertRaises(ValueError):
                    release.load_receipt(file)
            file.write_text('{"format":1,"format":1}')
            with self.assertRaisesRegex(ValueError, "Duplicate"):
                release.load_receipt(file)

    def test_rejects_mismatched_actions_run_or_zip_metadata(self):
        source = receipt()["source"]
        endpoint = release.API + "actions/artifacts/456/zip"
        repo = {"id": 12, "full_name": release.REPO}
        run = {"id": 123, "repository": repo, "head_repository": repo.copy(), "event": "push",
               "head_branch": "main", "head_sha": COMMIT, "path": release.WORKFLOW + "@main",
               "status": "completed", "conclusion": "success"}
        artifact = {"id": 456, "name": release.ARTIFACT, "expired": False, "size_in_bytes": source["bytes"],
                    "digest": "sha256:" + source["sha256"], "archive_download_url": endpoint,
                    "workflow_run": {"id": 123, "repository_id": 12, "head_repository_id": 12,
                                     "head_branch": "main", "head_sha": COMMIT}}
        with patch.object(release, "api_json", side_effect=[run, artifact]):
            self.assertEqual(release.check_artifact(source), endpoint)
        for key, value in (("event", "pull_request"), ("head_branch", "other"),
                           ("head_sha", "b" * 40), ("conclusion", "failure"),
                           ("path", ".github/workflows/other.yml"), ("head_repository", {"id": 3})):
            with patch.object(release, "api_json", side_effect=[{**run, key: value}, artifact]) as api:
                with self.assertRaisesRegex(ValueError, "approved successful main CI"):
                    release.check_artifact(source)
                self.assertEqual(api.call_count, 1)
        for key, value in (("id", 457), ("name", "other"), ("expired", True), ("size_in_bytes", 0),
                           ("digest", "sha256:" + "b" * 64), ("workflow_run", {}),
                           ("archive_download_url", release.API + "actions/artifacts/457/zip")):
            with patch.object(release, "api_json", side_effect=[run, {**artifact, key: value}]):
                with self.assertRaisesRegex(ValueError, "scoped receipt"):
                    release.check_artifact(source)

    def test_only_unpacks_one_reviewed_regular_archive_member(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            payload = b"archive under review"
            for index, (name, mode, extra, data) in enumerate([
                (release.MEMBER, 0o100644, False, payload),
                (release.MEMBER, 0o120777, False, payload),
                ("unreviewed.tar.gz", 0o100644, False, payload),
                (release.MEMBER, 0o100644, True, payload),
                (release.MEMBER, 0o100644, False, b"x" * len(payload)),
            ]):
                archive = root / f"fixture-{index}.zip"
                output = root / f"member-{index}"
                with ZipFile(archive, "w") as bundle:
                    info = ZipInfo(name)
                    info.create_system = 3
                    info.external_attr = mode << 16
                    bundle.writestr(info, data)
                    if extra:
                        bundle.writestr("extra", "out of scope")
                if index == 0:
                    release.unpack_candidate(archive, output, pin(payload))
                    self.assertEqual(output.read_bytes(), payload)
                else:
                    with self.assertRaises(ValueError):
                        release.unpack_candidate(archive, output, pin(payload))

    def test_offline_verifies_candidate_and_source_review_with_pages_validators(self):
        fixtures.CandidateTests.setUpClass()
        fixture = fixtures.CandidateTests()
        self.addCleanup(fixture.doCleanups)
        fixture.setUp()
        expected = fixture.run_fixture()["expected"]
        path = fixture.root / "out" / release.MEMBER
        zipped = io.BytesIO()
        with ZipFile(zipped, "w") as bundle:
            bundle.write(path, release.MEMBER)
        wrapped = zipped.getvalue()
        approved = receipt(wrapped)
        approved["expected"] = expected
        endpoint = release.API + "actions/artifacts/456/zip"
        signed = "https://fixture.blob.core.windows.net/staged/archive.zip"

        def source_check(tree, expected, source, env):
            self.assertEqual(set(env), {"PATH"})
            fixtures.candidate.verify_sources(tree, expected["reviewSha256"], source["headSha"])

        # Fake HTTP transport and use the same small, non-publishable source
        # profile fixture as the assembler unit tests.
        for number, wrong_review in enumerate((False, True)):
            work = fixture.root / f"work-{number}"
            work.mkdir()
            candidate = fixtures.candidate
            record = copy.deepcopy(approved)
            if wrong_review:
                record["expected"]["reviewSha256"] = "1" * 64
            with patch.object(release, "check_artifact", return_value=endpoint), patch.object(
                release, "request", side_effect=[Response(302, location=signed), Response(200, wrapped)]
            ) as http, patch.object(release, "check_capacity"), patch.object(
                release, "verify_packed_sources", side_effect=source_check
            ), fixtures.fixture_profile_check(fixture), patch.object(candidate, "LOCK_SHA256", fixtures.sha(fixture.lock)):
                if wrong_review:
                    with self.assertRaisesRegex(ValueError, "Wrong independent ARM64 review"):
                        release.validate_candidate(record, work)
                else:
                    target = release.validate_candidate(record, work)
                    self.assertEqual(target.read_bytes(), path.read_bytes())
                    self.assertEqual(list(work.iterdir()), [target])
                self.assertEqual(http.call_args_list[0].kwargs, {"auth": True})
                self.assertEqual(http.call_args_list[1].args, (signed,))
                self.assertEqual(http.call_args_list[1].kwargs, {})

    def test_capacity_checked_before_network_reads(self):
        with patch.object(release.shutil, "disk_usage") as usage, patch.object(release, "check_artifact") as network:
            usage.return_value.free = 1 << 30
            with self.assertRaisesRegex(ValueError, "Insufficient scratch space"):
                release.validate_candidate(receipt(), Path("/synthetic"))
            network.assert_not_called()

    def test_public_probe_fails_closed_except_definitive_absence(self):
        approved = receipt()
        expected = approved["expected"]
        meta = {"tag_name": release.tag_name(approved), "draft": False, "prerelease": False,
                "immutable": True, "assets": [{"name": release.asset_name(approved),
                "digest": "sha256:" + expected["sha256"], "size": expected["bytes"], "state": "uploaded",
                "browser_download_url": release.public_url(approved)}]}
        with patch.object(release, "request", side_effect=[Response(200, json.dumps(meta).encode()), Response(200)]):
            self.assertEqual(release.public_status(approved), 0)
        with patch.object(release, "request", side_effect=[
            Response(200, json.dumps(meta).encode()), Response(200, b"reviewed bytes")
        ]) as http:
            self.assertEqual(release.public_status(approved, verify_bytes=True), 0)
            self.assertEqual(http.call_args_list[-1].kwargs, {"method": "GET"})
        with patch.object(release, "request", side_effect=[
            Response(200, json.dumps(meta).encode()), Response(200, b"wrong bytes")
        ]):
            with self.assertRaisesRegex(ValueError, "do not match"):
                release.public_status(approved, verify_bytes=True)
        with patch.object(release, "request", return_value=Response(404)):
            self.assertEqual(release.public_status(approved), 44)
        for meta_status in (401, 403, 429, 500):
            with patch.object(release, "request", return_value=Response(meta_status)):
                with self.assertRaises(ValueError):
                    release.public_status(approved)
        with patch.object(release, "request", side_effect=[Response(200, json.dumps(meta).encode()), Response(404)]):
            with self.assertRaises(ValueError):
                release.public_status(approved)
        for invalid in ({**meta, "immutable": False}, {**meta, "assets": [*meta["assets"], {}]}):
            with patch.object(release, "api_json", return_value=invalid):
                with self.assertRaises(ValueError):
                    release.public_status(approved)

    def test_ordered_publication_preserves_latest_and_refuses_collisions(self):
        approved = receipt()
        tag = release.tag_name(approved)
        digest = approved["expected"]["sha256"]
        title = f"Keep It Cold ARM64 assets ({digest[:12]})"
        body = (f"Reviewed ARM64 browser practice archive. SHA-256: {digest}\n"
                f"Manifest SHA-256: {approved['expected']['manifestSha256']}\n"
                f"Corresponding source review SHA-256: {approved['expected']['reviewSha256']}\n"
                f"Candidate CI run: 123, source: {COMMIT}")
        draft = {"tag_name": tag, "draft": True, "author": {"login": "github-actions[bot]"},
                 "target_commitish": COMMIT, "name": title, "body": body,
                 "assets": [{"name": release.asset_name(approved), "digest": "sha256:" + digest,
                             "size": approved["expected"]["bytes"], "state": "uploaded"}]}
        work = Path("/synthetic")
        with redirect_stdout(io.StringIO()), patch.object(release, "lookup_release", side_effect=[None, draft]), patch.object(
            release, "validate_candidate", return_value=work / release.asset_name(approved)
        ) as validate, patch.object(release, "api_json", side_effect=[{"enabled": True}, None, {"enabled": True}]), patch.object(
            release, "gh"
        ) as gh, patch.object(
            release, "public_status", return_value=0
        ) as public:
            release.publish(approved, COMMIT, work)
            validate.assert_called_once_with(approved, work)
            self.assertEqual([call.args[1] for call in gh.call_args_list], ["create", "edit"])
            self.assertTrue(all("--latest=false" in call.args for call in gh.call_args_list))
            self.assertIn("--draft", gh.call_args_list[0].args)
            public.assert_called_once_with(approved, verify_bytes=True)
        with patch.object(release, "lookup_release", return_value={**draft, "assets": [{}]}), patch.object(
            release, "api_json", return_value={"enabled": True}
        ), patch.object(
            release, "validate_candidate"
        ) as validate:
            with self.assertRaisesRegex(ValueError, "conflicting attachment"):
                release.publish(approved, COMMIT, work)
            validate.assert_not_called()

    def test_missing_immutability_read_cannot_create_or_publish(self):
        approved = receipt()
        with patch.object(release, "lookup_release", return_value=None), patch.object(release, "gh") as gh:
            for status in (403, 404):
                with patch.object(release, "request", return_value=Response(status)):
                    with self.assertRaisesRegex(ValueError, "immutability could not be verified"):
                        release.publish(approved, COMMIT, Path("/synthetic"))
                gh.assert_not_called()
            with patch.object(release, "api_json", return_value={"enabled": False}):
                with self.assertRaisesRegex(ValueError, "must enforce immutable releases"):
                    release.publish(approved, COMMIT, Path("/synthetic"))
            gh.assert_not_called()

    def test_read_only_verification_does_not_expect_administration_permissions(self):
        with patch.object(sys, "argv", ["arm64-practice-release.py", "verify", "fixture.json"]), \
                patch.object(release, "load_receipt", return_value=receipt()), \
                patch.object(release, "validate_candidate") as validate, \
                patch.object(release, "require_immutable_repository") as setting, patch.object(release, "gh") as writes:
            self.assertEqual(release.main(), 0)
            validate.assert_called_once()
            setting.assert_not_called()
            writes.assert_not_called()

    def test_guard_binds_current_workflow_and_reviewed_receipt(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path).resolve()
            request = root / release.RECEIPT
            request.parent.mkdir(parents=True)
            request.write_bytes(b"reviewed request")
            head, reviewed = "e" * 40, "a" * 40
            env = {"GITHUB_REPOSITORY": release.REPO, "GITHUB_REF": "refs/heads/main",
                   "GITHUB_EVENT_NAME": "push", "GITHUB_SHA": head, "GH_TOKEN": "test-only"}
            with patch.object(release, "ROOT", root), patch.dict(os.environ, env, clear=True):
                with patch.object(release.subprocess, "check_output",
                                  side_effect=[head, reviewed, b"reviewed request"]) as git:
                    release.assert_reviewer_checkout(request, reviewed)
                    self.assertEqual(git.call_args_list[-1].args[0],
                                     ["git", "show", f"{reviewed}:{release.RECEIPT}"])
                with patch.object(release.subprocess, "check_output", return_value=reviewed):
                    with self.assertRaisesRegex(ValueError, "current main workflow checkout"):
                        release.assert_reviewer_checkout(request, reviewed)
                with patch.object(release.subprocess, "check_output", side_effect=[head, "0" * 40]):
                    with self.assertRaisesRegex(ValueError, "reviewed request revision"):
                        release.assert_reviewer_checkout(request, reviewed)
                with patch.object(release.subprocess, "check_output", side_effect=[head, reviewed, b"later request"]):
                    with self.assertRaisesRegex(ValueError, "does not match"):
                        release.assert_reviewer_checkout(request, reviewed)

    def test_guard_requires_scoped_push_job_before_reading_checkout(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(release.subprocess, "check_output") as git:
            with self.assertRaisesRegex(ValueError, "scoped main push job"):
                release.assert_reviewer_checkout(release.ROOT / release.RECEIPT, COMMIT)
            git.assert_not_called()


class Arm64PreflightTests(unittest.TestCase):
    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.root = Path(root.name).resolve()
        self.request = self.root / release.RECEIPT
        self.request.parent.mkdir(parents=True)
        self.env = {
            "PATH": os.environ["PATH"], "HOME": str(self.root),
            "GITHUB_REPOSITORY": release.REPO, "GITHUB_REF": "refs/heads/main", "GITHUB_BASE_REF": "main",
            "GITHUB_OUTPUT": str(self.root / "out.txt"), "STUB_LOG": str(self.root / "stub.txt"),
            "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_AUTHOR_NAME": "Test", "GIT_AUTHOR_EMAIL": "test@example.invalid",
            "GIT_COMMITTER_NAME": "Test", "GIT_COMMITTER_EMAIL": "test@example.invalid",
        }
        # The shell gate runs the real entry point with a read-only stub. No
        # GitHub token and no network calls, even in the success fixtures.
        (self.request.parent / "arm64-practice-release.py").write_text(
            'import os, sys\nwith open(os.environ["STUB_LOG"], "a", encoding="utf8") as out:\n'
            '    print(sys.argv[1], file=out)\n'
            'sys.exit(0 if sys.argv[1] == "verify" else int(os.environ.get("STUB_PROBE", "44")))\n'
        )
        self.git("init", "-q", "--initial-branch=main")
        self.base = self.commit("baseline")

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, env=self.env, text=True).strip()

    def commit(self, message):
        self.git("add", "scripts")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def gate(self, event, base=None, **kwargs):
        log, output = Path(self.env["STUB_LOG"]), Path(self.env["GITHUB_OUTPUT"])
        log.write_text("")
        output.write_text("")
        result = subprocess.run(["bash", HERE / "arm64-practice-preflight.sh", event, base or self.base],
                                cwd=self.root, env={**self.env, **kwargs}, capture_output=True, text=True)
        return result.returncode, log.read_text().splitlines(), output.read_text().splitlines()

    def test_no_request_and_unscoped_events_never_prepare_publication(self):
        for event in ("push", "pull_request", "workflow_dispatch"):
            with self.subTest(event=event):
                self.assertEqual(self.gate(event), (0, [], []))
        self.request.write_text("fixture only")
        self.commit("test intent")
        self.assertEqual(self.gate("push", GITHUB_REPOSITORY="fork/other"), (0, [], []))
        self.assertEqual(self.gate("push", GITHUB_REF="refs/heads/other"), (0, [], []))
        self.assertEqual(self.gate("pull_request", GITHUB_BASE_REF="other"), (0, [], []))
        self.assertEqual(self.gate("workflow_dispatch"), (0, [], []))
        self.assertEqual(self.gate("push", base="0" * 40), (0, [], []))

    def test_review_and_main_reconciliation_use_different_paths(self):
        self.request.write_text("fixture only")
        reviewed = self.commit("test intent")
        self.assertEqual(self.gate("pull_request"), (0, ["verify"], ["tests=true"]))
        self.assertEqual(self.gate("push"), (0, ["probe"], ["tests=true", f"revision={reviewed}"]))
        self.assertEqual(self.gate("push", base=reviewed), (0, ["probe"], [f"revision={reviewed}"]))
        self.assertEqual(self.gate("push", STUB_PROBE="0"), (0, ["probe"], ["tests=true"]))
        self.assertEqual(self.gate("push", STUB_PROBE="1"), (1, ["probe"], ["tests=true"]))

    def test_refuses_combined_promotion_or_erasure_of_pending_review(self):
        active = self.root / "scripts/landing/stamp-pages-assets.sh"
        active.parent.mkdir()
        active.write_text("fixture only")
        self.request.write_text("fixture only")
        reviewed = self.commit("bad combined release and selector")
        self.assertEqual(self.gate("pull_request"), (1, [], ["tests=true"]))
        self.assertEqual(self.gate("push"), (1, [], ["tests=true"]))
        self.request.unlink()
        self.commit("incomplete release removed")
        self.assertEqual(self.gate("pull_request", base=reviewed), (44, ["probe"], ["tests=true"]))

    def test_tracks_pin_only_change_but_refuses_to_couple_it_with_a_receipt(self):
        pin = self.root / "scripts/landing/keep-it-cold-arm64-pin.json"
        pin.parent.mkdir()
        pin.write_text("fixture only")
        self.commit("pin change")
        self.assertEqual(self.gate("pull_request"), (0, [], ["tests=true"]))
        self.request.write_text("fixture only")
        self.commit("add receipt in same proposed change")
        for event in ("pull_request", "push"):
            with self.subTest(event=event):
                self.assertEqual(self.gate(event), (1, [], ["tests=true"]))


if __name__ == "__main__":
    unittest.main()
