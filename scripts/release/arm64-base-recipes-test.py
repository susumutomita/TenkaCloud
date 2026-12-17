"""Offline tests. Candidate fixtures deliberately do not represent any release."""

import gzip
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

SCRIPT = Path(__file__).resolve().with_name("stage-arm64-base-recipes.py")
SPEC = importlib.util.spec_from_file_location("recipes", SCRIPT)
recipe = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(recipe)
MATERIALS = None
if len(sys.argv) > 1 and not sys.argv[1].startswith("-"):
    MATERIALS = Path(sys.argv.pop(1)).resolve()


class HistoricalTests(unittest.TestCase):
    def test_pinned_inventory_and_actual_workflow_lookup(self):
        expected, trusted = recipe.fixed_inputs()
        self.assertEqual(len(expected), 119)
        self.assertEqual(recipe.digest(trusted[recipe.LOCK]), recipe.LOCK_PIN)
        self.assertEqual(expected["qualification/verify-debian-arm64-same-image.yml"]["origin"]["blob"],
                         "e862f57d50fd9e200d8cd93b3865508794467497")
        self.assertEqual(expected[recipe.DEBIAN_LOCK]["pin"]["sha256"],
                         "4ced1fba7abe1dd5125883e8c62a372fd1802ad227c1aeb41d18f8a6685bdd2c")
        self.assertIn("qualifying-workflow.yml", " ".join(recipe.CANDIDATE_FILES))

    def test_normalized_archive_rejects_wrong_paths_duplicates_and_extra_padding(self):
        sample = recipe.archive({"example": b"TEST ONLY"})
        self.assertEqual(recipe.unpack(sample), {"example": b"TEST ONLY"})
        # Compressed bytes are separately pinned. A different gzip encoding of
        # the same normalized USTAR is not a false rejection on another zlib.
        different_encoding = gzip.compress(gzip.decompress(sample), compresslevel=1, mtime=13)
        self.assertNotEqual(sample, different_encoding)
        self.assertEqual(recipe.unpack(different_encoding), recipe.unpack(sample))
        forged_crc = sample[:-8] + bytes([sample[-8] ^ 1]) + sample[-7:]
        for bad in (forged_crc, sample + gzip.compress(b""), sample[:-4]):
            with self.assertRaises(ValueError):
                recipe.unpack(bad)
        bad_tar = io.BytesIO()
        with tarfile.open(fileobj=bad_tar, mode="w", format=tarfile.USTAR_FORMAT) as tar:
            for name in ("same", "same"):
                entry = tarfile.TarInfo(name)
                entry.mode, entry.size = 0o644, 1
                tar.addfile(entry, io.BytesIO(b"x"))
        for bad in (
            gzip.compress(bad_tar.getvalue(), mtime=0),
            gzip.compress(gzip.decompress(sample) + b"\0", mtime=0),
        ):
            with self.assertRaises(ValueError):
                recipe.unpack(bad)
        for name in ("../root", "x/../../bad", "./foo", "/absolute", "z//absolute", "a\\b"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                recipe.archive({name: b"TEST ONLY"})

    def test_never_replaces_current_archive(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory).resolve() / "test-only.tar.gz"
            recipe.emit(path, b"TEST ONLY")
            with self.assertRaisesRegex(ValueError, "new recipe archive path"):
                recipe.emit(path, b"other")
            self.assertEqual(path.read_bytes(), b"TEST ONLY")

    @unittest.skipIf(MATERIALS is None, "Exact public historical materials not supplied")
    def test_real_originals_reproduce_the_same_evidence_archive(self):
        expected, trusted = recipe.fixed_inputs()
        hist = {name: recipe.read(MATERIALS / name) for name in expected}
        recipe.verify_historical(hist, expected)
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory).resolve()
            for n in ("one", "two"):
                out = work / n
                out.mkdir()
                receipt = json.loads(subprocess.check_output(
                    [sys.executable, "-I", "-B", SCRIPT, "stage-evidence", MATERIALS, out]))
                self.assertFalse(receipt["inventory"]["releaseReady"])
                self.assertIsNone(receipt["inventory"]["target"])
                self.assertEqual(receipt["archive"]["name"], recipe.EVIDENCE_NAME)
                self.assertFalse((out / recipe.REVIEWED_NAME).exists())
            one = (work / "one" / recipe.EVIDENCE_NAME).read_bytes()
            two = (work / "two" / recipe.EVIDENCE_NAME).read_bytes()
            self.assertEqual(one, two)
            self.assertEqual(recipe.verify(one, recipe.digest(one), expected, trusted)[0], hist)
            with self.assertRaisesRegex(ValueError, "independent review digest"):
                recipe.verify(one, recipe.digest(one), expected, trusted, "a" * 64)
            # Renaming the actual historical archive cannot satisfy the public lane.
            renamed = work / recipe.REVIEWED_NAME
            renamed.write_bytes(one)
            with self.assertRaisesRegex(ValueError, "independent review digest"):
                recipe.verify_reviewed_archive(renamed.read_bytes(), "a" * 64, {})
            for name in (recipe.DEBIAN_LOCK, "qualification/verify-debian-arm64-same-image.yml",
                         "unkernel/kernel/patches/llvm/0001-wasm-ld-GNU-ld-style-linker-scripts-weak-prototype-m.patch"):
                with self.subTest(name=name):
                    with self.assertRaisesRegex(ValueError, "Wrong historical bytes"):
                        recipe.verify_historical({**hist, name: b"TEST ONLY altered"}, expected)


class TestOnlyCandidateRecords(unittest.TestCase):
    def setUp(self):
        self.p, self.pt = "a" * 40, "b" * 40
        self.sim, self.st = recipe.SIMULATOR
        self.origin = {"productCommit": self.p, "productTree": self.pt, "simulatorCommit": self.sim, "simulatorTree": self.st}
        self.target = {**self.origin, "packagerCommit": "e" * 40, "packagerTree": "f" * 40}
        before = {f"test-{n}": ("1", "arm64", f"src-{n}", "1") for n in range(151)}
        additions = {f"more-{n}": ("2", "all", f"source-{n}", "2") for n in range(35)}
        after = {**before, **additions}

        def tsv(rows):
            return ("".join("\t".join(("ii ", name, *item)) + "\n" for name, item in rows.items())).encode()

        def make_notice(item):
            return dict(zip(("version", "architecture", "source", "sourceVersion"), item), sha256="a" * 64)

        a, b = tsv(before), tsv(after)
        notice_map = recipe.encode({
            "noticeSha256": "1" * 64, "beforeInventorySha256": recipe.digest(a), "afterInventorySha256": recipe.digest(b),
            "releaseReady": False, "commonLicenses": {"test-only": {}},
            "packageCopyrights": {name: make_notice(item) for name, item in after.items()},
        })
        lock = {"image": {"installedPackages": [[n, *item[2:]] for n, item in before.items()]},
                "candidate": {n: {"Version": row[0], "Architecture": row[1], "sourcePin": list(row[2:])}
                              for n, row in additions.items()}}
        self.historical = {recipe.JAMMY: recipe.encode({"run": 99, "job": 88}),
                           recipe.DEBIAN_LOCK: recipe.encode(lock)}
        disk = {"kind": "qa-only-debian-awscli-arm64", "sha256": "2" * 64, "bytes": 100000000,
                "twoIndependentBuildsMatch": True}
        assets = recipe.encode({"format": 2, "files": {name: {"bytes": 1, "sha256": "3" * 64} for name in recipe.RUNTIME_FILES}})
        runtime_record = recipe.encode({
            "disk": disk, "runtimePayloadManifest": recipe.pin(assets), "releaseReady": False,
            "binaries": {name: {"sha256": "3" * 64, "vcsRevision": self.sim if name == "simulator" else self.p}
                         for name in ("simulator", "guest-seed", "console-op")},
        })
        measurement = recipe.encode({
            "noticeMapSha256": recipe.digest(notice_map), "runtimeInputEvidenceSha256": recipe.digest(runtime_record),
            "debianGuestNoticeSha256": "1" * 64, "externalMembers": 556, "externalSha256": "4" * 64,
            "externalBytes": 300000000, "metadataVerifier": {"name": "jammy-arm64-gpgv",
                "binarySha256": "e8bad70745029fb1e2dc7edfa98cfd68bd6b551e14b1920fbb3d5efeffc01722"},
            "releaseReady": False,
        })
        workflow = b"# TEST ONLY not a workflow\n"
        qualification = recipe.encode({
            "kind": "same-runtime-defensive-qualification-observation",
            "run": 55, "job": 77, "repository": "susumutomita/TenkaCloud", "runner": "ubuntu-22.04-arm",
            "conclusion": "success", "target": self.origin, "workflowCommit": "c" * 40,
            "workflowGitBlob": recipe.git_blob(workflow), "diskSha256": disk["sha256"],
            "runtimePayloadManifest": recipe.pin(assets), "sourceMeasurement": recipe.pin(measurement),
            "releaseReady": False,
        })
        tools = recipe.encode({
            "qualification": {"run": 55, "job": 77}, "runner": "ubuntu-22.04-arm",
            "versions": {k: "TEST ONLY" for k in ("go", "node", "npm", "python", "gpgv", "zig", "mkfs.erofs")},
        })
        graph = recipe.encode({
            "format": 1, "scope": "same-first-party-arm64-source-graph-only", "target": self.target,
            "sourceObjects": dict.fromkeys(recipe.GRAPH_OBJECTS), "releaseReady": False,
            "runtimeFiles": {name: recipe.pin(b"TEST ONLY") for name in recipe.SCRIPT_RUNTIME},
            "sourcePayloads": {name: {"bytes": 1, "sha256": "3" * 64} for name in recipe.SOURCE_PAYLOAD},
        })
        self.records = {
            recipe.RUNTIME_GRAPH: graph,
            "guest/before-dpkg.tsv": a, "guest/after-dpkg.tsv": b, "guest/dpkg-notice-map.json": notice_map,
            "guest/qa-disk.json": recipe.encode(disk), "runtime/arm64-assets.json": assets,
            "proof/runtime-inputs.json": runtime_record, "proof/source-only-review.json": measurement,
            "proof/same-runtime-qualification.json": qualification, "proof/toolchain-versions.json": tools,
            "proof/qualifying-workflow.yml": workflow,
        }

    def pinned(self, records=None):
        return recipe.encode({"format": 2, "scope": "arm64-recipe-inputs-only", "profile": recipe.VERSION,
                              "target": self.target,
                              "files": {name: recipe.pin(raw) for name, raw in (records or self.records).items()}})

    def test_explicit_test_only_records_bind_across_workflow_inventory_and_payload(self):
        review = self.pinned()
        self.assertEqual(recipe.check_candidate(self.records, review, recipe.digest(review), self.historical), self.target)
        with self.assertRaisesRegex(ValueError, "independent recipe review digest"):
            recipe.check_candidate(self.records, review, "5" * 64, self.historical)
        for name in self.records:
            with self.subTest(name=name):
                changed = dict(self.records)
                changed.pop(name)
                with self.assertRaisesRegex(ValueError, "Missing actual candidate build records"):
                    raw = self.pinned(changed)
                    recipe.check_candidate(changed, raw, recipe.digest(raw), self.historical)
                changed = {**self.records, name: b"TEST ONLY tampered"}
                with self.assertRaisesRegex(ValueError, "Wrong candidate build record"):
                    recipe.check_candidate(changed, review, recipe.digest(review), self.historical)

    def test_cannot_repin_a_disagreeing_build_record(self):
        changed = dict(self.records)
        for name, field, value, error in (
            ("proof/same-runtime-qualification.json", "run", 99, "fresh same-input"),
            ("proof/same-runtime-qualification.json", "target", self.target, "fresh same-input"),
            ("proof/runtime-inputs.json", "binaries", {
                name: {"sha256": "3" * 64, "vcsRevision": self.target["packagerCommit"]}
                for name in ("simulator", "console-op", "guest-seed")
            }, "built revision"),
            ("proof/same-runtime-qualification.json", "workflowGitBlob", "d" * 40, "fresh same-input"),
            ("proof/runtime-inputs.json", "disk", {}, "exact disk"),
            ("proof/source-only-review.json", "runtimeInputEvidenceSha256", "5" * 64, "source measurement"),
            ("guest/dpkg-notice-map.json", "afterInventorySha256", "6" * 64, "two DPKG inventories"),
            ("proof/toolchain-versions.json", "qualification", {}, "tool versions"),
        ):
            with self.subTest(name=name, field=field):
                original = self.records[name]
                changed[name] = recipe.encode({**recipe.parse(original), field: value})
                raw = self.pinned(changed)
                with self.assertRaisesRegex(ValueError, error):
                    recipe.check_candidate(changed, raw, recipe.digest(raw), self.historical)
                changed[name] = original


class LocalProductGraphTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.git("init", "-q", "-b", "fixture")
        self.write("examples/keep-it-cold/web/language.js", b"// TEST ONLY\n")
        self.write("functions/keep-it-cold/reader.js", b"// TEST ONLY\n")
        for name, kind in recipe.GRAPH_OBJECTS.items():
            if kind == "blob":
                self.write(name, name.encode())
        for name in (*recipe.SCRIPT_RUNTIME.values(), *recipe.SOURCE_PAYLOAD.values()):
            self.write(name, name.encode())
        self.original = self.commit()
        self.origin_tree = recipe.oid(self.root, self.original + "^{tree}")
        self.git("branch", "origin-fixture", self.original)
        self.write("release-only.txt", b"TEST ONLY different packager tree\n")
        self.merge = self.commit()
        self.packager_tree = recipe.oid(self.root, self.merge + "^{tree}")
        self.target = {
            "productCommit": self.original, "productTree": self.origin_tree,
            "packagerCommit": self.merge, "packagerTree": self.packager_tree,
            "simulatorCommit": recipe.SIMULATOR[0], "simulatorTree": recipe.SIMULATOR[1],
        }

    def git(self, *args):
        return subprocess.check_output([
            "git", "-C", str(self.root), "-c", "user.name=Test Only", "-c", "user.email=fixture@example.invalid", *args,
        ], env={"PATH": os.environ["PATH"], "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1"})

    def write(self, name, data):
        p = self.root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "TEST ONLY")
        return recipe.oid(self.root, "HEAD")

    def test_distinct_commits_identical_source_graph_and_payload_bytes(self):
        self.assertNotEqual(self.original, self.merge)
        self.assertNotEqual(self.origin_tree, self.packager_tree)
        self.assertEqual(recipe.clean_checkout(self.root), (self.merge, self.packager_tree))
        graph = recipe.record_product_graph(self.root, self.target)
        self.assertEqual(graph["target"], self.target)
        self.assertIsNone(graph["sourceObjects"]["landing/_headers"])
        self.assertEqual(graph["runtimeFiles"], {
            destination: recipe.pin(path.encode()) for destination, path in recipe.SCRIPT_RUNTIME.items()})
        self.assertEqual(graph["sourcePayloads"], {
            destination: recipe.pin(path.encode()) for destination, path in recipe.SOURCE_PAYLOAD.items()})

    def test_source_drift_detected_for_examples_guard_reader_route_and_brand(self):
        for path in ("examples/keep-it-cold/web/language.js", "functions/keep-it-cold/reader.js",
                     "landing/_routes.json", "landing/_headers", "packages/web-kit/src/brand/brand.css",
                     "scripts/landing/stage-arm64-pages-release.mjs"):
            with self.subTest(path=path):
                self.write(path, b"TEST ONLY changed")
                updated = self.commit()
                target = {**self.target, "packagerCommit": updated, "packagerTree": recipe.oid(self.root, "HEAD^{tree}")}
                with self.assertRaisesRegex(ValueError, "graph differ|Unexpected object on qualified product graph"):
                    recipe.record_product_graph(self.root, target)
                self.git("reset", "--hard", self.merge)

    def test_dirty_checkout_hidden_index_and_wrong_origin_tree_rejected(self):
        with self.assertRaisesRegex(ValueError, "Wrong pinned product Git tree"):
            recipe.record_product_graph(self.root, {**self.target, "productTree": "e" * 40})
        self.write("TEST_ONLY_untracked.txt", b"fixture")
        with self.assertRaisesRegex(ValueError, "must be clean"):
            recipe.clean_checkout(self.root)
        (self.root / "TEST_ONLY_untracked.txt").unlink()
        self.write("release-only.txt", b"fixture")
        with self.assertRaisesRegex(ValueError, "must be clean"):
            recipe.clean_checkout(self.root)
        self.git("update-index", "--assume-unchanged", "release-only.txt")
        with self.assertRaisesRegex(ValueError, "hidden index flags"):
            recipe.clean_checkout(self.root)


if __name__ == "__main__":
    unittest.main()
