#!/usr/bin/env python3
"""Hosted QA only: verify base/candidate dpkg inventory and lock closed .deb inputs."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shlex
import subprocess
import urllib.parse

LOCK = "4ced1fba7abe1dd5125883e8c62a372fd1802ad227c1aeb41d18f8a6685bdd2c"
HOSTS = {"snapshot.debian.org", "snapshot-cloudflare.debian.org", "deb.debian.org"}

def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as f:
        for part in iter(lambda: f.read(1024 * 1024), b""):
            digest.update(part)
    return digest.hexdigest()

def require(condition, message):
    if not condition:
        raise SystemExit(message)

def stock_inventory(path):
    rows = {}
    for line in path.read_text().splitlines():
        fields = line.split("\t")
        require(len(fields) == 6, "Malformed dpkg inventory")
        state, name, version, architecture, source, source_version = fields
        if state == "ii ":
            require(name not in rows, "Duplicate dpkg package " + name)
            rows[name] = version, architecture, source, source_version
        else:
            require(state.startswith("rc "), "Unexpected dpkg state: " + name)
    return rows

def checks(raw, downloads):
    candidate = raw["candidate"]
    require(len(candidate) == raw["count"] == 35, "Unexpected binary package count")
    require(sum(int(p["Size"]) for p in candidate.values()) == raw["bytes"] == 21076868, "Unexpected total package bytes")
    require(candidate["awscli"]["Version"] == "2.23.6-1", "Wrong Debian CLI version")
    package_paths = {}
    for name, p in sorted(candidate.items()):
        require(re.fullmatch(r"[a-z0-9.+-]+", name) and p["Package"] == name, "Invalid package name")
        require(p["Architecture"] in {"arm64", "all"} and re.fullmatch(r"[a-f0-9]{64}", p["SHA256"]), "Invalid package entry: " + name)
        path = urllib.parse.urlsplit(p["url"])
        pref = "/archive/debian/20261116T000000Z/"
        require(path.scheme == "https" and path.netloc == "snapshot.debian.org" and path.path.startswith(pref + "pool/main/")
                and not (path.query or path.fragment) and ".." not in path.path.split("/"), "Invalid Debian pool URL")
        pool = path.path.removeprefix(pref)
        filename = pool.rsplit("/", 1)[-1]
        require(re.fullmatch(r"[a-zA-Z0-9._+~:-]+\.deb", filename) and pool not in package_paths, "Invalid package archive path")
        package_paths[pool] = (name, p, filename)
        target = downloads / filename
        if target.exists():
            require(target.is_file() and not target.is_symlink(), "Unexpected archive destination")
        else:
            fallback = "https://deb.debian.org/debian/" + pool
            for url in (p["url"], fallback):
                result = subprocess.run(
                    ["curl", "--fail", "--silent", "--show-error", "--location", "--max-redirs", "4",
                     "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "12",
                     "--max-time", "75", "--max-filesize", p["Size"], "--output", str(target),
                     "--write-out", "%{url_effective}", url], capture_output=True, text=True)
                if result.returncode != 0:
                    target.unlink(missing_ok=True)
                    continue
                require(urllib.parse.urlsplit(result.stdout).hostname in HOSTS, "Unexpected Debian redirect host")
                break
        require(target.is_file() and target.stat().st_size == int(p["Size"]) and sha(target) == p["SHA256"], "Unverified .deb: " + name)
        meta = subprocess.check_output(
            ["dpkg-deb", "-W", "--showformat", "${Package}\t${Version}\t${Architecture}\n", str(target)], text=True)
        require(meta.rstrip("\n").split("\t") == [name, p["Version"], p["Architecture"]], "Control record mismatch for " + name)
    return package_paths

def plan(raw, inventory, printed, downloads, out):
    before = stock_inventory(inventory)
    want = sorted(tuple(row) for row in raw["image"]["installedPackages"])
    seen = sorted((name, fields[2], fields[3]) for name, fields in before.items())
    require(seen == want and len(before) == raw["base"] == 151, "Original disk dpkg inventory differs")
    package_paths = checks(raw, downloads)
    files = set()
    paths = set()
    rows = []
    for line in printed.read_text().splitlines():
        if not line.startswith("'"):
            continue
        cols = shlex.split(line)
        require(len(cols) == 4 and cols[2].isdigit(), "Unexpected apt plan record")
        uri, chosen, size, digest = cols
        uri = urllib.parse.urlsplit(uri)
        require(uri.scheme in {"https", "http"} and uri.netloc == "deb.debian.org" and
                uri.path.startswith("/debian/pool/main/") and not (uri.query or uri.fragment), "Apt chose a non-pinned source")
        pool = urllib.parse.unquote(uri.path.removeprefix("/debian/"))
        require(pool in package_paths and pool not in paths, "Apt selected an extra or duplicate package")
        name, p, filename = package_paths[pool]
        require(size == p["Size"] and re.fullmatch(r"[a-zA-Z0-9._+%~:-]+\.deb", chosen) and chosen not in files,
                "Apt metadata disagrees for " + name)
        if digest.startswith("SHA256:"):
            require(digest[7:] == p["SHA256"], "Signed apt digest differs for " + name)
        files.add(chosen)
        paths.add(pool)
        rows.append((str(downloads / filename), chosen))
    require(paths == set(package_paths) and len(rows) == 35, "Apt did not select the exact locked closure")
    out.write_text("".join(f"{file}\t{name}\n" for file, name in sorted(rows)))

def compare(raw, before, after):
    b = stock_inventory(before)
    a = stock_inventory(after)
    require(all(a.get(k) == v for k, v in b.items()), "An existing Debian package changed")
    delta = {n.split(":", 1)[0]: v for n, v in a.items() if n not in b}
    require(len(a) - len(b) == len(delta) == 35 and set(delta) == set(raw["candidate"]), "Installed package set is not the lock")
    for p, v in delta.items():
        spec = raw["candidate"][p]
        require(v == (spec["Version"], spec["Architecture"], *spec["sourcePin"]), "Installed binary/source pair mismatch for " + p)
    print(f"Verified {len(b)} unchanged base packages and {len(delta)} exact installed Debian additions")

def main():
    p = argparse.ArgumentParser()
    p.add_argument("lock", type=Path)
    p.add_argument("step", choices=["plan","compare"])
    p.add_argument("paths", type=Path, nargs="+")
    a = p.parse_args()
    require(sha(a.lock) == LOCK, "Debian awscli lock identity differs")
    raw = json.loads(a.lock.read_text())
    if a.step == "plan":
        require(len(a.paths) == 4, "plan needs baseline, printed apt plan, download directory and archive map")
        plan(raw, *a.paths)
    else:
        require(len(a.paths) == 2, "compare needs baseline and final dpkg inventories")
        compare(raw, *a.paths)

if __name__ == "__main__":
    main()
