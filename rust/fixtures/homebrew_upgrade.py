"""Run with two test builds (TENKACLOUD_RELEASE=v3.1.0 and v3.2.0).

Everything, including the tap, the brew executable, and the host directory,
lives in a temporary directory. Does not call an installed Homebrew.
"""

import io
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time

import pexpect

from update_notice import distribution


def install(prefix, build, version):
    keg = prefix / "Cellar" / "tenkacloud" / version
    exe = keg / "bin" / "tenkacloud"
    exe.parent.mkdir(parents=True)
    shutil.copyfile(build, exe)
    exe.chmod(0o700)
    (keg / "INSTALL_RECEIPT.json").write_text('{"source":{"tap":"susumutomita/tap"}}')
    return exe


def check(root, server, old, new):
    old = install(root, old, "3.1.0")
    new = install(root, new, "3.2.0")
    bin_dir = root / "bin"
    bin_dir.mkdir()
    link = bin_dir / "tenkacloud"
    link.symlink_to(old)
    log = root / "calls"
    brew = root / "Homebrew" / "bin" / "brew"
    brew.parent.mkdir(parents=True)
    entry = bin_dir / "brew"
    entry.symlink_to("../Homebrew/bin/brew")
    brew.write_text("""#!/bin/sh
set -eu
prefix="$(dirname "$(dirname "$0")")"
[ -d "$prefix/Cellar/tenkacloud" ] || exit 12
echo "$*" >> "$TEST_LOG"
case "$*" in
update) exit 0 ;;
'upgrade susumutomita/tap/tenkacloud')
    [ "$#" -eq 2 ] || exit 4
    case "$TEST_MODE" in
    failure) exit 1 ;;
    unchanged) exit 0 ;;
    success) ln -sf "$TEST_NEW" "$TEST_LINK" ;;
    *) exit 2 ;;
    esac ;;
*) exit 3 ;;
esac
""")
    brew.chmod(0o700)
    # Calling the resolved program changes the prefix inferred from argv[0].
    assert subprocess.run([entry.resolve(), "update"], env={"PATH": os.defpath}).returncode == 12
    print("resolved brew selects the wrong Cellar", flush=True)
    data = root / "data with spaces"
    cache = data / "update-check.json"
    args = ["start", "--data", str(data), "--no-simulator", "--no-browser", "--admin-port", "18174",
            "--participant-port", "18175"]
    env = dict(os.environ, TENKACLOUD_HOME=str(root / "home"), TEST_LOG=str(log),
               SSL_CERT_FILE=str(root / "cert.pem"), TEST_LINK=str(link), TEST_NEW=str(new),
               https_proxy=f"http://127.0.0.1:{server.server_address[1]}", no_proxy="127.0.0.1,localhost")
    for key in ("CI", "GITHUB_ACTIONS", "INVOCATION_ID", "JOURNAL_STREAM", "NOTIFY_SOCKET",
                "TENKACLOUD_HOST_REQUIRE_PUBLIC", "LAUNCH_JOBKEY_LABEL", "TENKACLOUD_NO_UPDATE_CHECK",
                "TENKACLOUD_AFTER_UPGRADE"):
        env.pop(key, None)
    server.requests, server.lookups, server.case = [], [], "tap-behind"  # tap supplies v3.2.0
    prompt = "Run brew update && brew upgrade susumutomita/tap/tenkacloud and restart?"

    def start(mode, answer=None, **settings):
        previous = len(server.requests)
        log.write_text("")
        child = pexpect.spawn(str(link), args, encoding="utf-8", timeout=60,
                              env=dict(env, TEST_MODE=mode, **settings))
        capture = io.StringIO()
        child.logfile_read = capture
        try:
            matched = child.expect_exact([prompt, "Events and results stay", pexpect.EOF, pexpect.TIMEOUT])
            assert matched == (0 if answer is not None else 1), (mode, matched)
            if answer is not None:
                if answer == "EOF":
                    child.sendeof()
                else:
                    child.sendline(answer)
                assert child.expect_exact(["Events and results stay", prompt, pexpect.EOF, pexpect.TIMEOUT]) == 0, mode
            if mode not in ("disabled", "success") and "is available (installed:" not in capture.getvalue():
                assert child.expect_exact(["is available (installed:", pexpect.TIMEOUT]) == 0
            if mode == "success":
                for _ in range(150):
                    if len(server.requests) > previous:
                        break
                    time.sleep(.05)
                assert len(server.requests) == previous + 1
            if mode == "disabled":
                assert len(server.requests) == previous
        finally:
            if child.isalive():
                child.sendcontrol("c")
                child.expect([pexpect.EOF, pexpect.TIMEOUT], timeout=20)
            child.close()
        text = capture.getvalue()
        version = "v3.2.0" if mode == "success" else "v3.1.0"
        assert f"TenkaCloud {version} is running." in text and ":18174" in text
        assert text.count("Update failed:") == int(mode in ("failure", "unchanged"))
        changes = mode in ("success", "failure", "unchanged")
        expected = ["update", "upgrade susumutomita/tap/tenkacloud"] if changes else []
        assert log.read_text().splitlines() == expected
        print(mode, "passed", flush=True)

    start("first")
    assert cache.stat().st_mode & 0o777 == 0o600
    saved = json.loads(cache.read_text())
    assert saved["available"] == "v3.2.0"
    for answer in ("n", "EOF", "maybe"):
        start("declined", answer)
    start("ci", CI="true")
    start("interactive", "n", INVOCATION_ID="fixture", JOURNAL_STREAM="fixture",
          NOTIFY_SOCKET="fixture", LAUNCH_JOBKEY_LABEL="fixture")
    cache.write_text(json.dumps(saved | {"at": 1}))
    start("old offer", "n")
    start("disabled", TENKACLOUD_NO_UPDATE_CHECK="1")
    start("loop guard", TENKACLOUD_AFTER_UPGRADE="1")
    for value in ({"source": "other"}, {"available": "v3.1.0"}, {"available": "v3.0.9"}):
        cache.write_text(json.dumps(saved | value))
        start("unusable result")
    cache.write_text("malformed")
    start("invalid")
    cache.write_text(json.dumps(saved))
    log.write_text("")
    child = subprocess.Popen([link, *args], env=dict(env, TEST_MODE="pipe"), stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        for line in child.stdout:
            assert prompt not in line
            if "is available (installed:" in line:
                break
        else:
            raise AssertionError("no startup in pipe")
    finally:
        child.terminate()
        child.wait(30)
    assert not log.read_text()
    print("non-interactive passed", flush=True)
    database = data / "hosting.sqlite"
    with sqlite3.connect(database) as db:
        db.execute("CREATE TABLE fixture_marker(value TEXT)")
        db.execute("INSERT INTO fixture_marker VALUES ('preserved')")
    db.close()
    event = dict(eventId="test", name="Test", createdAt="2026-01-01T00:00:00Z",
                 updatedAt="2026-01-01T00:00:00Z", expiresAt=2100000000,
                 scoringLocked=False, scoreboardFreezeMinutes=0, problems=[])
    for state in ("DRAFT", "ENDED", "TEARDOWN", "ARCHIVED"):
        with sqlite3.connect(database) as db:
            db.execute("INSERT OR REPLACE INTO host_events VALUES (?,?)",
                       ("test", json.dumps(event | {"status": state})))
        db.close()
        start(state, None if state == "DRAFT" else "n")
    start("failure", "yes")
    start("unchanged", "y")
    # The tap can advance between the previous check and brew update.
    cache.write_text(json.dumps(saved | {"available": "v3.1.1"}))
    start("success", "はい")
    assert link.resolve() == new
    with sqlite3.connect(database) as db:
        assert db.execute("SELECT value FROM fixture_marker").fetchone() == ("preserved",)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as name:
        root = Path(name)
        with distribution(root) as server:
            check(root, server, sys.argv[1], sys.argv[2])
