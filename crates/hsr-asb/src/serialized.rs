//! Minimal Unity `SerializedFile` (v17–v22, primarily v21 with `enable_type_tree = 0`) parser
//! resolving local `ClassID = 115` (`MonoScript`) class names and `ClassID = 114` (`MonoBehaviour`)
//! body byte ranges.

use std::collections::HashMap;

use crate::error::AsbError;

/// Safe little-endian binary cursor for Unity `SerializedFile` object bodies.
#[derive(Debug, Clone)]
pub(crate) struct BinCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BinCursor<'a> {
    #[must_use]
    pub(crate) const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    #[must_use]
    pub(crate) const fn pos(&self) -> usize {
        self.pos
    }

    #[must_use]
    pub(crate) const fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    #[must_use]
    pub(crate) const fn is_eof(&self) -> bool {
        self.pos == self.buf.len()
    }

    pub(crate) fn align4(&mut self) {
        self.pos = (self.pos + 3) & !3;
    }

    pub(crate) fn skip(&mut self, n: usize) -> Option<()> {
        let next = self.pos.checked_add(n)?;
        if next > self.buf.len() {
            return None;
        }
        self.pos = next;
        Some(())
    }

    pub(crate) fn bool4(&mut self) -> Option<bool> {
        let b = *self.buf.get(self.pos)?;
        self.skip(4)?;
        Some(b != 0)
    }

    pub(crate) fn read_i32(&mut self) -> Option<i32> {
        let s = self.buf.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    pub(crate) fn read_u32(&mut self) -> Option<u32> {
        let s = self.buf.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    pub(crate) fn read_i64(&mut self) -> Option<i64> {
        let s = self.buf.get(self.pos..self.pos + 8)?;
        self.pos += 8;
        Some(i64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    pub(crate) fn read_u64(&mut self) -> Option<u64> {
        let s = self.buf.get(self.pos..self.pos + 8)?;
        self.pos += 8;
        Some(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    pub(crate) fn read_f32(&mut self) -> Option<f32> {
        let s = self.buf.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    pub(crate) fn read_f64(&mut self) -> Option<f64> {
        let s = self.buf.get(self.pos..self.pos + 8)?;
        self.pos += 8;
        Some(f64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    pub(crate) fn unity_str(&mut self) -> Option<String> {
        let len_i32 = self.read_i32()?;
        let len = usize::try_from(len_i32).ok()?;
        if len > self.remaining() {
            return None;
        }
        let s = String::from_utf8_lossy(&self.buf[self.pos..self.pos + len]).into_owned();
        self.pos += len;
        self.align4();
        Some(s)
    }

    pub(crate) fn pptr(&mut self) -> Option<(i32, i64)> {
        let file_id = self.read_i32()?;
        let path_id = self.read_i64()?;
        Some((file_id, path_id))
    }

    pub(crate) fn skip_anim_curve(&mut self) -> Option<()> {
        let kcnt_i32 = self.read_i32()?;
        let kcnt = usize::try_from(kcnt_i32).ok()?;
        if kcnt > 100_000 {
            return None;
        }
        let kf_bytes = kcnt.checked_mul(28)?;
        self.skip(kf_bytes)?;
        self.skip(12)?; // m_PreInfinity, m_PostInfinity, m_RotationOrder
        Some(())
    }
}

/// Extracted `MonoBehaviour` object slice inside a `SerializedFile`.
#[derive(Debug, Clone)]
pub(crate) struct MonoBehaviourObject {
    /// Object `pathID` within the `SerializedFile`.
    pub(crate) path_id: i64,
    /// `m_Script.m_PathID` referencing a local `ClassID = 115` (`MonoScript`) object.
    pub(crate) script_path_id: i64,
    /// Start offset of subclass fields (after `MonoBehaviour` header + `m_Name`).
    pub(crate) body_start: usize,
    /// Exclusive end offset of the object in the `SerializedFile` buffer.
    pub(crate) body_end: usize,
}

/// Parsed object index of a Unity `SerializedFile` CAB.
#[derive(Debug, Clone)]
pub(crate) struct ParsedSerializedFile {
    /// Map of local `MonoScript` `pathID` -> fully qualified C# class name (`Namespace.ClassName`).
    pub(crate) scripts: HashMap<i64, String>,
    /// All `MonoBehaviour` objects (`ClassID = 114`) in table order.
    pub(crate) mono_behaviours: Vec<MonoBehaviourObject>,
}

/// Parses a Unity `SerializedFile` buffer (`v17..=v22`, little-endian object data) and collects
/// local `MonoScript` definitions and `MonoBehaviour` body slices.
pub(crate) fn parse_serialized_file(cab: &[u8]) -> Result<ParsedSerializedFile, AsbError> {
    if cab.len() < 20 {
        return Err(AsbError::InvalidSerializedFile {
            detail: format!("truncated header: {} bytes", cab.len()),
        });
    }

    let version = read_u32_be(cab, 8)?;
    let mut data_off = read_u32_be(cab, 12)? as usize;
    let mut big_endian = cab[16];
    let mut p = 20usize;

    if version >= 22 {
        if cab.len() < p + 32 {
            return Err(AsbError::InvalidSerializedFile {
                detail: "truncated v22+ extended header".to_string(),
            });
        }
        data_off = read_u64_be(cab, p + 16)? as usize;
        big_endian = cab[p + 24];
        p += 32;
    }

    if big_endian != 0 {
        return Err(AsbError::InvalidSerializedFile {
            detail: "big-endian SerializedFile bodies are not supported".to_string(),
        });
    }

    // Unity version string (NUL-terminated)
    let tail = cab
        .get(p..)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: "truncated before unity version string".to_string(),
        })?;
    let nul_pos =
        tail.iter()
            .position(|&b| b == 0)
            .ok_or_else(|| AsbError::InvalidSerializedFile {
                detail: "unterminated unity version string".to_string(),
            })?;
    p += nul_pos + 1;

    // target_platform (i32 LE) + enable_type_tree (u8)
    p = p
        .checked_add(4)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: "offset overflow reading target_platform".to_string(),
        })?;
    let enable_type_tree = *cab.get(p).ok_or_else(|| AsbError::InvalidSerializedFile {
        detail: "truncated reading enable_type_tree".to_string(),
    })?;
    p += 1;

    let (class_ids, next_p) = parse_type_table(cab, p, version, enable_type_tree)?;
    let (scripts, mono_behaviours) =
        parse_object_table(cab, next_p, version, data_off, &class_ids)?;

    Ok(ParsedSerializedFile {
        scripts,
        mono_behaviours,
    })
}

fn parse_type_table(
    cab: &[u8],
    mut p: usize,
    version: u32,
    enable_type_tree: u8,
) -> Result<(Vec<i32>, usize), AsbError> {
    let type_count_i32 = read_i32_le(cab, p)?;
    p += 4;
    let type_count =
        usize::try_from(type_count_i32).map_err(|_| AsbError::InvalidSerializedFile {
            detail: format!("negative type count {type_count_i32}"),
        })?;

    let mut class_ids = Vec::with_capacity(type_count);
    for _ in 0..type_count {
        let cid = read_i32_le(cab, p)?;
        // class_id (4) + is_stripped_type (1) + script_type_index (2) = 7 bytes
        p = advance_checked(p, 7, cab.len())?;
        if cid == 114 {
            // script_id hash (16 bytes)
            p = advance_checked(p, 16, cab.len())?;
        }
        // old_type_hash (16 bytes)
        p = advance_checked(p, 16, cab.len())?;

        if enable_type_tree != 0 {
            p = skip_type_tree(cab, p, version)?;
        }
        class_ids.push(cid);
    }
    Ok((class_ids, p))
}

fn skip_type_tree(cab: &[u8], mut p: usize, version: u32) -> Result<usize, AsbError> {
    let node_cnt =
        usize::try_from(read_i32_le(cab, p)?).map_err(|_| AsbError::InvalidSerializedFile {
            detail: "negative type tree node count".to_string(),
        })?;
    let str_sz =
        usize::try_from(read_i32_le(cab, p + 4)?).map_err(|_| AsbError::InvalidSerializedFile {
            detail: "negative type tree string buffer size".to_string(),
        })?;
    let node_stride = if version >= 19 { 32 } else { 24 };
    let tree_bytes = 8usize
        .checked_add(node_cnt.checked_mul(node_stride).ok_or_else(|| {
            AsbError::InvalidSerializedFile {
                detail: "type tree size overflow".to_string(),
            }
        })?)
        .and_then(|v| v.checked_add(str_sz))
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: "type tree byte length overflow".to_string(),
        })?;
    p = advance_checked(p, tree_bytes, cab.len())?;

    if version >= 21 {
        let dep_cnt =
            usize::try_from(read_i32_le(cab, p)?).map_err(|_| AsbError::InvalidSerializedFile {
                detail: "negative type dependency count".to_string(),
            })?;
        let dep_bytes =
            4usize
                .checked_add(dep_cnt.checked_mul(4).ok_or_else(|| {
                    AsbError::InvalidSerializedFile {
                        detail: "type dependency size overflow".to_string(),
                    }
                })?)
                .ok_or_else(|| AsbError::InvalidSerializedFile {
                    detail: "type dependency length overflow".to_string(),
                })?;
        p = advance_checked(p, dep_bytes, cab.len())?;
    }
    Ok(p)
}

fn parse_object_table(
    cab: &[u8],
    mut p: usize,
    version: u32,
    data_off: usize,
    class_ids: &[i32],
) -> Result<(HashMap<i64, String>, Vec<MonoBehaviourObject>), AsbError> {
    let obj_count_i32 = read_i32_le(cab, p)?;
    p += 4;
    let obj_count =
        usize::try_from(obj_count_i32).map_err(|_| AsbError::InvalidSerializedFile {
            detail: format!("negative object count {obj_count_i32}"),
        })?;

    let mut scripts = HashMap::new();
    let mut mono_behaviours = Vec::new();

    for _ in 0..obj_count {
        p = (p + 3) & !3;
        let path_id = read_i64_le(cab, p)?;
        p = advance_checked(p, 8, cab.len())?;

        let byte_start = if version >= 22 {
            let v = read_u64_le(cab, p)? as usize;
            p = advance_checked(p, 8, cab.len())?;
            v
        } else {
            let v = read_u32_le(cab, p)? as usize;
            p = advance_checked(p, 4, cab.len())?;
            v
        };
        let byte_size = read_u32_le(cab, p)? as usize;
        let type_idx_i32 = read_i32_le(cab, p + 4)?;
        p = advance_checked(p, 8, cab.len())?;

        let type_idx =
            usize::try_from(type_idx_i32).map_err(|_| AsbError::InvalidSerializedFile {
                detail: format!("negative object type index {type_idx_i32}"),
            })?;
        let Some(&cid) = class_ids.get(type_idx) else {
            return Err(AsbError::InvalidSerializedFile {
                detail: format!(
                    "object type index {type_idx} out of range (types={})",
                    class_ids.len()
                ),
            });
        };

        let Some(abs_start) = data_off.checked_add(byte_start) else {
            continue;
        };
        let Some(abs_end) = abs_start.checked_add(byte_size) else {
            continue;
        };
        let Some(obj_slice) = cab.get(abs_start..abs_end) else {
            continue;
        };

        if cid == 115 {
            let mut cur = BinCursor::new(obj_slice);
            let _name = cur.unity_str();
            let _exec_order = cur.read_i32();
            let _prop_hash = cur.skip(16);
            if let (Some(class_name), Some(namespace)) = (cur.unity_str(), cur.unity_str()) {
                let full_name = if namespace.is_empty() {
                    class_name
                } else {
                    format!("{namespace}.{class_name}")
                };
                scripts.insert(path_id, full_name);
            }
        } else if cid == 114 && obj_slice.len() >= 28 {
            let mut cur = BinCursor::new(obj_slice);
            let _game_object = cur.pptr();
            let _enabled = cur.read_u32();
            if let Some((script_file_id, script_path_id)) = cur.pptr()
                && script_file_id == 0
                && cur.unity_str().is_some()
            {
                mono_behaviours.push(MonoBehaviourObject {
                    path_id,
                    script_path_id,
                    body_start: abs_start + cur.pos(),
                    body_end: abs_end,
                });
            }
        }
    }

    Ok((scripts, mono_behaviours))
}

fn advance_checked(pos: usize, delta: usize, len: usize) -> Result<usize, AsbError> {
    let next = pos
        .checked_add(delta)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: "SerializedFile cursor overflow".to_string(),
        })?;
    if next > len {
        return Err(AsbError::InvalidSerializedFile {
            detail: format!("SerializedFile truncated ({next} > {len})"),
        });
    }
    Ok(next)
}

fn read_u32_be(data: &[u8], off: usize) -> Result<u32, AsbError> {
    let s = data
        .get(off..off + 4)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: format!("truncated reading u32 BE at {off}"),
        })?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64_be(data: &[u8], off: usize) -> Result<u64, AsbError> {
    let s = data
        .get(off..off + 8)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: format!("truncated reading u64 BE at {off}"),
        })?;
    Ok(u64::from_be_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_i32_le(data: &[u8], off: usize) -> Result<i32, AsbError> {
    let s = data
        .get(off..off + 4)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: format!("truncated reading i32 LE at {off}"),
        })?;
    Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u32_le(data: &[u8], off: usize) -> Result<u32, AsbError> {
    let s = data
        .get(off..off + 4)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: format!("truncated reading u32 LE at {off}"),
        })?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_i64_le(data: &[u8], off: usize) -> Result<i64, AsbError> {
    let s = data
        .get(off..off + 8)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: format!("truncated reading i64 LE at {off}"),
        })?;
    Ok(i64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

fn read_u64_le(data: &[u8], off: usize) -> Result<u64, AsbError> {
    let s = data
        .get(off..off + 8)
        .ok_or_else(|| AsbError::InvalidSerializedFile {
            detail: format!("truncated reading u64 LE at {off}"),
        })?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}
