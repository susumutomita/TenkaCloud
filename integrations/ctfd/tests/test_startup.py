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
