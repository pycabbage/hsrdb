//! Fast single-pass `TextMap` decoder (`Textmap_{lang}.bytes` / `TextmapMain_{lang}.bytes`).

use crate::error::DecodeError;
use crate::manifest::designv_sub_id;
use crate::reader::FcoReader;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Maximum permitted row count in a single `TextMap` file.
const MAX_TEXTMAP_ROWS: i32 = 5_000_000;

/// Single localized string entry decoded from a `TextMap` binary table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEntry {
    /// 32-bit two-lane DJB2 `StableHash32` (`RPG.Client.TextID.hash`).
    pub hash32: i32,
    /// Authoritative 64-bit `xxHash64(UTF-8, seed = 0)` (`RPG.Client.TextID.hash64`).
    pub hash64: u64,
    /// Raw localized UTF-8 string (contains literal `\n` escapes as stored on the wire).
    pub text: String,
    /// `true` if the `TextmapRow` wire `HasParam` bit was set and true.
    pub has_param: bool,
}

/// Decoded `TextMap` keyed strictly by authoritative `u64 hash64` (zero collisions across all 13 languages).
#[derive(Debug, Clone, Default)]
pub struct TextMap {
    entries: HashMap<u64, TextEntry>,
}

impl TextMap {
    /// Parses a `Textmap_{lang}.bytes` or `TextmapMain_{lang}.bytes` buffer with strict EOF check.
    pub fn parse(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = FcoReader::new(bytes);
        let row_count = reader.read_svarint32()?;
        if !(0..=MAX_TEXTMAP_ROWS).contains(&row_count) {
            return Err(DecodeError::InvalidCount {
                context: "TextMap".to_string(),
                count: i64::from(row_count),
                offset: 0,
            });
        }

        let mut entries = HashMap::with_capacity(row_count as usize);
        for _ in 0..row_count {
            let mask_off = reader.position();
            let mask = reader.read_uvarint64()?;
            if (mask & !7) != 0 {
                return Err(DecodeError::UnhandledMaskBits {
                    type_name: "RPG.GameCore.TextmapRow".to_string(),
                    word: 0,
                    extra_bits: mask & !7,
                    offset: mask_off,
                });
            }

            let (hash32, hash64) = if (mask & 1) != 0 {
                reader.read_text_id_bin()?
            } else {
                (0, 0)
            };

            let text = if (mask & 2) != 0 {
                reader.read_str()?
            } else {
                String::new()
            };

            let has_param = if (mask & 4) != 0 {
                reader.read_bool()?
            } else {
                false
            };

            entries.insert(
                hash64,
                TextEntry {
                    hash32,
                    hash64,
                    text,
                    has_param,
                },
            );
        }

        reader.ensure_eof("TextMap")?;
        Ok(Self { entries })
    }

    /// Looks up a [`TextEntry`] by authoritative `u64 hash64`.
    #[must_use]
    pub fn get(&self, hash64: u64) -> Option<&TextEntry> {
        self.entries.get(&hash64)
    }

    /// Looks up a localized text string directly by `u64 hash64`.
    #[must_use]
    pub fn get_text(&self, hash64: u64) -> Option<&str> {
        self.entries.get(&hash64).map(|e| e.text.as_str())
    }

    /// Looks up a [`TextEntry`] by string key (computing `xxHash64(key, 0)`).
    #[must_use]
    pub fn get_by_key(&self, key: &str) -> Option<&TextEntry> {
        self.entries.get(&designv_sub_id(key))
    }

    /// Number of entries in this `TextMap`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if this `TextMap` contains no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over all `(hash64, &TextEntry)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (u64, &TextEntry)> {
        self.entries.iter().map(|(&k, v)| (k, v))
    }

    /// Iterates over all `u64 hash64` keys.
    pub fn keys(&self) -> impl Iterator<Item = u64> + '_ {
        self.entries.keys().copied()
    }
}
