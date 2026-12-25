"""Offline adapter tests. These do not qualify actual runtime or public materials."""

from concurrent.futures import ThreadPoolExecutor
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
from threading import Barrier
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("stage", HERE / "stage-arm64-qualified-public-raw.py")
stage = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(stage)


class RawStagingTest(unittest.TestCase):
    def setUp(self):
        self.plan = {
            "format": 1, "scope": "stage-independently-reviewed-arm64-public-raw",
            "redistribution": "independently-reviewed-public-actions-artifacts",
            "packagerCommit": "a" * 40, "packagerTree": "b" * 40,
            **{name: "c" * 64 for name in stage.HASH_FIELDS},
            "expected": {"reviewSha256": "b" * 64},
        }

    def check_approval(self, plan=None):
        raw = stage.bridge.encoded(self.plan if plan is None else plan)
        return stage.approval(raw, stage.bridge.sha(raw))

    def test_approval_is_detached_and_exact_shape(self):
        self.assertEqual(self.check_approval(), self.plan)
        with self.assertRaisesRegex(ValueError, "independently pinned"):
            stage.approval(stage.bridge.encoded(self.plan), "0" * 64)
        for fields in ({"format": True}, {"scope": "same-runtime-only"},
                       {"transport": {}}, {"toolsLockSha256": "invalid"}):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                self.check_approval(self.plan | fields)

    def test_approval_rejects_duplicate_json(self):
        raw = b'{"format":1,"format":1}'
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            stage.approval(raw, stage.bridge.sha(raw))

    def test_source_routes_use_only_reviewed_overlay_and_true_runtime(self):
        qa, measured, reviewed = map(Path, ("/qa", "/measurement", "/reviewed"))
        runtime = qa / "site/keep-it-cold/practice/arm64-e2e-proof"
        rows = {
            "runtime/embedded-console.js": runtime / "embedded-console.js",
            "runtime/embedded-console.css": runtime / "embedded-console.css",
            "runtime/embedded-console.css.LEGAL.txt": reviewed / "runtime-overlay/embedded-console.css.LEGAL.txt",
            "runtime/CONSOLE-NOTICES.txt": reviewed / "runtime-overlay/CONSOLE-NOTICES.txt",
            "runtime/THIRD-PARTY-NOTICES.txt": reviewed / "runtime-overlay/THIRD-PARTY-NOTICES.txt",
            "runtime/bundle-digests.json": reviewed / "runtime-overlay/bundle-digests.json",
            "disk/arm64-disk-manifest.json": qa / "site/keep-it-cold/arm64-disk-manifest.json",
            f"disk/arm64-parts/{'a' * 64}.part": qa / f"site/keep-it-cold/arm64-parts/{'a' * 64}.part",
            "sources/external-inputs.tar": measured / "external-inputs.tar",
            "sources/guest-dpkg.tsv": qa / "debian-qa/after-1.tsv",
            "sources/build-recipes.tar.gz": reviewed / "sources/build-recipes.tar.gz",
            "sources/remaining-sources.tar.gz": reviewed / "sources/remaining-sources.tar.gz",
            "sources/README.md": reviewed / "sources/README.md",
        }
        for path, expected in rows.items():
            with self.subTest(path=path):
                self.assertEqual(stage.source_path(qa, measured, reviewed, path), expected)
        for omitted in tuple(stage.materials.PRINCIPALS) + ("disk/debian.erofs", "proof/record.json"):
            with self.subTest(omitted=omitted), self.assertRaises(ValueError):
                stage.source_path(qa, measured, reviewed, omitted)

    def test_third_party_notice_is_the_original_followed_by_the_additions(self):
        with tempfile.TemporaryDirectory() as directory:
            qa, reviewed = Path(directory, "qa"), Path(directory, "reviewed")
            original = qa / "site/keep-it-cold/practice/arm64-e2e-proof" / stage.THIRD_PARTY
            notice = reviewed / "runtime-overlay" / stage.THIRD_PARTY
            for path in (original, notice):
                path.parent.mkdir(parents=True)
            original.write_bytes(b"original notice\n")
            additions = stage.THIRD_PARTY_ADDITIONS.read_bytes()
            self.assertIn(b"kwvk-naga.wasm", additions)
            notice.write_bytes(b"original notice\n" + additions)
            stage.require_third_party_notice(qa, reviewed)
            for wrong in (b"original notice\n", additions, b"changed notice\n" + additions):
                notice.write_bytes(wrong)
                with self.subTest(wrong=wrong[:16]), self.assertRaisesRegex(ValueError, "not the original notice"):
                    stage.require_third_party_notice(qa, reviewed)

    def test_no_tokens_even_with_valid_inputs(self):
        with patch.dict(os.environ, {"PATH": os.environ["PATH"]}, clear=True):
            stage.offline()
        for name in ("GH_TOKEN", "CLOUDFLARE_API_TOKEN", "AWS_SECRET_ACCESS_KEY", "AWS_PROFILE",
                     "AWS_WEB_IDENTITY_TOKEN_FILE", "ACTIONS_RUNTIME_TOKEN", "ACTIONS_ID_TOKEN_REQUEST_TOKEN"):
            with self.subTest(name=name), patch.dict(os.environ, {name: "synthetic-not-a-credential"}, clear=True):
                with self.assertRaisesRegex(ValueError, "Offline"):
                    stage.offline()

    def test_bounded_read_blocks_missing_linked_irregular_and_oversized(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            raw = work / "a"
            raw.write_bytes(b"body")
            self.assertEqual(stage.small(raw, 4, "fixture"), b"body")
            with self.assertRaisesRegex(ValueError, "Oversized"):
                stage.small(raw, 3, "fixture")
            linked = work / "linked"
            linked.symlink_to(raw)
            with self.assertRaisesRegex(ValueError, "Noncanonical"):
                stage.small(linked, 4, "fixture")
            with self.assertRaisesRegex(ValueError, "Missing or inaccessible"):
                stage.small(work / "missing", 4, "fixture")
            fifo = work / "pipe"
            os.mkfifo(fifo)
            with self.assertRaisesRegex(ValueError, "Expected regular"):
                stage.small(fifo, 4, "fixture")

    def test_runtime_missing_and_extra_files_rejected_at_review(self):
        actual_shape = ["runtime/code.mjs", "disk/arm64-disk-manifest.json", "sources/manifest.json"]
        with patch.object(subprocess, "check_output", return_value=json.dumps(actual_shape).encode()) as cmd:
            stage.require_runtime_inventory({"runtime/code.mjs": {}, f"runtime/parts/{'a' * 64}.bin": {}})
            stage.require_runtime_inventory({"runtime/code.mjs": {}, "runtime/bundle-digests.json": {}})
            self.assertEqual(cmd.call_args.kwargs["cwd"], stage.materials.ROOT)
            self.assertEqual(set(cmd.call_args.kwargs["env"]), {"PATH", "LC_ALL", "TZ"})
            for inventory in ({}, {"runtime/code.mjs": {}, "runtime/logs": {}},
                              {"runtime/code.mjs": {}, "runtime/parts/other.bin": {}}):
                with self.subTest(inventory=inventory), self.assertRaisesRegex(ValueError, "complete qualified"):
                    stage.require_runtime_inventory(inventory)

    def test_missing_recipe_does_not_create_any_raw_output(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            qa, measured, reviewed = (root / label for label in ("qa", "measured", "reviewed"))
            for folder in (qa, measured, reviewed):
                folder.mkdir()
            approval = root / "approval.json"
            approval.write_bytes(stage.bridge.encoded(self.plan))
            for record in ("review.json", stage.bridge.TOOLS):
                (reviewed / record).write_bytes(b"mocked independent record validation")
            digest = stage.bridge.sha(approval.read_bytes())
            rows = {"sources/build-recipes.tar.gz": {"bytes": 4, "sha256": "a" * 64}}
            identity = self.plan["packagerCommit"], self.plan["packagerTree"]
            with patch.object(stage.candidate, "packager_identity", return_value=identity), \
                    patch.object(stage.materials, "verified_review", return_value=({"files": rows}, 4)), \
                    patch.object(stage.bridge, "validate_tools"), patch.object(stage, "native_records"), \
                    patch.object(stage, "require_runtime_inventory"), patch.object(stage, "require_third_party_notice"):
                with self.assertRaisesRegex(ValueError, "Missing or inaccessible raw source: sources/build-recipes"):
                    stage.stage(qa, measured, reviewed, approval, digest, root / "raw")
            self.assertFalse((root / "raw").exists())
            self.assertEqual(list(root.glob(".arm64-raw-*")), [])


    def test_output_inside_packager_rejected_even_without_git_status(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            repo, qa, measured, reviewed = (work / label for label in ("packager", "qa", "measured", "reviewed"))
            for folder in (repo, qa, measured, reviewed, repo / "ignored"):
                folder.mkdir()
            (repo / ".gitignore").write_text("/ignored/\n")
            with patch.object(stage.materials, "ROOT", repo):
                stage.verify_paths(qa, measured, reviewed, work / "raw")
                with self.assertRaisesRegex(ValueError, "outside the packager checkout"):
                    stage.verify_paths(qa, measured, reviewed, repo / "ignored/raw")
                with self.assertRaisesRegex(ValueError, "outside the packager checkout"):
                    stage.verify_paths(qa, measured, reviewed, repo)
                with self.assertRaisesRegex(ValueError, "fresh and separate"):
                    stage.verify_paths(qa, measured, reviewed, measured / "raw")
            self.assertEqual(list((repo / "ignored").iterdir()), [])

    @unittest.skipUnless(sys.platform == "linux", "Linux raw install contract")
    def test_atomic_install_never_replaces_even_empty_or_concurrent_destination(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            src, other, out = (work / n for n in ("staged/first", "other/second", "out"))
            for path in (src, other, out):
                path.mkdir(parents=True)
            for path in (src, other):
                (path / "identity").write_text(path.name)
            with self.assertRaisesRegex(ValueError, "Raw destination already exists"):
                stage.install_new_directory(src, out)
            self.assertEqual(list(out.iterdir()), [])
            self.assertTrue(src.is_dir())
            out.rmdir()
            both = Barrier(2)

            def race(path):
                both.wait(timeout=5)
                try:
                    stage.install_new_directory(path, out)
                    return path.name
                except ValueError as error:
                    self.assertIn("Raw destination already exists", str(error))
                    self.assertTrue(path.is_dir())
                    return None

            with ThreadPoolExecutor(max_workers=2) as pool:
                done = list(pool.map(race, (src, other)))
            self.assertEqual(done.count(None), 1)
            self.assertIn((out / "identity").read_text(), done)

    @unittest.skipUnless(sys.platform == "linux", "Linux raw install contract")
    def test_unavailable_atomic_primitive_never_falls_back_to_rename(self):
        with patch.object(stage.ctypes, "CDLL", return_value=object()):
            with self.assertRaisesRegex(ValueError, "renameat2 is unavailable"):
                stage.install_new_directory(Path("/unused/staging"), Path("/unused/output"))

    def test_verified_external_profile_rewinds_to_exact_cpython_validator(self):
        name, data = "upstream/fixture-a", b"TEST ONLY archival fixture bytes"
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "fixture.tar"
            with tarfile.open(source, "w", format=tarfile.USTAR_FORMAT) as tar:
                stage.candidate.add(tar, name, len(data), io.BytesIO(data))

            def profile(stream, bom):
                self.assertEqual(bom, {"test": True})
                self.assertTrue(stream.read(512))  # Mirrors the real profile scanner advancing the stream.

            verify = stage.materials.verify_cpython_external
            with patch.object(stage.materials, "EXTERNAL", {"bytes": source.stat().st_size}), \
                    patch.object(stage.candidate, "external_profile", side_effect=profile), \
                    patch.object(stage.materials, "verify_cpython_external", side_effect=lambda stream: verify(
                        stream, {name: {"bytes": len(data), "sha256": stage.bridge.sha(data)}}, member_count=1)) as called:
                stage.verify_external_sources(source, {"test": True})
                called.assert_called_once()
            with patch.object(stage.materials, "EXTERNAL", {"bytes": source.stat().st_size}), \
                    patch.object(stage.candidate, "external_profile", side_effect=profile), \
                    patch.object(stage.materials, "verify_cpython_external", side_effect=ValueError("Missing role bytes")):
                with self.assertRaisesRegex(ValueError, "Missing role bytes"):
                    stage.verify_external_sources(source, {"test": True})

    def test_all_seven_payloads_rehash_parts_and_order(self):
        with tempfile.TemporaryDirectory() as directory:
            runtime = Path(directory)
            (runtime / "parts").mkdir()
            files = {}

            def put(data):
                digest = stage.bridge.sha(data)
                (runtime / "parts" / (digest + ".bin")).write_bytes(data)
                return digest

            first, second = b"a" * stage.PAYLOAD_PART, b"b" * stage.PAYLOAD_PART
            for name in sorted(stage.candidate.DEBIAN_PAYLOAD):
                parts = (first, second) if name == "simulator" else (("TEST ONLY " + name).encode(),)
                total = b"".join(parts)
                files[name] = {"bytes": len(total), "sha256": stage.bridge.sha(total), "parts": [put(d) for d in parts]}

            def manifest():
                body = stage.bridge.encoded({"format": 2, "files": files})
                expected = {"bytes": len(body), "sha256": stage.bridge.sha(body)}
                (runtime / "arm64-assets.json").write_bytes(body)
                code = "export const manifestPin = " + json.dumps(expected, separators=(",", ":")) + ";\n"
                (runtime / "runtime-pin.mjs").write_text(code)
                return patch.object(stage, "PAYLOAD", expected)

            part = runtime / "parts" / (files["simulator"]["parts"][0] + ".bin")
            with manifest():
                stage.verify_runtime_payload(runtime)
                part.write_bytes(b"x" + first[1:])
                with self.assertRaisesRegex(ValueError, "part bytes do not match name"):
                    stage.verify_runtime_payload(runtime)
                part.write_bytes(first[:-1])
                with self.assertRaisesRegex(ValueError, "part length"):
                    stage.verify_runtime_payload(runtime)
                part.write_bytes(first)
            # Both reordered chunks still have exact lengths and individually
            # valid names/digests. The logical payload must nevertheless fail.
            files["simulator"]["parts"].reverse()
            with manifest(), self.assertRaisesRegex(ValueError, "Ordered runtime parts"):
                stage.verify_runtime_payload(runtime)

    def test_normal_linux_gate_selects_all_raw_adapter_paths(self):
        names = (
            "scripts/release/stage-arm64-qualified-public-raw.py",
            "scripts/release/stage-arm64-qualified-public-raw-test.py",
            "scripts/release/arm64-qualified-public-raw.md",
            ".github/workflows/arm64-practice-qualified-inputs.yml",
        )
        gate = stage.materials.ROOT / ".github/workflows/ci.yml"
        self.assertIn("python3 -I -B scripts/release/stage-arm64-qualified-public-raw-test.py", gate.read_text())
        shell = HERE / "arm64-practice-preflight.sh"
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            repo, out = work / "test-only-git", work / "output"
            repo.mkdir()
            git = ["git", "-C", str(repo), "-c", "user.name=TEST ONLY", "-c", "user.email=fixture@example.invalid"]
            env = {"PATH": os.environ["PATH"], "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
                   "GITHUB_REPOSITORY": stage.bridge.REPO, "GITHUB_BASE_REF": "main", "GITHUB_OUTPUT": str(out)}
            subprocess.run([*git, "init", "-q"], env=env, check=True)
            subprocess.run([*git, "commit", "--allow-empty", "-qm", "TEST ONLY"], env=env, check=True)
            for name in names:
                with self.subTest(name=name):
                    base = subprocess.check_output([*git, "rev-parse", "HEAD"], env=env, text=True).strip()
                    path = repo / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text("TEST ONLY")
                    subprocess.run([*git, "add", name], env=env, check=True)
                    subprocess.run([*git, "commit", "-qm", "TEST ONLY offline path selection"], env=env, check=True)
                    out.unlink(missing_ok=True)
                    subprocess.run(["bash", shell, "pull_request", base], cwd=repo, env=env, check=True)
                    self.assertEqual(out.read_text().splitlines(), ["tests=true"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
