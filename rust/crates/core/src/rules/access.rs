//! Limits on outstanding terminal tickets and registered connections.
use crate::{bail, error::Result, model::Job};

const MAX_TICKETS: usize = 1024;
const MAX_TICKETS_PER_JOB: usize = 8;

pub(crate) fn ticket(own: usize, total: usize) -> Result<()> {
    if own >= MAX_TICKETS_PER_JOB || total >= MAX_TICKETS {
        bail!(429, "Too many pending terminal tickets.");
    }
    Ok(())
}

pub(crate) fn can_register(known: bool, count: i64, limit: i64) -> bool {
    known || count < limit
}

pub(crate) fn same_workbench(initial: &Job, current: &Job) -> Result<()> {
    if current.job_id != initial.job_id || !current.same_generation(initial) {
        bail!(409, "not_ready" => "This environment changed. Reopen the workbench.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_new_ticket_needs_room_in_both_quotas() {
        assert_eq!(ticket(7, 1023), Ok(()));
        assert!(ticket(7, 1024).is_err());
        assert!(ticket(8, 8).is_err());
    }
}
