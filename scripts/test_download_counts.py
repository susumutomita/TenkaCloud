import unittest
from collections import Counter
from datetime import datetime, timezone
from xml.etree import ElementTree

from download_counts import PAGES, chart, checked_systems, downloads, page, record, recorded_day

MAC, LINUX = ("v3.3.0", "macos"), ("v3.3.0", "linux")


def job(name, started, **steps):
    return {
        "name": f"install ({name})",
        "started_at": started,
        "steps": [{"name": name.replace("_", " "), "conclusion": steps[name]} for name in steps],
    }


class DownloadCountsTest(unittest.TestCase):
    def test_a_late_run_still_closes_the_day_before(self):
        for time, day in (("15:13", "2026-12-31"), ("20:00", "2026-12-31"), ("03:01", "2026-12-31")):
            hour, minute = map(int, time.split(":"))
            self.assertEqual(recorded_day(datetime(2026, 12, 31, hour, minute, tzinfo=timezone.utc)), day)

    def test_only_the_programs_count_and_both_processors_are_one_system(self):
        names = {"macos-arm64.tar.gz": 2, "macos-x64.tar.gz": 3, "linux-x64.tar.gz": 5, "page.tar.gz": 7}
        assets = [{"name": f"tenkacloud-v3.3.0-{name}", "download_count": n} for name, n in names.items()]
        self.assertEqual(downloads([{"assets": assets}]), {MAC: 5, LINUX: 5})

    def test_a_check_counts_once_per_request(self):
        whole = {"Install": "success", "Start": "success", "Check_the_formula": "success"}
        jobs = [
            job("macos-latest", "1", **whole),
            job("macos-latest", "1", **whole),  # Kept by a repeated run.
            job("macos-latest", "2", Install="success", Start="failure", Check_the_formula="skipped"),
            job("macos-15-intel", "1", Install="failure"),
            job("ubuntu-latest", "1", **whole),
        ]
        self.assertEqual(sorted(checked_systems(jobs)), ["linux"] * 2 + ["macos"] * 3)

    def test_the_page_shows_what_each_day_added_without_checks(self):
        rows = record([], "2026-12-31", {MAC: 10, LINUX: 9}, Counter({MAC: 4}))
        rows = record(rows, "2027-01-01", {MAC: 99, LINUX: 99}, Counter({MAC: 4}))
        # The day is recorded again, a version is new, and the old check is no longer listed.
        rows = record(rows, "2027-01-01", {MAC: 13, LINUX: 9, ("v3.10.0", "macos"): 2}, Counter())
        for words in PAGES.values():
            text = page(rows, words)
            self.assertIn("| 2027-01-01 | 5 | 0 |\n| 2026-12-31 |", text)
            self.assertIn("| v3.10.0 | 2 | 0 | 0 | 0 |\n| v3.3.0 | 9 | 4 | 9 | 0 |", text)
        self.assertIn(": 11</title>", chart(rows))

    def test_a_bot_that_takes_every_file_does_not_count(self):
        old = ("v3.2.0", "macos")
        rows = record([], "2026-12-31", {MAC: 10, LINUX: 9, old: 5}, Counter({MAC: 4}))
        rows = record(rows, "2027-01-01", {MAC: 13, LINUX: 15, old: 7}, Counter())
        rows = record(rows, "2027-01-02", {MAC: 13, LINUX: 16, old: 7}, Counter())
        text = page(rows, PAGES["README.md"])
        self.assertIn("| 2027-01-02 | 0 | 1 |\n| 2027-01-01 | 1 | 4 |", text)
        self.assertIn("| v3.3.0 | 7 | 6 | 14 | 2 |\n| v3.2.0 | 5 | 2 | 0 | 0 |", text)
        self.assertIn(": 12</title>", chart(rows))

    def test_the_chart_is_an_image_from_the_first_day_on(self):
        for count in (0, 1, 7, 123456):
            ElementTree.fromstring(chart(record([], "2026-12-31", {MAC: count}, Counter())))


if __name__ == "__main__":
    unittest.main()
