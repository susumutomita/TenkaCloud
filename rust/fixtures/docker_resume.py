"""Run python3 rust/fixtures/docker_resume.py /path/to/tenkacloud with first_play's prerequisites."""

import os
from pathlib import Path
import re
import shlex
import shutil
import sys
import tempfile

from playwright.sync_api import expect, sync_playwright

from first_play import PRIMARY, start


def check(browser, executable, directory, lang, resume):
    # Point only this host's Docker client at an absent socket. Never stop the shared daemon.
    docker = shutil.which("docker")
    assert docker
    client = directory / "docker"
    offline = directory / "offline"
    client.write_text(
        "#!/bin/sh\n"
        'if [ -f "${0%/*}/offline" ]; then\n'
        '  set -- --host "unix://${0%/*}/absent.sock" "$@"\n'
        "fi\n"
        f'exec {shlex.quote(docker)} "$@"\n'
    )
    client.chmod(0o700)
    ja = lang == "ja"
    name = "見本のコンテナ" if ja else "Sample container"
    back = "すべての問題" if ja else "All challenges"
    message = ("Docker に接続できません。続けるには、この PC で Docker を起動してください。"
               if ja else "Docker is unavailable. Start Docker on this computer to continue.")
    with start(executable, directory) as address:
        page = browser.new_page(locale=lang)
        page.set_default_timeout(65_000)
        page.goto(address)
        page.locator("article").filter(has_text=name).get_by_role(
            "button", name="この問題で遊ぶ" if ja else "Play", exact=True
        ).click()
        page.wait_for_url("**/problems/*", timeout=150_000)
        page.locator(PRIMARY).first.wait_for()
        original = page.url
        offline.touch()
        try:
            page.get_by_role("button", name=back, exact=True).click()
            page.wait_for_url("**/play")
            card = page.locator(".play-hero")
            alert = card.get_by_role("alert")
            expect(alert).to_have_text(message, timeout=20_000)
            expect(page.locator("article").filter(has_text=name)).to_have_count(1)
            expect(card).to_contain_text(name)
            expect(page.locator(PRIMARY)).to_have_text("続ける" if ja else "Continue")
            for width in [1280, 390]:
                page.set_viewport_size({"width": width, "height": 844})
                expect(alert).to_be_visible()
                assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
                if output := os.environ.get("TEST_SCREENSHOTS"):
                    page.screenshot(path=Path(output) / f"docker-outage-{lang}-{width}.png")
        finally:
            offline.unlink(missing_ok=True)
        expect(alert).to_have_count(0, timeout=20_000)
        if resume:
            page.locator(PRIMARY).click()
            page.wait_for_url(original)
            expect(page.locator(PRIMARY)).to_have_text("環境を開く" if ja else "Open environment")
            with page.context.expect_page() as opened:
                page.locator(PRIMARY).click()
            lab = opened.value
            lab.wait_for_url(re.compile(r"http://127\.0\.0\.1:\d+/"))
            lab.wait_for_load_state()
            expect(lab).to_have_title("Sample door")
            answer = lab.evaluate("""async () => (await (await fetch('/door', {
                method: 'POST', headers: {'Content-Type': 'application/json'},
                body: JSON.stringify({knock:true})
            })).json()).flag""")
            lab.close()
            field = page.locator("form input:visible").first
            field.fill(answer)
            with page.expect_response("**/portal/me/submit-flag") as receipt:
                field.press("Enter")
            assert receipt.value.ok and receipt.value.json()["kind"] == "ok"
            page.get_by_role("button", name="ほかの問題を選ぶ" if ja else "Choose another challenge",
                             exact=True).click()
            page.wait_for_url("**/play?result=*", timeout=90_000)
            page.get_by_text(re.compile(r"100\s*(点|pt)")).first.wait_for()
            page.get_by_text("環境は片づけました。得点は残っています。" if ja
                             else "Your lab is closed and cleaned up.", exact=True).wait_for()
        else:
            page.get_by_role("button", name="やめる" if ja else "Stop", exact=True).click()
            expect(card.locator("h3")).to_contain_text("Hello World", timeout=90_000)
        page.close()
        print(lang, "resume, 100 points and cleanup" if resume else "end from list", "passed")


if __name__ == "__main__":
    with sync_playwright() as playwright:
        chromium = playwright.chromium.launch(executable_path=shutil.which("chromium"))
        for language in ("en", "ja"):
            for should_resume in (True, False):
                with tempfile.TemporaryDirectory() as folder:
                    check(chromium, sys.argv[1], Path(folder), language, should_resume)
        chromium.close()
