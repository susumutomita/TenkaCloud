//! A shared database that behaves like a remote one, for the tests of this crate and its users.
#![allow(dead_code, reason = "each test binary uses a part of this module")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use tenkacloud_core::db::{Row, SqlDatabase};
use tenkacloud_core::error::Result;
use tenkacloud_replica::{Remote, RemoteFault, Statement, create_organization};
use tenkacloud_sqlite::LocalDatabase;
use tokio::task::yield_now;

/// The shared database. Every batch takes a while, and the next one can lose its answer.
pub struct Shared {
    pub database: LocalDatabase,
    pub batches: Cell<usize>,
    pub lose: RefCell<Vec<Lost>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Lost {
    Request,
    Answer,
    /// The answer, and others commit this often before anything else arrives.
    Overtaken(usize),
}

#[async_trait(?Send)]
impl Remote for Shared {
    async fn batch(&self, statements: Vec<Statement>) -> Result<Vec<Vec<Row>>, RemoteFault> {
        yield_now().await;
        self.batches.set(self.batches.get() + 1);
        let writes = statements.iter().any(|each| each.sql.starts_with("UPDATE"));
        let lost = if writes {
            self.lose.borrow_mut().pop()
        } else {
            None
        };
        if lost == Some(Lost::Request) {
            return Err(RemoteFault::Unknown("lost".into()));
        }
        let refused = |error: &dyn std::fmt::Display| RemoteFault::Refused(error.to_string());
        self.database
            .exec("BEGIN")
            .map_err(|error| refused(&error))?;
        let answers = statements
            .iter()
            .map(|each| self.database.query(&each.sql, &each.values))
            .collect::<Result<Vec<_>>>();
        let end = if answers.is_ok() {
            "COMMIT"
        } else {
            "ROLLBACK"
        };
        self.database.exec(end).map_err(|error| refused(&error))?;
        yield_now().await;
        if let Some(Lost::Overtaken(times)) = lost {
            for _ in 0..times {
                let commit = "UPDATE tenkacloud_organizations
                              SET generation=generation+1, writers=substr('other '||writers,1,2176)";
                self.database
                    .exec(commit)
                    .map_err(|error| refused(&error))?;
            }
        }
        if lost.is_some() {
            return Err(RemoteFault::Unknown("lost".into()));
        }
        answers.map_err(|error| refused(&error))
    }
}

impl Shared {
    pub async fn with(organizations: &[&str]) -> Result<Rc<Self>> {
        let shared = Rc::new(Self {
            database: LocalDatabase::memory()?,
            batches: Cell::new(0),
            lose: RefCell::default(),
        });
        for organization in organizations {
            create_organization(&*shared, organization).await?;
        }
        Ok(shared)
    }
}
