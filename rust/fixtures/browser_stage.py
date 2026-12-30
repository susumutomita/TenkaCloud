"""Run python3 rust/fixtures/browser_stage.py with Playwright and Chromium installed.

Exercise the page bridge with two synthetic stages and a local response. The browser
gets no network access and the frame has no access to either host screen's storage.
"""

import shutil
from pathlib import Path

from playwright.sync_api import sync_playwright


def check(browser):
    page = browser.new_page()
    source = Path(__file__).parents[1] / "crates/browser/web/exercise.js"
    origin = "http://127.0.0.1:4319"
    page.route("**/*", lambda route: route.abort())
    page.route(origin + "/exercise.js", lambda route: route.fulfill(path=source))
    page.route(origin + "/", lambda route: route.fulfill(
        content_type="text/html", body="<iframe></iframe>"))
    page.goto(origin + "/")
    page.evaluate("""async () => {
        localStorage.setItem("example", "outer");
        window.requests = [];
        const answer = async request => {
            requests.push(request);
            if (request.method === "POST")
                return {status: 200, text: JSON.stringify({size: request.body.length})};
            const text = '<script>document.title = navigator.language + "' + new URL(request.target).pathname + '";<\\/script>';
            return {status: 200, headers: ["content-type", "text/html; charset=utf-8"], text};
        };
        const {exercise} = await import("./exercise.js");
        window.openStage = exercise(document.querySelector("iframe"), answer, () => "ja", () => {});
    }""")
    frame_element = page.locator("iframe")
    assert frame_element.get_attribute("sandbox") == "allow-scripts allow-modals"
    assert frame_element.get_attribute("allow") == "clipboard-write"
    for name in ("first", "second"):
        target = f"https://0123456789.execute-api.ap-northeast-1.amazonaws.com/{name}/"
        page.evaluate("target => openStage(target)", target)
        frame = page.frames[1]
        frame.wait_for_function("wanted => document.title === wanted", arg=f"ja/{name}/")
        assert frame.evaluate("origin") == "null"
        assert frame.evaluate("localStorage.getItem('example')") is None
        frame.evaluate("localStorage.setItem('example', 'inner')")
        assert page.evaluate("localStorage.getItem('example')") == "outer"
        result = frame.evaluate("""async () => {
            const post = (url, body) => fetch(url, {method:"POST", body});
            const ok = await post(location.href, "{}");
            const rejected = async request => {
                try { await request; return false; } catch { return true; }
            };
            return [(await ok.json()).size, await rejected(post("/elsewhere", "{}")),
                await rejected(post(location.href, "界".repeat(22000)))];
        }""")
        assert result == [2, True, True]
        assert page.evaluate("requests.splice(0)") == [
            {"screen": "exercise", "target": target},
            {"screen": "exercise", "target": target, "method": "POST", "body": "{}"},
        ]
    page.close()


if __name__ == "__main__":
    with sync_playwright() as playwright:
        chromium = playwright.chromium.launch(executable_path=shutil.which("chromium"))
        check(chromium)
        chromium.close()
