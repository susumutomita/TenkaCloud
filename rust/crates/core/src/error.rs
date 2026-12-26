//! Refusals the HTTP adapter may show, kept apart from failures it must not describe.

use std::fmt;

/// A refusal with a public status, kind and message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostError {
    pub status: u16,
    pub message: String,
    pub kind: String,
}

/// Which role could not be assumed for a participant's AWS access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssumeRoleStage {
    Competitor,
    ParticipantViewer,
}

impl AssumeRoleStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Competitor => "competitor",
            Self::ParticipantViewer => "participant_viewer",
        }
    }
}

/// Why a container editor request failed; the domain turns this into a public refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkbenchFailure {
    NotSupported,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Safe to show to the caller.
    Host(HostError),
    AssumeRole(AssumeRoleStage),
    Workbench(WorkbenchFailure),
    /// Shown only on the host terminal, or as an organizer's job error.
    Internal(String),
}

pub type Result<T, E = Fault> = std::result::Result<T, E>;

pub const ASSUME_ROLE_MESSAGE: &str =
    "AWS access could not be issued. Ask the organizer to check the role trust.";

impl Fault {
    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }
    pub fn host_error(&self) -> Option<&HostError> {
        match self {
            Self::Host(error) => Some(error),
            _ => None,
        }
    }
    pub fn kind(&self) -> &str {
        match self {
            Self::Host(error) => &error.kind,
            Self::AssumeRole(_) => "assume_role_failed",
            _ => "internal_error",
        }
    }
    pub fn status(&self) -> u16 {
        match self {
            Self::Host(error) => error.status,
            _ => 500,
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(error) => formatter.write_str(&error.message),
            Self::AssumeRole(_) => formatter.write_str(ASSUME_ROLE_MESSAGE),
            Self::Workbench(WorkbenchFailure::NotSupported) => {
                formatter.write_str("The container does not expose a workbench.")
            }
            Self::Workbench(WorkbenchFailure::Unavailable) => {
                formatter.write_str("The container workbench is unavailable.")
            }
            Self::Internal(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for Fault {}

impl From<serde_json::Error> for Fault {
    fn from(error: serde_json::Error) -> Self {
        Self::Internal(error.to_string())
    }
}

/// A refusal of the default kind.
pub fn refuse(status: u16, message: impl Into<String>) -> Fault {
    refuse_as(status, message, "request_failed")
}

pub fn refuse_as(status: u16, message: impl Into<String>, kind: impl Into<String>) -> Fault {
    Fault::Host(HostError {
        status,
        message: message.into(),
        kind: kind.into(),
    })
}

/// `return Err(refuse(...))` with format arguments.
#[macro_export]
macro_rules! bail {
    ($status:expr, $kind:literal => $($message:tt)+) => {
        return Err($crate::error::refuse_as($status, format!($($message)+), $kind))
    };
    ($status:expr, $($message:tt)+) => {
        return Err($crate::error::refuse($status, format!($($message)+)))
    };
}

/// `return Err(Fault::Internal(...))` with format arguments.
#[macro_export]
macro_rules! fail {
    ($($message:tt)+) => {
        return Err($crate::error::Fault::Internal(format!($($message)+)))
    };
}
