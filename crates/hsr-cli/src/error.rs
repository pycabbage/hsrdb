//! Exit code definitions and structured error classification for `hsrdb`.
//!
//! Exit code contract (`01-overview-and-architecture.md` §5.3):
//! - `0`: Success
//! - `1`: General error (CLI arguments, filesystem I/O, invalid state)
//! - `2`: Dispatch / Gateway / CDN network or MD5 verification error
//! - `3`: IL2CPP / Schema derivation or binary decode error
//! - `4`: `TextMap` coverage verification failure (`--strict-coverage`)

use std::fmt;
use std::process::ExitCode;

use hsr_asb::AsbError;
use hsr_designdata::DecodeError;
use hsr_dispatch::DispatchError;
use hsr_extractor::ExtractError;
use hsr_il2cpp::Il2CppError;
use hsr_schema::SchemaError;

/// Semantic process exit codes matching `01-overview-and-architecture.md` §5.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCodeKind {
    /// Completed successfully (`0`).
    Success = 0,
    /// General I/O, argument validation, or unexpected state error (`1`).
    General = 1,
    /// Dispatch / Gateway / CDN transport, offline cache absence, or MD5 error (`2`).
    Dispatch = 2,
    /// IL2CPP metadata decryption, schema/path derivation, ASB, or binary decode error (`3`).
    SchemaOrDecode = 3,
    /// Strict 100.00% `TextMap` coverage check failed (`4`).
    IncompleteCoverage = 4,
}

impl ExitCodeKind {
    /// Returns the raw POSIX/Windows numeric exit code.
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// Converts into [`std::process::ExitCode`].
    pub fn to_exit_code(self) -> ExitCode {
        ExitCode::from(self as u8)
    }
}

impl From<ExitCodeKind> for ExitCode {
    fn from(kind: ExitCodeKind) -> Self {
        kind.to_exit_code()
    }
}

/// CLI-level error carrying an [`anyhow::Error`] context chain and its exact [`ExitCodeKind`].
#[derive(Debug)]
pub struct CliError {
    /// Exit code to return from `main`.
    pub exit_code: ExitCodeKind,
    /// Rich error chain for diagnostic logging.
    pub error: anyhow::Error,
}

impl CliError {
    /// Creates a new [`CliError`] with an explicit exit code and message.
    #[must_use]
    pub fn new(exit_code: ExitCodeKind, error: anyhow::Error) -> Self {
        Self { exit_code, error }
    }

    /// Creates a general error (exit code `1`).
    #[must_use]
    pub fn general(msg: impl Into<String>) -> Self {
        Self::new(ExitCodeKind::General, anyhow::anyhow!(msg.into()))
    }

    /// Wraps a [`DispatchError`] as exit code `2`.
    #[must_use]
    pub fn from_dispatch(err: DispatchError, context: impl Into<String>) -> Self {
        Self::new(
            ExitCodeKind::Dispatch,
            anyhow::Error::new(err).context(context.into()),
        )
    }

    /// Wraps an [`Il2CppError`] as exit code `3`.
    #[must_use]
    pub fn from_il2cpp(err: Il2CppError, context: impl Into<String>) -> Self {
        Self::new(
            ExitCodeKind::SchemaOrDecode,
            anyhow::Error::new(err).context(context.into()),
        )
    }

    /// Wraps a [`SchemaError`] as exit code `3`.
    #[must_use]
    pub fn from_schema(err: SchemaError, context: impl Into<String>) -> Self {
        Self::new(
            ExitCodeKind::SchemaOrDecode,
            anyhow::Error::new(err).context(context.into()),
        )
    }

    /// Wraps a [`DecodeError`] as exit code `3`.
    #[must_use]
    pub fn from_decode(err: DecodeError, context: impl Into<String>) -> Self {
        Self::new(
            ExitCodeKind::SchemaOrDecode,
            anyhow::Error::new(err).context(context.into()),
        )
    }

    /// Wraps an [`AsbError`] as exit code `3`.
    #[must_use]
    pub fn from_asb(err: AsbError, context: impl Into<String>) -> Self {
        Self::new(
            ExitCodeKind::SchemaOrDecode,
            anyhow::Error::new(err).context(context.into()),
        )
    }

    /// Classifies and wraps an [`ExtractError`] (`4` for `IncompleteCoverage`, `3` for
    /// `Decode`/`Asb`, `1` for I/O/arg/state errors).
    #[must_use]
    pub fn from_extract(err: ExtractError, context: impl Into<String>) -> Self {
        let code = classify_extract_error(&err);
        Self::new(code, anyhow::Error::new(err).context(context.into()))
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#}", self.error)
    }
}

/// Maps an [`ExtractError`] to its exact CLI exit code (`01` §5.3).
#[must_use]
pub const fn classify_extract_error(err: &ExtractError) -> ExitCodeKind {
    match err {
        ExtractError::IncompleteCoverage { .. } => ExitCodeKind::IncompleteCoverage,
        ExtractError::Decode(_) | ExtractError::Asb(_) => ExitCodeKind::SchemaOrDecode,
        ExtractError::Io { .. }
        | ExtractError::Text(_)
        | ExtractError::Json(_)
        | ExtractError::InvalidPath(_)
        | ExtractError::UnknownCategory(_)
        | ExtractError::MissingTable(_)
        | ExtractError::InvalidState(_) => ExitCodeKind::General,
    }
}
