//! Typed errors for local config parsing, pre-login dispatch/gateway RPCs,
//! and MD5-verified `DesignData` CDN downloads.

use std::path::PathBuf;
use thiserror::Error;

/// Error returned by `hsr-dispatch` parsers, HTTP clients, and downloaders.
#[derive(Debug, Error)]
pub enum DispatchError {
    /// Filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// File or directory path involved.
        path: PathBuf,
        /// Underlying OS I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Unexpected end of binary config buffer.
    #[error("unexpected EOF in {context} at offset {offset} (needed {needed} bytes, len {len})")]
    UnexpectedEof {
        /// Parser context name.
        context: &'static str,
        /// Current cursor offset.
        offset: usize,
        /// Bytes requested.
        needed: usize,
        /// Total buffer length.
        len: usize,
    },

    /// Trailing unread bytes remained at the end of a strictly framed config file.
    #[error("trailing bytes in {context}: read {read} of {len} bytes")]
    TrailingBytes {
        /// Parser context name.
        context: &'static str,
        /// Final cursor position.
        read: usize,
        /// Total buffer length.
        len: usize,
    },

    /// Invalid UTF-8 string in binary config or protobuf payload.
    #[error("invalid UTF-8 in {context} at offset {offset}: {source}")]
    InvalidUtf8 {
        /// Parser context name.
        context: &'static str,
        /// Byte offset of the string slice.
        offset: usize,
        /// Underlying UTF-8 error.
        #[source]
        source: std::str::Utf8Error,
    },

    /// Malformed protobuf wire payload.
    #[error("invalid protobuf payload: {0}")]
    InvalidProtobuf(String),

    /// Failed to Base64-decode a dispatch or gateway response body.
    #[error("failed to decode base64 response: {0}")]
    Base64Decode(#[from] base64::DecodeError),

    /// Failed to construct the HTTP client.
    #[error("failed to build HTTP client: {0}")]
    ClientBuild(#[source] reqwest::Error),

    /// HTTP transport or body read error.
    #[error("HTTP request failed for {url}: {source}")]
    Http {
        /// Target URL (without sensitive tokens).
        url: String,
        /// Underlying `reqwest` error.
        #[source]
        source: reqwest::Error,
    },

    /// Non-success HTTP status code.
    #[error("HTTP {status} for {url}")]
    HttpStatus {
        /// Target URL.
        url: String,
        /// HTTP status code.
        status: u16,
    },

    /// `query_dispatch` returned a non-zero `retcode`.
    #[error("query_dispatch failed at {url}: retcode={retcode} msg={msg:?}")]
    DispatchRetcode {
        /// Endpoint URL.
        url: String,
        /// Server return code.
        retcode: i64,
        /// Optional server message.
        msg: String,
    },

    /// `query_dispatch` returned an empty region list.
    #[error("query_dispatch returned empty region list from {url}")]
    EmptyRegionList {
        /// Endpoint URL.
        url: String,
    },

    /// `query_gateway` returned a non-zero `retcode`.
    #[error("query_gateway failed at {url}: retcode={retcode} msg={msg:?}")]
    GatewayRetcode {
        /// Endpoint URL.
        url: String,
        /// Server return code.
        retcode: i64,
        /// Optional server message.
        msg: String,
    },

    /// `query_gateway` succeeded but omitted `ex_resource_url` (field 5).
    #[error("query_gateway response for region {region:?} missing ex_resource_url")]
    MissingExResourceUrl {
        /// Region name.
        region: String,
    },

    /// All candidate endpoints failed during failover.
    #[error("all {stage} endpoints failed: {}", errors.join("; "))]
    AllEndpointsFailed {
        /// Pipeline stage (`"query_dispatch"` or `"query_gateway"`).
        stage: &'static str,
        /// Per-endpoint failure summaries.
        errors: Vec<String>,
    },

    /// Manifest or `DesignV` index parse failure from `hsr-designdata`.
    #[error("DesignData manifest/index error: {0}")]
    ManifestDecode(#[from] hsr_designdata::DecodeError),

    /// Requested language tag is not present in the `DesignV` index.
    #[error("unknown language tag {lang:?} (available: {})", available.join(", "))]
    UnknownLanguage {
        /// Requested language tag.
        lang: String,
        /// Available language tags discovered in `DesignV`.
        available: Vec<String>,
    },

    /// Downloaded or cached file size did not match the manifest/index declaration.
    #[error("size mismatch for {path}: actual {actual} B, expected {expected} B")]
    SizeMismatch {
        /// Logical relative path or filename.
        path: String,
        /// Observed byte count.
        actual: u64,
        /// Expected byte count.
        expected: u64,
    },

    /// Downloaded or cached file MD5 did not match the manifest/index declaration.
    #[error("MD5 mismatch for {path}: actual {actual}, expected {expected}")]
    Md5Mismatch {
        /// Logical relative path or filename.
        path: String,
        /// Computed lowercase hex MD5.
        actual: String,
        /// Expected lowercase hex MD5.
        expected: String,
    },

    /// Offline mode found no valid cached `DesignData` revision under `<cache_dir>/designdata/`.
    #[error("no cached DesignData revision found under {}", cache_dir.display())]
    NoCachedDesignData {
        /// Base cache directory that was searched.
        cache_dir: PathBuf,
    },

    /// Offline mode found a cached revision index, but a required bundle file is missing or corrupt.
    #[error("missing or invalid cached bundle at {} (expected {expected_size} B)", path.display())]
    MissingCachedBundle {
        /// Expected path on disk.
        path: PathBuf,
        /// Expected bundle size from `DesignV`.
        expected_size: u64,
    },

    /// Failed to construct a bounded `rayon` worker pool.
    #[error("failed to create download thread pool: {0}")]
    ThreadPoolBuild(String),
}
