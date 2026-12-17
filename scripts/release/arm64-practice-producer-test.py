"""Offline protocol tests with explicit TEST ONLY approval and archive fixtures."""

import contextlib
import copy
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

SCRIPT = Path(__file__).resolve().with_name("arm64-practice-producer.py")
spec = importlib.util.spec_from_file_location("producer", SCRIPT)
producer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(producer)


def encoded(data):
    return (json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n").encode()


def pin(data):
    return {"bytes": len(data), "sha256": producer.sha(data)}


class ProducerTests(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.root = Path(t.name).resolve()
        self.head, self.tree = "a" * 40, "b" * 40
        self.body = b"TEST ONLY: sealed candidate"
        self.inputs = {"runtime/test-only.txt": b"TEST ONLY input"}
        self.bridge = {"runId": 1001, "runAttempt": 1, "jobId": 1002, "artifactId": 1003,
                       "x64JobId": 1004, "workflowGitBlob": "c" * 40}
        self.review = {
            "format": 3, "scope": "complete-arm64-corresponding-sources", "packagerCommit": self.head,
            "packagerTree": self.tree, "baseRecipeReviewSha256": "d" * 64,
            "files": {p: pin(data) for p, data in self.inputs.items()},
        }
        self.expected = {**pin(self.body), "manifestSha256": "e" * 64,
                         "reviewSha256": producer.sha(encoded(self.review))}
        self.proof = {
            "format": 2, "scope": "sealed-arm64-defensive-proof-only", "repository": producer.REPO,
            "runAttempt": self.bridge["runAttempt"], "x64JobId": self.bridge["x64JobId"],
            "x64Runner": producer.X64_RUNNER,
            "runId": self.bridge["runId"], "jobId": self.bridge["jobId"], "workflowGitBlob": self.bridge["workflowGitBlob"],
            "packagerCommit": self.head, "packagerTree": self.tree, "runner": "ubuntu-22.04-arm",
            "conclusion": "success", "checks": sorted(producer.CHECKS), "candidate": self.expected, "releaseReady": False,
        }
        self.approval = {
            "format": 1, "scope": "reviewed-arm64-main-candidate-only", "packagerCommit": self.head,
            "packagerTree": self.tree, "baseRecipeReviewSha256": self.review["baseRecipeReviewSha256"],
            "bridge": self.bridge, "finalProofSha256": producer.sha(encoded(self.proof)), "expected": self.expected,
        }
        self.env = {
            "GITHUB_ACTIONS": "true", "GITHUB_REPOSITORY": producer.REPO, "GITHUB_REPOSITORY_ID": str(producer.REPO_ID),
            "GITHUB_EVENT_NAME": "push", "GITHUB_REF": producer.MAIN, "GITHUB_REF_PROTECTED": "true",
            "GITHUB_JOB": producer.JOB, "GITHUB_WORKFLOW_REF": f"{producer.REPO}/{producer.WORKFLOW}@{producer.MAIN}",
            "GITHUB_SHA": self.head, "ARM64_CANDIDATE_MAIN_SHA": self.head,
        }
        self.write_intake()

    def write_intake(self, inputs=None, decline=(), extra=()):
        self.intake = self.root / "test-only-intake.zip"
        materials = self.inputs if inputs is None else inputs
        files = [(producer.SOURCE_REVIEW, encoded(self.review)), (producer.FLOW_PROOF, encoded(self.proof))]
        files += [("inputs/" + p, body) for p, body in materials.items()]
        with ZipFile(self.intake, "w", ZIP_DEFLATED) as writer:
            for name, data in [*files, *extra]:
                if name not in decline:
                    writer.writestr(name, data)
        self.bridge.update(pin(self.intake.read_bytes()))

    @contextlib.contextmanager
    def fixture_review(self):
        # TEST ONLY: independent review/checkout at production entrypoints
        # remain the exact candidate verifier. No CLI or environment bypass.
        with patch.object(producer, "verify_bridge_workflow"), \
                patch.object(producer.candidate, "packager_identity", return_value=(self.head, self.tree)), \
                patch.object(producer.candidate, "review", return_value=(self.review, 4096)):
            yield

    def fixture_build(self, inputs, review, review_sha, staging, extra=False):
        self.assertEqual((inputs / "runtime/test-only.txt").read_bytes(), self.inputs["runtime/test-only.txt"])
        self.assertEqual(producer.sha(review.read_bytes()), review_sha)
        staging.mkdir()
        (staging / producer.MEMBER).write_bytes(self.body)
        if extra:
            (staging / "TEST-ONLY-session-token").write_bytes(b"must not copy")
        return {"expected": self.expected}

    def response_sheet(self):
        bridge = self.bridge
        r, j, a = [bridge[k] for k in ("runId", "jobId", "artifactId")]
        repo = {"id": producer.REPO_ID, "full_name": producer.REPO}
        run = {"id": r, "repository": repo, "head_repository": dict(repo), "head_sha": self.head,
               "head_branch": "main", "event": "workflow_dispatch", "path": producer.BRIDGE, "run_attempt": 1,
               "status": "completed", "conclusion": "success"}
        job = {"id": j, "run_id": r, "run_attempt": 1, "head_sha": self.head, "name": producer.BRIDGE_JOB,
               "head_branch": "main", "labels": ["ubuntu-22.04-arm"], "runner_group_name": "GitHub Actions",
               "status": "completed", "conclusion": "success",
               "steps": [{"name": name, "status": "completed", "conclusion": "success"} for name in producer.BRIDGE_STEPS]}
        x64_job = {**job, "id": bridge["x64JobId"], "name": producer.X64_JOB, "labels": [producer.X64_RUNNER],
                    "steps": [{"name": name, "status": "completed", "conclusion": "success"}
                              for name in producer.X64_STEPS]}
        artifact = {"id": a, "name": producer.BRIDGE_ARTIFACT, "expired": False, "size_in_bytes": bridge["bytes"],
                    "digest": "sha256:" + bridge["sha256"],
                    "archive_download_url": producer.release.API + f"actions/artifacts/{a}/zip",
                    "workflow_run": {"id": r, "head_sha": self.head, "head_branch": "main",
                                     "repository_id": producer.REPO_ID, "head_repository_id": producer.REPO_ID}}
        return {"git/ref/heads/main": {"ref": producer.MAIN, "object": {"type": "commit", "sha": self.head}},
                f"actions/runs/{r}": run, f"actions/runs/{r}/attempts/1/jobs": {"total_count": 2, "jobs": [job, x64_job]},
                f"actions/artifacts/{a}": artifact}, run, job, artifact

    def checked_bridge(self, responses):
        def read(route, auth):
            self.assertTrue(auth)
            return responses[route]
        return producer.check_bridge(self.approval, get=read)

    def test_detached_approval_does_not_need_to_live_in_git_or_in_its_own_zip(self):
        # Fixture starts from a real immutable product/packager HEAD locally.
        repo = self.root / "repository"
        repo.mkdir()
        env = {"PATH": os.environ["PATH"], "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}
        git = ["git", "-C", str(repo), "-c", "user.name=TEST ONLY", "-c", "user.email=fixture@example.invalid"]
        subprocess.run([*git, "init", "-q"], check=True, env=env)
        subprocess.run([*git, "commit", "--allow-empty", "-qm", "TEST ONLY"], check=True, env=env)
        head = subprocess.check_output([*git, "rev-parse", "HEAD"], env=env).decode().strip()
        tree = subprocess.check_output([*git, "rev-parse", "HEAD^{tree}"], env=env).decode().strip()
        detached = self.root / "TEST-ONLY-approval.json"
        detached.write_bytes(encoded({**self.approval, "packagerCommit": head, "packagerTree": tree}))
        raw = detached.read_bytes()
        approval = producer.read_approval(raw, producer.sha(raw))
        self.assertEqual(producer.candidate.base_recipes.clean_checkout(repo), (head, tree))
        self.assertEqual(approval["packagerCommit"], head)
        with ZipFile(self.intake) as zipped:
            self.assertNotIn(detached.name, zipped.namelist())
        with self.assertRaisesRegex(ValueError, "independently pinned"):
            producer.read_approval(raw, "0" * 64)

    def test_only_exact_protected_main_push_accepted(self):
        producer.require_main_push(self.env, self.approval)
        for key, value in (("GITHUB_EVENT_NAME", "workflow_dispatch"), ("GITHUB_EVENT_NAME", "pull_request"),
                           ("GITHUB_REF", "refs/heads/preview"), ("GITHUB_REF_PROTECTED", "false"),
                           ("GITHUB_REPOSITORY", "fork/TenkaCloud"), ("GITHUB_REPOSITORY_ID", "1"),
                           ("GITHUB_JOB", "arm64-practice-release"), ("GITHUB_WORKFLOW_REF", "other"),
                           ("GITHUB_SHA", "0" * 40), ("ARM64_CANDIDATE_MAIN_SHA", "")):
            with self.subTest(key=key, value=value), self.assertRaisesRegex(ValueError, "restricted|stale"):
                producer.require_main_push({**self.env, key: value}, self.approval)

    def test_bridge_rejects_forks_failed_and_stale_runs_and_partial_browser_proof(self):
        responses, _, _, artifact = self.response_sheet()
        self.assertEqual(self.checked_bridge(responses), artifact["archive_download_url"])
        responses["git/ref/heads/main"]["object"]["sha"] = "0" * 40
        with self.assertRaisesRegex(ValueError, "main head has moved"):
            self.checked_bridge(responses)
        for key, value in (("head_repository", {"id": 101, "full_name": producer.REPO}),
                           ("head_sha", "0" * 40), ("conclusion", "failure"),
                           ("path", ".github/workflows/verify-cold-jammy-assembly-records.yml"),
                           ("event", "pull_request"), ("head_branch", "verify/cold-jammy-assembly-records")):
            responses, run, _, _ = self.response_sheet()
            run[key] = value
            with self.subTest(run=key), self.assertRaisesRegex(ValueError, "bridge run"):
                self.checked_bridge(responses)
        responses, _, job, _ = self.response_sheet()
        job["steps"][0]["conclusion"] = "skipped"
        with self.assertRaisesRegex(ValueError, "Missing successful hosted qualification step"):
            self.checked_bridge(responses)
        responses, _, job, _ = self.response_sheet()
        job["run_attempt"] = 2
        with self.assertRaisesRegex(ValueError, "pinned hosted qualification job"):
            self.checked_bridge(responses)
        for key, value in (("name", "keep-it-cold-arm64-assembly-records"), ("damaged", True),
                           ("digest", "sha256:" + "0" * 64), ("expired", True)):
            responses, _, _, artifact = self.response_sheet()
            if key == "damaged":
                artifact["workflow_run"]["repository_id"] = 101
            else:
                artifact[key] = value
            with self.subTest(artifact=key), self.assertRaisesRegex(ValueError, "artifact.*provenance"):
                self.checked_bridge(responses)

    def test_legacy_single_host_proof_and_different_x64_job_are_not_qualified(self):
        values, run, arm, _ = self.response_sheet()
        route = f"actions/runs/{run['id']}/attempts/1/jobs"
        x64 = values[route]["jobs"][1]
        values[route] = {"total_count": 1, "jobs": [arm]}
        with self.assertRaisesRegex(ValueError, "missing from the approved attempt"):
            self.checked_bridge(values)
        values[route] = {"total_count": 2, "jobs": [arm, x64]}
        x64["conclusion"] = "failure"
        with self.assertRaisesRegex(ValueError, "qualification job"):
            self.checked_bridge(values)
        x64["conclusion"] = "success"
        run["run_attempt"] = 2
        with self.assertRaisesRegex(ValueError, "approved attempt"):
            self.checked_bridge(values)
        old_proof = {k: v for k, v in self.proof.items() if k not in ("x64JobId", "x64Runner", "runAttempt")}
        raw = encoded({**old_proof, "format": 1})
        with self.assertRaisesRegex(ValueError, "Unexpected hosted proof"):
            producer.check_final_proof(raw, {**self.approval, "finalProofSha256": producer.sha(raw)})

    def test_attempt_route_is_authenticated_and_optional_child_field_does_not_override_it(self):
        responses, _, job, artifact = self.response_sheet()
        job.pop("run_attempt")
        self.assertEqual(self.checked_bridge(responses), artifact["archive_download_url"])
        job["labels"] = ["self-hosted"]
        with self.assertRaisesRegex(ValueError, "pinned hosted qualification job"):
            self.checked_bridge(responses)
        job["labels"] = ["ubuntu-22.04-arm"]
        job["steps"] = [step for step in job["steps"] if step["name"] != "Record exact approved bridge artifact identity"]
        with self.assertRaisesRegex(ValueError, "Missing successful hosted qualification step"):
            self.checked_bridge(responses)

    def test_live_head_rechecked_after_assembly_and_failed_archive_never_authorized(self):
        out = self.root / "test-candidate"
        out.mkdir()
        (out / producer.MEMBER).write_bytes(self.body)
        tip = {"ref": producer.MAIN, "object": {"type": "commit", "sha": self.head}}
        with self.fixture_review():
            producer.authorize_upload(out, self.approval, lambda *_a, **_k: tip)
            tip["object"]["sha"] = "0" * 40
            with self.assertRaisesRegex(ValueError, "main head has moved"):
                producer.authorize_upload(out, self.approval, lambda *_a, **_k: tip)
            (out / producer.MEMBER).write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "do not match reviewed|do not match the reviewed"):
                producer.authorize_upload(out, self.approval, lambda *_a, **_k: self.fail("api call before verification"))

    def test_error_messages_do_not_report_signed_redirect_or_storage_details(self):
        secret_path = "https://some.blob.core.windows.net/unsafe?signature=TESTONLY"
        errors = [OSError(secret_path), ValueError(secret_path), producer.BadZipFile(secret_path)]
        for error in errors:
            with self.subTest(kind=type(error)), patch.object(producer, "main", side_effect=error):
                with self.assertRaises(SystemExit) as stopped:
                    producer.entrypoint()
                self.assertEqual(stopped.exception.code, "ARM64 candidate verification failed; no candidate was uploaded.")
                self.assertNotIn(secret_path, stopped.exception.code)

    def test_intake_does_not_forward_github_token_or_leave_failed_materials(self):
        path = self.root / "new.zip"

        class FakeResponse(io.BytesIO):
            status = 200
        safe = "https://test.actions.githubusercontent.com/blob"
        endpoint = producer.release.API + "actions/artifacts/1003/zip"
        payload = self.intake.read_bytes()
        with patch.object(producer, "verify_bridge_workflow"), \
                patch.object(producer, "check_bridge", return_value=endpoint), \
                patch.object(producer.release, "signed_location", return_value=safe), \
                patch.object(producer.release, "request", side_effect=[FakeResponse(b""), FakeResponse(payload)]) as request:
            producer.fetch_intake(self.approval, path)
            self.assertEqual(request.call_args_list[0].args, (endpoint,))
            self.assertEqual(request.call_args_list[0].kwargs, {"auth": True})
            self.assertEqual(request.call_args_list[1].args, (safe,))
            self.assertEqual(request.call_args_list[1].kwargs, {})
        self.assertEqual(path.read_bytes(), payload)
        failed = self.root / "failed.zip"
        with patch.object(producer, "verify_bridge_workflow"), \
                patch.object(producer, "check_bridge", side_effect=ValueError("bridge not ready")), \
                patch.object(producer.release, "request") as request:
            with self.assertRaisesRegex(ValueError, "bridge not ready"):
                producer.fetch_intake(self.approval, failed)
            request.assert_not_called()
        self.assertFalse(failed.exists())

    def test_bridge_workflow_must_exist_at_and_match_the_pinned_main_commit(self):
        name = self.head + ":" + producer.BRIDGE
        oid = producer.candidate.base_recipes
        with patch.object(oid, "oid", return_value=self.bridge["workflowGitBlob"]) as resolved:
            producer.verify_bridge_workflow(self.approval)
            resolved.assert_called_once_with(producer.ROOT, name)
        with patch.object(oid, "oid", return_value="0" * 40), self.assertRaisesRegex(ValueError, "Git blob"):
            producer.verify_bridge_workflow(self.approval)
        with patch.object(oid, "oid", side_effect=subprocess.CalledProcessError(128, "git")), \
                self.assertRaisesRegex(ValueError, "workflow is unavailable"):
            producer.verify_bridge_workflow(self.approval)

    def test_protected_zip_and_both_independent_reviews_are_indispensable(self):
        output = self.root / "must-not-exist"
        original = self.intake.read_bytes()
        with self.fixture_review(), patch.object(producer.candidate, "build") as build:
            self.intake.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
            with self.assertRaisesRegex(ValueError, "reviewed receipt"):
                producer.produce(self.intake, self.approval, output)
            self.intake.write_bytes(original)
            wrong_recipe = {**self.approval, "baseRecipeReviewSha256": "0" * 64}
            with self.assertRaisesRegex(ValueError, "source/base recipe review"):
                producer.produce(self.intake, wrong_recipe, output)
            missing = {**self.approval, "expected": {**self.expected, "reviewSha256": "0" * 64}}
            with self.assertRaisesRegex(ValueError, "review or hosted proof digest"):
                producer.produce(self.intake, missing, output)
            build.assert_not_called()
        self.assertFalse(output.exists())

    def test_hosted_proof_binds_exact_candidate_not_just_boot_or_a_review_hash(self):
        producer.check_final_proof(encoded(self.proof), self.approval)
        for change in (
            {"checks": ["initial-boot"]}, {"packagerTree": "0" * 40}, {"releaseReady": True},
            {"candidate": {**self.expected, "sha256": "0" * 64}},
            {"jobId": 10001},
            {"x64JobId": 10001},
            {"x64Runner": "self-hosted"},
            {"runAttempt": 2},
            {"format": 1},
        ):
            raw = encoded({**self.proof, **change})
            # Test crossing a new receipt with the pinned final bytes, not just
            # the outer SHA check.
            updated = {**self.approval, "finalProofSha256": producer.sha(raw)}
            with self.subTest(fields=change.keys()), self.assertRaisesRegex(ValueError, "not for the exact sealed"):
                producer.check_final_proof(raw, updated)

    def test_never_uploads_partial_materials_or_extracts_extra_private_paths(self):
        missing = self.root / "missing"
        with self.fixture_review(), patch.object(producer.candidate, "build") as build:
            self.write_intake(decline=["inputs/runtime/test-only.txt"])
            with self.assertRaisesRegex(ValueError, "missing reviewed entries"):
                producer.produce(self.intake, self.approval, missing)
            link = ZipInfo("inputs/runtime/token.txt")
            link.create_system, link.external_attr = 3, 0o120777 << 16
            for unexpected in ("notes.env", "inputs/runtime/token.txt", "inputs/../TEST-ONLY-secret", link):
                with self.subTest(unexpected=str(unexpected)):
                    self.write_intake(extra=[(unexpected, b"TEST ONLY do not expose")])
                    with self.assertRaisesRegex(ValueError, "ZIP member|extra files"):
                        producer.produce(self.intake, self.approval, missing)
                    self.assertFalse(missing.exists())
            build.assert_not_called()

    def test_output_is_only_exact_archive_and_extra_or_stale_receipt_fails(self):
        output = self.root / "candidate"
        with self.fixture_review(), patch.object(producer.candidate, "build", side_effect=self.fixture_build):
            receipt = producer.produce(self.intake, self.approval, output)
        self.assertEqual(receipt, {"expected": self.expected})
        self.assertEqual(list(output.iterdir()), [output / producer.MEMBER])
        self.assertEqual((output / producer.MEMBER).read_bytes(), self.body)
        dont_write = self.root / "failed"
        with self.fixture_review(), patch.object(producer.candidate, "build", side_effect=lambda *a: self.fixture_build(*a, extra=True)):
            with self.assertRaisesRegex(ValueError, "exactly one regular"):
                producer.produce(self.intake, self.approval, dont_write)
        with self.fixture_review(), patch.object(producer.candidate, "build", return_value={"expected": {}}):
            with self.assertRaisesRegex(ValueError, "differs from hosted proof"):
                producer.produce(self.intake, self.approval, dont_write)
        self.assertFalse(dont_write.exists())


if __name__ == "__main__":
    unittest.main()
