//! Error types for `hsr-asb`.

use std::path::PathBuf;

/// Errors produced while reading `Asb` manifests, decrypting `Mr0k`, unpacking `ENCR` bundles,
/// parsing `SerializedFile` timelines, or accessing the zstd cache.
#[derive(Debug, thiserror::Error)]
pub enum AsbError {
    /// Filesystem I/O failure associated with a specific path.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path that caused the I/O failure.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Required file or directory was not found.
    #[error("missing required path: {path}")]
    MissingPath {
        /// Missing path.
        path: PathBuf,
    },

    /// Manifest (`SRMI`, `SRAM`, `SRBM`) header or table was malformed.
    #[error("invalid {kind} manifest: {detail}")]
    InvalidManifest {
        /// Manifest format identifier (`SRMI`, `SRAM`, `SRBM`).
        kind: &'static str,
        /// Human-readable reason.
        detail: String,
    },

    /// Failed to dynamically derive `Mr0k` key material from `UnityPlayer.dll`.
    #[error("failed to derive Mr0k keys: {detail}")]
    Mr0kKeyDiscovery {
        /// Diagnostic detail.
        detail: String,
    },

    /// `Mr0k` decryption failed or no candidate key produced a valid Oodle stream.
    #[error("Mr0k decryption failed: {detail}")]
    Mr0kDecryptFailed {
        /// Diagnostic detail.
        detail: String,
    },

    /// `ENCR` / `UnityFS` bundle structure was invalid or truncated.
    #[error("invalid ENCR bundle: {detail}")]
    InvalidBundle {
        /// Diagnostic detail.
        detail: String,
    },

    /// Block decompression (`LZ4` or `Oodle`) failed.
    #[error("{codec} decompression failed: {detail}")]
    Decompression {
        /// Codec name (`LZ4`, `Oodle`, `Zstd`).
        codec: &'static str,
        /// Diagnostic detail.
        detail: String,
    },

    /// Unity `SerializedFile` header or object table was invalid.
    #[error("invalid SerializedFile: {detail}")]
    InvalidSerializedFile {
        /// Diagnostic detail.
        detail: String,
    },

    /// Cache serialization, deserialization, or persistence error.
    #[error("cache error: {detail}")]
    Cache {
        /// Diagnostic detail.
        detail: String,
    },
}

impl AsbError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
