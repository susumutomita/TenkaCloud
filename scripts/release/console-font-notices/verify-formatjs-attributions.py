"""Verify CLDR, historical UCD13 whitespace, and one credited datetime pattern."""

import hashlib
import json
from pathlib import Path
import re

CLDR_LICENSE = "cldr-46/LICENSE"
CLDR_DATA = "cldr-46/timeData.json"
CLDR_ROOT = "https://github.com/unicode-org/cldr-json/blob/af578fc51f811ad8dab7d027f48a5a88c91dcb46/cldr-json/cldr-core"
UCD13_LICENSE = "UNICODE-13-ORIGINAL-2020-LICENSE.evidence.txt"
UCD13_COMMIT = "845c658ed9b9acb64177a6f5ccab273f84d82457"
UCD13_ROOT = f"https://github.com/unicode-org/unicodetools/blob/{UCD13_COMMIT}"
UCD13_PROPERTIES = "unicode-13.0.0/PropList.txt"
UCD13_CATEGORIES = "unicode-13.0.0/UnicodeData.txt"
CARIDY_LICENSE = "LICENSE"
CARIDY_ORIGINAL = "index.js"
CARIDY_ROOT = "https://github.com/caridy/intl-datetimeformat-pattern/blob/079a7bcb88a3f3cc253fc1f024b3420fd9e0dd92"
FORMATJS_ORIGINAL = {
    CLDR_LICENSE: (2033, "743308f92225393665b0722b73418b4d4061fd2163e8e9c38b3368904acf19d6",
                   "a82da8263315229036f1a51a5b89a562ea8f895e"),
    CLDR_DATA: (22044, "14e407c3933256249a167a78a53711523c763349f7e1daec73957970fce339dd",
                "f99e1c70d6cb697ea0a8bf226391efbc3309b96a"),
    UCD13_LICENSE: (2275, "80b381b2f157c31e7f3222bdb932bda9fbd7b335e888beec56820fb2993363de",
                    "500dbd5463e43403fa163a8095828e7f6c1539c6"),
    UCD13_PROPERTIES: (126063, "485b5a3ed25dbf1f94dfa5a9b69d8b4550ffd0c33045ccc55ccfd7c80b2a40cf",
                       "7d2f44c56fab8d8d787a0f70bc1518866d6f567c"),
    UCD13_CATEGORIES: (1851767, "bdbffbbfc8ad4d3a6d01b5891510458f3d36f7170422af4ea2bed3211a73e8bb",
                       "e22f967bbab8f2477a43533a334e21ebc0728eda"),
}
CARIDY = {
    CARIDY_LICENSE: (1071, "d2881fdd3ee8ceb1083ca1e776ec5dd576be8320dcfdc83de0827c3093304e59",
                     "6006c5ba4e62618bf84bc97bc6239a410d8659d6"),
    CARIDY_ORIGINAL: (5588, "7d41ac5eefd851de5750a4f73cbe6d503d8401104f3d0a5a8a51926dfc927bd4",
                      "836c6539008e33e14006291ecac4d93be0d7c366"),
}
TIME = "icu-messageformat-parser/lib/time-data.generated.js"
DATE = "icu-skeleton-parser/lib/date-time.js"
SPACE = "icu-messageformat-parser/lib/regex.generated.js"
WHITE = "icu-skeleton-parser/lib/regex.generated.js"
LOCKED = {
    SPACE: (186, "ff316794fd9f762aaffedb2d807747bbd8eaacff6f4c950c72e1a1a656be119c"),
    WHITE: (104, "cc4030a14cd3118c4e32f319f062c1185acc1731d0bd8a2f21a4370466530ce6"),
    TIME: (16709, "3834161a42b08a5ce44d7904b39a365be0b22615f5bc896692ac93f394f31723"),
    DATE: (4886, "66a81c80d2eb72c6d3d10cff9843eedb9f71aa1665cb18a2b8fc1b91f66ae621",
           "ab1f9e5040a574c3183017244d4fb7fb102321f2"),
}
OFFICIAL_MATERIALS = {
    CLDR_LICENSE: CLDR_LICENSE,
    CLDR_DATA: CLDR_DATA,
    UCD13_LICENSE: "unicode-13.0.0/original-2020-LICENSE",
    UCD13_PROPERTIES: UCD13_PROPERTIES,
    UCD13_CATEGORIES: UCD13_CATEGORIES,
}
CARIDY_MATERIALS = {name: "caridy-intl-datetimeformat-pattern/" + name for name in CARIDY}
LOCKED_MATERIALS = {name: "locked-formatjs/" + name for name in LOCKED}
STOCK = (5407592, "7c55f497e57402044d2177de3d461197486b7b9cd94b917851229f2f466fb76c")
TIME_LITERAL = (5328, "8ac6831d22b5ab87e58f1f24215c0ce7c9b1b1fff41e310e00d4e35bb83a28b5")
REGEX_LITERAL = (171, "1baf7ad01b146cfe0ac8ad918c718c1f9af7b56f8b303c2747584bf797668f5f",
                 "862f20270bd31359ff3e1748a4f1da06f9f9c46b")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def pins(data):
    return len(data), hashlib.sha256(data).hexdigest(), hashlib.sha1(
        f"blob {len(data)}\0".encode() + data).hexdigest()


def exact(path, expected):
    require(path.resolve() == path and path.is_file() and path.stat().st_size == expected[0],
            f"Expected pinned regular FormatJS evidence: {path.name}")
    with path.open("rb") as source:
        raw = source.read(expected[0] + 1)
    require(pins(raw)[:len(expected)] == expected, f"Wrong pinned FormatJS evidence: {path.name}")
    return raw


def unique(pairs):
    result = dict(pairs)
    require(len(pairs) == len(result), "Duplicate FormatJS data row")
    return result


def table_from_stock(stock):
    marker = b'{"001":["H","h"],419:'
    require(stock.count(marker) == 1, "Unable to locate exact stock CLDR time table")
    start = stock.index(marker)
    end = stock.find(b"}", start, start + 8192)
    require(end >= start, "Unterminated stock CLDR table")
    literal = stock[start:end + 1]
    require(pins(literal)[:2] == TIME_LITERAL, "Stock CLDR table bytes changed")
    canonical = re.sub(rb'([{,])([a-zA-Z0-9]+):', rb'\1"\2":', literal)
    return json.loads(canonical, object_pairs_hook=unique)


def regex_from(data, name):
    values = re.findall(rb"(?m)^var " + name + rb" = (/.+/g);\r?$", data)
    require(len(values) == 1 and pins(values[0]) == REGEX_LITERAL, "Credited datetime regex changed")
    return values[0]


def whitespace_points(properties, categories):
    """The two Unicode 13 sets that the FormatJS generator turns into expressions."""
    separators = [int(row.split(";", 1)[0], 16) for row in categories.decode("ascii").splitlines()
                  if row.split(";", 3)[2] == "Zs"]
    pattern = []
    for first, last in re.findall(r"(?m)^([0-9A-F]+)(?:\.\.([0-9A-F]+))?\s*; Pattern_White_Space ", properties.decode("utf8")):
        pattern.extend(range(int(first, 16), int(last or first, 16) + 1))
    return {"Zs": sorted(separators), "Pattern_White_Space": sorted(pattern)}


def whitespace_literals(vendor, selected, stock):
    require(len(selected["Zs"]) == 17 and len(selected["Pattern_White_Space"]) == 11,
            "Wrong Unicode 13 code point counts")
    actual = {}
    sets = {"SPACE_SEPARATOR_REGEX": selected["Zs"], "WHITE_SPACE_REGEX": selected["Pattern_White_Space"]}
    for name, props in ((SPACE, set(sets)), (WHITE, {"WHITE_SPACE_REGEX"})):
        found = {}
        for prop, regex in re.findall(rb"(?m)^export var (\w+) = (/[^/]+/i?);\r?$", vendor[name]):
            prop = prop.decode("ascii")
            end = regex.rindex(b"/")
            pattern = re.compile(regex[1:end].decode("ascii"), re.I if regex.endswith(b"i") else 0)
            require(prop in props and prop not in found, "Unexpected Unicode 13 whitespace property")
            points = [value for value in range(0x10000) if pattern.fullmatch(chr(value))]
            require(points == sets[prop] and stock.count(regex) == 1, "Unicode 13 property does not match stock JS")
            found[prop] = {**record(pins(regex)), "codePoints": len(points), "occurrencesInStock": 1}
        require(set(found) == props, "Missing Unicode 13 whitespace property")
        actual[name] = found
    return actual


def record(info):
    return dict(zip(("bytes", "sha256", "gitBlob"), info))


def verify(formatjs_dir, caridy_dir, locked_dir, stock_js):
    official = {name: exact(formatjs_dir / name, pin) for name, pin in FORMATJS_ORIGINAL.items()}
    original = {name: exact(caridy_dir / name, pin) for name, pin in CARIDY.items()}
    vendor = {name: exact(locked_dir / name, pin) for name, pin in LOCKED.items()}
    stock = exact(stock_js, STOCK)
    cldr = json.loads(official[CLDR_DATA], object_pairs_hook=unique)["supplemental"]["timeData"]
    wanted = {name.replace("_", "-", 1): value["_allowed"].split() for name, value in cldr.items()}
    generated = json.loads(vendor[TIME].split(b" = ", 1)[1].strip().removesuffix(b";"), object_pairs_hook=unique)
    require(len(wanted) == 274 and wanted == generated == table_from_stock(stock),
            "Official CLDR data does not match the generated and stock tables")
    selected = whitespace_points(official[UCD13_PROPERTIES], official[UCD13_CATEGORIES])
    whitespace = whitespace_literals(vendor, selected, stock)
    regex = regex_from(original[CARIDY_ORIGINAL], b"expDTComponents")
    require(regex == regex_from(vendor[DATE], b"DATE_TIME_REGEX") and stock.count(regex) == 1,
            "Credited regex does not match stock")
    require("Copyright © 2004-2024 Unicode, Inc.".encode() in official[CLDR_LICENSE]
            and "Copyright (c) 2017 Caridy Patiño".encode() in original[CARIDY_LICENSE]
            and official[UCD13_LICENSE].startswith(b"\xef\xbb\xbfUNICODE, INC. LICENSE AGREEMENT - DATA FILES AND SOFTWARE")
            and "Copyright © 1991-2020 Unicode, Inc.".encode() in official[UCD13_LICENSE]
            and official[UCD13_PROPERTIES].startswith(
                "# PropList-13.0.0.txt\n# Date: 2019-11-27, 03:13:28 GMT\n# © 2019 Unicode®, Inc.\n".encode()),
            "Expected distinct, verbatim upstream copyright notices")
    receipt = {
        "scope": "CLDR 46 time data, UCD13 whitespace property notices and one credited datetime regex only",
        "releaseReady": False,
        "stockJs": record(STOCK),
        "cldr": {"regionEntries": len(wanted), "literal": record(TIME_LITERAL),
                 "license": record(FORMATJS_ORIGINAL[CLDR_LICENSE]),
                 "data": record(FORMATJS_ORIGINAL[CLDR_DATA]),
                 "sourceRef": CLDR_ROOT + "/supplemental/timeData.json",
                 "licenseRef": CLDR_ROOT + "/LICENSE"},
        "unicode13": {
            "originalDataCopyright": "© 2019 Unicode®, Inc.",
            "releaseTree": UCD13_COMMIT,
            "originalPermissionRef": UCD13_ROOT + "/LICENSE",
            "originalPermission": record(FORMATJS_ORIGINAL[UCD13_LICENSE]),
            "whitespaceLiterals": whitespace,
            "data": {name: {**record(FORMATJS_ORIGINAL[name]), "url": UCD13_ROOT + "/unicodetools/data/ucd/13.0.0-Update/" + file}
                     for name, file in ((UCD13_PROPERTIES, "PropList.txt"), (UCD13_CATEGORIES, "UnicodeData.txt"))},
        },
        "caridy": {"regex": record(REGEX_LITERAL), "occurrencesInStock": 1,
                   "sourceRef": CARIDY_ROOT + "/index.js", "licenseRef": CARIDY_ROOT + "/LICENSE"},
        "lockedGeneratedFiles": {name: record(info) for name, info in LOCKED.items()},
        "notIncluded": ["Unrelated FormatJS or other console source/license closure"],
    }
    # Retain the exact inputs this verifier needs to replay, not only summaries.
    materials = {
        **{path: official[name] for name, path in OFFICIAL_MATERIALS.items()},
        **{path: original[name] for name, path in CARIDY_MATERIALS.items()},
        **{path: vendor[name] for name, path in LOCKED_MATERIALS.items()},
        "unicode-13.0.0/selected-property-evidence.json": (json.dumps(
            {"scope": "Code points computed from the full Unicode 13 files beside this record",
             "selected": selected,
             "originAndOriginalPermission": receipt["unicode13"]},
            ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode("utf8"),
        "caridy-intl-datetimeformat-pattern/exact-regex.txt": regex,
    }
    return receipt, materials
