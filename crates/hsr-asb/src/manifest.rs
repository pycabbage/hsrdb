//! Parsers for `M_AsbV.bytes` / `M_BlockV.bytes` (`SRMI` v3), `AsbV_*.bytes` (`SRAM` v5.1 with
//! Jenkins `lookup2` 3-hash BDZ MPHF), and `BlockV_*.bytes` (`SRBM`).

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use xxhash_rust::xxh64::xxh64;

use crate::error::AsbError;

/// Relative path from the game root directory to the Windows `Asb` `StreamingAssets` folder.
pub const ASB_WINDOWS_REL_PATH: &str = "StarRail_Data/StreamingAssets/Asb/Windows";

/// 16-byte MD5 digest stored in miHoYo `SRMI`/`SRAM`/`SRBM` manifests as `4 × u32 LE`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ByteHash16(pub [u32; 4]);

impl ByteHash16 {
    /// Parses 16 bytes as `4 × u32` little-endian words.
    #[must_use]
    pub fn from_le_bytes(bytes: [u8; 16]) -> Self {
        let w0 = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let w1 = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let w2 = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let w3 = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        Self([w0, w1, w2, w3])
    }

    /// Formats the 4 little-endian words as lowercase 32-character hex (`%08x%08x%08x%08x`).
    #[must_use]
    pub fn to_hex(&self) -> String {
        format!(
            "{:08x}{:08x}{:08x}{:08x}",
            self.0[0], self.0[1], self.0[2], self.0[3]
        )
    }

    /// Formats the corresponding `<md5>.block` filename.
    #[must_use]
    pub fn to_block_filename(&self) -> String {
        format!("{}.block", self.to_hex())
    }
}

impl fmt::Debug for ByteHash16 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ByteHash16({})", self.to_hex())
    }
}

impl fmt::Display for ByteHash16 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_hex())
    }
}

/// Parsed `M_AsbV.bytes` or `M_BlockV.bytes` (`SRMI` v3) pointer manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrmiManifest {
    /// Major format version (`3` in HSR v4.x).
    pub major_version: u16,
    /// Minor format version (`1` in HSR v4.x).
    pub minor_version: u16,
    /// Game major branch number.
    pub game_major: u32,
    /// Game minor branch number.
    pub game_minor: u32,
    /// Asset revision number.
    pub revision: u32,
    /// Target manifest MD5 hash (`4 × u32 LE`).
    pub md5: ByteHash16,
    /// Expected target manifest file size in bytes.
    pub target_size: u64,
}

impl SrmiManifest {
    /// Parses a raw `SRMI` v3 byte buffer.
    pub fn parse(data: &[u8]) -> Result<Self, AsbError> {
        if data.len() < 52 {
            return Err(AsbError::InvalidManifest {
                kind: "SRMI",
                detail: format!("truncated header: {} bytes (need >= 52)", data.len()),
            });
        }
        if &data[0..4] != b"SRMI" {
            return Err(AsbError::InvalidManifest {
                kind: "SRMI",
                detail: format!("unexpected magic {:?}", &data[0..4]),
            });
        }
        let major_version = read_u16_be(data, 4, "SRMI")?;
        let minor_version = read_u16_be(data, 6, "SRMI")?;
        if major_version != 3 {
            return Err(AsbError::InvalidManifest {
                kind: "SRMI",
                detail: format!("unsupported SRMI major version {major_version} (expected 3)"),
            });
        }
        let game_major = read_u32_le(data, 16, "SRMI")?;
        let game_minor = read_u32_le(data, 20, "SRMI")?;
        let revision = read_u32_le(data, 24, "SRMI")?;
        let hash_bytes = read_bytes_16(data, 28, "SRMI")?;
        let md5 = ByteHash16::from_le_bytes(hash_bytes);
        let target_size = read_u64_le(data, 44, "SRMI")?;

        Ok(Self {
            major_version,
            minor_version,
            game_major,
            game_minor,
            revision,
            md5,
            target_size,
        })
    }

    /// Reads and parses an `SRMI` file from disk.
    pub fn from_file(path: &Path) -> Result<Self, AsbError> {
        let data = fs::read(path).map_err(|e| AsbError::io(path, e))?;
        Self::parse(&data)
    }

    /// Returns the referenced manifest filename (e.g., `AsbV_<md5>.bytes`).
    #[must_use]
    pub fn target_filename(&self, prefix: &str) -> String {
        format!("{prefix}_{}.bytes", self.md5.to_hex())
    }
}

/// Entry from `BlockV_*.bytes` (`SRBM`) describing a `.block` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrbmBlockEntry {
    /// Block MD5 hash.
    pub md5: ByteHash16,
    /// Block filename (`<md5>.block`).
    pub filename: String,
    /// Sub-package ID (`flags & 0xFFFF`).
    pub subpack_id: u16,
    /// Block flags (`flags >> 16`).
    pub block_flag: u16,
    /// File size in bytes.
    pub size: u32,
}

/// Parsed `BlockV_*.bytes` (`SRBM`) block index manifest.
#[derive(Debug, Clone)]
pub struct SrbmManifest {
    /// Major format version (`1`).
    pub major_version: u16,
    /// Minor format version (`1`).
    pub minor_version: u16,
    /// Block metadata keyed by `<md5>.block`.
    pub blocks: HashMap<String, SrbmBlockEntry>,
}

impl SrbmManifest {
    /// Parses a raw `SRBM` byte buffer.
    pub fn parse(data: &[u8]) -> Result<Self, AsbError> {
        if data.len() < 16 {
            return Err(AsbError::InvalidManifest {
                kind: "SRBM",
                detail: format!("truncated header: {} bytes", data.len()),
            });
        }
        if &data[0..4] != b"SRBM" {
            return Err(AsbError::InvalidManifest {
                kind: "SRBM",
                detail: format!("unexpected magic {:?}", &data[0..4]),
            });
        }
        let major_version = read_u16_be(data, 4, "SRBM")?;
        let minor_version = read_u16_be(data, 6, "SRBM")?;
        let header_size = read_u32_le(data, 8, "SRBM")? as usize;
        let sec_cnt = read_u16_le(data, 12, "SRBM")? as usize;
        let sec_desc_sz = read_u16_le(data, 14, "SRBM")? as usize;
        if sec_cnt < 1 || sec_desc_sz < 12 {
            return Err(AsbError::InvalidManifest {
                kind: "SRBM",
                detail: format!("invalid section table: count={sec_cnt}, desc_sz={sec_desc_sz}"),
            });
        }

        let off = read_u32_le(data, header_size, "SRBM")? as usize;
        let cnt = read_u32_le(data, header_size + 4, "SRBM")? as usize;
        let stride = read_u32_le(data, header_size + 8, "SRBM")? as usize;
        if stride < 24 {
            return Err(AsbError::InvalidManifest {
                kind: "SRBM",
                detail: format!("unexpected block stride {stride} (expected >= 24)"),
            });
        }
        let end = off
            .checked_add(
                cnt.checked_mul(stride)
                    .ok_or_else(|| AsbError::InvalidManifest {
                        kind: "SRBM",
                        detail: "block table size overflow".to_string(),
                    })?,
            )
            .ok_or_else(|| AsbError::InvalidManifest {
                kind: "SRBM",
                detail: "block table end overflow".to_string(),
            })?;
        if end > data.len() {
            return Err(AsbError::InvalidManifest {
                kind: "SRBM",
                detail: format!("block table out of bounds: {end} > {}", data.len()),
            });
        }

        let mut blocks = HashMap::with_capacity(cnt);
        for i in 0..cnt {
            let base = off + i * stride;
            let md5 = ByteHash16::from_le_bytes(read_bytes_16(data, base, "SRBM")?);
            let flags = read_u32_le(data, base + 16, "SRBM")?;
            let size = read_u32_le(data, base + 20, "SRBM")?;
            let filename = md5.to_block_filename();
            blocks.insert(
                filename.clone(),
                SrbmBlockEntry {
                    md5,
                    filename,
                    subpack_id: (flags & 0xFFFF) as u16,
                    block_flag: (flags >> 16) as u16,
                    size,
                },
            );
        }

        Ok(Self {
            major_version,
            minor_version,
            blocks,
        })
    }

    /// Reads and parses an `SRBM` file from disk.
    pub fn from_file(path: &Path) -> Result<Self, AsbError> {
        let data = fs::read(path).map_err(|e| AsbError::io(path, e))?;
        Self::parse(&data)
    }
}

/// Block entry inside `AsbV` (`SRAM` section 0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SramBlockEntry {
    /// Block MD5 hash.
    pub md5: ByteHash16,
    /// Block filename (`<md5>.block`).
    pub filename: String,
    /// Raw block flags (`subpack_id | (block_flag << 16)`).
    pub flags: u32,
    /// File size in bytes.
    pub file_size: u32,
}

/// Bundle record inside `AsbV` (`SRAM` section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SramBundleEntry {
    /// Bundle ID.
    pub bundle_id: u32,
    /// Index into `SramManifest::blocks`.
    pub block_idx: u32,
    /// Byte offset inside the `.block` file.
    pub block_offset: u32,
    /// Compressed bundle size in bytes.
    pub bundle_size: u32,
    /// First CRC word.
    pub crc1: u32,
    /// Second CRC word.
    pub crc2: u32,
    /// Dependency table start index.
    pub dep_start: u32,
    /// Dependency count and flags.
    pub dep_cnt_flags: u32,
}

/// Resolved byte slice of a single bundle inside a `.block` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleSlice {
    /// Bundle ID from `AsbV`.
    pub bundle_id: u32,
    /// `.block` filename (`<md5>.block`).
    pub block_filename: String,
    /// Block MD5 hex string.
    pub block_md5: String,
    /// Byte offset within the `.block` file.
    pub block_offset: u64,
    /// Byte length of the `ENCR` bundle slice.
    pub bundle_size: usize,
}

/// Parsed `AsbV_*.bytes` (`SRAM` v5.1) manifest supporting O(1) asset path lookup via
/// `xxHash64` + Jenkins `lookup2` 3-hash BDZ MPHF.
#[derive(Debug, Clone)]
pub struct SramManifest {
    /// Major format version (`5`).
    pub major_version: u16,
    /// Minor format version (`1`).
    pub minor_version: u16,
    /// BDZ MPHF seed (`hdr_u32[2]`).
    pub seed1: u32,
    /// Block table (section 0).
    pub blocks: Vec<SramBlockEntry>,
    /// Bundle table (section 2).
    pub bundles: Vec<SramBundleEntry>,
    /// BDZ bucket displacement table (section 3).
    buckets: Vec<u32>,
    /// Verification `(a, b)` fingerprints (section 4).
    fingerprints: Vec<(u32, u32)>,
    /// Value table mapping slot index -> bundle index in `bundles` (section 5).
    val_bundle_indices: Vec<u32>,
}

/// Bob Jenkins `lookup2` 9-step mixing function for a 64-bit `xxHash64` key and 32-bit seed.
#[must_use]
pub(crate) fn jenkins_lookup2_u64(key: u64, seed: u32) -> (u32, u32, u32) {
    let mut a = 0x9E37_79B9_u32.wrapping_add(key as u32);
    let mut b = 0x9E37_79B9_u32.wrapping_add((key >> 32) as u32);
    let mut c = seed.wrapping_add(8);

    a = a.wrapping_sub(b).wrapping_sub(c) ^ (c >> 13);
    b = b.wrapping_sub(c).wrapping_sub(a) ^ (a << 8);
    c = c.wrapping_sub(a).wrapping_sub(b) ^ (b >> 13);
    a = a.wrapping_sub(b).wrapping_sub(c) ^ (c >> 12);
    b = b.wrapping_sub(c).wrapping_sub(a) ^ (a << 16);
    c = c.wrapping_sub(a).wrapping_sub(b) ^ (b >> 5);
    a = a.wrapping_sub(b).wrapping_sub(c) ^ (c >> 3);
    b = b.wrapping_sub(c).wrapping_sub(a) ^ (a << 10);
    c = c.wrapping_sub(a).wrapping_sub(b) ^ (b >> 15);

    (a, b, c)
}

impl SramManifest {
    /// Parses a raw `SRAM` byte buffer (`AsbV_*.bytes`).
    pub fn parse(data: &[u8]) -> Result<Self, AsbError> {
        if data.len() < 40 {
            return Err(AsbError::InvalidManifest {
                kind: "SRAM",
                detail: format!("truncated header: {} bytes (need >= 40)", data.len()),
            });
        }
        if &data[0..4] != b"SRAM" {
            return Err(AsbError::InvalidManifest {
                kind: "SRAM",
                detail: format!("unexpected magic {:?}", &data[0..4]),
            });
        }
        let major_version = read_u16_be(data, 4, "SRAM")?;
        let minor_version = read_u16_be(data, 6, "SRAM")?;
        let header_size = read_u32_le(data, 8, "SRAM")? as usize;
        let sec_cnt = read_u16_le(data, 12, "SRAM")? as usize;
        let sec_desc_sz = read_u16_le(data, 14, "SRAM")? as usize;

        if header_size < 40 || sec_cnt < 6 || sec_desc_sz < 16 {
            return Err(AsbError::InvalidManifest {
                kind: "SRAM",
                detail: format!(
                    "invalid header layout: header_size={header_size}, sec_cnt={sec_cnt}, sec_desc_sz={sec_desc_sz}"
                ),
            });
        }
        let seed1 = read_u32_le(data, 24, "SRAM")?;

        let mut secs = Vec::with_capacity(sec_cnt);
        for i in 0..sec_cnt {
            let desc_off = header_size + i * sec_desc_sz;
            let _pad = read_u32_le(data, desc_off, "SRAM")?;
            let off = read_u32_le(data, desc_off + 4, "SRAM")? as usize;
            let cnt = read_u32_le(data, desc_off + 8, "SRAM")? as usize;
            let stride = read_u32_le(data, desc_off + 12, "SRAM")? as usize;
            secs.push((off, cnt, stride));
        }

        // Section 0: Block table (stride >= 24)
        let blocks = parse_sram_blocks(data, secs[0])?;
        // Section 2: Bundle table (stride >= 32)
        let bundles = parse_sram_bundles(data, secs[2])?;
        // Sections 3, 4, 5: BDZ MPHF tables
        let (buckets, fingerprints, val_bundle_indices) =
            parse_sram_mphf(data, secs[3], secs[4], secs[5])?;

        Ok(Self {
            major_version,
            minor_version,
            seed1,
            blocks,
            bundles,
            buckets,
            fingerprints,
            val_bundle_indices,
        })
    }

    /// Reads and parses an `AsbV_*.bytes` (`SRAM`) file from disk.
    pub fn from_file(path: &Path) -> Result<Self, AsbError> {
        let data = fs::read(path).map_err(|e| AsbError::io(path, e))?;
        Self::parse(&data)
    }

    /// Performs an O(1) lookup for an exact-case relative asset path (e.g.,
    /// `"Story/Discussion/Mission/1030101/DS10301010201.playable"`).
    #[must_use]
    pub fn lookup_exact(&self, exact_path: &str) -> Option<BundleSlice> {
        let c3 = self.buckets.len();
        let c4 = self.fingerprints.len();
        if c3 == 0 || c4 == 0 {
            return None;
        }
        let key = xxh64(exact_path.as_bytes(), 0);
        let (a, b, c) = jenkins_lookup2_u64(key, self.seed1);
        let b0 = u64::from(self.buckets[(a as usize) % c3]);
        let b1 = u64::from(self.buckets[(b as usize) % c3]);
        let b2 = u64::from(self.buckets[(c as usize) % c3]);
        let idx = ((b0 + b1 + b2) % (c4 as u64)) as usize;

        if self.fingerprints.get(idx).copied() != Some((a, b)) {
            return None;
        }
        let bundle_idx = *self.val_bundle_indices.get(idx)? as usize;
        let bundle = self.bundles.get(bundle_idx)?;
        let block = self.blocks.get(bundle.block_idx as usize)?;
        Some(BundleSlice {
            bundle_id: bundle.bundle_id,
            block_filename: block.filename.clone(),
            block_md5: block.md5.to_hex(),
            block_offset: u64::from(bundle.block_offset),
            bundle_size: bundle.bundle_size as usize,
        })
    }

    /// Performs an O(1) lookup, normalizing backslashes and leading slashes while preserving case.
    #[must_use]
    pub fn lookup(&self, path: &str) -> Option<BundleSlice> {
        let trimmed = path.trim();
        if let Some(hit) = self.lookup_exact(trimmed) {
            return Some(hit);
        }
        let normalized = trimmed.replace('\\', "/");
        let stripped = normalized.trim_start_matches('/');
        if stripped != trimmed {
            return self.lookup_exact(stripped);
        }
        None
    }
}

/// Lightweight metadata resolved from `M_AsbV.bytes` / `M_BlockV.bytes` without reading the full
/// `AsbV` table (used for fast warm cache fingerprinting).
#[derive(Debug, Clone)]
pub struct ResolvedManifestPaths {
    /// Directory containing local `.block` files (`.../StreamingAssets/Asb/Windows`).
    pub asb_dir: PathBuf,
    /// Path to the `AsbV_*.bytes` manifest.
    pub asbv_path: PathBuf,
    /// MD5 hex string of `AsbV`.
    pub asbv_md5: String,
    /// Optional path to `BlockV_*.bytes`.
    pub blockv_path: Option<PathBuf>,
    /// MD5 hex string of `BlockV` (or empty if absent).
    pub blockv_md5: String,
    /// Optional fallback local `AsbV_*.bytes` path when using a CDN override manifest.
    pub fallback_local_asbv_path: Option<PathBuf>,
}

/// Loaded `AsbV` + optional `BlockV` manifests ready for bundle slice lookup.
#[derive(Debug, Clone)]
pub struct AsbManifests {
    /// Resolved paths and MD5 digests.
    pub paths: ResolvedManifestPaths,
    /// Primary `AsbV` (`SRAM`) manifest.
    pub sram: SramManifest,
    /// Optional fallback local `AsbV` manifest (used if a CDN manifest points to an un-downloaded
    /// `.block` that still exists in the local install).
    pub fallback_sram: Option<SramManifest>,
    /// Optional `BlockV` (`SRBM`) manifest.
    pub srbm: Option<SrbmManifest>,
}

impl ResolvedManifestPaths {
    /// Locates `AsbV` and `BlockV` paths and MD5 digests quickly by reading the 66-byte
    /// `M_AsbV.bytes` / `M_BlockV.bytes` `SRMI` pointers (or scanning directory filenames if
    /// `M_*` pointers are absent).
    pub fn discover(game_dir: &Path, cdn_asb_dir: Option<&Path>) -> Result<Self, AsbError> {
        let local_asb_dir = game_dir.join(ASB_WINDOWS_REL_PATH);
        if !local_asb_dir.is_dir() {
            return Err(AsbError::MissingPath {
                path: local_asb_dir,
            });
        }

        let (local_asbv_path, local_asbv_md5) = find_versioned_manifest(&local_asb_dir, "AsbV")?;
        let local_blockv = find_versioned_manifest(&local_asb_dir, "BlockV").ok();

        if let Some(cdn_dir) = cdn_asb_dir
            && cdn_dir.is_dir()
            && let Ok((cdn_asbv_path, cdn_asbv_md5)) = find_versioned_manifest(cdn_dir, "AsbV")
        {
            let cdn_blockv = find_versioned_manifest(cdn_dir, "BlockV")
                .ok()
                .or(local_blockv);
            let (blockv_path, blockv_md5) = match cdn_blockv {
                Some((p, m)) => (Some(p), m),
                None => (None, String::new()),
            };
            let fallback_local = if cdn_asbv_path == local_asbv_path {
                None
            } else {
                Some(local_asbv_path)
            };
            return Ok(Self {
                asb_dir: local_asb_dir,
                asbv_path: cdn_asbv_path,
                asbv_md5: cdn_asbv_md5,
                blockv_path,
                blockv_md5,
                fallback_local_asbv_path: fallback_local,
            });
        }

        let (blockv_path, blockv_md5) = match local_blockv {
            Some((p, m)) => (Some(p), m),
            None => (None, String::new()),
        };

        Ok(Self {
            asb_dir: local_asb_dir,
            asbv_path: local_asbv_path,
            asbv_md5: local_asbv_md5,
            blockv_path,
            blockv_md5,
            fallback_local_asbv_path: None,
        })
    }
}

impl AsbManifests {
    /// Loads `AsbV` (and optional `BlockV` / fallback local `AsbV`) from resolved paths.
    pub fn load(paths: ResolvedManifestPaths) -> Result<Self, AsbError> {
        let sram = SramManifest::from_file(&paths.asbv_path)?;
        let fallback_sram = match &paths.fallback_local_asbv_path {
            Some(p) => Some(SramManifest::from_file(p)?),
            None => None,
        };
        let block_manifest = match &paths.blockv_path {
            Some(p) => Some(SrbmManifest::from_file(p)?),
            None => None,
        };
        Ok(Self {
            paths,
            sram,
            fallback_sram,
            srbm: block_manifest,
        })
    }

    /// Looks up a bundle slice, checking that its `.block` file exists on disk (and falling back
    /// to local `AsbV` if a CDN override references a `.block` not present locally).
    #[must_use]
    pub fn lookup_on_disk(
        &self,
        path: &str,
        cdn_asb_dir: Option<&Path>,
    ) -> Option<(PathBuf, BundleSlice)> {
        if let Some(slice) = self.sram.lookup(path) {
            if let Some(cdn_dir) = cdn_asb_dir {
                let cdn_block = cdn_dir.join(&slice.block_filename);
                if cdn_block.is_file() {
                    return Some((cdn_block, slice));
                }
            }
            let local_block = self.paths.asb_dir.join(&slice.block_filename);
            if local_block.is_file() {
                return Some((local_block, slice));
            }
        }
        if let Some(fallback) = &self.fallback_sram
            && let Some(slice) = fallback.lookup(path)
        {
            let local_block = self.paths.asb_dir.join(&slice.block_filename);
            if local_block.is_file() {
                return Some((local_block, slice));
            }
        }
        None
    }
}

fn find_versioned_manifest(dir: &Path, prefix: &str) -> Result<(PathBuf, String), AsbError> {
    let pointer_path = dir.join(format!("M_{prefix}.bytes"));
    if pointer_path.is_file() {
        let srmi = SrmiManifest::from_file(&pointer_path)?;
        let target = dir.join(srmi.target_filename(prefix));
        if target.is_file() {
            return Ok((target, srmi.md5.to_hex()));
        }
    }

    // Fallback: locate `<prefix>_<md5>.bytes` directly inside `dir`.
    let expected_prefix = format!("{prefix}_");
    let mut matches: Vec<(PathBuf, String)> = Vec::new();
    let entries = fs::read_dir(dir).map_err(|e| AsbError::io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| AsbError::io(dir, e))?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if let Some(rest) = name_str.strip_prefix(&expected_prefix)
            && let Some(md5) = rest.strip_suffix(".bytes")
            && !md5.is_empty()
        {
            matches.push((entry.path(), md5.to_lowercase()));
        }
    }
    matches.sort_by(|a, b| a.0.cmp(&b.0));
    matches
        .into_iter()
        .next()
        .ok_or_else(|| AsbError::MissingPath {
            path: dir.join(format!("{prefix}_*.bytes")),
        })
}

type SramMphfTables = (Vec<u32>, Vec<(u32, u32)>, Vec<u32>);

fn parse_sram_blocks(
    data: &[u8],
    (o0, c0, st0): (usize, usize, usize),
) -> Result<Vec<SramBlockEntry>, AsbError> {
    check_section_bounds("SRAM", "section 0 (blocks)", o0, c0, st0, 24, data.len())?;
    let mut blocks = Vec::with_capacity(c0);
    for i in 0..c0 {
        let base = o0 + i * st0;
        let md5 = ByteHash16::from_le_bytes(read_bytes_16(data, base, "SRAM")?);
        let flags = read_u32_le(data, base + 16, "SRAM")?;
        let file_size = read_u32_le(data, base + 20, "SRAM")?;
        let filename = md5.to_block_filename();
        blocks.push(SramBlockEntry {
            md5,
            filename,
            flags,
            file_size,
        });
    }
    Ok(blocks)
}

fn parse_sram_bundles(
    data: &[u8],
    (o2, c2, st2): (usize, usize, usize),
) -> Result<Vec<SramBundleEntry>, AsbError> {
    check_section_bounds("SRAM", "section 2 (bundles)", o2, c2, st2, 32, data.len())?;
    let mut bundles = Vec::with_capacity(c2);
    for i in 0..c2 {
        let base = o2 + i * st2;
        bundles.push(SramBundleEntry {
            bundle_id: read_u32_le(data, base, "SRAM")?,
            block_idx: read_u32_le(data, base + 4, "SRAM")?,
            block_offset: read_u32_le(data, base + 8, "SRAM")?,
            bundle_size: read_u32_le(data, base + 12, "SRAM")?,
            crc1: read_u32_le(data, base + 16, "SRAM")?,
            crc2: read_u32_le(data, base + 20, "SRAM")?,
            dep_start: read_u32_le(data, base + 24, "SRAM")?,
            dep_cnt_flags: read_u32_le(data, base + 28, "SRAM")?,
        });
    }
    Ok(bundles)
}

fn parse_sram_mphf(
    data: &[u8],
    (o3, c3, st3): (usize, usize, usize),
    (o4, c4, st4): (usize, usize, usize),
    (o5, c5, st5): (usize, usize, usize),
) -> Result<SramMphfTables, AsbError> {
    check_section_bounds("SRAM", "section 3 (buckets)", o3, c3, st3, 4, data.len())?;
    let mut buckets = Vec::with_capacity(c3);
    for i in 0..c3 {
        buckets.push(read_u32_le(data, o3 + i * st3, "SRAM")?);
    }

    check_section_bounds(
        "SRAM",
        "section 4 (fingerprints)",
        o4,
        c4,
        st4,
        8,
        data.len(),
    )?;
    let mut fingerprints = Vec::with_capacity(c4);
    for i in 0..c4 {
        let base = o4 + i * st4;
        let a = read_u32_le(data, base, "SRAM")?;
        let b = read_u32_le(data, base + 4, "SRAM")?;
        fingerprints.push((a, b));
    }

    check_section_bounds("SRAM", "section 5 (values)", o5, c5, st5, 12, data.len())?;
    let mut val_bundle_indices = Vec::with_capacity(c5);
    for i in 0..c5 {
        val_bundle_indices.push(read_u32_le(data, o5 + i * st5, "SRAM")?);
    }

    Ok((buckets, fingerprints, val_bundle_indices))
}

fn check_section_bounds(
    kind: &'static str,
    name: &str,
    offset: usize,
    count: usize,
    stride: usize,
    min_stride: usize,
    total_len: usize,
) -> Result<(), AsbError> {
    if stride < min_stride {
        return Err(AsbError::InvalidManifest {
            kind,
            detail: format!("{name}: stride {stride} < minimum {min_stride}"),
        });
    }
    let byte_len = count
        .checked_mul(stride)
        .ok_or_else(|| AsbError::InvalidManifest {
            kind,
            detail: format!("{name}: size overflow"),
        })?;
    let end = offset
        .checked_add(byte_len)
        .ok_or_else(|| AsbError::InvalidManifest {
            kind,
            detail: format!("{name}: end offset overflow"),
        })?;
    if end > total_len {
        return Err(AsbError::InvalidManifest {
            kind,
            detail: format!("{name}: out of bounds ({end} > {total_len})"),
        });
    }
    Ok(())
}

fn read_u16_be(data: &[u8], off: usize, kind: &'static str) -> Result<u16, AsbError> {
    let slice = data
        .get(off..off + 2)
        .ok_or_else(|| AsbError::InvalidManifest {
            kind,
            detail: format!("unexpected EOF reading u16 BE at {off}"),
        })?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u16_le(data: &[u8], off: usize, kind: &'static str) -> Result<u16, AsbError> {
    let slice = data
        .get(off..off + 2)
        .ok_or_else(|| AsbError::InvalidManifest {
            kind,
            detail: format!("unexpected EOF reading u16 LE at {off}"),
        })?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(data: &[u8], off: usize, kind: &'static str) -> Result<u32, AsbError> {
    let slice = data
        .get(off..off + 4)
        .ok_or_else(|| AsbError::InvalidManifest {
            kind,
            detail: format!("unexpected EOF reading u32 LE at {off}"),
        })?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(data: &[u8], off: usize, kind: &'static str) -> Result<u64, AsbError> {
    let slice = data
        .get(off..off + 8)
        .ok_or_else(|| AsbError::InvalidManifest {
            kind,
            detail: format!("unexpected EOF reading u64 LE at {off}"),
        })?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_bytes_16(data: &[u8], off: usize, kind: &'static str) -> Result<[u8; 16], AsbError> {
    let slice = data
        .get(off..off + 16)
        .ok_or_else(|| AsbError::InvalidManifest {
            kind,
            detail: format!("unexpected EOF reading 16 bytes at {off}"),
        })?;
    let mut out = [0u8; 16];
    out.copy_from_slice(slice);
    Ok(out)
}
