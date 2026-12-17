"""Offline workflow fixture tests. Never dispatch or retrieve a supplement."""

import importlib.util
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("qualification", HERE / "arm64-practice-qualified-workflow.py")
q = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(q)


def pin(data):
    return {"bytes": len(data), "sha256": q.bridge.sha(data)}


class WorkflowTest(unittest.TestCase):
    def setUp(self):
        self.identity = ("a" * 40, "b" * 40)
        self.plan = {
            "format": 1, "scope": "stage-independently-reviewed-arm64-public-raw",
            "redistribution": "independently-reviewed-public-actions-artifacts",
            "packagerCommit": self.identity[0], "packagerTree": self.identity[1],
            "expected": {"reviewSha256": "b" * 64},
            **{key: "c" * 64 for key in q.raw.HASH_FIELDS},
        }
        self.env = {
            "GITHUB_ACTIONS": "true", "CI": "true", "GITHUB_REPOSITORY": q.bridge.REPO,
            "GITHUB_REPOSITORY_ID": str(q.bridge.REPO_ID), "GITHUB_EVENT_NAME": "workflow_dispatch",
            "GITHUB_REF": q.bridge.MAIN, "GITHUB_REF_PROTECTED": "true", "GITHUB_SHA": self.identity[0],
            "GITHUB_WORKFLOW_SHA": self.identity[0], "GITHUB_WORKFLOW_REF": f"{q.bridge.REPO}/{q.WORKFLOW}@{q.bridge.MAIN}",
            "GITHUB_JOB": q.JOB, "RUNNER_OS": "Linux", "RUNNER_ARCH": "ARM64", "RUNNER_ENVIRONMENT": "github-hosted",
            "ARM64_RAW_QUALIFICATION_MAIN_SHA": self.identity[0], "ARM64_RAW_QUALIFICATION_MODE": "proof-only",
        }

    def test_protected_exact_default_off_guard(self):
        self.assertEqual(q.hosted(self.env), ("proof-only", self.identity[0]))
        self.assertEqual(q.hosted(self.env | {"ARM64_RAW_QUALIFICATION_MODE": "stage-reviewed"})[0], "stage-reviewed")
        for fields in ({"GITHUB_EVENT_NAME": "push"}, {"GITHUB_EVENT_NAME": "pull_request"},
                       {"GITHUB_REF": "refs/heads/test"}, {"GITHUB_REF_PROTECTED": "false"},
                       {"GITHUB_WORKFLOW_SHA": "c" * 40}, {"GITHUB_REPOSITORY": "another/repo"},
                       {"GITHUB_REPOSITORY_ID": "1"}, {"ARM64_RAW_QUALIFICATION_MAIN_SHA": ""},
                       {"RUNNER_ARCH": "X64"}, {"RUNNER_ENVIRONMENT": "self-hosted"}, {"ARM64_RAW_QUALIFICATION_MODE": "upload"}):
            with self.subTest(fields=fields), self.assertRaisesRegex(ValueError, "protected main ARM64"):
                q.hosted(self.env | fields)

    def test_workflow_static_manual_read_only_native_and_locked(self):
        source = (q.materials.ROOT / q.WORKFLOW).read_text()
        self.assertRegex(source, r"\non:\n  workflow_dispatch:\n")
        self.assertRegex(source, r"\n        type: boolean\n        default: false\n")
        self.assertIn("github.ref_protected && vars.ARM64_RAW_QUALIFICATION_MAIN_SHA == github.sha", source)
        self.assertIn("environment: keep-it-cold-arm64-raw-qualification", source)
        self.assertIn("runs-on: ubuntu-22.04-arm", source)
        self.assertIn("      contents: read\n", source)
        for absent in ("upload-artifact", "gh release", "contents: write", "id-token:", "actions: write",
                       "always()", "push:", "pull_request:", "pull_request_target:", "workflow_run:"):
            self.assertNotIn(absent, source)
        self.assertLess(source.index(".py preflight"), source.index(".py replay"))
        self.assertLess(source.index(".py replay"), source.index(".py finish-proof"))
        self.assertLess(source.index(".py replay"), source.index(".py finish-reviewed"))
        steps = source.split("    steps:\n", 1)[1].split("\n      - ")
        approval_steps = [step.split(".py ")[-1].strip() for step in steps if "secrets.ARM64_RAW_SUPPLEMENT_" in step]
        self.assertEqual(approval_steps, ["preflight", "finish-reviewed"])
        finish_proof = next(step for step in steps if ".py finish-proof" in step)
        finish_reviewed = next(step for step in steps if ".py finish-reviewed" in step)
        self.assertIn('if: "!inputs.stage_reviewed"', finish_proof)
        self.assertIn("if: inputs.stage_reviewed", finish_reviewed)
        lock = (q.materials.ROOT / ".github/workflows/actions.lock").read_text()
        entries = lock.split("    '" + q.WORKFLOW + "':\n")[1].split("\n    '.github", 1)[0]
        actions = set(re.findall(r"uses: ([\w/-]+@[a-f0-9]{40})", source))
        self.assertEqual(actions, set(re.findall(r"        - '([^']+)'", entries)))
        self.assertEqual(len(actions), 3)
        uses_checkout = source.count("uses: actions/checkout")
        self.assertEqual(source.count("persist-credentials: false"), uses_checkout)
        for commit, _ in q.CHECKOUTS.values():
            self.assertIn("ref: " + commit, source)

    def test_historical_metadata_is_not_executed_and_hashes_bind_every_body(self):
        names = ("Prepare fixture", "Native fixture", "Browser fixture", "Measure fixture")
        chunks = [f"echo step{i}\n\n".encode() for i, _ in enumerate(names)]
        data = b"on: push\nsteps:\n" + b"".join(
            f"      - name: {name}\n        run: |\n          echo step{i}\n\n".encode()
            for i, name in enumerate(names)
        ) + b"      - name: Retain non-qualification data\n        run: |\n          echo NOT-EXECUTED\n"
        body_pins = {name: q.bridge.sha(body) for name, body in zip(names, chunks)}
        with patch.object(q, "RECIPE_PIN", pin(data)), patch.object(q, "BODIES", body_pins):
            self.assertEqual(list(q.recipe_bodies(data).values()), chunks)
            with self.assertRaisesRegex(ValueError, "workflow changed"):
                q.recipe_bodies(data.replace(b"NOT-EXECUTED", b"ALTERED"))
        altered = data.replace(b"step2", b"other")
        with patch.object(q, "RECIPE_PIN", pin(altered)), patch.object(q, "BODIES", body_pins):
            with self.assertRaisesRegex(ValueError, "script bytes changed"):
                q.recipe_bodies(altered)
        with self.assertRaisesRegex(ValueError, "workflow changed"):
            q.recipe_bodies(b"fake qualification")

    def test_bootstrap_approval_uses_independent_pin_and_no_origin_override(self):
        doc = {"format": 1, "scope": "reviewed-arm64-qualification-supplement-only",
               "rawApproval": self.plan, "supplement": {"bytes": 99, "sha256": "d" * 64}}
        data = q.bridge.encoded(doc)
        transport, detached, plan = q.bootstrap_approval(data, q.bridge.sha(data), self.identity)
        self.assertEqual(transport, doc["supplement"])
        self.assertEqual(plan, self.plan)
        self.assertEqual(q.bridge.parsed(detached), plan)
        self.assertEqual(q.supplement_url(transport["sha256"]).count(transport["sha256"]), 2)
        with self.assertRaisesRegex(ValueError, "independently pinned"):
            q.bootstrap_approval(data, "e" * 64, self.identity)
        with self.assertRaisesRegex(ValueError, "another packager"):
            q.bootstrap_approval(data, q.bridge.sha(data), ("e" * 40, "f" * 40))
        extra = q.bridge.encoded(doc | {"url": "https://fixture.invalid/v"})
        with self.assertRaisesRegex(ValueError, "Unexpected"):
            q.bootstrap_approval(extra, q.bridge.sha(extra), self.identity)

    def test_post_replay_rejects_paired_scratch_approval(self):
        def original(plan):
            return {"format": 1, "scope": "reviewed-arm64-qualification-supplement-only",
                    "rawApproval": plan, "supplement": {"bytes": 12, "sha256": "d" * 64}}

        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            intake = work / "cold-reviewed-supplement"
            reviewed = intake / "reviewed"
            reviewed.mkdir(parents=True)
            protected = q.bridge.encoded(original(self.plan))
            env = {q.APPROVAL_BODY_ENV: protected.decode(), q.APPROVAL_PIN_ENV: q.bridge.sha(protected)}
            alternate = self.plan | {"expected": {"reviewSha256": "e" * 64}}
            forged = q.bridge.encoded(alternate)
            forged_body, forged_pin = (intake / n for n in ("approval.json", "approval.sha256"))
            forged_body.write_bytes(forged)
            forged_pin.write_text(q.bridge.sha(forged) + "\n")
            base, measured = work / "qa", work / "measured"
            with patch.object(q.raw, "stage") as stage, patch.object(q, "fetch_supplement") as fetch:
                with self.assertRaisesRegex(ValueError, "Stale supplemental data is not trusted"):
                    q.stage_reviewed(work, base, measured, self.identity, env)
                stage.assert_not_called()
                fetch.assert_not_called()
            forged_body.unlink()
            forged_pin.unlink()
            reviewed.rmdir()
            intake.rmdir()

            def fetch_fresh(asset, plan, folder):
                self.assertEqual(asset, original(self.plan)["supplement"])
                self.assertEqual(plan, self.plan)
                out = folder / "reviewed"
                out.mkdir()
                return out

            def check_stage(qa, source, reviewed_dir, approval, digest, output):
                self.assertEqual((qa, source), (base, measured))
                self.assertEqual(reviewed_dir, approval.parent / "reviewed")
                self.assertNotEqual(reviewed_dir, reviewed)
                self.assertEqual(output, work / "keep-it-cold-arm64-raw")
                self.assertEqual(approval.read_bytes(), q.bridge.encoded(self.plan))
                self.assertEqual(digest, q.bridge.sha(q.bridge.encoded(self.plan)))
                self.assertNotEqual(approval.parent, intake)
                return {"stage": "fixture"}

            with patch.object(q.raw, "stage", side_effect=check_stage) as stage, \
                    patch.object(q, "fetch_supplement", side_effect=fetch_fresh):
                result = q.stage_reviewed(work, base, measured, self.identity, env)
                self.assertEqual(result, {"stage": "fixture"})
                stage.assert_called_once()
                self.assertFalse(stage.call_args.args[3].exists())
            forged_env = env | {q.APPROVAL_BODY_ENV: q.bridge.encoded(original(alternate)).decode()}
            with patch.object(q.raw, "stage") as stage:
                for _env in (forged_env, {}):
                    with self.subTest(external_approval=bool(_env)), self.assertRaisesRegex(ValueError, "independently pinned"):
                        q.stage_reviewed(work, base, measured, self.identity, _env)
                stage.assert_not_called()

    def test_browser_replay_rejects_protected_approval_and_proof_needs_none(self):
        identity = self.identity
        work, scratch = Path("/fixture/only-checkouts"), Path("/fixture/only-scratch")
        for mode in ("proof-only", "stage-reviewed"):
            with self.subTest(mode=mode), patch.dict(os.environ, {q.APPROVAL_BODY_ENV: "TEST ONLY"}, clear=True), \
                    patch.object(q, "context", return_value=(mode, identity, work, scratch)), \
                    patch.object(sys, "argv", [__file__, "replay"]), patch.object(q, "replay") as replay:
                with self.assertRaisesRegex(ValueError, "approval does not belong"):
                    q.main()
                replay.assert_not_called()
        with patch.dict(os.environ, {}, clear=True), \
                patch.object(q, "context", return_value=("proof-only", identity, work, scratch)), \
                patch.object(sys, "argv", [__file__, "finish-proof"]), \
                patch.object(q, "evidence", return_value=(scratch, scratch / "fixture-evidence", {"fixture": 1})), \
                patch.object(q, "observe") as observe, patch.object(q, "protected_approval") as protected:
            q.main()
            observe.assert_called_once_with(scratch, {"fixture": 1})
            protected.assert_not_called()

    def test_known_records_never_become_supplement_or_match_full_package(self):
        def make(path, entries):
            with ZipFile(path, "w") as zip:
                for name, body in entries.items():
                    zip.writestr(name, body)
            return pin(path.read_bytes())

        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory)
            records = make(home / "records.zip", {"guest/after-dpkg.tsv": b"TEST ONLY records"})
            with self.assertRaisesRegex(ValueError, "Unexpected reviewed supplement"):
                q.read_supplement(home / "records.zip", records, home, self.plan)
            rows = {name: ("TEST ONLY " + name).encode() for name in q.SUPPLEMENT_REQUIRED}
            package = home / "fixture.zip"
            good = make(package, rows)
            bom = {"files": {name.replace("runtime-overlay/", "runtime/", 1): pin(raw)
                            for name, raw in rows.items() if name not in {"review.json", q.bridge.TOOLS}}}
            with patch.object(q.materials, "verified_review", return_value=(bom, 1)), \
                    patch.object(q.bridge, "validate_tools"), \
                    patch.object(q.materials, "verify_remaining") as verify:
                target = q.read_supplement(package, good, home, self.plan)
                self.assertEqual({f.relative_to(target).as_posix() for f in target.rglob("*") if f.is_file()}, rows.keys())
                verify.assert_called_once()
            bad = make(package, rows | {"inputs/disk/unreviewed": b"no"})
            with self.assertRaisesRegex(ValueError, "Unexpected reviewed supplement"):
                q.read_supplement(package, bad, home, self.plan)

    def test_existing_files_without_completion_marker_are_not_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaisesRegex(ValueError, "Missing or inaccessible raw source: native replay completion"):
                q.evidence(Path(directory))

    def test_import_only_exact_origin_from_separate_shallow_checkout(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            originals, product, packager = (workspace / folder for folder in ("original", "product", "packager"))
            for path in (originals, packager):
                path.mkdir()
            env = {"PATH": os.environ["PATH"], "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"}

            def git(repository, *args):
                return subprocess.check_output(["git", "-C", str(repository), "-c", "user.name=TEST ONLY",
                    "-c", "user.email=fixture@example.invalid", *args], env=env).decode().strip()

            for path in (originals, packager):
                git(path, "init", "-q")
                git(path, "commit", "--allow-empty", "-qm", "TEST ONLY independently created history")
            (originals / "fixture").write_text("TEST ONLY")
            git(originals, "add", "fixture")
            git(originals, "commit", "-qm", "TEST ONLY product snapshot")
            git(workspace, "clone", "-q", "--depth=1", originals.as_uri(), str(product))
            origin = git(product, "rev-parse", "HEAD"), git(product, "rev-parse", "HEAD^{tree}")
            packager_before = git(packager, "rev-parse", "HEAD"), git(packager, "rev-parse", "HEAD^{tree}")
            with patch.object(q.materials, "ROOT", packager), patch.object(q.materials, "PRODUCT", origin):
                q.import_product_origin(workspace)
                self.assertEqual(git(packager, "rev-parse", origin[0] + "^{tree}"), origin[1])
                self.assertEqual(q.raw.candidate.base_recipes.clean_checkout(packager), packager_before)
            self.assertFalse((packager / ".git/FETCH_HEAD").exists())

    def test_missing_review_fails_before_replay_or_network(self):
        with patch.object(q.release, "request") as fetch:
            get = unittest.mock.Mock()
            with self.assertRaisesRegex(ValueError, "independently pinned"):
                q.preflight_supplement(self.identity, {}, get=get)
            fetch.assert_not_called()
            get.assert_not_called()

    def test_review_preflight_only_inspects_exact_hashed_asset_metadata(self):
        asset_pin = {"bytes": 100, "sha256": "d" * 64}
        ready = {"format": 1, "scope": "reviewed-arm64-qualification-supplement-only",
                 "rawApproval": self.plan, "supplement": asset_pin}
        body = q.bridge.encoded(ready)
        env = {q.APPROVAL_BODY_ENV: body.decode(), q.APPROVAL_PIN_ENV: q.bridge.sha(body)}
        tag = "keep-it-cold-review-supplement-" + asset_pin["sha256"]
        asset = {"name": tag + ".zip", "state": "uploaded", "size": asset_pin["bytes"],
                 "digest": "sha256:" + asset_pin["sha256"],
                 "browser_download_url": q.supplement_url(asset_pin["sha256"])}
        release = {"tag_name": tag, "draft": False, "assets": [asset]}
        get = unittest.mock.Mock(return_value=release)
        with patch.object(q, "fetch_supplement") as fetch:
            q.preflight_supplement(self.identity, env, get=get)
            get.assert_called_once_with("releases/tags/" + tag, allow_absent=True)
            fetch.assert_not_called()
        for row in (None, release | {"draft": True}, release | {"assets": [asset | {"size": 101}]},
                    release | {"assets": [asset | {"digest": "sha256:" + "e" * 64}]}):
            with self.subTest(row=row), self.assertRaises(ValueError):
                q.preflight_supplement(self.identity, env, get=lambda *_a, **_k: row)

    def test_final_disk_verification_rejects_matching_chunks_in_wrong_order(self):
        with tempfile.TemporaryDirectory() as directory:
            game = Path(directory)
            parts = game / "arm64-parts"
            parts.mkdir()
            # Two full chunks allow order tampering while all per-part length
            # and content-address checks still pass.
            first, second = b"a" * q.raw.PAYLOAD_PART, b"b" * q.raw.PAYLOAD_PART
            names = [q.bridge.sha(item) for item in (first, second)]
            for name, data in zip(names, (first, second)):
                (parts / (name + ".part")).write_bytes(data)
            manifest = game / "arm64-disk-manifest.json"
            disk_pin = pin(first + second)

            def write_manifest(order):
                manifest.write_bytes(q.bridge.encoded({"byteLength": disk_pin["bytes"], "hashes": order}))
            with patch.object(q.raw, "DISK", disk_pin):
                write_manifest(names)
                self.assertEqual(len(q.disk_fingerprints(game)), 3)
                write_manifest(list(reversed(names)))
                with self.assertRaisesRegex(ValueError, "Ordered qualified disk changed"):
                    q.disk_fingerprints(game)
                write_manifest(names)
                (parts / (names[0] + ".part")).write_bytes(b"x" + first[1:])
                with self.assertRaisesRegex(ValueError, "disk part content changed"):
                    q.disk_fingerprints(game)

    def test_actual_debian_notice_is_hashed_before_same_run_result(self):
        with tempfile.TemporaryDirectory() as directory:
            scratch = Path(directory)
            (scratch / "cold-arm64-native-proof-complete").write_text(q.RECIPE_BLOB + "\n")
            (scratch / "cold-arm64-source-only.test").mkdir()
            base = scratch / "cold-stock"
            runtime = base / "site/keep-it-cold/practice/arm64-e2e-proof"
            runtime.mkdir(parents=True)
            (base / "debian-qa").mkdir()
            dpkg = b"TEST ONLY package table"
            (base / "debian-qa/after-1.tsv").write_bytes(dpkg)
            (runtime / "DEBIAN-AWSCLI-NOTICE.txt").write_bytes(b"TEST ONLY changed notice")
            with patch.object(q.raw, "DPKG", pin(dpkg)), patch.object(q.raw, "verify_runtime_payload"):
                with self.assertRaisesRegex(ValueError, "notice differs"):
                    q.evidence(scratch)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--validate-historical-recipe":
        bodies = q.recipe_bodies(Path(sys.argv[2]).read_bytes())
        for body in bodies.values():
            subprocess.run(["bash", "-n"], input=body, check=True)
        print("The four exact historical scripts match both SHA-256 pins and Bash syntax. None executed.")
        sys.argv[1:] = []
    unittest.main(verbosity=2)
