//! Typed error definitions for `hsr-extractor`.

use std::path::PathBuf;

use hsr_asb::AsbError;
use hsr_designdata::DecodeError;
use hsr_text::{Language, TextError};
use thiserror::Error;

/// Errors returned during game data loading, text extraction, writing, or coverage verification.
#[derive(Debug, Error)]
pub enum ExtractError {
    /// Filesystem I/O error with associated path.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// File or directory path involved in the operation.
        path: PathBuf,
        /// Underlying OS I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Binary `DesignData` decoding error (`ExcelOutput`, `TextMap`, or `B1`/`B6` config).
    #[error("DesignData decode error: {0}")]
    Decode(#[from] DecodeError),

    /// `.playable` timeline extraction error from `hsr-asb`.
    #[error("Asb playable extraction error: {0}")]
    Asb(#[from] AsbError),

    /// Text rendering or language parsing error from `hsr-text`.
    #[error("text rendering error: {0}")]
    Text(#[from] TextError),

    /// JSON serialization error when generating `.txt.metadata.json`.
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    /// Invalid or unsafe document relative path (e.g., empty, absolute, or containing `..`).
    #[error("invalid document relative path: {0}")]
    InvalidPath(String),

    /// Unknown category name passed to [`crate::Category::from_name`].
    #[error("unknown extraction category: {0}")]
    UnknownCategory(String),

    /// Incomplete `TextMap` key coverage detected under `strict_coverage`.
    #[error(
        "incomplete TextMap coverage for language '{language}': covered {covered_keys}/{total_textmap_keys} ({missing_count} missing)"
    )]
    IncompleteCoverage {
        /// Target language whose coverage check failed.
        language: Language,
        /// Total `u64 hash64` keys in `Textmap_{lang}.bytes`.
        total_textmap_keys: usize,
        /// Number of `TextMap` keys covered by extracted documents.
        covered_keys: usize,
        /// Number of uncovered `TextMap` keys.
        missing_count: usize,
        /// Up to 32 ascending sample missing `u64 hash64` keys for diagnostics.
        sample_missing: Vec<u64>,
    },

    /// Required `ExcelOutput` table missing from the loaded repository.
    #[error("missing required ExcelOutput table: {0}")]
    MissingTable(String),

    /// Invalid extractor configuration, thread-pool creation error, or duplicate document path.
    #[error("invalid extraction state: {0}")]
    InvalidState(String),
}

impl ExtractError {
    /// Convenience constructor for [`Self::Io`].
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
