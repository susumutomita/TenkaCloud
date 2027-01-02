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
    if os.environ.get("TENKACLOUD_TRIAL_LOCALE") == "ja":
        from CTFd.utils import set_config
        with app.app_context():
            set_config("default_locale", "ja")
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
def image_board(version, event, rehearsal, locale):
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
        "--env", "TENKACLOUD_TRIAL_LOCALE=" + locale,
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
def board(source, work, event, rehearsal, locale):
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
               TENKACLOUD_TRIAL_LOCALE=locale, TENKACLOUD_EVENT_ID=event, TENKACLOUD_REHEARSAL_ID=rehearsal,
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
def organizer_flow(browser, startup, language, capacity):
    """Exercise the same local console a host opens, with a private browser context."""
    root = ADMIN.removesuffix("/api")
    page = browser.new_page(locale=language, timezone_id="UTC")
    page.route("**/*", lambda route: route.continue_() if route.request.url.startswith(root + "/")
               else route.abort())
    page.set_default_timeout(30_000)

    def press(en, ja):
        page.get_by_text(ja if language == "ja" else en, exact=True).first.click()

    def schedule(minutes):
        press("Schedule", "スケジュール")
        press("Pick end datetime", "日時を指定して終了")
        end = datetime.now(timezone.utc) + timedelta(minutes=minutes)
        page.locator("input[type=datetime-local]").fill(end.strftime("%Y-%m-%dT%H:%M"))
        press("Set", "設定")
        page.get_by_text(end.strftime("%Y-%m-%dT%H:%M:"), exact=False).first.wait_for()

    def download():
        press("Overview", "概要")
        with page.expect_download() as received:
            press("Download file for CTFd", "CTFd 用ファイルを保存")
        file = received.value
        try:
            assert file.suggested_filename == "event.json"
            payload = json.loads(file.path().read_text())
            assert payload["eventId"] == created["eventId"]
            return payload
        finally:
            file.delete()

    def amend(event):
        assert event == created["eventId"]
        schedule(90)
        press("Problems", "問題")
        press("Extra sample", "追加の見本")
        page.get_by_text("sample-extra", exact=True).first.wait_for()
        return download()

    # Keep the one-time link and team keys out of reports and logs.
    try:
        page.goto(startup)
        page.wait_for_url(root + "/play**")
    except Exception:
        raise RuntimeError("The local organizer console did not open") from None
    page.goto(root + "/events/new/ctfd")
    page.locator("#name input").first.fill("Practice")
    sample = "見本のコンテナ" if language == "ja" else "Sample container"
    page.locator("#problems .problem-pick label").filter(has_text=sample).locator("input").press("Space")
    press("Other settings", "ほかの設定")
    if capacity:
        page.locator("#count input").fill("2")
    page.locator("#scoring [aria-expanded]").first.press("Enter")
    page.locator("#scoring input").first.press("Space")
    with page.expect_response(lambda r: r.url == ADMIN + "/events" and r.request.method == "POST") as reply:
        page.locator(".form-end button").last.click()
    created = reply.value.json()
    keys = [team["teamLoginKey"] for team in created["teams"]]
    assert len(keys) == (2 if capacity else 1)
    press("Invite participants", "参加者を招待する")
    press("Return to event", "大会に戻る")
    if capacity:
        warning = "環境があと 1 個必要です" if language == "ja" else "would exceed capacity by 1."
        page.get_by_text(warning).first.wait_for()
        print("The organizer saw a one-environment shortfall.")
    press("Start event", "開始する")
    try:
        schedule(60)
        data = download()
        assert [row["problemId"] for row in data["en"]] == ["sample-container"]
        print("Created the event and downloaded the file in Chromium.")
        yield data, keys, "", None, amend
    finally:
        # Only end and remove the newly created disposable practice event.
        page.goto(root + "/events/" + created["eventId"])
        press("End Event", "イベントを終了")
        press("End", "終了")
        press("Schedule", "スケジュール")
        press("Teardown now", "即座に撤去")
        page.locator('dialog input[placeholder="DELETE"]').fill("DELETE")
        press("Delete all", "全削除")
        press("Overview", "概要")
        page.get_by_text("問題の環境を片付けました。" if language == "ja" else
                         "The problem environments have been removed.", exact=True).wait_for(timeout=90_000)
        print("Ended the event and confirmed removal in Chromium.")
        page.close()


@contextmanager
def exercise(executable, work, browser, opts):
    rehearse, update, capacity = opts.rehearse, opts.update, opts.capacity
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
    if opts.startup_retry:
        # This copy of the sample is unavailable until the end of a short
        # maintenance window. The real container exits and the host detects it.
        opts.available_at = time.time() + 90
        server = work / "catalog/challenges" / sample / "local/server.py"
        server.write_text(f"import time\nif time.time() < {opts.available_at}: raise SystemExit(1)\n"
                          + server.read_text())
    catalog = work / "catalog.json"
    catalog.write_text(json.dumps({"schemaVersion": 1, "sources": [{"path": "catalog"}]}))
    args = ["start", "--no-simulator", "--no-browser", "--data", str(work / "data"),
            "--catalog", str(catalog)]
    if capacity:
        args += ["--max-active-environments", "1"]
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
        if opts.organizer:
            return host.match.group(0)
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
        startup = start()
        if opts.organizer:
            with organizer_flow(browser, startup, opts.organizer, capacity) as event:
                yield event
            return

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
                    assert trial["eventId"] != data["eventId"]
                    yield data, [trial_key], trial["eventId"], offline, amend
                # The inner context waited for the rehearsal's teardown. Read the
                # scheduled event again before its own cleanup starts.
                scheduled = call("GET", "/events/" + data["eventId"])
                assert scheduled["status"] == "READY"
                assert scheduled["scoreboardFile"] == data
                print("Removed rehearsal. Scheduled event and challenge file unchanged.")
            else:
                yield data, [key], "", offline, amend
    finally:
        client.close()
        stop()


def local_page(browser, locale="en"):
    page = browser.new_page(locale=locale)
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


def setup(browser, teams, locale="en"):
    page = local_page(browser, locale)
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


def register(browser, teams, name="participant", locale="en"):
    page = local_page(browser, locale)
    page.goto(BOARD + "/register")
    password = account(page, name)
    page.locator("form [type=submit]:visible").first.click()
    page.wait_for_url(lambda url: url.startswith(BOARD + "/") and "/register" not in url)
    if teams:
        page.locator('a[href="/teams/new"]').first.click()
        page.locator("form [name=name]").fill(name + " group")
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


def connect(player, key, start_label):
    player.locator("#tenkacloud-key").fill(key)
    player.locator("[data-action]").click()
    player.get_by_role("button", name=start_label).click()


def play(browser, data, keys, opts, offline, restart, amend):
    key = keys[0]
    ja = opts.organizer == "ja"
    start_label = "環境を起動する" if ja else "Start environment"
    rehearsal = opts.rehearse
    locale = opts.organizer or "en"
    organizer = setup(browser, opts.teams, locale)
    upload(organizer, data)
    if opts.capacity:
        first, _ = register(browser, opts.teams, "first", locale)
        reopen(first)
        connect(first, keys[1], start_label)
        first.locator("[data-links] a").wait_for(timeout=120_000)
    if rehearsal:
        player = organizer
        player.get_by_text("Challenge to preview · Sample container", exact=True).wait_for()
        player.get_by_text("Use the separate rehearsal key.", exact=False).wait_for()
        player.get_by_role("link", name="Try before the start").click()
    else:
        if not opts.update:
            organizer.close()
        player, password = register(browser, opts.teams, locale=locale)
        reopen(player)
    if opts.startup_retry and time.time() >= opts.available_at:
        raise TimeoutError("The sample maintenance window elapsed during setup. Retry with the image cached.")
    connect(player, key, start_label)
    if opts.startup_retry:
        retry = player.get_by_role("button", name="もう一度" if ja else "Try again")
        retry.wait_for(timeout=130_000)
        player.get_by_text("環境を起動できませんでした。" if ja else
                           "The environment could not start.", exact=True).wait_for()
        assert not player.locator("#challenge-input").is_visible()
        assert not player.locator("[data-links] a").is_visible()
        organizer.goto(BOARD + "/admin/plugins/tenkacloud")
        notice = organizer.get_by_text("環境の起動失敗" if ja else "Environment failed")
        notice.first.wait_for()
        print("Startup failed. Both the organizer and participant saw a notice.")
        time.sleep(max(0, opts.available_at - time.time() + 1))
        retry.click()
    if opts.capacity:
        waiting = "待機をやめる" if ja else "Stop waiting"
        player.get_by_role("button", name=waiting).wait_for()
        player.get_by_text("空きがありません。" if ja else "No capacity available.").wait_for()
        assert "tenkacloud" not in (player.title() + player.url + player.locator("body").inner_text()).lower()
        assert not player.locator("[data-links] a").is_visible()
        assert not player.locator("#challenge-input").is_visible()
        print("Second participant waiting. The only slot is occupied.")
        first.locator("[data-stop]").click()
        first.get_by_role("button", name=start_label).wait_for(timeout=90_000)
        first.close()
    link = player.locator("[data-links] a")
    link.wait_for(timeout=120_000)
    if opts.startup_retry:
        organizer.reload()
        organizer.get_by_text("この大会は取り込み済みです。" if ja else "This event has been imported.").wait_for()
        assert notice.count() == 0
        print("Retried successfully. The organizer notice cleared.")
    if rehearsal:
        # Stop is reversible. Do not treat it as resetting the exercise.
        answer_field = player.locator("#challenge-input")
        submit = player.locator("#challenge-submit")
        assert answer_field.is_visible() and submit.is_visible()
        player.locator("[data-stop]").click()
        start = player.get_by_role("button", name=start_label)
        start.wait_for(timeout=90_000)
        assert not link.is_visible()
        assert not answer_field.is_visible() and not submit.is_visible()
        assert not player.locator("#tenkacloud-key").is_visible()
        start.click()
        link.wait_for(timeout=120_000)
        assert answer_field.is_visible() and submit.is_visible()
        assert not player.locator("#tenkacloud-key").is_visible()
        print("Resumed the separate rehearsal without a second key prompt.")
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
        if opts.offline_update:
            # The organizer saved the revised file before the host went offline.
            with offline():
                player.goto(BOARD + "/challenges")
                player.locator(".challenge-button").wait_for()
                organizer.goto(BOARD + "/admin/plugins/tenkacloud")
                organizer.get_by_text("import the latest file", exact=False).wait_for()
                check_deadline(organizer, data)
                upload(organizer, revised)
                check_deadline(organizer, revised)
                print("Disconnected. The old deadline stayed until the organizer imported the saved file.")
        else:
            player.goto(BOARD + "/challenges")
            player.locator(".challenge-button").wait_for()
            check_deadline(organizer, revised)
            print("CTFd picked up the new deadline before reimport.")
            upload(organizer, revised)
        player.reload()
        player.locator(".challenge-button").nth(1).wait_for()
        assert player.locator(".challenge-button").count() == 2
        player.goto(BOARD + "/scoreboard")
        player.get_by_text("100", exact=True).first.wait_for()
        print("Added a second sample. The original score is intact.")


def check_deadline(organizer, data):
    expected = datetime.fromisoformat(data["endsAt"].replace("Z", "+00:00"))
    end = organizer.request.get(BOARD + "/api/v1/configs/end").json()["data"]["value"]
    assert int(end) == int(expected.timestamp())
    organizer.goto(BOARD + "/admin/plugins/tenkacloud")
    organizer.get_by_text(expected.astimezone(timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")).wait_for()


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
    parser.add_argument("--offline-update", action="store_true",
                        help="Import the latest saved event file while the local host is offline")
    parser.add_argument("--organizer", choices=("en", "ja"),
                        help="Run the update trial with the organizer console in this language")
    cases = parser.add_mutually_exclusive_group()
    cases.add_argument("--startup-retry", action="store_true",
                       help="Keep the sample offline for 90 seconds and retry after its first failed start")
    cases.add_argument("--capacity", action="store_true",
                       help="Use two participants and a one-environment limit with --organizer")
    opts = parser.parse_args()
    if (opts.capacity or opts.startup_retry) and not opts.organizer:
        parser.error("--capacity and --startup-retry each require --organizer")
    if opts.offline_update and opts.organizer:
        parser.error("--offline-update needs the API-driven host to stop and restart")
    if opts.organizer or opts.offline_update:
        opts.update = True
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
        with exercise(opts.executable.resolve(), work, browser, opts) as scenario:
            data, keys, rehearsal, offline, amend = scenario
            locale = opts.organizer or "en"
            server = (image_board(opts.image, data["eventId"], rehearsal, locale) if opts.image else
                      board(opts.ctfd_source.resolve(), work, data["eventId"], rehearsal, locale))
            with server as restart:
                play(browser, data, keys, opts, offline, restart, amend)
    print("Teardown complete.")


if __name__ == "__main__":
    if sys.argv[1:] == ["--serve"]:
        serve()
    else:
        main()
