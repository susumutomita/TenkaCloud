"""Build with make page OUTPUT=.cache/play PROBLEMS=hello-world,crypto-battle,kintone-aruaru.
Run python3 rust/fixtures/browser_kintone.py .cache/play with Playwright and Chromium.
"""

import re
import shutil
import sys
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

from playwright.sync_api import expect, sync_playwright


def check(browser, url, lang, width):
    mobile = width == 390
    context = browser.new_context(
        viewport={"width": width, "height": 844},
        locale=lang, is_mobile=mobile, has_touch=mobile,
    )
    external = []
    errors = []

    def local_only(route):
        if route.request.url.startswith(url):
            route.continue_()
        else:
            external.append(route.request.url)
            route.abort()

    context.route("**/*", local_only)
    page = context.new_page()
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.goto(f"{url}?lang={lang}")
    participant = page.frame_locator("iframe").first
    participant.locator("article strong a").filter(has_text=re.compile("kintone", re.I)).first.click()
    participant.locator('a[href*=".execute-api."]').first.click()
    exercise = page.frame_locator("iframe[sandbox]")
    start = exercise.locator("button.big")
    start.wait_for(timeout=60000)
    assert exercise.locator("body").evaluate("() => origin") == "null"

    def press(button):
        old = button.element_handle()
        button.click()
        old.wait_for_element_state("hidden")
        exercise.locator("button.primary:enabled").first.wait_for()

    press(start)
    update = exercise.locator(".settings button")
    press(update)
    expect(exercise.locator(".laugh")).to_have_count(1)
    press(exercise.get_by_role("checkbox", name=re.compile("レコード削除|Delete records")))
    press(exercise.get_by_role("checkbox", name=re.compile("お名前 閲覧|Name.*View", re.I)))
    press(update)
    expect(exercise.locator(".laugh")).to_have_count(3)
    code = exercise.locator(".code code").inner_text()
    copy = exercise.locator(".code button")
    if mobile:
        copy.tap()
    else:
        copy.click()
    exercise.locator("body").evaluate("""async () => {
        for (let i = 0; i < 120; i++) {
            if (getSelection().toString() || /Copied|コピーしました/.test(
                document.querySelector(".code button").textContent)) return;
            await new Promise(requestAnimationFrame);
        }
        throw Error("No copy or selection");
    }""")
    selected = exercise.locator("body").evaluate("() => getSelection().toString()")
    if selected:
        assert mobile, "Desktop copy should write to the clipboard"
        assert selected == code
        page.keyboard.press("Control+c")
    else:
        expect(copy).to_have_text("コピーしました" if lang == "ja" else "Copied")

    dialogs = []

    def confirm(dialog):
        dialogs.append(dialog.type)
        dialog.accept()

    page.on("dialog", confirm)
    exercise.get_by_role("button", name="最初から" if lang == "ja" else "Start over").click()
    print(lang, width, "selection" if selected else "copy", dialogs, flush=True)
    assert dialogs == ["confirm"]
    expect(start).to_be_visible()
    expect(exercise.locator(".code")).to_have_count(0)
    page.get_by_role("tab").first.click()
    field = participant.get_by_placeholder("値を入力" if lang == "ja" else "Enter value").first
    field.click()
    page.keyboard.press("Control+v")
    expect(field).to_have_value(code)
    participant.get_by_role("button", name=re.compile("Flag 提出|Submit flag", re.I)).first.click()
    participant.get_by_text(re.compile("total score is 100 pt|合計スコアは 100 pt")).first.wait_for()
    assert not errors and not external, (errors, external)
    context.close()


if __name__ == "__main__":
    folder = Path(sys.argv[1]).resolve()
    assert (folder / "index.html").is_file()
    handler = partial(SimpleHTTPRequestHandler, directory=folder.parent)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server, sync_playwright() as playwright:
        Thread(target=server.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{server.server_port}/{folder.name}/"
        browser = playwright.chromium.launch(executable_path=shutil.which("chromium"))
        for lang in ("ja", "en"):
            for width in (1280, 390):
                check(browser, url, lang, width)
        browser.close()
        server.shutdown()
