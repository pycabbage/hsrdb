#![allow(clippy::cast_possible_wrap, clippy::too_many_lines)]
//! Zero-hardcoded runtime schema and polymorphic dispatcher extractor.
//!
//! Derives all `ExcelOutput` table schemas & file mappings, all `309` polymorphic dispatchers
//! (`32` static delegate-array + `277` inline switch/branch), all Story/Level config schemas,
//! all referenced enum wire encodings, and all structurally identified obfuscated primitive types
//! directly from [`hsr_il2cpp::Il2CppMetadata`] and targeted on-demand slices of
//! `GameAssembly.dll` via `iced-x86` and `rayon`.
//!
//! Uses `#![forbid(unsafe_code)]`, zero hardcoded RVAs, zero hardcoded obfuscated class/method
//! names, and never loads the full ~340 MiB `il2cpp` PE section into memory.

use crate::error::SchemaError;
use crate::types::{
    EnumWireKind, ExcelFileSchema, FieldSchema, FieldWire, SchemaRegistry, SpecialTypes, TypeSchema,
};
use hsr_il2cpp::{Il2CppMetadata, MethodDef, PeSliceReader, TypeDef, TypeKind};
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::BuildHasher;
use std::time::Instant;
use tracing::info;
use xxhash_rust::xxh64::xxh64;

/// Config assembly images scanned for binary-deserializable types and polymorphic hierarchies.
const CONFIG_IMAGES: &[&str] = &[
    "RPG.GameCore.Config.dll",
    "Assembly-CSharp.dll",
    "RPG.GameCore.dll",
];

/// `ExcelOutput` path prefixes tested when matching loader string literals against `DesignV` hashes.
const EXCEL_PATH_PREFIXES: &[&str] = &[
    "BakedConfig/ExcelOutput/",
    "BakedConfig/ExcelOutputAdventureGame/",
    "BakedConfig/ExcelOutputGameCore/",
];

/// `ExcelOutput` filename suffixes tested when matching loader string literals against `DesignV` hashes.
const EXCEL_PATH_SUFFIXES: &[&str] = &["", ".bytes", ".binary_header.bytes"];

/// Public non-obfuscated primitive/special types that never have bitmask schemas of their own.
const PUBLIC_SPECIAL_PRIMS: &[&str] = &[
    "bool",
    "byte",
    "sbyte",
    "short",
    "ushort",
    "int",
    "uint",
    "long",
    "ulong",
    "float",
    "double",
    "string",
    "RPG.Client.TextID",
    "RPG.GameCore.FixPoint",
    "RPG.GameCore.StringHash",
    "RPG.GameCore.FormatString",
    "RPG.GameCore.FilePath",
    "RPG.GameCore.JsonEnum",
    "RPG.GameCore.DynamicFloat",
    "RPG.GameCore.DynamicValue",
    "RPG.GameCore.FixVec2",
    "RPG.GameCore.FixVec3",
    "RPG.GameCore.IVec2",
    "RPG.IVec3",
    "RPG.MVector2",
    "RPG.MVector3",
    "RPG.MColor",
    "RPG.MRect",
    "System.DateTime",
    "RPG.FloatCurveFrame",
    "RPG.Vector3CurveFrame",
    "RPG.Vector4CurveFrame",
    "RPG.GameCore.SurfaceType",
    "RPG.GameCore.ThreadTaskType",
];

/// Structurally bootstrapped serializer primitives and helper RVAs (zero hardcoded symbols/RVAs).
#[derive(Debug, Clone)]
pub struct BootstrapInfo {
    /// Obfuscated binary reader class name (e.g. `param[0]` of `RPG.GameCore.TextmapRow.FromBinary`).
    pub reader_type: String,
    /// Obfuscated serializer helper class declaring `(BinaryReader, ref string)` and primitive readers.
    pub serializer_helper_type: String,
    /// RVA of `il2cpp_object_new` (`RVA_ALLOC`).
    pub rva_alloc: u64,
    /// RVA of the unsigned LEB128 varint reader `(BinaryReader) -> ulong`.
    pub rva_read_varint: u64,
    /// RVA of the UTF-8 string reader `(BinaryReader, ref string) -> void`.
    pub rva_read_string: u64,
    /// All helper RVAs reading a 64-bit bitmask (`1 x ulong`).
    pub rvas_bitmask64: HashSet<u64>,
    /// All helper RVAs reading a 128-bit bitmask (`2 x ulong`).
    pub rvas_bitmask128: HashSet<u64>,
    /// All helper RVAs reading a 256-bit bitmask (`4 x ulong`).
    pub rvas_bitmask256: HashSet<u64>,
    /// All helper RVAs reading binary `TextID` (`svarint32 + uvarint64`).
    pub rvas_textid_bin: HashSet<u64>,
    /// All helper RVAs reading string-encoded `TextID` (`string -> xxHash64`).
    pub rvas_textid_str: HashSet<u64>,
    /// Structurally identified cold runtime helper RVAs (`init_runtime_metadata`, `raise_nre`, etc.).
    pub cold_stub_rvas: HashSet<u64>,
    /// Structurally identified obfuscated primitive type names.
    pub special_types: SpecialTypes,
}

impl BootstrapInfo {
    #[inline]
    fn is_mask_reader(&self, rva: u64) -> Option<u8> {
        if rva == self.rva_read_varint || self.rvas_bitmask64.contains(&rva) {
            Some(1)
        } else if self.rvas_bitmask128.contains(&rva) {
            Some(2)
        } else if self.rvas_bitmask256.contains(&rva) {
            Some(4)
        } else {
            None
        }
    }

    #[inline]
    fn is_special_prim(&self, type_name: &str) -> bool {
        PUBLIC_SPECIAL_PRIMS.contains(&type_name) || self.special_types.contains(type_name)
    }
}

/// Pure Safe-Rust runtime schema deriver backed by [`Il2CppMetadata`] and `iced-x86`.
#[derive(Debug)]
pub struct SchemaDeriver<'a> {
    meta: &'a Il2CppMetadata,
    bootstrap: BootstrapInfo,
}

impl<'a> SchemaDeriver<'a> {
    /// Runs Step A (structural bootstrap) against `meta` and prepares a [`SchemaDeriver`].
    pub fn new(meta: &'a Il2CppMetadata) -> Result<Self, SchemaError> {
        let bootstrap = run_structural_bootstrap(meta)?;
        Ok(Self { meta, bootstrap })
    }

    /// Returns the structurally bootstrapped serializer primitives and RVAs.
    #[must_use]
    pub fn bootstrap(&self) -> &BootstrapInfo {
        &self.bootstrap
    }

    /// Derives the complete unified [`SchemaRegistry`] (Excel + Story + all polymorphic dispatchers
    /// + enum wire table + special primitive types).
    ///
    /// Pass the live `DesignV` `sub_id` hash set (`designv_sub_ids`) to map all `ExcelOutput` data
    /// files (`B2`/`B3`/`B4`). If `designv_sub_ids` is empty, Excel file mapping is skipped while
    /// all Excel Row schemas, Story schemas, dispatchers, and enums are still extracted.
    pub fn derive<S: BuildHasher + Sync>(
        &self,
        game_version: impl Into<String>,
        designv_sub_ids: &HashSet<u64, S>,
    ) -> Result<SchemaRegistry, SchemaError> {
        let t0 = Instant::now();
        let game_version = game_version.into();

        // Step B: Discover ExcelOutput loaders, row classes, and DesignV file mappings
        let (excel_row_classes, excel_files) = self.discover_excel_loaders(designv_sub_ids)?;

        // Pre-index all static deserializer methods once for Steps C and D
        let deser_rva_to_type = self.build_deser_rva_map();

        // Step C: Discover all polymorphic dispatchers (32 array + 277 inline) and normalize reads_bytes
        let disp_result = self.discover_polymorphic_dispatchers(&deser_rva_to_type)?;

        // Step D: Collect all seed types and BFS-extract all schemas (Excel + Story unified)
        let types =
            self.extract_all_schemas(&excel_row_classes, &disp_result, &deser_rva_to_type)?;

        // Verify 0 missing dispatcher target classes in `types`
        let mut missing_targets = 0usize;
        for slots in disp_result.dispatchers.values() {
            for target_cls in slots.values() {
                if !types.contains_key(target_cls) {
                    missing_targets += 1;
                }
            }
        }
        if missing_targets > 0 {
            return Err(SchemaError::ValidationFailed(format!(
                "{missing_targets} polymorphic dispatcher target classes missing from extracted types"
            )));
        }

        // Collect 3-way EnumWireKind for ALL referenced enums (including inside arrays/generics)
        let enums = self.collect_referenced_enums(&types);

        info!(
            elapsed_ms = t0.elapsed().as_millis(),
            types = types.len(),
            dispatchers = disp_result.dispatchers.len(),
            dispatcher_slots = disp_result
                .dispatchers
                .values()
                .map(HashMap::len)
                .sum::<usize>(),
            excel_files = excel_files.len(),
            enums = enums.len(),
            "derived unified SchemaRegistry"
        );

        Ok(SchemaRegistry {
            game_version,
            types,
            dispatchers: disp_result.dispatchers,
            excel_files,
            enums,
            special_types: self.bootstrap.special_types.clone(),
        })
    }
}

/// Convenience entry point: bootstraps and derives a complete [`SchemaRegistry`] from `meta`.
pub fn derive_schema_registry<S: BuildHasher + Sync>(
    meta: &Il2CppMetadata,
    game_version: impl Into<String>,
    designv_sub_ids: &HashSet<u64, S>,
) -> Result<SchemaRegistry, SchemaError> {
    let deriver = SchemaDeriver::new(meta)?;
    deriver.derive(game_version, designv_sub_ids)
}

// =============================================================================
// Step A — Zero-Hardcoded Structural Bootstrap
// =============================================================================

fn run_structural_bootstrap(meta: &Il2CppMetadata) -> Result<BootstrapInfo, SchemaError> {
    let pe = meta.pe();
    let sorted_rvas = meta.sorted_method_rvas();
    let mut reader = pe.open_reader()?;

    // 1. BinaryReaderType from public RPG.GameCore.TextmapRow.FromBinary (fallback: LevelGraphConfig.FromBinary)
    let textmap_td = meta
        .type_by_full_name("RPG.GameCore.TextmapRow")
        .ok_or_else(|| SchemaError::BootstrapFailed {
            anchor: "RPG.GameCore.TextmapRow",
            detail: "public type not found in IL2CPP metadata".into(),
        })?;

    let from_binary = textmap_td
        .methods
        .iter()
        .find(|m| m.name == "FromBinary" && m.rva > 0 && !m.params.is_empty())
        .or_else(|| {
            meta.type_by_full_name("RPG.GameCore.LevelGraphConfig")
                .and_then(|td| {
                    td.methods
                        .iter()
                        .find(|m| m.name == "FromBinary" && m.rva > 0 && !m.params.is_empty())
                })
        })
        .ok_or_else(|| SchemaError::BootstrapFailed {
            anchor: "TextmapRow.FromBinary",
            detail: "FromBinary method with non-zero RVA not found".into(),
        })?;

    let reader_type = from_binary.params[0].type_name.clone();
    if reader_type.is_empty() {
        return Err(SchemaError::BootstrapFailed {
            anchor: "BinaryReaderType",
            detail: "param[0] of FromBinary has empty type name".into(),
        });
    }

    // 2. Discover RVA_ALLOC (il2cpp_object_new) & cold stub RVAs from TextmapRow.FromBinary
    let fb_insns = decode_method(&mut reader, pe, from_binary.rva, sorted_rvas, 0x1000)?;
    let mut rva_alloc = 0u64;
    let mut cold_stub_rvas = HashSet::new();

    for (i, ins) in fb_insns.iter().enumerate() {
        // Pattern: `mov rcx, [rip + TypeInfo(TextmapRow)]` followed within 3 insns by `call RVA_ALLOC`
        if rva_alloc == 0
            && ins.mnemonic() == Mnemonic::Mov
            && ins.op0_kind() == OpKind::Register
            && ins.op0_register() == Register::RCX
            && ins.op1_kind() == OpKind::Memory
            && ins.is_ip_rel_memory_operand()
        {
            let slot = ins.ip_rel_memory_address();
            if meta.resolve_typeinfo_slot(slot) == Some("RPG.GameCore.TextmapRow") {
                for nxt in fb_insns.iter().skip(i + 1).take(4) {
                    if nxt.mnemonic() == Mnemonic::Call && is_direct_branch(nxt) {
                        rva_alloc = nxt.near_branch_target();
                        break;
                    }
                }
            }
        }
        // Cold runtime stub detection:
        // (a) `call X` immediately followed by `int3` -> raise_null_reference / noreturn helper
        if ins.mnemonic() == Mnemonic::Call
            && is_direct_branch(ins)
            && fb_insns
                .get(i + 1)
                .is_some_and(|n| matches!(n.mnemonic(), Mnemonic::Int3 | Mnemonic::Ud2))
        {
            cold_stub_rvas.insert(ins.near_branch_target());
        }
        // (b) `call X; mov byte ptr [rip+guard], 1; jmp back` -> il2cpp_codegen_initialize_runtime_metadata
        if ins.mnemonic() == Mnemonic::Call && is_direct_branch(ins) {
            let tgt = ins.near_branch_target();
            if meta.method_by_rva(tgt).is_none()
                && fb_insns.get(i + 1).is_some_and(|n| {
                    n.mnemonic() == Mnemonic::Mov
                        && n.op0_kind() == OpKind::Memory
                        && n.is_ip_rel_memory_operand()
                        && op_imm_u64(n, 1) == Some(1)
                })
            {
                cold_stub_rvas.insert(tgt);
            }
        }
    }

    // Fallback for RVA_ALLOC: LevelGraphConfig.FromBinary first call to non-metadata target
    if rva_alloc == 0
        && let Some(lg_td) = meta.type_by_full_name("RPG.GameCore.LevelGraphConfig")
        && let Some(lg_fb) = lg_td
            .methods
            .iter()
            .find(|m| m.name == "FromBinary" && m.rva > 0)
    {
        let lg_insns = decode_method(&mut reader, pe, lg_fb.rva, sorted_rvas, 0x1000)?;
        for (i, ins) in lg_insns.iter().enumerate() {
            if ins.mnemonic() == Mnemonic::Mov
                && ins.op0_kind() == OpKind::Register
                && ins.op0_register() == Register::RCX
                && ins.op1_kind() == OpKind::Memory
                && ins.is_ip_rel_memory_operand()
                && meta.resolve_typeinfo_slot(ins.ip_rel_memory_address())
                    == Some("RPG.GameCore.LevelGraphConfig")
            {
                for nxt in lg_insns.iter().skip(i + 1).take(4) {
                    if nxt.mnemonic() == Mnemonic::Call && is_direct_branch(nxt) {
                        rva_alloc = nxt.near_branch_target();
                        break;
                    }
                }
                if rva_alloc != 0 {
                    break;
                }
            }
        }
    }
    if rva_alloc == 0 {
        return Err(SchemaError::BootstrapFailed {
            anchor: "RVA_ALLOC",
            detail: "could not locate il2cpp_object_new call in FromBinary".into(),
        });
    }

    // 3. Disassemble TextmapRow.FromBinaryWithoutNew to discover RVA_READ_VARINT, RVA_READ_STRING,
    //    and SerializerHelperType.
    let from_bin_no_new = textmap_td
        .methods
        .iter()
        .find(|m| m.name == "FromBinaryWithoutNew" && m.rva > 0)
        .ok_or_else(|| SchemaError::BootstrapFailed {
            anchor: "TextmapRow.FromBinaryWithoutNew",
            detail: "method not found on RPG.GameCore.TextmapRow".into(),
        })?;

    let tm_insns = decode_method(&mut reader, pe, from_bin_no_new.rva, sorted_rvas, 0x1000)?;
    let mut rva_read_varint = 0u64;
    let mut rva_read_string = 0u64;
    let mut serializer_helper_type = String::new();

    for (i, ins) in tm_insns.iter().enumerate() {
        if ins.mnemonic() == Mnemonic::Call && is_direct_branch(ins) {
            let tgt = ins.near_branch_target();
            if tm_insns
                .get(i + 1)
                .is_some_and(|n| matches!(n.mnemonic(), Mnemonic::Int3 | Mnemonic::Ud2))
            {
                cold_stub_rvas.insert(tgt);
            }
            if let Some((td, m)) = meta.method_by_rva(tgt) {
                if rva_read_varint == 0
                    && m.is_static
                    && m.return_type == "ulong"
                    && m.params.len() == 1
                    && m.params[0].type_name == reader_type
                    && !m.params[0].is_ref
                {
                    rva_read_varint = tgt;
                }
                if rva_read_string == 0
                    && m.is_static
                    && m.return_type == "void"
                    && m.params.len() == 2
                    && m.params[0].type_name == reader_type
                    && !m.params[0].is_ref
                    && m.params[1].type_name == "string"
                    && m.params[1].is_ref
                {
                    rva_read_string = tgt;
                    serializer_helper_type.clone_from(&td.full_name);
                }
            }
        }
    }

    // Fallback for RVA_READ_VARINT: unique static `(BinaryReader) -> ulong` in RPG.GameCore.Config.dll
    if rva_read_varint == 0 {
        for td in meta.types_in_image("RPG.GameCore.Config.dll") {
            for m in &td.methods {
                if m.rva > 0
                    && m.is_static
                    && m.return_type == "ulong"
                    && m.params.len() == 1
                    && m.params[0].type_name == reader_type
                    && !m.params[0].is_ref
                {
                    rva_read_varint = m.rva;
                    break;
                }
            }
            if rva_read_varint != 0 {
                break;
            }
        }
    }

    if rva_read_varint == 0 {
        return Err(SchemaError::BootstrapFailed {
            anchor: "RVA_READ_VARINT",
            detail: "failed to locate (BinaryReader) -> ulong varint reader".into(),
        });
    }
    if rva_read_string == 0 || serializer_helper_type.is_empty() {
        return Err(SchemaError::BootstrapFailed {
            anchor: "SerializerHelperType",
            detail: "failed to locate (BinaryReader, ref string) -> void reader".into(),
        });
    }

    // 4. Inspect SerializerHelperType's `(BinaryReader, ref T) -> void` methods to structurally
    //    identify BitMask64/128/256, quat_4f, mat_16f, dynamic_value_lookup, and textid_bin/str.
    let helper_td = meta
        .type_by_full_name(&serializer_helper_type)
        .ok_or_else(|| SchemaError::BootstrapFailed {
            anchor: "SerializerHelperType",
            detail: format!("type {serializer_helper_type} missing from metadata"),
        })?;

    let mut special_types = SpecialTypes::default();
    let mut rvas_bitmask64 = HashSet::new();
    let mut rvas_bitmask128 = HashSet::new();
    let mut rvas_bitmask256 = HashSet::new();
    let mut rvas_textid_bin = HashSet::new();
    let mut rvas_textid_str = HashSet::new();

    for m in &helper_td.methods {
        if m.rva == 0
            || !m.is_static
            || m.return_type != "void"
            || m.params.len() != 2
            || m.params[0].type_name != reader_type
            || m.params[0].is_ref
            || !m.params[1].is_ref
        {
            continue;
        }
        let target_t = m.params[1].type_name.as_str();

        if target_t == "RPG.Client.TextID" {
            let insns = decode_method(&mut reader, pe, m.rva, sorted_rvas, 0x200)?;
            let mut calls_str = false;
            let mut calls_varint = false;
            for ins in &insns {
                if matches!(ins.mnemonic(), Mnemonic::Call | Mnemonic::Jmp) && is_direct_branch(ins)
                {
                    let tgt = ins.near_branch_target();
                    if tgt == rva_read_string {
                        calls_str = true;
                    } else if tgt == rva_read_varint {
                        calls_varint = true;
                    } else if let Some((_, callee)) = meta.method_by_rva(tgt)
                        && callee.params.len() == 2
                        && callee.params[0].type_name == reader_type
                        && callee.params[1].type_name == "RPG.Client.TextID"
                    {
                        // Wrapper forwarding to another TextID reader -> follow 1 hop
                        let sub_insns = decode_method(&mut reader, pe, tgt, sorted_rvas, 0x200)?;
                        for si in &sub_insns {
                            if matches!(si.mnemonic(), Mnemonic::Call | Mnemonic::Jmp)
                                && is_direct_branch(si)
                            {
                                let stgt = si.near_branch_target();
                                if stgt == rva_read_string {
                                    calls_str = true;
                                } else if stgt == rva_read_varint {
                                    calls_varint = true;
                                }
                            }
                        }
                    }
                }
            }
            if calls_str {
                rvas_textid_str.insert(m.rva);
            } else if calls_varint {
                rvas_textid_bin.insert(m.rva);
            }
            continue;
        }

        if target_t.starts_with("RPG.")
            || target_t.starts_with("System.")
            || PUBLIC_SPECIAL_PRIMS.contains(&target_t)
        {
            continue;
        }

        let Some(td) = meta.type_by_full_name(target_t) else {
            continue;
        };
        let inst_fields: Vec<_> = td.fields.iter().filter(|f| !f.is_static).collect();

        match td.kind {
            TypeKind::Struct => {
                let all_ulong =
                    !inst_fields.is_empty() && inst_fields.iter().all(|f| f.type_name == "ulong");
                let all_float =
                    !inst_fields.is_empty() && inst_fields.iter().all(|f| f.type_name == "float");
                if all_ulong {
                    match inst_fields.len() {
                        1 => {
                            special_types.bitmask64.clone_from(&td.full_name);
                            rvas_bitmask64.insert(m.rva);
                        }
                        2 => {
                            special_types.bitmask128.clone_from(&td.full_name);
                            rvas_bitmask128.insert(m.rva);
                        }
                        4 => {
                            special_types.bitmask256.clone_from(&td.full_name);
                            rvas_bitmask256.insert(m.rva);
                        }
                        _ => {}
                    }
                } else if all_float {
                    match inst_fields.len() {
                        4 => special_types.quat_4f.clone_from(&td.full_name),
                        16 => special_types.mat_16f.clone_from(&td.full_name),
                        _ => {}
                    }
                }
            }
            TypeKind::Class => {
                let has_sh_dict = inst_fields.iter().any(|f| {
                    f.type_name.starts_with(
                        "System.Collections.Generic.Dictionary<RPG.GameCore.StringHash,",
                    )
                });
                if has_sh_dict {
                    special_types.dynamic_value_lookup.clone_from(&td.full_name);
                }
            }
            TypeKind::Enum | TypeKind::Interface => {}
        }
    }

    // Self-validate all 6 special types were discovered
    for (label, val) in [
        ("bitmask64", &special_types.bitmask64),
        ("bitmask128", &special_types.bitmask128),
        ("bitmask256", &special_types.bitmask256),
        ("quat_4f", &special_types.quat_4f),
        ("mat_16f", &special_types.mat_16f),
        ("dynamic_value_lookup", &special_types.dynamic_value_lookup),
    ] {
        if val.is_empty() {
            return Err(SchemaError::BootstrapFailed {
                anchor: label,
                detail: format!(
                    "could not structurally identify {label} on {serializer_helper_type}"
                ),
            });
        }
    }

    info!(
        reader = %reader_type,
        helper = %serializer_helper_type,
        rva_alloc = format_args!("0x{rva_alloc:x}"),
        rva_read_varint = format_args!("0x{rva_read_varint:x}"),
        rva_read_string = format_args!("0x{rva_read_string:x}"),
        bm64 = %special_types.bitmask64,
        bm128 = %special_types.bitmask128,
        bm256 = %special_types.bitmask256,
        quat_4f = %special_types.quat_4f,
        mat_16f = %special_types.mat_16f,
        dvl = %special_types.dynamic_value_lookup,
        "structural schema bootstrap complete"
    );

    Ok(BootstrapInfo {
        reader_type,
        serializer_helper_type,
        rva_alloc,
        rva_read_varint,
        rva_read_string,
        rvas_bitmask64,
        rvas_bitmask128,
        rvas_bitmask256,
        rvas_textid_bin,
        rvas_textid_str,
        cold_stub_rvas,
        special_types,
    })
}

// =============================================================================
// Step B — ExcelOutput Loaders, Row Classes, Framing Flags & File Mapping
// =============================================================================

struct LoaderSpec {
    row_class: String,
    is_indexed: bool,
    has_hash_index: bool,
    method_rvas: Vec<u64>,
}

impl SchemaDeriver<'_> {
    fn discover_excel_loaders<S: BuildHasher + Sync>(
        &self,
        designv_sub_ids: &HashSet<u64, S>,
    ) -> Result<(Vec<String>, HashMap<u64, ExcelFileSchema>), SchemaError> {
        let reader_type = &self.bootstrap.reader_type;
        let config_types = self.meta.types_in_image("RPG.GameCore.Config.dll");

        // All types in RPG.GameCore.Config.dll that have a method taking `BinaryReaderType`
        let mut fco_types: HashSet<&str> = HashSet::with_capacity(config_types.len() / 2);
        for td in config_types {
            if td
                .methods
                .iter()
                .any(|m| m.rva > 0 && m.params.iter().any(|p| p.type_name == *reader_type))
            {
                fco_types.insert(td.full_name.as_str());
            }
        }

        // All table loader classes in RPG.GameCore.Config.dll with a static Dictionary<K, RowType>
        let mut loaders: Vec<LoaderSpec> = Vec::with_capacity(2048);
        let mut row_classes_set: HashSet<String> = HashSet::with_capacity(2048);

        for td in config_types {
            let mut matched_row: Option<String> = None;
            for f in &td.fields {
                if !f.is_static {
                    continue;
                }
                if let Some((_, vtype)) = split_dictionary_kv(&f.type_name)
                    && fco_types.contains(vtype)
                {
                    matched_row = Some(vtype.to_owned());
                }
            }
            let Some(row_class) = matched_row else {
                continue;
            };
            let is_indexed = td
                .fields
                .iter()
                .any(|f| f.type_name.contains("TableLRUCache"));
            let has_static_byte = td
                .fields
                .iter()
                .any(|f| f.is_static && f.type_name == "byte");
            let has_hash_index = has_static_byte && !is_indexed;
            let method_rvas: Vec<u64> = td
                .methods
                .iter()
                .filter(|m| m.rva > 0)
                .map(|m| m.rva)
                .collect();

            row_classes_set.insert(row_class.clone());
            loaders.push(LoaderSpec {
                row_class,
                is_indexed,
                has_hash_index,
                method_rvas,
            });
        }

        let mut row_classes: Vec<String> = row_classes_set.into_iter().collect();
        row_classes.sort_unstable();

        if designv_sub_ids.is_empty() {
            return Ok((row_classes, HashMap::new()));
        }

        // Scan each loader's methods in parallel via iced-x86 using a 64 KiB sliding-window
        // reader on RVA-sorted method jobs (avoids thousands of small seek+read syscalls while
        // keeping peak buffer RAM under ~1 MiB).
        let pe = self.meta.pe();
        let sorted_rvas = self.meta.sorted_method_rvas();

        let mut method_jobs: Vec<(u64, usize)> = Vec::with_capacity(loaders.len() * 4);
        for (li, loader) in loaders.iter().enumerate() {
            for &rva in &loader.method_rvas {
                method_jobs.push((rva, li));
            }
        }
        method_jobs.sort_unstable_by_key(|&(rva, _)| rva);

        let chunk_size = (method_jobs.len() / (rayon::current_num_threads() * 4).max(1)).max(64);
        let chunk_hits: Vec<Vec<(usize, &str)>> = method_jobs
            .par_chunks(chunk_size)
            .map(|chunk| -> Result<Vec<(usize, &str)>, SchemaError> {
                let mut reader = BufferedRvaReader::new(pe.open_reader()?);
                let mut hits = Vec::new();
                for &(rva, li) in chunk {
                    let span = pe.method_span_bound(rva, sorted_rvas, 0x4000);
                    if span == 0 {
                        continue;
                    }
                    let Ok(bytes) = reader.read_slice(rva, span) else {
                        continue;
                    };
                    let mut decoder = Decoder::with_ip(64, bytes, rva, DecoderOptions::NONE);
                    let mut ins = Instruction::default();
                    while decoder.can_decode() {
                        decoder.decode_out(&mut ins);
                        if matches!(ins.mnemonic(), Mnemonic::Mov | Mnemonic::Lea)
                            && ins.is_ip_rel_memory_operand()
                        {
                            let slot_rva = ins.ip_rel_memory_address();
                            if let Some(lit) = self.meta.resolve_string_literal_slot(slot_rva) {
                                hits.push((li, lit));
                            }
                        }
                    }
                }
                Ok(hits)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut loader_lits: Vec<Vec<&str>> = vec![Vec::new(); loaders.len()];
        for batch in chunk_hits {
            for (li, lit) in batch {
                loader_lits[li].push(lit);
            }
        }

        // Deterministic merge (first loader in metadata order wins, matching reference behavior)
        let mut excel_files: HashMap<u64, ExcelFileSchema> = HashMap::with_capacity(2250);
        for (loader, lits) in loaders.iter().zip(loader_lits) {
            let mut seen_lits: HashSet<&str> = HashSet::new();
            let mut seen_paths: HashSet<u64> = HashSet::new();
            let mut out = Vec::new();
            for lit in lits {
                if seen_lits.insert(lit) {
                    match_excel_literal(lit, designv_sub_ids, loader, &mut seen_paths, &mut out);
                }
            }
            for ef in out {
                excel_files.entry(ef.hash64).or_insert(ef);
            }
        }

        Ok((row_classes, excel_files))
    }
}

fn match_excel_literal<S: BuildHasher>(
    lit: &str,
    designv_sub_ids: &HashSet<u64, S>,
    loader: &LoaderSpec,
    seen_paths: &mut HashSet<u64>,
    out: &mut Vec<ExcelFileSchema>,
) {
    // Direct match first
    let direct_h = xxh64(lit.as_bytes(), 0);
    if designv_sub_ids.contains(&direct_h) {
        if !lit.ends_with(".binary_header.bytes") && seen_paths.insert(direct_h) {
            out.push(ExcelFileSchema {
                hash64: direct_h,
                path: lit.to_owned(),
                row_class: loader.row_class.clone(),
                has_hash_index: loader.has_hash_index,
                is_indexed: loader.is_indexed,
            });
        }
        return;
    }

    // Prefix + suffix combinations
    let mut cand = String::with_capacity(64 + lit.len());
    for &pref in EXCEL_PATH_PREFIXES {
        for &suf in EXCEL_PATH_SUFFIXES {
            cand.clear();
            cand.push_str(pref);
            cand.push_str(lit);
            cand.push_str(suf);
            let h = xxh64(cand.as_bytes(), 0);
            if designv_sub_ids.contains(&h)
                && !cand.ends_with(".binary_header.bytes")
                && seen_paths.insert(h)
            {
                out.push(ExcelFileSchema {
                    hash64: h,
                    path: cand.clone(),
                    row_class: loader.row_class.clone(),
                    has_hash_index: loader.has_hash_index,
                    is_indexed: loader.is_indexed,
                });
            }
        }
    }
}

// =============================================================================
// Step C — All Polymorphic Dispatchers (32 Static Array + 277 Inline Switch/Branch)
// =============================================================================

struct DispatcherSlotInfo {
    class_name: String,
    reads_bytes: bool,
}

type InlineDispatcherMatch = (String, u64, HashMap<u32, DispatcherSlotInfo>);

struct DispatcherDiscovery {
    /// `base_type -> (type_id -> concrete_class_name)`
    dispatchers: HashMap<String, HashMap<u32, String>>,
    /// Inline dispatcher method RVA -> `base_type` (used for `FieldWire::Poly(base)` tagging)
    disp_rva_to_base: HashMap<u64, String>,
    /// Concrete classes that NEVER read bytes across any dispatcher slot (`seen_zero - seen_reads`)
    zero_byte_classes: HashSet<String>,
}

impl SchemaDeriver<'_> {
    fn discover_polymorphic_dispatchers(
        &self,
        deser_rva_to_type: &HashMap<u64, &str>,
    ) -> Result<DispatcherDiscovery, SchemaError> {
        let reader_type = &self.bootstrap.reader_type;
        let pe = self.meta.pe();
        let sorted_rvas = self.meta.sorted_method_rvas();

        // Pre-index parent_of for fast `is_sub_or_same` checks
        let mut parent_of: HashMap<&str, &str> = HashMap::with_capacity(self.meta.types.len());
        for td in &self.meta.types {
            if let Some(ref p) = td.parent_type
                && !p.is_empty()
            {
                parent_of.insert(td.full_name.as_str(), p.as_str());
            }
        }

        // -----------------------------------------------------------------
        // Part 1: Static delegate-array dispatchers (32 classes in Config.dll)
        // -----------------------------------------------------------------
        // Group `(type_idx, return_type)` with `>= 2` static methods `(BinaryReader) -> BaseType`
        let mut array_candidates: Vec<(u32, String, u64)> = Vec::new();
        for td in self.meta.types_in_image("RPG.GameCore.Config.dll") {
            if td.full_name == self.bootstrap.serializer_helper_type {
                continue;
            }
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for m in &td.methods {
                if m.is_static
                    && m.params.len() == 1
                    && m.params[0].type_name == *reader_type
                    && !m.params[0].is_ref
                    && m.return_type != "void"
                {
                    *counts.entry(m.return_type.as_str()).or_insert(0) += 1;
                }
            }
            for (base_type, cnt) in counts {
                if cnt >= 2
                    && let Some(cctor) = td.methods.iter().find(|m| m.name == ".cctor" && m.rva > 0)
                {
                    array_candidates.push((td.index, base_type.to_owned(), cctor.rva));
                }
            }
        }

        let array_results: Vec<(String, HashMap<u32, DispatcherSlotInfo>)> = array_candidates
            .par_iter()
            .map_init(
                || pe.open_reader().map(BufferedRvaReader::new),
                |reader_res, &(td_idx, ref base_type, cctor_rva)| -> Result<(String, HashMap<u32, DispatcherSlotInfo>), SchemaError> {
                    let reader = match reader_res.as_mut() {
                        Ok(r) => r,
                        Err(e) => {
                            return Err(SchemaError::ValidationFailed(format!(
                                "failed to open PE reader: {e}"
                            )));
                        }
                    };
                    let slots = self.extract_array_dispatcher(
                        reader,
                        td_idx,
                        cctor_rva,
                        deser_rva_to_type,
                    )?;
                    Ok((base_type.clone(), slots))
                },
            )
            .collect::<Result<Vec<_>, _>>()?;

        let mut all_slots: HashMap<String, HashMap<u32, DispatcherSlotInfo>> =
            HashMap::with_capacity(320);
        for (base_type, slots) in array_results {
            if !slots.is_empty() {
                all_slots.insert(base_type, slots);
            }
        }

        // -----------------------------------------------------------------
        // Part 2: Inline switch/branch dispatchers (277 base types)
        // -----------------------------------------------------------------
        let mut parent_candidates: HashSet<&str> = HashSet::new();
        for &img in CONFIG_IMAGES {
            for td in self.meta.types_in_image(img) {
                if let Some(ref p) = td.parent_type {
                    let ps = p.as_str();
                    if !ps.is_empty()
                        && !matches!(
                            ps,
                            "object"
                                | "System.Object"
                                | "System.ValueType"
                                | "System.Enum"
                                | "RPG.GameCore.JsonConfig"
                        )
                        && !all_slots.contains_key(ps)
                        && !self.bootstrap.is_special_prim(ps)
                    {
                        parent_candidates.insert(ps);
                    }
                }
            }
        }

        // For each candidate parent, collect its static `(BinaryReader, ref Parent) -> void` method(s)
        let mut inline_cands: Vec<(String, u64)> = Vec::new();
        for par in parent_candidates {
            let Some(par_td) = self.meta.type_by_full_name(par) else {
                continue;
            };
            for m in &par_td.methods {
                if m.rva > 0
                    && m.is_static
                    && m.return_type == "void"
                    && m.params.len() == 2
                    && m.params[0].type_name == *reader_type
                    && !m.params[0].is_ref
                    && m.params[1].type_name == par
                    && m.params[1].is_ref
                {
                    inline_cands.push((par.to_owned(), m.rva));
                }
            }
        }
        inline_cands.sort_unstable();

        let inline_results: Vec<Option<InlineDispatcherMatch>> = inline_cands
            .par_iter()
            .map_init(
                || pe.open_reader().map(BufferedRvaReader::new),
                |reader_res, (par, rva)| -> Result<Option<InlineDispatcherMatch>, SchemaError> {
                    let reader = match reader_res.as_mut() {
                        Ok(r) => r,
                        Err(e) => {
                            return Err(SchemaError::ValidationFailed(format!(
                                "failed to open PE reader: {e}"
                            )));
                        }
                    };
                    self.try_extract_inline_dispatcher(
                        reader,
                        par,
                        *rva,
                        &parent_of,
                        deser_rva_to_type,
                    )
                },
            )
            .collect::<Result<Vec<_>, _>>()?;

        let mut disp_rva_to_base: HashMap<u64, String> = HashMap::with_capacity(300);
        for item in inline_results.into_iter().flatten() {
            let (par, rva, slots) = item;
            if !slots.is_empty() {
                disp_rva_to_base.insert(rva, par.clone());
                all_slots.insert(par, slots);
            }
        }

        // -----------------------------------------------------------------
        // Part 3: Normalize `reads_bytes` across all dispatchers via class body check
        // -----------------------------------------------------------------
        let mut to_check: HashSet<String> = HashSet::new();
        for slots in all_slots.values() {
            for sinfo in slots.values() {
                if !sinfo.reads_bytes {
                    to_check.insert(sinfo.class_name.clone());
                }
            }
        }

        let check_list: Vec<String> = to_check.into_iter().collect();
        let body_reads_flags: Vec<(String, bool)> = check_list
            .par_iter()
            .map_init(
                || pe.open_reader().map(BufferedRvaReader::new),
                |reader_res, cls_name| -> Result<(String, bool), SchemaError> {
                    let reader = match reader_res.as_mut() {
                        Ok(r) => r,
                        Err(e) => {
                            return Err(SchemaError::ValidationFailed(format!(
                                "failed to open PE reader: {e}"
                            )));
                        }
                    };
                    let Some(td) = self.meta.type_by_full_name(cls_name) else {
                        return Ok((cls_name.clone(), false));
                    };
                    let is_disp_base = all_slots.contains_key(cls_name);
                    let mut reads = false;
                    for m in &td.methods {
                        if !is_self_deser_method(m, &td.full_name, reader_type) {
                            continue;
                        }
                        // Skip the ref-variant on a dispatcher base (it reads type_id, not bitmask!)
                        if is_disp_base && m.params[1].is_ref {
                            continue;
                        }
                        let span = pe.method_span_bound(m.rva, sorted_rvas, 0x300);
                        if span == 0 {
                            continue;
                        }
                        if let Ok(bytes) = reader.read_slice(m.rva, span) {
                            let mut dec = Decoder::with_ip(64, bytes, m.rva, DecoderOptions::NONE);
                            let mut ins = Instruction::default();
                            while dec.can_decode() {
                                dec.decode_out(&mut ins);
                                if matches!(ins.mnemonic(), Mnemonic::Call | Mnemonic::Jmp)
                                    && is_direct_branch(&ins)
                                    && self
                                        .bootstrap
                                        .is_mask_reader(ins.near_branch_target())
                                        .is_some()
                                {
                                    reads = true;
                                    break;
                                }
                            }
                        }
                        if reads {
                            break;
                        }
                    }
                    Ok((cls_name.clone(), reads))
                },
            )
            .collect::<Result<Vec<_>, _>>()?;

        let body_reads_set: HashSet<String> = body_reads_flags
            .into_iter()
            .filter_map(|(c, r)| r.then_some(c))
            .collect();

        let mut seen_reads: HashSet<String> = HashSet::new();
        let mut seen_zero: HashSet<String> = HashSet::new();
        let mut dispatchers: HashMap<String, HashMap<u32, String>> =
            HashMap::with_capacity(all_slots.len());

        for (base, slots) in all_slots {
            let mut simple_slots = HashMap::with_capacity(slots.len());
            for (sid, sinfo) in slots {
                let rb = sinfo.reads_bytes || body_reads_set.contains(&sinfo.class_name);
                if rb {
                    seen_reads.insert(sinfo.class_name.clone());
                } else {
                    seen_zero.insert(sinfo.class_name.clone());
                }
                simple_slots.insert(sid, sinfo.class_name);
            }
            dispatchers.insert(base, simple_slots);
        }

        let zero_byte_classes: HashSet<String> =
            seen_zero.difference(&seen_reads).cloned().collect();

        Ok(DispatcherDiscovery {
            dispatchers,
            disp_rva_to_base,
            zero_byte_classes,
        })
    }

    fn build_deser_rva_map(&self) -> HashMap<u64, &str> {
        let reader_type = &self.bootstrap.reader_type;
        let mut map = HashMap::with_capacity(20_000);
        for td in &self.meta.types {
            if self.bootstrap.is_special_prim(&td.full_name) {
                continue;
            }
            for m in &td.methods {
                if is_self_deser_method(m, &td.full_name, reader_type) {
                    map.insert(m.rva, td.full_name.as_str());
                }
            }
        }
        map
    }

    fn extract_array_dispatcher(
        &self,
        reader: &mut BufferedRvaReader<'_>,
        disp_td_idx: u32,
        cctor_rva: u64,
        deser_rva_to_type: &HashMap<u64, &str>,
    ) -> Result<HashMap<u32, DispatcherSlotInfo>, SchemaError> {
        let pe = self.meta.pe();
        let sorted_rvas = self.meta.sorted_method_rvas();
        let span = pe.method_span_bound(cctor_rva, sorted_rvas, 0x20_0000);
        if span == 0 {
            return Ok(HashMap::new());
        }
        let bytes = reader.read_owned(cctor_rva, span)?;
        let mut dec = Decoder::with_ip(64, &bytes, cctor_rva, DecoderOptions::NONE);
        let mut ins = Instruction::default();

        // Track last loaded MethodInfo (wrapper RVA) per 64-bit GPR slot (0..16)
        let mut reg_wrapper: [Option<u64>; 16] = [None; 16];
        let mut wrapper_by_slot: Vec<(u32, u64)> = Vec::new();

        while dec.can_decode() {
            dec.decode_out(&mut ins);
            if ins.mnemonic() != Mnemonic::Mov {
                continue;
            }
            // `mov r64, [rip + MethodInfoSlot]`
            if ins.op0_kind() == OpKind::Register
                && ins.op1_kind() == OpKind::Memory
                && ins.is_ip_rel_memory_operand()
                && let Some(rslot) = reg64_slot(ins.op0_register())
            {
                let slot_rva = ins.ip_rel_memory_address();
                if let Some(&midx) = self.meta.rva_to_methodinfo.get(&slot_rva)
                    && let Some((mtd, m)) = self.meta.method_by_index(midx)
                {
                    if mtd.index == disp_td_idx && m.rva > 0 {
                        reg_wrapper[rslot as usize] = Some(m.rva);
                    } else {
                        reg_wrapper[rslot as usize] = None;
                    }
                }
                continue;
            }

            // `mov [rax + disp], r64` where `disp >= 0x20 && (disp - 0x20) % 8 == 0`
            if ins.op0_kind() == OpKind::Memory
                && ins.op1_kind() == OpKind::Register
                && ins.memory_base() == Register::RAX
                && ins.memory_index() == Register::None
                && let Some(rslot) = reg64_slot(ins.op1_register())
                && let Some(wrva) = reg_wrapper[rslot as usize]
            {
                let disp = ins.memory_displacement64();
                if disp >= 0x20 && (disp - 0x20) % 8 == 0 {
                    let idx = ((disp - 0x20) / 8) as u32;
                    wrapper_by_slot.push((idx, wrva));
                }
            }
        }

        // Sort wrappers by RVA so the 64 KiB sliding window hits almost every wrapper with 0 syscalls!
        wrapper_by_slot.sort_unstable_by_key(|&(_, wrva)| wrva);

        let mut slots = HashMap::with_capacity(wrapper_by_slot.len());
        for (idx, wrva) in wrapper_by_slot {
            let (alloc_type, deser_target) =
                self.inspect_array_wrapper(reader, wrva, deser_rva_to_type)?;
            if let Some(cls) = alloc_type.or_else(|| deser_target.clone()) {
                slots.insert(
                    idx,
                    DispatcherSlotInfo {
                        class_name: cls,
                        reads_bytes: deser_target.is_some(),
                    },
                );
            }
        }

        Ok(slots)
    }

    fn inspect_array_wrapper(
        &self,
        reader: &mut BufferedRvaReader<'_>,
        wrva: u64,
        deser_rva_to_type: &HashMap<u64, &str>,
    ) -> Result<(Option<String>, Option<String>), SchemaError> {
        let pe = self.meta.pe();
        let sorted_rvas = self.meta.sorted_method_rvas();
        let span = pe.method_span_bound(wrva, sorted_rvas, 0x180);
        if span == 0 {
            return Ok((None, None));
        }
        let bytes = reader.read_slice(wrva, span)?;
        let mut dec = Decoder::with_ip(64, bytes, wrva, DecoderOptions::NONE);
        let mut ins = Instruction::default();

        let mut alloc_type: Option<String> = None;
        let mut deser_target: Option<String> = None;

        while dec.can_decode() {
            dec.decode_out(&mut ins);
            if alloc_type.is_none()
                && ins.mnemonic() == Mnemonic::Mov
                && ins.op0_kind() == OpKind::Register
                && ins.op1_kind() == OpKind::Memory
                && ins.is_ip_rel_memory_operand()
            {
                let slot_rva = ins.ip_rel_memory_address();
                if let Some(tname) = self.meta.resolve_typeinfo_slot(slot_rva) {
                    alloc_type = Some(tname.to_owned());
                }
            } else if matches!(ins.mnemonic(), Mnemonic::Call | Mnemonic::Jmp)
                && is_direct_branch(&ins)
            {
                let tgt = ins.near_branch_target();
                if let Some(&deser_cls) = deser_rva_to_type.get(&tgt) {
                    deser_target = Some(deser_cls.to_owned());
                }
            }
        }

        Ok((alloc_type, deser_target))
    }

    fn try_extract_inline_dispatcher(
        &self,
        reader: &mut BufferedRvaReader<'_>,
        base_fn: &str,
        rva: u64,
        parent_of: &HashMap<&str, &str>,
        deser_rva_to_type: &HashMap<u64, &str>,
    ) -> Result<Option<InlineDispatcherMatch>, SchemaError> {
        let pe = self.meta.pe();
        let sorted_rvas = self.meta.sorted_method_rvas();
        let span = pe.method_span_bound(rva, sorted_rvas, 0x8000);
        if span == 0 {
            return Ok(None);
        }
        let fn_end = rva + span as u64;
        let insns = decode_method_buffered(reader, pe, rva, sorted_rvas, 0x8000)?;

        // Inline polymorphic dispatcher ALWAYS calls `rva_read_varint` BEFORE `rva_alloc`.
        let mut first_varint_i: Option<usize> = None;
        let mut first_alloc_i: Option<usize> = None;
        for (i, ins) in insns.iter().take(45).enumerate() {
            if ins.mnemonic() == Mnemonic::Call && is_direct_branch(ins) {
                let tgt = ins.near_branch_target();
                if tgt == self.bootstrap.rva_read_varint && first_varint_i.is_none() {
                    first_varint_i = Some(i);
                } else if tgt == self.bootstrap.rva_alloc && first_alloc_i.is_none() {
                    first_alloc_i = Some(i);
                }
            }
            if ins.mnemonic() == Mnemonic::Jmp && first_varint_i.is_none() {
                break;
            }
        }
        let Some(varint_i) = first_varint_i else {
            return Ok(None);
        };
        if first_alloc_i.is_some_and(|ai| ai < varint_i) {
            return Ok(None);
        }

        let mut slots: HashMap<u32, DispatcherSlotInfo> = HashMap::new();

        // Mode 1: Jump table (`[dec/sub/add/lea base_case]; cmp reg, max_case; ja; lea rbase, [rip+disp]; ... jmp reg`)
        let mut found_jtbl = false;
        let mut max_case: Option<u32> = None;
        let mut jtbl_rva: u64 = 0;
        let mut base_case: i64 = 0;

        let scan_end = insns.len().min(varint_i + 40);
        for i in (varint_i + 1)..scan_end {
            let ins = &insns[i];
            match ins.mnemonic() {
                Mnemonic::Dec => {
                    if ins.op0_kind() == OpKind::Register
                        && reg64_slot(ins.op0_register()).is_some()
                    {
                        base_case += 1;
                    }
                }
                Mnemonic::Sub => {
                    if ins.op0_kind() == OpKind::Register
                        && reg64_slot(ins.op0_register()).is_some()
                        && let Some(imm) = op_imm_i64(ins, 1)
                        && imm > 0
                    {
                        base_case += imm;
                    }
                }
                Mnemonic::Add => {
                    if ins.op0_kind() == OpKind::Register
                        && reg64_slot(ins.op0_register()).is_some()
                        && let Some(imm) = op_imm_i64(ins, 1)
                        && imm < 0
                    {
                        base_case += -imm;
                    }
                }
                Mnemonic::Lea => {
                    if ins.is_ip_rel_memory_operand() {
                        let cand_tbl = ins.ip_rel_memory_address();
                        for nxt in insns.iter().skip(i + 1).take(4) {
                            if nxt.mnemonic() == Mnemonic::Jmp
                                && nxt.op0_kind() == OpKind::Register
                                && reg64_slot(nxt.op0_register()).is_some()
                            {
                                jtbl_rva = cand_tbl;
                                found_jtbl = true;
                                break;
                            }
                        }
                    } else if ins.op0_kind() == OpKind::Register
                        && reg64_slot(ins.op0_register()).is_some()
                        && ins.memory_index() == Register::None
                        && reg64_slot(ins.memory_base()).is_some()
                    {
                        let disp = ins.memory_displacement64() as i64;
                        if disp < 0 {
                            base_case += -disp;
                        }
                    }
                }
                Mnemonic::Cmp => {
                    if ins.op0_kind() == OpKind::Register
                        && reg64_slot(ins.op0_register()).is_some()
                        && let Some(val) = op_imm_u64(ins, 1)
                        && insns
                            .get(i + 1)
                            .is_some_and(|n| n.mnemonic() == Mnemonic::Ja)
                    {
                        max_case = u32::try_from(val).ok();
                    }
                }
                _ => {}
            }
            if found_jtbl {
                break;
            }
        }

        if found_jtbl
            && let Some(mc) = max_case
            && mc <= 4096
        {
            let tbl_len = (mc as usize + 1) * 4;
            if let Ok(tbl_bytes) = reader.read_owned(jtbl_rva, tbl_len) {
                for cid in 0..=mc {
                    let off = (cid as usize) * 4;
                    if off + 4 > tbl_bytes.len() {
                        break;
                    }
                    let rel = i32::from_le_bytes([
                        tbl_bytes[off],
                        tbl_bytes[off + 1],
                        tbl_bytes[off + 2],
                        tbl_bytes[off + 3],
                    ]);
                    let case_rva = jtbl_rva.wrapping_add_signed(i64::from(rel));
                    if let Some(info) = self.analyze_inline_case(
                        reader,
                        case_rva,
                        fn_end,
                        base_fn,
                        parent_of,
                        deser_rva_to_type,
                    ) {
                        let slot_id = (i64::from(cid) + base_case) as u32;
                        slots.insert(slot_id, info);
                    }
                }
            }
        } else {
            // Mode 2: Branch tree / linear cmp-je chain — concrete integer evaluator for `cid in 0..40`
            let mut addr_to_i: HashMap<u64, usize> = HashMap::with_capacity(insns.len());
            for (k, ins) in insns.iter().enumerate() {
                addr_to_i.insert(ins.ip(), k);
            }

            for cid in 0u32..40 {
                let mut reg_vals: [Option<u32>; 16] = [None; 16];
                reg_vals[0] = Some(cid); // eax / rax
                let mut cur_i = varint_i + 1;
                let mut last_cmp: Option<(u32, u32)> = None;
                let mut landed_rva: Option<u64> = None;

                for _step in 0..60 {
                    let Some(ins) = insns.get(cur_i) else {
                        break;
                    };
                    match ins.mnemonic() {
                        Mnemonic::Call if is_direct_branch(ins) => {
                            if ins.near_branch_target() == self.bootstrap.rva_alloc {
                                landed_rva = Some(insns[cur_i.saturating_sub(1)].ip());
                                break;
                            }
                        }
                        Mnemonic::Mov => {
                            if ins.op0_kind() == OpKind::Register
                                && let Some(dst) = reg64_slot(ins.op0_register())
                            {
                                if ins.op1_kind() == OpKind::Register
                                    && let Some(src) = reg64_slot(ins.op1_register())
                                {
                                    if let Some(v) = reg_vals[src as usize] {
                                        reg_vals[dst as usize] = Some(v);
                                    }
                                } else if ins.op1_kind() == OpKind::Memory
                                    && ins.is_ip_rel_memory_operand()
                                    && reg_vals[dst as usize].is_some()
                                {
                                    // Loading TypeInfo into register holding cid -> landed in case!
                                    landed_rva = Some(ins.ip());
                                    break;
                                }
                            }
                        }
                        Mnemonic::Test => {
                            if ins.op0_kind() == OpKind::Register
                                && ins.op1_kind() == OpKind::Register
                                && ins.op0_register() == ins.op1_register()
                                && let Some(r) = reg64_slot(ins.op0_register())
                                && let Some(v) = reg_vals[r as usize]
                            {
                                last_cmp = Some((v, 0));
                            }
                        }
                        Mnemonic::Cmp => {
                            if ins.op0_kind() == OpKind::Register
                                && let Some(r) = reg64_slot(ins.op0_register())
                                && let Some(v) = reg_vals[r as usize]
                                && let Some(rhs) = op_imm_u64(ins, 1)
                            {
                                last_cmp = Some((v, rhs as u32));
                            }
                        }
                        Mnemonic::Sub => {
                            if ins.op0_kind() == OpKind::Register
                                && let Some(r) = reg64_slot(ins.op0_register())
                                && let Some(v) = reg_vals[r as usize]
                                && let Some(rhs) = op_imm_u64(ins, 1)
                            {
                                let rhs32 = rhs as u32;
                                last_cmp = Some((v, rhs32));
                                reg_vals[r as usize] = Some(v.wrapping_sub(rhs32));
                            }
                        }
                        Mnemonic::Dec => {
                            if ins.op0_kind() == OpKind::Register
                                && let Some(r) = reg64_slot(ins.op0_register())
                                && let Some(v) = reg_vals[r as usize]
                            {
                                let nv = v.wrapping_sub(1);
                                reg_vals[r as usize] = Some(nv);
                                last_cmp = Some((nv, 0));
                            }
                        }
                        Mnemonic::Je
                        | Mnemonic::Jne
                        | Mnemonic::Jg
                        | Mnemonic::Jge
                        | Mnemonic::Jl
                        | Mnemonic::Jle
                        | Mnemonic::Ja
                        | Mnemonic::Jae
                        | Mnemonic::Jb
                        | Mnemonic::Jbe => {
                            if let Some((a, b)) = last_cmp {
                                let sa = a as i32;
                                let sb = b as i32;
                                let take = match ins.mnemonic() {
                                    Mnemonic::Je => a == b,
                                    Mnemonic::Jne => a != b,
                                    Mnemonic::Jg => sa > sb,
                                    Mnemonic::Jge => sa >= sb,
                                    Mnemonic::Jl => sa < sb,
                                    Mnemonic::Jle => sa <= sb,
                                    Mnemonic::Ja => a > b,
                                    Mnemonic::Jae => a >= b,
                                    Mnemonic::Jb => a < b,
                                    Mnemonic::Jbe => a <= b,
                                    _ => false,
                                };
                                if take
                                    && is_direct_branch(ins)
                                    && let Some(&target_i) =
                                        addr_to_i.get(&ins.near_branch_target())
                                {
                                    cur_i = target_i;
                                    continue;
                                }
                            }
                            cur_i += 1;
                            continue;
                        }
                        Mnemonic::Jmp => {
                            if is_direct_branch(ins)
                                && let Some(&target_i) = addr_to_i.get(&ins.near_branch_target())
                            {
                                cur_i = target_i;
                                continue;
                            }
                            break;
                        }
                        Mnemonic::Ret => break,
                        _ => {}
                    }
                    cur_i += 1;
                }

                if let Some(lrva) = landed_rva
                    && let Some(info) = self.analyze_inline_case(
                        reader,
                        lrva,
                        fn_end,
                        base_fn,
                        parent_of,
                        deser_rva_to_type,
                    )
                {
                    slots.insert(cid, info);
                }
            }
        }

        if slots.is_empty() {
            Ok(None)
        } else {
            Ok(Some((base_fn.to_owned(), rva, slots)))
        }
    }

    fn analyze_inline_case(
        &self,
        reader: &mut BufferedRvaReader<'_>,
        case_rva: u64,
        fn_end: u64,
        base_fn: &str,
        parent_of: &HashMap<&str, &str>,
        deser_rva_to_type: &HashMap<u64, &str>,
    ) -> Option<DispatcherSlotInfo> {
        if case_rva >= fn_end {
            return None;
        }
        let max_len = ((fn_end - case_rva) as usize).min(0x160);
        if max_len == 0 {
            return None;
        }
        let Ok(bytes) = reader.read_slice(case_rva, max_len) else {
            return None;
        };
        let mut dec = Decoder::with_ip(64, bytes, case_rva, DecoderOptions::NONE);
        let mut insns = Vec::with_capacity(70);
        while dec.can_decode() && insns.len() < 70 {
            insns.push(dec.decode());
        }

        let mut alloc_cls: Option<String> = None;
        let mut deser_cls: Option<String> = None;
        let mut reads_bytes = false;

        for (i, ins) in insns.iter().enumerate() {
            if alloc_cls.is_none()
                && ins.mnemonic() == Mnemonic::Mov
                && ins.op0_kind() == OpKind::Register
                && ins.op0_register() == Register::RCX
                && ins.op1_kind() == OpKind::Memory
                && ins.is_ip_rel_memory_operand()
            {
                let slot_rva = ins.ip_rel_memory_address();
                if let Some(cand_c) = self.meta.resolve_typeinfo_slot(slot_rva)
                    && is_sub_or_same(cand_c, base_fn, parent_of)
                    && insns.iter().skip(i + 1).take(3).any(|n| {
                        n.mnemonic() == Mnemonic::Call
                            && is_direct_branch(n)
                            && n.near_branch_target() == self.bootstrap.rva_alloc
                    })
                {
                    alloc_cls = Some(cand_c.to_owned());
                }
            }

            if matches!(ins.mnemonic(), Mnemonic::Call | Mnemonic::Jmp) && is_direct_branch(ins) {
                let tgt = ins.near_branch_target();
                if self.bootstrap.is_mask_reader(tgt).is_some() {
                    reads_bytes = true;
                } else if let Some(&tfn) = deser_rva_to_type.get(&tgt)
                    && is_sub_or_same(tfn, base_fn, parent_of)
                {
                    deser_cls = Some(tfn.to_owned());
                    reads_bytes = true;
                    break;
                }
                if ins.mnemonic() == Mnemonic::Jmp && (tgt < case_rva || tgt >= fn_end) {
                    break;
                }
            }

            if ins.mnemonic() == Mnemonic::Ret {
                break;
            }
        }

        alloc_cls
            .or(deser_cls)
            .map(|class_name| DispatcherSlotInfo {
                class_name,
                reads_bytes,
            })
    }
}

// =============================================================================
// Step D — Bitmask Schema Extraction (Excel + Story Unified, Parallel)
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MaskLoc {
    Reg(u8),
    Rsp(i64),
}

struct BitTestHit {
    bit: u16,
    taken_when_set: bool,
    branch_target: u64,
}

impl SchemaDeriver<'_> {
    fn extract_all_schemas(
        &self,
        excel_row_classes: &[String],
        disp: &DispatcherDiscovery,
        deser_rva_to_type: &HashMap<u64, &str>,
    ) -> Result<HashMap<String, TypeSchema>, SchemaError> {
        // Build initial seed set:
        // 1. All Excel row classes
        // 2. All GameCoreConfigLoader root config types
        // 3. All 309 polymorphic dispatcher bases and all 10,044 concrete subclasses
        // 4. All other non-special deserializable types in CONFIG_IMAGES (ensures 100% coverage of
        //    text-bearing configs and future v4.8+ root configs without hardcoded regexes)
        let mut seeds: HashSet<String> = HashSet::with_capacity(12_000);

        for rc in excel_row_classes {
            seeds.insert(rc.clone());
        }

        if let Some(gcl) = self
            .meta
            .types
            .iter()
            .find(|td| td.name == "GameCoreConfigLoader")
        {
            for m in &gcl.methods {
                if !m.name.starts_with("Load") {
                    continue;
                }
                if let Some(root_t) = extract_loader_root_type(m)
                    && self.meta.type_by_full_name(&root_t).is_some()
                {
                    seeds.insert(root_t);
                }
            }
        }

        for (base, slots) in &disp.dispatchers {
            if self.meta.type_by_full_name(base).is_some() {
                seeds.insert(base.clone());
            }
            for cls in slots.values() {
                seeds.insert(cls.clone());
            }
        }

        let reader_type = &self.bootstrap.reader_type;
        for &img in CONFIG_IMAGES {
            for td in self.meta.types_in_image(img) {
                if td.kind == TypeKind::Enum || self.bootstrap.is_special_prim(&td.full_name) {
                    continue;
                }
                if td
                    .methods
                    .iter()
                    .any(|m| is_self_deser_method(m, &td.full_name, reader_type))
                {
                    seeds.insert(td.full_name.clone());
                }
            }
        }

        let pe = self.meta.pe();

        // Parallel wave BFS: extract current frontier in parallel (sorted by deserializer RVA so
        // each thread's 64 KiB sliding window coalesces reads), collect any newly discovered
        // nested field types, and repeat until fixpoint.
        let mut schemas: HashMap<String, TypeSchema> = HashMap::with_capacity(seeds.len() + 256);
        let mut visited: HashSet<String> = HashSet::with_capacity(seeds.len() + 256);
        let mut frontier: Vec<String> = seeds.into_iter().collect();
        frontier.sort_unstable();

        while !frontier.is_empty() {
            let mut batch: Vec<(u64, String)> = frontier
                .drain(..)
                .filter(|tn| {
                    !self.bootstrap.is_special_prim(tn)
                        && !self.is_enum_name(tn)
                        && visited.insert(tn.clone())
                })
                .map(|tn| {
                    let sort_rva = self
                        .meta
                        .type_by_full_name(&tn)
                        .and_then(|td| self.find_deser_rva(td))
                        .map_or(0, |(r, _)| r);
                    (sort_rva, tn)
                })
                .collect();

            if batch.is_empty() {
                break;
            }
            batch.sort_unstable_by_key(|&(rva, _)| rva);

            let chunk_size = (batch.len() / (rayon::current_num_threads() * 4).max(1)).max(32);
            let extracted: Vec<Vec<TypeSchema>> = batch
                .par_chunks(chunk_size)
                .map(|chunk| -> Result<Vec<TypeSchema>, SchemaError> {
                    let mut reader = BufferedRvaReader::new(pe.open_reader()?);
                    let mut out = Vec::with_capacity(chunk.len());
                    for (_, tn) in chunk {
                        if let Some(sc) =
                            self.extract_single_schema(&mut reader, tn, disp, deser_rva_to_type)?
                        {
                            out.push(sc);
                        }
                    }
                    Ok(out)
                })
                .collect::<Result<Vec<_>, _>>()?;

            for chunk_res in extracted {
                for sc in chunk_res {
                    for f in &sc.fields {
                        for sub in unwrap_type_names(&f.type_name) {
                            if !visited.contains(sub)
                                && !self.bootstrap.is_special_prim(sub)
                                && !self.is_enum_name(sub)
                                && self.meta.type_by_full_name(sub).is_some()
                            {
                                frontier.push(sub.to_owned());
                            }
                        }
                    }
                    schemas.insert(sc.name.clone(), sc);
                }
            }
            frontier.sort_unstable();
            frontier.dedup();
        }

        Ok(schemas)
    }

    fn is_enum_name(&self, type_name: &str) -> bool {
        self.meta
            .type_by_full_name(type_name)
            .is_some_and(|td| td.kind == TypeKind::Enum)
    }

    /// Builds the inherited instance field map `adjusted_offset -> (field_name, field_type_name)`.
    ///
    /// For C# `struct`s passed by `ref`, runtime field offset is `il2cpp_offset - 0x10`.
    /// For classes, runtime field offset is `il2cpp_offset`.
    fn get_instance_fields(&self, type_name: &str) -> HashMap<i32, (&str, &str)> {
        let mut chain = Vec::new();
        let mut cur = Some(type_name);
        let mut seen = HashSet::new();
        while let Some(name) = cur {
            if matches!(
                name,
                "" | "object" | "System.Object" | "System.ValueType" | "System.Enum"
            ) || !seen.insert(name)
            {
                break;
            }
            let Some(td) = self.meta.type_by_full_name(name) else {
                break;
            };
            chain.push(td);
            cur = td.parent_type.as_deref();
        }
        chain.reverse();

        let mut fmap = HashMap::new();
        for td in chain {
            let is_struct = td.kind == TypeKind::Struct;
            for f in &td.fields {
                if f.is_static || f.offset < 0 {
                    continue;
                }
                let adj = if is_struct { f.offset - 0x10 } else { f.offset };
                fmap.insert(adj, (f.name.as_str(), f.type_name.as_str()));
            }
        }
        fmap
    }

    /// Finds the preferred deserializer RVA on `td` using pure signature matching:
    /// prefers in-place non-ref `(BinaryReader, Self) -> void` over `(BinaryReader, ref Self) -> void`.
    /// Returns `(rva, is_direct_obj)`.
    fn find_deser_rva(&self, td: &TypeDef) -> Option<(u64, bool)> {
        let reader_type = &self.bootstrap.reader_type;
        let is_struct = td.kind == TypeKind::Struct;

        // 1. Prefer non-ref `(BinaryReader, Self) -> void` (e.g. MGMEGEDLMAK / FromBinaryImpl / FromBinaryWithoutNew)
        for m in &td.methods {
            if is_self_deser_method(m, &td.full_name, reader_type) && !m.params[1].is_ref {
                return Some((m.rva, true));
            }
        }
        // 2. Fallback to ref `(BinaryReader, ref Self) -> void` (e.g. FromBinary / OJNNBEJLDIJ)
        for m in &td.methods {
            if is_self_deser_method(m, &td.full_name, reader_type) && m.params[1].is_ref {
                return Some((m.rva, is_struct));
            }
        }
        None
    }

    #[allow(clippy::too_many_lines)]
    fn extract_single_schema(
        &self,
        reader: &mut BufferedRvaReader<'_>,
        type_name: &str,
        disp: &DispatcherDiscovery,
        deser_rva_to_type: &HashMap<u64, &str>,
    ) -> Result<Option<TypeSchema>, SchemaError> {
        let Some(td) = self.meta.type_by_full_name(type_name) else {
            return Ok(None);
        };
        let is_struct = td.kind == TypeKind::Struct;

        // True zero-byte concrete polymorphic subclasses
        if disp.zero_byte_classes.contains(type_name) {
            return Ok(Some(TypeSchema {
                name: type_name.to_owned(),
                reads_bytes: false,
                is_struct,
                mask_words: 0,
                fields: Vec::new(),
            }));
        }

        let Some((mut rva, is_direct_obj)) = self.find_deser_rva(td) else {
            return Ok(None);
        };

        let pe = self.meta.pe();
        let sorted_rvas = self.meta.sorted_method_rvas();
        let mut insns = decode_method_buffered(reader, pe, rva, sorted_rvas, 0x20000)?;

        // Follow tiny wrapper tail-jmp (`<= 25` insns jumping to another deserializer on the same type)
        if insns.len() <= 25 {
            for ins in &insns {
                if ins.mnemonic() == Mnemonic::Jmp && is_direct_branch(ins) {
                    let tgt = ins.near_branch_target();
                    if tgt != rva && deser_rva_to_type.get(&tgt).copied() == Some(type_name) {
                        rva = tgt;
                        insns = decode_method_buffered(reader, pe, rva, sorted_rvas, 0x20000)?;
                        break;
                    }
                }
            }
        }

        let fmap = self.get_instance_fields(type_name);
        let mut addr_to_idx: HashMap<u64, usize> = HashMap::with_capacity(insns.len());
        for (i, ins) in insns.iter().enumerate() {
            addr_to_idx.insert(ins.ip(), i);
        }

        // Track `obj_reg` / `ref_obj_reg` from prologue `mov reg64, rdx`
        let mut rdx_saved_reg: Option<u8> = None;
        for ins in insns.iter().take(20) {
            if ins.mnemonic() == Mnemonic::Mov
                && ins.op0_kind() == OpKind::Register
                && ins.op1_kind() == OpKind::Register
                && ins.op1_register() == Register::RDX
                && is_full_gpr64(ins.op0_register())
            {
                rdx_saved_reg = reg64_slot(ins.op0_register());
                break;
            }
        }
        let direct_obj_reg = if is_direct_obj { rdx_saved_reg } else { None };
        let ref_obj_reg = if is_direct_obj { None } else { rdx_saved_reg };

        // -----------------------------------------------------------------
        // Phase 1: Scan prologue up to FIRST bit test to discover exact `mask_words` & `mask_locs`
        // -----------------------------------------------------------------
        let mut mask_word_count: usize = 0;
        let mut mask_locs: HashMap<MaskLoc, u16> = HashMap::new();
        let mut last_rdx_rsp_off: Option<i64> = None;
        let mut first_bit_idx: Option<usize> = None;

        for i in 0..insns.len() {
            let ins = &insns[i];
            let nxt = insns.get(i + 1);

            if mask_word_count > 0 && detect_bit_test(ins, nxt, &mask_locs).is_some() {
                first_bit_idx = Some(i);
                break;
            }

            match ins.mnemonic() {
                Mnemonic::Lea => {
                    // Track `lea rdx, [rsp + off]` right before non-inlined BitMask64/128/256 calls
                    if ins.op0_kind() == OpKind::Register
                        && ins.op0_register() == Register::RDX
                        && ins.memory_base() == Register::RSP
                        && ins.memory_index() == Register::None
                    {
                        last_rdx_rsp_off = Some(ins.memory_displacement64() as i64);
                    }
                }
                Mnemonic::Call | Mnemonic::Jmp if is_direct_branch(ins) => {
                    let tgt = ins.near_branch_target();
                    if tgt == self.bootstrap.rva_read_varint {
                        let widx = mask_word_count as u16;
                        mask_word_count += 1;
                        mask_locs.insert(MaskLoc::Reg(0), widx); // rax
                    } else if self.bootstrap.rvas_bitmask64.contains(&tgt) {
                        mask_word_count = 1;
                        if let Some(off) = last_rdx_rsp_off {
                            mask_locs.insert(MaskLoc::Rsp(off), 0);
                        }
                    } else if self.bootstrap.rvas_bitmask128.contains(&tgt) {
                        mask_word_count = 2;
                        if let Some(off) = last_rdx_rsp_off {
                            mask_locs.insert(MaskLoc::Rsp(off), 0);
                            mask_locs.insert(MaskLoc::Rsp(off + 8), 1);
                        }
                    } else if self.bootstrap.rvas_bitmask256.contains(&tgt) {
                        mask_word_count = 4;
                        if let Some(off) = last_rdx_rsp_off {
                            mask_locs.insert(MaskLoc::Rsp(off), 0);
                            mask_locs.insert(MaskLoc::Rsp(off + 8), 1);
                            mask_locs.insert(MaskLoc::Rsp(off + 16), 2);
                            mask_locs.insert(MaskLoc::Rsp(off + 24), 3);
                        }
                    } else if ins.mnemonic() == Mnemonic::Call {
                        mask_locs.remove(&MaskLoc::Reg(0));
                        last_rdx_rsp_off = None;
                    }
                }
                Mnemonic::Mov => {
                    let src_w = match ins.op1_kind() {
                        OpKind::Register => reg64_slot(ins.op1_register())
                            .and_then(|r| mask_locs.get(&MaskLoc::Reg(r)).copied()),
                        OpKind::Memory
                            if ins.memory_base() == Register::RSP
                                && ins.memory_index() == Register::None =>
                        {
                            let off = ins.memory_displacement64() as i64;
                            mask_locs.get(&MaskLoc::Rsp(off)).copied()
                        }
                        _ => None,
                    };
                    if let Some(w) = src_w {
                        match ins.op0_kind() {
                            OpKind::Register => {
                                if let Some(r) = reg64_slot(ins.op0_register()) {
                                    mask_locs.insert(MaskLoc::Reg(r), w);
                                }
                            }
                            OpKind::Memory
                                if ins.memory_base() == Register::RSP
                                    && ins.memory_index() == Register::None =>
                            {
                                let off = ins.memory_displacement64() as i64;
                                mask_locs.insert(MaskLoc::Rsp(off), w);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }

        if mask_word_count == 0 {
            return Ok(Some(TypeSchema {
                name: type_name.to_owned(),
                reads_bytes: false,
                is_struct,
                mask_words: 0,
                fields: Vec::new(),
            }));
        }

        let Some(first_bit_i) = first_bit_idx else {
            // Reads bitmask word(s) with 0 tested fields (e.g. TargetFetchDialogueEntity tail-jmp)
            let mw = normalize_mask_words(mask_word_count, None);
            return Ok(Some(TypeSchema {
                name: type_name.to_owned(),
                reads_bytes: true,
                is_struct,
                mask_words: mw,
                fields: Vec::new(),
            }));
        };

        // Drop volatile `rax` from mask_locs if another slot already holds the same word
        if let Some(&w_rax) = mask_locs.get(&MaskLoc::Reg(0))
            && mask_locs
                .iter()
                .any(|(&k, &v)| k != MaskLoc::Reg(0) && v == w_rax)
        {
            mask_locs.remove(&MaskLoc::Reg(0));
        }

        // -----------------------------------------------------------------
        // Phase 2: Find EVERY bit-test across the entire function (including reloads from [rsp+off])
        // -----------------------------------------------------------------
        let mut bit_test_positions: HashSet<usize> = HashSet::new();
        let mut bit_entries: Vec<(u16, usize, Option<u64>)> = Vec::new();
        let mut dyn_mask_locs = mask_locs;

        for i in first_bit_i..insns.len() {
            let ins = &insns[i];
            let nxt = insns.get(i + 1);

            // Handle reload of a stack mask word into a 64-bit register (needed for 256-bit masks!)
            if ins.mnemonic() == Mnemonic::Mov
                && ins.op0_kind() == OpKind::Register
                && is_full_gpr64(ins.op0_register())
                && ins.op1_kind() == OpKind::Memory
                && ins.memory_base() == Register::RSP
                && ins.memory_index() == Register::None
                && let Some(dst_slot) = reg64_slot(ins.op0_register())
            {
                let off = ins.memory_displacement64() as i64;
                if let Some(&w) = dyn_mask_locs.get(&MaskLoc::Rsp(off)) {
                    dyn_mask_locs.insert(MaskLoc::Reg(dst_slot), w);
                }
            }

            if let Some(hit) = detect_bit_test(ins, nxt, &dyn_mask_locs) {
                bit_test_positions.insert(i);
                if hit.taken_when_set {
                    if let Some(&tgt_idx) = addr_to_idx.get(&hit.branch_target) {
                        bit_entries.push((hit.bit, tgt_idx, None));
                    }
                } else {
                    bit_entries.push((hit.bit, i + 2, Some(hit.branch_target)));
                }
            }
        }

        // Collect candidate instruction blocks per bit
        let mut bit_candidates: HashMap<u16, Vec<Vec<usize>>> = HashMap::new();
        for (bit, start_idx, end_addr) in bit_entries {
            let mut block_indices = Vec::new();
            let end_limit = insns.len().min(start_idx + 120);
            for j in start_idx..end_limit {
                if bit_test_positions.contains(&j) {
                    break;
                }
                let cur_ins = &insns[j];
                if end_addr.is_some_and(|ea| cur_ins.ip() == ea) {
                    break;
                }
                if matches!(
                    cur_ins.mnemonic(),
                    Mnemonic::Ret | Mnemonic::Int3 | Mnemonic::Ud2
                ) {
                    break;
                }
                if cur_ins.mnemonic() == Mnemonic::Jmp {
                    block_indices.push(j);
                    break;
                }
                if cur_ins.mnemonic() == Mnemonic::Call && is_direct_branch(cur_ins) {
                    let tgt = cur_ins.near_branch_target();
                    if self.bootstrap.cold_stub_rvas.contains(&tgt)
                        || insns
                            .get(j + 1)
                            .is_some_and(|n| matches!(n.mnemonic(), Mnemonic::Int3 | Mnemonic::Ud2))
                    {
                        break;
                    }
                }
                block_indices.push(j);
            }
            if !block_indices.is_empty() {
                bit_candidates.entry(bit).or_default().push(block_indices);
            }
        }

        // -----------------------------------------------------------------
        // Phase 3: Match each bit (ascending) to instance field offset & wire override
        // -----------------------------------------------------------------
        let mut sorted_bits: Vec<u16> = bit_candidates.keys().copied().collect();
        sorted_bits.sort_unstable();

        let mut fields: Vec<FieldSchema> = Vec::with_capacity(sorted_bits.len());
        let mut used_offsets: HashSet<i32> = HashSet::with_capacity(sorted_bits.len());

        for bit in sorted_bits {
            let Some(blocks) = bit_candidates.get(&bit) else {
                continue;
            };

            let mut best_cand_offs: Vec<(u8, i32)> = Vec::new();
            let mut best_textid_str = false;
            let mut best_poly_base: Option<&str> = None;

            for block_indices in blocks {
                let mut cand_offs: Vec<(u8, i32)> = Vec::new();
                let mut has_textid_str = false;
                let mut called_poly_base: Option<&str> = None;
                let mut cur_obj_mask: u16 = 0;
                if let Some(dreg) = direct_obj_reg {
                    cur_obj_mask |= 1u16 << dreg;
                }

                for &j in block_indices {
                    let ins = &insns[j];

                    // Track `mov reg64, [ref_obj_reg]` -> reg64 holds `this`!
                    if let Some(rreg) = ref_obj_reg
                        && ins.mnemonic() == Mnemonic::Mov
                        && ins.op0_kind() == OpKind::Register
                        && is_full_gpr64(ins.op0_register())
                        && ins.op1_kind() == OpKind::Memory
                        && ins.memory_index() == Register::None
                        && ins.memory_displacement64() == 0
                        && reg64_slot(ins.memory_base()) == Some(rreg)
                        && let Some(dst_slot) = reg64_slot(ins.op0_register())
                    {
                        cur_obj_mask |= 1u16 << dst_slot;
                    }

                    match ins.mnemonic() {
                        Mnemonic::Call | Mnemonic::Jmp if is_direct_branch(ins) => {
                            let tgt = ins.near_branch_target();
                            if self.bootstrap.rvas_textid_str.contains(&tgt) {
                                has_textid_str = true;
                            } else if let Some(base) = disp.disp_rva_to_base.get(&tgt) {
                                called_poly_base = Some(base.as_str());
                            }
                        }
                        Mnemonic::Add => {
                            if ins.op0_kind() == OpKind::Register
                                && let Some(r) = reg64_slot(ins.op0_register())
                                && let Some(imm) = op_imm_i64(ins, 1)
                                && imm >= 0
                                && let Ok(off) = i32::try_from(imm)
                                && fmap.contains_key(&off)
                            {
                                let pr = if (cur_obj_mask & (1u16 << r)) != 0 {
                                    6
                                } else {
                                    3
                                };
                                cand_offs.push((pr, off));
                            }
                        }
                        Mnemonic::Sub => {
                            if ins.op0_kind() == OpKind::Register
                                && let Some(r) = reg64_slot(ins.op0_register())
                                && let Some(imm) = op_imm_i64(ins, 1)
                                && imm < 0
                                && let Ok(off) = i32::try_from(-imm)
                                && fmap.contains_key(&off)
                            {
                                let pr = if (cur_obj_mask & (1u16 << r)) != 0 {
                                    6
                                } else {
                                    3
                                };
                                cand_offs.push((pr, off));
                            }
                        }
                        Mnemonic::Lea => {
                            if !ins.is_ip_rel_memory_operand()
                                && ins.memory_index() == Register::None
                                && let Some(base_r) = reg64_slot(ins.memory_base())
                            {
                                let disp_i = ins.memory_displacement64() as i64;
                                if disp_i > 0
                                    && let Ok(off) = i32::try_from(disp_i)
                                    && fmap.contains_key(&off)
                                {
                                    let pr = if (cur_obj_mask & (1u16 << base_r)) != 0 {
                                        6
                                    } else {
                                        3
                                    };
                                    cand_offs.push((pr, off));
                                }
                            }
                        }
                        Mnemonic::Mov
                        | Mnemonic::Movss
                        | Mnemonic::Movsd
                        | Mnemonic::Movups
                        | Mnemonic::Movaps
                        | Mnemonic::Movdqu => {
                            if ins.op0_kind() == OpKind::Memory
                                && !ins.is_ip_rel_memory_operand()
                                && ins.memory_index() == Register::None
                                && let Some(base_r) = reg64_slot(ins.memory_base())
                            {
                                let disp_i = ins.memory_displacement64() as i64;
                                if disp_i >= 0
                                    && let Ok(off) = i32::try_from(disp_i)
                                    && fmap.contains_key(&off)
                                {
                                    let pr = if (cur_obj_mask & (1u16 << base_r)) != 0 {
                                        5
                                    } else if base_r == 0 {
                                        1
                                    } else {
                                        2
                                    };
                                    cand_offs.push((pr, off));
                                }
                            }
                        }
                        _ => {}
                    }
                }

                if cand_offs.len() > best_cand_offs.len() {
                    best_cand_offs = cand_offs;
                    best_textid_str = has_textid_str;
                    best_poly_base = called_poly_base;
                }
            }

            let chosen = pick_best_offset(&best_cand_offs, &used_offsets, is_struct, &fmap);
            if let Some(off) = chosen {
                used_offsets.insert(off);
                let &(fname, ftype) = &fmap[&off];
                let wire = if ftype == "RPG.Client.TextID" {
                    if best_textid_str {
                        FieldWire::TextIdStr
                    } else {
                        FieldWire::TextIdBin
                    }
                } else if self.is_enum_name(ftype) {
                    FieldWire::Default
                } else if let Some(pbase) = best_poly_base {
                    FieldWire::Poly(pbase.to_owned())
                } else {
                    FieldWire::Default
                };

                fields.push(FieldSchema {
                    bit,
                    name: fname.to_owned(),
                    type_name: ftype.to_owned(),
                    wire,
                });
            }
        }

        let max_bit = fields.iter().map(|f| f.bit).max();
        let mw = normalize_mask_words(mask_word_count, max_bit);

        Ok(Some(TypeSchema {
            name: type_name.to_owned(),
            reads_bytes: true,
            is_struct,
            mask_words: mw,
            fields,
        }))
    }

    fn collect_referenced_enums(
        &self,
        types: &HashMap<String, TypeSchema>,
    ) -> HashMap<String, EnumWireKind> {
        let mut enums: HashMap<String, EnumWireKind> = HashMap::new();
        for ts in types.values() {
            for f in &ts.fields {
                for tok in extract_type_tokens(&f.type_name) {
                    if enums.contains_key(tok) {
                        continue;
                    }
                    if let Some(td) = self.meta.type_by_full_name(tok)
                        && td.kind == TypeKind::Enum
                    {
                        let wire = self
                            .meta
                            .enum_wire_kind(td.index)
                            .map_or(EnumWireKind::SignedVarint, EnumWireKind::from);
                        enums.insert(tok.to_owned(), wire);
                    }
                }
            }
        }
        enums
    }
}

// =============================================================================
// Low-level x86-64, sliding-window RVA reader, & type-name helpers
// =============================================================================

/// Small 64 KiB sliding-window RVA reader over [`PeSliceReader`] that coalesces nearby reads
/// (e.g. RVA-sorted wrappers and `FromBinary` methods) without ever loading the 340 MiB `il2cpp`
/// section into memory.
struct BufferedRvaReader<'a> {
    inner: PeSliceReader<'a>,
    win_rva: u64,
    win_buf: Vec<u8>,
}

impl<'a> BufferedRvaReader<'a> {
    const WINDOW_BYTES: usize = 64 * 1024;

    const fn new(inner: PeSliceReader<'a>) -> Self {
        Self {
            inner,
            win_rva: 0,
            win_buf: Vec::new(),
        }
    }

    fn read_slice(&mut self, rva: u64, len: usize) -> Result<&[u8], SchemaError> {
        let end_rva = rva.saturating_add(len as u64);
        let win_end = self.win_rva.saturating_add(self.win_buf.len() as u64);
        if !self.win_buf.is_empty() && rva >= self.win_rva && end_rva <= win_end {
            let off = (rva - self.win_rva) as usize;
            return Ok(&self.win_buf[off..off + len]);
        }
        let fetch = len.max(Self::WINDOW_BYTES);
        self.win_buf = self.inner.read_rva_clamped(rva, fetch)?;
        self.win_rva = rva;
        let avail = len.min(self.win_buf.len());
        Ok(&self.win_buf[..avail])
    }

    fn read_owned(&mut self, rva: u64, len: usize) -> Result<Vec<u8>, SchemaError> {
        Ok(self.read_slice(rva, len)?.to_vec())
    }
}

fn decode_method(
    reader: &mut PeSliceReader<'_>,
    pe: &hsr_il2cpp::PeImage,
    rva: u64,
    sorted_rvas: &[u64],
    max_cap: usize,
) -> Result<Vec<Instruction>, SchemaError> {
    let span = pe.method_span_bound(rva, sorted_rvas, max_cap);
    if span == 0 {
        return Ok(Vec::new());
    }
    let bytes = reader.read_rva_clamped(rva, span)?;
    let mut decoder = Decoder::with_ip(64, &bytes, rva, DecoderOptions::NONE);
    let mut insns = Vec::with_capacity(bytes.len() / 4);
    while decoder.can_decode() {
        insns.push(decoder.decode());
    }
    Ok(insns)
}

fn decode_method_buffered(
    reader: &mut BufferedRvaReader<'_>,
    pe: &hsr_il2cpp::PeImage,
    rva: u64,
    sorted_rvas: &[u64],
    max_cap: usize,
) -> Result<Vec<Instruction>, SchemaError> {
    let span = pe.method_span_bound(rva, sorted_rvas, max_cap);
    if span == 0 {
        return Ok(Vec::new());
    }
    let bytes = reader.read_slice(rva, span)?;
    let mut decoder = Decoder::with_ip(64, bytes, rva, DecoderOptions::NONE);
    let mut insns = Vec::with_capacity(bytes.len() / 4);
    while decoder.can_decode() {
        insns.push(decoder.decode());
    }
    Ok(insns)
}

#[inline]
fn is_direct_branch(ins: &Instruction) -> bool {
    matches!(
        ins.op0_kind(),
        OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64
    )
}

#[inline]
fn is_self_deser_method(m: &MethodDef, type_full_name: &str, reader_type: &str) -> bool {
    m.rva > 0
        && m.is_static
        && m.return_type == "void"
        && m.params.len() == 2
        && m.params[0].type_name == reader_type
        && !m.params[0].is_ref
        && m.params[1].type_name == type_full_name
        && m.name != "ToBinary"
}

#[inline]
fn is_sub_or_same(cls: &str, base: &str, parent_of: &HashMap<&str, &str>) -> bool {
    let mut cur = cls;
    for _ in 0..16 {
        if cur == base {
            return true;
        }
        let Some(&p) = parent_of.get(cur) else {
            break;
        };
        cur = p;
    }
    false
}

#[inline]
const fn single_bit_index(val: u64) -> Option<u16> {
    if val.is_power_of_two() {
        Some(val.trailing_zeros() as u16)
    } else {
        None
    }
}

#[inline]
fn normalize_mask_words(raw_count: usize, max_bit: Option<u16>) -> u8 {
    let mut nw = raw_count.max(1);
    if let Some(mb) = max_bit {
        if mb >= 128 {
            nw = 4;
        } else if mb >= 64 {
            nw = nw.max(2);
        }
    }
    match nw {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    }
}

fn pick_best_offset(
    cand_offs: &[(u8, i32)],
    used_offsets: &HashSet<i32>,
    is_struct: bool,
    fmap: &HashMap<i32, (&str, &str)>,
) -> Option<i32> {
    // Prefer unused offset with highest priority (stable on first occurrence matching Python sort)
    let mut best_unused: Option<(u8, i32)> = None;
    for &(pr, off) in cand_offs {
        if !used_offsets.contains(&off) && best_unused.is_none_or(|(bpr, _)| pr > bpr) {
            best_unused = Some((pr, off));
        }
    }
    if let Some((_, off)) = best_unused {
        return Some(off);
    }

    let mut best_any: Option<(u8, i32)> = None;
    for &(pr, off) in cand_offs {
        if best_any.is_none_or(|(bpr, _)| pr > bpr) {
            best_any = Some((pr, off));
        }
    }
    if let Some((_, off)) = best_any {
        return Some(off);
    }

    if is_struct && fmap.contains_key(&0) && !used_offsets.contains(&0) {
        return Some(0);
    }
    None
}

fn detect_bit_test(
    ins: &Instruction,
    next_ins: Option<&Instruction>,
    mask_locs: &HashMap<MaskLoc, u16>,
) -> Option<BitTestHit> {
    let nxt = next_ins?;
    if !is_direct_branch(nxt) {
        return None;
    }
    let ntgt = nxt.near_branch_target();
    let nmn = nxt.mnemonic();

    match ins.mnemonic() {
        Mnemonic::Test => {
            // Case A: `test reg64, reg64` + `js`/`jns` -> bit 63 of that mask word
            if ins.op0_kind() == OpKind::Register
                && ins.op1_kind() == OpKind::Register
                && ins.op0_register() == ins.op1_register()
                && is_full_gpr64(ins.op0_register())
                && matches!(nmn, Mnemonic::Js | Mnemonic::Jns)
                && let Some(rslot) = reg64_slot(ins.op0_register())
                && let Some(&widx) = mask_locs.get(&MaskLoc::Reg(rslot))
            {
                return Some(BitTestHit {
                    bit: widx * 64 + 63,
                    taken_when_set: nmn == Mnemonic::Js,
                    branch_target: ntgt,
                });
            }

            // Case B: `test reg/mem, imm_pow2` + `je`/`jne`
            if !matches!(nmn, Mnemonic::Je | Mnemonic::Jne) {
                return None;
            }
            let imm = op_imm_u64_unsigned(ins, 1)?;
            let mut bi = single_bit_index(imm)?;
            let taken_when_set = nmn == Mnemonic::Jne;

            match ins.op0_kind() {
                OpKind::Register => {
                    let reg = ins.op0_register();
                    let rslot = reg64_slot(reg)?;
                    let &widx = mask_locs.get(&MaskLoc::Reg(rslot))?;
                    if is_high_byte_reg(reg) {
                        bi += 8;
                    }
                    Some(BitTestHit {
                        bit: widx * 64 + bi,
                        taken_when_set,
                        branch_target: ntgt,
                    })
                }
                OpKind::Memory
                    if ins.memory_base() == Register::RSP
                        && ins.memory_index() == Register::None =>
                {
                    let off = ins.memory_displacement64() as i64;
                    for mo in (off - 7)..=off {
                        if let Some(&widx) = mask_locs.get(&MaskLoc::Rsp(mo)) {
                            let byte_delta = (off - mo) as u16;
                            return Some(BitTestHit {
                                bit: widx * 64 + byte_delta * 8 + bi,
                                taken_when_set,
                                branch_target: ntgt,
                            });
                        }
                    }
                    None
                }
                _ => None,
            }
        }
        Mnemonic::Bt => {
            if !matches!(nmn, Mnemonic::Jb | Mnemonic::Jae) {
                return None;
            }
            let bi = u16::try_from(op_imm_u64_unsigned(ins, 1)?).ok()?;
            let taken_when_set = nmn == Mnemonic::Jb;

            match ins.op0_kind() {
                OpKind::Register => {
                    let rslot = reg64_slot(ins.op0_register())?;
                    let &widx = mask_locs.get(&MaskLoc::Reg(rslot))?;
                    Some(BitTestHit {
                        bit: widx * 64 + bi,
                        taken_when_set,
                        branch_target: ntgt,
                    })
                }
                OpKind::Memory
                    if ins.memory_base() == Register::RSP
                        && ins.memory_index() == Register::None =>
                {
                    let off = ins.memory_displacement64() as i64;
                    for mo in (off - 7)..=off {
                        if let Some(&widx) = mask_locs.get(&MaskLoc::Rsp(mo)) {
                            let byte_delta = (off - mo) as u16;
                            return Some(BitTestHit {
                                bit: widx * 64 + byte_delta * 8 + bi,
                                taken_when_set,
                                branch_target: ntgt,
                            });
                        }
                    }
                    None
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Maps any non-RSP GPR (8/16/32/64-bit) to its canonical slot `0..16`.
#[inline]
const fn reg64_slot(reg: Register) -> Option<u8> {
    match reg {
        Register::AL | Register::AH | Register::AX | Register::EAX | Register::RAX => Some(0),
        Register::BL | Register::BH | Register::BX | Register::EBX | Register::RBX => Some(1),
        Register::CL | Register::CH | Register::CX | Register::ECX | Register::RCX => Some(2),
        Register::DL | Register::DH | Register::DX | Register::EDX | Register::RDX => Some(3),
        Register::SIL | Register::SI | Register::ESI | Register::RSI => Some(4),
        Register::DIL | Register::DI | Register::EDI | Register::RDI => Some(5),
        Register::BPL | Register::BP | Register::EBP | Register::RBP => Some(6),
        Register::R8L | Register::R8W | Register::R8D | Register::R8 => Some(8),
        Register::R9L | Register::R9W | Register::R9D | Register::R9 => Some(9),
        Register::R10L | Register::R10W | Register::R10D | Register::R10 => Some(10),
        Register::R11L | Register::R11W | Register::R11D | Register::R11 => Some(11),
        Register::R12L | Register::R12W | Register::R12D | Register::R12 => Some(12),
        Register::R13L | Register::R13W | Register::R13D | Register::R13 => Some(13),
        Register::R14L | Register::R14W | Register::R14D | Register::R14 => Some(14),
        Register::R15L | Register::R15W | Register::R15D | Register::R15 => Some(15),
        _ => None,
    }
}

#[inline]
const fn is_full_gpr64(reg: Register) -> bool {
    matches!(
        reg,
        Register::RAX
            | Register::RBX
            | Register::RCX
            | Register::RDX
            | Register::RSI
            | Register::RDI
            | Register::RBP
            | Register::R8
            | Register::R9
            | Register::R10
            | Register::R11
            | Register::R12
            | Register::R13
            | Register::R14
            | Register::R15
    )
}

#[inline]
const fn is_high_byte_reg(reg: Register) -> bool {
    matches!(
        reg,
        Register::AH | Register::BH | Register::CH | Register::DH
    )
}

#[inline]
fn op_imm_u64(ins: &Instruction, op: u32) -> Option<u64> {
    match ins.op_kind(op) {
        OpKind::Immediate8 => Some(u64::from(ins.immediate8())),
        OpKind::Immediate16 => Some(u64::from(ins.immediate16())),
        OpKind::Immediate32 => Some(u64::from(ins.immediate32())),
        OpKind::Immediate64 => Some(ins.immediate64()),
        OpKind::Immediate8to16 => Some(i64::from(ins.immediate8to16()) as u64),
        OpKind::Immediate8to32 => Some(i64::from(ins.immediate8to32()) as u64),
        OpKind::Immediate8to64 => Some(ins.immediate8to64() as u64),
        OpKind::Immediate32to64 => Some(ins.immediate32to64() as u64),
        _ => None,
    }
}

#[inline]
fn op_imm_i64(ins: &Instruction, op: u32) -> Option<i64> {
    match ins.op_kind(op) {
        OpKind::Immediate8 => Some(i64::from(ins.immediate8())),
        OpKind::Immediate16 => Some(i64::from(ins.immediate16())),
        OpKind::Immediate32 => Some(i64::from(ins.immediate32() as i32)),
        OpKind::Immediate64 => Some(ins.immediate64() as i64),
        OpKind::Immediate8to16 => Some(i64::from(ins.immediate8to16())),
        OpKind::Immediate8to32 => Some(i64::from(ins.immediate8to32())),
        OpKind::Immediate8to64 => Some(ins.immediate8to64()),
        OpKind::Immediate32to64 => Some(ins.immediate32to64()),
        _ => None,
    }
}

/// Reads an immediate operand as an unsigned bitmask / bit-index (zero-extending 8/16/32-bit values).
#[inline]
fn op_imm_u64_unsigned(ins: &Instruction, op: u32) -> Option<u64> {
    match ins.op_kind(op) {
        OpKind::Immediate8 => Some(u64::from(ins.immediate8())),
        OpKind::Immediate16 => Some(u64::from(ins.immediate16())),
        OpKind::Immediate32 => Some(u64::from(ins.immediate32())),
        OpKind::Immediate64 => Some(ins.immediate64()),
        OpKind::Immediate8to16 => Some(u64::from(ins.immediate8to16() as u16)),
        OpKind::Immediate8to32 => Some(u64::from(ins.immediate8to32() as u32)),
        OpKind::Immediate8to64 => Some(ins.immediate8to64() as u64),
        OpKind::Immediate32to64 => Some(ins.immediate32to64() as u64),
        _ => None,
    }
}

/// Splits `System.Collections.Generic.Dictionary<K, V>` into `(K, V)` respecting nested `<...>`.
fn split_dictionary_kv(field_type: &str) -> Option<(&str, &str)> {
    let inner = field_type
        .strip_prefix("System.Collections.Generic.Dictionary<")?
        .strip_suffix('>')?;
    split_top_level_comma(inner)
}

fn split_top_level_comma(inner: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    for (ci, ch) in inner.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                return Some((inner[..ci].trim(), inner[ci + 1..].trim()));
            }
            _ => {}
        }
    }
    None
}

/// Unwraps collection/array wrappers to obtain all nested concrete element/key/value type names.
fn unwrap_type_names(ft: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut q = VecDeque::new();
    q.push_back(ft.trim());

    while let Some(cur) = q.pop_front() {
        if let Some(elem) = cur.strip_suffix("[]") {
            q.push_back(elem.trim());
            continue;
        }
        let mut matched_single = false;
        for pref in [
            "System.Collections.Generic.List<",
            "System.Collections.Generic.HashSet<",
            "Collections.Pooled.PooledList<",
            "RPG.GameCore.NativeContainer<",
        ] {
            if let Some(inner) = cur.strip_prefix(pref).and_then(|s| s.strip_suffix('>')) {
                q.push_back(inner.trim());
                matched_single = true;
                break;
            }
        }
        if matched_single {
            continue;
        }
        let mut matched_dict = false;
        for pref in [
            "System.Collections.Generic.Dictionary<",
            "Collections.Pooled.PooledDictionary<",
        ] {
            if let Some(inner) = cur.strip_prefix(pref).and_then(|s| s.strip_suffix('>'))
                && let Some((k, v)) = split_top_level_comma(inner)
            {
                q.push_back(k);
                q.push_back(v);
                matched_dict = true;
                break;
            }
        }
        if !matched_dict && !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

/// Splits a formatted C# type string into all constituent type name tokens (including nested
/// generics and arrays) for exhaustive enum discovery.
fn extract_type_tokens(tstr: &str) -> impl Iterator<Item = &str> {
    tstr.split(|c: char| matches!(c, '<' | '>' | ',' | '[' | ']') || c.is_whitespace())
        .filter(|tok| !tok.is_empty())
}

/// Extracts the root config type name from a `GameCoreConfigLoader.Load*` method signature.
fn extract_loader_root_type(m: &MethodDef) -> Option<String> {
    let mut cand = m.return_type.as_str();
    if let Some(lt) = cand.find('<')
        && let Some(gt) = cand[lt + 1..].find('>')
    {
        cand = cand[lt + 1..lt + 1 + gt].trim();
    }
    if matches!(cand, "" | "void" | "bool" | "int" | "string") {
        // Check `ref`/`out` parameters or `Action<T>` callbacks
        for p in &m.params {
            if p.is_ref && !p.type_name.is_empty() {
                return Some(p.type_name.clone());
            }
            if let Some(idx) = p.type_name.find("Action<")
                && let Some(gt) = p.type_name[idx + 7..].find('>')
            {
                let inner = p.type_name[idx + 7..idx + 7 + gt].trim();
                if !inner.is_empty() {
                    return Some(inner.to_owned());
                }
            }
        }
        return None;
    }
    Some(cand.to_owned())
}
