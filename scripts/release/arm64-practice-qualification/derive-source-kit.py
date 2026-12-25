"""Derive the source measurement kit for the qualified commits from the reviewed one.

The reviewed kit stays unchanged at its own commit. What differs for this
candidate is in source-kit-changes.json, plus the runtime payload manifest that
the caller expects. Nothing else is changed.
"""

import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import tarfile

HERE = Path(__file__).resolve().parent
MANIFEST = "ci-debian/handoff-files.json"
MANIFEST_SHA = "ab64c39f32712058c6fc79df6903cc8217491d8c5d84d7bf34063fc3cd8c8519"
ARCHIVE_SHA = "9b0fd73c81ced1eee81b763c3c7f2fdb2cbd2a42c4358885ab3a60f181da8d7f"
MEASURE = "ci-debian/measure-ubuntu-source-only.sh"
MEASURE_SHA = "15a0b46c2828ab75f74133e577ca7438da367c03e62520108332d52366f3ff8f"
ADDENDUM = "ci-debian/linked-sqlite-and-npm-sources-addendum.json"
ADDENDUM_SHA = "b8a127b0cdbc1e59935174cdb6f087fd27ea2f01eeb1e2ab27a9e055b5e743a2"
# The reviewed kit pins these two beside its manifest, not in it.
UNLISTED = {MEASURE: MEASURE_SHA, ADDENDUM: ADDENDUM_SHA}
# Guides and tests describe the reviewed commits. They stay with those commits.
HISTORICAL = {"ci-debian/README.md", "ci-debian/GPGV_JAMMY.md", "ci-debian/GPGV_NOBLE.md",
              "ci-debian/test_gpgv_policy.py", "ci-debian/test_recipe.py"}
OLD = {"commit": "3db2a08c04175af48f28bb7baeb2adcd7fea255f", "tree": "36eca85acd6bb6237a8ff640a86ae93ba404b8ef"}
OLD_PAYLOAD = (2755, "bc0ac6c58c205104f957ceea9ba5ac02bb7f8f21fa0ce5e9e1152eb31c91871a")


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def canonical(value):
    return (json.dumps(value, sort_keys=True, indent=2, ensure_ascii=True) + "\n").encode()


def reviewed(kit):
    manifest = (kit / MANIFEST).read_bytes()
    require(sha(manifest) == MANIFEST_SHA, "Not the reviewed kit manifest")
    files = {}
    for name, pin in json.loads(manifest)["files"].items():
        files[name] = (kit / name).read_bytes()
        require((len(files[name]), sha(files[name])) == (pin["bytes"], pin["sha256"]), "Reviewed kit file changed: " + name)
    for name, pin in UNLISTED.items():
        files[name] = (kit / name).read_bytes()
        require(sha(files[name]) == pin, "Reviewed kit file changed: " + name)
    return files


def derive(files, changes, payload):
    files = {name: data for name, data in files.items() if name not in HISTORICAL}

    def swap(name, old, new):
        old, new = str(old).encode(), str(new).encode()
        require(files[name].count(old) == 1, f"Expected one reviewed value in {name}: {old.decode()}")
        files[name] = files[name].replace(old, new)

    simulator = changes["simulator"]
    for name in ("ci-debian/source_pins.py", "ci-debian/plan.json", MEASURE):
        for key, old in OLD.items():
            swap(name, old, simulator[key])

    name = "ci/notice-inputs.json"
    before = sha(files[name])
    notices = json.loads(files[name])
    for label, pin in changes["notices"].items():
        require("simulator" in notices["notices"][label], "Only a Simulator notice may change: " + label)
        notices["notices"][label].update(pin)
    files[name] = canonical(notices)
    swap("ci-debian/core.py", before, sha(files[name]))
    retained = json.loads(files[name])
    for legacy in ("AWS-CLI-LICENSE.txt", "AWS-CLI-THIRD-PARTY-LICENSES.txt"):
        retained["notices"].pop(legacy)
    plan = json.loads(files["ci-debian/plan.json"])
    plan["retainedLockSha256"]["notice-inputs.json"] = sha(canonical(retained))
    files["ci-debian/plan.json"] = canonical(plan)

    name = "ci-debian/remaining-source-evidence.json"
    evidence = json.loads(files[name])
    go = evidence["go"]
    go["parentGoSumSha256"] = simulator["goSumSha256"]
    for module, pin in changes["addedGoModules"].items():
        require(module not in go["moduleZips"], "Already reviewed module: " + module)
        path, version = module.rsplit("@", 1)
        go["moduleZips"][module] = {"module": path, "version": version, **pin}
        go["binaries"]["simulator"]["dependencies"].append(module)
    go["binaries"]["simulator"]["dependencies"].sort()
    go["moduleZipBytes"] = sum(row["bytes"] for row in go["moduleZips"].values())
    require(set(changes["bundleDigests"]) == set(evidence["npm"]["bundleDigests"]), "Wrong console file set")
    evidence["npm"]["bundleDigests"] = changes["bundleDigests"]
    files[name] = canonical(evidence)

    swap(MEASURE, f'({OLD_PAYLOAD[0]},"{OLD_PAYLOAD[1]}")', f'({payload[0]},"{payload[1]}")')
    manifest = {"format": 1, "scope": "bounded Debian source recipe handoff only", "files": {
        name: {"bytes": len(data), "sha256": sha(data)} for name, data in sorted(files.items()) if name not in UNLISTED}}
    files[MANIFEST] = canonical(manifest)
    swap(MEASURE, MANIFEST_SHA, sha(files[MANIFEST]))
    swap(MEASURE, ARCHIVE_SHA, archive_sha(files))
    return files


def archive_sha(files):
    # The same bounded archive the kit's own pack_handoff.py hashes.
    out = io.BytesIO()
    names = [MANIFEST, *sorted(files.keys() - {MANIFEST, *UNLISTED})]
    with tarfile.open(fileobj=out, mode="w|", format=tarfile.USTAR_FORMAT) as writer:
        for name in names:
            member = tarfile.TarInfo(name)
            member.mode, member.size = 0o644, len(files[name])
            writer.addfile(member, io.BytesIO(files[name]))
    return sha(out.getvalue())


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("kit", type=Path, help="reviewed scripts/release/arm64-debian-source-verification directory")
    cli.add_argument("output", type=Path, help="new directory")
    cli.add_argument("payload_bytes", type=int)
    cli.add_argument("payload_sha256")
    args = cli.parse_args()
    require(re.fullmatch(r"[a-f0-9]{64}", args.payload_sha256) and args.payload_bytes > 0, "Wrong payload manifest pin")
    changes = json.loads((HERE / "source-kit-changes.json").read_bytes())
    files = derive(reviewed(args.kit), changes, (args.payload_bytes, args.payload_sha256))
    args.output.mkdir()
    for name, data in sorted(files.items()):
        path = args.output / name
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(data)
    print("Derived source kit manifest", sha(files[MANIFEST]))


if __name__ == "__main__":
    main()
