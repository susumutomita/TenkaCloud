//! Screens without a browser.

use leptos::prelude::*;
use serde_json::{Value, json};
use tenkacloud_ui::i18n::{Locale, T};
use tenkacloud_ui::router::Router;

use crate::app::TEXTS;
use crate::catalog::Catalog;
use crate::config::Config;
use crate::model::Event;
use crate::state::{Console, Session};

pub struct Screen {
    pub t: T,
    pub console: Console,
}

/// Gives `test` everything a screen needs, on a server that `change` describes.
pub fn screen_of(change: impl FnOnce(&mut Config), test: impl FnOnce(Screen)) {
    let mut config = Config {
        in_page: false,
        base: "http://127.0.0.1:4310/api".into(),
        portal: "http://127.0.0.1:4320".into(),
        region: Some("ap-northeast-1".into()),
        organizations: false,
        keys: true,
        other_clouds: false,
        update_check: false,
        local_play: false,
    };
    change(&mut config);
    Owner::new().with(|| {
        let t = T::provide(&TEXTS);
        t.speak(Locale::Ja);
        Router::at("/events");
        let console = Console::provide(config);
        console.ready.set(true);
        console.session.set(Some(Session::for_tests()));
        test(Screen { t, console });
    });
}

pub fn screen(test: impl FnOnce(Screen)) {
    screen_of(|_| (), test);
}

/// `base` with the members of `added`.
pub fn with(mut base: Value, added: Value) -> Value {
    let Value::Object(added) = added else {
        panic!("an object is expected");
    };
    base.as_object_mut().expect("an object").extend(added);
    base
}

/// What the server knows about one problem.
pub fn problem(id: &str, added: Value) -> Value {
    with(
        json!({
            "problemId": id, "name": id, "runtime": "docker",
            "metadata": {
                "id": id, "name": format!("Problem {id}"), "category": "Challenge", "status": "ready",
                "difficulty": 2, "estimatedDuration": "30 min", "shortDescription": "Short.",
                "tags": ["web"], "runtime": { "provider": "docker", "engine": "compose" },
            },
            "content": { "description": "Long.", "learningGoals": ["A goal."] },
        }),
        added,
    )
}

pub fn catalog(items: Vec<Value>) -> Catalog {
    let answer = json!({ "items": items, "limits": { "maxTeams": 40, "maxEventJobs": 100 } });
    serde_json::from_value(answer).expect("a catalog")
}

/// An event of two teams with one problem.
pub fn event(added: Value) -> Event {
    let whole = with(
        json!({
            "eventId": "01HZZZZZZZZZZZZZZZZZZZZZZZ", "name": "Cup", "status": "READY",
            "teamCount": 2, "problemCount": 1, "createdAt": "2026-01-01T00:00:00.000Z",
            "teams": [
                { "teamId": "t1", "internalSlug": "team-1", "displayName": "Red" },
                { "teamId": "t2", "internalSlug": "team-2" },
            ],
            "problems": [{ "problemId": "p1", "defaultRegion": "ap-northeast-1" }],
            "deploymentsByProblem": { "p1": [
                { "jobId": "j1", "teamId": "t1", "status": "COMPLETE" },
                { "jobId": "j2", "teamId": "t2", "status": "COMPLETE" },
            ] },
        }),
        added,
    );
    serde_json::from_value(whole).expect("an event")
}
