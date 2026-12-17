"""Optional equivalent project-side verifier for a single immutable Debian release.

Keep the default sqv policy until independently reviewed. This is deliberately
not a generic gpgv/apt wrapper, not an automatic fallback, and not a trust bypass.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

RELEASE_SIZE = 140421
RELEASE_SHA256 = "0584fba32e13e0ab8285fb16c27adea1ec03a73669c18702821094fd6ca86675"
VERIFIED_PAYLOAD_SHA256 = "8604eb6fba4e103b48f029f4d945e8c96d07a418b663de8386617d0b78bd3bcf"
VERIFIED_PAYLOAD_BYTES = 138611
GNU_PAYLOAD_BYTES = 138612
GNU_PAYLOAD_SHA256 = "ed56aac47e7911e65ee63aae8d67e29f20e023f840e49f8ed037043a33de138a"
KEYS = {
    "debian-archive-trixie-automatic.pgp": (
        "04B54C3CDCA79751B16BC6B5225629DF75B188BD",
        "8dbd0029697f8c9b009eeb9a153c6536b62ca031fa0a5b4cec74e8d718fccef6",
    ),
    "debian-archive-trixie-stable.pgp": (
        "41587F7DB8C774BCCF131416762F67A0B2C39DE4",
        "abced156a22aa8683b228299ac35c1ea51515eef900cec0e562f56716dfe3915",
    ),
    # The selected Debian InRelease contains a third official Bookworm signer.
    # gpgv returns nonzero if that signature is unknown, even after validating
    # both mandatory Trixie signatures. It cannot substitute for either one.
    "debian-archive-bookworm-automatic.pgp": (
        "B8B80B5B623EAB6AD8775C45B7C5D7D6350947F8",
        "59dbde1397f8edc4e4aa24829ba36f9583ea5b4480091c34b89dad9e56360a19",
    ),
}
BAD = {"BADSIG","ERRSIG","EXPKEYSIG","EXPSIG","REVKEYSIG","KEYEXPIRED","SIGEXPIRED",
       "KEYREVOKED","NO_PUBKEY","NODATA","NO_DATA","ERROR","FAILURE","BADARMOR"}
FPR = re.compile(r"[A-F0-9]{40}")
EXACT_VALID_STATUS = {
    ("4CB50190207B4758A3F73A796ED0E7B82643E131","2026-09-12","1789199778","0","4","0","1","8","01","B8B80B5B623EAB6AD8775C45B7C5D7D6350947F8"),
    ("B8E5F13176D2A7A75220028078DBA3BC47EF2265","2026-09-12","1789199779","0","4","0","1","8","01","04B54C3CDCA79751B16BC6B5225629DF75B188BD"),
    ("41587F7DB8C774BCCF131416762F67A0B2C39DE4","2026-09-12","1789199867","0","4","0","22","8","01","41587F7DB8C774BCCF131416762F67A0B2C39DE4"),
}
# Caller selects a reviewed executable hash and exactly one expected banner.
NOBLE_BANNER = "gpgv (GnuPG) 2.4.4"
JAMMY_BANNER = "gpgv (GnuPG) 2.2.27"


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def sha256_stream(file, max_bytes):
    """One MiB buffer and an explicit read ceiling; works on Python 3.10."""
    h = hashlib.sha256()
    remaining = max_bytes
    while True:
        block = file.read(min(1 << 20, remaining + 1))
        if not block:
            return h.hexdigest()
        remaining -= len(block)
        if remaining < 0:
            raise ValueError("SHA-256 input exceeds its fixed byte ceiling")
        h.update(block)


def probe_status(result):
    if result.returncode != 0:
        raise ValueError("gpgv rejected the pinned signed release")
    good = set()
    for line in result.stderr.decode("utf-8", "replace").splitlines():
        if not line.startswith("[GNUPG:] "):
            continue
        parts = line.split()
        kind = parts[1]
        if kind in BAD:
            raise ValueError("Unacceptable Debian signature status: "+kind)
        if kind == "VALIDSIG":
            if len(parts) != 12 or not FPR.fullmatch(parts[2]) or not FPR.fullmatch(parts[11]):
                raise ValueError("Unexpected gpgv signature status format")
            if parts[11] in good or tuple(parts[2:]) not in EXACT_VALID_STATUS:
                raise ValueError("Duplicate or unacceptable Debian signature")
            good.add(parts[11])
    if good != {f for f,_ in KEYS.values()}:
        raise ValueError("Pinned Debian primary fingerprints not verified")
    # gpgv emits one additional LF at EOF compared to sqv. Require the
    # observed raw hash AND the exact previously authenticated sqv body.
    raw = result.stdout
    if (len(raw),sha(raw)) != (GNU_PAYLOAD_BYTES,GNU_PAYLOAD_SHA256) or not raw.endswith(b"\n"):
        raise ValueError("gpgv output drift")
    payload = raw[:-1]
    if (len(payload),sha(payload)) != (VERIFIED_PAYLOAD_BYTES,VERIFIED_PAYLOAD_SHA256):
        raise ValueError("Verified Debian cleartext does not match the independent sqv proof")
    return payload.decode("utf-8")


def verified_cleartext(raw, keydir, *, expected_binary_sha256,
                       gpgv=Path("/usr/bin/gpgv"), expected_banner=NOBLE_BANNER):
    """Consume only pinned archive metadata and trusted public keyring bytes."""
    if (len(raw),sha(raw)) != (RELEASE_SIZE,RELEASE_SHA256):
        raise ValueError("Wrong Debian InRelease")
    gpgv = gpgv.resolve(strict=True)
    with gpgv.open("rb") as exe:
        if not re.fullmatch(r"[a-f0-9]{64}", expected_binary_sha256) or \
                sha256_stream(exe, 1 << 20) != expected_binary_sha256:
            raise ValueError("Unexpected exact gpgv executable")
    with tempfile.TemporaryDirectory(prefix="restricted-debian-gpgv-") as temp:
        home=Path(temp)
        signed=home/"InRelease"
        signed.write_bytes(raw)
        cmd=[str(gpgv),"--homedir",str(home),"--status-fd","2","--output","-"]
        env={"PATH":"/usr/bin:/bin","HOME":str(home),"LC_ALL":"C","TZ":"UTC","GNUPGHOME":str(home)}
        banner=subprocess.run([str(gpgv),"--version"],env=env,capture_output=True,check=True,timeout=10)
        if (expected_banner not in {NOBLE_BANNER, JAMMY_BANNER} or
                banner.stdout.decode().splitlines()[:1] != [expected_banner]):
            raise ValueError("Unreviewed gpgv CLI version")
        for n,(_,want) in KEYS.items():
            with (keydir/n).open("rb") as source:
                public=source.read(16385)
            if len(public)>16384 or sha(public)!=want:
                raise ValueError("Wrong exact Debian certificate bytes: "+n)
            p=home/n.replace(".pgp",".gpg")
            p.write_bytes(public)
            cmd.extend(("--keyring",str(p)))
        result=subprocess.run([*cmd,str(signed)],env=env,capture_output=True,timeout=30)
        return probe_status(result)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--inrelease",type=Path,required=True)
    p.add_argument("--keyring-dir",type=Path,required=True)
    p.add_argument("--gpgv",type=Path,default=Path("/usr/bin/gpgv"))
    p.add_argument("--gpgv-sha256",required=True)
    p.add_argument("--jammy", action="store_true", help="Smoke test the pinned Jammy 2.2.27 version explicitly")
    a=p.parse_args()
    with a.inrelease.open("rb") as f:
        body=verified_cleartext(f.read(RELEASE_SIZE+1),a.keyring_dir,gpgv=a.gpgv,
                                expected_binary_sha256=a.gpgv_sha256,
                                expected_banner=JAMMY_BANNER if a.jammy else NOBLE_BANNER)
    print(json.dumps({"scope":"exact Debian source archive metadata only","verifier":"gpgv",
                      "binarySha256":a.gpgv_sha256,"primaryFingerprints":sorted(v[0] for v in KEYS.values()),
                      "payloadSha256":sha(body.encode("utf-8")),"releaseReady":False},sort_keys=True))


if __name__=="__main__":
    main()
