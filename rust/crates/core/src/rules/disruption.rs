//! Due dates for every execution of one disruption.
use crate::disruptions::Timing;
pub(crate) const MINUTE_MS: i64 = 60_000;

pub(crate) struct Fires {
    pub due_at: i64,
    pub interval: i64,
    pub count: i64,
}

pub(crate) fn fires(
    timing: Timing,
    after_minutes: Option<i64>,
    interval_minutes: Option<i64>,
    max_fires: Option<i64>,
    now: i64,
    trigger_due_at: Option<i64>,
) -> Fires {
    let recurring = timing == Timing::Recurring;
    let interval = if recurring {
        interval_minutes.unwrap_or(1) * MINUTE_MS
    } else {
        0
    };
    let count = if recurring { max_fires.unwrap_or(1) } else { 1 };
    let due_at = trigger_due_at.unwrap_or_else(|| match timing {
        Timing::Scheduled => now + after_minutes.unwrap_or(1) * MINUTE_MS,
        Timing::Immediate | Timing::Recurring => now + interval,
    });

    Fires {
        due_at,
        interval,
        count,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_recurring_fire_waits_an_interval_unless_triggered() {
        let recurring = |trigger| fires(Timing::Recurring, None, Some(2), Some(3), 20, trigger);
        let plan = recurring(None);
        assert_eq!(
            (plan.due_at, plan.interval, plan.count),
            (120020, 120000, 3)
        );
        assert_eq!(recurring(Some(42)).due_at, 42);
        assert_eq!(
            fires(Timing::Scheduled, Some(3), None, None, 20, None).due_at,
            180020
        );
    }
}
