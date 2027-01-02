import atexit
import os
import tempfile
import unittest
from unittest.mock import patch

from CTFd.config import TestingConfig
from CTFd.models import Challenges, Hints, Solutions, db
from CTFd.plugins.tenkacloud import TenkaCloudChallenge
from CTFd.plugins.tenkacloud.importer import Mapping, import_event
from CTFd.utils import get_config
from tests.helpers import create_ctfd, gen_team, login_as_user, register_user

EVENT = "1" * 26


def fixture():
    rows = []
    for group, points in enumerate([[100], [20,30,30,20], [50,50,50,50]]):
        for index, value in enumerate(points):
            rows.append(dict(problemId=f"example-{group}", name=f"Task {index}", category=f"Group {group}",
                             instructions="Read the example", points=value,
                             hints=[dict(content="Example hint",cost=1)], writeup="Explanation",
                             checkpointId=str(index) if len(points)>1 else None))
    return dict(version=1, eventId=EVENT, en=rows, ja=rows, startsAt="2027-01-01T01:00:00Z",
                endsAt="2027-01-01T02:00:00Z")


class ImportTest(unittest.TestCase):
    mode = "users"

    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        TestingConfig.LOG_FOLDER = cls.directory.name
        TestingConfig.UPLOAD_FOLDER = cls.directory.name
        cls.app = create_ctfd(enable_plugins=True)
        cls.admin = login_as_user(cls.app, "admin")
        if cls.mode == "teams":
            from CTFd.utils import set_config
            with cls.app.app_context():
                set_config("user_mode", cls.mode)
                name = gen_team(db, member_count=2).members[0].name
        else:
            register_user(cls.app)
            name = "user"
        cls.user = login_as_user(cls.app, name)

    @classmethod
    def tearDownClass(cls):
        with cls.app.app_context():
            db.session.remove()
            db.engine.dispose()

    @patch.dict(os.environ, {"TENKACLOUD_EVENT_ID": EVENT})
    def test_normal_import_and_extension(self):
        before = self.admin.get("/admin/plugins/tenkacloud")
        self.assertEqual(before.status_code, 200)
        self.assertIn(b"Create an event", before.data)
        self.assertEqual(self.user.get("/api/v1/challenges").json["data"], [])
        with self.app.app_context():
            data = fixture()
            self.assertEqual(import_event(data, "en", TenkaCloudChallenge), 9)
            self.assertEqual(Mapping.query.count(), 9)
            self.assertEqual(Hints.query.count(), 9)
            self.assertEqual(Solutions.query.filter_by(state="solved").count(), 9)
            items = Challenges.query.filter_by(type="tenkacloud").all()
            self.assertEqual(sum(item.value for item in items), 400)
            items[0].value = 120
            items[0].description = "Edited by organizer"
            db.session.commit()
            end = int(get_config("end"))
            data["endsAt"] = "2027-01-01T03:00:00Z"
            self.assertEqual(import_event(data, "en", TenkaCloudChallenge), 0)
            self.assertEqual(items[0].value, 120)
            self.assertEqual(items[0].description, "Edited by organizer")
            self.assertEqual(int(get_config("end")), end + 3600)
        from CTFd.utils import set_config
        from CTFd.models import Solves
        with self.app.app_context():
            set_config("start", None)
            set_config("end", None)
            set_config("user_mode", self.mode)
            imported = [(m.challenge_id, m.problem, m.checkpoint) for m in Mapping.query.all()]
        self.assertEqual(len(self.user.get("/api/v1/challenges").json["data"]), 9)
        after = self.admin.get("/admin/plugins/tenkacloud").data
        self.assertIn(b"Waiting", after)
        self.assertIn(b"This event has been imported.", after)
        self.assertNotIn(b"Create an event", after)
        self.assertIn(f"/events/{EVENT}".encode(), after)
        state = "running"
        key = "a" * 43
        def serve(method, path, credential, body=None):
            if path == "/portal/session":
                self.assertEqual(credential, key)
                return {"token":"synthetic"}
            self.assertEqual(credential, "synthetic")
            if path.endswith("/evaluate"):
                self.assertEqual(body.get("checkpointId", ""), checkpoint)
                return {"correct":body["submission"] == "example"}
            return {"eventGate":{"kind":"ok"}, "team":{"eventId":EVENT, "teamId":"one"},
                    "problems":[{"problemId":problem, "containerSession":{"status":state}}]}
        with patch("CTFd.plugins.tenkacloud.runtime.request_host", side_effect=serve) as host:
            for i, (challenge, problem, checkpoint) in enumerate(imported):
                result = self.user.post(f"/plugins/tenkacloud/runtime/{challenge}/read",
                                        json={"team_key":key} if not i else {})
                self.assertEqual(result.status_code, 200, result.json)
                result = self.user.post("/api/v1/challenges/attempt", json={
                    "challenge_id":challenge, "submission":"example"
                })
                self.assertEqual(result.json["data"]["status"], "correct", result.json)
            path = f"/plugins/tenkacloud/runtime/{challenge}/read"
            state = "error"
            self.assertEqual(self.user.post(path, json={}).json["data"]["status"], "error")
            self.assertIn(b"Environment failed", self.admin.get("/admin/plugins/tenkacloud").data)
            state = "running"
            self.assertEqual(self.user.post(path, json={}).json["data"]["status"], "running")
            self.assertNotIn(b"Environment failed", self.admin.get("/admin/plugins/tenkacloud").data)
            self.assertEqual(sum(c.args[1] == "/portal/session" for c in host.call_args_list), 1)
        with self.app.app_context():
            self.assertEqual(Solves.query.count(), 9)
        self.assertIn(b"Linked", self.admin.get("/admin/plugins/tenkacloud").data)

        self.check_return_to_challenge(challenge, data)
        self.check_rehearsal_guide(data)

    def check_return_to_challenge(self, challenge, data):
        from datetime import datetime, timedelta, timezone
        from CTFd.plugins.tenkacloud.runtime import RuntimeErrorResponse

        now = datetime.now(timezone.utc).replace(microsecond=0)
        old = now - timedelta(minutes=1)
        later = now + timedelta(hours=1)
        data.update(startsAt=(now - timedelta(hours=1)).isoformat(), endsAt=old.isoformat())
        with self.app.app_context():
            self.assertEqual(import_event(data, "en", TenkaCloudChallenge), 0)

        # Reloading while disconnected must keep the last imported end.
        target = "CTFd.plugins.tenkacloud.runtime.request_host"
        with patch(target, side_effect=RuntimeErrorResponse(502, "offline")) as offline:
            self.user.get("/scoreboard")
            offline.assert_called_once_with("GET", "/portal/me/notifications", "synthetic")
        with self.app.app_context():
            self.assertEqual(int(get_config("end")), int(old.timestamp()))
        page = self.admin.get("/admin/plugins/tenkacloud").data
        self.assertIn(old.strftime("%Y-%m-%d %H:%M:%S UTC").encode(), page)
        self.assertIn(b"import the latest file", page)

        # A linked player returns directly to an imported challenge after the old end.
        state = dict(status="READY", startsAt=data["startsAt"], endsAt=later.isoformat())
        with patch(target, return_value=dict(eventId=EVENT, event=state)) as online:
            response = self.user.get(f"/api/v1/challenges/{challenge}")
            online.assert_called_once_with("GET", "/portal/me/notifications", "synthetic")
            self.assertEqual(response.status_code, 200)
            # Once the extension is current, ordinary detail views need no extra host call.
            self.assertEqual(self.user.get(f"/api/v1/challenges/{challenge}").status_code, 200)
            self.assertEqual(online.call_count, 1)
        with self.app.app_context():
            self.assertEqual(int(get_config("end")), int(later.timestamp()))
        self.assertIn(later.strftime("%Y-%m-%d %H:%M:%S UTC").encode(),
                      self.admin.get("/admin/plugins/tenkacloud").data)

    def check_rehearsal_guide(self, data):
        from datetime import datetime, timedelta, timezone
        future = datetime.now(timezone.utc) + timedelta(hours=2)
        data.update(startsAt=future.isoformat(), endsAt=(future + timedelta(hours=1)).isoformat())
        with self.app.app_context():
            import_event(data, "en", TenkaCloudChallenge)
        path = "/admin/plugins/tenkacloud"
        with patch.dict(os.environ, {"TENKACLOUD_REHEARSAL_ID": ""}):
            setup = self.admin.get(path).data
            self.assertIn(b"TENKACLOUD_REHEARSAL_ID", setup)
            self.assertNotIn(b"Try before the start", setup)
        with patch.dict(os.environ, {"TENKACLOUD_REHEARSAL_ID": "2" * 26}):
            preview = self.admin.get(path).data
            self.assertIn(b"Try before the start", preview)
            self.assertIn(b"Task 0", preview)
            self.assertIn(b"separate rehearsal key", preview)


class TeamImportTest(ImportTest):
    mode = "teams"


class LocalTeamsTest(unittest.TestCase):
    """Ordinary CTFd logins and plugin requests, with a synthetic host and no network."""

    def test_forty_teams_and_one_extension(self):
        self.start_teams(concurrent=False)

    def test_forty_simultaneous_teams_and_form_corrections(self):
        self.start_teams(concurrent=True)

    @patch.dict(os.environ, {"TENKACLOUD_EVENT_ID": EVENT})
    def start_teams(self, concurrent):
        from concurrent.futures import ThreadPoolExecutor
        from threading import Barrier, Lock
        from datetime import datetime, timedelta, timezone
        from time import monotonic, sleep
        from CTFd.utils import set_config
        from CTFd.plugins.tenkacloud.importer import Enrollment

        temporary = tempfile.TemporaryDirectory()
        atexit.register(temporary.cleanup)
        directory = temporary.name
        TestingConfig.LOG_FOLDER = directory
        TestingConfig.UPLOAD_FOLDER = directory
        if concurrent:
            # Each thread needs a separate connection to the same disposable database.
            from CTFd import create_app
            from tests.helpers import CTFdTestClient, setup_ctfd

            class LocalConfig(TestingConfig):
                SAFE_MODE = False
                SQLALCHEMY_DATABASE_URI = "sqlite:///" + directory + "/teams.db"

            app = create_app(LocalConfig)
            app.test_client_class = CTFdTestClient
            setup_ctfd(app, user_mode="teams")
        else:
            app = create_ctfd(enable_plugins=True)
        now = datetime.now(timezone.utc)
        data = fixture()
        data.update(startsAt=(now - timedelta(hours=1)).isoformat(),
                    endsAt=(now + timedelta(minutes=10)).isoformat())
        later = now + timedelta(hours=1)
        with app.app_context():
            set_config("user_mode", "teams")
            import_event(data, "en", TenkaCloudChallenge)
            challenge = Mapping.query.filter_by(problem="example-0").first().challenge_id
            names = [gen_team(db, name=f"Group {i}", email=f"group{i}@example.test",
                              member_count=1).members[0].name for i in range(40)]
        # Keep signup outside the timed exercise and respect the normal login limit.
        clients = []
        for index, name in enumerate(names):
            if index % 8 == 0:
                sleep(6)
            clients.append(login_as_user(app, name))
        keys = {f"{i:043d}":f"sample-{i}" for i in range(40)}
        started = set()
        lock = Lock()

        def serve(method, path, credential, body=None):
            if path == "/portal/session":
                return {"token": keys[credential]}
            if path == "/portal/me/notifications":
                return {"eventId":EVENT, "event":{"startsAt":data["startsAt"],
                        "status":"READY", "endsAt":later.isoformat()}}
            if path.endswith("/container/start"):
                with lock:
                    started.add(credential)
                return {}
            return {"eventGate":{"kind":"ok"}, "team":{"eventId":EVENT, "teamId":credential},
                    "problems":[{"problemId":"example-0", "containerSession":{"status":"stopped"}}]}

        path = f"/plugins/tenkacloud/runtime/{challenge}"
        with patch("CTFd.plugins.tenkacloud.runtime.request_host", side_effect=serve):
            gate = Barrier(40) if concurrent else None

            def play(index, client, key):
                if gate:
                    gate.wait(timeout=30)
                    if index < 3:
                        # A truncated field fails local form validation, without contacting the host.
                        response = client.post(path + "/read", json={"team_key": "incomplete"})
                        self.assertEqual(response.status_code, 400)
                        self.assertEqual(response.json["code"], "key")
                self.assertEqual(client.post(path + "/read", json={"team_key":key}).status_code, 200)
                self.assertEqual(client.post(path + "/start", json={}).json["data"]["status"], "accepted")

            begin = monotonic()
            if concurrent:
                with ThreadPoolExecutor(max_workers=40) as pool:
                    list(pool.map(play, range(40), clients, keys))
            else:
                for index, (client, key) in enumerate(zip(clients, keys)):
                    play(index, client, key)
            elapsed = monotonic() - begin
            mode = "concurrent" if concurrent else "sequential"
            print(f"40 synthetic teams, {mode} requests in {elapsed:.2f}s")
            self.assertLess(elapsed, 60)
            self.assertEqual(started, set(keys.values()))
            self.assertEqual(clients[0].get("/api/v1/challenges").status_code, 200)
        with app.app_context():
            self.assertEqual(Enrollment.query.count(), 40)
            self.assertEqual(int(get_config("end")), int(later.timestamp()))
            db.session.remove()
            db.engine.dispose()
