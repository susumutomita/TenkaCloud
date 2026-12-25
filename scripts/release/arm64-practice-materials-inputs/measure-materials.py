#!/usr/bin/env python3
"""Measure or stage only independently pinned review evidence; no download, extraction or release."""
import argparse
import gzip
import hashlib
import io
import json
import os
import re
import stat
import tarfile
from contextlib import nullcontext
from pathlib import Path, PurePosixPath

MIB = 1 << 20
MAX_RAW = 160*MIB
LOCK_SHA = "56c47f55509066bcfc83a14bf93a7cf8d53ff39e30d48940cffad392979710e6"
INPUTS = 313
SCOPE = "bounded-public-source-materials-review-not-release"
OUTPUT = "remaining-public-inputs.evidence.tar.gz"
DEFAULT_LOCK = Path(__file__).resolve().with_name("remaining-public-inputs.lock.json.orig")
DIGEST = re.compile(r"[0-9a-f]{64}")
NAME = re.compile(r"[-A-Za-z0-9_.@+~]+(?:/[-A-Za-z0-9_.@+~]+)*")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def pairs(entries):
    values = dict(entries)
    require(len(values) == len(entries), "Duplicate JSON key")
    return values


def decode(raw):
    return json.loads(raw, object_pairs_hook=pairs)


def exact_path(path):
    path = path.absolute()
    require(path.resolve(strict=True) == path, "Expected isolated canonical path (no symlinks)")
    return path


def stream(path):
    path = exact_path(path)
    require(stat.S_ISREG(path.stat().st_mode), "Expected regular material")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    if not stat.S_ISREG(os.fstat(fd).st_mode):
        os.close(fd)
        raise ValueError("Expected true regular file descriptor")
    return os.fdopen(fd, "rb")


def small(path, cap):
    with stream(path) as f:
        raw = f.read(cap + 1)
    require(0 < len(raw) <= cap, "Small evidence file exceeds bounds")
    return raw


def require_member(name):
    require(isinstance(name, str) and len(name) <= 255 and NAME.fullmatch(name)
            and all(part not in (".","..") for part in PurePosixPath(name).parts),
            "Invalid source member path")
    # Fail if the exact pinned path cannot be represented in USTAR.
    tarfile.TarInfo(name).tobuf(tarfile.USTAR_FORMAT, encoding="ascii", errors="strict")


def prepare_lock(lock):
    raw = small(lock, 512*1024)
    require(hashlib.sha256(raw).hexdigest() == LOCK_SHA, "Wrong reviewed material manifest SHA")
    val = decode(raw)
    require(val.get("scope") == SCOPE and val.get("releaseReady") is False, "Wrong material review scope")
    rows = val["inputs"]
    require(len(rows) == INPUTS and sum(x["bytes"] for x in rows.values()) <= MAX_RAW, "Exact bounded input set missing")
    for name,row in rows.items():
        require_member(name)
        require(type(row["bytes"]) is int and 0 < row["bytes"] < 64*MIB
                and isinstance(row["sha256"],str) and DIGEST.fullmatch(row["sha256"]),
                "Wrong material byte ceiling/hash")
        ancestors = (name[:i] for i,v in enumerate(name) if v=="/")
        require(not any(a in rows for a in ancestors), "Conflicting material file and directory")
    return val,raw


def local_materials(root, rows):
    root = exact_path(root)
    require(root.is_dir(), "Expected isolated material root")
    p = {}
    for path in root.rglob("*"):
        require(not path.is_symlink(), "Unexpected symlink in material root")
        if path.is_dir():
            continue
        relative = path.relative_to(root).as_posix()
        require(relative in rows and stat.S_ISREG(path.stat().st_mode),
                "Unknown or irregular input under material root")
        p[relative] = path
    require(p.keys() == rows.keys(), "Whole exact pin set not yet materialized")
    return p


def diagnostic_materials(mapping, rows):
    val = decode(small(mapping, 128*1024))
    require(isinstance(val,dict) and val and val.keys() <= rows.keys(), "Unknown local input artifact")
    require(all(isinstance(p,str) and Path(p).is_absolute() for p in val.values()),
            "Local observations must name explicit file paths")
    return {name:Path(path) for name,path in val.items()}


class DigestReader:
    def __init__(self, f):
        self.f = f
        self.val = hashlib.sha256()
        self.count = 0

    def read(self, n):
        require(0 <= n <= MIB, "Expected bounded source reads")
        out = self.f.read(n)
        self.val.update(out)
        self.count += len(out)
        return out


class MeasuredGzipSink:
    def __init__(self, dst):
        self.dst = dst
        self.sha = hashlib.sha256()
        self.size = 0

    def write(self, data):
        self.size += len(data)
        require(self.size <= MAX_RAW, "Measured evidence gzip exceeded cap")
        self.sha.update(data)
        if self.dst is not None:
            self.dst.write(data)
        return len(data)

    def flush(self):
        if self.dst is not None:
            self.dst.flush()


def tarentry(tar,name,size,file):
    info=tarfile.TarInfo(name)
    info.mode=0o644
    info.size=size
    tar.addfile(info,file)


def stage(receipt, raw, paths, out=None):
    rows = receipt["inputs"]
    used = count = 0
    sink = MeasuredGzipSink(out)
    with gzip.GzipFile(filename="",mode="wb",fileobj=sink,mtime=0,compresslevel=6) as gz:
        with tarfile.open(fileobj=gz,format=tarfile.USTAR_FORMAT,mode="w|",bufsize=128*1024) as tar:
            index = b"" if paths.keys()==rows.keys() else (json.dumps({"missingInputs":sorted(rows.keys()-paths.keys()),
                "scope":"partial-local-cache-measurement-not-a-complete-pack"},separators=(",",":"))+"\n").encode()
            if index:
                tarentry(tar,"PARTIAL-CACHE-MEASUREMENT.json",len(index),io.BytesIO(index))
            tarentry(tar,"SOURCE-INVENTORY.json",len(raw),io.BytesIO(raw))
            for name,path in sorted(paths.items()):
                pin=rows[name]
                with stream(path) as f:
                    require(os.fstat(f.fileno()).st_size==pin["bytes"],"Material byte length drift: "+name)
                    reader=DigestReader(f)
                    tarentry(tar,name,pin["bytes"],reader)
                    require(reader.count==pin["bytes"] and reader.val.hexdigest()==pin["sha256"] and not f.read(1),
                            "Material bytes changed: "+name)
                used+=pin["bytes"]; count+=1
                require(used <= MAX_RAW,"Material count/size bound exceeded")
    budget=receipt["budget"]
    base=sum(budget[k] for k in ("externalTarExactBytes","principalProductSampleExactCompressedBytes",
                                   "principalSimulatorExactCompressedBytes","reserveReviewBytes"))
    residual=budget["sourceLimitBytes"]-base-sink.size
    require(residual > 0,"Evidence gzip would exceed total source budget against measured references")
    return {"scope":SCOPE,"releaseReady":False,"allPlannedInputsMaterialized":count==len(rows),
            "verifiedInputMembers":count,"verifiedPayloadBytes":used,
            "evidenceArchive":{"bytes":sink.size,"sha256":sink.sha.hexdigest()},
            "headroomAfterEvidenceAndHistoricalPeerReferencesOnly":residual,
            "notYetCounted":"real build-recipes, guest-dpkg.tsv, README, approved source additions, and publisher outer transport; if partial, also all unstaged planned inputs",
            "missing":sorted(rows.keys()-paths.keys())}


def main():
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--lock",type=Path,default=DEFAULT_LOCK)
    group=cli.add_mutually_exclusive_group(required=True)
    group.add_argument("--materials",type=Path,help="complete exact isolated material directory")
    group.add_argument("--local-map",type=Path,help="diagnostic partial immutable cache map; cannot emit an archive")
    cli.add_argument("--output",type=Path,help="optionally emit the evidence-only archive; native release tool not called")
    a=cli.parse_args()
    plan,raw=prepare_lock(a.lock)
    if a.materials is not None:
        paths=local_materials(a.materials,plan["inputs"])
    else:
        require(a.output is None,"Partial cache measurements cannot write a distribution object")
        paths=diagnostic_materials(a.local_map,plan["inputs"])
    created=False
    try:
        if a.output is None:
            ctx=nullcontext()
        else:
            out=exact_path(a.output.absolute().parent)/a.output.name
            require(out.name==OUTPUT,"Only the fixed evidence-only archive filename is allowed")
            ctx=out.open("xb")
            created=True
        with ctx as f:
            observation=stage(plan,raw,paths,f)
    except Exception:
        if created:
            out.unlink()
        raise
    print(json.dumps(observation,sort_keys=True,indent=2))


if __name__=="__main__":
    try:
        main()
    except (ValueError,OSError,EOFError,tarfile.TarError) as e:
        raise SystemExit(str(e)) from None
