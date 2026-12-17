"""Replay the pinned defensive Jammy ARM64 qualification, or stage its reviewed materials locally."""

import argparse
import hashlib
import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from zipfile import BadZipFile, ZipFile

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("raw", HERE / "stage-arm64-qualified-public-raw.py")
raw = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(raw)
materials, bridge, release = raw.materials, raw.bridge, raw.release
require = raw.require
WORKFLOW = ".github/workflows/arm64-practice-qualified-inputs.yml"
JOB = "qualify-raw"
RECIPE = ".github/workflows/verify-cold-jammy-assembly-records.yml"
RECIPE_BLOB = "fd8f5142a7c904a7b547b8df3f46387282c947f4"
RECIPE_PIN = {"bytes": 78352, "sha256": "1588c7b9923211d093110466e0491e37ee779d104c1324d33ffef924a1eaee55"}
CHECKOUTS = {
    "product": materials.PRODUCT,
    "simulator": materials.SIMULATOR,
    "unkernel-pinned": ("8c60aa603a3e57e385b2abc7217702faf9a6cf81", "d2a6cd6cd9a6d4f973ed8273f19203e3da8a8439"),
    "source-kit": ("d8a6094d516d78b81c71dab8ea68ed96f34aef95", "931ac5a9edcbcfab10663a06e629bd2e83002157"),
    "qualification-recipe": ("204183bfc212b999d64cbde3c39bfb6de196e69b", "0e245d7c37ac8b50b7da5da6b8a7fcbd3e225c0c"),
}
BODIES = {
    "Verify the exact trees and build the guest, stock console and Ubuntu-only runner":
        "ffefaa48573a1e8752ef453d9c36a715b68bf7ed14aeaca4721af38a3785aaf8",
    "Build the ephemeral Debian CLI image and stage only the alternate runtime":
        "226d01ca2ac2812613800cad8c9d58fa90bdadb5ace7563939e0be4795294abf",
    "Check actual routed Pages responses and play the complete defensive path in sandboxed Chromium":
        "2902c007cc723bfdbc394696b8041d2925b969a47af37b4f789fc1747f4545c9",
    "Measure signed sources on the same image tested above":
        "5d784c47cff6828a04d5d8a31a1d33d77dcf1e7b96fcbb1ef95137e53db8477c",
}
MODES = {"proof-only", "stage-reviewed"}
BOOTSTRAP_LIMIT = 32 * 1024
SUPPLEMENT_LIMIT = 256 * raw.MIB
APPROVAL_BODY_ENV = "ARM64_RAW_SUPPLEMENT_APPROVAL"
APPROVAL_PIN_ENV = "ARM64_RAW_SUPPLEMENT_APPROVAL_SHA256"
APPROVAL_ENV = (APPROVAL_BODY_ENV, APPROVAL_PIN_ENV)
SUPPLEMENT_REQUIRED = {"review.json", bridge.TOOLS, "runtime-overlay/embedded-console.css.LEGAL.txt",
                       "runtime-overlay/CONSOLE-NOTICES.txt",
                       *("sources/" + item for item in raw.REVIEWED_SOURCES)}


def hosted(env):
    mode = env.get("ARM64_RAW_QUALIFICATION_MODE")
    sha = env.get("ARM64_RAW_QUALIFICATION_MAIN_SHA")
    require(mode in MODES and bridge.digest(sha, release.COMMIT) and all(env.get(k) == v for k, v in {
        "GITHUB_ACTIONS": "true", "CI": "true", "GITHUB_REPOSITORY": bridge.REPO,
        "GITHUB_REPOSITORY_ID": str(bridge.REPO_ID), "GITHUB_EVENT_NAME": "workflow_dispatch",
        "GITHUB_REF": bridge.MAIN, "GITHUB_REF_PROTECTED": "true", "GITHUB_SHA": sha,
        "GITHUB_WORKFLOW_SHA": sha, "GITHUB_WORKFLOW_REF": f"{bridge.REPO}/{WORKFLOW}@{bridge.MAIN}",
        "GITHUB_JOB": JOB, "RUNNER_OS": "Linux", "RUNNER_ARCH": "ARM64", "RUNNER_ENVIRONMENT": "github-hosted",
    }.items()), "Expected reviewed same-repository protected main ARM64 dispatch")
    return mode, sha


def context():
    raw.offline()
    mode, sha = hosted(os.environ)
    workspace, scratch = (Path(os.environ[name]) for name in ("GITHUB_WORKSPACE", "RUNNER_TEMP"))
    require(all(p.is_absolute() and p.resolve() == p and p.is_dir() for p in (workspace, scratch))
            and materials.ROOT == workspace / "packager" and not scratch.is_relative_to(workspace),
            "Expected separate hosted workspaces and scratch")
    require(os.uname().machine == "aarch64" and Path("/etc/os-release").read_text().splitlines().count(
        'VERSION_ID="22.04"') == 1 and sys.version_info[:2] == (3, 10), "Expected Jammy ARM64 Python 3.10 runner")
    identity = raw.candidate.packager_identity()
    require(identity[0] == sha, "Approved main does not match the clean packager checkout")
    return mode, identity, workspace, scratch


def recipe_bodies(data):
    require(len(data) == RECIPE_PIN["bytes"] and bridge.sha(data) == RECIPE_PIN["sha256"],
            "Exact historical qualification workflow changed")
    lines = data.splitlines(keepends=True)
    starts = [i for i, line in enumerate(lines) if line.startswith(b"      - ")]
    sections = [lines[start:end] for start, end in zip(starts, starts[1:] + [len(lines)])]
    qualified = {}
    for section in sections:
        name = section[0].removeprefix(b"      - name: ").rstrip().decode("ascii")
        if name not in BODIES:
            continue
        require(name not in qualified and section.count(b"        run: |\n") == 1, "Ambiguous qualification step")
        body = section[section.index(b"        run: |\n") + 1:]
        require(all(line == b"\n" or line.startswith(b"          ") for line in body),
                "Unexpected qualification script indentation")
        script = b"".join(line.removeprefix(b"          ") for line in body)
        require(bridge.sha(script) == BODIES[name] and b"$" + b"{{" not in script, "Qualification script bytes changed")
        qualified[name] = script
    require(tuple(qualified) == tuple(BODIES), "Wrong qualification step inventory or order")
    return qualified


def import_product_origin(workspace):
    # The exact product origin is on the qualification branch, not a main
    # ancestor. Read its already verified local checkout, without remote fetch
    # or worktree changes, into the packager Git object database.
    git = raw.candidate.base_recipes.git
    source = workspace / "product"
    require(raw.candidate.base_recipes.clean_checkout(source) == materials.PRODUCT, "Wrong product origin")
    commit, tree = materials.PRODUCT
    git(materials.ROOT, "-c", "protocol.allow=never", "-c", "protocol.file.allow=always",
        "fetch", "--depth=1", "--update-shallow", "--no-tags", "--no-recurse-submodules",
        "--no-write-fetch-head", str(source), commit)
    require(raw.candidate.base_recipes.oid(materials.ROOT, commit + "^{commit}") == commit
            and raw.candidate.base_recipes.oid(materials.ROOT, commit + "^{tree}") == tree,
            "Exact product origin missing from the packager object database")


def replay(workspace, scratch, mode):
    git = raw.candidate.base_recipes.git
    for path, target in CHECKOUTS.items():
        require(raw.candidate.base_recipes.clean_checkout(workspace / path) == target, "Wrong immutable replay checkout")
    if mode == "stage-reviewed":
        import_product_origin(workspace)
    history = workspace / "qualification-recipe"
    require(git(history, "rev-parse", "HEAD:" + RECIPE).decode().strip() == RECIPE_BLOB,
            "Wrong historical qualification workflow blob")
    scripts = recipe_bodies(git(history, "cat-file", "blob", RECIPE_BLOB))
    for name, want in (("node", "v24.24.0"), ("npm", "11.21.3"), ("go", "go version go1.26.12 linux/arm64")):
        cmd = [name, "version" if name == "go" else "--version"]
        require(subprocess.check_output(cmd, text=True).strip() == want, "Unqualified native tool: " + name)
    require(shutil.disk_usage(scratch).free >= 6 * 1024 * raw.MIB, "Insufficient same-runner replay scratch")
    with tempfile.TemporaryDirectory(prefix="cold-qualification-shell-", dir=scratch) as folder:
        work = Path(folder)
        home = work / "home"
        home.mkdir()
        env = {"PATH": os.environ["PATH"], "HOME": str(home), "LC_ALL": "C", "TZ": "UTC", "CI": "true",
               "RUNNER_OS": "Linux", "RUNNER_TEMP": str(scratch), "GITHUB_WORKSPACE": str(workspace),
               "WRANGLER_SEND_METRICS": "false", "AWS_EC2_METADATA_DISABLED": "true",
               "GOTOOLCHAIN": "local", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1",
               "GIT_TERMINAL_PROMPT": "0"}
        require(not (scratch / "cold-stock").exists() and not list(scratch.glob("cold-arm64-source-only.*")),
                "Replay needs fresh same-runner output locations")
        for i, (name, body) in enumerate(scripts.items()):
            cmd = work / f"step-{i}.sh"
            cmd.write_bytes(body)
            print("Replaying reviewed step:", name, flush=True)
            # No tokens, credentials, workflow command file handles, runner
            # expression interpolation, historical trigger or Actions steps.
            subprocess.run(["bash", "--noprofile", "--norc", "-e", "-o", "pipefail", cmd],
                           cwd=workspace, env=env, check=True, timeout=45 * 60)
    with (scratch / "cold-arm64-native-proof-complete").open("xb") as completion:
        completion.write((RECIPE_BLOB + "\n").encode())


def bootstrap_approval(data, sha, identity):
    require(0 < len(data) <= BOOTSTRAP_LIMIT and bridge.digest(sha) and bridge.sha(data) == sha,
            "Missing independently pinned raw supplement approval")
    approval = bridge.parsed(data)
    bridge.keys(approval, {"format", "scope", "rawApproval", "supplement"}, "raw supplement approval")
    require(type(approval["format"]) is int and approval["format"] == 1
            and approval["scope"] == "reviewed-arm64-qualification-supplement-only", "Wrong raw supplement scope")
    supplement = approval["supplement"]
    bridge.keys(supplement, {"bytes", "sha256"}, "supplement bytes")
    release.pin(supplement, SUPPLEMENT_LIMIT)
    detached = bridge.encoded(approval["rawApproval"])
    plan = raw.approval(detached, bridge.sha(detached))
    require((plan["packagerCommit"], plan["packagerTree"]) == identity, "Supplement targets another packager")
    return supplement, detached, plan


def supplement_url(sha):
    require(bridge.digest(sha), "Expected reviewed supplement digest")
    prefix = "keep-it-cold-review-supplement-" + sha
    return f"https://github.com/{bridge.REPO}/releases/download/{prefix}/{prefix}.zip"


def read_supplement(source, pin, work, plan):
    with source.open("rb") as file:
        release.verify_stream(file, pin)
        file.seek(0)
        with ZipFile(file) as archive:
            seen = archive.infolist()
            entries = {entry.filename: entry for entry in seen}
            require(len(entries) == len(seen) and SUPPLEMENT_REQUIRED <= entries.keys() <=
                    SUPPLEMENT_REQUIRED | {"runtime-overlay/bundle-digests.json"}
                    and all(materials.non_linked(entry) for entry in seen), "Unexpected reviewed supplement members")
            contents = {}
            for name, limit in (("review.json", raw.candidate.REVIEW_LIMIT), (bridge.TOOLS, bridge.TOOLS_LIMIT)):
                require(0 < entries[name].file_size <= limit, "Oversized supplement metadata")
                contents[name] = archive.read(entries[name])
            bom, _ = materials.verified_review(contents["review.json"], plan)
            bridge.validate_tools(contents[bridge.TOOLS], plan["toolsLockSha256"])
            reviewed = work / "reviewed"
            reviewed.mkdir(mode=0o700)
            for name, body in contents.items():
                (reviewed / name).write_bytes(body)
            for name in sorted(entries.keys() - contents.keys()):
                subject = name.replace("runtime-overlay/", "runtime/", 1)
                require(subject in bom["files"], "Unreviewed supplement member")
                info = bom["files"][subject]
                require(entries[name].file_size == info["bytes"], "Unexpected supplement member length")
                dest = reviewed / name
                dest.parent.mkdir(mode=0o700, exist_ok=True)
                with archive.open(entries[name]) as data:
                    release.verified_write(data, dest, info)
            require(("runtime/bundle-digests.json" in bom["files"]) ==
                    ("runtime-overlay/bundle-digests.json" in entries), "Missing scoped supplement receipt")
            materials.verify_remaining(reviewed / materials.REMAINING, bom["files"][materials.REMAINING], plan, bom)
    return reviewed


def protected_approval(identity, env):
    return bootstrap_approval(env.get(APPROVAL_BODY_ENV, "").encode(), env.get(APPROVAL_PIN_ENV), identity)


def no_stale_supplement(scratch):
    old = scratch / "cold-reviewed-supplement"
    require(not old.exists() and not old.is_symlink(), "Stale supplemental data is not trusted")


def preflight_supplement(identity, env, get=release.api_json):
    pin, _, _ = protected_approval(identity, env)
    tag = "keep-it-cold-review-supplement-" + pin["sha256"]
    release_row = get("releases/tags/" + tag, allow_absent=True)
    require(type(release_row) is dict and release_row.get("tag_name") == tag
            and release_row.get("draft") is False, "Approved public supplement is unavailable")
    rows = [row for row in release_row.get("assets", []) if row.get("name") == tag + ".zip"]
    require(len(rows) == 1 and rows[0].get("state") == "uploaded"
            and rows[0].get("size") == pin["bytes"] and rows[0].get("digest") == "sha256:" + pin["sha256"]
            and rows[0].get("browser_download_url") == supplement_url(pin["sha256"]),
            "Approved public supplement metadata differs")
    # Only metadata is read before the browser, not the supplemental files.


def fetch_supplement(pin, plan, folder):
    require(shutil.disk_usage(folder).free >= pin["bytes"] + SUPPLEMENT_LIMIT,
            "Insufficient raw supplement scratch")
    # Content-addressed public bootstrap input, independent of both the raw and
    # sealed Actions artifacts. No token or caller-supplied transfer URL.
    package = folder / "supplement.zip"
    with release.request(supplement_url(pin["sha256"])) as response:
        signed = None
        if response.status == 302:
            signed = release.signed_location(response)
        else:
            require(response.status == 200, "Reviewed raw supplement is unavailable")
            release.verified_write(response, package, pin)
    if signed is not None:
        with release.request(signed) as response:
            require(response.status == 200, "Reviewed raw supplement download failed")
            release.verified_write(response, package, pin)
    reviewed = read_supplement(package, pin, folder, plan)
    package.unlink()
    return reviewed


def evidence(scratch):
    require(raw.small(scratch / "cold-arm64-native-proof-complete", 41, "native replay completion") ==
            (RECIPE_BLOB + "\n").encode(), "No successfully completed exact native/browser replay")
    base = scratch / "cold-stock"
    choices = sorted(scratch.glob("cold-arm64-source-only.*"))
    require(len(choices) == 1 and choices[0].resolve() == choices[0] and choices[0].is_dir(),
            "Expected exactly one same-run source measurement directory")
    measured = choices[0]
    game = base / "site/keep-it-cold"
    runtime = game / "practice/arm64-e2e-proof"
    raw.verify_runtime_payload(runtime)
    pkg_table = file_pin(base / "debian-qa/after-1.tsv", raw.DPKG["bytes"], "guest package table")
    notice = file_pin(runtime / "DEBIAN-AWSCLI-NOTICE.txt", 8 * raw.MIB, "Debian CLI notice")
    raw.native_records(base, measured, {"runtime/arm64-assets.json": raw.PAYLOAD,
        "sources/guest-dpkg.tsv": pkg_table, "runtime/DEBIAN-AWSCLI-NOTICE.txt": notice})
    with raw.open_input(measured / "external-inputs.tar", "external inputs") as (stream, size):
        require(size == materials.EXTERNAL["bytes"], "Wrong qualified external inputs length")
        release.verify_stream(stream, materials.EXTERNAL)
    return base, measured, disk_fingerprints(game)


def file_pin(path, limit, name, whole=None):
    with raw.open_input(path, name) as (stream, size):
        require(0 < size <= limit, "Unexpected qualified asset length")
        digest = hashlib.sha256()
        count = 0
        for block in iter(lambda: stream.read(raw.MIB), b""):
            count += len(block)
            require(count <= size, "Qualified asset grew while reading")
            digest.update(block)
            if whole is not None:
                whole.update(block)
        require(count == size, "Qualified asset changed while reading")
        return {"bytes": size, "sha256": digest.hexdigest()}


def disk_fingerprints(game):
    manifest = raw.small(game / "arm64-disk-manifest.json", 24 * 1024, "qualified disk manifest")
    disk = bridge.parsed(manifest)
    parts = disk["hashes"]
    remaining = raw.DISK["bytes"]
    require(type(parts) is list and all(bridge.digest(part) for part in parts)
            and len(parts) == (remaining + raw.PAYLOAD_PART - 1) // raw.PAYLOAD_PART
            and disk["byteLength"] == remaining, "Wrong qualified disk inventory")
    pins = {"disk/arm64-disk-manifest.json": {"bytes": len(manifest), "sha256": bridge.sha(manifest)}}
    whole = hashlib.sha256()
    for digest in parts:
        length = min(remaining, raw.PAYLOAD_PART)
        name = digest + ".part"
        pin = file_pin(game / "arm64-parts" / name, length, "qualified disk part", whole)
        require(pin == {"bytes": length, "sha256": digest}, "Qualified disk part content changed")
        pins["disk/arm64-parts/" + name] = pin
        remaining -= length
    require(remaining == 0 and whole.hexdigest() == raw.DISK["sha256"], "Ordered qualified disk changed")
    return pins


def observe(base, disk_pins):
    # Public file-name/byte digests from the allowlisted runtime and disk.
    # No source contents, logs, credentials or guest state in the summary.
    runtime = base / "site/keep-it-cold/practice/arm64-e2e-proof"
    files = {"runtime/" + p.relative_to(runtime).as_posix(): p for p in runtime.rglob("*") if not p.is_dir()}
    raw.require_runtime_inventory(files)
    pins = {name: file_pin(path, 25 * raw.MIB, name) for name, path in sorted(files.items())}
    print(bridge.encoded({"scope": "same-run-raw-qualification-fingerprints-only", "releaseReady": False,
                          "recipeGitBlob": RECIPE_BLOB, "runtimeUncorrected": pins, "disk": disk_pins,
                          "sources/external-inputs.tar": materials.EXTERNAL,
                          "sources/guest-dpkg.tsv": raw.DPKG}).decode(), end="")


def stage_reviewed(scratch, base, measured, identity, env):
    # Rebind both the approved supplement and the nested raw review to the
    # original independent Environment pin, not to two co-located scratch files.
    pin, detached, plan = protected_approval(identity, env)
    no_stale_supplement(scratch)
    with tempfile.TemporaryDirectory(prefix="cold-raw-approved-", dir=scratch) as directory:
        folder = Path(directory)
        reviewed = fetch_supplement(pin, plan, folder)
        approval = folder / "approval.json"
        with approval.open("xb") as stream:
            stream.write(detached)
        return raw.stage(base, measured, reviewed, approval, bridge.sha(detached),
                         scratch / "keep-it-cold-arm64-raw")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("operation", choices=("guard", "preflight", "replay", "finish-proof", "finish-reviewed"))
    action = cli.parse_args().operation
    os.umask(0o077)
    mode, identity, workspace, scratch = context()
    if action in {"guard", "replay", "finish-proof"}:
        require(not any(os.environ.get(name) for name in APPROVAL_ENV),
                "Protected supplement approval does not belong in this step")
    if action == "guard":
        return
    if action in {"preflight", "finish-reviewed"}:
        require(mode == "stage-reviewed", "Only the reviewed stage can use supplement approval")
        if not all(os.environ.get(name) for name in APPROVAL_ENV):
            sys.exit("Stage-reviewed needs the independent supplement approval and its detached SHA-256.")
    if action == "preflight":
        preflight_supplement(identity, os.environ)
    elif action == "replay":
        no_stale_supplement(scratch)
        replay(workspace, scratch, mode)
    elif action == "finish-proof":
        require(mode == "proof-only", "Fingerprint output is restricted to proof-only mode")
        base, _, disk_pins = evidence(scratch)
        observe(base, disk_pins)
        print("Same-run defensive proof and measured hashes verified. No material staged, retained or published.")
    elif action == "finish-reviewed":
        base, measured, _ = evidence(scratch)
        print(bridge.encoded(stage_reviewed(scratch, base, measured, identity, os.environ)).decode(), end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, EOFError, BadZipFile, KeyError, TypeError, subprocess.SubprocessError):
        sys.exit("Protected raw qualification stopped. No material was retained or published.")
