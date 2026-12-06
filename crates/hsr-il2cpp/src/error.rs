//! Error types for `hsr-il2cpp`.

use std::path::PathBuf;
use thiserror::Error;

/// Errors returned during PE parsing, dynamic anchor discovery, and IL2CPP metadata decoding.
#[derive(Debug, Error)]
pub enum Il2CppError {
    /// Underlying filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path associated with the failed I/O operation.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Required game file is missing under `--game-dir`.
    #[error("missing required game file: {0}")]
    MissingFile(PathBuf),

    /// Malformed or unsupported PE64/COFF binary.
    #[error("invalid PE64 image: {0}")]
    InvalidPe(String),

    /// Requested RVA is not mapped to any file-backed section.
    #[error("unmapped RVA 0x{0:x}")]
    UnmappedRva(u64),

    /// Requested byte slice falls out of bounds.
    #[error("out-of-bounds read at offset 0x{offset:x} (len {len}, limit 0x{limit:x})")]
    OutOfBounds {
        /// Byte offset attempted.
        offset: usize,
        /// Byte length attempted.
        len: usize,
        /// Available buffer/file limit.
        limit: usize,
    },

    /// A required structural anchor could not be uniquely located in `GameAssembly.dll`.
    #[error("structural anchor discovery failed for {anchor}: {detail}")]
    AnchorNotFound {
        /// Name of the logical anchor/function being located.
        anchor: &'static str,
        /// Diagnostic detail explaining what failed.
        detail: String,
    },

    /// Symbolic/concrete micro-evaluation failed to recover a build-specific parameter or formula.
    #[error("micro-evaluation failed for {target}: {detail}")]
    MicroEvalFailed {
        /// Target parameter or table decoder name.
        target: &'static str,
        /// Diagnostic detail.
        detail: String,
    },

    /// Decoded metadata failed startup self-validation checks.
    #[error("IL2CPP metadata self-validation failed: {0}")]
    ValidationFailed(String),
}
