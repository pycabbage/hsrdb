//! Pure Safe-Rust runtime IL2CPP metadata decryption and PE64 section reader for Honkai: Star Rail.
//!
//! Works identically across Windows, Linux, and macOS with `#![forbid(unsafe_code)]`, zero
//! hardcoded RVAs, zero hardcoded obfuscation keys/constants, and without loading the ~340 MiB
//! `il2cpp` code section during metadata bootstrap.

pub mod anchor;
pub mod error;
pub mod metadata;
pub mod micro_eval;
pub mod pe;

pub use error::Il2CppError;
pub use metadata::{
    EnumWireKind, FieldDef, Il2CppMetadata, ImageDef, MethodDef, MethodParam, TypeDef, TypeKind,
};
pub use pe::{
    FINGERPRINT_FORMAT_VERSION, GameFiles, PeImage, PeSection, PeSliceReader,
    compute_game_fingerprint, locate_game_files,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::micro_eval::{AluOp, AluProgram};
    use std::path::PathBuf;
    use std::time::Instant;

    #[test]
    fn test_alu_program_eval() {
        // Test chained LCG + masks + key operations
        let prog = AluProgram {
            ops: vec![
                AluOp::MulImm(0x31e1),
                AluOp::XorImm(0x3391_4937),
                AluOp::MulImm(0x2c03_f17d),
                AluOp::Shr(23),
                AluOp::MulImm(0x540c_c9f4),
                AluOp::Shr(21),
                AluOp::AddImm(0x71bc_7861),
                AluOp::Mask32,
            ],
        };
        assert_eq!(prog.eval_u32(0, 0), 0xcc9b_70c0);

        let field = AluProgram {
            ops: vec![AluOp::XorImm(0x67e9_0dc5), AluOp::SubKey, AluOp::Mask32],
        };
        assert_eq!(
            field.eval_u32(0x1234_5678, 0x0000_0001),
            (0x1234_5678u32 ^ 0x67e9_0dc5).wrapping_sub(1)
        );
    }

    #[test]
    fn test_synthetic_pe64_parse_and_rva_conversion() {
        let dir = std::env::temp_dir().join(format!("hsr_il2cpp_pe_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let pe_path = dir.join("synthetic.dll");

        let mut buf = vec![0u8; 0x1000];
        // DOS header
        buf[0..2].copy_from_slice(b"MZ");
        buf[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        // PE header at 0x80
        buf[0x80..0x84].copy_from_slice(b"PE\0\0");
        buf[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        buf[0x86..0x88].copy_from_slice(&2u16.to_le_bytes()); // 2 sections
        buf[0x88..0x8c].copy_from_slice(&0x6789_abcd_u32.to_le_bytes()); // TimeDateStamp
        buf[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes()); // SizeOfOptionalHeader = 240
        // Optional header at 0x98
        buf[0x98..0x9a].copy_from_slice(&0x020bu16.to_le_bytes()); // PE32+
        buf[0x98 + 24..0x98 + 32].copy_from_slice(&0x1_8000_0000u64.to_le_bytes()); // ImageBase
        buf[0x98 + 56..0x98 + 60].copy_from_slice(&0x4000u32.to_le_bytes()); // SizeOfImage
        // Section 0 (.text) at 0x98 + 0xf0 = 0x188
        let s0 = 0x188;
        buf[s0..s0 + 5].copy_from_slice(b".text");
        buf[s0 + 8..s0 + 12].copy_from_slice(&0x400u32.to_le_bytes()); // VSize
        buf[s0 + 12..s0 + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // VA
        buf[s0 + 16..s0 + 20].copy_from_slice(&0x400u32.to_le_bytes()); // RawSize
        buf[s0 + 20..s0 + 24].copy_from_slice(&0x400u32.to_le_bytes()); // RawOff
        buf[s0 + 36..s0 + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes()); // RX
        // Section 1 (.rdata) at 0x1b0
        let s1 = s0 + 40;
        buf[s1..s1 + 6].copy_from_slice(b".rdata");
        buf[s1 + 8..s1 + 12].copy_from_slice(&0x400u32.to_le_bytes());
        buf[s1 + 12..s1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        buf[s1 + 16..s1 + 20].copy_from_slice(&0x400u32.to_le_bytes());
        buf[s1 + 20..s1 + 24].copy_from_slice(&0x800u32.to_le_bytes());
        buf[s1 + 36..s1 + 40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
        // Write payload at .text+0x10 (file offset 0x410)
        buf[0x410..0x414].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);

        assert!(std::fs::write(&pe_path, &buf).is_ok());

        let pe = PeImage::open(&pe_path).ok();
        assert!(pe.is_some());
        if let Some(pe) = pe {
            assert_eq!(pe.image_base(), 0x1_8000_0000);
            assert_eq!(pe.time_date_stamp(), 0x6789_abcd);
            assert_eq!(pe.sections().len(), 2);
            assert_eq!(pe.rva_to_file_offset(0x1010), Some(0x410));
            assert_eq!(pe.file_offset_to_rva(0x410), Some(0x1010));
            assert_eq!(pe.rva_to_file_offset(0x9999), None);
            assert_eq!(pe.va_to_rva(0x1_8000_1010), Some(0x1010));
            assert_eq!(
                pe.read_rva_slice(0x1010, 4).ok(),
                Some(vec![0xde, 0xad, 0xbe, 0xef])
            );
            let sorted = vec![0x1000, 0x1010, 0x1090];
            assert_eq!(pe.method_span_bound(0x1010, &sorted, 0x400), 0x80);
            assert_eq!(pe.method_span_bound(0x1090, &sorted, 0x100), 0x100);
        }

        let _ = std::fs::remove_file(&pe_path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn test_missing_game_dir_returns_error() {
        let missing =
            std::env::temp_dir().join(format!("hsr_il2cpp_does_not_exist_{}", std::process::id()));
        let err = Il2CppMetadata::load(&missing);
        assert!(matches!(err, Err(Il2CppError::MissingFile(_))));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn test_live_star_rail_4_7_full_metadata_load() {
        let game_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("vendor/StarRail_4.7");
        if !game_dir.exists() {
            // Gracefully skip on machines without local game installation
            return;
        }

        // 1. Fingerprint speed & determinism check
        let t_fp = Instant::now();
        let fp1 = compute_game_fingerprint(&game_dir, "93da3ceeff8eb6f95086ac8b054ae248");
        assert!(fp1.is_ok(), "fingerprint failed: {fp1:?}");
        let fp1 = fp1.unwrap_or_default();
        let fp_ms = t_fp.elapsed().as_millis();
        assert_eq!(fp1.len(), 64);
        let fp2 = compute_game_fingerprint(&game_dir, "93DA3CEEFF8EB6F95086AC8B054AE248")
            .unwrap_or_default();
        assert_eq!(fp1, fp2, "fingerprint must normalize DesignV MD5 case");
        let fp3 = compute_game_fingerprint(&game_dir, "00000000000000000000000000000000")
            .unwrap_or_default();
        assert_ne!(fp1, fp3, "fingerprint must change when DesignV MD5 changes");

        // 2. Full cold metadata load (zero hardcoded RVAs/constants)
        let t0 = Instant::now();
        let meta = Il2CppMetadata::load(&game_dir);
        assert!(meta.is_ok(), "Il2CppMetadata::load failed: {meta:?}");
        let Ok(meta) = meta else {
            return;
        };
        let cold_ms = t0.elapsed().as_millis();

        eprintln!(
            "LIVE v4.7: fp={fp_ms}ms, cold_load={cold_ms}ms, images={}, types={}, methods={}, typeinfo={}, methodinfo={}, strlits={} (slots={}, utf8_errs={})",
            meta.images.len(),
            meta.types.len(),
            meta.total_methods,
            meta.rva_to_typeinfo.len(),
            meta.rva_to_methodinfo.len(),
            meta.string_literals_slice().len(),
            meta.string_literal_slot_count(),
            meta.string_literal_utf8_errors(),
        );

        // Exact v4.7 counts
        assert_eq!(meta.images.len(), 143);
        assert_eq!(meta.images[0].name, "mscorlib.dll");
        assert_eq!(meta.types.len(), 85_219);
        assert_eq!(meta.total_methods, 776_172);
        let counted_methods: usize = meta.types.iter().map(|t| t.methods.len()).sum();
        assert_eq!(counted_methods, 776_172);

        // RPG.GameCore.TextmapRow.FromBinary RVA & fields
        let textmap_row = meta.type_by_full_name("RPG.GameCore.TextmapRow");
        assert!(textmap_row.is_some(), "RPG.GameCore.TextmapRow missing");
        if let Some(tr) = textmap_row {
            assert_eq!(tr.kind, TypeKind::Class);
            let from_bin = tr.methods.iter().find(|m| m.name == "FromBinary");
            assert!(from_bin.is_some(), "TextmapRow.FromBinary missing");
            if let Some(m) = from_bin {
                assert_eq!(m.rva, 0x1ee3_2010);
                assert!(!m.params.is_empty());
            }
            assert!(
                tr.fields
                    .iter()
                    .any(|f| f.name == "ID" && f.type_name == "RPG.Client.TextID")
            );
            assert!(
                tr.fields
                    .iter()
                    .any(|f| f.name == "Text" && f.type_name == "string")
            );
            assert!(
                tr.fields
                    .iter()
                    .any(|f| f.name == "HasParam" && f.type_name == "bool")
            );
        }

        // RPG.Client.TextID fields (`hash` + `hash64`)
        let text_id = meta.type_by_full_name("RPG.Client.TextID");
        assert!(text_id.is_some(), "RPG.Client.TextID missing");
        if let Some(tid) = text_id {
            assert_eq!(tid.kind, TypeKind::Struct);
            let f_hash = tid.fields.iter().find(|f| f.name == "hash");
            let f_hash64 = tid.fields.iter().find(|f| f.name == "hash64");
            assert!(f_hash.is_some());
            assert!(f_hash64.is_some());
            if let (Some(h), Some(h64)) = (f_hash, f_hash64) {
                assert_eq!(h.type_name, "int");
                assert_eq!(h64.type_name, "ulong");
                assert!(!h.is_static);
                assert!(!h64.is_static);
            }
        }

        // Enum underlying type & default_int_value verification
        let pak_enum = meta.type_by_full_name("RPG.Client.ServerDispatchReturnCode");
        assert!(pak_enum.is_some(), "ServerDispatchReturnCode enum missing");
        if let Some(pe_td) = pak_enum {
            assert_eq!(pe_td.kind, TypeKind::Enum);
            assert_eq!(meta.enum_underlying_type(pe_td.index), Some("int"));
            assert_eq!(
                meta.enum_wire_kind(pe_td.index),
                Some(EnumWireKind::SignedVarint)
            );
            let ver_err = pe_td.fields.iter().find(|f| f.name == "VersionError");
            assert_eq!(ver_err.and_then(|f| f.default_int_value), Some(3));
        }

        // rva_to_typeinfo / rva_to_methodinfo non-empty + verified live v4.7 slot spot checks
        assert!(!meta.rva_to_typeinfo.is_empty());
        assert!(!meta.rva_to_methodinfo.is_empty());
        assert_eq!(meta.rva_to_typeinfo_name.len(), 130_294);
        assert_eq!(meta.rva_to_methodinfo.len(), 220_054);
        assert_eq!(
            meta.resolve_typeinfo_slot(0x991_bb60),
            Some("RPG.GameCore.ActivateServerGameplayCounter")
        );
        let slot0_mi = meta
            .rva_to_methodinfo
            .get(&0x9a9_5c30)
            .and_then(|&midx| meta.method_by_index(midx));
        assert!(slot0_mi.is_some());
        if let Some((td, m)) = slot0_mi {
            assert_eq!(td.name, "BEMKAFNMJIK");
            assert_eq!(m.rva, 501_921_664);
        }

        // String literals decoded with 0 UTF-8 errors + known live samples & slot lookup
        let lits = meta.string_literals();
        assert!(lits.is_ok());
        let lits = lits.unwrap_or_default();
        assert_eq!(lits.len(), 137_390);
        assert_eq!(meta.string_literal_utf8_errors(), 0);
        assert_eq!(
            lits[0],
            "The specified cipher mode is not valid for this algorithm."
        );
        assert_eq!(lits[50_000], "ChallengeTierceStagePlan");
        assert_eq!(lits[100_000], "GetTalkTextID");
        assert_eq!(meta.string_literal_slot_count(), 137_390);
        assert!(meta.resolve_string_literal_slot(0x9cb_cb28).is_some());
    }
}
