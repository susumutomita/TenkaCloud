"""Offline TEST-ONLY contracts. Never qualifies or uploads a browser candidate."""

import gzip
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo

spec = importlib.util.spec_from_file_location("bridge", Path(__file__).with_name("arm64-practice-bridge.py"))
b = importlib.util.module_from_spec(spec)
spec.loader.exec_module(b)
H = "a" * 40
T = "b" * 40
D = "c" * 64
B = "d" * 40
APK = b"TEST-ONLY arbitrary small gzip transport stand-in; not a candidate"


def d(raw):
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def fixture_lock():
    root = {"name": "private-ci-tool-install", "version": "0.0.0", "dependencies": b.TOOLS_DEPENDENCIES}
    packages = {"": root}
    for name, version in b.TOOLS_DEPENDENCIES.items():
        packages["node_modules/" + name] = {"version": version, "integrity": "sha512-" + "a" * 86 + "==",
                                            "resolved": f"https://registry.npmjs.org/{name}/-/{name}-{version}.tgz"}
    return {"name": root["name"], "lockfileVersion": 3, "requires": True, "packages": packages}


def plan(lock, review):
    return {"format": 1, "scope": "sealed-arm64-public-materials-only",
            "redistribution": "independently-reviewed-public-actions-artifacts",
            "packagerCommit": H, "packagerTree": T, "baseRecipeReviewSha256": D,
            "toolsLockSha256": d(lock)["sha256"], "chromiumTreeSha256": D, "chromiumX64TreeSha256": "e" * 64,
            "expected": {**d(APK), "reviewSha256": d(review)["sha256"], "manifestSha256": D},
            "material": {"bytes": 1, "sha256": D, "runId": 71, "runAttempt": 1, "jobId": 72, "artifactId": 73,
                         "workflowGitBlob": B}}


def event():
    return {"GITHUB_ACTIONS": "true", "GITHUB_REPOSITORY": b.REPO, "GITHUB_REPOSITORY_ID": str(b.REPO_ID),
            "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_REF": b.MAIN, "GITHUB_REF_PROTECTED": "true",
            "GITHUB_JOB": b.JOB, "GITHUB_WORKFLOW_REF": f"{b.REPO}/{b.BRIDGE}@{b.MAIN}",
            "RUNNER_OS": "Linux", "RUNNER_ARCH": "ARM64", "GITHUB_SHA": H, "GITHUB_WORKFLOW_SHA": H,
            "ARM64_CANDIDATE_INPUTS_MAIN_SHA": H, "GITHUB_RUN_ID": "81", "GITHUB_RUN_ATTEMPT": "2"}


def transport(origin, anchor, attempt=1):
    return {"id": origin, "run_attempt": attempt, "repository": {"id": b.REPO_ID, "full_name": b.REPO},
            "head_repository": {"id": b.REPO_ID, "full_name": b.REPO}, "event": "workflow_dispatch",
            "head_branch": "main", "head_sha": H, "path": anchor, "status": "completed", "conclusion": "success"}


def job(origin, name, label, identifier, step):
    return {"id": identifier, "run_id": origin, "head_sha": H, "head_branch": "main", "name": name,
            "labels": [label], "runner_group_name": "GitHub Actions", "status": "completed", "conclusion": "success",
            "steps": [{"name": step, "status": "completed", "conclusion": "success"}]}


def artifact(origin, identifier, name, wanted):
    return {"id": identifier, "name": name, "expired": False, "size_in_bytes": wanted["bytes"],
            "digest": "sha256:" + wanted["sha256"], "archive_download_url": b.release.API + f"actions/artifacts/{identifier}/zip",
            "workflow_run": {"id": origin, "head_sha": H, "head_branch": "main",
                             "repository_id": b.REPO_ID, "head_repository_id": b.REPO_ID}}


class Bridge(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.work = Path(self.temp.name).resolve()
        self.lock = b.encoded(fixture_lock())
        self.review = b"{\"test-only\":true}\n"
        self.plan = plan(self.lock, self.review)

    def approve(self):
        raw = b.encoded(self.plan)
        return b.read_approval(raw, d(raw)["sha256"])

    def test_public_approval_is_exact_and_detached(self):
        self.assertEqual(self.approve(), self.plan)
        with self.assertRaisesRegex(ValueError, "detached"):
            b.read_approval(b.encoded(self.plan), D)
        self.plan["redistribution"] = "confidential"
        with self.assertRaisesRegex(ValueError, "cannot carry"):
            self.approve()

    def test_legacy_browser_lock_shape_and_duplicated_host_pins_are_refused(self):
        pin = self.plan.pop("chromiumX64TreeSha256")
        with self.assertRaisesRegex(ValueError, "approval fields"):
            self.approve()
        self.plan["chromiumX64TreeSha256"] = self.plan["chromiumTreeSha256"]
        with self.assertRaisesRegex(ValueError, "separately reviewed"):
            self.approve()
        self.plan["chromiumX64TreeSha256"] = pin
        self.assertEqual(self.approve(), self.plan)

    def test_later_phase_does_not_trust_plan_rehashed_from_browser_scratch(self):
        work = self.work / "proof-work"
        work.mkdir()
        raw = json.dumps(self.plan, indent=2).encode() + bytes([10])
        pin = d(raw)["sha256"]
        b.store_anchor(work, raw, {"jobId": 9})
        anchor = b.approval_anchor(work)
        self.addCleanup(anchor.chmod, 0o700)
        self.assertFalse(anchor.is_relative_to(work))
        self.assertEqual(b.get_plan(work, pin), self.plan)
        changed = {**self.plan, "chroniumTreeSha256": "2"*64}
        (work / "plan.json").write_bytes(b.encoded(changed))
        self.assertEqual(b.get_plan(work, pin), self.plan)
        stored = anchor / "plan.json"
        stored.chmod(0o600)
        with self.assertRaisesRegex(ValueError, "read-only"):
            b.get_plan(work, pin)
        stored.write_bytes(b.encoded({**self.plan, "chromiumTreeSha256": "2"*64}))
        stored.chmod(0o400)
        with self.assertRaisesRegex(ValueError, "detached"):
            b.get_plan(work, pin)

    def test_no_fork_or_ordinary_ci_can_qualify(self):
        self.assertEqual(b.hosted(event(), self.plan), (81, 2))
        for field, value in {"GITHUB_REPOSITORY_ID": "1", "GITHUB_EVENT_NAME": "push", "GITHUB_REF_PROTECTED": "false",
                             "GITHUB_WORKFLOW_SHA": B, "ARM64_CANDIDATE_INPUTS_MAIN_SHA": "", "RUNNER_ARCH": "X64"}.items():
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "protected main"):
                b.hosted({**event(), field: value}, self.plan)

    def test_x64_capability_is_limited_to_the_explicit_linux_job(self):
        x64 = {**event(), "RUNNER_ARCH": "X64", "GITHUB_JOB": b.X64_JOB}
        self.assertEqual(b.hosted(x64, self.plan), (81, 2))
        for change in ({"RUNNER_ARCH": "ARM64"}, {"RUNNER_OS": "macOS"}, {"GITHUB_JOB": "other"}):
            with self.subTest(change=change), self.assertRaisesRegex(ValueError, "protected main"):
                b.hosted({**x64, **change}, self.plan)

    def test_stale_main_is_not_an_approved_attempt(self):
        original = lambda *_a, **_k: {"ref": b.MAIN, "object": {"type": "commit", "sha": B}}
        with patch.object(b.candidate, "packager_identity", return_value=(H, T)):
            with self.assertRaisesRegex(ValueError, "not for the current main"):
                b.verify_head(self.plan, original)

    def test_preceding_artifact_has_narrow_repository_and_immutable_attempt(self):
        run = transport(71, b.MATERIAL_WORKFLOW)
        row = job(71, b.MATERIAL_JOB, "ubuntu-24.04", 72, b.MATERIAL_UPLOAD)
        art = artifact(71, 73, b.MATERIAL_ARTIFACT, self.plan["material"])
        records = {"actions/runs/71": run, "actions/runs/71/attempts/1/jobs": {"total_count": 1, "jobs": [row]},
                   "actions/artifacts/73": art}

        def get(route, *, auth):
            self.assertTrue(auth)
            return records[route]

        with patch.object(b.candidate.base_recipes, "oid", return_value=B):
            self.assertEqual(b.verify_material_origin(self.plan, get), art["archive_download_url"])
            row["run_attempt"] = 2
            with self.assertRaisesRegex(ValueError, "runner and attempt"):
                b.verify_material_origin(self.plan, get)
            row["run_attempt"] = 1
            row["labels"] = ["self-hosted"]
            with self.assertRaisesRegex(ValueError, "runner and attempt"):
                b.verify_material_origin(self.plan, get)
            row["labels"] = ["ubuntu-24.04"]
            art["workflow_run"]["head_repository_id"] = 1
            with self.assertRaisesRegex(ValueError, "reviewed public transport"):
                b.verify_material_origin(self.plan, get)
        with patch.object(b.candidate.base_recipes, "oid", return_value=H):
            with self.assertRaisesRegex(ValueError, "reviewed Git blob"):
                b.verify_material_origin(self.plan, get)

    def test_lock_requires_registry_and_sha512(self):
        b.validate_tools(self.lock, self.plan["toolsLockSha256"])
        for field, value in (("resolved", "https://other.invalid/p"), ("integrity", "sha1-AA=="), ("link", True)):
            lock = fixture_lock()
            lock["packages"]["node_modules/playwright"][field] = value
            raw = b.encoded(lock)
            with self.subTest(field=field), self.assertRaises(ValueError):
                b.validate_tools(raw, d(raw)["sha256"])

    def transport_zip(self, name, extra=False, link=False):
        path = self.work / name
        with ZipFile(path, "w") as archive:
            entry = ZipInfo(b.MEMBER)
            if link:
                entry.create_system = 3
                entry.external_attr = (stat.S_IFLNK | 0o777) << 16
            archive.writestr(entry, APK)
            archive.writestr(b.REVIEW, self.review)
            archive.writestr(b.TOOLS, self.lock)
            if extra:
                archive.writestr("unreviewed.txt", b"not reviewed")
        return path

    def test_only_exact_transport_entries_are_ever_extracted(self):
        with patch.object(b.candidate, "review", return_value=(self.plan, 1)):
            for name, extra, link in (("ex.zip", True, False), ("link.zip", False, True), ("ok.zip", False, False)):
                archive = self.transport_zip(name, extra=extra, link=link)
                self.plan["material"].update(d(archive.read_bytes()))
                if extra or link:
                    with self.assertRaises(ValueError):
                        b.material_zip(archive, self.plan, self.work)
                    self.assertFalse((self.work / b.MEMBER).exists())
                else:
                    b.material_zip(archive, self.plan, self.work)
                    self.assertEqual((self.work / b.MEMBER).read_bytes(), APK)
                    self.assertEqual((self.work / b.REVIEW).read_bytes(), self.review)
                    self.assertEqual((self.work / b.TOOLS).read_bytes(), self.lock)

    def test_transport_cannot_fall_back_to_a_different_hash(self):
        archive = self.transport_zip("unapproved.zip")
        self.plan["material"]["bytes"] = archive.stat().st_size
        with self.assertRaisesRegex(ValueError, "do not match"):
            b.material_zip(archive, self.plan, self.work)
        self.assertFalse((self.work / b.MEMBER).exists())

    def test_success_receipt_is_mandatory_and_only_reviewed_bytes_are_retained(self):
        identity = {"runId": 81, "runAttempt": 2, "jobId": 82, "workflowGitBlob": B}
        (self.work / b.MEMBER).write_bytes(APK)
        (self.work / b.REVIEW).write_bytes(self.review)
        (self.work / "browser-pass.json").write_bytes(b.encoded({"candidate": self.plan["expected"], "checks": []}))
        with self.assertRaisesRegex(ValueError, "Missing same-archive"):
            b.retain(self.work, self.plan, identity, 84)
        self.assertFalse((self.work / "reviewed").exists())
        (self.work / "browser-pass.json").write_bytes(b.encoded({
            **b.browser_receipt(self.plan), "hostArch": "aarch64", "guestArch": "aarch64",
        }))
        runtime, data, source, src_bytes = "runtime/a.txt", b"test runtime", "sources/test-src", b"test source"
        cold = self.work / "cold"
        (cold / "runtime").mkdir(parents=True)
        (cold / runtime).write_bytes(data)
        (cold / "sources").mkdir()
        with gzip.open(cold / "sources/source.part-000", "wb") as gz, \
                tarfile.open(mode="w|", format=tarfile.USTAR_FORMAT, fileobj=gz) as tar:
            b.candidate.add(tar, b.REVIEW, len(self.review), io.BytesIO(self.review))
            b.candidate.add(tar, "test-src", len(src_bytes), io.BytesIO(src_bytes))
        (cold / "sources/manifest.json").write_bytes(b.encoded({"parts": [{"file": "source.part-000"}]}))
        with patch.object(b.candidate, "review", return_value=({"files": {runtime: d(data), source: d(src_bytes)}}, 1)):
            b.retain(self.work, self.plan, identity, 84)
        out = self.work / "reviewed"
        self.assertEqual({p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_file()},
                         {b.REVIEW, "final-candidate-proof.json", "inputs/" + runtime, "inputs/" + source})
        proof = b.small_json(out / "final-candidate-proof.json")
        self.assertIs(proof["releaseReady"], False)
        self.assertEqual(proof["checks"], b.CHECKS)
        self.assertEqual(proof["candidate"], self.plan["expected"])
        self.assertEqual((proof["format"], proof["runAttempt"], proof["jobId"], proof["x64JobId"]), (2, 2, 82, 84))

    def test_read_only_x64_lane_binds_same_candidate_and_attempt(self):
        x64 = {"runId": 81, "runAttempt": 2, "jobId": 84, "workflowGitBlob": B}
        arm64 = {**x64, "jobId": 82}
        (self.work / b.MEMBER).write_bytes(APK)
        proof = self.work / "browser-pass.json"
        output = self.work / "test-job-output"
        env = {"GITHUB_JOB": b.X64_JOB, "GITHUB_OUTPUT": str(output)}
        for host, guest in (("aarch64", "aarch64"), ("x86_64", "x86_64")):
            proof.write_bytes(b.encoded({**b.browser_receipt(self.plan), "hostArch": host, "guestArch": guest}))
            with self.assertRaisesRegex(ValueError, "Missing same-archive"):
                b.x64_pass(self.work, self.plan, x64, env)
            self.assertFalse(output.exists())
        proof.write_bytes(b.encoded({**b.browser_receipt(self.plan), "hostArch": "x86_64", "guestArch": "aarch64"}))
        with self.assertRaisesRegex(ValueError, "read-only x86-64"):
            b.x64_pass(self.work, self.plan, x64, {**env, "GITHUB_JOB": b.JOB})
        b.x64_pass(self.work, self.plan, x64, env)
        self.assertEqual(output.read_text().splitlines(), [f"binding={b.x64_binding(self.plan, x64)}", "job-id=84"])
        bridge = {"ARM64_X64_JOB_ID": "84", "ARM64_X64_BINDING": b.x64_binding(self.plan, x64)}
        self.assertEqual(b.bound_x64_job(self.plan, arm64, bridge), 84)
        for env in ({}, {**bridge, "ARM64_X64_JOB_ID": "82"}, {**bridge, "ARM64_X64_BINDING": D}):
            with self.assertRaisesRegex(ValueError, "same-attempt"):
                b.bound_x64_job(self.plan, arm64, env)
        with self.assertRaisesRegex(ValueError, "same-attempt"):
            b.bound_x64_job(self.plan, {**arm64, "runAttempt": 3}, bridge)
        different = {**self.plan, "expected": {**self.plan["expected"], "manifestSha256": "f" * 64}}
        with self.assertRaisesRegex(ValueError, "same-attempt"):
            b.bound_x64_job(different, arm64, bridge)
        (self.work / b.MEMBER).write_bytes(APK[:-1] + b"X")
        with self.assertRaisesRegex(ValueError, "match"):
            b.x64_pass(self.work, self.plan, x64, {"GITHUB_JOB": b.X64_JOB, "GITHUB_OUTPUT": str(output)})

    def test_x64_origin_requires_exact_completed_sibling_and_named_step(self):
        identity = {"runId": 81, "runAttempt": 2, "jobId": 82, "workflowGitBlob": B}
        row = job(81, b.X64_JOB_NAME, b.X64_RUNNER, 84, b.X64_STEP)
        row["run_attempt"] = 2

        def get(route, *, auth):
            self.assertTrue(auth)
            self.assertEqual(route, "actions/runs/81/attempts/2/jobs")
            return {"total_count": 1, "jobs": [row]}

        b.verify_x64_origin(self.plan, identity, 84, get)
        for change in ({"run_attempt": 1}, {"labels": [b.RUNNER]}, {"conclusion": "failure"},
                       {"steps": []}, {"id": 99}):
            original = dict(row)
            row.update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                b.verify_x64_origin(self.plan, identity, 84, get)
            row.clear()
            row.update(original)

    def test_pre_upload_rehashes_all_public_files_and_rejects_extras_or_changed_proof(self):
        out = self.work / "reviewed"
        (out / "inputs/runtime").mkdir(parents=True)
        src = out / "inputs/runtime/file"
        src.write_bytes(b"test-only approved")
        identity = {"runId": 81, "runAttempt": 2, "jobId": 82, "workflowGitBlob": B}
        original = b.encoded(b.final_proof(self.plan, identity, 84))
        proof = out / "final-candidate-proof.json"
        proof.write_bytes(original)
        (out / b.REVIEW).write_bytes(self.review)
        bom = {**self.plan, "files": {"runtime/file": d(src.read_bytes())}}
        with patch.object(b.candidate, "review", return_value=(bom, 1)):
            b.verify_upload_set(out, self.plan, identity, 84)
            extra = out / "test-extra"
            extra.write_bytes(b"not reviewed")
            with self.assertRaisesRegex(ValueError, "Unexpected entry"):
                b.verify_upload_set(out, self.plan, identity, 84)
            extra.unlink()
            proof.write_bytes(original + b" ")
            with self.assertRaisesRegex(ValueError, "exact final hosted proof"):
                b.verify_upload_set(out, self.plan, identity, 84)
            proof.write_bytes(original)
            src.write_bytes(b"test-only changed!")
            with self.assertRaisesRegex(ValueError, "do not match"):
                b.verify_upload_set(out, self.plan, identity, 84)

    def test_post_upload_failure_warns_that_public_artifact_may_already_exist(self):
        with patch.object(sys, "argv", ["bridge", "record-upload"]), \
                patch.object(b, "main", side_effect=OSError("https://example.invalid/signed?TEST-ONLY-token")):
            with self.assertRaises(SystemExit) as stopped:
                b.entrypoint()
            self.assertIn("may already exist", stopped.exception.code)
            self.assertIn("Do not approve", stopped.exception.code)
            self.assertNotIn("example.invalid", stopped.exception.code)

    def test_post_upload_records_only_id_digests_and_exact_origin(self):
        identity = {"runId": 81, "runAttempt": 2, "jobId": 82, "workflowGitBlob": B}
        staged = self.work / "reviewed"
        staged.mkdir()
        proof = b.encoded(b.final_proof(self.plan, identity, 84))
        (staged / "final-candidate-proof.json").write_bytes(proof)
        summary = self.work / "summary"
        env = {"EXACT_BRIDGE_ARTIFACT_ID": "83", "EXACT_BRIDGE_ARTIFACT_DIGEST": "sha256:" + D,
               "GITHUB_STEP_SUMMARY": str(summary)}
        row = artifact(81, 83, b.BRIDGE_ARTIFACT, {"bytes": 999, "sha256": D})
        b.record_upload(self.work, self.plan, identity, 84, env, lambda *_a, **_k: row)
        self.assertIn(d(proof)["sha256"], summary.read_text())
        self.assertIn('"x64JobId": 84', summary.read_text())
        self.assertIn(self.plan["expected"]["sha256"], summary.read_text())
        self.assertNotIn("https://", summary.read_text())
        row["workflow_run"]["id"] = 99
        with self.assertRaisesRegex(ValueError, "Upload provenance"):
            b.record_upload(self.work, self.plan, identity, 84, env, lambda *_a, **_k: row)

    def test_normal_ci_gates_cover_nested_bridge_and_both_workflows(self):
        repo = self.work / "selector-fixture"
        repo.mkdir()
        output = self.work / "test-only-output"
        git = ["git", "-C", str(repo), "-c", "user.name=TEST ONLY", "-c", "user.email=test@example.invalid"]
        env = {"GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1", "PATH": os.environ["PATH"],
               "GITHUB_REPOSITORY": b.REPO, "GITHUB_BASE_REF": "main", "GITHUB_OUTPUT": str(output)}
        script = b.ROOT / "scripts/release/arm64-practice-preflight.sh"
        subprocess.run([*git, "init", "-q"], check=True, env=env)
        subprocess.run([*git, "commit", "--allow-empty", "-qm", "TEST ONLY"], check=True, env=env)
        for name, ought in (
            ("scripts/release/arm64-practice-bridge/contract.test.mjs", True),
            ("scripts/release/arm64-practice-qualification/play.sh", True),
            (".github/workflows/arm64-practice-candidate-inputs.yml", True),
            (".github/workflows/arm64-practice-materials.yml", True),
            (".github/workflows/actions.lock", True),
            ("unrelated-test-only.txt", False),
        ):
            with self.subTest(path=name):
                base = subprocess.check_output([*git, "rev-parse", "HEAD"], env=env, text=True).strip()
                file = repo / name
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text("TEST ONLY")
                subprocess.run([*git, "add", name], check=True, env=env)
                subprocess.run([*git, "commit", "-qm", "TEST ONLY path"], check=True, env=env)
                output.unlink(missing_ok=True)
                subprocess.run(["bash", script, "pull_request", base], cwd=repo, env=env, check=True)
                self.assertEqual(output.read_text().splitlines() if output.exists() else [], ["tests=true"] if ought else [])

    def test_unchanged_default_fallback_and_proof_preparation_assert_exact_pins_and_steps(self):
        stamp = b.ROOT / "scripts/landing/stamp-pages-assets.sh"
        mirror = b.ROOT / "scripts/release/arm64-practice-bridge/fetch-fallback.sh"
        b.verify_fallback_recipe(stamp, mirror)
        changed = self.work / "changed.sh"
        actual = mirror.read_text()
        changed.write_text(actual.replace("readonly archive_bytes=", "readonly archive_bytes=9"))
        with self.assertRaisesRegex(ValueError, "same|ordinary Pages release pins"):
            b.verify_fallback_recipe(stamp, changed)
        changed.write_text(actual.replace("sha256sum --check", "true"))
        with self.assertRaisesRegex(ValueError, "match ordinary Pages preparation"):
            b.verify_fallback_recipe(stamp, changed)

    def test_chromium_tree_pins_actual_bytes_rejects_links(self):
        file = self.work / "chrome"
        file.write_bytes(b"test-only one")
        first = b.browser_tree(self.work)
        file.write_bytes(b"test-only two")
        self.assertNotEqual(first, b.browser_tree(self.work))
        os.symlink(file, self.work / "another")
        with self.assertRaisesRegex(ValueError, "Unexpected Chromium file"):
            b.browser_tree(self.work)


if __name__ == "__main__":
    unittest.main(verbosity=2)
