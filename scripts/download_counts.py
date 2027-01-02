"""Record how often each release was downloaded. GitHub gives only the total so far, not the days."""

import argparse
import base64
import csv
import re
from collections import Counter
from datetime import date, datetime, timedelta, timezone
from itertools import pairwise
from pathlib import Path

from publish_pr_previews import pages, request

RELEASES = "repos/susumutomita/TenkaCloud/releases?per_page=100"
# The tap tests each release on all systems before users get it. These steps of its test ask GitHub for
# the archive once each. GitHub counts every request, even one for the headers alone.
TAP = "repos/susumutomita/homebrew-tap"
TAP_STEPS = ("Install", "Check the formula")
ARCHIVE = re.compile(r"tenkacloud-(v\d+\.\d+\.\d+)-(macos|linux)-(?:x64|arm64)\.tar\.gz")
FORMULA_VERSION = re.compile(r'(?:releases/download/v|version ")(\d+\.\d+\.\d+)')
COLUMNS = ["date", "version", "system", "downloads", "checks"]
SHOWN_DAYS = 60
CHART = "downloads.svg"

PAGES = {
    "README.md": {
        "title": "Downloads of TenkaCloud",
        "about": "Recorded once a day, without Homebrew's automatic checks and without bots that take every file. "
        "One person can count several times, and other automatic downloads are included. "
        "Linux includes many trial runs, so the chart shows Mac. All numbers: [downloads.csv](downloads.csv).",
        "days": "New downloads per day",
        "day": ["Day (Japan)", "Mac", "Linux"],
        "start": "start",
        "versions": "Total per version until {date}",
        "version": ["Version", "Mac", "Automatic (Mac)", "Linux", "Automatic (Linux)"],
        "sum": "All",
    },
    "README.ja.md": {
        "title": "TenkaCloud のダウンロード数",
        "about": "1 日 1 回の記録です。Homebrew の自動検査と、全部のファイルを取っていくボットの分は除いてあります。"
        "同じ人が何度か落とした分と、ほかの自動ダウンロードは入っています。"
        "Linux 用は動作確認の分が多いので、グラフは Mac 用だけです。すべての数字は [downloads.csv](downloads.csv) にあります。",
        "days": "1 日ごとに増えた数",
        "day": ["日付", "Mac 用", "Linux 用"],
        "start": "記録開始",
        "versions": "版ごとの合計 ({date} まで)",
        "version": ["版", "Mac 用", "自動 (Mac)", "Linux 用", "自動 (Linux)"],
        "sum": "合計",
    },
}

# An image in a README is a page of its own: it follows the reader's light or dark setting by itself.
STYLE = """
.back { fill: #ffffff } .text { fill: #191919 } .note { fill: #666666 } .grid { stroke: #e4e4e4 }
.line { stroke: #257de0; fill: none } .area { fill: #257de0; opacity: .1 } .dot { fill: #257de0; stroke: #ffffff }
@media (prefers-color-scheme: dark) {
  .back { fill: #0d1117 } .text { fill: #efefef } .note { fill: #9c9c9c } .grid { stroke: #30363d }
  .line { stroke: #338ced } .area { fill: #338ced } .dot { fill: #338ced; stroke: #0d1117 }
}
text { font: 18px -apple-system, "Segoe UI", Helvetica, Arial, sans-serif }
"""


def recorded_day(now):
    """The run is due just after midnight in Japan and can be late: until noon it closes the day before."""
    return (now.astimezone(timezone(timedelta(hours=9))) - timedelta(hours=12)).date().isoformat()


def downloads(releases):
    counts = Counter()
    for release in releases:
        for asset in release["assets"]:
            if archive := ARCHIVE.fullmatch(asset["name"]):
                counts[archive.groups()] += asset["download_count"]
    return counts


def checked_systems(jobs):
    """One system for each request. A repeated run lists the jobs that it kept a second time."""
    requests = {
        (job["name"], job["started_at"], step["name"])
        for job in jobs
        for step in job["steps"]
        if step["name"] in TAP_STEPS and step["conclusion"] == "success"
    }
    return ["macos" if "macos" in name else "linux" for name, *_ in requests]


def record(rows, day, counts, checks):
    """Replace the rows of the day. Checks never fall, because only the runs of the last weeks are read."""
    known = Counter()
    for row in rows:
        key = (row["version"], row["system"])
        known[key] = max(known[key], int(row["checks"]))
    today = [
        dict(zip(COLUMNS, [day, *key, str(count), str(max(known[key], checks[key]))]))
        for key, count in sorted(counts.items())
    ]
    return [row for row in rows if row["date"] != day] + today


def table(header, rows):
    lines = [header, ["---"] + ["---:"] * (len(header) - 1), *rows]
    return "\n".join("| " + " | ".join(map(str, line)) + " |" for line in lines)


def by_day(rows):
    """What is left of each day's totals without the checks and without bots.

    A bot takes every file of every release once, so each version rises by its two files for a system,
    also the old ones that nobody installs any more. What all of them rose by is not from people.
    """
    days = {}
    for row in rows:
        count = int(row["downloads"]) - int(row["checks"])
        days.setdefault(row["date"], {})[row["version"], row["system"]] = count
    bots = Counter()
    people = {min(days): days[min(days)]}
    for before, day in pairwise(sorted(days)):
        rises = {key: count - days[before][key] for key, count in days[day].items() if key in days[before]}
        visits = max(min(rises.values(), default=0), 0) // 2
        bots.update(dict.fromkeys(rises, 2 * visits))
        people[day] = {key: count - bots[key] for key, count in days[day].items()}
    return people


def page(rows, words):
    days = by_day(rows)
    dates = sorted(days)
    lines = []
    for before, day in pairwise(dates):
        new = Counter()
        for (version, system), count in days[day].items():
            new[system] += count - days[before].get((version, system), 0)
        lines.append([day, new["macos"], new["linux"]])
    lines = [[dates[0], words["start"], words["start"]], *lines][: -SHOWN_DAYS - 1 : -1]

    versions = {}
    for row in rows:
        if row["date"] == dates[-1]:
            count = days[row["date"]][row["version"], row["system"]]
            versions.setdefault(row["version"], {})[row["system"]] = (count, int(row["downloads"]) - count)
    totals = [
        [version, *systems.get("macos", (0, 0)), *systems.get("linux", (0, 0))]
        for version, systems in versions.items()
    ]
    totals.sort(key=lambda line: [int(part) for part in line[0][1:].split(".")], reverse=True)
    totals.append([words["sum"], *(sum(column) for column in list(zip(*totals))[1:])])
    return "\n\n".join([
        f"# {words['title']}",
        f"![{words['title']}]({CHART})",
        words["about"],
        f"## {words['days']}",
        table(words["day"], lines),
        f"## {words['versions'].format(date=dates[-1])}",
        table(words["version"], totals),
    ]) + "\n"


def chart(rows):
    """The downloads for Mac so far, as a line over the days."""
    totals = {
        date.fromisoformat(day): sum(count for (_, system), count in counts.items() if system == "macos")
        for day, counts in sorted(by_day(rows).items())
    }
    first, last = min(totals), max(totals)
    left, right, top, bottom = 84, 536, 84, 304
    step = next(size * 10**power for power in range(9) for size in (1, 2, 5) if max(totals.values()) <= size * 10**power * 4)
    height = max(step, -(-max(totals.values()) // step) * step)

    def x(day):
        return round(left + (right - left) * (day - first).days / max((last - first).days, 1), 1)

    def y(count):
        return round(bottom - (bottom - top) * count / height, 1)

    points = " ".join(f"{x(day)},{y(count)}" for day, count in totals.items())
    end = f"{x(last)},{bottom} {x(first)},{bottom}"
    grid = "".join(
        f'<line class="grid" x1="{left}" x2="{right}" y1="{y(tick)}" y2="{y(tick)}"/>'
        f'<text class="note" x="{left - 12}" y="{y(tick) + 6}" text-anchor="end">{tick:,}</text>'
        for tick in range(0, height + 1, step)
    )
    days = f'<text class="note" x="{left}" y="{bottom + 32}">{first:%b} {first.day}, {first.year}</text>'
    if last > first:
        days += (
            f'<text class="note" x="{right}" y="{bottom + 32}" text-anchor="end">'
            f"{last:%b} {last.day}, {last.year}</text>"
        )
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 352" role="img">
<title>Downloads of TenkaCloud for Mac: {totals[last]:,}</title>
<style>{STYLE}</style>
<rect class="back" width="640" height="352" rx="12"/>
<text class="text" x="24" y="42" style="font-size:22px;font-weight:600">Downloads for Mac</text>
{grid}{days}
<polygon class="area" points="{points} {end}"/>
<polyline class="line" points="{points}" stroke-width="2.5" stroke-linejoin="round" stroke-linecap="round"/>
<circle class="dot" cx="{x(last)}" cy="{y(totals[last])}" r="6" stroke-width="2"/>
<text class="text" x="{x(last) + 14}" y="{y(totals[last]) + 7}" style="font-size:22px;font-weight:600">{totals[last]:,}</text>
</svg>
"""


def tap_checks(since):
    checks = Counter()
    runs = pages(
        f"{TAP}/actions/workflows/test-tenkacloud.yml/runs?per_page=100&created=>={since}", "workflow_runs"
    )
    for run in runs:
        formula = request(f"{TAP}/contents/Formula/tenkacloud.rb?ref={run['head_sha']}")
        version = "v" + FORMULA_VERSION.search(base64.b64decode(formula["content"]).decode()).group(1)
        jobs = pages(f"{TAP}/actions/runs/{run['id']}/jobs?filter=all&per_page=100", "jobs")
        systems = checked_systems(jobs)
        if run["conclusion"] == "success" and not systems:
            raise SystemExit(f"The test of the tap has other steps now, see TAP_STEPS: {run['html_url']}")
        checks.update((version, system) for system in systems)
    return checks


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="where downloads.csv, the pages and the chart are")
    directory = parser.parse_args().directory
    path = directory / "downloads.csv"
    rows = list(csv.DictReader(path.open(newline=""))) if path.exists() else []
    now = datetime.now(timezone.utc)
    checks = tap_checks((now - timedelta(days=30)).date().isoformat())
    rows = record(rows, recorded_day(now), downloads(pages(RELEASES)), checks)
    with path.open("w", newline="") as file:
        writer = csv.DictWriter(file, COLUMNS, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    for name, words in PAGES.items():
        (directory / name).write_text(page(rows, words))
    (directory / CHART).write_text(chart(rows))


if __name__ == "__main__":
    main()
