#!/usr/bin/env python3
"""Stage the pinned Simulator's recovery runtime for the browser worker."""
import argparse
import base64
import gzip
import json
import shutil
import subprocess
import zipfile
from pathlib import Path

PIN = "eb86ff8629f352e06e273dce88d31b0756870f5b"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("simulator", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    simulator = args.simulator.resolve(strict=True)
    output = args.output.resolve()
    version = subprocess.check_output(
        ["git", "-C", simulator, "rev-parse", "HEAD"], text=True
    ).strip()
    if version != PIN:
        raise ValueError("Simulator checkout does not match the browser runtime pin")
    subprocess.run(
        [
            "git", "-C", simulator, "diff", "--quiet", "HEAD", "--",
            "internal/workload/python/assets", "internal/aws/bridge",
        ],
        check=True,
    )
    source = simulator / "internal"
    root = source / "workload/python/assets"
    files = {}
    with zipfile.ZipFile(root / "stdlib.zip") as archive:
        for entry in archive.infolist():
            if entry.is_dir():
                continue
            if any(part in ("", ".", "..") for part in entry.filename.split("/")):
                raise ValueError("Unexpected source archive member")
            name = "python/lib/python3.12/" + entry.filename
            files[name] = base64.b64encode(archive.read(entry)).decode("ascii")
    for member in ("boto3.py", "botocore/__init__.py", "botocore/exceptions.py"):
        data = (source / "aws/bridge" / member).read_bytes()
        files["simulator/modules/" + member] = base64.b64encode(data).decode("ascii")
    output.mkdir(parents=True, exist_ok=True)
    with gzip.GzipFile(
        filename=str(output / "python-files.json.gz"), mode="wb", mtime=0
    ) as artifact:
        artifact.write(json.dumps(files, separators=(",", ":")).encode())
    shutil.copyfile(root / "python.wasm.gz", output / "python.wasm.gz")
    shutil.copyfile(simulator / "third_party/PYTHON-NOTICES.txt", output / "PYTHON-NOTICES.txt")


if __name__ == "__main__":
    main()
