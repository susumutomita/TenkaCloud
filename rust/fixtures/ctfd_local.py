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
import secrets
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
    from CTFd import create_app

    TestingConfig.LOG_FOLDER = TestingConfig.UPLOAD_FOLDER = "/tmp" if os.getcwd() == "/opt/CTFd" else os.getcwd()
    TestingConfig.SECRET_KEY = secrets.token_hex(32)
    # Use the same plugin-enabled test configuration as create_ctfd(enable_plugins=True).
    # The database lives only in this throwaway container or temporary source tree.
    TestingConfig.SAFE_MODE = False
    TestingConfig.SQLALCHEMY_DATABASE_URI = "sqlite:///" + TestingConfig.LOG_FOLDER + "/practice.sqlite"
    app = create_app(TestingConfig)
    app.config["SERVER_NAME"] = None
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
        def restart():
            subprocess.run(["docker", "restart", container], check=True, stdout=subprocess.DEVNULL)
            wait_for_board()
        wait_for_board()
        yield restart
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
def exercise(executable, work, rehearse, update):
    sample = "sample-container"
    shutil.copytree(HERE / "samples/challenges" / sample, work / "catalog/challenges" / sample)
    extra = "sample-extra"
    if update:
        directory = work / "catalog/challenges"
        shutil.copytree(directory / sample, directory / extra)
        metadata = directory / extra / "metadata.json"
        problem = json.loads(metadata.read_text())
        problem.update(id=extra, name="追加の見本")
        problem["i18n"]["en"]["name"] = "Extra sample"
        metadata.write_text(json.dumps(problem))
    catalog = work / "catalog.json"
    catalog.write_text(json.dumps({"schemaVersion": 1, "sources": [{"path": "catalog"}]}))
    args = ["start", "--no-simulator", "--no-browser", "--data", str(work / "data"),
            "--catalog", str(catalog)]
    env = dict(PATH=os.environ["PATH"], HOME=str(work), TENKACLOUD_HOME=str(work / "host"))
    host = None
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

    def start():
        nonlocal host
        host = pexpect.spawn(str(executable), args, cwd=str(work), env=env, encoding="utf8")
        # Never include terminal output or the private startup link in an assertion.
        if host.expect([r"http://127\.0\.0\.1:5174/#open=([a-zA-Z0-9_-]+)",
                        pexpect.EOF, pexpect.TIMEOUT], timeout=90):
            raise RuntimeError("Local host did not start on the default ports")
        login = call("POST", "/host/login", code=host.match.group(1))
        client.headers["Authorization"] = "Bearer " + login["idToken"]

    def stop():
        if host is not None:
            if host.isalive():
                host.sendcontrol("c")
                host.expect([pexpect.EOF, pexpect.TIMEOUT], timeout=30)
            host.close()

    @contextmanager
    def offline():
        stop()
        client.headers.pop("Authorization", None)
        try:
            yield
        finally:
            start()

    try:
        start()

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

        def amend(event):
            path = "/events/" + event
            end = datetime.now(timezone.utc) + timedelta(minutes=90)
            call("PATCH", path + "/schedule", endsAt=end.isoformat())
            call("POST", path + "/problems", problems=[{"problemId": extra}])
            return call("GET", path)["scoreboardFile"]

        with prepared("Practice", rehearse) as (data, key):
            if rehearse:
                with prepared("Organizer rehearsal", False) as (trial, trial_key):
                    yield data, trial_key, trial["eventId"], offline, amend
            else:
                yield data, key, "", offline, amend
    finally:
        client.close()
        stop()


def local_page(browser):
    page = browser.new_page(locale="en")
    page.route("**/*", lambda r: r.continue_() if r.request.url.startswith(BOARD + "/")
               and not r.request.url.endswith("/events") else r.abort())
    return page


def account(page, name):
    # Local disposable accounts only. CTFd's own forms process all registrations.
    page.locator("[name=name]").fill(name)
    page.locator("[name=email]").fill(name + "@example.org")
    password = secrets.token_urlsafe(24)
    page.locator("[name=password]").fill(password)
    return password


def setup(browser, teams):
    page = local_page(browser)
    page.goto(BOARD + "/setup")
    page.locator("[name=ctf_name]").fill("Practice")
    page.locator(".tab-next:visible").click()
    mode = "teams" if teams else "users"
    page.locator(f'label:has(> input[name=user_mode][value={mode}])').click()
    page.locator(".tab-next:visible").click()
    if page.locator("#settings").count():
        page.locator("#settings .tab-next").click()
    account(page, "organizer")
    for target in ("style", "datetime", "integrations"):
        page.locator(f'.tab-next[data-href="#{target}"]').click()
    page.locator("form [type=submit]:visible").first.click()
    page.wait_for_url(BOARD + "/")
    print("CTFd set up in Chromium.")
    return page


def register(browser, teams):
    page = local_page(browser)
    page.goto(BOARD + "/register")
    password = account(page, "participant")
    page.locator("form [type=submit]:visible").first.click()
    page.wait_for_url(lambda url: url.startswith(BOARD + "/") and "/register" not in url)
    if teams:
        page.locator('a[href="/teams/new"]').first.click()
        page.locator("form [name=name]").fill("Practice group")
        page.locator("form [name=password]").fill(secrets.token_urlsafe(24))
        page.locator("form [type=submit]:visible").first.click()
        page.wait_for_url(BOARD + "/challenges")
        print("Team created in Chromium.")
    print("Contestant registered in Chromium.")
    return page, password


def reopen(player):
    player.goto(BOARD + "/challenges")
    player.locator(".challenge-button").click()


def recover(browser, player, password, key, offline, restart):
    with offline():
        reopen(player)
        player.get_by_role("button", name="Try again").wait_for()
        assert not player.locator("#tenkacloud-key").is_visible()
    player.get_by_role("button", name="Try again").click()
    # A graceful host shutdown stops running environments.
    button = player.get_by_role("button", name="Start environment")
    link = player.locator("[data-links] a")
    button.or_(link).first.wait_for(timeout=90_000)
    if button.is_visible():
        button.click()
        print("Started the stopped sample again.")
    link.wait_for(timeout=90_000)
    print("Host restarted. The original participant resumed.")
    player.close()
    restart()
    player = local_page(browser)
    player.goto(BOARD + "/login")
    player.locator("[name=name]").fill("participant")
    player.locator("[name=password]").fill(password)
    player.locator("form [type=submit]:visible").first.click()
    player.wait_for_url(lambda url: url.startswith(BOARD + "/") and "/login" not in url)
    reopen(player)
    player.locator("#tenkacloud-key").fill(key)
    player.locator("[data-action]").click()
    player.locator("[data-links] a").wait_for(timeout=90_000)
    print("CTFd restarted. Signed in again and resumed the existing challenge.")
    return player


def upload(organizer, data):
    assert organizer.goto(BOARD + "/admin/plugins/tenkacloud").ok
    organizer.locator("#event").set_input_files(
        dict(name="event.json", mimeType="application/json", buffer=json.dumps(data).encode()))
    organizer.locator("main button").click()
    organizer.locator("main .alert-success").wait_for()


def play(browser, data, key, opts, offline, restart, amend):
    rehearsal = opts.rehearse
    organizer = setup(browser, opts.teams)
    upload(organizer, data)
    if rehearsal:
        player = organizer
        player.get_by_role("link", name="Try before the start").click()
    else:
        if not opts.update:
            organizer.close()
        player, password = register(browser, opts.teams)
        reopen(player)
    player.locator("#tenkacloud-key").fill(key)
    player.locator("[data-action]").click()
    player.get_by_role("button", name="Start environment").click()
    link = player.locator("[data-links] a")
    link.wait_for(timeout=120_000)
    if not rehearsal:
        reopen(player)
        link.wait_for(timeout=30_000)
        assert not player.locator("#tenkacloud-key").is_visible()
        assert "tenkacloud" not in (player.title() + player.url + player.locator("body").inner_text()).lower()
        print("Reopened without a second key prompt.")
        if opts.recover:
            player = recover(browser, player, password, key, offline, restart)
            link = player.locator("[data-links] a")
    if opts.interactive:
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
    if opts.update:
        revised = amend(data["eventId"])
        assert revised["startsAt"] == data["startsAt"]
        assert len(revised["en"]) == 2
        player.goto(BOARD + "/challenges")
        player.locator(".challenge-button").wait_for()
        end = organizer.request.get(BOARD + "/api/v1/configs/end").json()["data"]["value"]
        assert int(end) == int(datetime.fromisoformat(revised["endsAt"].replace("Z", "+00:00")).timestamp())
        print("CTFd picked up the new deadline before reimport.")
        upload(organizer, revised)
        player.reload()
        player.locator(".challenge-button").nth(1).wait_for()
        assert player.locator(".challenge-button").count() == 2
        player.goto(BOARD + "/scoreboard")
        player.get_by_text("100", exact=True).first.wait_for()
        print("Added a second sample. The original score is intact.")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("ctfd_source", type=Path, nargs="?")
    source.add_argument("--image", choices=IMAGES)
    parser.add_argument("--teams", action="store_true", help="Register and create a CTFd team")
    parser.add_argument("--interactive", action="store_true")
    parser.add_argument("--rehearse", action="store_true",
                        help="Try the sample in a separate event before the scheduled start")
    parser.add_argument("--recover", action="store_true", help="Restart each local service before scoring")
    parser.add_argument("--update", action="store_true", help="Extend the event and add a sample after scoring")
    opts = parser.parse_args()
    if opts.update and (opts.rehearse or opts.recover):
        parser.error("--update needs a playing participant and the original organizer session")
    if opts.recover and (not opts.image or opts.rehearse):
        parser.error("--recover requires --image and a running competition")
    for port in (5174, 5175, 8097):
        with socket.socket() as test:
            test.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            test.bind(("127.0.0.1", port))
    with tempfile.TemporaryDirectory() as directory, sync_playwright() as driver:
        work = Path(directory)
        browser = driver.chromium.launch(executable_path=shutil.which("chromium"),
                                         headless=not opts.interactive)
        with exercise(opts.executable.resolve(), work, opts.rehearse, opts.update) as (data, key, rehearsal, offline, amend):
            server = (image_board(opts.image, data["eventId"], rehearsal) if opts.image else
                      board(opts.ctfd_source.resolve(), work, data["eventId"], rehearsal))
            with server as restart:
                play(browser, data, key, opts, offline, restart, amend)
    print("Teardown complete.")


if __name__ == "__main__":
    if sys.argv[1:] == ["--serve"]:
        serve()
    else:
        main()
