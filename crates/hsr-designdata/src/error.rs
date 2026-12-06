//! Typed errors for `DesignData` container parsing, `TextMap` decoding,
//! `FCOEMCEDLNL` wire decoding, and `HSRP` path derivation.

use std::path::PathBuf;
use thiserror::Error;

/// Error returned by `hsr-designdata` parsers, readers, and decoders.
#[derive(Debug, Error)]
pub enum DecodeError {
    /// I/O error reading a manifest, index, or bundle file.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// File or directory path involved.
        path: PathBuf,
        /// Underlying OS I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Unexpected end of input buffer while reading binary data.
    #[error("unexpected EOF at offset {offset} (needed {needed} bytes, len {len})")]
    UnexpectedEof {
        /// Current cursor position.
        offset: usize,
        /// Number of bytes required.
        needed: usize,
        /// Total buffer length.
        len: usize,
    },

    /// Trailing unread bytes remained at the end of a strictly framed stream.
    #[error("trailing bytes in {context}: read {read} of {len} bytes")]
    TrailingBytes {
        /// Decoder context (file/type name).
        context: String,
        /// Final cursor position.
        read: usize,
        /// Total buffer length.
        len: usize,
    },

    /// Invalid or unsupported `SRMI` manifest header.
    #[error("invalid SRMI manifest: {0}")]
    InvalidSrmi(String),

    /// Invalid or unsupported `DesignV` v4 index header or layout.
    #[error("invalid DesignV index: {0}")]
    InvalidDesignV(String),

    /// Missing `DesignV` index file in the opened `DesignData` directory.
    #[error("no DesignV index found in {0}")]
    MissingDesignV(PathBuf),

    /// Bundle file size on disk does not match the `DesignV` index entry.
    #[error("bundle B{bundle_idx} ({path}) size mismatch: actual {actual}, expected {expected}")]
    BundleSizeMismatch {
        /// Bundle index in `DesignV`.
        bundle_idx: usize,
        /// Path of the bundle file on disk.
        path: PathBuf,
        /// Observed size on disk.
        actual: u64,
        /// Expected size from `DesignV`.
        expected: u64,
    },

    /// Bundle index out of bounds.
    #[error("bundle index {index} out of bounds (count {count})")]
    BundleOutOfBounds {
        /// Requested bundle index.
        index: usize,
        /// Total bundles in `DesignV`.
        count: usize,
    },

    /// Invalid or overflowing LEB128 varint.
    #[error("varint overflow at offset {offset}")]
    VarintOverflow {
        /// Byte offset where the varint started or overflowed.
        offset: usize,
    },

    /// Integer value out of range for target type.
    #[error("integer out of range at offset {offset}: {detail}")]
    IntOutOfRange {
        /// Byte offset in buffer.
        offset: usize,
        /// Description of the range violation.
        detail: String,
    },

    /// Invalid UTF-8 bytes in a string field.
    #[error("invalid UTF-8 string at offset {offset}: {source}")]
    InvalidUtf8 {
        /// Byte offset in buffer.
        offset: usize,
        /// Underlying UTF-8 error.
        #[source]
        source: std::str::Utf8Error,
    },

    /// Invalid collection or row count.
    #[error("invalid count {count} for {context} at offset {offset}")]
    InvalidCount {
        /// Decoder context.
        context: String,
        /// Decoded count value.
        count: i64,
        /// Byte offset in buffer.
        offset: usize,
    },

    /// Presence bitmask contains set bits not covered by the type schema.
    #[error(
        "unhandled bitmask bits 0x{extra_bits:x} (word {word}) in {type_name} at offset {offset}"
    )]
    UnhandledMaskBits {
        /// C# type name being decoded.
        type_name: String,
        /// Bitmask word index (`0..4`).
        word: usize,
        /// Unhandled bit pattern in that word.
        extra_bits: u64,
        /// Current cursor offset.
        offset: usize,
    },

    /// Unknown C# type name referenced during dynamic decoding.
    #[error("unknown schema type: {0}")]
    UnknownType(String),

    /// Unknown polymorphic base type or `type_id` slot.
    #[error("unknown polymorphic slot {base_type}[{type_id}] at offset {offset}")]
    UnknownPolymorphicSlot {
        /// Polymorphic base C# type name.
        base_type: String,
        /// Wire `type_id` read from the stream.
        type_id: u32,
        /// Current cursor offset.
        offset: usize,
    },

    /// Malformed generic type signature (e.g. unparseable `Dictionary<K,V>`).
    #[error("malformed generic type name: {0}")]
    MalformedGenericType(String),

    /// Excessive nesting depth while decoding recursive `DynamicValue` or objects.
    #[error("maximum recursion depth ({limit}) exceeded while decoding {context}")]
    RecursionLimitExceeded {
        /// Decoder context.
        context: String,
        /// Maximum permitted depth.
        limit: usize,
    },

    /// Entry required for an operation was not present in the archive.
    #[error("DesignData entry not found: {0}")]
    EntryNotFound(String),

    /// Failed to parse JSON metadata (e.g. `ConfigManifest.json`).
    #[error("JSON parse error in {context}: {source}")]
    Json {
        /// Logical file or context name.
        context: String,
        /// Underlying `serde_json` error.
        #[source]
        source: serde_json::Error,
    },
}
