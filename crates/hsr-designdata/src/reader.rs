//! `FCOEMCEDLNL` wire-format reader (`MOMNMLHNPLH` LEB128/ZigZag & `NJLMNDLDGNF` primitives).

use crate::error::DecodeError;
use crate::value::Value;

/// Maximum recursion depth for nested `DynamicValue` trees.
const MAX_DYNAMIC_VALUE_DEPTH: usize = 64;

/// Maximum permitted collection count for `DynamicValue` lists/maps.
const MAX_DYNAMIC_COUNT: i32 = 500_000;

/// Zero-copy cursor over an `FCOEMCEDLNL` binary stream.
#[derive(Debug, Clone)]
pub struct FcoReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> FcoReader<'a> {
    /// Creates a new reader positioned at byte `0` of `buf`.
    #[must_use]
    pub const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// Returns the current byte offset into the buffer.
    #[must_use]
    pub const fn position(&self) -> usize {
        self.pos
    }

    /// Returns the total length of the underlying buffer.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.buf.len()
    }

    /// Returns `true` if the underlying buffer is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Returns the number of unread bytes remaining.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    /// Verifies that the cursor has reached the exact end of the buffer (`pos == len`).
    pub fn ensure_eof(&self, context: &str) -> Result<(), DecodeError> {
        if self.pos != self.buf.len() {
            return Err(DecodeError::TrailingBytes {
                context: context.to_string(),
                read: self.pos,
                len: self.buf.len(),
            });
        }
        Ok(())
    }

    /// Reads an exact slice of `n` bytes and advances the cursor.
    pub fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::UnexpectedEof {
            offset: self.pos,
            needed: n,
            len: self.buf.len(),
        })?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or(DecodeError::UnexpectedEof {
                offset: self.pos,
                needed: n,
                len: self.buf.len(),
            })?;
        self.pos = end;
        Ok(slice)
    }

    /// Reads a single raw unsigned byte (`byte`).
    #[inline]
    pub fn read_u8(&mut self) -> Result<u8, DecodeError> {
        let b = *self.buf.get(self.pos).ok_or(DecodeError::UnexpectedEof {
            offset: self.pos,
            needed: 1,
            len: self.buf.len(),
        })?;
        self.pos += 1;
        Ok(b)
    }

    /// Reads a single raw signed byte (`sbyte`).
    #[inline]
    pub fn read_i8(&mut self) -> Result<i8, DecodeError> {
        Ok(i8::from_le_bytes([self.read_u8()?]))
    }

    /// Reads a single raw boolean byte (`!= 0`).
    #[inline]
    pub fn read_bool(&mut self) -> Result<bool, DecodeError> {
        Ok(self.read_u8()? != 0)
    }

    /// Reads an unsigned LEB128 64-bit integer (`uvarint64`).
    #[inline]
    pub fn read_uvarint64(&mut self) -> Result<u64, DecodeError> {
        let start = self.pos;
        let mut val: u64 = 0;
        let mut shift: u32 = 0;
        loop {
            let b = self.read_u8()?;
            if shift == 63 && b > 1 {
                return Err(DecodeError::VarintOverflow { offset: start });
            }
            val |= u64::from(b & 0x7F) << shift;
            if (b & 0x80) == 0 {
                return Ok(val);
            }
            shift += 7;
            if shift >= 64 {
                return Err(DecodeError::VarintOverflow { offset: start });
            }
        }
    }

    /// Reads an unsigned LEB128 32-bit integer (`uvarint32`).
    #[inline]
    pub fn read_uvarint32(&mut self) -> Result<u32, DecodeError> {
        let start = self.pos;
        let v = self.read_uvarint64()?;
        u32::try_from(v).map_err(|_| DecodeError::IntOutOfRange {
            offset: start,
            detail: format!("uvarint32 value {v} exceeds u32::MAX"),
        })
    }

    /// Reads a `ZigZag`-encoded signed LEB128 64-bit integer (`svarint64`).
    #[inline]
    pub fn read_svarint64(&mut self) -> Result<i64, DecodeError> {
        let u = self.read_uvarint64()?;
        let half = i64::from_ne_bytes((u >> 1).to_ne_bytes());
        let sign = i64::from_ne_bytes((u & 1).to_ne_bytes()).wrapping_neg();
        Ok(half ^ sign)
    }

    /// Reads a `ZigZag`-encoded signed LEB128 32-bit integer (`svarint32`).
    #[inline]
    pub fn read_svarint32(&mut self) -> Result<i32, DecodeError> {
        let start = self.pos;
        let v = self.read_svarint64()?;
        i32::try_from(v).map_err(|_| DecodeError::IntOutOfRange {
            offset: start,
            detail: format!("svarint32 value {v} outside i32 range"),
        })
    }

    /// Reads an IEEE-754 little-endian `f32`.
    #[inline]
    pub fn read_f32(&mut self) -> Result<f32, DecodeError> {
        let s = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    /// Reads an IEEE-754 little-endian `f64`.
    #[inline]
    pub fn read_f64(&mut self) -> Result<f64, DecodeError> {
        let s = self.read_bytes(8)?;
        Ok(f64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    /// Reads a length-prefixed UTF-8 string (`uvarint byte_len` + UTF-8 bytes).
    pub fn read_str(&mut self) -> Result<String, DecodeError> {
        let byte_len = self.read_uvarint32()? as usize;
        if byte_len == 0 {
            return Ok(String::new());
        }
        let start = self.pos;
        let raw = self.read_bytes(byte_len)?;
        std::str::from_utf8(raw)
            .map(str::to_owned)
            .map_err(|source| DecodeError::InvalidUtf8 {
                offset: start,
                source,
            })
    }

    /// Reads a binary `RPG.Client.TextID` (`svarint32 hash32`, `uvarint64 hash64`).
    #[inline]
    pub fn read_text_id_bin(&mut self) -> Result<(i32, u64), DecodeError> {
        let hash32 = self.read_svarint32()?;
        let hash64 = self.read_uvarint64()?;
        Ok((hash32, hash64))
    }

    /// Reads an `RPG.GameCore.JsonEnum` (`uvarint64 category_id`, `uvarint64 value_id`).
    #[inline]
    pub fn read_json_enum(&mut self) -> Result<(u64, u64), DecodeError> {
        let category_id = self.read_uvarint64()?;
        let value_id = self.read_uvarint64()?;
        Ok((category_id, value_id))
    }

    /// Reads an `RPG.GameCore.DynamicFloat` (`is_dynamic == 0` -> fixed `FixPoint`;
    /// `is_dynamic != 0` -> bytecode ops + `svarint64` consts + `svarint32` hashes).
    pub fn read_dynamic_float(&mut self) -> Result<Value, DecodeError> {
        let is_dynamic = self.read_bool()?;
        if !is_dynamic {
            let fixed_val = self.read_svarint64()?;
            return Ok(Value::Obj(vec![(
                "fixed".to_string(),
                Value::FixPoint(fixed_val),
            )]));
        }

        let op_cnt = usize::from(self.read_u8()?);
        let ops_raw = self.read_bytes(op_cnt)?;
        let ops_hex = bytes_to_hex(ops_raw);

        let const_cnt = usize::from(self.read_u8()?);
        let mut consts = Vec::with_capacity(const_cnt);
        for _ in 0..const_cnt {
            consts.push(Value::FixPoint(self.read_svarint64()?));
        }

        let hash_cnt = usize::from(self.read_u8()?);
        let mut hashes = Vec::with_capacity(hash_cnt);
        for _ in 0..hash_cnt {
            hashes.push(Value::Int(i64::from(self.read_svarint32()?)));
        }

        Ok(Value::Obj(vec![
            ("ops".to_string(), Value::Str(ops_hex)),
            ("consts".to_string(), Value::List(consts)),
            ("hashes".to_string(), Value::List(hashes)),
        ]))
    }

    /// Reads a tagged `RPG.GameCore.DynamicValue`.
    pub fn read_dynamic_value(&mut self) -> Result<Value, DecodeError> {
        self.read_dynamic_value_depth(0)
    }

    fn read_dynamic_value_depth(&mut self, depth: usize) -> Result<Value, DecodeError> {
        if depth > MAX_DYNAMIC_VALUE_DEPTH {
            return Err(DecodeError::RecursionLimitExceeded {
                context: "RPG.GameCore.DynamicValue".to_string(),
                limit: MAX_DYNAMIC_VALUE_DEPTH,
            });
        }
        let tag = self.read_svarint32()?;
        match tag {
            0 => Ok(Value::Int(self.read_svarint64()?)),
            1 => Ok(Value::Float(self.read_f64()?)),
            2 => Ok(Value::Bool(self.read_bool()?)),
            3 => {
                let off = self.pos;
                let cnt = self.read_svarint32()?;
                if !(0..=MAX_DYNAMIC_COUNT).contains(&cnt) {
                    return Err(DecodeError::InvalidCount {
                        context: "DynamicValue::List".to_string(),
                        count: i64::from(cnt),
                        offset: off,
                    });
                }
                let mut items = Vec::with_capacity(cnt as usize);
                for _ in 0..cnt {
                    items.push(self.read_dynamic_value_depth(depth + 1)?);
                }
                Ok(Value::List(items))
            }
            4 => {
                let off = self.pos;
                let cnt = self.read_svarint32()?;
                if !(0..=MAX_DYNAMIC_COUNT).contains(&cnt) {
                    return Err(DecodeError::InvalidCount {
                        context: "DynamicValue::Map".to_string(),
                        count: i64::from(cnt),
                        offset: off,
                    });
                }
                let mut pairs = Vec::with_capacity(cnt as usize);
                for _ in 0..cnt {
                    let k = self.read_dynamic_value_depth(depth + 1)?;
                    let v = self.read_dynamic_value_depth(depth + 1)?;
                    pairs.push((k, v));
                }
                Ok(Value::Map(pairs))
            }
            5 => Ok(Value::Str(self.read_str()?)),
            _ => Ok(Value::Null),
        }
    }

    /// Reads an obfuscated `DynamicValueLookup` table using caller-supplied decoders for
    /// polymorphic `RPG.GameCore.TaskConfig` entries and `RPG.GameCore.PropertyAdsorptionConfig`.
    pub fn read_dynamic_value_lookup<FTask, FPred>(
        &mut self,
        mut read_task: FTask,
        mut read_pred: FPred,
    ) -> Result<Value, DecodeError>
    where
        FTask: FnMut(&mut Self) -> Result<Value, DecodeError>,
        FPred: FnMut(&mut Self) -> Result<Value, DecodeError>,
    {
        let cnt = (self.read_uvarint64()? & 0xFFFF) as usize;
        let mut entries = Vec::with_capacity(cnt);
        for _ in 0..cnt {
            let key_hash = self.read_svarint32()?;
            let is_dyn = self.read_bool()?;
            if is_dyn {
                let is_task = self.read_bool()?;
                let val = if is_task {
                    read_task(self)?
                } else {
                    self.read_dynamic_float()?
                };
                let has_mm = self.read_bool()?;
                let has_pred = self.read_bool()?;
                let mm = if has_mm {
                    let mn = self.read_dynamic_float()?;
                    let mx = self.read_dynamic_float()?;
                    Value::List(vec![mn, mx])
                } else {
                    Value::Null
                };
                let pred = if has_pred {
                    read_pred(self)?
                } else {
                    Value::Null
                };
                let ri = self.read_dvl_read_info()?;
                entries.push(Value::Obj(vec![
                    ("key".to_string(), Value::Int(i64::from(key_hash))),
                    ("val".to_string(), val),
                    ("mm".to_string(), mm),
                    ("pred".to_string(), pred),
                    ("ri".to_string(), ri),
                ]));
            } else {
                let fixed = self.read_svarint64()?;
                let has_mm = self.read_bool()?;
                let mm = if has_mm {
                    let mn = self.read_svarint64()?;
                    let mx = self.read_svarint64()?;
                    Value::List(vec![Value::FixPoint(mn), Value::FixPoint(mx)])
                } else {
                    Value::Null
                };
                let ri = self.read_dvl_read_info()?;
                entries.push(Value::Obj(vec![
                    ("key".to_string(), Value::Int(i64::from(key_hash))),
                    ("fixed".to_string(), Value::FixPoint(fixed)),
                    ("mm".to_string(), mm),
                    ("ri".to_string(), ri),
                ]));
            }
        }
        Ok(Value::List(entries))
    }

    fn read_dvl_read_info(&mut self) -> Result<Value, DecodeError> {
        let mode = self.read_u8()?;
        if mode != 0 {
            let s = self.read_str()?;
            let h = self.read_svarint32()?;
            Ok(Value::List(vec![
                Value::UInt(u64::from(mode)),
                Value::Str(s),
                Value::Int(i64::from(h)),
            ]))
        } else {
            Ok(Value::List(vec![Value::UInt(0)]))
        }
    }
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(char::from(HEX[usize::from(b >> 4)]));
        s.push(char::from(HEX[usize::from(b & 0x0F)]));
    }
    s
}
