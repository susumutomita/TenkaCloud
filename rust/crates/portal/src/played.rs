//! The problem whose screen is open.

use leptos::prelude::*;

use crate::model::Problem;
use crate::state::Portal;

/// The screen stays as it is while the state behind it is renewed, so nobody loses what they
/// were typing. Every part of it therefore follows only what it shows.
#[derive(Clone, Copy)]
pub struct Played {
    pub portal: Portal,
    pub id: StoredValue<String>,
    pub job: StoredValue<String>,
    problem: Memo<Problem>,
    /// Somebody has an answer ready to hand in.
    pub answers: RwSignal<bool>,
}

impl Played {
    pub fn provide(portal: Portal, first: Problem) -> Self {
        let id = StoredValue::new(first.problem_id.clone());
        let job = StoredValue::new(first.job_id.clone());
        let problem = Memo::new(move |before: Option<&Problem>| {
            // A problem that vanished stays until the screen itself is left.
            let before = before.unwrap_or(&first);
            let found = portal.problem(&before.job_id);
            found.unwrap_or_else(|| before.clone())
        });
        let played = Self {
            portal,
            id,
            job,
            problem,
            answers: RwSignal::new(false),
        };
        provide_context(played);
        played
    }

    /// A run of one's own, and not an event.
    pub fn is_own(self) -> bool {
        let own = |view: &Option<crate::model::TeamView>| {
            view.as_ref().is_some_and(|view| view.local_play)
        };
        self.portal.view.with_untracked(own)
    }

    pub fn part<T: PartialEq + Send + Sync + 'static>(
        self,
        part: impl Fn(&Problem) -> T + Send + Sync + 'static,
    ) -> Memo<T> {
        Memo::new(move |_| self.problem.with(&part))
    }
}

pub fn use_played() -> Played {
    expect_context()
}
