//! Screens without a browser.

use leptos::prelude::*;
use serde_json::{Value, json};
use tenkacloud_ui::i18n::{Locale, T};
use tenkacloud_ui::router::Router;
use tenkacloud_ui::session::Token;

use crate::app::TEXTS;
use crate::config::Config;
use crate::model::Leaderboard;
use crate::played::Played;
use crate::state::{Portal, Session};

pub struct Screen {
    pub t: T,
    pub portal: Portal,
}

/// Gives `test` everything a screen needs. `view` is added to what the server says about a team.
pub fn screen(view: Value, test: impl FnOnce(Screen)) {
    Owner::new().with(|| {
        let t = T::provide(&TEXTS);
        t.speak(Locale::Ja);
        Router::at("/");
        let portal = Portal::provide(Config {
            local_organizer: None,
            local_play: true,
            in_page: false,
            browser_catalog: false,
            base: "http://127.0.0.1:4320/api".into(),
            has_aws: true,
            organizations: false,
            keys: true,
            practice_minutes: None,
        });
        portal.session.set(Some(Session {
            token: Token::Key("t".into()),
            team_id: "a".into(),
            team_name: "Team A".into(),
            named: true,
            event_id: "e1".into(),
            expires_at: i64::MAX,
        }));
        let mut whole = json!({
            "team": { "teamName": "Team A", "teamNameSetByCompetitor": true, "teamId": "a" },
            "totalScore": 0,
            "problems": [],
        });
        let added = view.as_object().expect("an object").clone();
        whole.as_object_mut().expect("an object").extend(added);
        let whole = serde_json::from_value(whole).expect("a view of a team");
        portal.view.set(Some(whole));
        test(Screen { t, portal });
    });
}

/// A problem that is there, with what the test adds.
pub fn problem(id: &str, added: Value) -> Value {
    let mut problem = json!({
        "jobId": format!("job-{id}"), "problemId": id, "status": "COMPLETE",
        "stackOutputs": {}, "expiresAt": 0, "score": 0,
        "deployLog": { "cursor": "0", "entries": [] },
    });
    let added = added.as_object().expect("an object").clone();
    problem.as_object_mut().expect("an object").extend(added);
    problem
}

/// The screen of one problem.
pub fn played(problem: Value, test: impl FnOnce(Screen)) {
    screen(json!({ "problems": [problem] }), |shown| {
        let view = shown.portal.view.get_untracked();
        let problem = view.and_then(|mut view| view.problems.pop());
        let problem = problem.expect("the problem");
        Played::provide(shown.portal, problem);
        test(shown);
    });
}

pub fn board(added: Value) -> Leaderboard {
    let rank = |rank: u64, id: &str, mine: bool| {
        json!({
            "rank": rank, "teamId": id, "teamName": format!("Team {id}"), "score": 99.5 / rank as f64,
            "completedProblems": 1, "totalProblems": 2, "isMyTeam": mine,
        })
    };
    let mut board =
        json!({ "eventId": "e1", "entries": [rank(1, "b", false), rank(2, "a", true)] });
    let added = added.as_object().expect("an object").clone();
    board.as_object_mut().expect("an object").extend(added);
    serde_json::from_value(board).expect("a leaderboard")
}
