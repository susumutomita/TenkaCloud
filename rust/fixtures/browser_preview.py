"""Open the built PR page at a project subpath using local Chromium.

Run make page PREVIEW=1 OUTPUT=.cache/pr-1, then
python3 rust/fixtures/browser_preview.py .cache/pr-1
Requires Playwright for Python and Chromium. No network services are used.
"""

import json
import re
import shutil
import sys
import tempfile
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

from playwright.sync_api import expect, sync_playwright

COMMIT = "1234abcd" * 5


def play(context, url, lang, errors):
    page = context.new_page()
    page.set_default_timeout(10000)
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.goto(f"{url}?lang={lang}")
    organizer = page.frame_locator("iframe").nth(1)
    participant = page.frame_locator("iframe").first
    note = page.locator("#note")
    expect(note).to_contain_text(f"#1 · {COMMIT[:12]}", timeout=30000)
    expect(note).to_be_visible()
    assert note.evaluate("e => e.scrollWidth <= e.clientWidth")
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    solo = organizer.locator("article").filter(has_text="Hello World").get_by_role(
        "button", name="この問題で遊ぶ" if lang == "ja" else "Play", exact=True,
    )
    solo.wait_for()
    tabs = organizer.locator(".play-tabs")
    expect(tabs).to_be_visible()
    expect(tabs.get_by_role("link", name="遊ぶ" if lang == "ja" else "Play", exact=True)).to_be_visible()
    hero = organizer.locator("article.play-hero")
    expect(hero.get_by_role("link", name=re.compile(r"^Hello World"))).to_be_visible()
    expect(hero.locator("p").first).to_have_text(re.compile(r".{10,}"))
    expect(hero.locator(".catalog-tags button").first).to_be_visible()
    search = organizer.locator(".play-search").get_by_role("searchbox")
    expect(search).to_be_visible()
    search.fill("no-match-in-preview")
    expect(organizer.locator("article")).to_have_count(0)
    search.fill("")
    expect(hero).to_be_visible()
    expect(page.get_by_role("tab").nth(1)).to_have_attribute("aria-selected", "true")
    assert not organizer.get_by_text(re.compile(r"Show archived|アーカイブ済み")).count()
    solo.click()
    access = re.compile("SSO 資格情報を開く|Open SSO Credentials")
    participant.get_by_role("button", name=access).click()
    expect(participant.get_by_text("CLI / SDK").first).to_be_visible()
    participant.get_by_role("button", name=re.compile("AWS の画面を開く|Open AWS Console", re.I)).click()
    cloud = page.frame_locator("iframe").nth(2)
    cloud.locator("a.service").click()
    cloud.get_by_text(re.compile("/hello$")).first.click()
    flag = re.search(r"TC\{[^}]*\}", cloud.locator("textarea#value").input_value()).group(0)
    page.get_by_role("tab").first.click()
    participant.get_by_role("button", name=re.compile("Hello World.*に戻る|Back to Hello World")).click()
    field = participant.get_by_placeholder("値を入力" if lang == "ja" else "Enter value").first
    field.fill(flag)
    field.press("Enter")
    participant.get_by_role("heading", name="解けた！" if lang == "ja" else "Solved!", exact=True).wait_for()
    expect(participant.locator(".earned")).to_contain_text("100")
    assert page.evaluate("!!sessionStorage.getItem('TenkaCloud.practice.hello-world')")
    assert page.evaluate("!!sessionStorage.getItem('TenkaCloud.participant.portalSession')")
    return page, organizer, participant, solo


def clean(tab, lang):
    page, organizer, participant, solo = tab
    participant.get_by_role(
        "button", name="一覧で次の問題を選ぶ" if lang == "ja" else "Choose the next challenge", exact=True,
    ).click()
    solo.wait_for()
    assert not page.evaluate("localStorage.getItem('TenkaCloud.practice.hello-world')")
    print(lang, "Hello World, 100 points, cleaned up")
    tabs = organizer.locator(".play-tabs")
    tabs.get_by_role("link", name="大会を開く" if lang == "ja" else "Host an event", exact=True).click()
    organizer.get_by_text(re.compile(r"Show archived \(1\)|アーカイブ済み \(1\)")).wait_for()
    assert not page.evaluate("sessionStorage.getItem('TenkaCloud.practice.hello-world')")


def check(browser, url, lang, other=None):
    context = browser.new_context(
        locale=lang, viewport={"width": 390, "height": 844}, is_mobile=True, has_touch=True,
    )
    errors = []
    roots = (url, other) if other else (url,)

    def respond(route):
        if route.request.url in (root + "preview.json" for root in roots):
            # Only the metadata normally added by the trusted publisher.
            route.fulfill(json={"number": 1, "commit": COMMIT})
        elif route.request.url.startswith(roots):
            route.continue_()
        else:
            errors.append("unexpected request outside the preview")
            route.abort()

    context.route("**/*", respond)

    first = play(context, url, lang, errors)
    if other:
        second = play(context, other, lang, errors)
        clean(first, lang)
        assert second[0].evaluate("!!sessionStorage.getItem('TenkaCloud.practice.hello-world')")
        clean(second, lang)
        assert not errors and len(context.pages) == 2, errors
        context.close()
        return
    clean(first, lang)

    page, organizer, participant, solo = first

    def press(en, ja):
        organizer.get_by_role("button", name=ja if lang == "ja" else en, exact=True).click()

    press("Create event", "イベントを作成")
    organizer.locator("input[type=text]").first.fill("Practice Cup")
    organizer.get_by_role("checkbox", name=re.compile("Hello World")).check()
    press("Create Event", "イベントを作成")
    press("Invite participants", "参加者を招待する")
    press("Copy invitation link", "招待リンクをコピーする")
    page.locator("#notice button").click()
    participant.get_by_role(
        "button", name="サインイン" if lang == "ja" else "Sign in", exact=True,
    ).click()
    participant.get_by_text(
        "競技はまだ開始していません" if lang == "ja" else "Competition has not started yet", exact=True,
    ).wait_for()
    page.get_by_role("tab").nth(1).click()
    press("Return to event", "大会に戻る")
    press("Start event", "開始する")
    organizer.get_by_text("競技中" if lang == "ja" else "Running", exact=True).first.wait_for()
    press("End Event", "イベントを終了")
    press("End", "終了")
    organizer.get_by_text("終了" if lang == "ja" else "Ended", exact=True).first.wait_for()
    assert not errors and len(context.pages) == 1, errors
    print(lang, "created, invited, joined, started and ended")
    page.evaluate("sessionStorage.setItem('TenkaCloud.practice.hello-world', 'old-event')")
    page.evaluate("localStorage.setItem('TenkaCloud.practice.other', 'other-host')")
    page.reload()
    solo.wait_for()
    assert not page.evaluate("localStorage.getItem('TenkaCloud.practice.hello-world')")
    assert not page.evaluate("sessionStorage.getItem('TenkaCloud.practice.hello-world')")
    assert page.evaluate("localStorage.getItem('TenkaCloud.practice.other')") == "other-host"
    expect(organizer.get_by_text("Practice Cup", exact=True)).to_have_count(0)
    context.close()


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    assert json.loads((folder / "size.json").read_text())["preview"] is True
    handler = partial(SimpleHTTPRequestHandler, directory=folder.parent)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server, sync_playwright() as playwright:
        Thread(target=server.serve_forever, daemon=True).start()
        # Do not use a numeric loopback URL. The host must explicitly opt in.
        url = f"http://localhost:{server.server_port}/{folder.name}/"
        browser = playwright.chromium.launch(executable_path=shutil.which("chromium"))
        for lang in ("en", "ja"):
            check(browser, url, lang)
        check(browser, url, "ja", url)
        with tempfile.TemporaryDirectory(dir=folder.parent) as another:
            other = Path(another) / "pr-2"
            shutil.copytree(folder, other)
            check(browser, url, "en", f"http://localhost:{server.server_port}/{other.parent.name}/pr-2/")
        browser.close()
        server.shutdown()
