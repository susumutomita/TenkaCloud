//! SQLite for the rules: a file is the local host's durable state, a database in memory only a copy
//! of a cloud host's.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::{Assign, ValueRef};
use rusqlite::{Connection, OpenFlags};
use tenkacloud_core::db::{Row, SqlDatabase, SqlValue};
use tenkacloud_core::error::{Fault, Result};

pub struct LocalDatabase {
    connection: RefCell<Option<Connection>>,
}

/// The rows a database wrote since they were last taken: their table and rowid, in order. SQLite
/// does not report what `REPLACE` or a `DELETE` without `WHERE` removes.
#[derive(Clone, Default)]
pub struct Touched(Arc<Mutex<BTreeSet<(String, i64)>>>);

impl Touched {
    pub fn take(&self) -> BTreeSet<(String, i64)> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
    fn add(&self, table: &str, rowid: i64) {
        let mut rows = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        rows.insert((table.to_owned(), rowid));
    }
}

struct Parameter<'a>(&'a SqlValue);

impl rusqlite::ToSql for Parameter<'_> {
    fn to_sql(&self, target: Assign<'_>) -> rusqlite::Result<()> {
        match self.0 {
            SqlValue::Null => target.assign_null(),
            SqlValue::Integer(value) => target.assign_int(*value),
            SqlValue::Text(value) => target.assign_transient_text(value),
        }
    }
}

fn fault(error: &rusqlite::Error) -> Fault {
    Fault::internal(format!("SQLite: {error}"))
}

impl LocalDatabase {
    pub fn open(path: &Path) -> Result<Self> {
        Self::adopt(Connection::open(path))
    }
    /// Neither creates nor changes the file.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        Self::adopt(Connection::open_with_flags(path, flags))
    }
    pub fn memory() -> Result<Self> {
        Self::adopt(Connection::open_in_memory())
    }
    /// Reports every row written from now on.
    pub fn watch(&self) -> Result<Touched> {
        let touched = Touched::default();
        let seen = touched.clone();
        let mut connection = self.connection.borrow_mut();
        let connection = connection
            .as_mut()
            .ok_or_else(|| Fault::internal("SQLite: database is closed"))?;
        let hook = move |_, _: &str, table: &str, rowid| seen.add(table, rowid);
        let hooked = connection.update_hook(Some(hook));
        hooked.map_err(|error| fault(&error))?;
        // A table that is emptied at once tells the hook nothing. This answer does not forbid to
        // delete: SQLite then deletes row by row. No table can be dropped any more.
        let singly = |asked: AuthContext<'_>| match asked.action {
            AuthAction::Delete { .. } => Authorization::Ignore,
            _ => Authorization::Allow,
        };
        let singled = connection.authorizer(Some(singly));
        singled.map_err(|error| fault(&error))?;
        Ok(touched)
    }
    fn adopt(connection: rusqlite::Result<Connection>) -> Result<Self> {
        let connection = connection.map_err(|error| fault(&error))?;
        connection.set_prepared_statement_cache_capacity(128);
        Ok(Self {
            connection: RefCell::new(Some(connection)),
        })
    }
    fn with<T>(&self, work: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let connection = self.connection.borrow();
        let connection = connection
            .as_ref()
            .ok_or_else(|| Fault::internal("SQLite: database is closed"))?;
        work(connection).map_err(|error| fault(&error))
    }
}

impl SqlDatabase for LocalDatabase {
    fn exec(&self, sql: &str) -> Result<()> {
        self.with(|connection| connection.execute_batch(sql))
    }

    fn query(&self, sql: &str, values: &[SqlValue]) -> Result<Vec<Row>> {
        self.with(|connection| {
            let mut statement = connection.prepare_cached(sql)?;
            let columns = statement.column_count();
            let mut rows =
                statement.query(rusqlite::params_from_iter(values.iter().map(Parameter)))?;
            let mut result = Vec::new();
            while let Some(row) = rows.next()? {
                let mut entry = Vec::with_capacity(columns);
                for index in 0..columns {
                    entry.push(match row.get_ref(index)? {
                        ValueRef::Null => SqlValue::Null,
                        ValueRef::Integer(value) => SqlValue::Integer(value),
                        // Rows can be large, and checking them is much faster than repairing.
                        ValueRef::Text(value) => SqlValue::Text(match str::from_utf8(value) {
                            Ok(text) => text.to_owned(),
                            Err(_) => String::from_utf8_lossy(value).into_owned(),
                        }),
                        ValueRef::Real(_) | ValueRef::Blob(_) => {
                            return Err(rusqlite::Error::InvalidColumnType(
                                index,
                                String::new(),
                                row.get_ref(index)?.data_type(),
                            ));
                        }
                    });
                }
                result.push(entry);
            }
            Ok(result)
        })
    }

    fn close(&self) -> Result<()> {
        let Some(connection) = self.connection.borrow_mut().take() else {
            return Ok(());
        };
        connection.close().map_err(|(_, error)| fault(&error))
    }
}
