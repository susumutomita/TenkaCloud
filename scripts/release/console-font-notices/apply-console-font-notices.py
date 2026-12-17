#!/usr/bin/env python3
"""Reproducible packaging-only notice correction; never alters console/font bytes."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import re


def sha(data):
    return hashlib.sha256(data).hexdigest()


def need(ok, message):
    if not ok:
        raise ValueError(message)


def fixed(path, digest):
    data = path.read_bytes()
    need(sha(data) == digest, f"Unexpected reviewed fingerprint: {path.name}")
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("css", type=Path)
    parser.add_argument("legal", type=Path)
    parser.add_argument("notice", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    home = Path(__file__).resolve().parent
    lock = json.loads((home / "console-fonts.lock.json").read_bytes())
    need(lock["format"] == 1, "Unsupported notice format")
    css = fixed(args.css, lock["css_sha256"])
    previous_legal = fixed(args.legal, lock["raw_legal_sha256"])
    previous_notice = fixed(args.notice, lock["raw_notice_sha256"])
    ofl = fixed(home / lock["license"]["file"], lock["license"]["sha256"])
    need(len(ofl) == lock["license"]["bytes"], "Invalid license length")
    need(hashlib.sha1(f"blob {len(ofl)}\0".encode() + ofl).hexdigest() == lock["license"]["git_blob"],
         "License differs from the upstream Git blob")

    actual = []
    records = lock["fonts"]
    expected = [(x["sha256"], x["bytes"]) for x in records]
    for part in re.findall(rb'data:font/woff2;base64,([0-9A-Za-z+/=]+)', css):
        data = base64.b64decode(part, validate=True)
        need(data.startswith(b"wOF2"), "Asset was not WOFF2")
        actual.append((sha(data), len(data)))
    need(len(expected) == 8 and len(set(expected)) == 8 and actual == expected,
         "Open Sans files differ from independently reviewed binaries")
    owner = ofl.splitlines()[0].decode("utf-8")
    for item in records:
        names = item["fontInternalNameRecords"]
        need(names["0"] == [owner] and names["5"] == ["Version 3.000"] and
             names["14"] == ["http://scripts.sil.org/OFL"],
             "Embedded font attribution differs from reviewed evidence")

    original = b"  /*! Open Sans Fonts | Apache License, Version 2.0 | https://fonts.google.com/specimen/Open+Sans#license */"
    replacement = (b"  /*! Open Sans 3.000 fonts only | SIL Open Font License 1.1 | "
                   b"See the full license and copyright in CONSOLE-NOTICES.txt. */")
    need(previous_legal.count(original) == 1, "Expected exactly one stale font label")
    corrected_legal = previous_legal.replace(original, replacement)
    explanation = ("\n\n" + "=" * 70 + "\n"
                   "Open Sans v3.000 (eight WOFF2 files embedded in embedded-console.css)\n"
                   "Asset-specific correction: the upstream generated CSS notice historically "
                   "listed Apache-2.0 for these fonts. The shipped files identify the Open Sans "
                   "Project Authors and SIL Open Font License. The license below applies to "
                   "these exact fonts only. Font bytes, CSS, and other package notices are unchanged.\n"
                   f"Upstream font license: {lock['license']['upstream']}\n\n").encode()
    corrected_notice = previous_notice + explanation + ofl
    rendered = {
        "embedded-console.css.LEGAL.txt": corrected_legal,
        "CONSOLE-NOTICES.txt": corrected_notice,
    }
    receipt = {
        "scope": "Open Sans attribution correction only; not a release or complete-source receipt",
        "simulator": lock["simulator"],
        "runtime_css_unchanged": lock["css_sha256"],
        "retained_original_css_legal": sha(previous_legal),
        "retained_original_console_notices": sha(previous_notice),
        "license": lock["license"],
        "font_count": len(actual),
        "proposed_notices": {p: {"sha256": sha(data), "bytes": len(data)} for p, data in rendered.items()},
    }
    args.output.mkdir(exist_ok=False)
    for path, data in rendered.items():
        (args.output / path).write_bytes(data)
    (args.output / "notice-correction.json").write_text(
        json.dumps(receipt, sort_keys=True, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(receipt, sort_keys=True))


if __name__ == "__main__":
    main()
