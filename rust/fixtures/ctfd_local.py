"""Run one harmless local sample in an isolated CTFd test application.

Use a disposable, single-user Linux machine. See integrations/ctfd/README.md.
Only the browser and this test process handle the generated team key.
"""

import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import inspect
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

import pexpect
import requests
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
ADMIN = "http://127.0.0.1:5174/api"
BOARD = "http://127.0.0.1:8097"


def serve():
    import secrets

    from CTFd.config import TestingConfig
    from CTFd.utils import set_config
    from tests.helpers import create_ctfd, register_user

    TestingConfig.LOG_FOLDER = TestingConfig.UPLOAD_FOLDER = "/tmp" if os.getcwd() == "/opt/CTFd" else os.getcwd()
    TestingConfig.SECRET_KEY = secrets.token_hex(32)
    app = create_ctfd(enable_plugins=True)
    register_user(app)
    app.config["SERVER_NAME"] = None
    with app.app_context():
        set_config("default_locale", "en")
        set_config("ctf_name", "Practice")
        set_config("user_mode", "users")
        set_config("verify_emails", False)
    app.run(host="127.0.0.1", port=8097, debug=False, use_reloader=False)


IMAGES = {
    "3.8.2": "870e396fddf8dd1273252bae5842bda96e45d5ebbe83d1d737ef76c513055619",
    "3.8.9": "84aff1e50b6a6f931b5da90c6f5b7c623ba4583217a9b00e9d4c1b7c53b9739f",
}


def wait_for_board(process=None):
    for _ in range(120):
        if process is not None and process.poll() is not None:
            raise RuntimeError("CTFd fixture failed to start. Check its Python dependencies.")
        try:
            socket.create_connection(("127.0.0.1", 8097), timeout=1).close()
            return
        except OSError:
            time.sleep(0.25)
    raise TimeoutError("Waiting for CTFd on the same host loopback")


@contextmanager
def image_board(version, event, rehearsal):
    # No host mounts, Docker socket or forwarding. Both services bind only to loopback.
    base = f"ctfd/ctfd:{version}@sha256:{IMAGES[version]}"
    recipe = f"""FROM {base}
COPY --chown=1001:1001 . /opt/CTFd/CTFd/plugins/tenkacloud
"""
    plugin = HERE.parents[1] / "integrations/ctfd/tenkacloud"
    image = subprocess.check_output(
        ["docker", "build", "--network", "none", "--quiet", "-f", "-", str(plugin)],
        input=recipe, text=True).strip()
    command = "import os\n" + inspect.getsource(serve) + "\nserve()"
    container = subprocess.check_output([
        "docker", "run", "--detach", "--rm", "--network", "host", "--cap-drop", "ALL",
        "--security-opt", "no-new-privileges", "--env", "TENKACLOUD_REHEARSAL_ID=" + rehearsal, "--env", "TENKACLOUD_EVENT_ID=" + event,
        "--env", "TENKACLOUD_PARTICIPANT_URL=http://127.0.0.1:5175/api",
        "--entrypoint", "python", image, "-c", command,
    ], text=True).strip()
    try:
        wait_for_board()
        yield
    finally:
        subprocess.run(["docker", "stop", container], check=True, stdout=subprocess.DEVNULL)


@contextmanager
def board(source, work, event, rehearsal):
    # Use only a clean release checkout, never a configured CTFd installation.
    root = work / "board"
    config = (source / "CTFd/config.ini").read_bytes()
    if hashlib.sha256(config).hexdigest() != "25c2c2d6a65d1af8503654b51c9babfcc651215c3f3cc095fe332b460b978f0d":
        raise ValueError("Use an unconfigured CTFd 3.8.9 release tree")
    for part in ("CTFd", "tests", "migrations"):
        shutil.copytree(source / part, root / part, ignore=shutil.ignore_patterns(
            "__pycache__", "tenkacloud", "logs", "config.ini"))
    (root / "CTFd/config.ini").write_bytes(config)
    shutil.copytree(HERE.parents[1] / "integrations/ctfd/tenkacloud",
                    root / "CTFd/plugins/tenkacloud")
    shutil.copyfile(__file__, root / "sample.py")
    env = dict(PATH=os.environ["PATH"], HOME=str(work),
               TENKACLOUD_EVENT_ID=event, TENKACLOUD_REHEARSAL_ID=rehearsal,
               TENKACLOUD_PARTICIPANT_URL="http://127.0.0.1:5175/api")
    process = subprocess.Popen([sys.executable, "sample.py", "--serve"], cwd=root,
                               env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        wait_for_board(process)
        yield
    finally:
        process.terminate()
        process.wait(timeout=15)


@contextmanager
def exercise(executable, work, rehearse):
    sample = "sample-container"
    shutil.copytree(HERE / "samples/challenges" / sample, work / "catalog/challenges" / sample)
    catalog = work / "catalog.json"
    catalog.write_text(json.dumps({"schemaVersion": 1, "sources": [{"path": "catalog"}]}))
    args = ["start", "--no-simulator", "--no-browser", "--data", str(work / "data"),
            "--catalog", str(catalog)]
    env = dict(PATH=os.environ["PATH"], HOME=str(work), TENKACLOUD_HOME=str(work / "host"))
    host = pexpect.spawn(str(executable), args, cwd=str(work), env=env, encoding="utf8")
    client = requests.Session()
    client.trust_env = False

    def call(method, path, **body):
        response = client.request(method, ADMIN + path, json=body or None, timeout=30)
        response.raise_for_status()
        return response.json() if response.content else {}

    def wait_for(path, field, value):
        for _ in range(120):
            if call("GET", path).get(field) == value:
                return
            time.sleep(0.5)
        raise TimeoutError(f"Waiting for {field} = {value}")

    try:
        # Never include terminal output or the private startup link in an assertion.
        if host.expect([r"http://127\.0\.0\.1:5174/#open=([a-zA-Z0-9_-]+)",
                        pexpect.EOF, pexpect.TIMEOUT], timeout=90):
            raise RuntimeError("Local host did not start on the default ports")
        login = call("POST", "/host/login", code=host.match.group(1))
        client.headers["Authorization"] = "Bearer " + login["idToken"]
        @contextmanager
        def prepared(name, future):
            event = call("POST", "/events", name=name, teams=[{"internalSlug": "one"}],
                         problems=[{"problemId": sample}], scoringAuthority="external")
            path = "/events/" + event["eventId"]
            call("POST", path + "/deploy")
            wait_for(path, "status", "READY")
            try:
                if future:
                    start = datetime.now(timezone.utc) + timedelta(hours=2)
                    call("PATCH", path + "/schedule", startsAt=start.isoformat(),
                         endsAt=(start + timedelta(hours=1)).isoformat())
                else:
                    call("PATCH", path + "/schedule", startNow=True, durationMinutes=60)
                yield call("GET", path)["scoreboardFile"], event["teams"][0]["teamLoginKey"]
            finally:
                call("POST", path + "/end")
                wait_for(path, "status", "ENDED")
                call("DELETE", path)
                wait_for(path, "teardownStatus", "complete")

        with prepared("Practice", rehearse) as (data, key):
            if rehearse:
                with prepared("Organizer rehearsal", False) as (trial, trial_key):
                    yield data, trial_key, trial["eventId"]
            else:
                yield data, key, ""
    finally:
        client.close()
        if host.isalive():
            host.sendcontrol("c")
            host.expect([pexpect.EOF, pexpect.TIMEOUT], timeout=30)
        host.close()


def sign_in(browser, name):
    page = browser.new_page(locale="en")
    page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BOARD + "/")
               and not r.request.url.endswith("/events") else r.abort())
    page.goto(BOARD + "/login")
    page.locator("[name=name]").fill(name)
    page.locator("[name=password]").fill("password")  # CTFd's disposable test users
    page.locator("#_submit, input[type=submit], button[type=submit]").first.click()
    page.wait_for_url(lambda url: "/login" not in url)
    return page


def play(browser, data, key, interactive, rehearsal):
    organizer = sign_in(browser, "admin")
    assert organizer.goto(BOARD + "/admin/plugins/tenkacloud").ok
    organizer.locator("#event").set_input_files(
        dict(name="event.json", mimeType="application/json", buffer=json.dumps(data).encode()))
    organizer.locator("main button").click()
    organizer.locator("main .alert-success").wait_for()
    if rehearsal:
        player = organizer
        player.get_by_role("link", name="Try before the start").click()
    else:
        organizer.close()
        player = sign_in(browser, "user")
        player.goto(BOARD + "/challenges")
        player.locator(".challenge-button").click()
    player.locator("#tenkacloud-key").fill(key)
    player.locator("[data-action]").click()
    player.get_by_role("button", name="Start environment").click()
    link = player.locator("[data-links] a")
    link.wait_for(timeout=120_000)
    if interactive:
        input("Explore the sample in Chromium. Return here and press Enter to score and clean up. ")
    url = link.get_attribute("href")
    assert url.startswith("http://127.0.0.1:")
    lab = browser.new_page()
    lab.goto(url)
    assert lab.title() == "Sample door"
    answer = lab.evaluate("""async () => (await (await fetch('/door', {
        method: 'POST', headers: {'Content-Type': 'application/json'},
        body: JSON.stringify({knock: true})
    })).json()).flag""")
    lab.close()
    player.locator("#challenge-input").fill(answer)
    endpoint = "**/api/v1/challenges/attempt" + ("?preview=true" if rehearsal else "")
    with player.expect_response(endpoint) as attempt:
        player.locator("#challenge-submit").click()
    assert attempt.value.json()["data"]["status"] == "correct"
    if rehearsal:
        assert player.request.get(BOARD + "/api/v1/scoreboard").json()["data"] == []
        print("Organizer preview correct. Standings unchanged.")
        return
    player.goto(BOARD + "/scoreboard")
    player.get_by_text("100", exact=True).first.wait_for()
    print("Sample scored 100 points.")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("ctfd_source", type=Path, nargs="?")
    source.add_argument("--image", choices=IMAGES)
    parser.add_argument("--interactive", action="store_true")
    parser.add_argument("--rehearse", action="store_true",
                        help="Try the sample in a separate event before the scheduled start")
    opts = parser.parse_args()
    for port in (5174, 5175, 8097):
        with socket.socket() as test:
            test.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            test.bind(("127.0.0.1", port))
    with tempfile.TemporaryDirectory() as directory, sync_playwright() as driver:
        work = Path(directory)
        browser = driver.chromium.launch(executable_path=shutil.which("chromium"),
                                         headless=not opts.interactive)
        with exercise(opts.executable.resolve(), work, opts.rehearse) as (data, key, rehearsal):
            server = (image_board(opts.image, data["eventId"], rehearsal) if opts.image else
                      board(opts.ctfd_source.resolve(), work, data["eventId"], rehearsal))
            with server:
                play(browser, data, key, opts.interactive, rehearsal)
    print("Teardown complete.")


if __name__ == "__main__":
    if sys.argv[1:] == ["--serve"]:
        serve()
    else:
        main()
