//! Error types for `hsr-schema`.

use hsr_il2cpp::Il2CppError;
use std::path::PathBuf;
use thiserror::Error;

/// Errors returned during runtime schema derivation or `HSRS`/`HSRP` cache I/O.
#[derive(Debug, Error)]
pub enum SchemaError {
    /// Underlying IL2CPP metadata or PE slice reading error.
    #[error("IL2CPP error: {0}")]
    Il2Cpp(#[from] Il2CppError),

    /// Filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path associated with the failed I/O operation.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Structural bootstrap failed to locate a required serializer primitive or anchor.
    #[error("schema bootstrap failed for {anchor}: {detail}")]
    BootstrapFailed {
        /// Logical name of the missing anchor or primitive.
        anchor: &'static str,
        /// Diagnostic details.
        detail: String,
    },

    /// Malformed, corrupt, or incompatible `HSRS`/`HSRP` cache payload.
    #[error("invalid cache format: {0}")]
    InvalidCache(String),

    /// Zstd compression or decompression failed.
    #[error("zstd codec error: {0}")]
    Compression(String),

    /// Derived schema failed internal consistency validation.
    #[error("schema validation failed: {0}")]
    ValidationFailed(String),
}
