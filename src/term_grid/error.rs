//! term-grid 写操作的错误分类，由 api 层映射为 400 / 404 / 409。

use std::fmt;

#[derive(Debug)]
pub enum TgError {
    BadRequest(String),
    NotFound(String),
    Conflict(String),
    Other(anyhow::Error),
}

impl TgError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::BadRequest(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::Conflict(message.into())
    }
}

impl fmt::Display for TgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest(m) | Self::NotFound(m) | Self::Conflict(m) => f.write_str(m),
            Self::Other(err) => write!(f, "{err:#}"),
        }
    }
}

impl From<anyhow::Error> for TgError {
    fn from(value: anyhow::Error) -> Self {
        Self::Other(value)
    }
}

impl From<std::io::Error> for TgError {
    fn from(value: std::io::Error) -> Self {
        Self::Other(value.into())
    }
}

impl std::error::Error for TgError {}
