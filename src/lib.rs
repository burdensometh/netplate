//! An offline storage engine for directed inventory observations.
pub mod adjacency;
pub mod dictionary;
pub mod encoding;
pub mod evidence;
pub mod portspan;
pub mod reader;

use std::error::Error;
use std::fmt;
use std::io;

pub type Result<T> = std::result::Result<T, NetError>;

#[derive(Debug)]
pub enum NetError {
    Io(io::Error),
    Invalid(String),
    Format { offset: u64, message: String },
    Missing(String),
    Ambiguous(String),
    Limit(String),
    Incomplete(String),
}

impl NetError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    pub fn format(offset: u64, message: impl Into<String>) -> Self {
        Self::Format { offset, message: message.into() }
    }
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Invalid(message) => write!(f, "invalid: {message}"),
            Self::Format { offset, message } => write!(f, "format at byte {offset}: {message}"),
            Self::Missing(message) => write!(f, "missing: {message}"),
            Self::Ambiguous(message) => write!(f, "ambiguous: {message}"),
            Self::Limit(message) => write!(f, "limit: {message}"),
            Self::Incomplete(message) => write!(f, "incomplete: {message}"),
        }
    }
}

impl Error for NetError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for NetError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn check_label(value: &str, field: &str) -> Result<()> {
    if value.is_empty() || value.len() > 1024 || value.chars().any(char::is_control) {
        return Err(NetError::invalid(format!("invalid {field} label")));
    }
    Ok(())
}

