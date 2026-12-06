//! Runtime schema & polymorphic dispatcher derivation and `HSRS`/`HSRP` cache codec.
//!
//! Works identically across Windows, Linux, and macOS with `#![forbid(unsafe_code)]`, zero
//! hardcoded RVAs, zero hardcoded obfuscated class/method names, and without loading the ~340 MiB
//! `il2cpp` code section into memory.

pub mod cache;
pub mod error;
pub mod extract;
pub mod types;

pub use cache::{
    DEFAULT_ZSTD_LEVEL, HSRP_FORMAT_VERSION, HSRP_MAGIC, HSRS_FORMAT_VERSION, HSRS_MAGIC,
    PATHS_CACHE_FILENAME, SCHEMA_CACHE_FILENAME, compress_zstd, decode_hsrp, decode_hsrs,
    decompress_zstd, encode_hsrp, encode_hsrs, load_cached_paths, load_cached_schema,
    save_cached_paths, save_cached_paths_with_level, save_cached_schema,
    save_cached_schema_with_level, schema_cache_dir,
};
pub use error::SchemaError;
pub use extract::{BootstrapInfo, SchemaDeriver, derive_schema_registry};
pub use types::{
    EnumWireKind, ExcelFileSchema, FieldSchema, FieldWire, PathEntry, PathTable, SchemaRegistry,
    SpecialTypes, TypeSchema,
};

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests {
    use super::*;
    use hsr_il2cpp::Il2CppMetadata;
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    use std::time::Instant;
    use xxhash_rust::xxh64::xxh64;

    // -------------------------------------------------------------------------
    // Unit tests: HSRS / HSRP binary codec + cache round-trip + PathTable
    // -------------------------------------------------------------------------

    #[test]
    fn test_hsrs_roundtrip_and_atomic_cache() {
        let mut types = HashMap::new();
        types.insert(
            "RPG.GameCore.TextmapRow".to_string(),
            TypeSchema {
                name: "RPG.GameCore.TextmapRow".to_string(),
                reads_bytes: true,
                is_struct: false,
                mask_words: 1,
                fields: vec![
                    FieldSchema {
                        bit: 0,
                        name: "ID".to_string(),
                        type_name: "RPG.Client.TextID".to_string(),
                        wire: FieldWire::TextIdBin,
                    },
                    FieldSchema {
                        bit: 1,
                        name: "Text".to_string(),
                        type_name: "string".to_string(),
                        wire: FieldWire::Default,
                    },
                    FieldSchema {
                        bit: 2,
                        name: "HasParam".to_string(),
                        type_name: "bool".to_string(),
                        wire: FieldWire::Default,
                    },
                ],
            },
        );
        types.insert(
            "RPG.GameCore.ZeroByteTask".to_string(),
            TypeSchema {
                name: "RPG.GameCore.ZeroByteTask".to_string(),
                reads_bytes: false,
                is_struct: false,
                mask_words: 0,
                fields: vec![],
            },
        );
        types.insert(
            "RPG.GameCore.WideConfig".to_string(),
            TypeSchema {
                name: "RPG.GameCore.WideConfig".to_string(),
                reads_bytes: true,
                is_struct: true,
                mask_words: 4,
                fields: vec![
                    FieldSchema {
                        bit: 0,
                        name: "Label".to_string(),
                        type_name: "RPG.Client.TextID".to_string(),
                        wire: FieldWire::TextIdStr,
                    },
                    FieldSchema {
                        bit: 151,
                        name: "Action".to_string(),
                        type_name: "RPG.GameCore.BaseAction".to_string(),
                        wire: FieldWire::Poly("RPG.GameCore.BaseAction".to_string()),
                    },
                ],
            },
        );

        let mut dispatchers = HashMap::new();
        let mut tc_slots = HashMap::new();
        tc_slots.insert(0, "RPG.GameCore.TextmapRow".to_string());
        tc_slots.insert(42, "RPG.GameCore.ZeroByteTask".to_string());
        dispatchers.insert("RPG.GameCore.TaskConfig".to_string(), tc_slots);

        let path = "BakedConfig/ExcelOutput/AchievementData.bytes".to_string();
        let h = xxh64(path.as_bytes(), 0);
        let mut excel_files = HashMap::new();
        excel_files.insert(
            h,
            ExcelFileSchema {
                hash64: h,
                path,
                row_class: "RPG.GameCore.TextmapRow".to_string(),
                has_hash_index: true,
                is_indexed: false,
            },
        );

        let mut enums = HashMap::new();
        enums.insert(
            "RPG.GameCore.SignedEnum".to_string(),
            EnumWireKind::SignedVarint,
        );
        enums.insert(
            "RPG.GameCore.UnsignedEnum".to_string(),
            EnumWireKind::UnsignedVarint,
        );
        enums.insert("RPG.GameCore.ByteEnum".to_string(), EnumWireKind::RawU8);

        let registry = SchemaRegistry {
            game_version: "StarRail_Test_1.0".to_string(),
            types,
            dispatchers,
            excel_files,
            enums,
            special_types: SpecialTypes {
                bitmask64: "BM64_SYNTH".to_string(),
                bitmask128: "BM128_SYNTH".to_string(),
                bitmask256: "BM256_SYNTH".to_string(),
                quat_4f: "QUAT_SYNTH".to_string(),
                mat_16f: "MAT_SYNTH".to_string(),
                dynamic_value_lookup: "DVL_SYNTH".to_string(),
            },
        };

        // Raw binary round-trip
        let raw = encode_hsrs(&registry);
        assert!(raw.is_ok(), "encode_hsrs failed: {raw:?}");
        let raw = raw.unwrap_or_default();
        assert_eq!(&raw[0..4], HSRS_MAGIC);

        let decoded = decode_hsrs(&raw);
        assert!(decoded.is_ok(), "decode_hsrs failed: {decoded:?}");
        assert_eq!(decoded.ok().as_ref(), Some(&registry));

        // Disk Zstd cache round-trip
        let tmp_dir =
            std::env::temp_dir().join(format!("hsr_schema_cache_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let fp = "deadbeef01234567";

        assert!(matches!(load_cached_schema(&tmp_dir, fp), Ok(None)));
        let saved = save_cached_schema_with_level(&tmp_dir, fp, &registry, 3);
        assert!(saved.is_ok(), "save_cached_schema failed: {saved:?}");

        let loaded = load_cached_schema(&tmp_dir, fp);
        assert!(loaded.is_ok(), "load_cached_schema failed: {loaded:?}");
        assert_eq!(loaded.ok().flatten().as_ref(), Some(&registry));

        // Path traversal rejection
        assert!(load_cached_schema(&tmp_dir, "../escape").is_err());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_hsrp_roundtrip_and_prefix_iteration() {
        let mut pt = PathTable::new();
        pt.insert(
            1,
            "BakedConfig/Story/Discussion/Mission/1030101/DS103010102.bytes".to_string(),
        );
        pt.insert(
            1,
            "BakedConfig/Story/Discussion/Mission/1030101/DS103010103.bytes".to_string(),
        );
        pt.insert(
            6,
            "BakedConfig/Config/LevelOutput/Floor/P10001_F10001001.bytes".to_string(),
        );
        pt.insert(
            5,
            "BakedConfig/Stages/Outputs/Chapter00/Stages/Test.bytes".to_string(),
        );

        let story_hits: Vec<_> = pt
            .iter_by_prefix("BakedConfig/Story/Discussion/")
            .map(|(_, e)| e.path.as_str())
            .collect();
        assert_eq!(story_hits.len(), 2);

        let raw = encode_hsrp(&pt);
        assert!(raw.is_ok(), "encode_hsrp failed: {raw:?}");
        let raw = raw.unwrap_or_default();
        assert_eq!(&raw[0..4], HSRP_MAGIC);

        let decoded = decode_hsrp(&raw);
        assert!(decoded.is_ok(), "decode_hsrp failed: {decoded:?}");
        assert_eq!(decoded.ok().as_ref(), Some(&pt));

        let tmp_dir =
            std::env::temp_dir().join(format!("hsr_schema_hsrp_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let fp = "cafebabe89abcdef";

        assert!(matches!(load_cached_paths(&tmp_dir, fp), Ok(None)));
        assert!(save_cached_paths_with_level(&tmp_dir, fp, &pt, 3).is_ok());
        let loaded = load_cached_paths(&tmp_dir, fp);
        assert!(loaded.is_ok(), "load_cached_paths failed: {loaded:?}");
        assert_eq!(loaded.ok().flatten().as_ref(), Some(&pt));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    // -------------------------------------------------------------------------
    // Minimal JSON parser & DesignV sub_id reader for live v4.7 parity test
    // -------------------------------------------------------------------------

    #[derive(Debug)]
    enum JsonVal {
        Null,
        Bool(bool),
        Num(i64),
        Str(String),
        Arr(Vec<Self>),
        Obj(HashMap<String, Self>),
    }

    impl JsonVal {
        fn as_obj(&self) -> Option<&HashMap<String, Self>> {
            match self {
                Self::Obj(m) => Some(m),
                _ => None,
            }
        }
        fn as_arr(&self) -> Option<&[Self]> {
            match self {
                Self::Arr(v) => Some(v),
                _ => None,
            }
        }
        fn as_str(&self) -> Option<&str> {
            match self {
                Self::Str(s) => Some(s.as_str()),
                _ => None,
            }
        }
        fn as_bool(&self) -> Option<bool> {
            match self {
                Self::Bool(b) => Some(*b),
                _ => None,
            }
        }
        fn as_i64(&self) -> Option<i64> {
            match self {
                Self::Num(n) => Some(*n),
                _ => None,
            }
        }
    }

    struct JsonParser<'a> {
        b: &'a [u8],
        pos: usize,
    }

    impl<'a> JsonParser<'a> {
        fn parse(s: &'a str) -> Result<JsonVal, String> {
            let mut p = Self {
                b: s.as_bytes(),
                pos: 0,
            };
            p.parse_val()
        }

        fn skip_ws(&mut self) {
            while self.pos < self.b.len()
                && matches!(self.b[self.pos], b' ' | b'\n' | b'\r' | b'\t')
            {
                self.pos += 1;
            }
        }

        fn parse_val(&mut self) -> Result<JsonVal, String> {
            self.skip_ws();
            let ch = *self.b.get(self.pos).ok_or_else(|| "eof".to_string())?;
            match ch {
                b'{' => self.parse_obj(),
                b'[' => self.parse_arr(),
                b'"' => self.parse_str().map(JsonVal::Str),
                b't' => {
                    self.pos += 4;
                    Ok(JsonVal::Bool(true))
                }
                b'f' => {
                    self.pos += 5;
                    Ok(JsonVal::Bool(false))
                }
                b'n' => {
                    self.pos += 4;
                    Ok(JsonVal::Null)
                }
                b'-' | b'0'..=b'9' => self.parse_num(),
                _ => Err(format!("unexpected byte {ch} at {}", self.pos)),
            }
        }

        fn parse_obj(&mut self) -> Result<JsonVal, String> {
            self.pos += 1;
            let mut map = HashMap::new();
            loop {
                self.skip_ws();
                if self.b.get(self.pos) == Some(&b'}') {
                    self.pos += 1;
                    return Ok(JsonVal::Obj(map));
                }
                let k = self.parse_str()?;
                self.skip_ws();
                if self.b.get(self.pos) != Some(&b':') {
                    return Err(format!("expected ':' at {}", self.pos));
                }
                self.pos += 1;
                let v = self.parse_val()?;
                map.insert(k, v);
                self.skip_ws();
                if self.b.get(self.pos) == Some(&b',') {
                    self.pos += 1;
                }
            }
        }

        fn parse_arr(&mut self) -> Result<JsonVal, String> {
            self.pos += 1;
            let mut arr = Vec::new();
            loop {
                self.skip_ws();
                if self.b.get(self.pos) == Some(&b']') {
                    self.pos += 1;
                    return Ok(JsonVal::Arr(arr));
                }
                arr.push(self.parse_val()?);
                self.skip_ws();
                if self.b.get(self.pos) == Some(&b',') {
                    self.pos += 1;
                }
            }
        }

        fn parse_str(&mut self) -> Result<String, String> {
            if self.b.get(self.pos) != Some(&b'"') {
                return Err(format!("expected '\"' at {}", self.pos));
            }
            self.pos += 1;
            let start = self.pos;
            while self.pos < self.b.len() {
                let c = self.b[self.pos];
                if c == b'"' {
                    let s = std::str::from_utf8(&self.b[start..self.pos])
                        .map_err(|e| e.to_string())?
                        .to_owned();
                    self.pos += 1;
                    return Ok(s);
                }
                if c == b'\\' {
                    return self.parse_str_escaped(start);
                }
                self.pos += 1;
            }
            Err("unterminated string".to_string())
        }

        fn parse_str_escaped(&mut self, start: usize) -> Result<String, String> {
            let mut out = String::from(
                std::str::from_utf8(&self.b[start..self.pos]).map_err(|e| e.to_string())?,
            );
            while self.pos < self.b.len() {
                let c = self.b[self.pos];
                self.pos += 1;
                if c == b'"' {
                    return Ok(out);
                }
                if c == b'\\' {
                    let esc = *self
                        .b
                        .get(self.pos)
                        .ok_or_else(|| "eof in esc".to_string())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = std::str::from_utf8(&self.b[self.pos..self.pos + 4])
                                .map_err(|e| e.to_string())?;
                            self.pos += 4;
                            let code = u32::from_str_radix(hex, 16).map_err(|e| e.to_string())?;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                        }
                        _ => out.push(char::from(esc)),
                    }
                } else {
                    out.push(char::from(c));
                }
            }
            Err("unterminated escaped string".to_string())
        }

        fn parse_num(&mut self) -> Result<JsonVal, String> {
            let start = self.pos;
            if self.b.get(self.pos) == Some(&b'-') {
                self.pos += 1;
            }
            while self.pos < self.b.len()
                && matches!(
                    self.b[self.pos],
                    b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
                )
            {
                self.pos += 1;
            }
            let s = std::str::from_utf8(&self.b[start..self.pos]).map_err(|e| e.to_string())?;
            let n = s.parse::<i64>().unwrap_or(0);
            Ok(JsonVal::Num(n))
        }
    }

    fn parse_designv_sub_ids(path: &Path) -> Result<HashSet<u64>, String> {
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        if data.len() < 16 {
            return Err("DesignV too small".into());
        }
        let mut pos = 0usize;
        let read_u32_be = |p: &mut usize| -> Result<u32, String> {
            let s = data.get(*p..*p + 4).ok_or_else(|| "eof u32".to_string())?;
            *p += 4;
            Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        };
        let read_u16_be = |p: &mut usize| -> Result<u16, String> {
            let s = data.get(*p..*p + 2).ok_or_else(|| "eof u16".to_string())?;
            *p += 2;
            Ok(u16::from_be_bytes([s[0], s[1]]))
        };
        let read_u64_be = |p: &mut usize| -> Result<u64, String> {
            let s = data.get(*p..*p + 8).ok_or_else(|| "eof u64".to_string())?;
            *p += 8;
            Ok(u64::from_be_bytes([
                s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
            ]))
        };

        let magic = read_u32_be(&mut pos)?;
        let version = read_u32_be(&mut pos)?;
        let bundle_count = read_u32_be(&mut pos)?;
        let _total_entries = read_u32_be(&mut pos)?;
        if magic != 0x0000_00ff || version != 4 {
            return Err(format!("unexpected DesignV header: 0x{magic:x} v{version}"));
        }

        let mut ids = HashSet::new();
        for _ in 0..bundle_count {
            let _bundle_id = read_u64_be(&mut pos)?;
            pos += 16; // md5
            let _file_size = read_u64_be(&mut pos)?;
            let sub_count = read_u32_be(&mut pos)?;
            for _ in 0..sub_count {
                let sub_id = read_u64_be(&mut pos)?;
                let _sub_size = read_u32_be(&mut pos)?;
                let _sub_off = read_u32_be(&mut pos)?;
                ids.insert(sub_id);
            }
            let tag_len = usize::from(read_u16_be(&mut pos)?);
            pos += tag_len + 1; // tag + flags
        }
        Ok(ids)
    }

    // -------------------------------------------------------------------------
    // Live v4.7 Full Parity & Cache Benchmark Test
    // -------------------------------------------------------------------------

    #[test]
    fn test_live_star_rail_4_7_full_schema_parity() {
        let game_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("vendor")
            .join("StarRail_4.7");
        if !game_dir.exists() {
            return;
        }

        let scratch_base = Path::new(
            r"C:\Users\cabbage\.gemini\antigravity-cli\brain\ec989288-d553-49f9-a5dc-17877014554a\scratch",
        );
        let designv_path = scratch_base
            .join("cdn_cache")
            .join("DesignData")
            .join("Windows")
            .join("DesignV_93da3ceeff8eb6f95086ac8b054ae248.bytes");
        let designv_sub_ids = if designv_path.is_file() {
            parse_designv_sub_ids(&designv_path).unwrap_or_default()
        } else {
            HashSet::new()
        };

        let t_il = Instant::now();
        let meta = Il2CppMetadata::load(&game_dir);
        assert!(meta.is_ok(), "Il2CppMetadata::load failed: {meta:?}");
        let Ok(meta) = meta else {
            return;
        };
        let il_ms = t_il.elapsed().as_millis();

        let t_cold = Instant::now();
        let reg = derive_schema_registry(&meta, "StarRail_4.7_17377843", &designv_sub_ids);
        assert!(reg.is_ok(), "derive_schema_registry failed: {reg:?}");
        let Ok(reg) = reg else {
            return;
        };
        let cold_ms = t_cold.elapsed().as_millis();

        eprintln!(
            "LIVE v4.7 SCHEMA: il2cpp={il_ms}ms, cold_derive={cold_ms}ms, types={}, dispatchers={} ({} slots), excel_files={}, enums={}",
            reg.types.len(),
            reg.dispatchers.len(),
            reg.total_dispatcher_slots(),
            reg.excel_files.len(),
            reg.enums.len(),
        );
        eprintln!("  special_types = {:?}", reg.special_types);

        // Verify all 6 special_types were structurally discovered
        assert_ne!(reg.special_types.bitmask64, "");
        assert_ne!(reg.special_types.bitmask128, "");
        assert_ne!(reg.special_types.bitmask256, "");
        assert_ne!(reg.special_types.quat_4f, "");
        assert_ne!(reg.special_types.mat_16f, "");
        assert_ne!(reg.special_types.dynamic_value_lookup, "");

        // Cross-check 1: ExcelOutput runtime schemas & 2,192 Excel data files
        let er_path = scratch_base
            .join("designdata")
            .join("excel_runtime_schemas.json");
        if er_path.is_file() {
            let er_text = std::fs::read_to_string(&er_path).unwrap_or_default();
            let er_json = JsonParser::parse(&er_text);
            assert!(
                er_json.is_ok(),
                "failed to parse excel_runtime_schemas.json"
            );
            if let Ok(er_val) = er_json
                && let Some(er_obj) = er_val.as_obj()
            {
                // Verify all 2,192 Excel data files when DesignV was loaded
                if !designv_sub_ids.is_empty()
                    && let Some(files_obj) = er_obj.get("files").and_then(JsonVal::as_obj)
                {
                    assert_eq!(files_obj.len(), 2192);
                    assert_eq!(
                        reg.excel_files.len(),
                        files_obj.len(),
                        "excel_files count mismatch"
                    );
                    let mut file_mismatches = Vec::new();
                    for (fpath, finfo) in files_obj {
                        let Some(fo) = finfo.as_obj() else {
                            continue;
                        };
                        let exp_rc = fo.get("row_class").and_then(JsonVal::as_str).unwrap_or("");
                        let exp_hi = fo
                            .get("has_hash_index")
                            .and_then(JsonVal::as_bool)
                            .unwrap_or(false);
                        let exp_idx = fo
                            .get("is_indexed")
                            .and_then(JsonVal::as_bool)
                            .unwrap_or(false);
                        match reg.get_excel_file_by_path(fpath) {
                            None => file_mismatches.push(format!("MISSING {fpath}")),
                            Some(got) => {
                                if got.row_class != exp_rc
                                    || got.has_hash_index != exp_hi
                                    || got.is_indexed != exp_idx
                                {
                                    file_mismatches.push(format!(
                                        "DIFF {fpath}: got=({}, hi={}, idx={}) exp=({exp_rc}, hi={exp_hi}, idx={exp_idx})",
                                        got.row_class, got.has_hash_index, got.is_indexed
                                    ));
                                }
                            }
                        }
                    }
                    assert!(
                        file_mismatches.is_empty(),
                        "Excel file mismatches ({}): {:?}",
                        file_mismatches.len(),
                        &file_mismatches[..file_mismatches.len().min(10)]
                    );
                }

                // Verify all 2,081 Excel schemas
                if let Some(schemas_obj) = er_obj.get("schemas").and_then(JsonVal::as_obj) {
                    assert_eq!(schemas_obj.len(), 2081);
                    let mut excel_mismatches = Vec::new();
                    for (tname, sjson) in schemas_obj {
                        let Some(so) = sjson.as_obj() else {
                            continue;
                        };
                        let exp_mw =
                            so.get("mask_words").and_then(JsonVal::as_i64).unwrap_or(1) as u8;
                        let exp_struct = so.get("kind").and_then(JsonVal::as_str) == Some("struct");
                        let exp_fields: Vec<(u16, &str, &str, FieldWire)> = so
                            .get("fields")
                            .and_then(JsonVal::as_arr)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|fv| {
                                        let fo = fv.as_obj()?;
                                        let bit = fo.get("bit")?.as_i64()? as u16;
                                        let nm = fo.get("name")?.as_str()?;
                                        let ty = fo.get("type")?.as_str()?;
                                        let wire_s =
                                            fo.get("wire").and_then(JsonVal::as_str).unwrap_or("");
                                        Some((bit, nm, ty, FieldWire::from_wire_str(wire_s)))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();

                        match reg.get_type(tname) {
                            None => excel_mismatches.push(format!("MISSING excel type {tname}")),
                            Some(got) => {
                                let got_fields: Vec<(u16, &str, &str, FieldWire)> = got
                                    .fields
                                    .iter()
                                    .map(|f| {
                                        (
                                            f.bit,
                                            f.name.as_str(),
                                            f.type_name.as_str(),
                                            f.wire.clone(),
                                        )
                                    })
                                    .collect();
                                if got.mask_words != exp_mw
                                    || got.is_struct != exp_struct
                                    || got_fields != exp_fields
                                {
                                    excel_mismatches.push(format!(
                                        "DIFF excel {tname}: mw=({} vs {exp_mw}), struct=({} vs {exp_struct}), fields=({} vs {})",
                                        got.mask_words,
                                        got.is_struct,
                                        got_fields.len(),
                                        exp_fields.len()
                                    ));
                                }
                            }
                        }
                    }
                    assert!(
                        excel_mismatches.is_empty(),
                        "Excel schema mismatches ({}): {:?}",
                        excel_mismatches.len(),
                        &excel_mismatches[..excel_mismatches.len().min(10)]
                    );
                }

                // Verify all 635 Excel enums present with exact underlying wire kind
                if let Some(eu_obj) = er_obj.get("enum_underlying").and_then(JsonVal::as_obj) {
                    assert_eq!(eu_obj.len(), 635);
                    for (ename, ut) in eu_obj {
                        let expected = match ut.as_str().unwrap_or("int") {
                            "byte" => EnumWireKind::RawU8,
                            "ushort" | "uint" | "ulong" => EnumWireKind::UnsignedVarint,
                            _ => EnumWireKind::SignedVarint,
                        };
                        assert_eq!(
                            reg.get_enum_wire(ename),
                            Some(expected),
                            "Excel enum wire mismatch for {ename}"
                        );
                    }
                }
            }
        }

        // Cross-check 2: All 309 polymorphic dispatchers (10,044 slots)
        let pd_path = scratch_base
            .join("story_configs")
            .join("polymorphic_dispatchers_all.json");
        if pd_path.is_file() {
            let pd_text = std::fs::read_to_string(&pd_path).unwrap_or_default();
            let pd_json = JsonParser::parse(&pd_text);
            assert!(
                pd_json.is_ok(),
                "failed to parse polymorphic_dispatchers_all.json"
            );
            if let Ok(pd_val) = pd_json
                && let Some(pd_obj) = pd_val.as_obj()
            {
                // Note: reference JSON includes 1 empty artifact (`uint` on SerializerHelperType with 0 slots);
                // all 308 real polymorphic dispatchers (10,044 slots) must match 100%.
                let non_empty_exp: usize = pd_obj
                    .values()
                    .filter(|info| {
                        info.as_obj()
                            .and_then(|o| o.get("slots"))
                            .and_then(JsonVal::as_obj)
                            .is_some_and(|s| !s.is_empty())
                    })
                    .count();
                assert_eq!(pd_obj.len(), 309);
                assert_eq!(non_empty_exp, 308);
                assert_eq!(
                    reg.dispatchers.len(),
                    non_empty_exp,
                    "dispatcher count mismatch (got {}, expected {})",
                    reg.dispatchers.len(),
                    non_empty_exp
                );

                let mut disp_mismatches = Vec::new();
                let mut total_exp_slots = 0usize;
                for (base, info) in pd_obj {
                    let Some(exp_slots) = info
                        .as_obj()
                        .and_then(|o| o.get("slots"))
                        .and_then(JsonVal::as_obj)
                    else {
                        continue;
                    };
                    if exp_slots.is_empty() {
                        continue;
                    }
                    total_exp_slots += exp_slots.len();
                    let Some(got_slots) = reg.get_dispatcher(base) else {
                        disp_mismatches.push(format!("MISSING dispatcher {base}"));
                        continue;
                    };
                    if got_slots.len() != exp_slots.len() {
                        disp_mismatches.push(format!(
                            "SLOT COUNT {base}: got {} vs exp {}",
                            got_slots.len(),
                            exp_slots.len()
                        ));
                    }
                    for (sid_str, sinfo) in exp_slots {
                        let sid = sid_str.parse::<u32>().unwrap_or(u32::MAX);
                        let Some(so) = sinfo.as_obj() else {
                            continue;
                        };
                        let exp_cls = so
                            .get("deser_class")
                            .and_then(JsonVal::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| so.get("class").and_then(JsonVal::as_str))
                            .unwrap_or("");
                        match got_slots.get(&sid) {
                            None => disp_mismatches
                                .push(format!("MISSING slot {base}[{sid}] (exp {exp_cls})")),
                            Some(got_cls) => {
                                if got_cls != exp_cls {
                                    disp_mismatches.push(format!(
                                        "DIFF slot {base}[{sid}]: got {got_cls} vs exp {exp_cls}"
                                    ));
                                }
                                if !reg.types.contains_key(got_cls) {
                                    disp_mismatches.push(format!(
                                        "MISSING target type in registry: {got_cls} for {base}[{sid}]"
                                    ));
                                }
                            }
                        }
                    }
                }
                assert_eq!(total_exp_slots, 10_044);
                assert_eq!(reg.total_dispatcher_slots(), 10_044);
                assert!(
                    disp_mismatches.is_empty(),
                    "Polymorphic dispatcher mismatches ({}): {:?}",
                    disp_mismatches.len(),
                    &disp_mismatches[..disp_mismatches.len().min(15)]
                );
            }
        }

        // Cross-check 3: All 8,852 Story/Level config schemas
        let sc_path = scratch_base
            .join("story_configs")
            .join("story_config_schemas.json");
        if sc_path.is_file() {
            let sc_text = std::fs::read_to_string(&sc_path).unwrap_or_default();
            let sc_json = JsonParser::parse(&sc_text);
            assert!(sc_json.is_ok(), "failed to parse story_config_schemas.json");
            if let Ok(sc_val) = sc_json
                && let Some(sc_obj) = sc_val.as_obj()
            {
                assert_eq!(sc_obj.len(), 8852);
                let mut story_mismatches = Vec::new();
                for (tname, sjson) in sc_obj {
                    let Some(so) = sjson.as_obj() else {
                        continue;
                    };
                    let exp_mw = so.get("mask_words").and_then(JsonVal::as_i64).unwrap_or(0) as u8;
                    let exp_rb = so
                        .get("reads_bytes")
                        .and_then(JsonVal::as_bool)
                        .unwrap_or(true);
                    let exp_struct = so.get("kind").and_then(JsonVal::as_str) == Some("struct");
                    let exp_fields: Vec<(u16, &str, &str, FieldWire)> = so
                        .get("fields")
                        .and_then(JsonVal::as_arr)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|fv| {
                                    let fo = fv.as_obj()?;
                                    let bit = fo.get("bit")?.as_i64()? as u16;
                                    let nm = fo.get("name")?.as_str()?;
                                    let ty = fo.get("type")?.as_str()?;
                                    let wire_s =
                                        fo.get("wire").and_then(JsonVal::as_str).unwrap_or("");
                                    Some((bit, nm, ty, FieldWire::from_wire_str(wire_s)))
                                })
                                .collect()
                        })
                        .unwrap_or_default();

                    match reg.get_type(tname) {
                        None => story_mismatches.push(format!("MISSING story type {tname}")),
                        Some(got) => {
                            let got_fields: Vec<(u16, &str, &str, FieldWire)> = got
                                .fields
                                .iter()
                                .map(|f| {
                                    (f.bit, f.name.as_str(), f.type_name.as_str(), f.wire.clone())
                                })
                                .collect();
                            if got.mask_words != exp_mw
                                || got.reads_bytes != exp_rb
                                || got.is_struct != exp_struct
                                || got_fields != exp_fields
                            {
                                story_mismatches.push(format!(
                                    "DIFF story {tname}: mw=({} vs {exp_mw}), rb=({} vs {exp_rb}), struct=({} vs {exp_struct}), fields=({} vs {})",
                                    got.mask_words,
                                    got.reads_bytes,
                                    got.is_struct,
                                    got_fields.len(),
                                    exp_fields.len()
                                ));
                            }
                        }
                    }
                }
                assert!(
                    story_mismatches.is_empty(),
                    "Story schema mismatches ({}): {:?}",
                    story_mismatches.len(),
                    &story_mismatches[..story_mismatches.len().min(15)]
                );
            }
        }

        // Cross-check 4: Verify all 1,592 referenced enums against enum_underlying.json
        let eu_path = scratch_base
            .join("story_configs")
            .join("enum_underlying.json");
        if eu_path.is_file() {
            let eu_text = std::fs::read_to_string(&eu_path).unwrap_or_default();
            let eu_json = JsonParser::parse(&eu_text);
            assert!(eu_json.is_ok(), "failed to parse enum_underlying.json");
            if let Ok(eu_val) = eu_json
                && let Some(eu_obj) = eu_val.as_obj()
            {
                let mut enum_mismatches = Vec::new();
                for (ename, got_wire) in &reg.enums {
                    if let Some(exp_ut) = eu_obj.get(ename).and_then(JsonVal::as_str) {
                        let exp_wire = match exp_ut {
                            "byte" => EnumWireKind::RawU8,
                            "ushort" | "uint" | "ulong" => EnumWireKind::UnsignedVarint,
                            _ => EnumWireKind::SignedVarint,
                        };
                        if *got_wire != exp_wire {
                            enum_mismatches.push(format!(
                                "DIFF enum {ename}: got {got_wire:?} vs exp {exp_wire:?} ({exp_ut})"
                            ));
                        }
                    }
                }
                assert!(
                    enum_mismatches.is_empty(),
                    "Enum wire mismatches ({}): {:?}",
                    enum_mismatches.len(),
                    &enum_mismatches[..enum_mismatches.len().min(10)]
                );
            }
        }

        // Cross-check 5: HSRS binary + Zstd L19 cache round-trip size & warm timing
        let tmp_dir =
            std::env::temp_dir().join(format!("hsr_schema_live_cache_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let fp = "v47_live_test_fp";

        let t_save = Instant::now();
        let saved_path = save_cached_schema(&tmp_dir, fp, &reg);
        assert!(
            saved_path.is_ok(),
            "save_cached_schema failed: {saved_path:?}"
        );
        let save_ms = t_save.elapsed().as_millis();
        let zst_size = saved_path
            .ok()
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(0, |m| m.len());

        let t_warm = Instant::now();
        let loaded = load_cached_schema(&tmp_dir, fp);
        assert!(loaded.is_ok(), "load_cached_schema failed: {loaded:?}");
        let warm_ms = t_warm.elapsed().as_millis();
        let loaded = loaded.ok().flatten();
        assert_eq!(loaded.as_ref(), Some(&reg), "HSRS round-trip mismatch");

        eprintln!(
            "HSRS CACHE v4.7: zst_size={zst_size} B ({:.1} KiB), save_ms={save_ms}ms, warm_load_ms={warm_ms}ms",
            zst_size as f64 / 1024.0
        );
        assert!(
            zst_size > 350_000 && zst_size < 550_000,
            "unexpected HSRS zst size: {zst_size} B"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
