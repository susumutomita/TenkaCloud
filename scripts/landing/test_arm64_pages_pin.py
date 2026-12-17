"""Exercise the Pages entrypoint with tiny offline ARM64 and fallback fixtures."""

import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
LEGACY = "eef606196e17ed5e9d3e68e3fd123c733e496f578c3d2508872c4f6a8fbe3364"
RELEASES = "https://github.com/susumutomita/TenkaCloud/releases/download"
LEGACY_URL = f"{RELEASES}/keep-it-cold-practice-{LEGACY}/keep-it-cold-practice-inputs-{LEGACY}.tar.gz"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def add(archive, name, data):
    item = tarfile.TarInfo(name)
    item.size = len(data)
    archive.addfile(item, io.BytesIO(data))


class Arm64PagesPin(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.pin = self.root / "scripts/landing/keep-it-cold-arm64-pin.json"
        self.mock = self.root / "mock"
        self.mock.mkdir()
        self.work = self.root / "work"
        self.work.mkdir()
        self.env = {"PATH": f"{self.mock}:{os.environ['PATH']}", "TMPDIR": str(self.work)}
        inputs = [HERE / name for name in (
            "stamp-pages-assets.sh", "fetch-arm64-pages-release.py", "prepare-arm64-pages-release.py",
            "stage-arm64-pages-release.mjs",
        )]
        inputs.append(ROOT / "examples/keep-it-cold/practice/arm64-practice-payload.mjs")
        for source in inputs:
            target = self.root / source.relative_to(ROOT)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
        bundle = self.root / "examples/keep-it-cold/practice/bundle-console.sh"
        bundle.write_text('set -eu\n[[ "$1" == --source-archive && -s "$2" ]]\nmkdir -p "$3"\n')
        (bundle.parent / "guest").mkdir()
        inner = io.BytesIO()
        with tarfile.open(fileobj=inner, mode="w:gz") as archive:
            add(archive, "runtime-source/simulator-4e8a224.tar.gz", b"fallback source")
        with tarfile.open(self.mock / "legacy.tar.gz", "w:gz") as archive:
            for name in ("release", "release-sources"):
                item = tarfile.TarInfo(name)
                item.type = tarfile.DIRTYPE
                item.mode = 0o755
                archive.addfile(item)
            add(archive, "release/check", b"fallback files")
            add(archive, "release-sources/corresponding-sources.part-00", inner.getvalue())

        # Only the legacy 241 MiB network asset/digest is stubbed. ARM64
        # byte limits, checksum, extraction and stamp input are verified.
        tools = f"""#!{sys.executable}
import json, os, re, subprocess, sys
from pathlib import Path
mock = Path(__file__).absolute().parent
cmd, *args = sys.argv
tool = Path(cmd).name
def record(data):
    with (mock / "log").open("a") as log:
        print(json.dumps(data), file=log)

if tool == "curl":
    record(["curl", args[-1]])
    if "--output" in args:
        assert args[-1] == {LEGACY_URL!r}
        Path(args[args.index("--output") + 1]).write_bytes((mock / "legacy.tar.gz").read_bytes())
    else:
        assert args[0] == "-q" and args[args.index("--proto") + 1] == "=https"
        assert args[args.index("--proto-redir") + 1] == "=https"
        assert args[args.index("--max-time") + 1] == "240"
        assert re.fullmatch({RELEASES!r} + r"/keep-it-cold-arm64-([a-f0-9]{{64}})/keep-it-cold-arm64-inputs-\\1.tar.gz", args[-1])
        sys.stdout.buffer.write((mock / "arm64.tar.gz").read_bytes())
elif tool == "wc":
    assert args == ["-c"] and sys.stdin.buffer.read() == (mock / "legacy.tar.gz").read_bytes()
    print(241647576)
elif tool == "sha256sum":
    expected, file = sys.stdin.read().split()
    assert args == ["--check"] and expected == {LEGACY!r}
    assert Path(file).read_bytes() == (mock / "legacy.tar.gz").read_bytes()
elif tool == "go":
    assert args == ["env", "GOROOT"]
    print(mock)
elif tool == "bun":
    assert args == ["run", "stamp:landing-assets"]
    legacy = Path(os.environ["KEEP_IT_COLD_PAGES_INPUT"])
    assert (legacy / "release/check").read_bytes() == b"fallback files"
    tree = os.environ.get("KEEP_IT_COLD_PAGES_ARM64_INPUT")
    pin = os.environ.get("KEEP_IT_COLD_PAGES_ARM64_SHA256")
    if tree:
        assert Path(tree).parent != legacy
        subprocess.run(["node", "--input-type=module", "-e",
                        "import {{readArm64PagesRelease}} from './scripts/landing/stage-arm64-pages-release.mjs'; "
                        "readArm64PagesRelease(process.argv[1], process.argv[2]);", tree, pin], check=True)
    record(["stamp", bool(tree), pin])
else:
    raise AssertionError(tool)
"""
        for name in ("curl", "wc", "sha256sum", "go", "bun"):
            tool = self.mock / name
            tool.write_text(tools)
            tool.chmod(0o700)

    def build(self, **variables):
        log = self.mock / "log"
        log.write_text("")
        output = subprocess.run(["bash", "scripts/landing/stamp-pages-assets.sh"], cwd=self.root,
                                env={**self.env, **variables}, capture_output=True, text=True)
        self.assertFalse(list(self.work.iterdir()), "temporary build files survived")
        return output, [json.loads(line) for line in log.read_text().splitlines()]

    def create_arm64_pin(self):
        tree = self.root / "fixture"
        code = """
            import {requiredArm64PagesFiles, createArm64PagesManifest} from './scripts/landing/stage-arm64-pages-release.mjs';
            import {arm64PayloadFileLimits} from './examples/keep-it-cold/practice/arm64-practice-payload.mjs';
            import {createHash} from 'node:crypto';
            import {mkdirSync, writeFileSync} from 'node:fs';
            import {dirname, join} from 'node:path';
            const [root] = process.argv.slice(1);
            const bytes = Buffer.from("fixture only");
            const hash = bytes => createHash("sha256").update(bytes).digest("hex");
            const part = hash(bytes);
            const partInfo = {sha256: part, bytes: bytes.length, parts: [part]};
            const payload = JSON.stringify({format: "aws-dist.tar.gz" in arm64PayloadFileLimits ? 1 : 2,
                files: Object.fromEntries(Object.keys(arm64PayloadFileLimits).map(k => [k, partInfo]))});
            const source = JSON.stringify({format: 1, archiveSha256: part,
                parts: [{file: "source.part-000", sha256: part}]});
            const paths = new Map(requiredArm64PagesFiles.map(name => [name, bytes]));
            paths.set("runtime/arm64-assets.json", payload);
            paths.set("runtime/runtime-pin.mjs", "export const manifestPin = " +
                JSON.stringify({bytes: Buffer.byteLength(payload), sha256: hash(payload)}) + ";\\n");
            paths.set(`runtime/parts/${part}.bin`, bytes);
            paths.set("disk/arm64-disk-manifest.json", JSON.stringify({byteLength: bytes.length, hashes: [part]}));
            paths.set(`disk/arm64-parts/${part}.part`, bytes);
            paths.set("sources/manifest.json", source);
            paths.set("sources/source.part-000", bytes);
            for(const [name, data] of paths) {
                const path = join(root, name);
                mkdirSync(dirname(path), {recursive: true});
                writeFileSync(path, data);
            }
            console.log(createArm64PagesManifest(root).sha256);
        """
        manifest = subprocess.check_output(["node", "--input-type=module", "-e", code, str(tree)],
                                           cwd=self.root, text=True).strip()
        archive = self.mock / "arm64.tar.gz"
        with tarfile.open(archive, "w:gz", format=tarfile.USTAR_FORMAT) as tar:
            for file in sorted(path for path in tree.rglob("*") if path.is_file()):
                add(tar, str(file.relative_to(tree)), file.read_bytes())
        data = archive.read_bytes()
        return {"format": 1, "bytes": len(data), "sha256": sha(data), "manifestSha256": manifest}

    def test_absent_ignores_ambient_arm64_config_and_preserves_fallback(self):
        output, log = self.build(KEEP_IT_COLD_PAGES_ARM64_INPUT="/unreviewed",
                                 KEEP_IT_COLD_PAGES_ARM64_SHA256="unreviewed")
        self.assertEqual(output.returncode, 0, output.stderr)
        self.assertEqual(log, [["curl", LEGACY_URL], ["stamp", False, None]])

    def test_malformed_or_symlink_pin_stops_before_any_download(self):
        pin_with_url = json.dumps({**self.create_arm64_pin(), "url": "https://example.invalid"})
        for text in ("{}", '{"format":1,"format":1}', pin_with_url, "false", "x" * 1025):
            self.pin.write_text(text)
            output, log = self.build()
            self.assertNotEqual(output.returncode, 0)
            self.assertIn("ARM64 Pages build refused", output.stderr)
            self.assertEqual(log, [])
        self.pin.unlink()
        self.pin.symlink_to(self.root / "missing")
        output, log = self.build()
        self.assertNotEqual(output.returncode, 0)
        self.assertEqual(log, [])

    def test_wrong_hash_size_or_manifest_stops_before_fallback(self):
        pin = self.create_arm64_pin()
        for key, value, message in (
            ("bytes", pin["bytes"] - 1, "exceeds pinned size"),
            ("bytes", pin["bytes"] + 1, "did not reach pinned size"),
            ("sha256", "0" * 64, "archive checksum mismatch"),
            ("manifestSha256", "0" * 64, "release manifest did not match"),
        ):
            with self.subTest(key=key, value=value):
                self.pin.write_text(json.dumps({**pin, key: value}))
                output, log = self.build()
                self.assertNotEqual(output.returncode, 0)
                self.assertIn(message, output.stderr)
                self.assertEqual(len(log), 1)
                self.assertNotEqual(log[0][1], LEGACY_URL)

    def test_exact_pin_uses_real_stage_validator_and_removal_rolls_back(self):
        pin = self.create_arm64_pin()
        self.pin.write_text(json.dumps(pin))
        output, log = self.build()
        self.assertEqual(output.returncode, 0, output.stderr)
        digest = pin["sha256"]
        self.assertEqual(log, [
            ["curl", f"{RELEASES}/keep-it-cold-arm64-{digest}/keep-it-cold-arm64-inputs-{digest}.tar.gz"],
            ["curl", LEGACY_URL], ["stamp", True, pin["manifestSha256"]],
        ])
        self.pin.unlink()
        self.test_absent_ignores_ambient_arm64_config_and_preserves_fallback()


if __name__ == "__main__":
    unittest.main()
