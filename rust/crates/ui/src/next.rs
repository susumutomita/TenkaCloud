//! A single primary action for each step. Views supply facts, including the
//! phase calculated with their clock, and bind the result to a control.
/// What an event is at a moment: one that is ready runs from its start to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Draft,
    Deploying,
    Ready,
    Running,
    Ended,
    Teardown,
    Archived,
}

impl Phase {
    pub fn is_over(self) -> bool {
        matches!(self, Self::Ended | Self::Teardown | Self::Archived)
    }
}

/// How far the removal of the environments has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Teardown {
    InProgress,
    Complete,
    Incomplete,
}

impl Teardown {
    pub fn name(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Complete => "complete",
            Self::Incomplete => "incomplete",
        }
    }
}

pub enum Step {
    Problem {
        /// Its account at a cloud can be entered.
        access: bool,
        /// It is played on a page of its own.
        page: bool,
        stopped: bool,
    },
    Problems {
        available: bool,
        retry: bool,
    },
    LocalPlay {
        phase: Option<tenkacloud_core::PlayPhase>,
        available: bool,
    },
    Form {
        needs_account: bool,
    },
    Created {
        needs_confirmation: bool,
        invited: bool,
        needs_copy: bool,
    },
    Event {
        phase: Phase,
        teardown: Option<Teardown>,
        scheduled: bool,
        failed: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    OpenAccess,
    OpenPage,
    StartProblem,
    OpenActivity,
    Play,
    Retry,
    Connect,
    Create,
    Prepare,
    Invite,
    Copy,
    Return,
    Wait,
    Start,
    Watch,
    Clean,
    RetryCleanup,
    Cleaning,
    Removed,
    InspectRemaining,
    Unconfirmed,
    None,
}

pub fn next(step: Step) -> Action {
    use Action::*;
    use Step::*;
    match step {
        Problem { stopped: true, .. } => StartProblem,
        Problem { page: true, .. } => OpenPage,
        Problem { access: true, .. } => OpenAccess,
        Problem { .. } => OpenActivity,
        Problems { retry: true, .. } => Retry,
        Problems {
            available: true, ..
        } => Play,
        Problems { .. } => None,
        LocalPlay {
            phase:
                Some(tenkacloud_core::PlayPhase::Preparing | tenkacloud_core::PlayPhase::Cleaning),
            ..
        } => Wait,
        LocalPlay {
            phase: Some(tenkacloud_core::PlayPhase::Playing),
            ..
        } => OpenActivity,
        LocalPlay {
            phase: Some(tenkacloud_core::PlayPhase::Interrupted),
            ..
        } => Connect,
        LocalPlay {
            phase: Some(tenkacloud_core::PlayPhase::CleanupFailed),
            ..
        } => Clean,
        LocalPlay {
            phase: Some(tenkacloud_core::PlayPhase::Failed),
            available: true,
        } => Retry,
        LocalPlay {
            available: true, ..
        } => Play,
        LocalPlay { .. } => None,
        Form {
            needs_account: true,
        } => Connect,
        Form { .. } => Create,
        Created {
            needs_confirmation: true,
            ..
        } => Prepare,
        Created { invited: false, .. } => Invite,
        Created {
            needs_copy: true, ..
        } => Copy,
        Created { .. } => Return,
        Event {
            phase: Phase::Draft,
            ..
        } => Prepare,
        Event {
            phase: Phase::Deploying,
            failed: true,
            ..
        } => Retry,
        Event {
            phase: Phase::Deploying,
            ..
        } => Wait,
        Event {
            phase: Phase::Ready,
            scheduled: false,
            ..
        } => Start,
        Event {
            phase: Phase::Running,
            ..
        } => Watch,
        Event {
            phase: Phase::Ended,
            ..
        } => Clean,
        Event {
            phase: Phase::Teardown | Phase::Archived,
            teardown: Some(Teardown::Complete),
            ..
        } => Removed,
        Event {
            phase: Phase::Teardown,
            teardown: Some(Teardown::InProgress),
            ..
        } => Cleaning,
        Event {
            phase: Phase::Teardown,
            teardown: Some(Teardown::Incomplete),
            ..
        } => RetryCleanup,
        Event {
            phase: Phase::Archived,
            teardown: Some(Teardown::Incomplete),
            ..
        } => InspectRemaining,
        Event {
            phase: Phase::Teardown | Phase::Archived,
            ..
        } => Unconfirmed,
        Event { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_problem_has_one_destination() {
        use Action::*;
        for (mask, expected) in [
            OpenActivity,
            OpenAccess,
            OpenPage,
            OpenPage,
            StartProblem,
            StartProblem,
            StartProblem,
            StartProblem,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                next(Step::Problem {
                    access: mask & 1 != 0,
                    page: mask & 2 != 0,
                    stopped: mask & 4 != 0
                }),
                expected
            );
        }
    }
    #[test]
    fn one_primary_action_per_state() {
        use Action::*;
        use Step::*;
        for a in [false, true] {
            assert_eq!(
                next(Form { needs_account: a }),
                if a { Connect } else { Create }
            );
            for b in [false, true] {
                assert_eq!(
                    next(Problems {
                        available: a,
                        retry: b
                    }),
                    if b {
                        Retry
                    } else if a {
                        Play
                    } else {
                        None
                    }
                );
                for c in [false, true] {
                    assert_eq!(
                        next(Created {
                            needs_confirmation: a,
                            invited: b,
                            needs_copy: c
                        }),
                        if a {
                            Prepare
                        } else if !b {
                            Invite
                        } else if c {
                            Copy
                        } else {
                            Return
                        }
                    );
                }
                for (phase, action) in [
                    (Phase::Draft, Prepare),
                    (Phase::Deploying, if b { Retry } else { Wait }),
                    (Phase::Ready, if a { None } else { Start }),
                    (Phase::Running, Watch),
                    (Phase::Ended, Clean),
                    (Phase::Teardown, Unconfirmed),
                    (Phase::Archived, Unconfirmed),
                ] {
                    assert_eq!(
                        next(Event {
                            phase,
                            teardown: Option::None,
                            scheduled: a,
                            failed: b
                        }),
                        action
                    );
                }
            }
        }
    }
}
