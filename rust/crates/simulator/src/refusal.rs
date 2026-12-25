//! What a simulated service answers instead of a result.

use tenkacloud_core::error::Fault;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
    /// Only for the terminal of whoever runs the Simulator.
    pub cause: Option<String>,
}

pub(crate) type Answer<T> = Result<T, Refusal>;

impl Refusal {
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            cause: None,
        }
    }
}

impl From<Fault> for Refusal {
    fn from(fault: Fault) -> Self {
        Self {
            cause: Some(fault.to_string()),
            ..Self::new(500, "InternalFailure", "The Simulator could not do this.")
        }
    }
}

impl From<serde_json::Error> for Refusal {
    fn from(error: serde_json::Error) -> Self {
        Fault::from(error).into()
    }
}

/// `return Err(...)` with the code of the service and format arguments.
macro_rules! refuse {
    ($status:expr, $code:expr, $($message:tt)+) => {
        return Err($crate::refusal::Refusal::new($status, $code, format!($($message)+)))
    };
}
pub(crate) use refuse;
