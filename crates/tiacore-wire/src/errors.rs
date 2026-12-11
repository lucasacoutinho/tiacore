use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TiaError {
    Invalid(String),
    Io { message: String },
    Untrusted(String),
    Failed { message: String, silent: bool },
}

impl fmt::Display for TiaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Invalid(message)
            | Self::Io { message }
            | Self::Untrusted(message)
            | Self::Failed { message, .. } => message,
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for TiaError {}
