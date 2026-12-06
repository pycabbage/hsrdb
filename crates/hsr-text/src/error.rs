//! Error types for `hsr-text`.

use thiserror::Error;

/// Errors returned by `hsr-text` parsing and lookup helpers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TextError {
    /// An unrecognized language code was provided.
    #[error("unknown language code: {0:?}")]
    UnknownLanguage(String),

    /// An unrecognized numeric `LanguageType` ID was provided (expected `1..=13`).
    #[error("unknown language type id: {0} (expected 1..=13)")]
    UnknownLanguageTypeId(u32),

    /// An unrecognized parameter format specifier was encountered.
    #[error("unknown parameter format specifier: {0:?}")]
    UnknownParamFormat(String),
}
