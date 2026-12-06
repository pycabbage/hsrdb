//! Pure Safe-Rust `DesignData` container parsers (`SRMI`, `DesignV` v4, `TextMap`),
//! `FCOEMCEDLNL` wire reader & schema-driven [`DynamicDecoder`], and 4-pass runtime `HSRP`
//! path-index derivation.
//!
//! Works identically across Windows, Linux, and macOS with `#![forbid(unsafe_code)]`, zero
//! hardcoded obfuscated type names (using [`hsr_schema::SchemaRegistry::special_types`]),
//! and zero network dependencies.

pub mod archive;
pub mod decoder;
pub mod error;
pub mod manifest;
pub mod paths;
pub mod reader;
pub mod textmap;
pub mod value;

pub use archive::DesignDataArchive;
pub use decoder::{DynamicDecoder, infer_config_root_type};
pub use error::DecodeError;
pub use manifest::{
    ByteHash16, DESIGNV_MAGIC, DESIGNV_VERSION, DesignVBundle, DesignVEntry, DesignVIndex,
    SRMI_MAGIC, SrmiManifest, designv_sub_id, json_to_baked_path, stable_hash32,
};
pub use paths::derive_path_table;
pub use reader::FcoReader;
pub use textmap::{TextEntry, TextMap};
pub use value::Value;

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests {
    use super::*;
    use hsr_il2cpp::Il2CppMetadata;
    use hsr_schema::{
        EnumWireKind, ExcelFileSchema, FieldSchema, FieldWire, SchemaRegistry, SpecialTypes,
        TypeSchema, derive_schema_registry,
    };
    use rayon::prelude::*;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    fn encode_uvarint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                out.push(b | 0x80);
            } else {
                out.push(b);
                break;
            }
        }
    }

    fn encode_svarint(v: i64, out: &mut Vec<u8>) {
        let zz = ((v << 1) ^ (v >> 63)) as u64;
        encode_uvarint(zz, out);
    }

    fn encode_str(s: &str, out: &mut Vec<u8>) {
        encode_uvarint(s.len() as u64, out);
        out.extend_from_slice(s.as_bytes());
    }

    // -------------------------------------------------------------------------
    // Unit tests: ByteHash16, SRMI, DesignV, FcoReader, TextMap, Value, Decoder
    // -------------------------------------------------------------------------

    #[test]
    fn test_byte_hash16_endianness_and_hex() {
        // Canonical MD5: 93da3ceeff8eb6f95086ac8b054ae248
        let be: [u8; 16] = [
            0x93, 0xda, 0x3c, 0xee, 0xff, 0x8e, 0xb6, 0xf9, 0x50, 0x86, 0xac, 0x8b, 0x05, 0x4a,
            0xe2, 0x48,
        ];
        // Same hash stored as 4 x u32 LE in SRMI
        let le: [u8; 16] = [
            0xee, 0x3c, 0xda, 0x93, 0xf9, 0xb6, 0x8e, 0xff, 0x8b, 0xac, 0x86, 0x50, 0x48, 0xe2,
            0x4a, 0x05,
        ];
        let designv_hash = ByteHash16::from_be_bytes(be);
        let srmi_hash = ByteHash16::from_le_words(le);
        assert_eq!(designv_hash, srmi_hash);
        assert_eq!(
            designv_hash.to_hex_string(),
            "93da3ceeff8eb6f95086ac8b054ae248"
        );
        assert_eq!(srmi_hash.to_string(), "93da3ceeff8eb6f95086ac8b054ae248");
    }

    #[test]
    fn test_srmi_v2_and_v3_parse() {
        let le_hash: [u8; 16] = [
            0xee, 0x3c, 0xda, 0x93, 0xf9, 0xb6, 0x8e, 0xff, 0x8b, 0xac, 0x86, 0x50, 0x48, 0xe2,
            0x4a, 0x05,
        ];

        // Build SRMI v3 (66 bytes)
        let mut v3 = Vec::new();
        v3.extend_from_slice(b"SRMI");
        v3.extend_from_slice(&3u16.to_be_bytes());
        v3.extend_from_slice(&1u16.to_be_bytes());
        v3.extend_from_slice(&66u32.to_le_bytes());
        v3.extend_from_slice(&0u16.to_le_bytes());
        v3.extend_from_slice(&12u16.to_le_bytes());
        v3.extend_from_slice(&0u32.to_le_bytes());
        v3.extend_from_slice(&0u32.to_le_bytes());
        v3.extend_from_slice(&17_377_843u32.to_le_bytes());
        v3.extend_from_slice(&le_hash);
        v3.extend_from_slice(&2_307_298u64.to_le_bytes());
        v3.extend_from_slice(&1_730_000_000u64.to_le_bytes());
        v3.extend_from_slice(&0u16.to_le_bytes()); // url_len = 0
        v3.extend_from_slice(&17_377_800u32.to_le_bytes()); // prev_patch
        assert_eq!(v3.len(), 66);

        let parsed = SrmiManifest::parse(&v3);
        assert!(parsed.is_ok(), "SRMI v3 parse failed: {parsed:?}");
        if let Ok(m) = parsed {
            assert_eq!(m.version, 3);
            assert_eq!(m.patch_version, 17_377_843);
            assert_eq!(m.prev_patch, 17_377_800);
            assert_eq!(m.file_size, 2_307_298);
            assert_eq!(
                m.designv_filename(),
                "DesignV_93da3ceeff8eb6f95086ac8b054ae248.bytes"
            );
        }

        // Build SRMI v2 (62 bytes, no prev_patch)
        let mut v2 = v3[..62].to_vec();
        v2[4..6].copy_from_slice(&2u16.to_be_bytes());
        v2[8..12].copy_from_slice(&62u32.to_le_bytes());
        let parsed_v2 = SrmiManifest::parse(&v2);
        assert!(parsed_v2.is_ok(), "SRMI v2 parse failed: {parsed_v2:?}");
        if let Ok(m) = parsed_v2 {
            assert_eq!(m.version, 2);
            assert_eq!(m.prev_patch, 0);
        }

        // Trailing byte rejection
        v3.push(0xAA);
        assert!(matches!(
            SrmiManifest::parse(&v3),
            Err(DecodeError::TrailingBytes { .. })
        ));
    }

    #[test]
    fn test_designv_v4_parse_and_path_helpers() {
        assert_eq!(
            json_to_baked_path("Story/Discussion/Mission/1030101/DS103010102.json"),
            "BakedConfig/Story/Discussion/Mission/1030101/DS103010102.bytes"
        );
        assert_eq!(
            json_to_baked_path(r"\Config\Level\Mission\1000101\MissionInfo_1000101.json"),
            "BakedConfig/Config/Level/Mission/1000101/MissionInfo_1000101.bytes"
        );
        assert_eq!(
            json_to_baked_path("BakedConfig/Story/Mission/1000101/Story100010101.bytes"),
            "BakedConfig/Story/Mission/1000101/Story100010101.bytes"
        );

        let sub0 = designv_sub_id("BakedConfig/ConfigManifest.json");
        let sub1 = designv_sub_id("BakedConfig/ExcelOutput/Textmap_en.bytes");

        let mut buf = Vec::new();
        buf.extend_from_slice(&DESIGNV_MAGIC.to_be_bytes());
        buf.extend_from_slice(&DESIGNV_VERSION.to_be_bytes());
        buf.extend_from_slice(&2u32.to_be_bytes()); // 2 bundles
        buf.extend_from_slice(&2u32.to_be_bytes()); // 2 total entries

        // Bundle 0 (tag = "")
        buf.extend_from_slice(&sub0.to_be_bytes());
        buf.extend_from_slice(&[0x11u8; 16]);
        buf.extend_from_slice(&100u64.to_be_bytes());
        buf.extend_from_slice(&1u32.to_be_bytes());
        buf.extend_from_slice(&sub0.to_be_bytes());
        buf.extend_from_slice(&100u32.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&0u16.to_be_bytes()); // tag_len = 0
        buf.push(0x80);

        // Bundle 1 (tag = "en")
        buf.extend_from_slice(&sub1.to_be_bytes());
        buf.extend_from_slice(&[0x22u8; 16]);
        buf.extend_from_slice(&250u64.to_be_bytes());
        buf.extend_from_slice(&1u32.to_be_bytes());
        buf.extend_from_slice(&sub1.to_be_bytes());
        buf.extend_from_slice(&250u32.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&2u16.to_be_bytes());
        buf.extend_from_slice(b"en");
        buf.push(0x80);

        let parsed = DesignVIndex::parse(&buf);
        assert!(parsed.is_ok(), "DesignV parse failed: {parsed:?}");
        if let Ok(dv) = parsed {
            assert_eq!(dv.bundles.len(), 2);
            assert_eq!(dv.lookup(sub0), Some((0, 0, 100)));
            assert_eq!(dv.lookup(sub1), Some((1, 0, 250)));
            assert_eq!(
                dv.bundles[0].relative_path(),
                "11111111111111111111111111111111.bytes"
            );
            assert_eq!(
                dv.bundles[1].relative_path(),
                "en/22222222222222222222222222222222.bytes"
            );
            assert_eq!(dv.bundle_by_tag("en").map(|b| b.index), Some(1));
            assert_eq!(dv.all_sub_ids().len(), 2);
        }
    }

    #[test]
    fn test_fco_reader_primitives_and_dynamic_types() {
        let mut buf = Vec::new();
        buf.push(0xAB); // u8
        buf.push((-42i8).to_le_bytes()[0]); // i8
        buf.push(1); // bool
        encode_uvarint(u64::MAX, &mut buf);
        encode_uvarint(123_456, &mut buf);
        encode_svarint(i64::MIN, &mut buf);
        encode_svarint(-1, &mut buf);
        encode_svarint(i64::from(i32::MIN), &mut buf);
        buf.extend_from_slice(&3.5f32.to_le_bytes());
        buf.extend_from_slice(&(-42.25f64).to_le_bytes());
        encode_str("Hello 星穹", &mut buf);
        // TextID bin
        encode_svarint(-999, &mut buf);
        encode_uvarint(0xDEAD_BEEF_CAFE_BABE, &mut buf);
        // JsonEnum
        encode_uvarint(7, &mut buf);
        encode_uvarint(42, &mut buf);
        // DynamicFloat fixed
        buf.push(0);
        encode_svarint(100, &mut buf);
        // DynamicValue map { "k" => [true, 1.5f64, -7] }
        encode_svarint(4, &mut buf); // map
        encode_svarint(1, &mut buf); // 1 pair
        encode_svarint(5, &mut buf); // str
        encode_str("k", &mut buf);
        encode_svarint(3, &mut buf); // list
        encode_svarint(3, &mut buf); // 3 items
        encode_svarint(2, &mut buf);
        buf.push(1); // true
        encode_svarint(1, &mut buf);
        buf.extend_from_slice(&1.5f64.to_le_bytes());
        encode_svarint(0, &mut buf);
        encode_svarint(-7, &mut buf);

        let mut r = FcoReader::new(&buf);
        assert_eq!(r.read_u8().ok(), Some(0xAB));
        assert_eq!(r.read_i8().ok(), Some(-42));
        assert_eq!(r.read_bool().ok(), Some(true));
        assert_eq!(r.read_uvarint64().ok(), Some(u64::MAX));
        assert_eq!(r.read_uvarint32().ok(), Some(123_456));
        assert_eq!(r.read_svarint64().ok(), Some(i64::MIN));
        assert_eq!(r.read_svarint64().ok(), Some(-1));
        assert_eq!(r.read_svarint32().ok(), Some(i32::MIN));
        assert_eq!(r.read_f32().ok(), Some(3.5));
        assert_eq!(r.read_f64().ok(), Some(-42.25));
        assert_eq!(r.read_str().ok().as_deref(), Some("Hello 星穹"));
        assert_eq!(
            r.read_text_id_bin().ok(),
            Some((-999, 0xDEAD_BEEF_CAFE_BABE))
        );
        assert_eq!(r.read_json_enum().ok(), Some((7, 42)));

        let df = r.read_dynamic_float().ok();
        assert_eq!(
            df.as_ref()
                .and_then(|v| v.field("fixed"))
                .and_then(Value::as_fixpoint),
            Some(100)
        );

        let dv = r.read_dynamic_value().ok();
        assert!(
            dv.as_ref()
                .and_then(Value::as_map)
                .is_some_and(|m| m.len() == 1)
        );
        assert!(r.ensure_eof("test").is_ok());
    }

    #[test]
    fn test_textmap_parse_and_lookup() {
        let key1 = "UI_Common_Back";
        let h64_1 = designv_sub_id(key1);
        let h32_1 = stable_hash32(key1);

        let key2 = "Skill_Param_Desc";
        let h64_2 = designv_sub_id(key2);
        let h32_2 = stable_hash32(key2);

        let mut buf = Vec::new();
        encode_svarint(2, &mut buf);
        // Row 1: mask = 0x03 (no HasParam)
        encode_uvarint(0x03, &mut buf);
        encode_svarint(i64::from(h32_1), &mut buf);
        encode_uvarint(h64_1, &mut buf);
        encode_str("Back", &mut buf);
        // Row 2: mask = 0x07 (HasParam = true)
        encode_uvarint(0x07, &mut buf);
        encode_svarint(i64::from(h32_2), &mut buf);
        encode_uvarint(h64_2, &mut buf);
        encode_str("Deals #1[i]% DMG", &mut buf);
        buf.push(1);

        let tm = TextMap::parse(&buf);
        assert!(tm.is_ok(), "TextMap parse failed: {tm:?}");
        if let Ok(tm) = tm {
            assert_eq!(tm.len(), 2);
            assert!(!tm.is_empty());
            assert_eq!(tm.get_by_key(key1).map(|e| e.text.as_str()), Some("Back"));
            assert_eq!(tm.get_by_key(key1).map(|e| e.has_param), Some(false));
            assert_eq!(tm.get(h64_2).map(|e| e.has_param), Some(true));
            assert_eq!(tm.keys().count(), 2);
            assert_eq!(tm.iter().count(), 2);
        }
    }

    #[test]
    fn test_dynamic_decoder_synthetic_edge_cases() {
        let mut types = HashMap::new();
        // Zero-byte polymorphic subclass (reads_bytes = false)
        types.insert(
            "RPG.GameCore.ZeroByteSub".to_string(),
            TypeSchema {
                name: "RPG.GameCore.ZeroByteSub".to_string(),
                reads_bytes: false,
                is_struct: false,
                mask_words: 0,
                fields: vec![],
            },
        );
        // Tail-call 1-byte empty subclass (reads_bytes = true, fields = [])
        types.insert(
            "RPG.GameCore.TailCallSub".to_string(),
            TypeSchema {
                name: "RPG.GameCore.TailCallSub".to_string(),
                reads_bytes: true,
                is_struct: false,
                mask_words: 1,
                fields: vec![],
            },
        );
        // Wide 4-word mask root with bit 151, RawU8 enum (>= 128!), SpecialTypes quat_4f, poly list
        types.insert(
            "RPG.GameCore.WideRoot".to_string(),
            TypeSchema {
                name: "RPG.GameCore.WideRoot".to_string(),
                reads_bytes: true,
                is_struct: false,
                mask_words: 4,
                fields: vec![
                    FieldSchema {
                        bit: 0,
                        name: "ByteEnum".to_string(),
                        type_name: "RPG.GameCore.MyByteEnum".to_string(),
                        wire: FieldWire::Default,
                    },
                    FieldSchema {
                        bit: 1,
                        name: "Rot".to_string(),
                        type_name: "OBF_QUAT_4F".to_string(),
                        wire: FieldWire::Default,
                    },
                    FieldSchema {
                        bit: 151,
                        name: "Tasks".to_string(),
                        type_name: "RPG.GameCore.BaseTask[]".to_string(),
                        wire: FieldWire::Default,
                    },
                ],
            },
        );

        let mut dispatchers = HashMap::new();
        let mut slots = HashMap::new();
        slots.insert(1, "RPG.GameCore.ZeroByteSub".to_string());
        slots.insert(2, "RPG.GameCore.TailCallSub".to_string());
        dispatchers.insert("RPG.GameCore.BaseTask".to_string(), slots);

        let mut enums = HashMap::new();
        enums.insert("RPG.GameCore.MyByteEnum".to_string(), EnumWireKind::RawU8);

        let registry = SchemaRegistry {
            game_version: "Test".to_string(),
            types,
            dispatchers,
            excel_files: HashMap::new(),
            enums,
            special_types: SpecialTypes {
                quat_4f: "OBF_QUAT_4F".to_string(),
                ..SpecialTypes::default()
            },
        };

        // Encode a WideRoot instance: bits 0, 1, 151 (word 2 bit 23 = 1 << 23)
        let mut raw = Vec::new();
        encode_uvarint(0b11, &mut raw); // word 0: bits 0 & 1
        encode_uvarint(0, &mut raw); // word 1: 0
        encode_uvarint(1u64 << 23, &mut raw); // word 2: bit 151 (128 + 23)
        encode_uvarint(0, &mut raw); // word 3: 0
        raw.push(200u8); // RawU8 enum = 200 (>= 128, single byte, NOT varint!)
        for f in [1.0f32, 2.0, 3.0, 4.0] {
            raw.extend_from_slice(&f.to_le_bytes());
        }
        encode_svarint(2, &mut raw); // Tasks array len = 2
        encode_uvarint(1, &mut raw); // slot 1 -> ZeroByteSub (0 bytes!)
        encode_uvarint(2, &mut raw); // slot 2 -> TailCallSub (1 mask byte 0x00!)
        encode_uvarint(0, &mut raw);

        let dec = DynamicDecoder::new(&registry);
        let decoded = dec.decode_config_root(&raw, "RPG.GameCore.WideRoot");
        assert!(decoded.is_ok(), "WideRoot decode failed: {decoded:?}");
        if let Ok(v) = decoded {
            assert_eq!(v.field("ByteEnum").and_then(Value::as_u64), Some(200));
            assert_eq!(
                v.field("Rot").and_then(Value::as_list).map(<[Value]>::len),
                Some(4)
            );
            let tasks = v.field("Tasks").and_then(Value::as_list);
            assert_eq!(tasks.map(<[Value]>::len), Some(2));
            if let Some(ts) = tasks {
                assert_eq!(ts[0].type_name(), Some("RPG.GameCore.ZeroByteSub"));
                assert_eq!(ts[1].type_name(), Some("RPG.GameCore.TailCallSub"));
            }
        }

        // Empty Excel table cases: [], [0x00], [0x00, 0x00]
        let ef = ExcelFileSchema {
            hash64: 0,
            path: "BakedConfig/ExcelOutput/EmptyTest.bytes".to_string(),
            row_class: "RPG.GameCore.WideRoot".to_string(),
            has_hash_index: true,
            is_indexed: false,
        };
        assert_eq!(
            dec.decode_excel_table(&[], &ef).ok().map(|r| r.len()),
            Some(0)
        );
        assert_eq!(
            dec.decode_excel_table(&[0x00], &ef).ok().map(|r| r.len()),
            Some(0)
        );
        assert_eq!(
            dec.decode_excel_table(&[0x00, 0x00], &ef)
                .ok()
                .map(|r| r.len()),
            Some(0)
        );
    }

    // -------------------------------------------------------------------------
    // Live v4.7 Full Verification Test:
    //   - ALL 2,192 / 2,192 ExcelOutput tables (921,066 rows) strict EOF, 0 errors
    //   - EN (492,775), JP (492,775), CN (495,527) TextMaps strict EOF, 0 errors
    //   - 4-pass derive_path_table (>= 113,876 paths)
    //   - ALL 96,246+ text-relevant B1/B6 configs strict EOF, 0 errors
    // -------------------------------------------------------------------------

    #[test]
    fn test_live_star_rail_4_7_full_designdata_verification() {
        let game_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("vendor")
            .join("StarRail_4.7");
        let dd_dir = Path::new(
            r"C:\Users\cabbage\.gemini\antigravity-cli\brain\ec989288-d553-49f9-a5dc-17877014554a\scratch\cdn_cache\DesignData\Windows",
        );
        if !game_dir.is_dir() || !dd_dir.is_dir() {
            return;
        }

        let t_total = Instant::now();

        // 1. Open DesignDataArchive (SRMI + DesignV v4)
        let archive = DesignDataArchive::open(dd_dir);
        assert!(
            archive.is_ok(),
            "DesignDataArchive::open failed: {archive:?}"
        );
        let Ok(archive) = archive else {
            return;
        };
        assert_eq!(archive.srmi().map(|m| m.patch_version), Some(17_377_843));
        assert_eq!(archive.index().bundles.len(), 33);
        assert_eq!(archive.index().total_entry_count, 144_123);

        // 2. Load IL2CPP metadata & derive unified SchemaRegistry (zero external files)
        let meta = Il2CppMetadata::load(&game_dir);
        assert!(meta.is_ok(), "Il2CppMetadata::load failed: {meta:?}");
        let Ok(meta) = meta else {
            return;
        };
        let all_sub_ids = archive.all_sub_ids();
        let registry = derive_schema_registry(&meta, "StarRail_4.7_17377843", &all_sub_ids);
        assert!(
            registry.is_ok(),
            "derive_schema_registry failed: {registry:?}"
        );
        let Ok(registry) = registry else {
            return;
        };
        let decoder = DynamicDecoder::new(&registry);

        // 3. Gate 1: Decode ALL 2,192 / 2,192 ExcelOutput tables to strict EOF
        let t_excel = Instant::now();
        let excel_files: Vec<&ExcelFileSchema> = registry.excel_files.values().collect();
        assert_eq!(excel_files.len(), 2_192);

        let excel_outcomes: Vec<Result<usize, String>> = excel_files
            .par_iter()
            .map(|ef| {
                let raw = archive
                    .get_entry(ef.hash64)
                    .map_err(|e| format!("{}: {e}", ef.path))?
                    .ok_or_else(|| format!("missing entry: {}", ef.path))?;
                let rows = decoder
                    .decode_excel_table(raw, ef)
                    .map_err(|e| format!("{} ({}): {e}", ef.path, ef.row_class))?;
                Ok(rows.len())
            })
            .collect();

        let mut excel_ok = 0usize;
        let mut excel_rows = 0usize;
        let mut excel_errs = Vec::new();
        for res in excel_outcomes {
            match res {
                Ok(n) => {
                    excel_ok += 1;
                    excel_rows += n;
                }
                Err(e) => excel_errs.push(e),
            }
        }
        let excel_ms = t_excel.elapsed().as_millis();
        eprintln!(
            "[LIVE ExcelOutput] passed={excel_ok}/2192, rows={excel_rows}, errors={}, time={excel_ms}ms",
            excel_errs.len()
        );
        assert!(
            excel_errs.is_empty(),
            "ExcelOutput decode errors ({}): {:?}",
            excel_errs.len(),
            &excel_errs[..excel_errs.len().min(10)]
        );
        assert_eq!(excel_ok, 2_192);
        assert_eq!(excel_rows, 921_066);

        // 4. Gate 2: Decode EN, JP, CN TextMaps to strict EOF
        let t_tm = Instant::now();
        for (lang, expected_rows) in [("en", 492_775usize), ("jp", 492_775), ("cn", 495_527)] {
            let tm = archive.load_textmap(lang);
            assert!(tm.is_ok(), "TextMap {lang} failed: {tm:?}");
            if let Ok(tm) = tm {
                assert_eq!(tm.len(), expected_rows, "TextMap {lang} row count mismatch");
                assert!(
                    tm.get_by_key("Textmap_Avatar_Name_1001").is_some()
                        || tm.get_by_key(&format!("Default_Nickname_{lang}")).is_some()
                        || !tm.is_empty(),
                    "TextMap {lang} unexpectedly empty"
                );
            }
        }
        let tm_ms = t_tm.elapsed().as_millis();
        eprintln!(
            "[LIVE TextMap] en=492775, jp=492775, cn=495527 (strict EOF, 0 errors), time={tm_ms}ms"
        );

        // 5. Gate 3: 4-Pass Runtime HSRP Path Derivation (>= 113,876 paths)
        let t_hsrp = Instant::now();
        let path_table = derive_path_table(&archive, &registry, meta.string_literals_slice());
        assert!(
            path_table.is_ok(),
            "derive_path_table failed: {path_table:?}"
        );
        let Ok(path_table) = path_table else {
            return;
        };
        let hsrp_ms = t_hsrp.elapsed().as_millis();
        let mut by_bundle: HashMap<u8, usize> = HashMap::new();
        for entry in path_table.entries.values() {
            *by_bundle.entry(entry.bundle_idx).or_insert(0) += 1;
        }
        eprintln!(
            "[LIVE HSRP] resolved={} paths (by_bundle={by_bundle:?}), time={hsrp_ms}ms",
            path_table.len()
        );

        // Cross-check against reference v5 JSON if present (for diagnostics)
        let ref_v5_path = Path::new(
            r"C:\Users\cabbage\.gemini\antigravity-cli\brain\ec989288-d553-49f9-a5dc-17877014554a\scratch\story_configs\designv_resolved_paths_v5.json",
        );
        if ref_v5_path.is_file()
            && let Ok(txt) = std::fs::read_to_string(ref_v5_path)
            && let Ok(v5) = serde_json::from_str::<HashMap<String, serde_json::Value>>(&txt)
        {
            let mut missing_vs_v5 = Vec::new();
            for (hx, info) in &v5 {
                if let Ok(h) = u64::from_str_radix(hx, 16)
                    && path_table.get(h).is_none()
                {
                    let p = info.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    missing_vs_v5.push(p.to_string());
                }
            }
            eprintln!(
                "[LIVE HSRP vs v5] v5={}, ours={}, missing_from_v5={}",
                v5.len(),
                path_table.len(),
                missing_vs_v5.len()
            );
            if !missing_vs_v5.is_empty() {
                missing_vs_v5.sort();
                eprintln!(
                    "  sample missing ({}): {:?}",
                    missing_vs_v5.len(),
                    &missing_vs_v5[..missing_vs_v5.len().min(20)]
                );
            }
        }
        assert!(
            path_table.len() >= 113_876,
            "HSRP path count {} < 113,876 target",
            path_table.len()
        );

        // 6. Gate 4: Decode ALL mapped B1/B6 story/level/mission/rogue/subtitle configs to strict EOF
        let t_cfg = Instant::now();
        let config_targets: Vec<(u64, &str, &'static str)> = path_table
            .entries
            .iter()
            .filter_map(|(&h, pe)| {
                if pe.bundle_idx != 1 && pe.bundle_idx != 6 {
                    return None;
                }
                let rt = infer_config_root_type(&pe.path)?;
                Some((h, pe.path.as_str(), rt))
            })
            .collect();

        let cfg_outcomes: Vec<Result<(), String>> = config_targets
            .par_iter()
            .map(|&(h, path, root_type)| {
                let raw = archive
                    .get_entry(h)
                    .map_err(|e| format!("{path}: {e}"))?
                    .ok_or_else(|| format!("missing entry: {path}"))?;
                decoder
                    .decode_config_root(raw, root_type)
                    .map(|_| ())
                    .map_err(|e| format!("{path} ({root_type}): {e}"))
            })
            .collect();

        let mut cfg_ok = 0usize;
        let mut cfg_errs = Vec::new();
        for res in cfg_outcomes {
            match res {
                Ok(()) => cfg_ok += 1,
                Err(e) => cfg_errs.push(e),
            }
        }
        let cfg_ms = t_cfg.elapsed().as_millis();
        eprintln!(
            "[LIVE B1/B6 Configs] passed={cfg_ok}/{}, errors={}, time={cfg_ms}ms (total={}ms)",
            config_targets.len(),
            cfg_errs.len(),
            t_total.elapsed().as_millis()
        );
        assert!(
            cfg_errs.is_empty(),
            "B1/B6 config decode errors ({}): {:?}",
            cfg_errs.len(),
            &cfg_errs[..cfg_errs.len().min(10)]
        );
        assert!(
            cfg_ok >= 96_246,
            "B1/B6 decoded count {cfg_ok} < 96,246 target"
        );
    }
}
