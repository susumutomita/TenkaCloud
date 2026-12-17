#!/usr/bin/env python3
"""Small offline contract fixtures. No hosted builds, network, or repo writes."""
from copy import deepcopy
import io
import lzma
from pathlib import Path
from tempfile import TemporaryDirectory
import tarfile
import unittest
from unittest.mock import patch

import assemble_debian as entry
from guest_notices import check_dpkg, readpath
from source_pins import (_jammy_gpgv_cleartext, _noble_gpgv_cleartext, canonical, checked_index, descriptor_check, digest,
                         package_plan, poolpath, validate_metadata)


class DebianMaterials(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw, cls.lock, cls.rows, cls.locks, cls.profile = entry.inputs()

    def test_replaces_installer_exactly(self):
        self.assertEqual(entry.report()["expectedFiles"], 556)
        self.assertEqual(self.profile["profile"], "debian-awscli-2.23.6-1-arm64")
        self.assertFalse(self.profile["releaseReady"])
        self.assertFalse(any(x.encode() in self.locks["source-inputs.json"] for x in entry.LEGACY_ORIGINS))
        self.assertFalse(any(x.encode() in self.locks["notice-inputs.json"] for x in entry.LEGACY_ORIGINS))
        self.assertEqual(len(self.rows), 81)
        self.assertEqual(len(self.lock["source"]["packages"]), 28)
        self.assertEqual(sum(x["bytes"] for x in self.rows.values()), 66929660)

    def test_reject_missing_extra_and_wrong_source_versions(self):
        mutations = (
            lambda p: p["candidate"].pop("docutils-common"),
            lambda p: p["candidate"]["awscli"].update(sourcePin=["awscli", "2.31.0"]),
            lambda p: p["source"]["packages"]["awscli"]["files"].pop(),
            lambda p: p["candidate"]["awscli"].update(url=p["candidate"]["awscli"]["url"].replace(
                "snapshot.debian.org", "example.invalid")),
        )
        for mutate in mutations:
            count = deepcopy(self.lock)
            mutate(count)
            with self.assertRaises(ValueError):
                package_plan(count)

    def test_dsc_checks_all_bytes_and_version(self):
        data = b"fixture"
        received = (
            "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\n"
            "Format: 3.0 (quilt)\nSource: fixture\nVersion: 1.0-1\nChecksums-Sha256:\n "
            + digest(data) + " 7 fixture_1.0.orig.tar.gz\n-----BEGIN PGP SIGNATURE-----\n"
        ).encode()
        packages = {"fixture/fixture_1.0.orig.tar.gz":{"bytes":7,"sha256":digest(data)}}
        descriptor_check(received, "fixture", {"version":"1.0-1"}, packages)
        for modified in [received.replace(b" 7 ", b" 8 "), received.replace(b"1.0-1", b"1.0-2")]:
            with self.assertRaises(ValueError):
                descriptor_check(modified, "fixture", {"version":"1.0-1"}, packages)

    def test_tar_first_entries_and_determinism(self):
        # Pure offline stream fixture. Hashes are real for fixture bytes, and a
        # separate assertion retains the *actual* profile+lock. No validation bypass
        # or fixture flags are exposed by the entry point.
        payload = b"test-only host tool"
        tools = {"fixture.tar.gz": {"bytes":len(payload), "sha256":digest(payload)}}
        lock_data = self.raw, self.lock, {}, {}, self.profile
        hashes = []
        for _ in range(2):
            sink = io.BytesIO()
            with tarfile.open(fileobj=sink, mode="w|", format=tarfile.USTAR_FORMAT) as out, \
                    patch.object(entry, "TOOL_PINS", tools), patch.object(entry.core, "assemble"):
                entry.stream(entry.CountingTar(out), lambda n,r:payload, lock_data,
                             Path("."), Path("."), {"Sources.xz":b"fixture"}, b"fixture")
            hashes.append(digest(sink.getvalue()))
            with tarfile.open(fileobj=io.BytesIO(sink.getvalue())) as t:
                self.assertEqual(t.getnames()[:2], ["pins/profile.json", "pins/"+entry.LOCK_FILE])
                self.assertEqual(t.extractfile("pins/profile.json").read(), canonical(self.profile))
                self.assertEqual(t.extractfile("pins/"+entry.LOCK_FILE).read(), self.raw)
        self.assertEqual(*hashes)

    def test_binary_version_cannot_change_in_overlay(self):
        stock = "".join(f"ii \t{n}\t{v}\tarm64\t{s}\t{v}\n" for n,s,v in self.lock["image"]["installedPackages"])
        delta = "".join(f"ii \t{n}\t{p['Version']}\t{p['Architecture']}\t" + "\t".join(p["sourcePin"]) + "\n"
                        for n,p in self.lock["candidate"].items())
        self.assertEqual(len(check_dpkg(stock, stock+delta, self.lock)), 186)
        with self.assertRaises(ValueError):
            check_dpkg(stock, stock.replace("apt\t3.0.4", "apt\t3.0.5", 1)+delta, self.lock)
        with self.assertRaises(ValueError):
            check_dpkg(stock, stock+delta.replace("2.23.6-1", "2.31.0"), self.lock)

    def test_guest_license_resolution_is_rooted(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            d = root/"usr/share/doc/fixture"
            d.mkdir(parents=True)
            (root/"usr/share/common-licenses").mkdir()
            (root/"usr/share/common-licenses/Test").write_bytes(b"test text")
            (d/"copyright").symlink_to("/usr/share/common-licenses/Test")
            self.assertEqual(readpath(root, "/usr/share/doc/fixture/copyright"),
                             ("usr/share/common-licenses/Test", b"test text"))
            (d/"copyright").unlink()
            (d/"copyright").symlink_to("../../../../../outside")
            with self.assertRaises(ValueError):
                readpath(root, "/usr/share/doc/fixture/copyright")


    def test_signed_index_cross_check_catches_drift(self):
        p = self.lock["candidate"]["awscli"]
        row = self.lock["source"]["packages"]["awscli"]
        directory = poolpath(row["files"][0]["url"]).rsplit("/", 1)[0]
        sources = lzma.compress((
            "Package: awscli\nVersion: 2.23.6-1\nDirectory: "+directory+"\nChecksums-Sha256:\n" +
            "".join(f" {x['sha256']} {x['bytes']} {x['url'].rsplit('/',1)[-1]}\n" for x in row["files"])
        ).encode())
        packages = lzma.compress((
            "Package: awscli\nVersion: 2.23.6-1\nArchitecture: all\n" +
            f"Size: {p['Size']}\nSHA256: {p['SHA256']}\nFilename: {poolpath(p['url'])}\n"
        ).encode())
        index = {"Sources.xz":{"bytes":len(sources),"sha256":digest(sources)},
                 "Packages.xz":{"bytes":len(packages),"sha256":digest(packages)}}
        release = ("Suite: stable\nCodename: trixie\nSHA256:\n"
                   f" {digest(sources)} {len(sources)} main/source/Sources.xz\n"
                   f" {digest(packages)} {len(packages)} main/binary-arm64/Packages.xz\n")
        lock = {"source":{"packages":{"awscli":row}}, "candidate":{"awscli":p}}
        with patch("source_pins.INDEX", index):
            validate_metadata(lock, release, sources, packages)
            with self.assertRaises(ValueError):
                validate_metadata(lock, release, sources, packages+b"tampered")
            other = deepcopy(lock)
            other["candidate"]["awscli"]["sourcePin"] = ["awscli","2.31.0"]
            with self.assertRaises(ValueError):
                validate_metadata(other, release, sources, packages)

    def test_explicit_verifier_and_no_fallback(self):
        fixtures = {"InRelease": b"immutable signed release", "Sources.xz": b"sources", "Packages.xz": b"packages"}
        pins = {k: {"bytes": len(v), "sha256": digest(v)} for k,v in fixtures.items()}
        caller = lambda **kw: checked_index(lambda name, _pin: fixtures[name], self.lock, Path("/guest/keys"), **kw)
        with patch("source_pins.INDEX", pins), patch("source_pins.validate_metadata") as checked, \
                patch("source_pins._sqv_cleartext", return_value="sqv-verified") as sqv, \
                patch("source_pins._noble_gpgv_cleartext", return_value="gpgv-verified") as gpgv:
            self.assertEqual(caller(), fixtures)
            sqv.assert_called_once_with(fixtures["InRelease"], Path("/guest/keys"))
            gpgv.assert_not_called()
            checked.assert_called_with(self.lock, "sqv-verified", fixtures["Sources.xz"], fixtures["Packages.xz"])
            sqv.reset_mock()
            option = Path("/runner/gpgv")
            self.assertEqual(caller(noble_gpgv=option), fixtures)
            gpgv.assert_called_once_with(fixtures["InRelease"], Path("/guest/keys"), option)
            checked.assert_called_with(self.lock, "gpgv-verified", fixtures["Sources.xz"], fixtures["Packages.xz"])
            sqv.assert_not_called()
            gpgv.side_effect = ValueError("gpgv rejects")
            with self.assertRaisesRegex(ValueError, "gpgv rejects"):
                caller(noble_gpgv=option)
            sqv.assert_not_called()
            gpgv.reset_mock()
            sqv.side_effect = ValueError("sqv rejects")
            with self.assertRaisesRegex(ValueError, "sqv rejects"):
                caller()
            gpgv.assert_not_called()

    def test_noble_verifier_only_accepts_the_fixed_binary_on_noble_arm64(self):
        raw,keys,exe = b"fixture",Path("/guest/keys"),Path("/runner/gpgv")
        with patch("source_pins._noble_arm64", return_value=False), \
                patch("verify_debian_release_gpgv.verified_cleartext") as verify_installed:
            with self.assertRaisesRegex(ValueError, "requires Ubuntu 24.04 ARM64"):
                _noble_gpgv_cleartext(raw, keys, exe)
            verify_installed.assert_not_called()
        with patch("source_pins._noble_arm64", return_value=True), \
                patch("verify_debian_release_gpgv.verified_cleartext", return_value="verified") as verify_installed:
            self.assertEqual(_noble_gpgv_cleartext(raw, keys, exe),"verified")
            verify_installed.assert_called_once_with(raw, keys, gpgv=exe,
                expected_binary_sha256="aa64c9711950d5f6fe3bbc7aecb0fb661e7f57b255939991eb541e0346e2ae25")

    def test_jammy_selection_is_explicit_and_never_falls_back(self):
        fixtures = {"InRelease": b"immutable signed release", "Sources.xz": b"sources", "Packages.xz": b"packages"}
        pins = {k: {"bytes": len(v), "sha256": digest(v)} for k,v in fixtures.items()}
        exe = Path("/runner/gpgv")
        keys = Path("/guest/keys")
        with patch("source_pins.INDEX", pins), patch("source_pins.validate_metadata") as checked,                 patch("source_pins._sqv_cleartext") as sqv, patch("source_pins._noble_gpgv_cleartext") as noble,                 patch("source_pins._jammy_gpgv_cleartext", return_value="jammy-verified") as jammy:
            def call(**kw):
                return checked_index(lambda name, _:fixtures[name],self.lock,keys,**kw)
            self.assertEqual(call(jammy_gpgv=exe), fixtures)
            jammy.assert_called_once_with(fixtures["InRelease"],keys,exe)
            checked.assert_called_once_with(self.lock,"jammy-verified",fixtures["Sources.xz"],fixtures["Packages.xz"])
            jammy.side_effect = ValueError("Jammy verification failed")
            with self.assertRaisesRegex(ValueError,"Jammy verification failed"):
                call(jammy_gpgv=exe)
            with self.assertRaisesRegex(ValueError,"at most one"):
                call(jammy_gpgv=exe,noble_gpgv=exe)
            sqv.assert_not_called()
            noble.assert_not_called()

    def test_jammy_requires_its_own_host_exact_binary_and_banner(self):
        raw,keys,exe = b"fixture",Path("/guest/keys"),Path("/runner/gpgv")
        with patch("source_pins._jammy_arm64",return_value=False),                 patch("verify_debian_release_gpgv.verified_cleartext") as verify_installed:
            with self.assertRaisesRegex(ValueError,"requires Ubuntu 22.04 ARM64"):
                _jammy_gpgv_cleartext(raw,keys,exe)
            verify_installed.assert_not_called()
        with patch("source_pins._jammy_arm64",return_value=True),                 patch("verify_debian_release_gpgv.verified_cleartext",return_value="verified") as verify_installed:
            self.assertEqual(_jammy_gpgv_cleartext(raw,keys,exe),"verified")
            verify_installed.assert_called_once_with(raw,keys,gpgv=exe,expected_banner="gpgv (GnuPG) 2.2.27",
                expected_binary_sha256="e8bad70745029fb1e2dc7edfa98cfd68bd6b551e14b1920fbb3d5efeffc01722")

    def test_strict_pool_url(self):
        url = self.lock["candidate"]["awscli"]["url"]
        self.assertTrue(poolpath(url).endswith("awscli_2.23.6-1_all.deb"))
        for bad in ["../", "%2f../", "%2e%2e/", "%5c"]:
            with self.assertRaises(ValueError):
                poolpath(url.replace("/main/", "/main/"+bad))


if __name__ == "__main__":
    unittest.main()
