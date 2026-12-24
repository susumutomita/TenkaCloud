//! The synchronous SQL boundary. Local hosting uses bundled SQLite; a cloud profile hydrates and
//! flushes the same schema, so no rule depends on a driver.

use crate::error::{Fault, Result};

#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    Null,
    Integer(i64),
    Text(String),
}

impl From<&str> for SqlValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}
impl From<&String> for SqlValue {
    fn from(value: &String) -> Self {
        Self::Text(value.clone())
    }
}
impl From<String> for SqlValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}
impl From<i64> for SqlValue {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}
impl From<bool> for SqlValue {
    fn from(value: bool) -> Self {
        Self::Integer(i64::from(value))
    }
}

pub type Row = Vec<SqlValue>;

pub trait SqlDatabase {
    /// Runs one or more statements without parameters.
    fn exec(&self, sql: &str) -> Result<()>;
    /// Runs one statement and returns every row it produced.
    fn query(&self, sql: &str, values: &[SqlValue]) -> Result<Vec<Row>>;
    fn close(&self) -> Result<()>;
}

pub fn text(row: &Row, index: usize) -> Result<&str> {
    match row.get(index) {
        Some(SqlValue::Text(value)) => Ok(value),
        _ => Err(Fault::internal("Expected a text column.")),
    }
}

pub fn integer(row: &Row, index: usize) -> Result<i64> {
    match row.get(index) {
        Some(SqlValue::Integer(value)) => Ok(*value),
        _ => Err(Fault::internal("Expected an integer column.")),
    }
}

/// `sql!["a", 1_i64]` builds the parameter list of a statement.
#[macro_export]
macro_rules! params {
    ($($value:expr),* $(,)?) => { &[$($crate::db::SqlValue::from($value)),*][..] };
}
