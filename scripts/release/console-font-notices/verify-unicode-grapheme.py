"""Offline replay of the Unicode 17 grapheme table in the pinned stock Simulator console."""

import argparse
import hashlib
import json
from pathlib import Path
import re

DATA = "GraphemeBreakProperty-17.0.0.txt"
LICENSE = "UNICODE-LICENSE-V3.txt"
PINNED = {
    DATA: (99377, "d6b51d1d2ae5c33b451b7ed994b48f1f4dc62b2272a5831e7fd418514a6bae89",
           "19b13571f347af21a499eeb5ac0f27fc4602dacd"),
    LICENSE: (2033, "fe5c62b543e287981db198f2acfa0ca732d12591a1024536dc8fd85dacd77104",
              "d7e7973c2fd6f2586a8999a69dc21e39af26be0f"),
}
PACKAGE = {
    "LICENSE": (1102, "9360b00fdd091f05c783b568bdd46c679c41b72415599252de98949462ea1acb",
                "0f141f5d1c2e3a34f4131a8b1ea45d1bc6a1a463"),
    "bin/build-extenders.js": (1629, "c6ae946c5a94d9ed61d0c09c000a108bc0158352143aa30a196b8cd08ba31115",
                               "a562c515b1599cbb2ff3198ec42a3871fd71a529"),
    "src/index.js": (4270, "4e9e441fac9db54e09e4e3b1cb0b0393da207ebe943f2ff9efc577821fc03751",
                     "b380d7c15c1766fbd098dab79659322686359dac"),
}
STOCK = (5407592, "7c55f497e57402044d2177de3d461197486b7b9cd94b917851229f2f466fb76c")
STOCK_REVISION = "973896b36a80c047bd3c44669c37824b53f008e0"
UCD_COMMIT = "dab2709cbea876ec702b6cb150921e8e611e4891"
UCD_URL = "https://www.unicode.org/Public/17.0.0/ucd/auxiliary/GraphemeBreakProperty.txt"
UCD_SOURCE = f"https://github.com/unicode-org/unicodetools/blob/{UCD_COMMIT}"
LITERAL_PIN = (1327, "dd8276af9819e91c439f2ef900a0cc7bbd23e89130715182ca774f6e756b375b",
               "f95d975891b5da1d858c4a17aeee2b2435a17ca5")
COUNTS = (578, 332, 2282)
BASE36 = "0123456789abcdefghijklmnopqrstuvwxyz"


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def pins(data):
    return len(data), hashlib.sha256(data).hexdigest(), hashlib.sha1(
        f"blob {len(data)}\0".encode() + data).hexdigest()


def exact(path, pin):
    require(path.resolve() == path and path.is_file() and path.stat().st_size == pin[0],
            f"Expected pinned regular Unicode evidence: {path.name}")
    with path.open("rb") as handle:
        raw = handle.read(pin[0] + 1)
    require(pins(raw)[:len(pin)] == pin, f"Wrong pinned Unicode evidence: {path.name}")
    return raw


def base36(value):
    result = ""
    while value:
        value, digit = divmod(value, 36)
        result = BASE36[digit] + result
    return result or "0"


def table(data, generator):
    # Use the exact generator's declared exclusions without executing it.
    exclusions = re.search(rb"new Set\(\[([\s,0-9a-fx]+)\]\)", generator, re.I)
    require(exclusions is not None and UCD_URL.encode() in generator, "Unrecognized extender generator")
    skip = {int(value, 16) for value in re.findall(rb"0x[0-9a-f]+", exclusions[1], re.I)}
    selected = bytearray(0x30000)
    records = 0
    for line in data.decode("utf8").splitlines():
        match = re.match(r"^([\da-f]+)(?:\.\.([\da-f]+))?\s+;\s+(Extend|SpacingMark)\s", line, re.I)
        if match is None:
            continue
        records += 1
        for point in range(int(match[1], 16), min(int(match[2] or match[1], 16) + 1, len(selected))):
            if match[3] != "SpacingMark" or point not in skip:
                selected[point] = 1
    cursor, ranges, encoded = 0, 0, []
    while cursor < len(selected):
        base = cursor
        while cursor < len(selected) and not selected[cursor]:
            cursor += 1
        if cursor == len(selected):
            break
        start = cursor
        if base:
            encoded.append(",")
        if start > base + 1:
            encoded.append(base36(start - base))
        encoded.append(",")
        while cursor < len(selected) and selected[cursor]:
            cursor += 1
        if cursor > start + 1:
            encoded.append(base36(cursor - start))
        ranges += 1
    return "".join(encoded).encode("ascii"), (records, ranges, sum(selected)), sorted(skip)


def record(pin):
    return dict(zip(("bytes", "sha256", "gitBlob"), pin))


def verify(data_dir, package_dir, stock_js):
    official = {name: exact(data_dir / name, rec) for name, rec in PINNED.items()}
    locked = {name: exact(package_dir / name, rec) for name, rec in PACKAGE.items()}
    require(official[LICENSE].startswith(b"UNICODE LICENSE V3\n"), "Expected the original Unicode License V3")
    ucd = official[DATA]
    require(ucd.startswith("# GraphemeBreakProperty-17.0.0.txt\n# Date: 2025-06-30, 06:20:23 GMT\n# © 2025 Unicode®, Inc.\n".encode()),
            "Expected exact Unicode 17.0.0 data")
    literal, counts, exclusions = table(ucd, locked["bin/build-extenders.js"])
    require(pins(literal) == LITERAL_PIN and counts == COUNTS, "Unicode grapheme calculation changed")
    source = re.findall(rb'let numbers = "([a-z0-9,]{500,})"\.split\(","\)', locked["src/index.js"])
    require(source == [literal], "Derived grapheme table does not match the locked source")
    compiled = exact(stock_js, STOCK)
    require(compiled.count(literal) == 1, "Derived grapheme table not present exactly once in stock JS")
    receipt = {
        "scope": "Unicode 17.0.0 grapheme table only; not complete source or license clearance",
        "releaseReady": False,
        "simulator": STOCK_REVISION,
        "stockJs": record(STOCK),
        "package": "@marijn/find-cluster-break@1.0.4",
        "lockedPackageFiles": {name: record(rec) for name, rec in PACKAGE.items()},
        "unicodeFiles": {name: record(rec) for name, rec in PINNED.items()},
        "unicodeVersion": "17.0.0",
        "unicodeLicense": "Unicode-3.0",
        "officialDataUrl": UCD_URL,
        "immutableDataUrl": UCD_SOURCE + "/unicodetools/data/ucd/17.0.0/auxiliary/GraphemeBreakProperty.txt",
        "immutableLicenseUrl": UCD_SOURCE + "/LICENSE",
        "derivedLiteral": record(LITERAL_PIN),
        "tableReplay": {"inputRecords": counts[0], "ranges": counts[1], "codePoints": counts[2],
                        "stockOccurrences": 1, "excludedSpacingMarks": exclusions},
    }
    materials = {**official, **{"find-cluster-break-1.0.4/" + name: data for name, data in locked.items()},
                 "grapheme-table.base36.txt": literal}
    return receipt, materials


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("unicode_inputs", type=Path)
    parser.add_argument("locked_find_cluster_break", type=Path)
    parser.add_argument("stock_js", type=Path)
    args = parser.parse_args()
    result, _ = verify(args.unicode_inputs.absolute(), args.locked_find_cluster_break.absolute(),
                       args.stock_js.absolute())
    print(json.dumps(result, ensure_ascii=False, sort_keys=True))
