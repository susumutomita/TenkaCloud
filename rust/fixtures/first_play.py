"""Exercise the built local host in Chromium, including the system browser handoff.

Run with python3 rust/fixtures/first_play.py /path/to/tenkacloud in a checkout
with the generated catalog. Requires Playwright for Python, pexpect and Docker.
Uses private, temporary host data and the two real exercise runtimes.
"""

import os
import re
import shutil
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

import pexpect
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
PRIMARY = 'button[class*="variant-primary"]:visible'


@contextmanager
def start(executable, directory):
    # Include a Docker exercise with a public, non-destructive test action.
    exercises = directory / "catalog" / "challenges"
    exercises.mkdir(parents=True)
    for source in (HERE.parents[1] / "problems/challenges/hello-world",
                   HERE / "samples/challenges/sample-container"):
        shutil.copytree(source, exercises / source.name)
    battles = directory / "catalog" / "battles"
    battles.mkdir()
    shutil.copytree(HERE.parents[1] / "problems/battles/crypto-battle", battles / "crypto-battle")
    link = directory / "opened"
    opener = directory / ("open" if sys.platform == "darwin" else "xdg-open")
    opener.write_text('#!/bin/sh\numask 077\nprintf "%s" "$1" > "$TEST_LINK"\n')
    opener.chmod(0o700)
    env = dict(os.environ, TENKACLOUD_HOME=str(directory / "host"), PATH=f"{directory}:{os.environ['PATH']}", TEST_LINK=str(link))
    env.pop("SSH_CONNECTION", None)
    env.pop("CODESPACES", None)
    args = ["start", "--data", str(directory / "data"), "--catalog", str(exercises.parent)]
    if binary := env.get("TEST_SIMULATOR"):
        args.extend(["--simulator-binary", binary])
    terminal = pexpect.spawn(executable, args, env=env, encoding="utf-8")
    try:
        # Never include terminal output or a private URL in a failed assertion.
        if terminal.expect(["Details", pexpect.EOF, pexpect.TIMEOUT], timeout=150):
            raise RuntimeError("The local host did not start")
        for _ in range(100):
            if link.exists() and link.stat().st_size:
                break
            time.sleep(0.1)
        else:
            raise RuntimeError("The host did not open the browser")
        yield link.read_text()
    finally:
        if terminal.isalive():
            terminal.sendcontrol("c")
            terminal.expect([pexpect.EOF, pexpect.TIMEOUT], timeout=30)
        terminal.close()


def check_copy(page):
    text = page.locator("body").inner_text()
    for term in ("接続", "確認", "アカウント", "ロール", "リージョン", "シミュレーター",
                 "デプロイ", "キー", "CTFd"):
        assert term not in text, term


def play(page, title, *, next_challenge=False):
    requests = []

    def observe(request):
        if request.method in ("POST", "PATCH"):
            requests.append(request.url.split("?")[0])

    page.on("request", observe)
    primary = page.locator(PRIMARY)
    primary.first.wait_for()
    assert primary.count() == 1
    assert "#" not in page.url
    check_copy(page)
    if next_challenge:
        assert title in primary.inner_text()
        assert primary.inner_text().startswith("次を遊ぶ：")
        primary.click()
    else:
        assert primary.inner_text() == "この問題で遊ぶ"
        page.locator("article").filter(has_text=title).get_by_role("button", name="この問題で遊ぶ", exact=True).click()
    page.get_by_text("問題を準備しています…", exact=True).first.wait_for()
    check_copy(page)
    page.wait_for_url("**/problems/*", timeout=150_000)
    button = page.locator(PRIMARY)
    button.first.wait_for()
    assert button.count() == 1
    assert "#" not in page.url
    for endpoint in ("/api/host/local-play", "/api/portal/session"):
        assert sum(url.endswith(endpoint) for url in requests) == 1, endpoint
    for endpoint in ("/api/events", "/deploy", "/schedule"):
        assert not any(url.endswith(endpoint) for url in requests), endpoint
    page.remove_listener("request", observe)
    with page.context.expect_page() as opportunity:
        button.click()
    exercise = opportunity.value
    exercise.wait_for_load_state()
    if title == "Hello World":
        exercise.get_by_text("Systems Manager", exact=True).first.click()
        exercise.get_by_text(re.compile("/hello$")).first.click()
        answer = exercise.locator("textarea").input_value()
        assert answer.startswith("TC{")
    else:
        exercise.wait_for_url(re.compile(r"http://127\.0\.0\.1:\d+/"))
        exercise.wait_for_load_state()
        answer = exercise.evaluate("""async () => (await (await fetch('/door', {
            method: 'POST', headers: {'Content-Type': 'application/json'},
            body: JSON.stringify({knock:true})
        })).json()).flag""")
    exercise.close()
    field = page.locator("form input:visible").first
    field.fill(answer)
    with page.expect_response("**/portal/me/submit-flag") as receipt:
        field.press("Enter")
    assert receipt.value.ok and receipt.value.json()["kind"] == "ok"
    page.wait_for_url("**/play?result=*", timeout=90_000)
    page.get_by_text(re.compile(r"100\s*点")).first.wait_for()
    page.get_by_text("環境は片づけました。得点は残っています。", exact=True).wait_for(timeout=90_000)
    print(f"{title}  1 click, 100 points, cleaned up")


def battle(page):
    primary = page.locator(PRIMARY)
    primary.first.wait_for()
    assert primary.count() == 1
    assert "暗号バトル" in primary.inner_text()
    primary.click()
    page.wait_for_url("**/problems/*", timeout=150_000)
    page.get_by_text("のこり", exact=False).first.wait_for()
    with page.expect_response("**/portal/me/local-play/end") as ended:
        page.get_by_role("button", name="終わる", exact=True).click()
    assert ended.value.ok
    page.wait_for_url("**/play?result=*", timeout=90_000)
    page.get_by_text("環境は片づけました。得点は残っています。", exact=True).wait_for(timeout=90_000)
    print("Crypto Battle  1 click, ended, cleaned up")


def main():
    with tempfile.TemporaryDirectory() as folder, sync_playwright() as playwright:
        with start(sys.argv[1], Path(folder)) as address:
            browser = playwright.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                page = browser.new_page(locale="ja-JP")
                page.set_default_timeout(65_000)
                page.goto(address)
                play(page, "Hello World")
                play(page, "見本のコンテナ", next_challenge=True)
                battle(page)
            finally:
                browser.close()


if __name__ == "__main__":
    main()
