//! `DesignData` container parsers (`ByteHash16`, `SRMI` v2/v3 manifests, `DesignV` v4 index)
//! and `xxHash64` path hashing helpers.

use crate::error::DecodeError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use xxhash_rust::xxh64::xxh64;

/// Expected 4-byte ASCII magic for `SRMI` manifests (`M_DesignV.bytes`).
pub const SRMI_MAGIC: [u8; 4] = *b"SRMI";

/// Expected big-endian magic word for `DesignV` v4 index files.
pub const DESIGNV_MAGIC: u32 = 0x0000_00FF;

/// Expected version number for `DesignV` v4 index files.
pub const DESIGNV_VERSION: u32 = 4;

/// 16-byte MD5 content hash (`RPG.Client.ByteHash16`), stored in canonical big-endian byte order.
///
/// In `SRMI` manifests (`M_DesignV.bytes`), `ByteHash16` is serialized as `4 × u32 LE`
/// (`_HashA.._HashD`), whereas in `DesignV` v4 (big-endian) it is stored directly as 16 raw
/// big-endian MD5 bytes (`4 × u32 BE`). Both constructors normalize to identical canonical bytes
/// so [`ByteHash16::to_hex_string`] always produces the exact lowercase 32-char MD5 filename hex.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ByteHash16([u8; 16]);

impl ByteHash16 {
    /// Constructs a [`ByteHash16`] from 16 bytes laid out as `4 × u32 LE` (as in `SRMI`).
    #[must_use]
    pub fn from_le_words(bytes: [u8; 16]) -> Self {
        let a = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let b = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let c = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let d = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&a.to_be_bytes());
        out[4..8].copy_from_slice(&b.to_be_bytes());
        out[8..12].copy_from_slice(&c.to_be_bytes());
        out[12..16].copy_from_slice(&d.to_be_bytes());
        Self(out)
    }

    /// Constructs a [`ByteHash16`] from 16 raw big-endian MD5 bytes (as in `DesignV`).
    #[must_use]
    pub const fn from_be_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Returns the canonical 16 MD5 bytes (big-endian).
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Formats the hash as a 32-character lowercase hexadecimal string.
    #[must_use]
    pub fn to_hex_string(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut s = String::with_capacity(32);
        for &byte in &self.0 {
            s.push(char::from(HEX[usize::from(byte >> 4)]));
            s.push(char::from(HEX[usize::from(byte & 0x0F)]));
        }
        s
    }
}

impl fmt::Debug for ByteHash16 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ByteHash16({})", self.to_hex_string())
    }
}

impl fmt::Display for ByteHash16 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex_string())
    }
}

/// Parsed `SRMI` v2/v3 manifest (`M_DesignV.bytes` / `M_IFixV.bytes`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SrmiManifest {
    /// 4-byte magic (`b"SRMI"`).
    pub magic: [u8; 4],
    /// Format version (`2` or `3`).
    pub version: u16,
    /// Sub-version (`1`).
    pub sub_version: u16,
    /// Total declared manifest size in bytes.
    pub total_size: u32,
    /// Number of optional section table entries.
    pub sec_count: u16,
    /// Byte stride of each section table entry.
    pub sec_stride: u16,
    /// Major revision number.
    pub major: u32,
    /// Minor revision number.
    pub minor: u32,
    /// Patch revision number (e.g. `17377843`).
    pub patch_version: u32,
    /// Content hash (`DesignV_{md5}.bytes`).
    pub content_hash: ByteHash16,
    /// Exact byte length of `DesignV_{md5}.bytes`.
    pub file_size: u64,
    /// Unix epoch timestamp in seconds.
    pub timestamp: u64,
    /// Optional `BaseAssetsDownloadUrl`.
    pub base_url: String,
    /// Previous patch revision (`0` for `version < 3`).
    pub prev_patch: u32,
}

impl SrmiManifest {
    /// Parses an `SRMI` v2/v3 manifest from raw bytes.
    #[allow(clippy::too_many_lines)]
    pub fn parse(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() < 16 {
            return Err(DecodeError::UnexpectedEof {
                offset: 0,
                needed: 16,
                len: bytes.len(),
            });
        }
        let magic = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if magic != SRMI_MAGIC {
            return Err(DecodeError::InvalidSrmi(format!(
                "unexpected magic {magic:02x?}"
            )));
        }

        let version = read_u16_be(bytes, 4)?;
        let sub_version = read_u16_be(bytes, 6)?;
        if version != 2 && version != 3 {
            return Err(DecodeError::InvalidSrmi(format!(
                "unsupported SRMI version {version}.{sub_version}"
            )));
        }

        let total_size = read_u32_le(bytes, 8)?;
        let sec_count = read_u16_le(bytes, 12)?;
        let sec_stride = read_u16_le(bytes, 14)?;

        let sec_bytes = usize::from(sec_count)
            .checked_mul(usize::from(sec_stride))
            .ok_or_else(|| DecodeError::InvalidSrmi("section table size overflow".to_string()))?;
        let mut pos = 16usize
            .checked_add(sec_bytes)
            .ok_or_else(|| DecodeError::InvalidSrmi("section table offset overflow".to_string()))?;

        // Body fixed fields: 3*u32 (12) + ByteHash16 (16) + 2*u64 (16) + u16 url_len (2) = 46 bytes
        if pos.saturating_add(46) > bytes.len() {
            return Err(DecodeError::UnexpectedEof {
                offset: pos,
                needed: 46,
                len: bytes.len(),
            });
        }

        let major = read_u32_le(bytes, pos)?;
        let minor = read_u32_le(bytes, pos + 4)?;
        let patch_version = read_u32_le(bytes, pos + 8)?;
        pos += 12;

        let mut hash_raw = [0u8; 16];
        hash_raw.copy_from_slice(&bytes[pos..pos + 16]);
        let content_hash = ByteHash16::from_le_words(hash_raw);
        pos += 16;

        let file_size = read_u64_le(bytes, pos)?;
        let timestamp = read_u64_le(bytes, pos + 8)?;
        pos += 16;

        let url_len = usize::from(read_u16_le(bytes, pos)?);
        pos += 2;

        let url_end = pos
            .checked_add(url_len)
            .ok_or_else(|| DecodeError::InvalidSrmi("URL length overflow".to_string()))?;
        if url_end > bytes.len() {
            return Err(DecodeError::UnexpectedEof {
                offset: pos,
                needed: url_len,
                len: bytes.len(),
            });
        }
        let base_url = std::str::from_utf8(&bytes[pos..url_end])
            .map_err(|source| DecodeError::InvalidUtf8 {
                offset: pos,
                source,
            })?
            .to_owned();
        pos = url_end;

        let prev_patch = if version >= 3 {
            if pos + 4 > bytes.len() {
                return Err(DecodeError::UnexpectedEof {
                    offset: pos,
                    needed: 4,
                    len: bytes.len(),
                });
            }
            let v = read_u32_le(bytes, pos)?;
            pos += 4;
            v
        } else {
            0
        };

        if pos != bytes.len() {
            return Err(DecodeError::TrailingBytes {
                context: "SRMI".to_string(),
                read: pos,
                len: bytes.len(),
            });
        }

        Ok(Self {
            magic,
            version,
            sub_version,
            total_size,
            sec_count,
            sec_stride,
            major,
            minor,
            patch_version,
            content_hash,
            file_size,
            timestamp,
            base_url,
            prev_patch,
        })
    }

    /// Returns the expected `DesignV` index filename (`DesignV_{md5}.bytes`).
    #[must_use]
    pub fn designv_filename(&self) -> String {
        format!("DesignV_{}.bytes", self.content_hash.to_hex_string())
    }
}

/// Single sub-file slice within a `DesignV` bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DesignVEntry {
    /// `xxHash64(UTF-8(short_name), seed = 0)`.
    pub sub_id: u64,
    /// Exact byte length of this sub-entry.
    pub size: u32,
    /// Byte offset from the start of the enclosing bundle file.
    pub offset: u32,
}

/// Single bundle descriptor within a `DesignV` v4 index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignVBundle {
    /// 0-based index of this bundle in the `DesignV` index (`0 = B0`, `1 = B1`, ...).
    pub index: usize,
    /// Bundle ID (`== entries[0].sub_id` when non-empty).
    pub bundle_id: u64,
    /// Raw 16-byte MD5 hash of the bundle file.
    pub md5: ByteHash16,
    /// Lowercase 32-character hexadecimal MD5 string.
    pub md5_hex: String,
    /// Exact byte length of the bundle file on disk / CDN.
    pub file_size: u64,
    /// Contiguous sub-entries packed inside this bundle.
    pub entries: Vec<DesignVEntry>,
    /// Language subdirectory tag (`""` for common/start bundles; `"en"`, `"jp"`, `"cn"`, etc. for full `TextMap`s).
    pub tag: String,
    /// Bundle flags byte (typically `0x80`).
    pub flags: u8,
}

impl DesignVBundle {
    /// Returns the relative path under `Windows/` for this bundle file
    /// (`"{md5}.bytes"` when `tag` is empty, or `"{tag}/{md5}.bytes"` otherwise).
    #[must_use]
    pub fn relative_path(&self) -> String {
        if self.tag.is_empty() {
            format!("{}.bytes", self.md5_hex)
        } else {
            format!("{}/{}.bytes", self.tag, self.md5_hex)
        }
    }
}

/// Parsed `DesignV` v4 big-endian bundle & sub-entry index (`DesignV_{md5}.bytes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignVIndex {
    /// Header magic (`0x0000_00FF`).
    pub magic: u32,
    /// Header version (`4`).
    pub version: u32,
    /// Declared total entry count across all bundles.
    pub total_entry_count: u32,
    /// Ordered bundle descriptors (`B0..Bn`).
    pub bundles: Vec<DesignVBundle>,
    /// O(1) lookup table: `sub_id -> (bundle_idx, offset, size)`.
    entry_index: HashMap<u64, (usize, u32, u32)>,
}

impl DesignVIndex {
    /// Parses a `DesignV` v4 big-endian index from raw bytes with strict bounds and EOF checks.
    #[allow(clippy::too_many_lines)]
    pub fn parse(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() < 16 {
            return Err(DecodeError::UnexpectedEof {
                offset: 0,
                needed: 16,
                len: bytes.len(),
            });
        }

        let magic = read_u32_be(bytes, 0)?;
        let version = read_u32_be(bytes, 4)?;
        let bundle_count = read_u32_be(bytes, 8)? as usize;
        let total_entry_count = read_u32_be(bytes, 12)?;

        if magic != DESIGNV_MAGIC || version != DESIGNV_VERSION {
            return Err(DecodeError::InvalidDesignV(format!(
                "unexpected header magic=0x{magic:08x}, version={version}"
            )));
        }

        let mut pos = 16usize;
        let mut bundles = Vec::with_capacity(bundle_count);
        let mut entry_index = HashMap::with_capacity(total_entry_count as usize);

        for bundle_idx in 0..bundle_count {
            // Fixed bundle prefix: u64 bundle_id + 16 md5 + u64 file_size + u32 sub_count = 36 bytes
            if pos.saturating_add(36) > bytes.len() {
                return Err(DecodeError::UnexpectedEof {
                    offset: pos,
                    needed: 36,
                    len: bytes.len(),
                });
            }

            let bundle_id = read_u64_be(bytes, pos)?;
            pos += 8;

            let mut md5_raw = [0u8; 16];
            md5_raw.copy_from_slice(&bytes[pos..pos + 16]);
            let md5 = ByteHash16::from_be_bytes(md5_raw);
            let md5_hex = md5.to_hex_string();
            pos += 16;

            let file_size = read_u64_be(bytes, pos)?;
            pos += 8;

            let sub_count = read_u32_be(bytes, pos)? as usize;
            pos += 4;

            let entries_bytes = sub_count
                .checked_mul(16)
                .ok_or_else(|| DecodeError::InvalidDesignV("sub_count overflow".to_string()))?;
            if pos.saturating_add(entries_bytes) > bytes.len() {
                return Err(DecodeError::UnexpectedEof {
                    offset: pos,
                    needed: entries_bytes,
                    len: bytes.len(),
                });
            }

            let mut entries = Vec::with_capacity(sub_count);
            for _ in 0..sub_count {
                let sub_id = read_u64_be(bytes, pos)?;
                let size = read_u32_be(bytes, pos + 8)?;
                let offset = read_u32_be(bytes, pos + 12)?;
                pos += 16;

                let end = u64::from(offset).saturating_add(u64::from(size));
                if end > file_size {
                    return Err(DecodeError::InvalidDesignV(format!(
                        "bundle B{bundle_idx} entry 0x{sub_id:016x} slice [{offset}..{end}] exceeds file_size {file_size}"
                    )));
                }

                entries.push(DesignVEntry {
                    sub_id,
                    size,
                    offset,
                });
                entry_index.insert(sub_id, (bundle_idx, offset, size));
            }

            if pos.saturating_add(2) > bytes.len() {
                return Err(DecodeError::UnexpectedEof {
                    offset: pos,
                    needed: 2,
                    len: bytes.len(),
                });
            }
            let tag_len = usize::from(read_u16_be(bytes, pos)?);
            pos += 2;

            if pos.saturating_add(tag_len).saturating_add(1) > bytes.len() {
                return Err(DecodeError::UnexpectedEof {
                    offset: pos,
                    needed: tag_len + 1,
                    len: bytes.len(),
                });
            }
            let tag = std::str::from_utf8(&bytes[pos..pos + tag_len])
                .map_err(|source| DecodeError::InvalidUtf8 {
                    offset: pos,
                    source,
                })?
                .to_owned();
            pos += tag_len;

            let flags = bytes[pos];
            pos += 1;

            bundles.push(DesignVBundle {
                index: bundle_idx,
                bundle_id,
                md5,
                md5_hex,
                file_size,
                entries,
                tag,
                flags,
            });
        }

        if pos != bytes.len() {
            return Err(DecodeError::TrailingBytes {
                context: "DesignV".to_string(),
                read: pos,
                len: bytes.len(),
            });
        }

        Ok(Self {
            magic,
            version,
            total_entry_count,
            bundles,
            entry_index,
        })
    }

    /// Looks up `(bundle_idx, offset, size)` for a given `sub_id` in O(1).
    #[must_use]
    pub fn lookup(&self, sub_id: u64) -> Option<(usize, u32, u32)> {
        self.entry_index.get(&sub_id).copied()
    }

    /// Returns `true` if `sub_id` exists anywhere in this index.
    #[must_use]
    pub fn contains(&self, sub_id: u64) -> bool {
        self.entry_index.contains_key(&sub_id)
    }

    /// Collects all unique `sub_id` keys across all bundles.
    #[must_use]
    pub fn all_sub_ids(&self) -> HashSet<u64> {
        self.entry_index.keys().copied().collect()
    }

    /// Finds the first bundle matching a non-empty language tag (e.g. `"en"`, `"jp"`, `"cn"`).
    #[must_use]
    pub fn bundle_by_tag(&self, tag: &str) -> Option<&DesignVBundle> {
        self.bundles.iter().find(|b| b.tag == tag)
    }
}

/// Computes the `DesignV` `sub_id` (`xxHash64(UTF-8(short_name), seed = 0)`).
///
/// Used identically for both `DesignV` logical paths and `RPG.Client.TextID.hash64`.
#[must_use]
pub fn designv_sub_id(short_name: &str) -> u64 {
    xxh64(short_name.as_bytes(), 0)
}

/// Two-lane DJB2 `StableHash32` over UTF-16LE code units (`RPG.Client.TextID.hash`).
#[must_use]
pub fn stable_hash32(text: &str) -> i32 {
    let mut h1: u32 = 5381;
    let mut h2: u32 = 5381;
    let mut even = true;
    for unit in text.encode_utf16() {
        let c = u32::from(unit);
        if even {
            h1 = h1.wrapping_mul(33) ^ c;
        } else {
            h2 = h2.wrapping_mul(33) ^ c;
        }
        even = !even;
    }
    i32::from_ne_bytes(
        h1.wrapping_add(h2.wrapping_mul(1_566_083_941))
            .to_ne_bytes(),
    )
}

/// Converts a relative JSON config path into its baked `DesignV` short name
/// (`GameCoreConfigLoader.JsonToBinaryPath`).
///
/// Examples:
/// - `"Story/Discussion/Mission/1030101/DS103010102.json"` ->
///   `"BakedConfig/Story/Discussion/Mission/1030101/DS103010102.bytes"`
/// - `"Config\\Level\\Mission\\1000101\\MissionInfo_1000101.json"` ->
///   `"BakedConfig/Config/Level/Mission/1000101/MissionInfo_1000101.bytes"`
/// - Already-prefixed `"BakedConfig/.../*.bytes"` is returned normalized idempotently.
#[must_use]
pub fn json_to_baked_path(rel_json_path: &str) -> String {
    let norm = rel_json_path.replace('\\', "/");
    let trimmed = norm.trim_start_matches('/');
    if let Some(rest) = trimmed.strip_prefix("BakedConfig/") {
        if let Some(stem) = rest.strip_suffix(".json") {
            return format!("BakedConfig/{stem}.bytes");
        }
        if rest.strip_suffix(".bytes").is_some() {
            return format!("BakedConfig/{rest}");
        }
        return format!("BakedConfig/{rest}.bytes");
    }
    let stem = trimmed
        .strip_suffix(".json")
        .or_else(|| trimmed.strip_suffix(".bytes"))
        .unwrap_or(trimmed);
    format!("BakedConfig/{stem}.bytes")
}

// ---------------------------------------------------------------------------
// Internal endian-explicit slice readers
// ---------------------------------------------------------------------------

fn read_u16_be(buf: &[u8], off: usize) -> Result<u16, DecodeError> {
    let s = buf.get(off..off + 2).ok_or(DecodeError::UnexpectedEof {
        offset: off,
        needed: 2,
        len: buf.len(),
    })?;
    Ok(u16::from_be_bytes([s[0], s[1]]))
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16, DecodeError> {
    let s = buf.get(off..off + 2).ok_or(DecodeError::UnexpectedEof {
        offset: off,
        needed: 2,
        len: buf.len(),
    })?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_be(buf: &[u8], off: usize) -> Result<u32, DecodeError> {
    let s = buf.get(off..off + 4).ok_or(DecodeError::UnexpectedEof {
        offset: off,
        needed: 4,
        len: buf.len(),
    })?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, DecodeError> {
    let s = buf.get(off..off + 4).ok_or(DecodeError::UnexpectedEof {
        offset: off,
        needed: 4,
        len: buf.len(),
    })?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64_be(buf: &[u8], off: usize) -> Result<u64, DecodeError> {
    let s = buf.get(off..off + 8).ok_or(DecodeError::UnexpectedEof {
        offset: off,
        needed: 8,
        len: buf.len(),
    })?;
    Ok(u64::from_be_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_u64_le(buf: &[u8], off: usize) -> Result<u64, DecodeError> {
    let s = buf.get(off..off + 8).ok_or(DecodeError::UnexpectedEof {
        offset: off,
        needed: 8,
        len: buf.len(),
    })?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}
