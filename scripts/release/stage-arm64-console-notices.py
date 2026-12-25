"""Stage scoped Open Sans, grapheme, CLDR and credited datetime notices offline."""

import argparse
import base64
import gzip
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile

RECIPE = Path(__file__).resolve().with_name("console-font-notices")
TOOL = "apply-console-font-notices.py"
LOCK = "console-fonts.lock.json"
LICENSE = "Open-Sans-OFL-1.1.txt"
RECIPE_PINS = {
    TOOL: (4383, "e5a284bb5429a1e2149151910c0baded33826b59541ac970c4a2e8cc82b1c0fa"),
    LOCK: (6964, "dc1d809172f96b108a4301180d2fc37bd9427ef157fe26b9db1a985cf71d503e"),
    LICENSE: (4216, "01cd5ffb3a528c219a86e49a814c6c53bd8a69b9a3c305dd237074ba1c811af7"),
}
CSS = "embedded-console.css"
LEGAL = "embedded-console.css.LEGAL.txt"
NOTICE = "CONSOLE-NOTICES.txt"
BUNDLE = "bundle-digests.json"
CORRECTION = "notice-correction.json"
JS_LEGAL = "embedded-console.js.LEGAL.txt"
JS = "embedded-console.js"
UNICODE_REPLAY = "verify-unicode-grapheme.py"
UNICODE_SCRIPT = RECIPE / UNICODE_REPLAY
FORMATJS_SCRIPT = RECIPE / "verify-formatjs-attributions.py"


def load_verifier(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


unicode_grapheme = load_verifier("unicode_grapheme", UNICODE_SCRIPT)
formatjs = load_verifier("formatjs", FORMATJS_SCRIPT)
candidate = load_verifier("candidate", RECIPE.parent / "arm64-practice-candidate.py")
ORIGINAL = {
    CSS: (1406579, "eb2efac8937c486027947c828880e728d551e7a8a01692d095ed5d0c9a9914ab"),
    LEGAL: (262, "7c38f7faf3e922a9e33c11431219abeed74143cab1a7a6482a603890e902bf82"),
    NOTICE: (102179, "f4d58be3cd8b77ef176a0916b54a5d57f4e803187b3e0c7ff7e7a46d0e2a2fb0"),
    JS_LEGAL: (1519, "14a90f8294b138d228ef0a64656ee4a7e6db34977710e599cc426e71ee3f09af"),
}
EXPECTED = {
    LEGAL: (278, "5d7b34a7c4a1cb6a75b516c512a73c5db433f94e029488bd195df50fc74d975a"),
    NOTICE: (106960, "f536837ee8dcc5960199511f8d45d9ca67bf978576250f2fa936def6a714d433"),
    CORRECTION: (1149, "f4870e06b09a29e7126124631637fa312ae9ec34de3f9f5592a1066d17065688"),
}
SCOPED_TAR = "console-notice-sources.tar"
SCOPED_NAME = "console-notices/" + SCOPED_TAR
BASE_NAME = "reviewed-build-recipes.tar.gz"
SHA = re.compile("[a-f0-9]{64}")
MIB = 1024**2
MAX_SCOPED_ARCHIVE = 8 * MIB


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def pin(data):
    return {"bytes": len(data), "sha256": sha(data)}


def checked(path, record):
    length, digest = record
    require(path.resolve() == path and path.is_file() and path.stat().st_size == length,
            f"Expected pinned regular file: {path.name}")
    with path.open("rb") as stream:
        data = stream.read(length + 1)
    require(len(data) == length and sha(data) == digest, f"Wrong pinned bytes: {path.name}")
    return data


def json_unique(raw):
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), "Duplicate metadata key")
        return obj
    return json.loads(raw, object_pairs_hook=unique)


def font_files(css, lock):
    blobs = re.findall(rb'data:font/woff2;base64,([0-9A-Za-z+/=]+)', css)
    require(len(blobs) == len(lock["fonts"]) == 8, "Expected exactly eight reviewed fonts")
    files = {}
    for encoded, row in zip(blobs, lock["fonts"], strict=True):
        name = row["path"]
        require(re.fullmatch(r"src/fonts/open-sans-v27-latin-[a-z0-9]+\.woff2", name) and name not in files,
                "Unexpected font source name")
        data = base64.b64decode(encoded, validate=True)
        require(data.startswith(b"wOF2") and pin(data) == {"bytes": row["bytes"], "sha256": row["sha256"]},
                "Font no longer matches reviewed source bytes")
        blob_id = hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest()
        require(blob_id == row["treeFileGitBlob"], "Font differs from upstream Git blob")
        files[name] = data
    return files


def add(archive, name, size, stream):
    info = tarfile.TarInfo(name)
    info.size = size
    info.mode = 0o644
    archive.addfile(info, stream)


def scoped_archive(files):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for name, data in sorted(files.items()):
            add(tar, name, len(data), io.BytesIO(data))
    return out.getvalue()


def unchanged_bundle(runtime, replacement):
    # The browser assets are never regenerated or copied. If present, update
    # only the hash of the CSS notice in the existing transport receipt.
    path = runtime / BUNDLE
    if not path.exists() and not path.is_symlink():
        return {}
    require(path.resolve() == path and path.is_file() and 0 < path.stat().st_size <= 4096, "Bad console bundle metadata")
    pins = json_unique(path.read_bytes())
    require(type(pins) is dict and set(pins) == {CSS, LEGAL, "embedded-console.js", "embedded-console.js.LEGAL.txt"},
            "Unexpected console bundle metadata")
    for name, digest in pins.items():
        target = runtime / name
        require(isinstance(digest, str) and SHA.fullmatch(digest)
                and target.resolve() == target and target.is_file() and 0 < target.stat().st_size <= 25 * MIB,
                f"Invalid original console receipt: {name}")
        with target.open("rb") as file:
            require(hashlib.file_digest(file, "sha256").hexdigest() == digest,
                    f"Stale original console receipt: {name}")
    pins[LEGAL] = sha(replacement)
    return {BUNDLE: (json.dumps(pins, indent=2, sort_keys=True) + "\n").encode()}


def append_unicode_notice(font_notice, proof, license_data):
    require(license_data not in font_notice, "Grapheme notice already present")
    paragraph = (
        "\n\n" + "=" * 70 + "\n"
        "Unicode 17.0.0 grapheme-cluster break data\n"
        "The compact Extend and SpacingMark table embedded by @marijn/find-cluster-break 1.0.4 "
        "is derived from Unicode 17.0.0 GraphemeBreakProperty.txt with the generator's SpacingMark exclusions. "
        "This attribution applies to that data-derived table. It does not change the font or other package terms.\n"
        "Data file copyright: © 2025 Unicode®, Inc.\n"
        f"Source data: {proof['officialDataUrl']}\n"
        f"Original license: {proof['immutableLicenseUrl']}\n\n"
    ).encode("utf8")
    return font_notice + paragraph + license_data


def append_formatjs_notices(notice, proof, originals):
    cldr_license = originals[formatjs.CLDR_LICENSE]
    ucd13_license = originals["unicode-13.0.0/original-2020-LICENSE"]
    caridy_license = originals["caridy-intl-datetimeformat-pattern/LICENSE"]
    require(all(license_data not in notice for license_data in (cldr_license, ucd13_license, caridy_license)),
            "Scoped FormatJS notice already present")
    divider = "\n\n" + "=" * 70 + "\n"
    cldr = (
        "Unicode CLDR 46.0.0 time data\n"
        "The table of allowed time formats in the FormatJS ICU message parser derives from "
        "cldr-core 46.0.0 supplemental/timeData.json. This attribution is specific to that CLDR data.\n"
        f"Source data: {proof['cldr']['sourceRef']}\n"
        f"Original package license: {proof['cldr']['licenseRef']}\n\n"
    )
    ucd13 = (
        "Unicode 13.0.0 whitespace property data\n"
        "The FormatJS message and skeleton parser whitespace expressions are derived from the Zs and "
        "Pattern_White_Space property sets in Unicode 13.0.0.\n"
        f"Data file copyright: {proof['unicode13']['originalDataCopyright']}\n"
        f"Original 2020 permission notice: {proof['unicode13']['originalPermissionRef']}\n\n"
    )
    caridy = (
        "Credited datetime skeleton regular expression\n"
        "The identical datetime pattern credited in the FormatJS ICU skeleton parser comes from "
        "intl-datetimeformat-pattern. The original MIT copyright and permission notice applies "
        "to that credited material.\n"
        f"Original source: {proof['caridy']['sourceRef']}\n"
        f"Original license: {proof['caridy']['licenseRef']}\n\n"
    )
    return (notice + (divider + cldr).encode() + cldr_license
            + (divider + ucd13).encode() + ucd13_license
            + (divider + caridy).encode() + caridy_license)


def archived_font_lock(raw):
    """Preserve the reviewed archive bytes independently of repository formatting."""
    canonical = (json.dumps(json_unique(raw), sort_keys=True, indent=2) + "\n").encode("utf-8")
    require(pin(canonical) == {
        "bytes": 7764, "sha256": "88bb46d05d3d7f8fd1b9842217bb8fbe2aaa239aa90b7f28704f89995bc7df62",
    }, "Wrong reviewed canonical font lock")
    return canonical


def scoped_runtime(raw, scratch, unicode_inputs, locked_package, formatjs_inputs):
    require(raw.resolve() == raw and raw.is_dir(), "Expected an unmodified raw runtime directory")
    originals = {name: checked(raw / name, rec) for name, rec in ORIGINAL.items()}
    sources = {name: checked(RECIPE / name, rec) for name, rec in RECIPE_PINS.items()}
    sources[LOCK] = archived_font_lock(sources[LOCK])
    generated = scratch / "generated"
    subprocess.run([sys.executable, "-I", "-B", RECIPE / TOOL, raw / CSS, raw / LEGAL,
                    raw / NOTICE, generated], check=True, stdout=subprocess.PIPE, env={"PATH": os.environ["PATH"]})
    corrected = {name: checked(generated / name, rec) for name, rec in EXPECTED.items()}
    sources.update({"original/" + name: originals[name] for name in (LEGAL, NOTICE, JS_LEGAL)})
    sources.update(font_files(originals[CSS], json_unique(sources[LOCK])))
    sources[CORRECTION] = corrected[CORRECTION]
    sources["intermediate/CONSOLE-NOTICES.Open-Sans.txt"] = corrected[NOTICE]
    proof, materials = unicode_grapheme.verify(unicode_inputs, locked_package, raw / JS)
    sources.update({"unicode/" + name: data for name, data in materials.items()})
    sources["unicode/" + UNICODE_REPLAY] = UNICODE_SCRIPT.read_bytes()
    sources["unicode/grapheme-replay-receipt.json"] = (
        json.dumps(proof, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode("utf8")
    grapheme_notice = append_unicode_notice(corrected[NOTICE], proof, materials[unicode_grapheme.LICENSE])
    sources["intermediate/CONSOLE-NOTICES.Open-Sans-Unicode17.txt"] = grapheme_notice
    fmt_proof, additions = formatjs.verify(*formatjs_inputs, raw / JS)
    sources.update({"formatjs/" + name: data for name, data in additions.items()})
    sources["formatjs/" + FORMATJS_SCRIPT.name] = FORMATJS_SCRIPT.read_bytes()
    sources["formatjs/formatjs-attribution-receipt.json"] = (
        json.dumps(fmt_proof, ensure_ascii=False, sort_keys=True, indent=2) + "\n").encode("utf8")
    overlay = {LEGAL: corrected[LEGAL], NOTICE: append_formatjs_notices(grapheme_notice, fmt_proof, additions)}
    overlay.update(unchanged_bundle(raw, corrected[LEGAL]))
    return overlay, scoped_archive(sources), proof, fmt_proof


def read_scoped(path):
    """Read a small, canonical archive without extracting arbitrary paths."""
    require(path.resolve() == path and path.is_file() and 0 < path.stat().st_size <= MAX_SCOPED_ARCHIVE,
            "Expected a bounded scoped notice archive")
    with path.open("rb") as file:
        data = file.read(MAX_SCOPED_ARCHIVE + 1)
    require(0 < len(data) <= MAX_SCOPED_ARCHIVE, "Scoped notice archive exceeds byte budget")
    members = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
        for member in archive:
            require(len(members) < 64 and member.type == tarfile.REGTYPE and 0 < member.size <= len(data)
                    and member.name not in members and candidate.safe_recipe_name(member.name),
                    "Unexpected scoped notice archive member")
            file = archive.extractfile(member)
            require(file is not None, "Missing scoped notice archive body")
            with file:
                members[member.name] = file.read()
    require(data == scoped_archive(members), "Expected normalized scoped notice archive")
    return data, members


def replay_inputs(scratch, members):
    # Only these constant reviewed paths are written. In particular, bundled
    # generation/replay scripts are never executed from an archive.
    def restore(folder, names):
        target = scratch / folder
        for name, archived in names.items():
            require(archived in members, f"Missing retained replay evidence: {archived}")
            path = target / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(members[archived])
        return target

    def prefixed(prefix, paths):
        return {name: prefix + "/" + inner for name, inner in paths.items()}

    return (
        restore("ucd17", prefixed("unicode", {name: name for name in unicode_grapheme.PINNED})),
        restore("grapheme", prefixed("unicode/find-cluster-break-1.0.4", {name: name for name in unicode_grapheme.PACKAGE})),
        tuple(restore(folder, prefixed("formatjs", paths)) for folder, paths in (
            ("formatjs", formatjs.OFFICIAL_MATERIALS),
            ("caridy", formatjs.CARIDY_MATERIALS),
            ("locked", formatjs.LOCKED_MATERIALS),
        )),
    )


def replay(raw, path):
    existing, members = read_scoped(path)
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory).resolve()
        ucd, package, fmt = replay_inputs(work, members)
        overlay, materials, proof, fmt_proof = scoped_runtime(raw, work, ucd, package, fmt)
        require(materials == existing, "Retained scoped notice archive does not match offline replay")
        return scope_receipt(overlay, materials, proof, fmt_proof)


class Measured:
    def __init__(self, stream):
        self.stream, self.digest = stream, hashlib.sha256()

    def read(self, size):
        block = self.stream.read(size)
        self.digest.update(block)
        return block


def combine_build_recipes(base, digest, materials, output):
    require(isinstance(digest, str) and SHA.fullmatch(digest), "Independent build recipe digest required")
    candidate.regular(base, candidate.BASE_RECIPE_LIMIT)
    with base.open("rb") as src:
        size = os.fstat(src.fileno()).st_size
        require(0 < size <= candidate.BASE_RECIPE_LIMIT, "Expected a bounded base recipe archive")
        checked = candidate.Checked(src, size)
        candidate.verify_base_recipe_archive(checked)
        require(checked.count == size and not src.read(1) and checked.digest.hexdigest() == digest,
                "Build recipes did not match reviewed SHA-256")
        src.seek(0)
        stream = Measured(src)
        with output.open("xb") as sink, gzip.GzipFile(filename="", mode="wb", fileobj=sink,
                                                     mtime=0, compresslevel=6) as gz, \
                tarfile.open(fileobj=gz, mode="w|", format=tarfile.USTAR_FORMAT) as tar:
            add(tar, SCOPED_NAME, len(materials), io.BytesIO(materials))
            add(tar, BASE_NAME, size, stream)
        require(not src.read(1) and stream.digest.hexdigest() == digest, "Build recipes did not match reviewed SHA-256")
    with output.open("rb") as file:
        return {"bytes": output.stat().st_size, "sha256": hashlib.file_digest(file, "sha256").hexdigest()}


def scope_receipt(overlay, materials, proof, fmt_proof):
    return {
        "scope": "Open Sans, UCD17 grapheme, CLDR46 time data, UCD13 whitespace notices and credited datetime regex",
        "releaseReady": False,
        "pending": fmt_proof["notIncluded"],
        "unmodifiedRuntime": {
            CSS: dict(zip(("bytes", "sha256"), ORIGINAL[CSS])),
            JS: proof["stockJs"],
            JS_LEGAL: dict(zip(("bytes", "sha256"), ORIGINAL[JS_LEGAL])),
        },
        "fontOnlyNotice": dict(zip(("bytes", "sha256"), EXPECTED[NOTICE])),
        "unicodeDerivedLiteral": proof["derivedLiteral"],
        "cldrTimeDataLiteral": fmt_proof["cldr"]["literal"],
        "unicode13WhitespaceLiterals": fmt_proof["unicode13"]["whitespaceLiterals"],
        "creditedDatetimeRegex": fmt_proof["caridy"]["regex"],
        "runtimeOverlay": {name: pin(data) for name, data in sorted(overlay.items())},
        "noticeSourceMember": {"name": SCOPED_NAME, **pin(materials)},
    }


def stage(raw, unicode_inputs, locked_package, formatjs_inputs, output=None, base=None, digest=None):
    require((base is None) == (digest is None), "Build recipes and their independent digest must be supplied together")
    if output is not None:
        require(not output.exists() and not output.is_symlink(), "Scoped notice destination must be new")
    with tempfile.TemporaryDirectory(dir=output.parent if output else None) as directory:
        work = Path(directory).resolve()
        overlay, materials, proof, fmt_proof = scoped_runtime(raw, work, unicode_inputs, locked_package, formatjs_inputs)
        receipt = scope_receipt(overlay, materials, proof, fmt_proof)
        destination = work / "staged"
        destination.mkdir()
        if base is not None:
            receipt["buildRecipes"] = combine_build_recipes(base, digest, materials, destination / "build-recipes.tar.gz")
            receipt["baseRecipeContainer"] = {"inputSha256": digest, "completeSourceInventoryVerified": False}
        if output is not None:
            files = destination / "runtime-overlay"
            files.mkdir()
            for name, data in overlay.items():
                (files / name).write_bytes(data)
            (destination / SCOPED_TAR).write_bytes(materials)
            (destination / "console-notice-receipt.json").write_text(json.dumps(receipt, sort_keys=True, indent=2) + "\n")
            destination.rename(output)
        return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("raw_runtime", type=Path, help="Unmodified stock console build")
    parser.add_argument("--unicode-inputs", type=Path)
    parser.add_argument("--locked-find-cluster-break", type=Path)
    parser.add_argument("--formatjs-evidence", type=Path)
    parser.add_argument("--caridy-evidence", type=Path)
    parser.add_argument("--locked-formatjs", type=Path)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--dry-run", action="store_true", help="Verify and print only; no persistent outputs")
    action.add_argument("--output", type=Path, help="New scoped staging folder, never the original runtime")
    action.add_argument("--replay", type=Path, help="Reproduce an exact scoped notice archive offline using trusted scripts")
    parser.add_argument("--base-recipes", type=Path)
    parser.add_argument("--base-recipes-sha256")
    args = parser.parse_args()
    evidence = (args.unicode_inputs, args.locked_find_cluster_break,
                args.formatjs_evidence, args.caridy_evidence, args.locked_formatjs)
    if args.replay:
        if any(evidence) or args.base_recipes or args.base_recipes_sha256:
            parser.error("--replay accepts only the scoped archive and stock runtime")
        result = replay(args.raw_runtime.absolute(), args.replay.absolute())
    else:
        if not all(evidence):
            parser.error("staging requires all five source evidence paths")
        ucd, package, *formatjs_inputs = (path.absolute() for path in evidence)
        base = args.base_recipes.absolute() if args.base_recipes else None
        result = stage(args.raw_runtime.absolute(), ucd, package, tuple(formatjs_inputs),
                       args.output.absolute() if args.output else None, base, args.base_recipes_sha256)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
