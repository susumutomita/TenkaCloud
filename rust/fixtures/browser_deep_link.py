"""Check public deep links in a built TenkaCloud browser page.

Build with make page OUTPUT=.cache/page PROBLEMS=hello-world,crypto-battle
or add PREVIEW=1 to test a PR preview. Run:
python3 rust/fixtures/browser_deep_link.py .cache/page .cache/deep-link-shots
No external cloud services are used. The second argument is optional.
"""

import json
import re
import shutil
import sys
import time
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from urllib.parse import urlencode

from playwright.sync_api import expect, sync_playwright

NAMES = {
    "hello-world": re.compile(r"Hello World"),
    "crypto-battle": re.compile(r"Cryptograph(?:y|ic) Battle|Crypto(?:graphy)? Battle|暗号バトル", re.I),
}


def run(browser, url, lang, width, problem, preview, screenshots):
    context = browser.new_context(
        locale=lang, viewport={"width": width, "height": 844},
        is_mobile=width == 390, has_touch=width == 390,
    )
    page = context.new_page()
    page.set_default_timeout(30000)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def respond(route):
        if route.request.url == url + "preview.json" and preview:
            route.fulfill(json={"number": 1, "commit": "1234abcd" * 5})
        elif route.request.url.startswith(url):
            route.continue_()
        else:
            errors.append("unexpected request outside the page")
            route.abort()

    context.route("**/*", respond)
    query = {"lang": lang}
    if problem is not None:
        query["play"] = problem
    start = time.monotonic()
    page.goto(url + "?" + urlencode(query))
    participant = page.frame_locator("iframe").first
    organizer = page.frame_locator("iframe").nth(1)
    if preview and problem is None:
        # No query in a PR preview still shows the organizer at startup.
        expect(page.get_by_role("tab").nth(1)).to_have_attribute(
            "aria-selected", "true", timeout=60000,
        )
        organizer.locator("article.play-hero").get_by_role(
            "button", name="この問題で遊ぶ" if lang == "ja" else "Play", exact=True,
        ).wait_for()
        expect(organizer.get_by_role("link", name="遊ぶ" if lang == "ja" else "Play", exact=True)).to_be_visible()
    else:
        # The first interaction occurs only after the expected screen is visible.
        expect(page.get_by_role("tab").first).to_have_attribute("aria-selected", "true", timeout=60000)
        if problem in NAMES:
            participant.get_by_role("heading", name=NAMES[problem]).first.wait_for(timeout=60000)
            page.wait_for_function(
                r"""() => {
                    const frame = document.querySelector("iframe");
                    if (!frame?.contentWindow) return false;
                    const address = frame.contentWindow.location;
                    return /\/problems\/[^/]+$/.test(address.pathname)
                        || /^#\/problems\/[^/]+$/.test(address.hash);
                }""",
                timeout=60000,
            )
        else:
            if preview:
                heading = "問題一覧" if lang == "ja" else "Problems"
            else:
                heading = "問題を選んで遊ぶ" if lang == "ja" else "Pick a challenge and play"
            participant.get_by_role("heading", name=heading, exact=True).wait_for(timeout=60000)
        if problem is not None and problem not in NAMES:
            expect(page.locator("#notice")).to_contain_text(
                "選んだ問題はこのページにはありません。" if lang == "ja"
                else "The challenge you selected is not available on this page.",
            )
        else:
            expect(page.locator("#notice")).not_to_be_visible()
    elapsed = time.monotonic() - start
    print(f"{lang} {width}px {problem or 'list'}: {elapsed:.3f}s, 0 clicks")
    if screenshots:
        page.screenshot(path=str(screenshots / f"{lang}-{width}-{problem or 'list'}.png"),
                        full_page=True)
    home = page.locator("#home")
    expect(home).to_be_visible()
    target = "https://tenkacloud.com/index.ja.html" if lang == "ja" else "https://tenkacloud.com/?lang=en"
    expect(home).to_have_attribute("href", target)

    if problem == "hello-world":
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
        participant.get_by_text(re.compile("total score is 100 pt|合計スコアは 100 pt")).first.wait_for()
        print(f"{lang} {width}px: Hello World reached 100 points")
    if problem in NAMES:
        # The sidebar is collapsed on phones. Use the control on the problem itself.
        back = "すべての問題" if lang == "ja" else "All challenges"
        participant.get_by_role("button", name=back, exact=True).click()
        if problem == "hello-world" and not preview:
            # Public Play keeps the solved challenge visible on its full catalog card.
            card = participant.locator("article").filter(has_text="Hello World")
            expect(card.get_by_text("解いた" if lang == "ja" else "Solved", exact=True)).to_be_visible()
        elif problem == "hello-world":
            # In the preview competition this card moves to the collapsed Cleared section.
            participant.get_by_role("button", name=re.compile(r"^(Cleared|解決済み) \(1\)")).click()
        for name in NAMES.values():
            participant.get_by_role("link", name=name).first.wait_for()
    elif not preview or problem is not None:
        for name in NAMES.values():
            participant.get_by_role("link", name=name).first.wait_for()
    if preview and problem is None:
        # Hosting remains reachable from the new organizer landing screen.
        organizer.get_by_role(
            "link", name="大会を開く" if lang == "ja" else "Host an event", exact=True,
        ).click()
        organizer.get_by_role("button", name=re.compile("Create event|イベントを作成")).first.wait_for()
    # Observe the real link navigation without contacting the live site.
    page.route(target, lambda route: route.fulfill(status=200, body="Home", content_type="text/plain"))
    home.click()
    expect(page).to_have_url(target)
    assert not errors and len(context.pages) == 1, errors
    context.close()


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    screenshots = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else None
    if screenshots:
        screenshots.mkdir(parents=True, exist_ok=True)
    preview = json.loads((folder / "size.json").read_text()).get("preview", False)
    handler = partial(SimpleHTTPRequestHandler, directory=folder.parent)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server, sync_playwright() as playwright:
        Thread(target=server.serve_forever, daemon=True).start()
        url = f"http://localhost:{server.server_port}/{folder.name}/"
        browser = playwright.chromium.launch(executable_path=shutil.which("chromium"))
        for lang in ("en", "ja"):
            for width in (1280, 390):
                for problem in (*NAMES, None, "not-in-this-page"):
                    run(browser, url, lang, width, problem, preview, screenshots)
        browser.close()
        server.shutdown()
