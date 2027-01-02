"""Organizer-only import. CTFd remains authoritative for edits and solves."""

import json
import os
import re
import time
from datetime import datetime, timezone

from flask import Blueprint, render_template, request
from CTFd.cache import cache, clear_challenges, clear_config, clear_standings
from CTFd.models import Challenges, Configs, Hints, Solutions, Teams, Users, db
from CTFd.plugins import register_admin_plugin_menu_bar
from CTFd.utils import config, get_config
from CTFd.utils.decorators import admins_only
from .runtime import PROBLEM_ID


class Mapping(db.Model):
    __tablename__ = "event_exercises"
    challenge_id = db.Column(db.Integer, db.ForeignKey("challenges.id", ondelete="CASCADE"), primary_key=True)
    event = db.Column(db.String(26), nullable=False)
    problem = db.Column(db.String(128), nullable=False)
    checkpoint = db.Column(db.String(128), nullable=False)
    __table_args__ = (db.UniqueConstraint("event", "problem", "checkpoint"),)


class Enrollment(db.Model):
    __tablename__ = "event_enrollments"
    event = db.Column(db.String(26), primary_key=True)
    team = db.Column(db.String(128), primary_key=True)
    account = db.Column(db.Integer, nullable=False)
    mode = db.Column(db.String(8), nullable=False)
    __table_args__ = (db.UniqueConstraint("event", "mode", "account"),)


def require(condition):
    if not condition:
        raise ValueError()


def timestamp(text):
    require(isinstance(text, str))
    instant = datetime.fromisoformat(text.replace("Z", "+00:00"))
    require(instant.tzinfo is not None)
    return int(instant.timestamp())


def validate(data, language):
    require(isinstance(data, dict) and data.get("version") == 1)
    event = data["eventId"]
    require(isinstance(event, str) and re.fullmatch("[0-9A-Z]{26}", event))
    require(event == os.environ.get("TENKACLOUD_EVENT_ID"))
    start, end = timestamp(data["startsAt"]), timestamp(data["endsAt"])
    require(0 < start < end)
    rows = data[language]
    require(isinstance(rows, list) and rows)
    identities = set()
    for row in rows:
        require(isinstance(row, dict))
        for key in ("problemId", "name", "category", "instructions"):
            require(isinstance(row[key], str) and row[key].strip())
        require(PROBLEM_ID.fullmatch(row["problemId"]))
        checkpoint = row["checkpointId"]
        require(checkpoint is None or isinstance(checkpoint, str) and 0 < len(checkpoint) <= 128)
        identity = row["problemId"], checkpoint
        require(identity not in identities)
        identities.add(identity)
        require(max(len(row["name"]), len(row["category"])) <= 80)
        require(type(row["points"]) is int and 0 <= row["points"] <= 2147483647)
        require(isinstance(row["hints"], list))
        for hint in row["hints"]:
            require(isinstance(hint["content"], str))
            require(type(hint["cost"]) is int and 0 <= hint["cost"] <= 2147483647)
        require(row["writeup"] is None or isinstance(row["writeup"], str))
    return event, rows, {"start":start, "end":end}


def import_event(data, language, model):
    event, rows, times = validate(data, language)
    require(not Mapping.query.filter(Mapping.event != event).first())
    created = 0
    for row in rows:
        identity = dict(event=event, problem=row["problemId"], checkpoint=row["checkpointId"] or "")
        if Mapping.query.filter_by(**identity).first():
            continue
        challenge = model(name=row["name"], category=row["category"], description=row["instructions"],
                          value=row["points"], state="visible", connection_info=row["problemId"])
        db.session.add(challenge)
        db.session.flush()
        db.session.add(Mapping(challenge_id=challenge.id, **identity))
        previous = None
        for item in row["hints"]:
            hint = Hints(challenge_id=challenge.id, content=item["content"], cost=item["cost"],
                         requirements={"prerequisites":[previous]} if previous else None)
            db.session.add(hint)
            db.session.flush()
            previous = hint.id
        if row["writeup"]:
            db.session.add(Solutions(challenge_id=challenge.id, content=row["writeup"], state="solved"))
        created += 1
    for key, value in times.items():
        setting = Configs.query.filter_by(key=key).first()
        if setting is None:
            setting = Configs(key=key)
            db.session.add(setting)
        setting.value = str(value)
    db.session.commit()
    clear_challenges()
    clear_standings()
    clear_config()
    return created


def show_time(value):
    if not value:
        return None
    return datetime.fromtimestamp(int(value), timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")


def rehearsal_event():
    """Only the operator can pair a separately prepared rehearsal with this scoreboard."""
    trial = os.environ.get("TENKACLOUD_REHEARSAL_ID", "")
    start = get_config("start")
    if (start and time.time() < int(start) and re.fullmatch("[0-9A-Z]{26}", trial)
            and trial != os.environ.get("TENKACLOUD_EVENT_ID")):
        return trial
    return None


def roster(event):
    teams = config.is_teams_mode()
    model = Teams if teams else Users
    accounts = db.session.query(model.id, model.name).filter_by(banned=False)
    if not teams:
        accounts = accounts.filter_by(type="user")
    mode = "teams" if teams else "users"
    linked = {row.account for row in Enrollment.query.filter_by(event=event, mode=mode)}
    return [(name, account in linked, cache.get(f"exercise-conflict-{event}-{mode}-{account}"),
             cache.get(f"exercise-failure-{event}-{mode}-{account}"))
            for account, name in accounts.order_by(model.name)]


def register(app, model):
    # CTFd loads plugins after its own schema initialization. Only create our two tables.
    db.metadata.create_all(bind=db.engine, tables=[Mapping.__table__, Enrollment.__table__], checkfirst=True)
    board = Blueprint("event_import", __name__, template_folder="templates")

    @board.route("/admin/plugins/tenkacloud", methods=["GET", "POST"])
    @admins_only
    def setup():
        language = "ja" if str(get_config("default_locale")).startswith("ja") else "en"
        count, error = None, None
        if request.method == "POST":
            try:
                raw = request.files["event"].stream.read(4 * 1024 * 1024 + 1)
                require(len(raw) <= 4 * 1024 * 1024)
                data = json.loads(raw)
                version = data.get("version") if isinstance(data, dict) else None
                if type(version) is int and version != 1:
                    error = "plugin" if version > 1 else "host"
                else:
                    count = import_event(data, language, model)
            except (ValueError, KeyError, TypeError, OverflowError):
                db.session.rollback()
                error = "file"
        event = os.environ.get("TENKACLOUD_EVENT_ID")
        imported = None
        if event:
            imported = (db.session.query(Mapping.event, Mapping.challenge_id, Challenges.name)
                        .join(Challenges, Challenges.id == Mapping.challenge_id)
                        .filter(Mapping.event == event).order_by(Mapping.challenge_id).first())
        start = get_config("start") if imported else None
        end = get_config("end") if imported else None
        return render_template(
            "event_import.html", imported=imported, sample=imported if rehearsal_event() else None,
            before_start=start and time.time() < int(start), start=show_time(start), end=show_time(end),
            ja=language == "ja", count=count, error=error, roster=roster(event) if imported else [],
        ), 400 if error else 200

    app.register_blueprint(board)
    register_admin_plugin_menu_bar("TenkaCloud", "/admin/plugins/tenkacloud")


def extend_schedule(data, event):
    """Only advance the end of the same imported round. Never change its start."""
    if not isinstance(data, dict) or data.get("eventId") != event:
        return
    state = data.get("event")
    if not isinstance(state, dict) or state.get("status") != "READY" or state.get("scoringLocked"):
        return
    try:
        start = timestamp(state["startsAt"])
        end = timestamp(state["endsAt"])
        previous = int(get_config("end"))
        if start != int(get_config("start")) or not start <= time.time() < end or end <= previous:
            return
    except (ValueError, TypeError, KeyError, OverflowError):
        return
    changed = Configs.query.filter_by(key="end", value=str(previous)).update(
        {"value": str(end)}, synchronize_session=False)
    if changed:
        db.session.commit()
        clear_config()
        clear_standings()
    else:
        db.session.rollback()
