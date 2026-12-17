import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

script = Path(__file__).with_name("prepare-arm64-pages-release.py")
spec = importlib.util.spec_from_file_location("arm64_release", script)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def source(root, extra=None):
    file = root / "release.tar.gz"
    with tarfile.open(file, "w:gz") as archive:
        for name in ["release-manifest.json", "runtime/arm64-practice.mjs"]:
            payload = b"fixture only"
            member = tarfile.TarInfo(name)
            member.size = len(payload)
            archive.addfile(member, io.BytesIO(payload))
        if extra:
            archive.addfile(extra, io.BytesIO(b"unwanted") if extra.isfile() else None)
    return file


class Arm64Release(unittest.TestCase):
    def test_pinned_archive_is_staged(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            archive = source(root)
            output = root / "output"
            module.prepare(archive, module.sha256(archive), output)
            self.assertEqual((output / "runtime/arm64-practice.mjs").read_text(), "fixture only")
            with self.assertRaisesRegex(ValueError, "must be new"):
                module.prepare(archive, module.sha256(archive), output)

    def test_denies_archive_or_entry_that_does_not_match_contract(self):
        for tag in ("bad-hash", "link", "absolute", "outside", "duplicate"):
            with self.subTest(tag=tag), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                member = None
                if tag == "link":
                    member = tarfile.TarInfo("runtime/link")
                    member.type = tarfile.SYMTYPE
                    member.linkname = "/etc/passwd"
                if tag in ("absolute", "outside", "duplicate"):
                    names = {"absolute":"/etc/passwd", "outside":"runtime/../outside", "duplicate":"runtime/arm64-practice.mjs"}
                    member = tarfile.TarInfo(names[tag])
                    member.size = len(b"unwanted")
                archive = source(root, member)
                with self.assertRaises(ValueError):
                    module.prepare(archive, "0" * 64 if tag == "bad-hash" else module.sha256(archive), root / "output")
                self.assertFalse((root / "output").exists())


if __name__ == "__main__":
    unittest.main()
