#!/usr/bin/env python3
"""Read stock/exact Debian image files, never execute any guest binary."""
import argparse
from collections import deque
from pathlib import Path, PurePosixPath
from stat import S_ISDIR, S_ISLNK, S_ISREG
import os
import re
import sys

sys.dont_write_bytecode = True

from normalize import MIB, require
from source_pins import FILE_RE, canonical, digest, load_lock

HERE = Path(__file__).resolve().parent
NOTICE = "DEBIAN-AWSCLI-NOTICE.txt"


def readpath(root, requested):
    """Resolve guest paths using guest-root semantics, not the host symlink resolver."""
    pending = deque(PurePosixPath(requested).parts)
    seen = []
    hops = 0
    while pending:
        part = pending.popleft()
        if part == "/":
            seen = []
            continue
        if part == ".":
            continue
        if part == "..":
            require(bool(seen), "Guest link escaped its root: "+str(requested))
            seen.pop()
            continue
        require(FILE_RE.fullmatch(part), "Unexpected guest path element: "+part)
        seen.append(part)
        target = root.joinpath(*seen)
        st = target.lstat()
        if S_ISLNK(st.st_mode):
            hops += 1
            require(hops <= 24, "Too many guest symlinks")
            seen.pop()
            pending.extendleft(reversed(PurePosixPath(os.readlink(target)).parts))
        else:
            require(S_ISDIR(st.st_mode) if pending else S_ISREG(st.st_mode),
                    "Unexpected guest notice file type: "+str(requested))
    actual = PurePosixPath(*seen)
    require(actual.is_relative_to("usr/share/doc") or actual.is_relative_to("usr/share/common-licenses"),
            "Guest notice escaped its exact directories: "+str(actual))
    path = root/actual
    with path.open("rb") as f:
        raw = f.read(512*1024 + 1)
    require(1 <= len(raw) <= 512*1024 and b"\0" not in raw, "Invalid Debian copyright text: "+str(actual))
    return str(actual), raw


def dpkg_status(text):
    installed = {}
    for line in text.splitlines():
        state, name, version, arch, src, src_version = line.split("\t")
        if state == "ii ":
            require(name not in installed and all(
                v and FILE_RE.fullmatch(v) for v in (name, version, arch, src, src_version)
            ), "Malformed/duplicate installed package: "+name)
            installed[name] = (version, arch, src, src_version)
        else:
            require(state == "rc ", "Package is in unfinished state: "+name)
    return installed


def check_dpkg(before, after, lock):
    before, after = dpkg_status(before), dpkg_status(after)
    expected = {n:(source,version) for n,source,version in lock["image"]["installedPackages"]}
    require(len(before) == 151 and {n: row[2:] for n,row in before.items()} == expected,
            "Original guest inventory differs")
    require(all(after.get(n) == row for n,row in before.items()), "A stock Debian package was changed or removed")
    delta = {n.split(":",1)[0]: row for n,row in after.items() if n not in before}
    require(len(after) == 186 and len(delta) == 35 and set(delta) == set(lock["candidate"]),
            "Guest additions differ")
    for name,row in delta.items():
        p = lock["candidate"][name]
        require(row == (p["Version"], p["Architecture"], *p["sourcePin"]), "Unowned source mapping: "+name)
    return after


def inventory(root, installed):
    entries = {}
    unique = {}
    for name, (version, arch, src, src_version) in sorted(installed.items()):
        path = "/usr/share/doc/" + name.split(":",1)[0] + "/copyright"
        origin, data = readpath(root, path)
        unique[origin] = data
        entries[name] = {"version":version, "architecture":arch, "source":src, "sourceVersion":src_version,
                         "guestPath":path, "resolvedGuestPath":"/"+origin, "sha256":digest(data)}
    d = root/"usr/share/common-licenses"
    require(d.is_dir() and d.resolve() == d, "Missing common license texts directory")
    common = {}
    for p in sorted(d.iterdir()):
        path = "/usr/share/common-licenses/" + p.name
        origin, raw = readpath(root, path)
        common[p.name] = {"resolvedGuestPath":"/"+origin, "sha256":digest(raw)}
        unique[origin] = raw
    require(common, "Missing base Debian license texts")
    heading = b"Debian ARM64 guest notices, read from the candidate image.\n"
    rows = canonical({"packageCopyrights": entries, "commonLicenses": common})
    merged = [heading, rows]
    for path, data in sorted(unique.items()):
        merged.extend((("\n===== /"+path+" =====\n").encode(), data, b"\n"))
    notice = b"".join(merged)
    require(len(notice) <= 8*MIB, "Unexpected notice size")
    return notice, {"packageCopyrights":entries, "commonLicenses":common,
                    "noticeSha256":digest(notice), "noticeBytes":len(notice)}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--guest", type=Path, required=True, help="Read-only extraction of the verified final disk")
    p.add_argument("--before", type=Path, required=True)
    p.add_argument("--after", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True, help="A new directory for notes")
    a = p.parse_args()
    _, lock, _ = load_lock(HERE)
    installed = check_dpkg(a.before.read_text(), a.after.read_text(), lock)
    root = a.guest.resolve()
    require(root != Path("/") and root.is_dir(), "Refuse a host root or missing image directory")
    notice, result = inventory(root, installed)
    result["beforeInventorySha256"] = digest(a.before.read_bytes())
    result["afterInventorySha256"] = digest(a.after.read_bytes())
    # The candidate disk pin belongs to the independent build receipt. This
    # program cannot tell whether the supplied tree came from that image.
    result["releaseReady"] = False
    a.output.mkdir()
    (a.output/NOTICE).write_bytes(notice)
    (a.output/"dpkg-notice-map.json").write_bytes(canonical(result))
    print(f"{len(installed)} matched package copyright paths; {len(notice)} bytes, SHA256 {digest(notice)}")


if __name__ == "__main__":
    main()
