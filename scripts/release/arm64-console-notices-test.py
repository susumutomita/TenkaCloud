"""Offline notice tests; optionally supply the six exact review input directories."""

import base64
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "stage-arm64-console-notices.py"
SPEC = importlib.util.spec_from_file_location("font_stage", SCRIPT)
fonts = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fonts)
UNICODE = fonts.unicode_grapheme
REPLAY = None
if len(sys.argv) >= 7 and all(not arg.startswith("-") for arg in sys.argv[1:7]):
    REPLAY = tuple(Path(arg).resolve() for arg in sys.argv[1:7])
    del sys.argv[1:7]


class ScopedNoticeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()

    def put(self, name, raw):
        path = self.root / name
        path.write_bytes(raw)
        return path

    def test_reviewed_tool_lock_and_full_license_pins(self):
        recipe = {name: fonts.checked(fonts.RECIPE / name, record) for name, record in fonts.RECIPE_PINS.items()}
        canonical = fonts.archived_font_lock(recipe[fonts.LOCK])
        self.assertEqual(fonts.sha(canonical), "ef4132245ce69f1690a8420d98576d9b2da85a8d1de4d2863d4d2f60be810d2d")
        with self.assertRaisesRegex(ValueError, "Wrong reviewed canonical font lock"):
            fonts.archived_font_lock(b"{}")
        lock = json.loads(canonical)
        license_data = recipe[fonts.LICENSE]
        self.assertEqual(lock["license"]["sha256"], fonts.sha(license_data))
        self.assertIn(b"SIL OPEN FONT LICENSE Version 1.1", license_data)
        self.assertEqual(len(lock["fonts"]), 8)

    def test_exact_order_and_git_blob_identity_for_all_font_members(self):
        blocks, rows = [], []
        for index in range(8):
            data = b"wOF2fixture" + bytes([index])
            blocks.append(b'data:font/woff2;base64,' + base64.b64encode(data))
            rows.append({**fonts.pin(data), "path": f"src/fonts/open-sans-v27-latin-{index}.woff2",
                         "treeFileGitBlob": hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest()})
        scope = fonts.font_files(b" ".join(blocks), {"fonts": rows})
        self.assertEqual(len(scope), 8)
        with self.assertRaisesRegex(ValueError, "reviewed source bytes"):
            fonts.font_files(b" ".join(reversed(blocks)), {"fonts": rows})
        rows[0]["treeFileGitBlob"] = "0" * 40
        with self.assertRaisesRegex(ValueError, "Git blob"):
            fonts.font_files(b" ".join(blocks), {"fonts": rows})

    def test_only_css_notice_digest_changes(self):
        files = {name: ("sample " + name).encode() for name in (
            fonts.CSS, fonts.LEGAL, "embedded-console.js", "embedded-console.js.LEGAL.txt",
        )}
        for name, data in files.items():
            self.put(name, data)
        original = {name: fonts.sha(data) for name, data in files.items()}
        path = self.put(fonts.BUNDLE, json.dumps(original).encode())
        new = json.loads(fonts.unchanged_bundle(self.root, b"corrected notice")[fonts.BUNDLE])
        self.assertEqual(new, {**original, fonts.LEGAL: fonts.sha(b"corrected notice")})
        self.assertEqual(json.loads(path.read_bytes()), original)
        self.put(fonts.CSS, b"wrong CSS")
        with self.assertRaisesRegex(ValueError, "Stale original console receipt"):
            fonts.unchanged_bundle(self.root, b"corrected notice")

    def test_small_grapheme_exclusion_and_duplicate_notice(self):
        code = (
            b'0100..0101 ; Extend # example\n'
            b'0103..0104 ; SpacingMark # example\n'
            b'0105 ; Other # example\n'
        )
        generator = f'fetch("{UNICODE.UCD_URL}"); new Set([0x0103])'.encode()
        text, counts, skip = UNICODE.table(code, generator)
        self.assertEqual((text, counts, skip), (b"74,2,2,", (2, 2, 3), [259]))
        with self.assertRaisesRegex(ValueError, "already present"):
            fonts.append_unicode_notice(b"stale original LICENSE", {}, b"LICENSE")

    def test_scoped_output_not_full_and_recipe_attachment_is_deterministic(self):
        base = self.root / "TEST-ONLY-recipes.tar.gz"
        with tarfile.open(base, "w:gz", format=tarfile.USTAR_FORMAT) as tar:
            fonts.add(tar, "TEST-ONLY", 1, io.BytesIO(b"x"))
        digest = fonts.sha(base.read_bytes())
        proof = {"stockJs": fonts.pin(b"test JS"), "derivedLiteral": fonts.pin(b"test Unicode")}
        fmt = {"notIncluded": ["TEST ONLY"], "cldr": {"literal": {}}, "caridy": {"regex": {}},
               "unicode13": {"whitespaceLiterals": {}}}
        stubs = ({fonts.LEGAL: b"TEST ONLY"}, b"TEST ONLY NOTICE SOURCE", proof, fmt)
        inputs = (self.root, self.root, self.root, (self.root,) * 3)
        one, two = self.root / "one", self.root / "two"
        with patch.object(fonts, "scoped_runtime", return_value=stubs):
            self.assertFalse(fonts.stage(*inputs)["releaseReady"])
            incomplete = fonts.stage(*inputs, self.root / "scoped-only")
            self.assertNotIn("buildRecipes", incomplete)
            self.assertFalse((self.root / "scoped-only/build-recipes.tar.gz").exists())
            wrapped = fonts.stage(*inputs, one, base, digest)
            self.assertEqual(wrapped, fonts.stage(*inputs, two, base, digest))
            self.assertEqual(wrapped["baseRecipeContainer"],
                             {"inputSha256": digest, "completeSourceInventoryVerified": False})
            self.assertFalse(wrapped["releaseReady"])
            with self.assertRaisesRegex(ValueError, "did not match"):
                fonts.stage(*inputs, self.root / "bad", base, "0" * 64)
            self.assertFalse((self.root / "bad").exists())
            bad = self.put("TEST-ONLY-magic-without-tar.gz", b"\x1f\x8b\x08")
            with self.assertRaisesRegex(ValueError, "base recipe tar.gz"):
                fonts.stage(*inputs, self.root / "bad", bad, fonts.sha(bad.read_bytes()))
            self.assertFalse((self.root / "bad").exists())
            with self.assertRaisesRegex(ValueError, "must be new"):
                fonts.stage(*inputs, one, base, digest)
        out = one / "build-recipes.tar.gz"
        self.assertEqual(out.read_bytes(), (two / out.name).read_bytes())
        with tarfile.open(out) as tar:
            self.assertEqual(tar.getnames(), [fonts.SCOPED_NAME, fonts.BASE_NAME])
            self.assertEqual(tar.extractfile(fonts.BASE_NAME).read(), base.read_bytes())
            self.assertEqual(tar.extractfile(fonts.SCOPED_NAME).read(), stubs[1])

    def test_wrong_or_symlink_original_rejected_before_output(self):
        self.put(fonts.CSS, b"TEST ONLY wrong CSS")
        output = self.root / "out"
        with self.assertRaisesRegex(ValueError, "pinned regular file"):
            fonts.stage(self.root, self.root, self.root, (self.root,) * 3, output)
        self.assertFalse(output.exists())
        self.put("input.bin", b"x")
        (self.root / fonts.CSS).unlink()
        (self.root / fonts.CSS).symlink_to("input.bin")
        with self.assertRaisesRegex(ValueError, "pinned regular file"):
            fonts.stage(self.root, self.root, self.root, (self.root,) * 3, output)
        self.assertFalse(output.exists())

    @unittest.skipIf(REPLAY is None, "Exact stock and evidence supplied as the optional first six arguments")
    def test_exact_raw_runtime_replay_is_scoped_and_does_not_change_inputs(self):
        raw, ucd, package, cldr, caridy, locked_fmt = REPLAY
        originals = {name: (raw / name).read_bytes() for name in (
            fonts.CSS, fonts.JS, fonts.JS_LEGAL, fonts.LEGAL, fonts.NOTICE)}
        command = [sys.executable, "-I", "-B", SCRIPT, raw,
                   "--unicode-inputs", ucd, "--locked-find-cluster-break", package,
                   "--formatjs-evidence", cldr, "--caridy-evidence", caridy, "--locked-formatjs", locked_fmt]
        dry = subprocess.check_output([*command, "--dry-run"], cwd=self.root)
        self.assertEqual(list(self.root.iterdir()), [])
        out = self.root / "exact"
        result = subprocess.check_output([*command, "--output", out], cwd=self.root)
        archive = out / fonts.SCOPED_TAR
        replayed = subprocess.check_output([sys.executable, "-I", "-B", SCRIPT, raw, "--replay", archive], cwd=self.root)
        self.assertEqual(dry, result)
        self.assertEqual(replayed, result)
        expected = json.loads(result)
        self.assertFalse(expected["releaseReady"])
        self.assertEqual(expected["noticeSourceMember"], {
            "bytes": 696320, "name": fonts.SCOPED_NAME,
            "sha256": "2124d166bfbd62e575057745731f4422bc972080209265a93ef582b53b6efa8a",
        })
        self.assertEqual(expected["runtimeOverlay"][fonts.NOTICE]["sha256"],
                         "dedcb0a76799a5fa9b2b0d31ab02846c6493d47d3dd0b3b6c431d0019e7d9da6")
        with tarfile.open(archive) as tar:
            self.assertEqual(len(tar.getnames()), 40)
            for source, mapping in (
                (cldr, fonts.formatjs.OFFICIAL_MATERIALS),
                (caridy, fonts.formatjs.CARIDY_MATERIALS),
                (locked_fmt, fonts.formatjs.LOCKED_MATERIALS),
            ):
                for name, stored in mapping.items():
                    self.assertEqual(tar.extractfile("formatjs/" + stored).read(), (source / name).read_bytes())
            for name in (fonts.LEGAL, fonts.NOTICE, fonts.JS_LEGAL):
                self.assertEqual(tar.extractfile("original/" + name).read(), originals[name])
            for name in (fonts.LEGAL, fonts.NOTICE):
                encoded = (out / "runtime-overlay" / name).read_bytes()
                self.assertEqual(fonts.pin(encoded), expected["runtimeOverlay"][name])
            data = tar.extractfile("unicode/" + UNICODE.DATA).read()
            license_data = tar.extractfile("unicode/" + UNICODE.LICENSE).read()
            font_notice = tar.extractfile("intermediate/CONSOLE-NOTICES.Open-Sans.txt").read()
            table = tar.extractfile("unicode/grapheme-table.base36.txt").read()
            self.assertEqual(data, (ucd / UNICODE.DATA).read_bytes())
            self.assertEqual(license_data, (ucd / UNICODE.LICENSE).read_bytes())
            grapheme_notice = tar.extractfile("intermediate/CONSOLE-NOTICES.Open-Sans-Unicode17.txt").read()
            cldr_license = tar.extractfile("formatjs/cldr-46/LICENSE").read()
            caridy_license = tar.extractfile("formatjs/caridy-intl-datetimeformat-pattern/LICENSE").read()
            ucd13_license = tar.extractfile("formatjs/unicode-13.0.0/original-2020-LICENSE").read()
            final = (out / "runtime-overlay" / fonts.NOTICE).read_bytes()
            self.assertTrue(grapheme_notice.startswith(font_notice) and grapheme_notice.endswith(license_data))
            self.assertTrue(final.startswith(grapheme_notice) and final.endswith(caridy_license))
            self.assertEqual(final.count(cldr_license), 1)
            self.assertEqual(cldr_license, (cldr / fonts.formatjs.CLDR_LICENSE).read_bytes())
            self.assertEqual(caridy_license, (caridy / fonts.formatjs.CARIDY_LICENSE).read_bytes())
            self.assertEqual(ucd13_license, (cldr / fonts.formatjs.UCD13_LICENSE).read_bytes())
            self.assertTrue(ucd13_license.startswith(b"\xef\xbb\xbf"))
            self.assertEqual(final.count(ucd13_license), 1)
            self.assertEqual(sorted(row["codePoints"] for group in expected["unicode13WhitespaceLiterals"].values()
                                    for row in group.values()), [11, 11, 17])
            self.assertIn("Complete original Unicode 13.0.0 PropList.txt and UnicodeData.txt", expected["pending"])
            self.assertFalse(any(name.endswith(("/PropList.txt", "/UnicodeData.txt")) for name in tar.getnames()))
            self.assertEqual(originals[fonts.JS].count(table), 1)
            self.assertEqual(UNICODE.pins(table), UNICODE.LITERAL_PIN)
        for name, data in originals.items():
            self.assertEqual((raw / name).read_bytes(), data)
        self.assertFalse(any((out / "runtime-overlay" / name).exists() for name in (fonts.CSS, fonts.JS, fonts.JS_LEGAL)))

    @unittest.skipIf(REPLAY is None, "Exact stock and evidence supplied as the optional first six arguments")
    def test_replay_fails_for_omitted_or_modified_retained_evidence(self):
        raw, ucd, package, *fmt = REPLAY
        output = self.root / "recorded"
        fonts.stage(raw, ucd, package, tuple(fmt), output)
        _, members = fonts.read_scoped(output / fonts.SCOPED_TAR)
        modified = self.root / "tampered.tar"
        originals = [
            fonts.formatjs.OFFICIAL_MATERIALS[fonts.formatjs.FORMATJS_REVIEW],
            fonts.formatjs.CARIDY_MATERIALS[fonts.formatjs.CARIDY_REVIEW],
            fonts.formatjs.LOCKED_MATERIALS[fonts.formatjs.TIME],
        ]
        for path in ["formatjs/" + name for name in originals]:
            old = members.pop(path)
            with self.subTest(member=path):
                modified.write_bytes(fonts.scoped_archive(members))
                with self.assertRaisesRegex(ValueError, "Missing retained replay evidence"):
                    fonts.replay(raw, modified)
                members[path] = old[:-1] + bytes([old[-1] ^ 1])
                modified.write_bytes(fonts.scoped_archive(members))
                with self.assertRaisesRegex(ValueError, "Wrong pinned FormatJS evidence"):
                    fonts.replay(raw, modified)
            members[path] = old
        modified.write_bytes(fonts.scoped_archive({**members, "unexpected": b"test only"}))
        with self.assertRaisesRegex(ValueError, "does not match offline replay"):
            fonts.replay(raw, modified)

    @unittest.skipIf(REPLAY is None, "Exact Unicode data and stock JS are required for tamper checks")
    def test_official_data_license_generator_source_or_stock_drift_blocks_staging(self):
        raw, upstream, package, *fmt = REPLAY
        unicode_inputs = self.root / "unicode-inputs"
        locked = self.root / "package"
        # The exact pinned inputs are small; copy only tested members into a
        # private temp directory. The stock runtime is otherwise untouched.
        for source_root, target_root, files in (
            (upstream, unicode_inputs, UNICODE.PINNED), (package, locked, UNICODE.PACKAGE),
        ):
            for name in files:
                path = target_root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source_root / name, path)
        for directory, pinset in ((unicode_inputs, UNICODE.PINNED), (locked, UNICODE.PACKAGE)):
            for name in pinset:
                path = directory / name
                old = path.read_bytes()
                with self.subTest(path=name):
                    path.write_bytes(old[:-1] + bytes([old[-1] ^ 1]))
                    with self.assertRaisesRegex(ValueError, "Wrong pinned Unicode evidence"):
                        fonts.stage(raw, unicode_inputs, locked, tuple(fmt), self.root / "must-not-exist")
                    self.assertFalse((self.root / "must-not-exist").exists())
                    path.write_bytes(old)
        wrong_js = self.root / fonts.JS
        data = (raw / fonts.JS).read_bytes()
        wrong_js.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
        with self.assertRaisesRegex(ValueError, "Wrong pinned Unicode evidence"):
            UNICODE.verify(unicode_inputs, locked, wrong_js)

    @unittest.skipIf(REPLAY is None, "Exact CLDR/Caridy/FormatJS inputs are required for tamper checks")
    def test_cldr_data_or_permission_and_caridy_credit_tampering_fails_closed(self):
        raw, ucd, package, cldr, caridy, locked = REPLAY
        copies = (self.root / "cldr", self.root / "caridy", self.root / "locked")
        for source, target, pins in zip((cldr, caridy, locked), copies, (
            fonts.formatjs.FORMATJS_ORIGINAL, fonts.formatjs.CARIDY, fonts.formatjs.LOCKED,
        ), strict=True):
            for name in pins:
                path = target / name
                path.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source / name, path)
        for root, *members in (
            (copies[0], fonts.formatjs.CLDR_LICENSE, fonts.formatjs.CLDR_DATA, fonts.formatjs.UCD13_LICENSE,
             fonts.formatjs.FORMATJS_REVIEW),
            (copies[1], fonts.formatjs.CARIDY_LICENSE, fonts.formatjs.CARIDY_ORIGINAL, fonts.formatjs.CARIDY_REVIEW),
            (copies[2], fonts.formatjs.DATE, fonts.formatjs.TIME, fonts.formatjs.SPACE, fonts.formatjs.WHITE),
        ):
            for name in members:
                with self.subTest(path=name):
                    path = root / name
                    old = path.read_bytes()
                    path.write_bytes(old[:-1] + bytes([old[-1] ^ 1]))
                    with self.assertRaisesRegex(ValueError, "Wrong pinned FormatJS evidence"):
                        fonts.stage(raw, ucd, package, copies, self.root / "must-not-exist")
                    self.assertFalse((self.root / "must-not-exist").exists())
                    path.write_bytes(old)


if __name__ == "__main__":
    unittest.main()
