//! Only one process at a time does an organization's unfinished work. The database's own clock
//! decides, and a commit under a lost lease is refused.

use std::rc::Rc;

use tenkacloud_core::db::text;
use tenkacloud_core::error::Result;
use tenkacloud_core::params;

use crate::remote::{HOST_SCHEMA, Remote, Statement};
use crate::replica::Replica;

/// How long a lease outlives its last renewal.
const LEASE_SECONDS: i64 = 30;

/// The organizations whose work wants to be looked at now and that nobody looks after, the longest
/// waiting first.
pub async fn waiting(remote: &dyn Remote, limit: i64) -> Result<Vec<String>> {
    let waiting = Statement::new(
        "SELECT id FROM tenkacloud_organizations
         WHERE due<=unixepoch() AND held_until<=unixepoch() ORDER BY due LIMIT ?",
        params![limit],
    );
    let answer = remote.batch(vec![waiting]).await?;
    let rows = answer.iter().flatten();
    rows.map(|row| text(row, 0).map(str::to_owned)).collect()
}

/// The right to do one organization's unfinished work.
pub struct Lease {
    pub(crate) holder: Rc<str>,
}

impl Lease {
    /// `holder` names this attempt and nothing else. Nothing while somebody else has the lease.
    pub async fn acquire(replica: &Replica, holder: &str) -> Result<Option<Self>> {
        let lease = Self {
            holder: holder.into(),
        };
        Ok(lease.renew(replica).await?.then_some(lease))
    }

    /// Whether the lease is still, or again, this one.
    pub async fn renew(&self, replica: &Replica) -> Result<bool> {
        let renew = Statement::new(
            "UPDATE tenkacloud_organizations SET holder=?, held_until=unixepoch()+?
             WHERE id=? AND (holder=? OR held_until<=unixepoch()) AND schema=? RETURNING generation",
            params![
                &*self.holder,
                LEASE_SECONDS,
                replica.organization(),
                &*self.holder,
                HOST_SCHEMA
            ],
        );
        let answer = replica.remote().batch(vec![renew]).await?;
        Ok(answer.iter().flatten().next().is_some())
    }

    /// Hands the lease back. The next look is `due`, in Unix milliseconds, or whenever somebody writes:
    /// `due` was computed on what this process knew, so anything newer wants a look at once.
    pub async fn release(&self, replica: &Replica, due: Option<i64>) -> Result<()> {
        let due = due.map_or(i64::MAX, |due| due.div_euclid(1000));
        let release = Statement::new(
            "UPDATE tenkacloud_organizations
             SET holder='', held_until=0, due=CASE WHEN generation=? THEN ? ELSE 0 END
             WHERE id=? AND holder=?",
            params![
                replica.generation(),
                due,
                replica.organization(),
                &*self.holder
            ],
        );
        replica.remote().batch(vec![release]).await?;
        Ok(())
    }
}
