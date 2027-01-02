"""An enrollment links two account IDs. Only the existing server-side login session
carries a short-lived participant token. The host rechecks it on every operation.
"""

import os
from flask import session
from flask.sessions import SecureCookieSession
from sqlalchemy.exc import IntegrityError
from CTFd.models import db
from CTFd.utils import config
from CTFd.utils.user import get_current_user

from .importer import Enrollment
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
                raise RuntimeErrorResponse(409, "assigned") from None


def context(mapping, key, links):
    user = get_current_user()
    mode = "teams" if config.is_teams_mode() else "users"
    account = user.account_id
    event = mapping.event
    if not account or event != os.environ.get("TENKACLOUD_EVENT_ID") or isinstance(session, SecureCookieSession):
        raise RuntimeErrorResponse(403, "unavailable")
    scope = [user.id, mode, account, event]
    saved = session.get("exercise_access", {})
    if key is not None:
        if not isinstance(key, str) or not TEAM_KEY.fullmatch(key):
            raise RuntimeErrorResponse(400, "key")
        token = open_session(key)
    elif saved.get("scope") == scope and saved.get("token"):
        token = saved["token"]
    else:
        raise RuntimeErrorResponse(401, "key")
    try:
        _, problem, state, team = inspect_problem(mapping.problem, links, session=token)
    except RuntimeErrorResponse as error:
        if error.status in (401, 403):
            session.pop("exercise_access", None)
        raise
    if not isinstance(team, str) or not team:
        raise RuntimeErrorResponse(502, "unavailable")
    enroll(event, team, mode, account)
    if key is not None:
        session["exercise_access"] = {"scope":scope, "token":token}
    return token, problem, state


def environment(mapping, key, action):
    return operate(mapping.problem, action, *context(mapping, key, action == "read"))


def attempt(mapping, submission):
    token, _, state = context(mapping, None, False)
    return judge(mapping.problem, token, state, submission, mapping.checkpoint)
