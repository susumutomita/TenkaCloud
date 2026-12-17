"""Pinned Debian CLI package/source inventory, metadata and release gates."""
from collections import Counter
from hashlib import sha256
import io
from itertools import chain
import json
import lzma
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import unquote, urlsplit

from normalize import MIB, require

PROFILE = "debian-awscli-2.23.6-1-arm64"
LOCK_FILE = PROFILE + ".lock.json"
LOCK_HASH = "4ced1fba7abe1dd5125883e8c62a372fd1802ad227c1aeb41d18f8a6685bdd2c"
BASE_IMAGE = {"bytes": 77791232, "sha256": "15c80aff5089bf6cbcd82964bcecafa1bea5086aa526170bcbd4974b947cdf78"}
SNAPSHOT = "20261116T000000Z"
NOBLE_GPGV_ARM64_SHA256 = "aa64c9711950d5f6fe3bbc7aecb0fb661e7f57b255939991eb541e0346e2ae25"
JAMMY_GPGV_ARM64_SHA256 = "e8bad70745029fb1e2dc7edfa98cfd68bd6b551e14b1920fbb3d5efeffc01722"
DEBIAN = "https://snapshot.debian.org/archive/debian/" + SNAPSHOT + "/"
SIMULATOR = "3db2a08c04175af48f28bb7baeb2adcd7fea255f"
SIMULATOR_TREE = "36eca85acd6bb6237a8ff640a86ae93ba404b8ef"
UNKERNEL = "8c60aa603a3e57e385b2abc7217702faf9a6cf81"
TOOL_PINS = {
    "erofs-utils-1.9.4.tar.gz": {
        "url": "https://github.com/erofs/erofs-utils/archive/refs/tags/v1.9.4.tar.gz",
        "sha256": "7d135aa2550326a5acf20f53c518aea5a8900015ce50700044e40f818c31dd80",
        "bytes": 273489,
    },
    "lz4-1.10.0.tar.gz": {
        "url": "https://github.com/lz4/lz4/releases/download/v1.10.0/lz4-1.10.0.tar.gz",
        "sha256": "537512904744b35e232912055ccf8ec66d768639ff3abe5788d90d792ec5f48b",
        "bytes": 387114,
    },
    "zstd-1.5.7.tar.gz": {
        "url": "https://github.com/facebook/zstd/releases/download/v1.5.7/zstd-1.5.7.tar.gz",
        "sha256": "eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3",
        "bytes": 2434947,
    },
}
INDEX = {
    "InRelease": {
        "bytes": 140421,
        "sha256": "0584fba32e13e0ab8285fb16c27adea1ec03a73669c18702821094fd6ca86675",
        "url": DEBIAN + "dists/trixie/InRelease",
    },
    "Sources.xz": {
        "bytes": 10540436,
        "sha256": "6002f81f463a2d976d84b34170367cc16da2d60bd0ba9ab9d868d6e1c1a935d9",
        "url": DEBIAN + "dists/trixie/main/source/Sources.xz",
    },
    "Packages.xz": {
        "bytes": 9614192,
        "sha256": "be16b37b2f740f066ea93d35d56f04f94d63693e5a3eb421b052bf86fae75bcd",
        "url": DEBIAN + "dists/trixie/main/binary-arm64/Packages.xz",
    },
}
KEYS = {
    "debian-archive-trixie-automatic.pgp": (
        "04B54C3CDCA79751B16BC6B5225629DF75B188BD",
        "8dbd0029697f8c9b009eeb9a153c6536b62ca031fa0a5b4cec74e8d718fccef6",
    ),
    "debian-archive-trixie-stable.pgp": (
        "41587F7DB8C774BCCF131416762F67A0B2C39DE4",
        "abced156a22aa8683b228299ac35c1ea51515eef900cec0e562f56716dfe3915",
    ),
}
FILE_RE = re.compile(r"[\w.+~:-]+", re.ASCII)
PKG_RE = re.compile(r"[a-z0-9][a-z0-9.+-]+")
HEX_RE = re.compile(r"[a-f0-9]{64}")


def digest(blob):
    return sha256(blob).hexdigest()


def canonical(value):
    return (json.dumps(value, sort_keys=True, indent=2, ensure_ascii=True) + "\n").encode()


def poolpath(url):
    require(url.startswith(DEBIAN + "pool/main/"), "Not a pinned Debian pool URL")
    parsed = urlsplit(url)
    path = unquote(parsed.path.removeprefix(urlsplit(DEBIAN).path))
    require(not parsed.fragment and not parsed.query and all(
        FILE_RE.fullmatch(piece) and piece not in (".", "..") for piece in path.split("/")
    ), "Invalid Debian pool path")
    # Reject escaped separators and traversal before deriving canonical mirrors.
    require(all(x not in parsed.path.lower() for x in ("%2f", "%5c", "%2e")),
            "Invalid encoded path")
    return path


def fixed(row, name, limit):
    require(type(row["bytes"]) is int and 0 < row["bytes"] <= limit and HEX_RE.fullmatch(row["sha256"]),
            "Invalid artifact pin: " + name)
    return row


def load_lock(directory):
    record = (directory / LOCK_FILE).read_bytes()
    require(digest(record) == LOCK_HASH, "Debian CLI lock changed")
    lock = json.loads(record)
    return record, lock, package_plan(lock)


def package_plan(lock):
    source = lock["source"]
    delta = lock["candidate"]
    base = lock["image"]["installedPackages"]
    inventory = "".join("\t".join(p) + "\n" for p in base).encode()
    base_versions = {(name, version) for _, name, version in base}
    require(len(base) == lock["base"] == 151 and len({p[0] for p in base}) == 151 and len(base_versions) == 106,
            "Unexpected Debian base package inventory")
    require(digest(inventory) == lock["image"]["originalInventorySha256"], "Debian base inventory digest differs")
    require(lock["image"]["originalDiskSha256"] == BASE_IMAGE["sha256"] and
            lock["image"]["originalDiskBytes"] == BASE_IMAGE["bytes"] and
            lock["image"]["upstreamRevision"] == UNKERNEL and lock["snapshot"] == SNAPSHOT,
            "Debian image origin differs")
    require(len(delta) == lock["count"] == 35 and sum(int(x["Size"]) for x in delta.values()) == 21076868,
            "Unexpected Debian CLI binary count or size")
    require(Counter(x["Architecture"] for x in delta.values()) == {"all": 20, "arm64": 15} and
            delta["awscli"]["Version"] == "2.23.6-1" and not ({p[0].split(":", 1)[0] for p in base} & delta.keys()),
            "Unexpected duplicate base package or incompatible CLI variant")
    require(not source["missing"] and not lock["baseMismatches"] and not lock["conflicts"], "Debian closure incomplete")

    wants = {}
    for key, item in sorted(delta.items()):
        path = poolpath(item["url"])
        require(item["Package"] == key and PKG_RE.fullmatch(key) and path.endswith(".deb"),
                "Invalid Debian package: " + key)
        wants[path] = (key, fixed({
            "bytes": int(item["Size"]), "sha256": item["SHA256"], "url": item["url"]
        }, key, 32*MIB))
    require(len(wants) == 35 and len({p.rsplit("/", 1)[-1] for p in wants}) == 35, "Duplicate binary archive")

    pinned_pairs = {tuple(p["sourcePin"]) for p in delta.values()}
    want_sources = {(name, row["version"]) for name, row in source["packages"].items()}
    require(pinned_pairs == want_sources and len(want_sources) == lock["sourceCount"] == 28 and
            not (base_versions & want_sources), "Source-version mapping not exact")

    files = {}
    for name, row in sorted(source["packages"].items()):
        require(PKG_RE.fullmatch(name), "Invalid source name")
        dsc, parent = 0, set()
        for item in row["files"]:
            package_path = poolpath(item["url"])
            dirname, basename = package_path.rsplit("/", 1)
            require(dirname.endswith("/" + name), "Source in wrong pool component")
            archive_path = name + "/" + basename
            require(archive_path not in files and basename.startswith(name + "_") and (
                basename.endswith(".dsc") or re.search(r"\.tar\.(?:gz|xz|bz2|zst)(?:\.asc)?$", basename)
            ), "Invalid or duplicate source member: " + archive_path)
            parent.add(dirname)
            dsc += basename.endswith(".dsc")
            files[archive_path] = fixed(item, archive_path, 64*MIB)
        require(dsc == 1 and len(parent) == 1, "Missing descriptor or inconsistent source directory")
    require(len(files) == lock["sourceFiles"] == 81 and
            sum(p["bytes"] for p in files.values()) == lock["sourceBytes"] == 66929660, "Wrong source closure")
    return files


def archive_tables(raw):
    """Parse a bounded RFC822 Debian data set, leaving continuation newlines."""
    stanza = {}
    key = None
    for line in chain(raw.splitlines(), ("",)):
        if not line.strip():
            if stanza:
                yield stanza
            stanza = {}
            key = None
        elif line[:1] in (" ", "\t"):
            require(key is not None, "Orphan Debian field continuation")
            stanza[key] += "\n" + line[1:]
        else:
            key, sep, value = line.partition(":")
            require(sep and re.fullmatch(r"[A-Za-z0-9-]+", key) and key not in stanza,
                    "Duplicate or malformed Debian field")
            stanza[key] = value.lstrip()


def triples(row):
    out = {}
    for line in row.splitlines():
        if not line:
            continue
        h, n, path = line.split()
        require(path and path not in out and HEX_RE.fullmatch(h) and n.isdecimal(), "Malformed signed file digest")
        out[path] = (int(n), h)
    return out


def decode_index(blob):
    with lzma.LZMAFile(io.BytesIO(blob)) as src:
        data = src.read(128*MIB + 1)
    require(len(data) <= 128*MIB, "Debian metadata inflated past budget")
    return data.decode("utf-8")


def validate_metadata(lock, release, sources, packages):
    row, = list(archive_tables(release))
    require(row.get("Codename") == "trixie" and row.get("Suite") == "stable", "Wrong signed distribution")
    table = triples(row["SHA256"])
    for leaf, key, blob in [
        ("main/source/Sources.xz", "Sources.xz", sources),
        ("main/binary-arm64/Packages.xz", "Packages.xz", packages),
    ]:
        require(table.get(leaf) == (len(blob), digest(blob)) == (INDEX[key]["bytes"], INDEX[key]["sha256"]),
                "Index does not match signed release: " + leaf)
    wanted = {name: row["version"] for name, row in lock["source"]["packages"].items()}
    found = set()
    for pkg in archive_tables(decode_index(sources)):
        name = pkg["Package"]
        if wanted.get(name) != pkg["Version"]:
            continue
        require(name not in found, "Duplicate selected Debian source")
        package = lock["source"]["packages"][name]
        expected = {
            poolpath(x["url"]).removeprefix(pkg["Directory"] + "/"): (x["bytes"], x["sha256"])
            for x in package["files"]
        }
        require(triples(pkg["Checksums-Sha256"]) == expected, "Debian Sources SHA-256 mismatch: " + name)
        found.add(name)
    require(found == set(wanted), "A locked source is absent from the signed Debian index")

    found = set()
    for pkg in archive_tables(decode_index(packages)):
        name = pkg["Package"]
        p = lock["candidate"].get(name)
        if p is None or (p["Version"], p["Architecture"]) != (pkg["Version"], pkg["Architecture"]):
            continue
        source = re.fullmatch(r"(\S+)(?: \(([^)]+)\))?", pkg.get("Source", name))
        require(source is not None and [source[1], source[2] or pkg["Version"]] == p["sourcePin"] and
                pkg["SHA256"] == p["SHA256"] and pkg["Size"] == p["Size"] and
                pkg["Filename"] == poolpath(p["url"]) and name not in found,
                "Debian Packages SHA-256/source mismatch: " + name)
        found.add(name)
    require(found == set(lock["candidate"]), "A locked .deb is absent from the signed Debian index")


def _sqv_cleartext(raw, keydir):
    with tempfile.TemporaryDirectory(prefix="tenkacloud-debian-metadata-") as root:
        work = Path(root)
        signed = work/"InRelease"
        signed.write_bytes(raw)
        keys = []
        for k, (_, sha) in KEYS.items():
            raw = (keydir/k).read_bytes()
            require(len(raw) <= 8192 and digest(raw) == sha, "Unknown Debian trust anchor: " + k)
            key = work/k
            key.write_bytes(raw)
            keys.extend(("--keyring", str(key)))
        env = {**{k:os.environ[k] for k in ("PATH",) if k in os.environ}, "LC_ALL": "C"}
        output = work/"Release"
        subprocess.run(["sqv", "--signatures", "2", "--cleartext", "--output", str(output),
                        *keys, str(signed)], env=env, check=True, timeout=30)
        release = output.read_text(encoding="utf-8")
    return release


def _ubuntu_arm64(version):
    if os.uname().sysname != "Linux" or os.uname().machine != "aarch64":
        return False
    tags = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines()
                if line and not line.startswith("#") and "=" in line)
    return tags.get("ID", "").strip('"') == "ubuntu" and tags.get("VERSION_ID", "").strip('"') == version


def _noble_arm64():
    return _ubuntu_arm64("24.04")


def _jammy_arm64():
    return _ubuntu_arm64("22.04")


def _noble_gpgv_cleartext(raw, keydir, binary):
    require(_noble_arm64(), "The independently pinned gpgv requires Ubuntu 24.04 ARM64")
    from verify_debian_release_gpgv import verified_cleartext
    return verified_cleartext(raw, keydir, gpgv=binary, expected_binary_sha256=NOBLE_GPGV_ARM64_SHA256)


def _jammy_gpgv_cleartext(raw, keydir, binary):
    require(_jammy_arm64(), "The independently pinned gpgv requires Ubuntu 22.04 ARM64")
    from verify_debian_release_gpgv import JAMMY_BANNER, verified_cleartext
    return verified_cleartext(raw, keydir, gpgv=binary, expected_binary_sha256=JAMMY_GPGV_ARM64_SHA256,
                              expected_banner=JAMMY_BANNER)


def checked_index(read, lock, keydir, *, noble_gpgv=None, jammy_gpgv=None):
    require(noble_gpgv is None or jammy_gpgv is None, "Select at most one explicit gpgv profile")
    artifacts = {}
    for name, pin in sorted(INDEX.items()):
        blob = read(name, pin)
        require((len(blob), digest(blob)) == (pin["bytes"], pin["sha256"]), "Metadata pin mismatch: " + name)
        artifacts[name] = blob
    # Do not change verifier when the selected verifier rejects.
    if noble_gpgv is not None:
        release = _noble_gpgv_cleartext(artifacts["InRelease"], keydir, noble_gpgv)
    elif jammy_gpgv is not None:
        release = _jammy_gpgv_cleartext(artifacts["InRelease"], keydir, jammy_gpgv)
    else:
        release = _sqv_cleartext(artifacts["InRelease"], keydir)
    validate_metadata(lock, release, artifacts["Sources.xz"], artifacts["Packages.xz"])
    return artifacts


def descriptor_check(blob, name, record, files):
    text = blob.decode("utf-8")
    require(text.startswith("-----BEGIN PGP SIGNED MESSAGE-----") and
            "\n-----BEGIN PGP SIGNATURE-----" in text, "Malformed Debian descriptor: " + name)
    body = text.split("\n\n", 1)[1].split("\n-----BEGIN PGP SIGNATURE-----", 1)[0]
    fields, = list(archive_tables("\n".join(line.removeprefix("- ") for line in body.splitlines())))
    expected = {k.split("/", 1)[1]: (v["bytes"], v["sha256"]) for k, v in files.items()
                if k.startswith(name + "/") and not k.endswith(".dsc")}
    require(fields["Source"] == name and fields["Version"] == record["version"] and
            triples(fields["Checksums-Sha256"]) == expected, "Source descriptor disagrees with signed archive: " + name)
