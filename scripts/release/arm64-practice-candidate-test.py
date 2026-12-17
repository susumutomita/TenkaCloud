"""Tiny offline fixtures, not releasable source or runtime materials."""

import contextlib
import functools
import gzip
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().with_name("arm64-practice-candidate.py")
spec = importlib.util.spec_from_file_location("candidate", SCRIPT)
candidate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(candidate)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encoded(value):
    return (json.dumps(value, separators=(",", ":")) + "\n").encode()


def pin(data):
    return {"bytes": len(data), "sha256": sha(data)}


@contextlib.contextmanager
def fixture_profile_check(case, *, allow_test_only_base=True):
    # Explicit TEST ONLY substitutions for shared candidate/publisher unit
    # fixtures. Nothing in the production CLI exposes these switches.
    scope = contextlib.nullcontext() if case.schema2 else patch.object(candidate, "check_profile_runtime")
    base = patch.object(candidate, "check_bound_base_recipe", return_value=case.fixture_disk) \
        if allow_test_only_base else contextlib.nullcontext()
    with scope, base, patch.object(candidate, "NOTICE_SOURCE", pin(case.notice_source)), \
            patch.object(candidate, "NOTICE_RUNTIME", case.notice_runtime):
        yield


class CandidateTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        code = """
            import {requiredArm64PagesFiles} from './scripts/landing/stage-arm64-pages-release.mjs';
            import {arm64PayloadFileLimits} from './examples/keep-it-cold/practice/arm64-practice-payload.mjs';
            console.log(JSON.stringify([requiredArm64PagesFiles,Object.keys(arm64PayloadFileLimits)]));
        """
        cls.required, cls.payload = json.loads(subprocess.check_output(
            ["node", "--input-type=module", "-e", code], cwd=candidate.ROOT, env={"PATH": os.environ["PATH"]}))

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.inputs = self.root / "input"
        self.review = self.root / "review.json"
        self.files = {}
        self.bom = {"scope": "complete-arm64-corresponding-sources", "profile": candidate.PROFILE,
                    "productCommit": "e" * 40, "productTree": "1" * 40, "simulatorCommit": "c" * 40,
                    "simulatorTree": "d" * 40, "packagerCommit": "a" * 40, "packagerTree": "b" * 40,
                    "format": 3, "files": self.files,
                    "baseRecipeReviewSha256": "f" * 64}
        self.lock = b"TEST ONLY Debian lock"
        self.notice_source = b"TEST ONLY scoped console notice materials"
        self.source_names = candidate.SOURCES | {candidate.REMAINING}
        for name in sorted(self.source_names):
            data = b"TEST ONLY: no distribution"
            if name.endswith((".gz", ".tar")):
                stream = io.BytesIO()
                with tarfile.open(mode="w:gz" if name.endswith(".gz") else "w", fileobj=stream,
                                  format=tarfile.USTAR_FORMAT) as tar:
                    if name == candidate.EXTERNAL:
                        profile = encoded({"profile": candidate.PROFILE, "scope": "external-inputs-only",
                                           "releaseReady": False, "debianCliLock": sha(self.lock),
                                           "unkernelCommit": candidate.UNKERNEL,
                                           "simulatorCommit": self.bom["simulatorCommit"],
                                           "simulatorTree": self.bom["simulatorTree"]})
                        candidate.add(tar, "pins/profile.json", len(profile), io.BytesIO(profile))
                        candidate.add(tar, f"pins/{candidate.PROFILE}.lock.json", len(self.lock), io.BytesIO(self.lock))
                    candidate.add(tar, "test-only", len(data), io.BytesIO(data))
                data = stream.getvalue()
            if name == candidate.RECIPES:
                data = self.recipe(data, self.notice_source)
            self.put("sources/" + name, data)
        for name in self.required:
            if name.startswith("runtime/"):
                self.put(name, b"throw Error('candidate code must never run');")
        self.notice_runtime = {name: {k: self.files[name][k] for k in ("bytes", "sha256")}
                             for name in candidate.NOTICE_RUNTIME}
        self.schema2 = set(self.payload) == candidate.DEBIAN_PAYLOAD
        blob = b"fixture"
        self.fixture_disk = pin(blob)
        part = sha(blob)
        payload = encoded({"format": 2 if self.schema2 else 1, "files": {k: dict(pin(blob), parts=[part]) for k in self.payload}})
        self.put("runtime/arm64-assets.json", payload)
        self.put("runtime/runtime-pin.mjs", b"export const manifestPin = " + encoded(pin(payload)).strip() + b";\n")
        self.put(f"runtime/parts/{part}.bin", blob)
        self.put("disk/arm64-disk-manifest.json", encoded({"byteLength": len(blob), "hashes": [part]}))
        self.put(f"disk/arm64-parts/{part}.part", blob)

    @staticmethod
    def recipe(base, font, *, extra=False):
        stream = io.BytesIO()
        with tarfile.open(mode="w:gz", fileobj=stream, format=tarfile.USTAR_FORMAT) as tar:
            candidate.add(tar, candidate.NOTICE_RECIPE, len(font), io.BytesIO(font))
            candidate.add(tar, candidate.BASE_RECIPE, len(base), io.BytesIO(base))
            if extra:
                candidate.add(tar, "not-reviewed", len(font), io.BytesIO(font))
        return stream.getvalue()

    def put(self, name, data):
        path = self.inputs / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        self.files[name] = pin(data)
        if not name.startswith("sources/"):
            self.files[name]["sources"] = sorted(candidate.PACKS | {candidate.REMAINING})

    def args(self, dest="out"):
        raw = encoded(self.bom)
        self.review.write_bytes(raw)
        return [str(SCRIPT), "build", str(self.inputs), str(self.review), sha(raw), str(self.root / dest)]

    def run_fixture(self, dest="out", *, allow_test_only_base=True):
        log = io.StringIO()
        with fixture_profile_check(self, allow_test_only_base=allow_test_only_base), \
                patch.object(candidate, "LOCK_SHA256", sha(self.lock)), \
                patch.object(candidate, "packager_identity", return_value=("a" * 40, "b" * 40)), \
                patch.object(candidate, "PART", 512), patch.object(sys, "argv", self.args(dest)), \
                contextlib.redirect_stdout(log):
            candidate.main()
        return json.loads(log.getvalue())

    def test_cli_rejects_unapproved_review_and_external_only_review(self):
        args = self.args()
        for mode in ("wrong checkout", "wrong digest", "external only", "duplicate"):
            with self.subTest(mode=mode):
                invocation = args.copy()
                if mode == "wrong digest":
                    invocation[-2] = "0" * 64
                if mode in ("external only", "duplicate"):
                    raw = b'{"scope":"external-inputs-only"}' if mode == "external only" else b'{"format":1,"format":1}'
                    self.review.write_bytes(raw)
                    invocation[-2] = sha(raw)
                result = subprocess.run([sys.executable, "-I", "-B", *invocation], capture_output=True)
                self.assertNotEqual(result.returncode, 0)
                message = {"wrong checkout": b"Error", "wrong digest": b"Wrong independent ARM64 review",
                           "external only": b"Expected complete ARM64 source review", "duplicate": b"Duplicate review key"}
                self.assertIn(message[mode], result.stderr)
                self.assertFalse((self.root / "out").exists())

    def test_reproducible_file_only_archive_cold_roundtrip_and_receipt(self):
        (self.inputs / "runtime/unreviewed.txt").write_text("must never ship")
        a = self.run_fixture()
        for name in self.files:
            path = self.inputs / name
            os.utime(path, (1234, 1234))
            path.chmod(0o755)
        self.assertEqual(a, self.run_fixture("out2"))
        out = self.root / "out"
        self.assertEqual([p.name for p in out.iterdir()], ["keep-it-cold-arm64.tar.gz"])
        artifact = out / candidate.MEMBER
        self.assertEqual(artifact.read_bytes(), (self.root / "out2" / candidate.MEMBER).read_bytes())
        with tarfile.open(artifact) as archive:
            files = archive.getnames()
            self.assertEqual(files, sorted(set(files)))
            self.assertNotIn("runtime/unreviewed.txt", files)
            for item in archive.getmembers():
                self.assertEqual((item.type, item.mode, item.uid, item.gid, item.mtime, item.pax_headers),
                                 (tarfile.REGTYPE, 0o644, 0, 0, 0, {}))
            manifest = archive.extractfile("release-manifest.json").read()
            self.assertEqual(a, {"expected": dict(pin(artifact.read_bytes()), manifestSha256=sha(manifest),
                                                   reviewSha256=sha(self.review.read_bytes()))})
            index = json.load(archive.extractfile("sources/manifest.json"))
            self.assertGreater(len(index["parts"]), 1)
            source = b"".join(archive.extractfile("sources/" + p["file"]).read() for p in index["parts"])
            self.assertEqual(sha(source), index["archiveSha256"])
        with tarfile.open(fileobj=io.BytesIO(source), mode="r:gz") as src:
            self.assertEqual(set(src.getnames()), self.source_names | {"review.json"})
            self.assertEqual(src.extractfile("review.json").read(), self.review.read_bytes())
            for name in self.source_names:
                self.assertEqual(src.extractfile(name).read(), (self.inputs / "sources" / name).read_bytes())
        with self.assertRaisesRegex(ValueError, "must be new"):
            self.run_fixture()

    def test_missing_inputs_symlinks_and_hash_drift(self):
        for name in ("sources/remaining-sources.tar.gz", "sources/README.md", "runtime/arm64-game.mjs",
                     "disk/arm64-disk-manifest.json"):
            path = self.inputs / name
            original = path.read_bytes()
            with self.subTest(name=name):
                path.unlink()
                with self.assertRaises(ValueError):
                    self.run_fixture()
                path.symlink_to(self.review)
                with self.assertRaises(ValueError):
                    self.run_fixture()
                path.unlink()
                path.write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
                with self.assertRaisesRegex(ValueError, "Wrong input bytes"):
                    self.run_fixture()
                path.write_bytes(original)
                self.assertFalse((self.root / "out").exists())

    def test_no_partial_review_no_unsafe_paths(self):
        for name in ("sources/build-recipes.tar.gz", "sources/TenkaCloudSimulator.tar.gz", "sources/guest-dpkg.tsv"):
            entry = self.files.pop(name)
            with self.assertRaisesRegex(ValueError, "Missing source"):
                self.run_fixture()
            self.files[name] = entry
        for name in ("runtime/../bad", "/disk/x", "sources/internal-qa.zip", "runtime/a//b"):
            self.files[name] = self.files["runtime/arm64-game.mjs"]
            with self.assertRaisesRegex(ValueError, "Unexpected ARM64 input"):
                self.run_fixture()
            del self.files[name]
        self.files["runtime/arm64-game.mjs"]["sources"] = []
        with self.assertRaisesRegex(ValueError, "Missing source mapping"):
            self.run_fixture()

    def test_unpacked_source_placeholder_rejected_even_if_pinned(self):
        self.put("sources/remaining-sources.tar.gz", b"unavailable")
        with self.assertRaisesRegex(ValueError, "Expected gzip source pack"):
            self.run_fixture()
        self.assertFalse((self.root / "out").exists())

    def test_exact_debian_profile_rejects_schema1_and_vendor_payload(self):
        runtime = self.inputs / "runtime"
        (runtime / "AWS-CLI-THIRD-PARTY-LICENSES.txt").unlink(missing_ok=True)
        (runtime / "DEBIAN-AWSCLI-NOTICE.txt").write_text("fixture")
        for mode in ("wrong version", "vendor payload", "vendor notice", "exact Debian"):
            with self.subTest(mode=mode):
                payload = {"format": 1 if mode == "wrong version" else 2, "files": dict.fromkeys(candidate.DEBIAN_PAYLOAD)}
                if mode == "vendor payload":
                    payload["files"]["aws-dist.tar.gz"] = None
                path = runtime / "AWS-CLI-THIRD-PARTY-LICENSES.txt"
                if mode == "vendor notice":
                    path.write_text("obsolete")
                (runtime / "arm64-assets.json").write_bytes(encoded(payload))
                if mode == "exact Debian":
                    candidate.check_profile_runtime(self.inputs)
                else:
                    with self.assertRaisesRegex(ValueError, "without the vendor installer"):
                        candidate.check_profile_runtime(self.inputs)
                path.unlink(missing_ok=True)

    def test_external_lock_and_scratch_space_are_fail_closed(self):
        with patch.object(candidate, "external_profile", wraps=candidate.external_profile):
            raw = (self.inputs / "sources" / candidate.EXTERNAL).read_bytes()
            self.put("sources/" + candidate.EXTERNAL, raw.replace(self.lock, b"!" * len(self.lock)))
            with self.assertRaisesRegex(ValueError, "Wrong pinned Debian CLI lock"):
                self.run_fixture()
            self.put("sources/" + candidate.EXTERNAL, raw)
            self.bom["simulatorTree"] = "e" * 40
            with self.assertRaisesRegex(ValueError, "Wrong Simulator source revision"):
                self.run_fixture()
            self.bom["simulatorTree"] = "d" * 40
        with patch.object(candidate.shutil, "disk_usage") as usage:
            usage.return_value.free = 0
            with self.assertRaisesRegex(ValueError, "Insufficient scratch space"):
                self.run_fixture()
        self.assertFalse((self.root / "out").exists())

    def test_notice_gate_refuses_old_notices_and_unpaired_or_extra_recipe(self):
        for name in self.notice_runtime:
            original = (self.inputs / name).read_bytes()
            self.put(name, b"tampered or obsolete")
            with self.assertRaisesRegex(ValueError, "Missing reviewed stock console bytes or corrected notice"):
                self.run_fixture()
            self.put(name, original)
        bundle = "runtime/bundle-digests.json"
        self.put(bundle, encoded({"embedded-console.css.LEGAL.txt": "0" * 64}))
        with self.assertRaisesRegex(ValueError, "Stock console receipt"):
            self.run_fixture()
        (self.inputs / bundle).unlink()
        self.files.pop(bundle)
        recipes = "sources/" + candidate.RECIPES
        with tarfile.open(self.inputs / recipes) as tar:
            original_base = tar.extractfile(candidate.BASE_RECIPE).read()
        for data, message, test_only in (
            (self.recipe(original_base, b"x" * len(self.notice_source)), "reviewed scoped console notice materials", True),
            (self.recipe(b"not a base archive", self.notice_source), "base recipe gzip", False),
            (self.recipe(original_base, self.notice_source, extra=True), "Extra or incomplete", True),
        ):
            self.put(recipes, data)
            with self.assertRaisesRegex(ValueError, message):
                self.run_fixture(allow_test_only_base=test_only)
        self.assertFalse((self.root / "out").exists())

    def test_base_recipes_must_have_intact_bounded_normalized_archive(self):
        def fixture(*members):
            stream = io.BytesIO()
            with tarfile.open(mode="w", format=tarfile.USTAR_FORMAT, fileobj=stream) as tar:
                for name in members:
                    data = b"TEST ONLY"
                    candidate.add(tar, name, len(data), io.BytesIO(data))
            return stream.getvalue()

        valid = fixture("test-only/.file", "test-only/recipe")
        valid_gz = gzip.compress(valid, mtime=0)
        candidate.verify_base_recipe_archive(io.BytesIO(valid_gz))
        damaged_checksum = valid_gz[:-8] + bytes([valid_gz[-8] ^ 1]) + valid_gz[-7:]
        for bad in (
            b"\x1f\x8b\x08", valid_gz[:-4], damaged_checksum, gzip.compress(b"not a tar"),
            gzip.compress(fixture()), gzip.compress(valid[:2048]), gzip.compress(valid + b"x"),
            gzip.compress(fixture("same", "same")), gzip.compress(fixture("z", "a")),
            gzip.compress(fixture("above/../relative")), gzip.compress(fixture("/absolute")),
            gzip.compress(fixture("file", "file/item")),
        ):
            with self.subTest(archive=sha(bad)):
                with self.assertRaisesRegex(ValueError, "[Bb]ase recipe"):
                    candidate.verify_base_recipe_archive(io.BytesIO(bad))
        with patch.object(candidate.base_recipes, "LIMIT", 4096):
            huge_padding_fixture = gzip.compress(b"\0" * (2 * candidate.MIB))
            with self.assertRaisesRegex(ValueError, "base recipe"):
                candidate.verify_base_recipe_archive(io.BytesIO(huge_padding_fixture))

    def test_envelope_budget_checked_before_inflating_base_member(self):
        row = self.files["sources/" + candidate.RECIPES]
        row["bytes"] = candidate.RECIPE_ENVELOPE_LIMIT + 1
        raw = encoded(self.bom)
        with self.assertRaisesRegex(ValueError, "Invalid ARM64 pin: sources/build-recipes"):
            candidate.review(raw, sha(raw))
        stream = io.BytesIO()
        with gzip.GzipFile(fileobj=stream, mode="wb") as gz:
            with tarfile.open(fileobj=gz, mode="w|", format=tarfile.USTAR_FORMAT) as tar:
                candidate.add(tar, candidate.NOTICE_RECIPE, len(self.notice_source), io.BytesIO(self.notice_source))
            # A valid bounded notice followed by an over-limit member header,
            # with no huge data allocation. The raw tar padding is removed below.
        scoped = gzip.decompress(stream.getvalue())[:tarfile.BLOCKSIZE + len(self.notice_source)
                                                     + (-len(self.notice_source) % tarfile.BLOCKSIZE)]
        header = candidate.header(candidate.BASE_RECIPE, candidate.BASE_RECIPE_LIMIT + 1).tobuf(tarfile.USTAR_FORMAT)
        oversized = gzip.compress(scoped + header)
        with patch.object(candidate, "NOTICE_SOURCE", pin(self.notice_source)), \
                patch.object(candidate, "check_bound_base_recipe") as gate:
            with self.assertRaisesRegex(ValueError, "Unexpected normalized source member"):
                candidate.verify_build_recipes(io.BytesIO(oversized), self.bom)
            gate.assert_not_called()

    def test_regular_gate_refuses_evidence_only_even_with_a_review_pin_and_expected_filename(self):
        materials = candidate.base_recipes.archive({
            candidate.base_recipes.INVENTORY: encoded({"scope": "historical-build-recipe-evidence-only"}),
            "TEST-ONLY": b"TEST ONLY; normalized archive is not independent recipe evidence",
        })
        self.put("sources/" + candidate.RECIPES, self.recipe(materials, self.notice_source))
        with self.assertRaisesRegex(ValueError, "historical recipe materials"):
            self.run_fixture(allow_test_only_base=False)
        self.assertFalse((self.root / "out").exists())

    def test_review_requires_new_schema_and_independent_base_recipe_digest(self):
        for row in (
            {**self.bom, "format": 2},
            {k: v for k, v in self.bom.items() if k not in {"packagerCommit", "packagerTree"}},
            {k: v for k, v in self.bom.items() if k != "baseRecipeReviewSha256"},
            {**self.bom, "baseRecipeReviewSha256": "not-reviewed"},
        ):
            raw = encoded(row)
            with self.subTest(row=row.get("baseRecipeReviewSha256")), self.assertRaisesRegex(ValueError, "review"):
                candidate.review(raw, sha(raw))

    def test_base_inventory_must_match_outer_review_and_reassembled_disk(self):
        pins = {
            "externalInputs": self.files["sources/" + candidate.EXTERNAL],
            "guestDpkg": self.files["sources/guest-dpkg.tsv"],
            "runtimeManifest": {key: self.files["runtime/arm64-assets.json"][key] for key in ("bytes", "sha256")},
            "guestNoticeSha256": self.files["runtime/DEBIAN-AWSCLI-NOTICE.txt"]["sha256"],
            "productGraph": {"runtimeFiles": {"runtime/arm64-game.mjs": {
                key: self.files["runtime/arm64-game.mjs"][key] for key in ("bytes", "sha256")}}},
            "disk": self.fixture_disk,
        }
        with patch.object(candidate.base_recipes, "verify_reviewed_archive", return_value=pins) as checked:
            self.assertEqual(candidate.check_bound_base_recipe(b"TEST ONLY", self.bom), self.fixture_disk)
            checked.assert_called_once_with(b"TEST ONLY", self.bom["baseRecipeReviewSha256"],
                                            {name: self.bom[name] for name in candidate.TARGET_KEYS})
            for name in ("sources/" + candidate.EXTERNAL, "sources/guest-dpkg.tsv", "runtime/arm64-assets.json",
                         "runtime/DEBIAN-AWSCLI-NOTICE.txt", "runtime/arm64-game.mjs"):
                with self.subTest(name=name):
                    good = self.files[name]
                    self.files[name] = {**good, "sha256": "8" * 64}
                    with self.assertRaisesRegex(ValueError, "does not qualify"):
                        candidate.check_bound_base_recipe(b"TEST ONLY", self.bom)
                    self.files[name] = good
        candidate.verify_qualified_disk(self.inputs, self.fixture_disk)
        with self.assertRaisesRegex(ValueError, "Disk bytes differ"):
            candidate.verify_qualified_disk(self.inputs, {**self.fixture_disk, "sha256": "2" * 64})

    def test_source_and_runtime_limits_are_checked_before_copy(self):
        for prefix, limit in (("sources/", candidate.SOURCE_LIMIT), ("runtime/", candidate.RUNTIME_LIMIT)):
            key = next(name for name in self.files if name.startswith(prefix))
            with self.subTest(prefix=prefix):
                old = self.files[key]["bytes"]
                self.files[key]["bytes"] = limit + 1
                raw = encoded(self.bom)
                with self.assertRaisesRegex(ValueError, "Invalid ARM64 pin"):
                    candidate.review(raw, sha(raw))
                self.files[key]["bytes"] = old
        for name in candidate.SOURCES - {candidate.RECIPES}:
            self.files["sources/" + name]["bytes"] = candidate.SOURCE_LIMIT // 2
        raw = encoded(self.bom)
        with self.assertRaisesRegex(ValueError, "excessive ARM64 inputs"):
            candidate.review(raw, sha(raw))

    def test_optional_source_pack_must_be_mapped(self):
        self.files.pop("sources/" + candidate.REMAINING)
        with self.assertRaisesRegex(ValueError, "Missing source mapping"):
            self.run_fixture()
        for name, row in self.files.items():
            if not name.startswith("sources/"):
                row["sources"].remove(candidate.REMAINING)
        self.assertIn("expected", self.run_fixture())

    def test_stale_payload_rejected_even_if_in_review(self):
        self.put("runtime/parts/" + "f" * 64 + ".bin", b"stale")
        with self.assertRaisesRegex(ValueError, "Unreferenced"):
            self.run_fixture()
        self.assertFalse((self.root / "out").exists())

    def test_cold_check_does_not_leave_artifact_on_failure(self):
        def damaged(*args):
            result = real(*args)
            result["manifestSha256"] = "0" * 64
            return result

        real = candidate.pack
        captured = functools.partial(subprocess.check_output, stderr=subprocess.PIPE)
        with patch.object(candidate, "pack", damaged), patch.object(subprocess, "check_output", captured), \
                self.assertRaises(subprocess.CalledProcessError) as failure:
            self.run_fixture()
        self.assertIn(b"manifest integrity check failed", failure.exception.stderr)
        self.assertFalse((self.root / "out").exists())


if __name__ == "__main__":
    unittest.main()
