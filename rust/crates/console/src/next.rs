//! A single primary action for each step. Views supply facts, including the
//! phase calculated with their clock, and bind the result to a control.
use crate::model::Phase;

pub enum Step {
    Problems {
        available: bool,
        retry: bool,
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
        scheduled: bool,
        failed: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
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
    None,
}

pub fn next(step: Step) -> Action {
    use Action::*;
    use Step::*;
    match step {
        Problems { retry: true, .. } => Retry,
        Problems {
            available: true, ..
        } => Play,
        Problems { .. } => None,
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
        Event { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                    (Phase::Teardown, None),
                    (Phase::Archived, None),
                ] {
                    assert_eq!(
                        next(Event {
                            phase,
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
