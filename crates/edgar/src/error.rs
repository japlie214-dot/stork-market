use std::fmt;

/// What went wrong. The first eight are the protocol's kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    NotFound,
    NoData,
    RateLimited,
    Network,
    BadRequest,
    Parse,
    /// SEC wants a contact name and e-mail: only the user can give it.
    Identity,
    Internal,
    /// The service cannot be started, or stopped while answering.
    Unavailable,
    Timeout,
}

impl ErrorKind {
    pub(crate) fn from_wire(kind: &str) -> ErrorKind {
        match kind {
            "not_found" => Self::NotFound,
            "no_data" => Self::NoData,
            "rate_limited" => Self::RateLimited,
            "network" => Self::Network,
            "bad_request" => Self::BadRequest,
            "parse" => Self::Parse,
            "identity" => Self::Identity,
            _ => Self::Internal,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    /// The service's own words, in English.
    pub message: String,
    /// Seconds to wait, when SEC said so.
    pub retry_after: Option<u64>,
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Error { kind, message: message.into(), retry_after: None }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T, E = Error> = std::result::Result<T, E>;
