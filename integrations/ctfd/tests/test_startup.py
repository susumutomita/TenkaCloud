"""An early plugin import in a test runner can mask missing schema initialization."""

import subprocess
import sys
import unittest


class StartupTest(unittest.TestCase):
    def test_ctfd_discovers_plugin_after_creating_its_own_tables(self):
        subprocess.run([sys.executable, "-c", """
import tempfile
from CTFd.config import TestingConfig
from tests.helpers import create_ctfd
with tempfile.TemporaryDirectory() as work:
    TestingConfig.LOG_FOLDER = TestingConfig.UPLOAD_FOLDER = work
    app = create_ctfd(enable_plugins=True)
    from CTFd.plugins.tenkacloud.importer import Enrollment, Mapping
    with app.app_context():
        assert Mapping.query.count() == Enrollment.query.count() == 0
"""], check=True, timeout=90)

    def test_import_survives_a_process_restart(self):
        import tempfile

        script = """
import os
import sys
from CTFd import create_app
from CTFd.config import TestingConfig
from CTFd.models import Challenges, db
from CTFd.utils import get_config
work, phase = sys.argv[1:]
TestingConfig.LOG_FOLDER = TestingConfig.UPLOAD_FOLDER = work
TestingConfig.SQLALCHEMY_DATABASE_URI = "sqlite:///" + work + "/event.sqlite"
TestingConfig.SAFE_MODE = False
event = os.environ["TENKACLOUD_EVENT_ID"] = "2" * 26
app = create_app(TestingConfig)
from CTFd.plugins.tenkacloud import TenkaCloudChallenge
from CTFd.plugins.tenkacloud.importer import Mapping, import_event, timestamp
row = dict(problemId="sample", name="Example", category="Demo", instructions="Example",
           checkpointId=None, points=100, hints=[], writeup=None)
data = dict(version=1, eventId=event, en=[row], startsAt="2027-01-02T12:00:00Z",
            endsAt="2027-01-02T14:00:00Z")
with app.app_context():
    if phase == "create":
        assert import_event(data, "en", TenkaCloudChallenge) == 1
    assert Mapping.query.filter_by(event=event).count() == 1
    assert Challenges.query.one().value == 100
    assert int(get_config("end")) == timestamp(data["endsAt"])
    if phase == "restart":
        assert import_event(data, "en", TenkaCloudChallenge) == 0
    db.session.remove()
    db.engine.dispose()
"""
        with tempfile.TemporaryDirectory() as work:
            for phase in ("create", "restart"):
                subprocess.run([sys.executable, "-c", script, work, phase], check=True, timeout=90)
