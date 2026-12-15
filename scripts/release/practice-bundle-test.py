"""Offline checks for exact release receipts, archive allowlisting and the publisher guard."""

import importlib.util
import json
import io
import os
import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

here = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("practice_bundle", here / "practice-bundle.py")
bundle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bundle)


class PracticeReleaseTests(unittest.TestCase):
    def test_deterministic_pack_round_trip_and_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "release").mkdir()
            one = root / "release" / "first"
            one.write_text("practice")
            a, b = root / "a.tar.gz", root / "b.tar.gz"
            bundle.normalized_pack(a, root, "release")
            os.utime(one, (100, 100))
            bundle.normalized_pack(b, root, "release")
            receipt = {"bytes": a.stat().st_size, "sha256": bundle.digest(a)}
            bundle.verify_file(b, receipt)
            bundle.unpack(b, root / "extracted", {"release"}, 50)
            self.assertEqual((root / "extracted/release/first").read_text(), "practice")
            with self.assertRaises(ValueError):
                bundle.verify_file(b, {"bytes": 2, "sha256": receipt["sha256"]})

    def test_rejects_unknown_directories_special_files_and_duplicate_members(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / "bad.tar.gz"
            for names, link in [(["qa/blob"], False), (["release/link"], True),
                                (["release/asset", "release/asset"], False)]:
                with tarfile.open(archive, "w:gz") as tar:
                    for name in names:
                        member = tarfile.TarInfo(name)
                        if link:
                            member.type = tarfile.SYMTYPE
                            member.linkname = "test"
                            tar.addfile(member)
                        else:
                            member.size = 1
                            tar.addfile(member, io.BytesIO(b"a"))
                target = root / f"unpacked-{len(list(root.iterdir()))}"
                with self.assertRaises(ValueError):
                    bundle.unpack(archive, target, {"release"}, 10)

    def test_publish_repeat_and_collision(self):
        publisher = here / "publish-practice-bundle.sh"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            asset = root / "payload"
            asset.write_bytes(b"approved immutable distribution")
            digest = bundle.digest(asset)
            name = f"keep-it-cold-practice-inputs-{digest}.tar.gz"
            asset = asset.rename(root / name)
            commit = "a" * 40
            receipt = root / "request.json"
            receipt.write_text(json.dumps({"expected": {"bytes": asset.stat().st_size, "sha256": digest}}))
            tag = f"keep-it-cold-practice-{digest}"
            release = {
                "tag_name": tag, "target_commitish": commit, "draft": True,
                "assets": [{"name": name, "digest": f"sha256:{digest}", "size": asset.stat().st_size,
                            "state": "uploaded"}],
            }
            (root / "draft.json").write_text(json.dumps(release))
            (root / "gh").write_text("""#!/bin/bash
set -euo pipefail
case "$1/${2:-}" in
  api/--paginate)
    [[ ! -e "$FIXTURE/api-error" ]] || exit 2
    if [[ -e "$FIXTURE/remote" ]]; then cat "$FIXTURE/remote"; fi
    exit 0
    ;;
  release/create)
    [[ " $* " == *" --draft "* && " $* " == *" --latest=false "* ]]
    cp "$FIXTURE/draft.json" "$FIXTURE/remote"
    echo create >>"$FIXTURE/actions"
    ;;
  release/edit)
    [[ " $* " == *" --draft=false "* && " $* " == *" --latest=false "* ]]
    jq '.draft=false' "$FIXTURE/draft.json" >"$FIXTURE/remote"
    echo publish >>"$FIXTURE/actions"
    ;;
  *) exit 99 ;;
esac
""")
            (root / "curl").write_text("""#!/bin/bash
set -euo pipefail
while [[ "$1" != --output ]]; do shift; done
cp "$ASSET" "$2"
""")
            (root / "gh").chmod(0o755)
            (root / "curl").chmod(0o755)
            env = {**os.environ, "GITHUB_REPOSITORY": "susumutomita/TenkaCloud",
                   "GITHUB_REF": "refs/heads/main", "GITHUB_EVENT_NAME": "push",
                   "GITHUB_SHA": commit, "FIXTURE": tmp, "ASSET": str(asset),
                   "PATH": f"{root}:{os.environ['PATH']}"}
            cmd = ["bash", str(publisher), str(root), str(receipt)]
            probe = ["bash", str(publisher), "--probe", str(receipt)]
            self.assertEqual(subprocess.run(probe, capture_output=True, env=env).returncode, 44)
            self.assertFalse((root / "actions").exists())
            (root / "api-error").touch()
            refusal = subprocess.run(probe, capture_output=True, env=env)
            self.assertNotIn(refusal.returncode, (0, 44))
            self.assertFalse((root / "actions").exists())
            (root / "api-error").unlink()
            for _ in range(2):
                done = subprocess.run(cmd, capture_output=True, env=env)
                self.assertEqual(done.returncode, 0, done.stderr.decode())
            done = subprocess.run(probe, capture_output=True, env=env)
            self.assertEqual(done.returncode, 0, done.stderr.decode())
            self.assertEqual((root / "actions").read_text(), "create\npublish\n")
            release["assets"][0]["digest"] = "sha256:" + "1" * 64
            (root / "remote").write_text(json.dumps(release))
            refused = subprocess.run(cmd, capture_output=True, env=env)
            self.assertNotEqual(refused.returncode, 0)
            self.assertEqual((root / "actions").read_text(), "create\npublish\n")

    def test_preflight_refuses_the_pages_selector_in_the_same_release_change(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = {**os.environ, "GIT_AUTHOR_NAME": "Fixture", "GIT_AUTHOR_EMAIL": "fixture@example.test",
                   "GIT_COMMITTER_NAME": "Fixture", "GIT_COMMITTER_EMAIL": "fixture@example.test",
                   "GITHUB_OUTPUT": str(root / "output")}
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, env=env, text=True).strip()
            git("init", "-q")
            git("commit", "-q", "--allow-empty", "-m", "base")
            base = git("rev-parse", "HEAD")
            for name in ("scripts/release/practice-release-request.json", "scripts/landing/stamp-pages-assets.sh"):
                file = root / name
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text("fixture")
                git("add", name)
            git("commit", "-q", "-m", "attempt concurrent release and Pages promotion")
            result = subprocess.run(["bash", str(here / "practice-preflight.sh"), "pull_request", base],
                                    cwd=root, env=env, capture_output=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn(b"before changing the Pages selector", result.stderr)

    def test_later_main_push_reconciles_the_exact_queued_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = {**os.environ, "GIT_AUTHOR_NAME": "Fixture", "GIT_AUTHOR_EMAIL": "fixture@example.test",
                   "GIT_COMMITTER_NAME": "Fixture", "GIT_COMMITTER_EMAIL": "fixture@example.test",
                   "GITHUB_OUTPUT": str(root / "output")}
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=root, env=env, text=True).strip()
            git("init", "-q")
            request = root / "scripts/release/practice-release-request.json"
            request.parent.mkdir(parents=True)
            request.write_text(json.dumps({"expected": {"bytes": 4, "sha256": "a" * 64}}))
            git("add", str(request))
            git("commit", "-q", "-m", "approve exact release input")
            intended = git("rev-parse", "HEAD")
            (root / "unrelated.txt").write_text("A later push must not cancel the queued release.")
            git("add", "unrelated.txt")
            git("commit", "-q", "-m", "unrelated change")
            result = subprocess.run(["bash", str(here / "practice-preflight.sh"), "push", intended],
                                    cwd=root, env=env, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stderr.decode())
            self.assertEqual((root / "output").read_text(), f"revision={intended}\n")

            # A proposed replacement must not drop the queued source before
            # its predecessor is obtainable via the public release URL.
            mock = root / "curl"
            mock.write_text("#!/bin/bash\nexit 22\n")
            mock.chmod(0o755)
            shutil.copyfile(here / "verify-public-practice-asset.sh",
                            request.with_name("verify-public-practice-asset.sh"))
            request.write_text(json.dumps({"expected": {"bytes": 4, "sha256": "b" * 64}}))
            git("add", str(request))
            git("commit", "-q", "-m", "replace release request")
            reply = subprocess.run(["bash", str(here / "practice-preflight.sh"), "pull_request", intended],
                                   cwd=root, env={**env, "PATH": f"{root}:{env['PATH']}"}, capture_output=True)
            self.assertEqual(reply.returncode, 22, reply.stderr.decode())

    def test_example_requires_reviewed_pins(self):
        path = here / "practice-release-request.example.json"
        with self.assertRaisesRegex(ValueError, "Invalid archive size"):
            bundle.load_request(path)

    def test_publisher_cannot_run_on_a_pull_request_or_another_repo(self):
        publisher = here / "publish-practice-bundle.sh"
        invalid = [
            {"GITHUB_EVENT_NAME": "pull_request"},
            {"GITHUB_REPOSITORY": "example/fork"},
            {"GITHUB_REF": "refs/heads/other"},
        ]
        for patch in invalid:
            env = {**os.environ, "GITHUB_REPOSITORY": "susumutomita/TenkaCloud",
                   "GITHUB_REF": "refs/heads/main", "GITHUB_EVENT_NAME": "push",
                   "GITHUB_SHA": "a" * 40, **patch}
            process = subprocess.run(["bash", str(publisher)], env=env, capture_output=True)
            self.assertEqual(process.returncode, 1)
            self.assertEqual(process.stderr, b"")


if __name__ == "__main__":
    unittest.main()
