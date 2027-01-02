"""An enrollment links two account IDs. Only the existing server-side login session
carries a short-lived participant token. The host rechecks it on every operation.
"""

import os
import re
import time
from flask import request, session
from flask.sessions import SecureCookieSession
from sqlalchemy.exc import IntegrityError
from CTFd.cache import cache
from CTFd.models import db
from CTFd.utils import config, get_config
from CTFd.utils.user import get_current_user, is_admin

from . import runtime
from .importer import Enrollment, Mapping, rehearsal_event, extend_schedule
from .runtime import TEAM_KEY, RuntimeErrorResponse, inspect_problem, judge, open_session, operate


def enroll(event, team, mode, account):
    identity = dict(event=event, team=team, account=account, mode=mode)
    if not Enrollment.query.filter_by(**identity).first():
        try:
            db.session.add(Enrollment(**identity))
            db.session.commit()
        except IntegrityError:
            db.session.rollback()
            if not Enrollment.query.filter_by(**identity).first():
                cache.set(f"exercise-conflict-{event}-{mode}-{account}", True, timeout=900)
                raise RuntimeErrorResponse(409, "assigned") from None


def context(mapping, key, links):
    user = get_current_user()
    mode = "teams" if config.is_teams_mode() else "users"
    trial = rehearsal_event() if is_admin() else None
    if trial:
        mode = "rehearsal"
    account = user.id if trial else user.account_id
    event = mapping.event
    if not account or event != os.environ.get("TENKACLOUD_EVENT_ID") or isinstance(session, SecureCookieSession):
        raise RuntimeErrorResponse(403, "unavailable")
    scope = [user.id, mode, account, event]
    if trial:
        scope.append(trial)
    saved = session.get("exercise_access", {})
    if key is not None:
        if not isinstance(key, str) or not TEAM_KEY.fullmatch(key):
            raise RuntimeErrorResponse(400, "key")
        delay = f"exercise-retry-{event}-{mode}-{account}"
        if cache.get(delay):
            raise RuntimeErrorResponse(429, "wait")
        try:
            token = open_session(key)
        except RuntimeErrorResponse as error:
            if error.status in (401, 403):
                cache.set(delay, True, timeout=10)
            raise
    elif saved.get("scope") == scope and saved.get("token"):
        token = saved["token"]
    else:
        raise RuntimeErrorResponse(401, "key")
    try:
        _, problem, state, team = inspect_problem(mapping.problem, links, session=token, event_id=trial or event)
    except RuntimeErrorResponse as error:
        if error.status in (401, 403):
            session.pop("exercise_access", None)
        raise
    if not isinstance(team, str) or not team:
        raise RuntimeErrorResponse(502, "unavailable")
    if not trial:
        enroll(event, team, mode, account)
        # Only report the last observed failure, never the host's diagnostic text.
        notice = f"exercise-failure-{event}-{mode}-{account}"
        if state["status"] == "error":
            cache.set(notice, mapping.problem, timeout=900)
        elif state["status"] == "running" and cache.get(notice) == mapping.problem:
            cache.delete(notice)
    if key is not None:
        session["exercise_access"] = {"scope":scope, "token":token}
    return token, problem, state


def environment(mapping, key, action):
    return operate(mapping.problem, action, *context(mapping, key, action == "read"))


def attempt(mapping, submission):
    # Only CTFd's built-in administrator preview leaves standings and attempts untouched.
    if is_admin() and rehearsal_event() and request.args.get("preview") != "true":
        raise RuntimeErrorResponse(403, "unavailable")
    token, _, state = context(mapping, None, False)
    return judge(mapping.problem, token, state, submission, mapping.checkpoint)


def sync_extension():
    """Check on normal page loads, including after the old deadline."""
    if request.method != "GET":
        return
    detail = re.fullmatch(r"/api/v1/challenges/([0-9]{1,10})", request.path)
    if not detail and request.path not in (
            "/challenges", "/scoreboard", "/api/v1/challenges", "/api/v1/scoreboard"):
        return
    saved = session.get("exercise_access")
    event = os.environ.get("TENKACLOUD_EVENT_ID")
    if not saved or not event or isinstance(session, SecureCookieSession):
        return
    user = get_current_user()
    mode = "teams" if config.is_teams_mode() else "users"
    if not user or not user.account_id or saved.get("scope") != [user.id, mode, user.account_id, event]:
        return
    if not Enrollment.query.filter_by(event=event, mode=mode, account=user.account_id).first():
        return
    if detail:
        # A linked player can return directly to a challenge after losing connectivity.
        # Only check an expired clock for an imported challenge in this event.
        end = get_config("end")
        if not end or time.time() < int(end):
            return
        if not Mapping.query.filter_by(event=event, challenge_id=int(detail[1])).first():
            return
    try:
        data = runtime.request_host("GET", "/portal/me/notifications", saved["token"])
    except RuntimeErrorResponse:
        return
    extend_schedule(data, event)
