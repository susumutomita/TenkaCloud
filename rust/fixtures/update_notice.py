"""Check real local startup against a private, synthetic tap and release service.

Pass the local-build executables built with TENKACLOUD_RELEASE=v3.2.0 and
without it, respectively. Requires Chromium, Playwright, pexpect and OpenSSL.
No brew command, external downloads, or system trust changes are involved.
"""

from contextlib import contextmanager
import io
import json
import os
import platform
import re
import shutil
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import pexpect
from playwright.sync_api import expect, sync_playwright

BASE = "https://github.com/susumutomita/TenkaCloud/releases"
TAP = "raw.githubusercontent.com/susumutomita/homebrew-tap/main/Formula/tenkacloud.rb"
LATEST = "api.github.com/repos/susumutomita/TenkaCloud/releases/latest"
BREW = "brew update && brew upgrade tenkacloud"
SYSTEM = "macos" if sys.platform == "darwin" else "linux"
ARCH = "arm64" if platform.machine() in ("arm64", "aarch64") else "x64"


def asset(version, target=f"{SYSTEM}-{ARCH}"):
    return f"{BASE}/download/{version}/tenkacloud-{version}-{target}.tar.gz"


class Distribution(socketserver.StreamRequestHandler):
    """Answer CONNECT locally. Never forward a request."""

    def handle(self):
        method, address, _ = self.rfile.readline().decode().split()
        host = address.split(":")[0]
        assert method == "CONNECT"
        self.server.lookups.append(host)
        if self.server.case == "offline":
            return
        while self.rfile.readline().strip():
            pass
        self.wfile.write(b"HTTP/1.1 200 OK\r\n\r\n")
        with self.server.context.wrap_socket(self.connection, server_side=True) as sock:
            with sock.makefile("rb") as incoming:
                path = incoming.readline().decode().split()[1]
                while incoming.readline().strip():
                    pass
            self.server.requested_at = time.monotonic()
            self.server.requests.append(host + path)
            case = self.server.case
            if case == "stall":
                self.server.release.wait(10)
                return
            if host + path == TAP:
                version = "v3.2.0" if case == "tap-behind" else "v3.3.0"
                text = f'  url "{asset(version)}"'
            else:
                version = "v3.2.0" if case == "current" else "v3.3.0"
                target = asset(version, "other") if case == "missing" else asset(version)
                text = json.dumps(dict(tag_name=version, prerelease=False, draft=False,
                                       assets=[dict(state="uploaded", browser_download_url=target)]))
            if case == "malformed":
                text = "unavailable"
            status = "503 Unavailable" if case == "failure" else "200 OK"
            sock.sendall(f"HTTP/1.1 {status}\r\nContent-Length: {len(text)}\r\n\r\n{text}".encode())


def display(browser, link, case, output):
    context = browser.new_context(locale="en")
    page = context.new_page()
    page.set_default_timeout(15000)
    endpoint = "/api/host/update-notice"
    calls = []
    page.on("response", lambda response: calls.append(response) if response.url.endswith(endpoint) else None)
    with page.expect_response("**/api/host/login") as me:
        page.goto(link)
    assert me.value.ok
    config = page.request.get("http://127.0.0.1:5174/runtime-config.json").json()
    enabled = case not in ("disabled", "source", "unknown")
    assert bool(config.get("updateCheck")) == enabled
    if enabled:
        for _ in range(120):
            if calls:
                break
            page.wait_for_timeout(100)
        assert calls and calls[0].ok
        assert bool(calls[0].json()) == (case in ("brew", "direct"))
    else:
        assert not calls
    expected = case in ("brew", "direct")
    for lang in ("en", "ja") if expected else ("en",):
        if lang == "ja":
            page.evaluate("localStorage.setItem('tenkacloud.application-admin.locale','ja')")
            page.reload()
        if expected:
            expect(page.locator("body")).to_contain_text("v3.3.0")
            expect(page.locator("body")).to_contain_text("v3.2.0")
            expect(page.locator("body")).to_contain_text(
                "誰も遊んでいないときに TenkaCloud を止め、更新してから、もう一度起動してください。"
                if lang == "ja" else "When no one is playing, stop TenkaCloud, update it, then start it again."
            )
            if case == "brew":
                expect(page.get_by_text(BREW, exact=True)).to_be_visible()
            else:
                expect(page.locator(f'a[href="{BASE}/tag/v3.3.0"]')).to_be_visible()
                expect(page.locator("body")).not_to_contain_text(BREW)
        else:
            expect(page.locator("body")).not_to_contain_text("v3.3.0")
        if output and case in ("current", "brew", "direct"):
            page.screenshot(path=output / f"{case}-{lang}.png")
    if expected:
        # Separate context has neither the one-use startup link nor an organizer session.
        guest = browser.new_context()
        for port in (5174, 5175):
            origin = f"http://127.0.0.1:{port}"
            assert not guest.request.get(origin + endpoint).ok
            if port == 5175:
                assert "updateCheck" not in guest.request.get(origin + "/runtime-config.json").json()
            signed_out = guest.new_page()
            signed_out.goto(origin)
            expect(signed_out.locator("input").first).to_be_visible()
            expect(signed_out.locator("body")).not_to_contain_text("v3.3.0")
        guest.close()
    if case == "brew":
        # The organizer opens a real solo event. The same tab becomes a participant.
        page.locator("article").filter(has_text="Hello World").filter(
            has=page.get_by_role("button", name="この問題で遊ぶ")
        ).first.get_by_role("button", name="この問題で遊ぶ").click()
        page.wait_for_url("http://127.0.0.1:5175/problems/*", timeout=150000)
        finish = page.get_by_role("button", name=re.compile("^(やめる|Stop)$"))
        expect(finish).to_be_visible(timeout=60000)
        expect(page.locator("body")).not_to_contain_text("v3.3.0")
        expect(page.locator("body")).not_to_contain_text(BREW)
        if output:
            page.screenshot(path=output / "participant.png")
        with page.expect_response("**/portal/me/local-play/end") as ended:
            finish.click()
            page.get_by_role("dialog").get_by_role("button", name=re.compile("^(やめる|Stop)$")).click()
        assert ended.value.ok
        page.wait_for_url("**/play?result=*", timeout=90000)
        page.get_by_text(re.compile("環境は片づけました|Your lab is closed and cleaned up")).first.wait_for(timeout=90000)
        expect(page.get_by_text(BREW, exact=True)).to_be_visible(timeout=90000)
    if case == "direct":
        # Reuse the session with the configuration shapes returned by the Worker.
        for mode in ("organizations", "inPage"):
            settings = dict(config, organizations=mode == "organizations",
                            inPage=mode == "inPage", localPlay=mode == "inPage")
            del settings["updateCheck"]
            page.route("**/runtime-config.json", lambda route: route.fulfill(json=settings))
            calls.clear()
            with page.expect_response("**/api/host/catalog"):
                page.reload()
            expect(page.locator("body")).not_to_contain_text("v3.3.0")
            assert not calls
            page.unroute("**/runtime-config.json")
    context.close()


def run(server, root, browser, executable, case, output):
    directory = root / case
    directory.mkdir()
    opened = directory / "opened"
    env = dict(os.environ, TENKACLOUD_HOME=str(directory / "home"), TEST_LINK=str(opened),
               PATH=f"{root}:{os.environ['PATH']}", SSL_CERT_FILE=str(root / "cert.pem"),
               https_proxy=f"http://127.0.0.1:{server.server_address[1]}", no_proxy="127.0.0.1,localhost")
    for key in ("CODESPACES", "SSH_CONNECTION", "TENKACLOUD_NO_UPDATE_CHECK"):
        env.pop(key, None)
    if case == "disabled":
        env["TENKACLOUD_NO_UPDATE_CHECK"] = "1"
    server.case, server.requests, server.lookups = case, [], []
    if case == "version":
        assert subprocess.check_output([executable, "--version"], env=env).startswith(b"tenkacloud v3.2.0,")
        assert not server.lookups
        return
    started = time.monotonic()
    args = ["start", "--data", str(directory / "data")]
    if case != "brew":
        args.append("--no-simulator")
    terminal = pexpect.spawn(str(executable), args,
                             env=env, encoding="utf-8", timeout=60)
    capture = io.StringIO()
    terminal.logfile_read = capture
    try:
        if terminal.expect(["Your results stay", pexpect.EOF, pexpect.TIMEOUT]):
            raise RuntimeError(f"{case}: startup failed")
        ready = time.monotonic() - started
        for _ in range(100):
            if opened.exists() and opened.stat().st_size:
                break
            time.sleep(.05)
        if case == "stall":
            for _ in range(100):
                if server.requests:
                    break
                time.sleep(.02)
            assert server.requests and not server.release.is_set()
            # Loading the catalog and preparing the host happen before the check.
            # Compare readiness with the network wait, independent of machine speed.
            assert started + ready - server.requested_at < 4
            print("Ready relative to the stalled request (s)", round(started + ready - server.requested_at, 3))
        display(browser, opened.read_text(), case, output)
        if case == "stall":
            server.release.set()
    finally:
        if terminal.isalive():
            terminal.sendcontrol("c")
            terminal.expect([pexpect.EOF, pexpect.TIMEOUT], timeout=20)
        terminal.close()
    text = capture.getvalue()
    installed = "unreleased" if case == "source" else "v3.2.0"
    assert f"TenkaCloud {installed} is running." in text
    if case in ("brew", "direct"):
        assert "v3.3.0 is available (installed: v3.2.0)" in text
        assert "When no one is playing, stop TenkaCloud, update it, then start it again." in text
        assert (BREW if case == "brew" else f"{BASE}/tag/v3.3.0") in text
    else:
        assert "is available (installed:" not in text and BREW not in text
    if case in ("disabled", "unknown", "source"):
        assert not server.lookups
    elif case == "offline":
        assert server.lookups and not server.requests
    else:
        expected = TAP if case in ("brew", "tap-behind") else LATEST
        assert server.requests == [expected], server.requests
    print(case, f"ready {ready:.2f}s", flush=True)


@contextmanager
def distribution(root):
    cert, key = root / "cert.pem", root / "key.pem"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                    "-keyout", key, "-out", cert, "-days", "1", "-subj", "/CN=localhost",
                    "-addext", "basicConstraints=critical,CA:FALSE",
                    "-addext", "subjectAltName=DNS:raw.githubusercontent.com,DNS:api.github.com"],
                   check=True, stderr=subprocess.DEVNULL)
    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Distribution) as server:
        server.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        server.context.load_cert_chain(cert, key)
        server.release = threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            yield server
        finally:
            server.shutdown()


def main(root, release, source, output):
    opener = root / ("open" if sys.platform == "darwin" else "xdg-open")
    opener.write_text('#!/bin/sh\numask 077\nprintf "%s" "$1" > "$TEST_LINK"\n')
    opener.chmod(0o700)
    with distribution(root) as server, sync_playwright() as pw:
        browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
        for folder, cases in [
            ("Cellar/tenkacloud/3.2.0/bin", ("brew", "tap-behind")),
            ("Cellar/other/3.2.0/bin", ("unknown",)),
            ("bin", ("direct", "current", "missing", "malformed", "failure", "offline",
                     "disabled", "version", "stall")),
            ("source-build", ("source",)),
        ]:
            executable = root / folder / "tenkacloud"
            executable.parent.mkdir(parents=True)
            shutil.copyfile(source if folder == "source-build" else release, executable)
            executable.chmod(0o700)
            for case in cases:
                run(server, root, browser, executable, case, output)
            executable.unlink()
        browser.close()



if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        main(Path(folder), sys.argv[1], sys.argv[2], Path(sys.argv[3]) if len(sys.argv) > 3 else None)
