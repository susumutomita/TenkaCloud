#!/usr/bin/env python3
"""Acquire only the exact public inputs in the independently pinned manifest."""
import argparse
import concurrent.futures
import contextlib
import hashlib
import importlib.util
import os
import re
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HOME = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("cold_measure", HOME/"measure-materials.py")
measure = importlib.util.module_from_spec(spec)
spec.loader.exec_module(measure)
ROOTS = {"go.dev", "proxy.golang.org", "raw.githubusercontent.com", "registry.npmjs.org", "snapshot.debian.org",
         "sqlite.org", "static.crates.io", "static.rust-lang.org"}
REDIRECTS = {"go.dev": {"dl.google.com", "go.dev"},
             "proxy.golang.org": {"storage.googleapis.com", "proxy.golang.org"},
             "sqlite.org": {"sqlite.org", "www.sqlite.org"}}
CHUNK = 1024**2
# snapshot.debian.org answers a burst of connections with 503.
CONNECTIONS = {"snapshot.debian.org": threading.BoundedSemaphore(2)}
RETRY_DELAYS = (5, 15, 45, 90, 180)


def https(url):
    p = urllib.parse.urlsplit(url)
    if p.scheme != "https" or not p.hostname or p.username or p.password or p.port is not None:
        raise ValueError("Only approved public HTTPS sources may be fetched")
    return p.hostname


def exact_transfer(source, path, pin):
    h, used = hashlib.sha256(), 0
    with path.open("xb") as out:
        while (chunk := source.read(CHUNK)):
            used += len(chunk)
            if used > pin["bytes"]:
                raise ValueError(f"Published input exceeded locked bytes: {path.name}")
            h.update(chunk)
            out.write(chunk)
    if used < pin["bytes"]:
        raise ConnectionError(f"Published input ended early: {path.name}")
    if h.hexdigest() != pin["sha256"]:
        raise ValueError(f"Published input differed from locked bytes: {path.name}")


def transient(error):
    if isinstance(error, urllib.error.HTTPError):
        return error.code in {429, 500, 502, 503, 504}
    return isinstance(error, (urllib.error.URLError, TimeoutError, ConnectionError))


def https_source(url, path, pin):
    host = https(url)
    if host not in ROOTS:
        raise ValueError("Unreviewed fetch origin")
    allowed = REDIRECTS.get(host, {host})
    class Redirect(urllib.request.HTTPRedirectHandler):
        max_redirections = 2
        def redirect_request(self, req, fp, code, msg, headers, newurl):
            if https(newurl) not in allowed:
                raise ValueError("Unreviewed public redirect origin")
            return super().redirect_request(req, fp, code, msg, headers, newurl)
    for delay in (*RETRY_DELAYS, None):
        try:
            with CONNECTIONS.get(host, contextlib.nullcontext()), \
                    urllib.request.build_opener(Redirect()).open(url, timeout=30) as f:
                return exact_transfer(f, path, pin)
        except OSError as error:
            if delay is None or not transient(error):
                raise
            path.unlink(missing_ok=True)
        time.sleep(delay)


def source_archive(recipe, out, pin, work):
    repo = recipe["repo"]
    host = https(repo)
    if host not in {"github.com", "code.haverbeke.berlin"}:
        raise ValueError("Unreviewed public Git origin")
    commit, tree = recipe["commit"], recipe["tree"]
    if not all(re.fullmatch("[a-f0-9]{40}", n) for n in (commit, tree)):
        raise ValueError("Unpinned Git source")
    prefix = recipe["archive"].get("prefix", "wasi-libc-3f7eb4c7/tools/wasi-headers/WASI/" if repo.endswith("/WASI.git") else "wasi-libc-3f7eb4c7/")
    level = "-6" if host == "code.haverbeke.berlin" else "-9"
    with tempfile.TemporaryDirectory(dir=work) as folder:
        cmd = ["git", "-C", folder, "-c", "http.followRedirects=false", "-c", "protocol.allow=never",
               "-c", "protocol.https.allow=always"]
        env = {**os.environ,"GIT_TERMINAL_PROMPT":"0","GIT_CONFIG_GLOBAL":"/dev/null",
               "GIT_CONFIG_SYSTEM":"/dev/null","GIT_CONFIG_NOSYSTEM":"1"}
        def git(*args):
            return subprocess.check_output(cmd+list(args),env=env,timeout=70)
        git("init","--bare","-q")
        git("fetch","--no-tags","--depth=1",repo,commit)
        if git("rev-parse","FETCH_HEAD").decode().strip()!=commit or git("rev-parse",commit+"^{tree}").decode().strip()!=tree:
            raise ValueError("Canonical Git source moved")
        links = [line for line in git("ls-tree","-r",commit).splitlines() if line.startswith(b"160000 ")]
        nested = recipe.get("nestedGitlink")
        expected = ([] if nested is None else
                    [("160000 commit "+nested["commit"]+"\t"+nested["path"]).encode()])
        if links != expected:
            raise ValueError("Unexpected Git source submodule")
        # The immutable manifest's command is documentation only, never executed.
        umask = ["-c","tar.umask=0022"] if host == "code.haverbeke.berlin" else []
        a = git(*umask,"archive","--format=tar","--prefix="+prefix,commit)
        if len(a)>12*CHUNK:
            raise ValueError("Canonical Git source archive too large")
        compressed = subprocess.run(["gzip","-n",level],input=a,stdout=subprocess.PIPE,check=True,timeout=10).stdout
        if len(compressed)!=pin["bytes"] or hashlib.sha256(compressed).hexdigest()!=pin["sha256"]:
            raise ValueError("Canonical Git gzip bytes did not reproduce: "+out.name)
        with out.open("xb") as f:
            f.write(compressed)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("work", nargs="?", type=Path)
    cli.add_argument("--lock", type=Path, default=measure.DEFAULT_LOCK)
    cli.add_argument("--check-lock", action="store_true", help="Verify the selected lock without network or writes")
    args = cli.parse_args()
    if args.check_lock and args.work is not None or not args.check_lock and args.work is None:
        cli.error("Use either --check-lock or a fresh empty work directory")
    plan, _ = measure.prepare_lock(args.lock)
    if args.check_lock:
        print(f"Verified pinned {len(plan['inputs'])}-input lock; no source acquired.")
        return
    root = args.work.resolve(strict=True)
    if not root.is_dir() or any(root.iterdir()):
        raise SystemExit("Expected a fresh isolated directory")
    materials=root/"materials"
    materials.mkdir()
    gitwork=root/"git"
    gitwork.mkdir()
    def fetch(item):
        name,pin=item
        dest=materials/name
        dest.parent.mkdir(parents=True,exist_ok=True)
        if "acquisition" in pin:
            key=pin["acquisition"].removeprefix("gitArchiveRecipes/")
            source_archive(plan["gitArchiveRecipes"][key],dest,pin,gitwork)
        else:
            https_source(pin.get("url") or pin["registry"],dest,pin)
    with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
        list(pool.map(fetch,plan["inputs"].items()))
    print(f"Acquired {len(plan['inputs'])} exact public inputs; this is not a release archive.")


if __name__=="__main__":
    main()
