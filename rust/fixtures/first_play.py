"""Exercise the built local host in Chromium, including the system browser handoff.

Run with python3 rust/fixtures/first_play.py /path/to/tenkacloud in a checkout
with the generated catalog. Requires Playwright for Python, pexpect and Docker.
Uses private, temporary host data and the two real exercise runtimes.
Append --require-battle to fail if the machine lacks a VM runtime.
"""

import json
import os
import subprocess
import re
import shutil
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path
from urllib.parse import urlsplit

import pexpect
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
PRIMARY = 'button[class*="variant-primary"]:visible'


@contextmanager
def start(executable, directory, *, aws_battle=False):
    # Include a Docker exercise with a public, non-destructive test action.
    exercises = directory / "catalog" / "challenges"
    exercises.mkdir(parents=True)
    for source in (HERE.parents[1] / "problems/challenges/hello-world",
                   HERE / "samples/challenges/sample-container"):
        shutil.copytree(source, exercises / source.name)
    # The public sample has no solution text. Add a harmless author note to this private copy.
    metadata = exercises / "sample-container/metadata.json"
    sample = json.loads(metadata.read_text())
    sample["writeup"] = "見本のドアが開いたので、100 点です。"
    sample["i18n"]["en"]["writeup"] = "The sample door opened. You earned 100 points."
    metadata.write_text(json.dumps(sample, ensure_ascii=False))
    # For an offline run use a Python 3.13 base already built by the tester.
    if os.environ.get("TEST_LOCAL_PYTHON"):
        image = "local/tc3828-python:3.13"
        subprocess.run(["docker", "image", "inspect", image], check=True, stdout=subprocess.DEVNULL)
        recipe = exercises / "sample-container/local/Dockerfile"
        recipe.write_text(recipe.read_text().replace("FROM python:3.13-alpine", f"FROM {image}"))

    # Only the separately selected, trusted Battle may execute its coordination code.
    store = HERE.parents[1] / ".tenkacloud/catalog-store"
    selected = json.loads((store / "selected.json").read_text())["sources"]
    trusted = next(source for source in selected if source.get("code") is True and
                   source.get("url") == "https://github.com/susumutomita/TenkaCloudChallenge.git")
    source = store / "snapshots" / trusted["digest"] / trusted["problemsRoot"]
    battles = directory / "competition" / "battles"
    battles.mkdir(parents=True)
    name = "hello-world-battle" if aws_battle else "crypto-battle"
    shutil.copytree(source / "battles" / name, battles / name)
    catalog = directory / "catalog-sources.json"
    catalog.write_text(json.dumps({"schemaVersion": 1, "sources": [
        {"path": "catalog"}, {"path": "competition", "code": True},
    ]}))
    link = directory / "opened"
    opener = directory / ("open" if sys.platform == "darwin" else "xdg-open")
    opener.write_text('#!/bin/sh\numask 077\nprintf "%s" "$1" > "$TEST_LINK"\n')
    opener.chmod(0o700)
    env = dict(os.environ, TENKACLOUD_HOME=str(directory / "host"), PATH=f"{directory}:{os.environ['PATH']}", TEST_LINK=str(link))
    env.pop("SSH_CONNECTION", None)
    env.pop("CODESPACES", None)
    args = ["start", "--data", str(directory / "data"), "--catalog", str(catalog)]
    if binary := env.get("TEST_SIMULATOR"):
        args.extend(["--simulator-binary", binary])
    terminal = pexpect.spawn(executable, args, env=env, encoding="utf-8")
    try:
        # Never include terminal output or a private URL in a failed assertion.
        if terminal.expect(["Your results stay", pexpect.EOF, pexpect.TIMEOUT], timeout=150):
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
    problem = page.url
    portal = urlsplit(problem)
    participant = f"{portal.scheme}://{portal.netloc}/"
    if title == "Hello World":
        # A number and its unit stay in one line, so the space between them is not the usual one.
        text = page.locator("main").inner_text().replace("\u00a0", " ")
        order = ["問題一覧", "のこり", "はじめに", "最初の一手", "ゴール", "100 点",
                 "AWS に入る", "見つけた値を提出する", "この問題をやめる"]
        positions = [text.index(label) for label in order]
        assert positions == sorted(positions)
        second = page.context.new_page()
        second.goto(participant)
        second.wait_for_url(problem)
        second.get_by_role("heading", name="AWS に入る", exact=True).wait_for()
        second.close()
    if title == "見本のコンテナ":
        assert not page.locator("#problem-writeup").count()
        assert "見本のドアが開いたので" not in page.locator("main").inner_text()
        page.get_by_text("この問題のスコア", exact=True).wait_for()
    if title == "Hello World":
        # The ways into AWS have a page of their own, with the keys for commands beside the console.
        button.click()
        page.get_by_role("button", name="資格情報を発行する", exact=True).wait_for()
        button = page.get_by_role("button", name="AWS の画面を開く", exact=True)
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
    if title == "Hello World":
        page.get_by_role("button", name=re.compile("に戻る$")).click()
        page.wait_for_url(problem)
    field = page.locator("form input:visible").first
    field.fill(answer)
    with page.expect_response("**/portal/me/submit-flag") as receipt:
        field.press("Enter")
    assert receipt.value.ok and receipt.value.json()["kind"] == "ok"
    page.get_by_role("heading", name="解けた！", exact=True).wait_for()
    # It goes away by itself, so it is looked for first.
    page.locator(".celebration").wait_for(state="attached")
    page.get_by_text(re.compile(r"100\s*点")).first.wait_for()
    page.get_by_role("button", name="自分の問題を作る", exact=True).wait_for()
    assert page.get_by_role("button", name="やめる", exact=True).count() == 0
    assert "のこり" not in page.locator("main").inner_text()
    assert page.url == problem
    if title == "見本のコンテナ":
        page.locator("#problem-writeup").get_by_text("見本のドアが開いたので、100 点です。").wait_for()
        # The number and its unit stand in one line.
        body = page.locator("main").inner_text().replace("\u00a0", " ")
        labels = [title, "本体のテストが使う見本の手順です。", "解けた！", "100 点", "ほかの問題を選ぶ",
                  "自分の問題を作る", "見本のドアが開いたので"]
        positions = [body.index(label) for label in labels]
        assert positions == sorted(positions)
        assert page.url == problem
    if title == "Hello World":
        second = page.context.new_page()
        second.goto(participant)
        second.locator(".tc-login").wait_for()
        assert "最終順位" not in second.locator("body").inner_text()
        second.close()
        page.locator('header a[href="/"]').first.click()
        page.wait_for_url(problem)
        page.get_by_role("heading", name="解けた！", exact=True).wait_for()
    assert page.url == problem
    page.get_by_role("button", name="ほかの問題を選ぶ", exact=True).click()
    page.wait_for_url("**/play?result=*", timeout=90_000)
    page.get_by_text(re.compile(r"100\s*点")).first.wait_for()
    page.get_by_text("環境は片づけました。得点は残っています。", exact=True).wait_for(timeout=90_000)
    print(f"{title}  1 click, 100 points, cleaned up")


def end(page):
    """The button at the end of the page asks once more."""
    page.get_by_role("button", name="やめる", exact=True).click()
    page.get_by_role("dialog").get_by_role("button", name="やめる", exact=True).click()


def battle(page):
    primary = page.locator(PRIMARY)
    primary.first.wait_for()
    assert primary.count() == 1
    assert "暗号バトル" in primary.inner_text()
    primary.click()
    page.wait_for_url("**/problems/*", timeout=150_000)
    page.get_by_text("のこり", exact=False).first.wait_for()
    with page.expect_response("**/portal/me/local-play/end") as ended:
        end(page)
    assert ended.value.ok
    page.wait_for_url("**/play?result=*", timeout=90_000)
    page.get_by_text("環境は片づけました。得点は残っています。", exact=True).wait_for(timeout=90_000)
    assert page.locator("article.play-hero h2").inner_text() == "終わりました"
    print("Crypto Battle  1 click, ended, cleaned up")


def battle_instance(page, *, required):
    """Check the actual participant's console, with no administrator credentials."""
    card = page.locator("article").filter(has_text="Hello World Battle").first
    card.wait_for()
    if "この問題には仮想マシンが必要です" in card.inner_text():
        if required:
            raise RuntimeError("Hello World Battle needs a VM-capable host")
        print("SKIP Hello World Battle: no VM runtime; EC2 and terminal not tested")
        return
    if os.environ.get("TEST_SIMULATOR"):
        raise RuntimeError("Use a binary carrying the Simulator for the EC2 check")
    ids = set()

    def remember_own_instance(response):
        if response.ok and urlsplit(response.url).path == "/api/portal/me":
            for problem in response.json()["problems"]:
                if problem["problemId"] == "hello-world-battle":
                    instance = problem.get("stackOutputs", {}).get("InstanceId")
                    if instance:
                        ids.add(instance)

    page.on("response", remember_own_instance)
    card.get_by_role("button", name="この問題で遊ぶ", exact=True).click()
    page.wait_for_url("**/problems/*", timeout=150_000)
    try:
        page.get_by_role("button", name="SSO 資格情報を開く", exact=True).click()
        with page.context.expect_page() as opened:
            page.get_by_role("button", name="AWS の画面を開く", exact=True).click()
        console = opened.value
        console.get_by_text("EC2", exact=True).first.click()
        console.get_by_text(re.compile("^(Instances|インスタンス)$")).first.click()
        table = console.get_by_role("table").filter(has_text=re.compile("Instance ID|インスタンス ?ID")).first
        instance_id = re.compile(r"\bi-[0-9a-f]{8,17}\b")
        table.get_by_text(instance_id).first.wait_for()
        assert len(ids) == 1
        assert set(instance_id.findall(table.inner_text())) == ids
        console.close()
        print("Hello World Battle: participant sees the assigned instance")
        page.get_by_role("button", name=re.compile("に戻る$")).click()
        page.get_by_role("button", name="接続", exact=True).click()
        page.get_by_role("button", name="切断", exact=True).click()
        print("Hello World Battle: terminal connected and disconnected")
    finally:
        page.remove_listener("response", remember_own_instance)
        end(page)
        page.wait_for_url("**/play?result=*", timeout=90_000)
        page.get_by_text("環境は片づけました。得点は残っています。", exact=True).wait_for(timeout=90_000)


def check_battle_binary(executable, *, required):
    # Use a separate host so the Battle cannot change the recommended order.
    with tempfile.TemporaryDirectory() as folder, sync_playwright() as playwright:
        with start(executable, Path(folder), aws_battle=True) as address:
            browser = playwright.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                page = browser.new_context(locale="ja-JP").new_page()
                page.set_default_timeout(65_000)
                page.goto(address)
                battle_instance(page, required=required)
            finally:
                browser.close()


def main():
    with tempfile.TemporaryDirectory() as folder, sync_playwright() as playwright:
        with start(sys.argv[1], Path(folder)) as address:
            browser = playwright.chromium.launch(executable_path=shutil.which("chromium"))
            try:
                page = browser.new_context(locale="ja-JP").new_page()
                page.set_default_timeout(65_000)
                page.goto(address)
                play(page, "Hello World")
                play(page, "見本のコンテナ", next_challenge=True)
                battle(page)
            finally:
                browser.close()


if __name__ == "__main__":
    main()
    check_battle_binary(sys.argv[1], required="--require-battle" in sys.argv[2:])
