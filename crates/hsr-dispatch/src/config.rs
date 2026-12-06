//! Local game bootstrap config parsers (`BinaryVersion.bytes` and `ClientConfig.bytes`).
//!
//! Both files reside under `StarRail_Data/StreamingAssets/` and use the big-endian
//! `ByteBuffer` wire layout (`u16 BE` length-prefixed UTF-8 strings, `u32 BE` array counts,
//! `u8` booleans, and big-endian integers).

use crate::error::DispatchError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Parsed `BinaryVersion.bytes` (`RPG.GameCore.VersionData`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryVersion {
    /// Build branch name (e.g. `"V4.7Live"`).
    pub branch: String,
    /// Local client revision number (e.g. `17006872`).
    pub revision: u32,
    /// Client major version (e.g. `4`).
    pub major_version: u32,
    /// Client minor version (e.g. `7`).
    pub minor_version: u32,
    /// Client patch version (e.g. `0`).
    pub patch_version: u32,
    /// 5 subsystem version triples (`15 × u32 BE`).
    pub asset_version: [u32; 15],
    /// Build timestamp string (e.g. `"20261029-0524"`).
    pub time: String,
    /// Package type (e.g. `"PROD"`).
    pub pak_type: String,
    /// Optional package type detail string.
    pub pak_type_detail: String,
    /// Startup asset label (`"StartAsset"`).
    pub start_asset: String,
    /// Startup design-data label (`"StartDesignData"`).
    pub start_design: String,
    /// 10-character hex `DispatchSeed` required by `query_gateway`.
    pub dispatch_seed: String,
    /// Full build identifier (5th `-`-delimited component is the dispatch `version` string).
    pub build_id: String,
    /// 32-character hex asset resource MD5 (not `dispatch_seed`).
    pub asset_res_md5: String,
    /// `GameCore` revision number.
    pub game_core_version: u32,
    /// Whether excluded assets are enabled.
    pub is_enable_exclude_asset: bool,
    /// Optional `PlayStation` SDK client identifier.
    pub sdk_ps_client_id: String,
}

impl BinaryVersion {
    /// Parses `BinaryVersion.bytes` from raw big-endian bytes with strict EOF checking.
    pub fn parse(bytes: &[u8]) -> Result<Self, DispatchError> {
        let mut r = BigEndianReader::new(bytes, "BinaryVersion.bytes");
        let branch = r.read_str()?;
        let revision = r.read_u32()?;
        let major_version = r.read_u32()?;
        let minor_version = r.read_u32()?;
        let patch_version = r.read_u32()?;

        let mut asset_version = [0u32; 15];
        for slot in &mut asset_version {
            *slot = r.read_u32()?;
        }

        let time = r.read_str()?;
        let pak_type = r.read_str()?;
        let pak_type_detail = r.read_str()?;
        let start_asset = r.read_str()?;
        let start_design = r.read_str()?;
        let dispatch_seed = r.read_str()?;
        let build_id = r.read_str()?;
        let asset_res_md5 = r.read_str()?;
        let game_core_version = r.read_u32()?;
        let is_enable_exclude_asset = r.read_bool()?;
        let sdk_ps_client_id = r.read_str()?;
        r.ensure_eof()?;

        Ok(Self {
            branch,
            revision,
            major_version,
            minor_version,
            patch_version,
            asset_version,
            time,
            pak_type,
            pak_type_detail,
            start_asset,
            start_design,
            dispatch_seed,
            build_id,
            asset_res_md5,
            game_core_version,
            is_enable_exclude_asset,
            sdk_ps_client_id,
        })
    }

    /// Loads and parses `BinaryVersion.bytes` from a game installation directory (or directly from
    /// a `StreamingAssets` directory).
    pub fn load_from_game_dir(game_dir: impl AsRef<Path>) -> Result<Self, DispatchError> {
        let path = resolve_streaming_assets_dir(game_dir.as_ref()).join("BinaryVersion.bytes");
        let bytes = std::fs::read(&path).map_err(|source| DispatchError::Io { path, source })?;
        Self::parse(&bytes)
    }

    /// Derives the `version` query string sent to `query_dispatch` and `query_gateway`
    /// (e.g. `"OSPRODWin4.7.0"`).
    ///
    /// Primary source is the 5th `-`-separated field of [`Self::build_id`]; falls back to
    /// `{OS|CN}{pak_type}Win{major}.{minor}.{patch}` using `client_config.script_defines`.
    #[must_use]
    pub fn dispatch_version(&self, client_config: &ClientConfig) -> String {
        if let Some(part) = self.dispatch_version_from_build_id() {
            return part.to_owned();
        }
        let prefix = if client_config.script_defines.contains("OVERSEA_BUILD") {
            "OS"
        } else {
            "CN"
        };
        format!(
            "{prefix}{}Win{}.{}.{}",
            self.pak_type, self.major_version, self.minor_version, self.patch_version
        )
    }

    /// Extracts the 5th `-`-delimited component of [`Self::build_id`] if non-empty.
    #[must_use]
    pub fn dispatch_version_from_build_id(&self) -> Option<&str> {
        self.build_id.split('-').nth(4).filter(|s| !s.is_empty())
    }

    /// Derives the dispatch `version` string using [`Self::build_id`] alone, falling back to
    /// inferring `"OS"` vs `"CN"` from `build_id` when [`ClientConfig`] is not supplied.
    #[must_use]
    pub fn dispatch_version_best_effort(&self) -> String {
        if let Some(part) = self.dispatch_version_from_build_id() {
            return part.to_owned();
        }
        let prefix = if self.build_id.contains("OS") {
            "OS"
        } else {
            "CN"
        };
        format!(
            "{prefix}{}Win{}.{}.{}",
            self.pak_type, self.major_version, self.minor_version, self.patch_version
        )
    }

    /// Returns the semantic client version string `"{major}.{minor}.{patch}"`.
    #[must_use]
    pub fn client_version_string(&self) -> String {
        format!(
            "{}.{}.{}",
            self.major_version, self.minor_version, self.patch_version
        )
    }
}

/// Parsed `ClientConfig.bytes` (`RPG.Client.ClientStartupConfig`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientConfig {
    /// Channel name (e.g. `"OverSeaLive"`).
    pub channel_name: String,
    /// Application bundle identifier (e.g. `"com.HoYoverse.hkrpgoversea"`).
    pub bundle_identifier: String,
    /// Product display name (e.g. `"Star Rail"`).
    pub product_name: String,
    /// Compile-time script defines (e.g. `"OVERSEA_BUILD"`).
    pub script_defines: String,
    /// Ordered global `/query_dispatch` endpoints (primary -> backup).
    pub global_dispatch_url_list: Vec<String>,
    /// Optional origin test dispatch URL list.
    pub origin_test_global_dispatch_url_list: Vec<String>,
    /// Optional origin CB dispatch URL list.
    pub origin_cb_global_dispatch_url_list: Vec<String>,
    /// Optional origin live dispatch URL list.
    pub origin_live_global_dispatch_url_list: Vec<String>,
    /// Signed default server index (`i32 BE`).
    pub default_server_index: i32,
}

impl ClientConfig {
    /// Parses `ClientConfig.bytes` from raw big-endian bytes with strict EOF checking.
    pub fn parse(bytes: &[u8]) -> Result<Self, DispatchError> {
        let mut r = BigEndianReader::new(bytes, "ClientConfig.bytes");
        let channel_name = r.read_str()?;
        let bundle_identifier = r.read_str()?;
        let product_name = r.read_str()?;
        let script_defines = r.read_str()?;
        let global_dispatch_url_list = r.read_str_list()?;
        let origin_test_global_dispatch_url_list = r.read_str_list()?;
        let origin_cb_global_dispatch_url_list = r.read_str_list()?;
        let origin_live_global_dispatch_url_list = r.read_str_list()?;
        let default_server_index = r.read_i32()?;
        r.ensure_eof()?;

        Ok(Self {
            channel_name,
            bundle_identifier,
            product_name,
            script_defines,
            global_dispatch_url_list,
            origin_test_global_dispatch_url_list,
            origin_cb_global_dispatch_url_list,
            origin_live_global_dispatch_url_list,
            default_server_index,
        })
    }

    /// Loads and parses `ClientConfig.bytes` from a game installation directory (or directly from
    /// a `StreamingAssets` directory).
    pub fn load_from_game_dir(game_dir: impl AsRef<Path>) -> Result<Self, DispatchError> {
        let path = resolve_streaming_assets_dir(game_dir.as_ref()).join("ClientConfig.bytes");
        let bytes = std::fs::read(&path).map_err(|source| DispatchError::Io { path, source })?;
        Self::parse(&bytes)
    }
}

/// Resolves `<game_dir>/StarRail_Data/StreamingAssets`, or returns `game_dir` directly if it
/// already contains `BinaryVersion.bytes` or `ClientConfig.bytes`.
#[must_use]
pub(crate) fn resolve_streaming_assets_dir(game_dir: &Path) -> PathBuf {
    if game_dir.join("BinaryVersion.bytes").is_file()
        || game_dir.join("ClientConfig.bytes").is_file()
    {
        return game_dir.to_path_buf();
    }
    game_dir.join("StarRail_Data").join("StreamingAssets")
}

// ---------------------------------------------------------------------------
// Internal big-endian cursor reader
// ---------------------------------------------------------------------------

struct BigEndianReader<'a> {
    data: &'a [u8],
    pos: usize,
    context: &'static str,
}

impl<'a> BigEndianReader<'a> {
    const fn new(data: &'a [u8], context: &'static str) -> Self {
        Self {
            data,
            pos: 0,
            context,
        }
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], DispatchError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(DispatchError::UnexpectedEof {
                context: self.context,
                offset: self.pos,
                needed: n,
                len: self.data.len(),
            })?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or(DispatchError::UnexpectedEof {
                context: self.context,
                offset: self.pos,
                needed: n,
                len: self.data.len(),
            })?;
        self.pos = end;
        Ok(slice)
    }

    fn read_bool(&mut self) -> Result<bool, DispatchError> {
        let b = self.read_bytes(1)?[0];
        Ok(b != 0)
    }

    fn read_u16(&mut self) -> Result<u16, DispatchError> {
        let s = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, DispatchError> {
        let s = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, DispatchError> {
        let s = self.read_bytes(4)?;
        Ok(i32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_str(&mut self) -> Result<String, DispatchError> {
        let len = usize::from(self.read_u16()?);
        let offset = self.pos;
        let bytes = self.read_bytes(len)?;
        let s = std::str::from_utf8(bytes).map_err(|source| DispatchError::InvalidUtf8 {
            context: self.context,
            offset,
            source,
        })?;
        Ok(s.to_owned())
    }

    fn read_str_list(&mut self) -> Result<Vec<String>, DispatchError> {
        let count = self.read_u32()? as usize;
        // Each string occupies at least 2 bytes (u16 length prefix); prevent OOM on corrupt inputs.
        let max_possible = (self.data.len().saturating_sub(self.pos)) / 2;
        if count > max_possible {
            return Err(DispatchError::UnexpectedEof {
                context: self.context,
                offset: self.pos,
                needed: count.saturating_mul(2),
                len: self.data.len(),
            });
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(self.read_str()?);
        }
        Ok(out)
    }

    fn ensure_eof(&self) -> Result<(), DispatchError> {
        if self.pos != self.data.len() {
            return Err(DispatchError::TrailingBytes {
                context: self.context,
                read: self.pos,
                len: self.data.len(),
            });
        }
        Ok(())
    }
}
