//! Minimal hand-rolled Safe-Rust Protobuf wire decoder for `query_dispatch`
//! and `query_gateway` responses.

use crate::error::DispatchError;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

/// Single region entry in a `query_dispatch` response (`field 4`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RegionInfo {
    /// Region identifier (field 1, e.g. `"prod_official_asia"`).
    pub name: String,
    /// Primary `/query_gateway` URL (field 3).
    pub dispatch_url: String,
    /// Environment type string (field 4, e.g. `"2"`).
    pub env_type: String,
    /// Display name (field 5, e.g. `"Asia"`).
    pub display_name: String,
    /// Backup `/query_gateway` URL (field 7, e.g. `dp02`).
    pub dispatch_url_backup: String,
}

impl RegionInfo {
    /// Decodes a `RegionInfo` embedded protobuf message.
    pub fn decode(bytes: &[u8]) -> Result<Self, DispatchError> {
        let mut info = Self::default();
        let mut r = ProtoReader::new(bytes);
        while !r.is_eof() {
            let (field_num, wire_type) = r.read_tag()?;
            match (field_num, wire_type) {
                (1, 2) => info.name = r.read_string("RegionInfo.name")?,
                (3, 2) => info.dispatch_url = r.read_string("RegionInfo.dispatch_url")?,
                (4, 2) => info.env_type = r.read_string("RegionInfo.env_type")?,
                (5, 2) => info.display_name = r.read_string("RegionInfo.display_name")?,
                (7, 2) => {
                    info.dispatch_url_backup = r.read_string("RegionInfo.dispatch_url_backup")?;
                }
                (_, wt) => r.skip_value(wt)?,
            }
        }
        Ok(info)
    }

    /// Returns candidate gateway URLs in failover order (primary then backup, non-empty only).
    #[must_use]
    pub fn gateway_urls(&self) -> Vec<&str> {
        let mut urls = Vec::with_capacity(2);
        if !self.dispatch_url.is_empty() {
            urls.push(self.dispatch_url.as_str());
        }
        if !self.dispatch_url_backup.is_empty() && self.dispatch_url_backup != self.dispatch_url {
            urls.push(self.dispatch_url_backup.as_str());
        }
        urls
    }
}

/// Decoded `query_dispatch` Protobuf response.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DispatchResponse {
    /// Return code (field 1; `0` when omitted or successful).
    pub retcode: i64,
    /// Optional status/error message (field 2).
    pub msg: String,
    /// Available regions (repeated field 4).
    pub regions: Vec<RegionInfo>,
}

impl DispatchResponse {
    /// Decodes a `DispatchResponse` from raw protobuf bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, DispatchError> {
        let mut resp = Self::default();
        let mut r = ProtoReader::new(bytes);
        while !r.is_eof() {
            let (field_num, wire_type) = r.read_tag()?;
            match (field_num, wire_type) {
                (1, 0) => resp.retcode = i64::from_ne_bytes(r.read_varint()?.to_ne_bytes()),
                (2, 2) => resp.msg = r.read_string("DispatchResponse.msg")?,
                (4, 2) => {
                    let slice = r.read_len_delimited()?;
                    resp.regions.push(RegionInfo::decode(slice)?);
                }
                (_, wt) => r.skip_value(wt)?,
            }
        }
        Ok(resp)
    }

    /// Decodes a Base64-encoded `query_dispatch` response body.
    pub fn decode_base64(b64: &str) -> Result<Self, DispatchError> {
        let raw = decode_base64_body(b64)?;
        Self::decode(&raw)
    }
}

/// Decoded `query_gateway` Protobuf response (`RPG.Client.ServerDispatchData`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GatewayResponse {
    /// `DesignData` CDN base URL (`_DesignDataBundleVersionUpdateUrl`, field 5).
    pub ex_resource_url: String,
    /// `AssetBundle` CDN base URL (field 6).
    pub asset_bundle_url: String,
    /// `Lua` CDN base URL (field 7).
    pub lua_url: String,
    /// Server return code (field 12; `0` when omitted or successful).
    pub retcode: i64,
    /// Optional server error message (field 13).
    pub msg: String,
    /// Region name (field 14).
    pub name: String,
    /// Whether `DesignData` hot updates are enabled (field 15).
    pub enable_design_data_update: bool,
}

impl GatewayResponse {
    /// Decodes a `GatewayResponse` from raw protobuf bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, DispatchError> {
        let mut resp = Self::default();
        let mut r = ProtoReader::new(bytes);
        while !r.is_eof() {
            let (field_num, wire_type) = r.read_tag()?;
            match (field_num, wire_type) {
                (5, 2) => {
                    resp.ex_resource_url = r.read_string("GatewayResponse.ex_resource_url")?;
                }
                (6, 2) => {
                    resp.asset_bundle_url = r.read_string("GatewayResponse.asset_bundle_url")?;
                }
                (7, 2) => resp.lua_url = r.read_string("GatewayResponse.lua_url")?,
                (12, 0) => resp.retcode = i64::from_ne_bytes(r.read_varint()?.to_ne_bytes()),
                (13, 2) => resp.msg = r.read_string("GatewayResponse.msg")?,
                (14, 2) => resp.name = r.read_string("GatewayResponse.name")?,
                (15, 0) => resp.enable_design_data_update = r.read_varint()? != 0,
                (_, wt) => r.skip_value(wt)?,
            }
        }
        Ok(resp)
    }

    /// Decodes a Base64-encoded `query_gateway` response body.
    pub fn decode_base64(b64: &str) -> Result<Self, DispatchError> {
        let raw = decode_base64_body(b64)?;
        Self::decode(&raw)
    }
}

/// Strips ASCII whitespace and decodes standard Base64.
fn decode_base64_body(input: &str) -> Result<Vec<u8>, DispatchError> {
    let trimmed = input.trim();
    if trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        let compact: Vec<u8> = trimmed
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
        Ok(STANDARD.decode(compact)?)
    } else {
        Ok(STANDARD.decode(trimmed)?)
    }
}

// ---------------------------------------------------------------------------
// Minimal Protobuf wire reader (varint, 64-bit, length-delimited, 32-bit)
// ---------------------------------------------------------------------------

struct ProtoReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ProtoReader<'a> {
    const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn read_varint(&mut self) -> Result<u64, DispatchError> {
        let mut value: u64 = 0;
        let mut shift: u32 = 0;
        for _ in 0..10 {
            let byte = *self.buf.get(self.pos).ok_or_else(|| {
                DispatchError::InvalidProtobuf(format!(
                    "unexpected EOF reading varint at offset {}",
                    self.pos
                ))
            })?;
            self.pos += 1;
            if shift == 63 && byte > 1 {
                return Err(DispatchError::InvalidProtobuf(format!(
                    "varint overflow at offset {}",
                    self.pos - 1
                )));
            }
            value |= u64::from(byte & 0x7F) << shift;
            if (byte & 0x80) == 0 {
                return Ok(value);
            }
            shift += 7;
        }
        Err(DispatchError::InvalidProtobuf(format!(
            "varint exceeded 10 bytes at offset {}",
            self.pos
        )))
    }

    fn read_tag(&mut self) -> Result<(u32, u8), DispatchError> {
        let tag = self.read_varint()?;
        let field_num = u32::try_from(tag >> 3).map_err(|_| {
            DispatchError::InvalidProtobuf(format!("field number out of range: {}", tag >> 3))
        })?;
        if field_num == 0 {
            return Err(DispatchError::InvalidProtobuf(
                "invalid protobuf field number 0".to_owned(),
            ));
        }
        let wire_type = (tag & 0x07) as u8;
        Ok((field_num, wire_type))
    }

    fn read_len_delimited(&mut self) -> Result<&'a [u8], DispatchError> {
        let len_u64 = self.read_varint()?;
        let len = usize::try_from(len_u64).map_err(|_| {
            DispatchError::InvalidProtobuf(format!("length-delimited size overflow: {len_u64}"))
        })?;
        let end = self.pos.checked_add(len).ok_or_else(|| {
            DispatchError::InvalidProtobuf(format!(
                "length-delimited offset overflow at {}",
                self.pos
            ))
        })?;
        let slice = self.buf.get(self.pos..end).ok_or_else(|| {
            DispatchError::InvalidProtobuf(format!(
                "truncated length-delimited field at offset {} (needed {len}, len {})",
                self.pos,
                self.buf.len()
            ))
        })?;
        self.pos = end;
        Ok(slice)
    }

    fn read_string(&mut self, context: &'static str) -> Result<String, DispatchError> {
        let offset = self.pos;
        let bytes = self.read_len_delimited()?;
        let s = std::str::from_utf8(bytes).map_err(|source| DispatchError::InvalidUtf8 {
            context,
            offset,
            source,
        })?;
        Ok(s.to_owned())
    }

    fn skip_fixed(&mut self, n: usize) -> Result<(), DispatchError> {
        let end = self.pos.checked_add(n).ok_or_else(|| {
            DispatchError::InvalidProtobuf(format!("fixed skip overflow at {}", self.pos))
        })?;
        if end > self.buf.len() {
            return Err(DispatchError::InvalidProtobuf(format!(
                "truncated fixed-{n} field at offset {} (len {})",
                self.pos,
                self.buf.len()
            )));
        }
        self.pos = end;
        Ok(())
    }

    fn skip_value(&mut self, wire_type: u8) -> Result<(), DispatchError> {
        match wire_type {
            0 => {
                let _ = self.read_varint()?;
                Ok(())
            }
            1 => self.skip_fixed(8),
            2 => {
                let _ = self.read_len_delimited()?;
                Ok(())
            }
            5 => self.skip_fixed(4),
            other => Err(DispatchError::InvalidProtobuf(format!(
                "unsupported protobuf wire type {other} at offset {}",
                self.pos
            ))),
        }
    }
}
