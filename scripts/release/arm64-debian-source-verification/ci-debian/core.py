#!/usr/bin/env python3
"""Pinned v1 source input primitives with an explicit lock byte set for the Debian variant."""
import base64
import gzip
import hashlib
import io
import json
import os
import re
import struct
import subprocess
import tarfile
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

import normalize
from normalize import MIB, require

LOCKS = {
    "debian-inputs.json": "6eda6ef8a0ba04da0f84c4b7c166c568003e6ad3661abd202bb2fa4199786ef7",
    "notice-inputs.json": "a58f310cfcffabdb553d128d6d7946c5953a61fa3129b137375380ca6aff63d5",
    "source-inputs.json": "5c2d9c401ae8a0f9c3a855946f1ac5726deefcd85fa64478df3cf7c30d1ae1a1",
}
ALLOWED = {
    "busybox.net", "cdn.kernel.org", "chromium.googlesource.com", "codeload.github.com",
    "distfiles.alpinelinux.org", "github.com", "kojipkgs.fedoraproject.org", "llvm.googlesource.com",
    "raw.githubusercontent.com", "registry.npmjs.org", "snapshot.debian.org", "static.crates.io",
    "ziglang.org", "deb.debian.org", "gitlab.freedesktop.org", "snapshot-cloudflare.debian.org",
    "release-assets.githubusercontent.com", "objects.githubusercontent.com",
}


def verify(name, data, row):
    require(len(data) == row["bytes"] and hashlib.sha256(data).hexdigest() == row["sha256"],
            f"Unexpected bytes: {name}")
    return data


def validate_origin(url):
    p = urllib.parse.urlsplit(url)
    require(p.scheme == "https" and p.netloc in ALLOWED, "Not an approved public origin")
    return url


class Redirects(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return super().redirect_request(req, fp, code, msg, headers, validate_origin(newurl))


def download(row):
    limit = 8*MIB if row.get("compilerTree") else row["bytes"] * (2 if row.get("base64") else 1)
    opener = urllib.request.build_opener(Redirects())
    targets = [row["url"]] + ([row["mirror"]] if "mirror" in row else [])
    for url in targets:
        for backoff in (1, 3, 0):
            try:
                with opener.open(validate_origin(url), timeout=90) as response:
                    require(response.status == 200, "Expected HTTP 200")
                    data = response.read(limit+1)
                require(len(data) <= limit, "Oversized response")
                return base64.b64decode(data.strip(), validate=True) if row.get("base64") else data
            except (urllib.error.URLError, TimeoutError, ConnectionError):
                if backoff:
                    time.sleep(backoff)
                elif url == targets[-1]:
                    raise
    raise RuntimeError("No source URL")


def git(repo, *args):
    env = {"PATH": os.environ["PATH"], "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null",
           "GIT_TERMINAL_PROMPT": "0", "GIT_ALLOW_PROTOCOL": "https", "LC_ALL": "C"}
    return subprocess.check_output(["git", "-C", str(repo), "-c", "credential.helper=",
                                   "-c", "core.hooksPath=/dev/null", *args], env=env, timeout=240)


def git_archive(repo, row):
    require(git(repo, "rev-parse", "--verify", row["commit"]+"^{commit}").strip().decode() == row["commit"],
            "Wrong Git commit")
    scope = ["--", row["scope"]] if "scope" in row else []
    return normalize.gzip(git(repo, "archive", "--format=tar", "--prefix="+row["prefix"], row["commit"], *scope))


def upstream(name, row):
    if "git" not in row:
        return download(row)
    with tempfile.TemporaryDirectory() as repo:
        git(repo, "init", "--bare", "-q")
        git(repo, "fetch", "--depth=1", "--no-tags", "--no-recurse-submodules",
            validate_origin(row["git"]), row["commit"])
        return git_archive(repo, row)


def rpm_files(raw):
    offset = 96
    for j in range(2):
        n, size = struct.unpack_from(">II", raw, offset+8)
        offset += 16 + 16*n + size
        if not j:
            offset = (offset+7) & -8
    body = raw[offset:]
    if body.startswith(b"\x1f\x8b"):
        payload = gzip.decompress(body)
    else:
        payload = subprocess.check_output(["zstd", "-dc"], input=body)
    i = 0
    while payload[i:i+6] in (b"070701", b"070702"):
        fields = [int(payload[i+j:i+j+8], 16) for j in range(6, 110, 8)]
        i += 110
        name = payload[i:i+fields[11]-1].decode()
        i = (i+fields[11]+3) & -4
        yield name, payload[i:i+fields[6]]
        i = (i+fields[6]+3) & -4


def texts(data):
    with tarfile.open(fileobj=io.BytesIO(data), mode="r|*") as tar:
        for m in tar:
            if not m.isfile() or not 0 < m.size <= 256*1024:
                continue
            if re.fullmatch(r"(UNLICENSE|LICENSES?|COPY[IR][NG].*|COPYRIGHT|NOTICE)([-_.].*)?",
                            m.name.rsplit("/", 1)[-1], re.I):
                yield m.name, tar.extractfile(m).read()


def add(tar, name, data):
    tar.addfile(normalize.regular(name, len(data)), io.BytesIO(data))


def pinned_text(directory, row, kind):
    path = (directory/row[kind]).resolve()
    require(path.is_relative_to(directory.resolve()) and path.is_file(), "Unexpected notice path")
    with path.open("rb") as stream:
        return stream.read(row["bytes"]+1)


def assemble(tar, read, runtime, simulator, *, lock_bytes):
    require(set(lock_bytes) == set(LOCKS), "Unexpected lock file set")
    locks = {}
    for name, raw in sorted(lock_bytes.items()):
        locks[name] = json.loads(raw)
        add(tar, "pins/"+name, raw)
    notices = locks["notice-inputs.json"]["notices"]
    collected, crates = {}, {"Naga": [], "xwayland-satellite": []}
    for name, row in sorted(locks["debian-inputs.json"].items()):
        data = verify(name, read(name, row), row)
        require(hashlib.sha1(data).hexdigest() == row["url"].split("/")[-1], "Wrong Debian object")
        add(tar, "debian/"+name, data)
    for name, row in sorted(locks["source-inputs.json"].items()):
        data = read(name, row)
        if "compilerTree" in row:
            data = normalize.compiler_rt(data, row["compilerTree"])
        verify(name, data, row)
        add(tar, "upstream/"+name, data)
        members = {rec["member"]: label for label, rec in notices.items() if rec.get("archive") == name}
        if members:
            with tarfile.open(fileobj=io.BytesIO(data), mode="r|*") as archive:
                for m in archive:
                    if m.isfile() and m.name in members:
                        label = members.pop(m.name)
                        collected[label] = verify(label, archive.extractfile(m).read(), notices[label])
                        if not members:
                            break
            require(not members, f"Missing notice in {name}")
        if name.endswith(".crate"):
            crates["Naga"].extend(texts(data))
        elif name.endswith(".src.rpm"):
            for path, blob in rpm_files(data):
                if path.endswith("-vendor.tar.xz"):
                    crates["xwayland-satellite"].extend(texts(blob))
        del data
    rpm = locks["notice-inputs.json"]["xwaylandRpm"]
    files = dict(rpm_files(verify("Fedora RPM", read("xwayland-aarch64.rpm", rpm), rpm)))
    for label, row in sorted(notices.items()):
        if "rpm" in row:
            data = files[row["rpm"]]
        elif "runtime" in row:
            data = pinned_text(runtime, row, "runtime")
        elif "simulator" in row:
            data = pinned_text(simulator, row, "simulator")
        elif "url" in row:
            data = read(label, row)
        elif "crates" in row:
            data = b"".join(("\n===== "+n+" =====\n").encode()+x+b"\n" for n, x in sorted(crates[row["crates"]]))
        else:
            data = collected.pop(label)
        add(tar, "notices/"+label, verify(label, data, row))
    require(not collected, "Unexpected remaining notices")


class Sink:
    def __init__(self, file=None):
        self.file, self.sha, self.n = file, hashlib.sha256(), 0

    def write(self, data):
        self.n += len(data)
        require(self.n <= 1024*MIB, "External source archive too large")
        self.sha.update(data)
        if self.file is not None:
            self.file.write(data)
        return len(data)
