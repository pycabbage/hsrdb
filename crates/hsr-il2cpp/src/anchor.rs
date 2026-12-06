#![allow(
    clippy::cast_possible_wrap,
    clippy::too_many_lines,
    clippy::similar_names
)]
//! Zero-hardcoded structural anchor discovery and per-build parameter recovery.
//!
//! Discovers all IL2CPP runtime globals, array pointers, `s_GlobalMetadataHeader` offsets,
//! LCG key programs, QWORD-XOR string ciphers, and record field formulas dynamically from
//! `GameAssembly.dll` (`.text` + `.rdata` + `.upx0`) without a single hardcoded RVA or key.

use crate::error::Il2CppError;
use crate::micro_eval::{
    AluOp, AluProgram, MicroEnv, MicroVm, PtrTag, SymOrigin, SymVal, gpr_index,
};
use crate::pe::{PeImage, read_i32_le, read_u64_le};
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use std::collections::HashMap;
use tracing::debug;

/// All build-specific offsets, pointers, counts, and compiled ALU formulas recovered from
/// `GameAssembly.dll` via structural anchoring and `iced-x86` micro-evaluation.
#[derive(Debug, Clone)]
pub struct RecoveredParams {
    /// Leading decoy header bytes skipped in `global-metadata.dat` (`0x208` in v4.7).
    pub header_skip: usize,

    // Core `.rdata` arrays
    /// RVA of `s_Il2CppMetadataRegistration->types[]` (`Il2CppType`, 8 B/entry).
    pub types_rva: u64,
    /// RVA of `s_Il2CppMetadataRegistration->arrayTypes[]` (32 B/entry).
    pub array_types_rva: u64,
    /// RVA of `s_Il2CppMetadataRegistration->genericInsts[]` (16 B/entry).
    pub generic_insts_rva: u64,
    /// RVA of `s_CodeGenModule->methodPointers[]` (`u64` VAs, length == `methods_count`).
    pub method_pointers_rva: u64,

    // Runtime `.data` slot table base RVAs (for RIP-relative resolution in `il2cpp` code)
    /// Base RVA of `TypeInfo*[]` in `.data` (usage == 1).
    pub typeinfo_table_rva: u64,
    /// Base RVA of `MethodInfo*[]` in `.data` (usage == 3).
    pub methodinfo_table_rva: u64,
    /// Base RVA of `Il2CppString*[]` in `.data` (usage == 5).
    pub string_literal_table_rva: u64,

    // Decoded table offsets & counts (relative to `gm = global_metadata[header_skip..]` or `sm`)
    pub str_off: usize,
    pub typedefs_off: usize,
    pub typedefs_count: usize,
    pub methods_off: usize,
    pub methods_count: usize,
    pub fields_off: usize,
    pub params_off: usize,
    pub ifaces_off: Option<usize>,
    pub gcont_off: usize,
    pub gparam_off: usize,
    pub td_size_idx_off: usize,
    pub td_size_tbl_off: usize,
    pub field_offs_off: usize,
    pub fld_def_off: usize,
    pub fld_def_count: usize,
    pub def_data_off: usize,
    pub images_off: usize,
    pub images_count: usize,
    pub gen_cls_off: usize,
    pub gen_cls_count: usize,
    pub usage_lists_off: usize,
    pub usage_pairs_off: usize,
    pub str_lit_idx_off: usize,
    pub str_lit_data_off: usize,

    // Compiled ALU formulas (zero hardcoded build constants)
    pub str_key_init: AluProgram,
    pub str_key_step: u64,

    pub img_key: AluProgram,
    pub img_name_idx: AluProgram,
    pub img_type_count: AluProgram,
    pub img_type_start: AluProgram,

    pub td_elem_type: AluProgram,
    pub td_parent: AluProgram,
    pub td_method_start: AluProgram,
    pub td_declaring_type: AluProgram,
    pub td_flags: AluProgram,
    pub td_field_start: AluProgram,
    pub td_namespace: AluProgram,
    pub td_name: AluProgram,
    pub td_field_count: AluProgram,
    pub td_method_count: AluProgram,
    pub td_ifaces_start: Option<AluProgram>,
    pub td_gcont_idx: AluProgram,
    pub td_ifaces_count: Option<AluProgram>,

    pub field_r12_init: AluProgram,
    pub field_r12_step: u32,
    pub field_type_idx: AluProgram,
    pub field_name_idx: AluProgram,

    pub method_key: AluProgram,
    pub method_name_idx: AluProgram,
    pub method_param_start: AluProgram,
    pub method_ret_type: AluProgram,
    pub method_flags: AluProgram,
    pub method_gcont_idx: AluProgram,
    pub method_param_cnt: AluProgram,

    pub param_key: AluProgram,
    pub param_type_idx: AluProgram,
    pub param_name_idx: AluProgram,

    pub gcont_key: AluProgram,
    pub gcont_type_argc: AluProgram,
    pub gcont_gp_start: AluProgram,

    pub gparam_key: AluProgram,
    pub gparam_name_idx: AluProgram,

    pub usage_list_key: AluProgram,
    pub usage_list_entry: AluProgram,
    pub usage_pair_key: AluProgram,
    pub usage_pair_dest: AluProgram,
    pub usage_pair_enc: AluProgram,

    pub str_lit_off_k0: AluProgram,
    pub str_lit_off_k1: AluProgram,
    pub str_lit_data_add: u32,
    pub str_lit_key_init: AluProgram,
    pub str_lit_key_step: u64,
}

/// Discovers all structural anchors and recovers all per-build decoding parameters from
/// `pe`, `.text`, `.rdata`, `.upx0`, and the leading 8-byte magic of `global-metadata.dat`.
#[allow(clippy::too_many_lines)]
pub fn discover_params(
    pe: &PeImage,
    text: &[u8],
    rdata: &[u8],
    upx0: &[u8],
    gm_magic: &[u8; 8],
) -> Result<RecoveredParams, Il2CppError> {
    let text_sec = pe
        .section_by_name(".text")
        .ok_or_else(|| Il2CppError::InvalidPe("missing .text section".into()))?;
    let rdata_sec = pe
        .section_by_name(".rdata")
        .ok_or_else(|| Il2CppError::InvalidPe("missing .rdata section".into()))?;
    let upx0_sec = pe
        .section_by_name(".upx0")
        .ok_or_else(|| Il2CppError::InvalidPe("missing .upx0 section".into()))?;

    let text_va = u64::from(text_sec.virtual_address);
    let rdata_va = u64::from(rdata_sec.virtual_address);
    let upx0_va = u64::from(upx0_sec.virtual_address);

    // -------------------------------------------------------------------------
    // Step 1: Locate s_GlobalMetadataHeader in .rdata & il2cpp_codegen_register
    // -------------------------------------------------------------------------
    let hdr_hits = find_all_subslice(rdata, gm_magic);
    if hdr_hits.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "s_GlobalMetadataHeader",
            detail: format!(
                "expected 1 occurrence of metadata magic in .rdata, found {}",
                hdr_hits.len()
            ),
        });
    }
    let meta_hdr_rdata_off = hdr_hits[0];
    let meta_hdr_rva = rdata_va + meta_hdr_rdata_off as u64;
    let hdr_bytes = rdata
        .get(meta_hdr_rdata_off..meta_hdr_rdata_off + 0x208)
        .ok_or(Il2CppError::OutOfBounds {
            offset: meta_hdr_rdata_off,
            len: 0x208,
            limit: rdata.len(),
        })?;

    let reg_globals = discover_codegen_register(text, text_va, meta_hdr_rva)?;
    debug!(
        ?reg_globals,
        "step 1: located il2cpp_codegen_register globals"
    );

    // -------------------------------------------------------------------------
    // Step 2: Locate MetadataCache::Initialize via filename strings in .rdata
    // -------------------------------------------------------------------------
    let gm_str_rva = find_unique_cstring_rva(rdata, rdata_va, b"global-metadata.dat\0")?;
    let sm_str_rva = find_unique_cstring_rva(rdata, rdata_va, b"startup-metadata.dat\0")?;
    let init_leas = find_rip_lea_refs(text, text_va, gm_str_rva);
    if init_leas.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "MetadataCache::Initialize",
            detail: format!(
                "expected 1 LEA xref to global-metadata.dat in .text, found {}",
                init_leas.len()
            ),
        });
    }
    let init_rva = init_leas[0];

    let mut global_slots = HashMap::new();
    global_slots.insert(reg_globals.codegen_mod_slot, PtrTag::CodeGenMod);
    global_slots.insert(reg_globals.meta_reg_slot, PtrTag::MetaReg);
    global_slots.insert(reg_globals.code_reg_slot, PtrTag::CodeReg);
    global_slots.insert(reg_globals.meta_hdr_slot, PtrTag::MetaHdr);

    let init_info = analyze_metadata_cache_init(
        text,
        text_va,
        init_rva,
        gm_str_rva,
        sm_str_rva,
        hdr_bytes,
        rdata,
        rdata_va,
        &mut global_slots,
    )?;
    debug!(
        header_skip = init_info.header_skip,
        typedefs_count = init_info.typedefs_count,
        methods_count = init_info.methods_count,
        images_count = init_info.images_count,
        gen_cls_count = init_info.gen_cls_count,
        gen_cls_off = init_info.gen_cls_off,
        "step 2: analyzed MetadataCache::Initialize"
    );

    let env = MicroEnv {
        hdr_bytes,
        rdata,
        rdata_va,
        global_slots,
    };

    // -------------------------------------------------------------------------
    // Step 3: Structurally discover types[], arrayTypes[], genericInsts[], methodPointers[]
    // -------------------------------------------------------------------------
    let arrays = discover_registration_arrays(
        pe,
        rdata,
        rdata_va,
        reg_globals.meta_reg_rva,
        reg_globals.codegen_mod_rva,
        init_info.methods_count,
    )?;
    debug!(?arrays, "step 3: discovered registration arrays");

    // 512 KiB runtime window around MetadataCache::Initialize inside .text
    let win_start = init_rva.saturating_sub(0x60000).max(text_va);
    let win_end = (init_rva + 0x40000).min(text_va + text.len() as u64);

    // -------------------------------------------------------------------------
    // Step 4: Locate GetStringFromIndex and recover str_off + QWORD-XOR cipher
    // -------------------------------------------------------------------------
    let str_info = discover_get_string(text, text_va, win_start, win_end, &env)?;
    debug!(
        rva = format_args!("0x{:x}", str_info.func_rva),
        str_off = format_args!("0x{:x}", str_info.str_off),
        step = format_args!("0x{:016x}", str_info.key_step),
        "step 4: recovered GetStringFromIndex"
    );

    // -------------------------------------------------------------------------
    // Step 5: Locate ParseImages (StartupMeta + GetStringFromIndex)
    // -------------------------------------------------------------------------
    let img_info = discover_parse_images(
        text,
        text_va,
        win_start,
        win_end,
        init_info.startup_meta_slot,
        str_info.func_rva,
        init_info.img_type_count_unmask,
        init_info.img_type_start_unmask,
        &env,
    )?;
    debug!(
        images_off = format_args!("0x{:x}", img_info.images_off),
        "step 5: recovered ParseImages"
    );

    // -------------------------------------------------------------------------
    // Step 6: Locate InitializeMethodMetadata (highest call-count MetaHdr func)
    // -------------------------------------------------------------------------
    let imm_info = discover_initialize_method_metadata(
        pe,
        text,
        text_va,
        rdata,
        rdata_va,
        win_start,
        win_end,
        reg_globals.meta_hdr_slot,
        reg_globals.code_reg_rva,
        &env,
    )?;
    debug!(
        imm_rva = format_args!("0x{:x}", imm_info.func_rva),
        get_method_info = format_args!("0x{:x}", imm_info.get_method_info_rva),
        class_from_type = format_args!("0x{:x}", imm_info.class_from_il2cpp_type_rva),
        typeinfo_rva = format_args!("0x{:x}", imm_info.typeinfo_table_rva),
        methodinfo_rva = format_args!("0x{:x}", imm_info.methodinfo_table_rva),
        strlit_rva = format_args!("0x{:x}", imm_info.string_literal_table_rva),
        "step 6: recovered InitializeMethodMetadata"
    );

    // -------------------------------------------------------------------------
    // Step 7: GetMethodInfoFromMethodDefinitionIndex -> GetTypeInfo & SetupMethods
    // -------------------------------------------------------------------------
    let gmi_info = analyze_get_method_info(
        text,
        text_va,
        upx0,
        upx0_va,
        imm_info.get_method_info_rva,
        reg_globals.meta_hdr_slot,
        &env,
    )?;
    debug!(
        methods_off = format_args!("0x{:x}", gmi_info.methods_off),
        methods_hdr_off = format_args!("0x{:x}", gmi_info.methods_hdr_off),
        get_type_info_upx = format_args!("0x{:x}", gmi_info.get_type_info_upx_rva),
        setup_methods = format_args!("0x{:x}", gmi_info.setup_methods_rva),
        "step 7: recovered GetMethodInfoFromMethodDefinitionIndex"
    );

    // -------------------------------------------------------------------------
    // Step 8: GetTypeInfoFromTypeDefIndex (.upx0) + td_namespace
    // -------------------------------------------------------------------------
    let td_info = analyze_get_type_info_upx(
        upx0,
        upx0_va,
        gmi_info.get_type_info_upx_rva,
        str_info.func_rva,
        imm_info.class_from_il2cpp_type_rva,
        &env,
    )?;
    let td_namespace =
        discover_td_namespace(text, text_va, win_start, win_end, str_info.func_rva, &env)?;
    debug!(
        typedefs_off = format_args!("0x{:x}", td_info.typedefs_off),
        td_size_idx_off = format_args!("0x{:x}", td_info.td_size_idx_off),
        td_size_tbl_off = format_args!("0x{:x}", td_info.td_size_tbl_off),
        "step 8: recovered GetTypeInfoFromTypeDefIndex (.upx0)"
    );

    // -------------------------------------------------------------------------
    // Step 9: SetupMethods + GetMethodName + GetMethodReturnType
    // -------------------------------------------------------------------------
    let sm_info = analyze_setup_methods(text, text_va, gmi_info.setup_methods_rva, &env)?;
    let method_name_idx = discover_method_name_formula(
        text,
        text_va,
        win_start,
        win_end,
        gmi_info.methods_hdr_off,
        str_info.func_rva,
        &env,
    )?;
    let method_ret_type = discover_method_ret_type_formula(
        text,
        text_va,
        win_start,
        win_end,
        gmi_info.methods_hdr_off,
        arrays.types_disp,
        &env,
    )?;
    debug!("step 9: recovered SetupMethods, GetMethodName, GetMethodReturnType");

    // -------------------------------------------------------------------------
    // Step 10: SetupFields (test r32, 0x1000000 anchor)
    // -------------------------------------------------------------------------
    let sf_info =
        discover_setup_fields(text, text_va, win_start, win_end, str_info.func_rva, &env)?;
    debug!(
        fields_off = format_args!("0x{:x}", sf_info.fields_off),
        field_offs_off = format_args!("0x{:x}", sf_info.field_offs_off),
        r12_step = format_args!("0x{:x}", sf_info.r12_step),
        "step 10: recovered SetupFields"
    );

    // -------------------------------------------------------------------------
    // Step 11: GetParameters
    // -------------------------------------------------------------------------
    let gp_info = discover_get_parameters(
        text,
        text_va,
        win_start,
        win_end,
        gmi_info.methods_hdr_off,
        arrays.types_disp,
        str_info.func_rva,
        &env,
    )?;
    debug!(
        params_off = format_args!("0x{:x}", gp_info.params_off),
        "step 11: recovered GetParameters"
    );

    // -------------------------------------------------------------------------
    // Step 12: FieldDefaultValues, GenericParameter, GenericContainer, Interfaces
    // -------------------------------------------------------------------------
    let fdv_info = discover_field_default_values(text, text_va, win_start, win_end, &env)?;
    debug!(
        fld_def_off = format_args!("0x{:x}", fdv_info.fld_def_off),
        fld_def_count = fdv_info.fld_def_count,
        def_data_off = format_args!("0x{:x}", fdv_info.def_data_off),
        "step 12a: recovered FieldDefaultValues"
    );

    let gparam_info =
        discover_generic_parameter(text, text_va, win_start, win_end, str_info.func_rva, &env)?;
    debug!(
        gparam_off = format_args!("0x{:x}", gparam_info.gparam_off),
        "step 12b: recovered GetGenericParameter"
    );

    let gcont_info = discover_generic_container(
        text,
        text_va,
        win_start,
        win_end,
        gmi_info.get_type_info_wrapper_rva,
        imm_info.get_method_info_rva,
        gparam_info.gparam_hdr_off,
        &env,
    )?;
    debug!(
        gcont_off = format_args!("0x{:x}", gcont_info.gcont_off),
        "step 12c: recovered GetGenericContainer"
    );

    let ifaces_info = discover_setup_interfaces(
        text,
        text_va,
        win_start,
        win_end,
        imm_info.class_from_il2cpp_type_rva,
        &env,
    );

    Ok(RecoveredParams {
        header_skip: init_info.header_skip,
        types_rva: arrays.types_rva,
        array_types_rva: arrays.array_types_rva,
        generic_insts_rva: arrays.generic_insts_rva,
        method_pointers_rva: arrays.method_pointers_rva,
        typeinfo_table_rva: imm_info.typeinfo_table_rva,
        methodinfo_table_rva: imm_info.methodinfo_table_rva,
        string_literal_table_rva: imm_info.string_literal_table_rva,
        str_off: str_info.str_off,
        typedefs_off: td_info.typedefs_off,
        typedefs_count: init_info.typedefs_count,
        methods_off: gmi_info.methods_off,
        methods_count: init_info.methods_count,
        fields_off: sf_info.fields_off,
        params_off: gp_info.params_off,
        ifaces_off: ifaces_info.as_ref().map(|x| x.ifaces_off),
        gcont_off: gcont_info.gcont_off,
        gparam_off: gparam_info.gparam_off,
        td_size_idx_off: td_info.td_size_idx_off,
        td_size_tbl_off: td_info.td_size_tbl_off,
        field_offs_off: sf_info.field_offs_off,
        fld_def_off: fdv_info.fld_def_off,
        fld_def_count: fdv_info.fld_def_count,
        def_data_off: fdv_info.def_data_off,
        images_off: img_info.images_off,
        images_count: init_info.images_count,
        gen_cls_off: init_info.gen_cls_off,
        gen_cls_count: init_info.gen_cls_count,
        usage_lists_off: imm_info.usage_lists_off,
        usage_pairs_off: imm_info.usage_pairs_off,
        str_lit_idx_off: imm_info.str_lit_idx_off,
        str_lit_data_off: imm_info.str_lit_data_off,
        str_key_init: str_info.key_init,
        str_key_step: str_info.key_step,
        img_key: img_info.key,
        img_name_idx: img_info.name_idx,
        img_type_count: img_info.type_count,
        img_type_start: img_info.type_start,
        td_elem_type: td_info.elem_type,
        td_parent: td_info.parent,
        td_method_start: sm_info.td_method_start,
        td_declaring_type: td_info.declaring_type,
        td_flags: td_info.flags,
        td_field_start: sf_info.td_field_start,
        td_namespace,
        td_name: td_info.name,
        td_field_count: sf_info.td_field_count,
        td_method_count: td_info.method_count,
        td_ifaces_start: ifaces_info.as_ref().map(|x| x.td_ifaces_start.clone()),
        td_gcont_idx: td_info.gcont_idx,
        td_ifaces_count: ifaces_info.map(|x| x.td_ifaces_count),
        field_r12_init: sf_info.r12_init,
        field_r12_step: sf_info.r12_step,
        field_type_idx: sf_info.field_type_idx,
        field_name_idx: sf_info.field_name_idx,
        method_key: gmi_info.method_key,
        method_name_idx,
        method_param_start: gp_info.method_param_start,
        method_ret_type,
        method_flags: sm_info.method_flags,
        method_gcont_idx: sm_info.method_gcont_idx,
        method_param_cnt: sm_info.method_param_cnt,
        param_key: gp_info.param_key,
        param_type_idx: gp_info.param_type_idx,
        param_name_idx: gp_info.param_name_idx,
        gcont_key: gcont_info.key,
        gcont_type_argc: gcont_info.type_argc,
        gcont_gp_start: gcont_info.gp_start,
        gparam_key: gparam_info.key,
        gparam_name_idx: gparam_info.name_idx,
        usage_list_key: imm_info.usage_list_key,
        usage_list_entry: imm_info.usage_list_entry,
        usage_pair_key: imm_info.usage_pair_key,
        usage_pair_dest: imm_info.usage_pair_dest,
        usage_pair_enc: imm_info.usage_pair_enc,
        str_lit_off_k0: imm_info.str_lit_off_k0,
        str_lit_off_k1: imm_info.str_lit_off_k1,
        str_lit_data_add: imm_info.str_lit_data_add,
        str_lit_key_init: imm_info.str_lit_key_init,
        str_lit_key_step: imm_info.str_lit_key_step,
    })
}

// =============================================================================
// Low-level scanning & decoding helpers
// =============================================================================

fn find_all_subslice(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return Vec::new();
    }
    let first = needle[0];
    let limit = haystack.len() - needle.len() + 1;
    let mut hits = Vec::new();
    let mut i = 0;
    while i < limit {
        let Some(rel) = haystack[i..limit].iter().position(|&b| b == first) else {
            break;
        };
        let pos = i + rel;
        if &haystack[pos..pos + needle.len()] == needle {
            hits.push(pos);
        }
        i = pos + 1;
    }
    hits
}

fn find_unique_cstring_rva(rdata: &[u8], rdata_va: u64, needle: &[u8]) -> Result<u64, Il2CppError> {
    let hits = find_all_subslice(rdata, needle);
    if hits.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "cstring",
            detail: format!(
                "expected 1 occurrence of {:?} in .rdata, found {}",
                String::from_utf8_lossy(needle),
                hits.len()
            ),
        });
    }
    Ok(rdata_va + hits[0] as u64)
}

fn find_rip_lea_refs(sec: &[u8], sec_va: u64, target_rva: u64) -> Vec<u64> {
    let mut hits = Vec::new();
    if sec.len() < 7 {
        return hits;
    }
    let end = sec.len() - 7;
    let mut i = 0;
    while i <= end {
        let b0 = sec[i];
        if (b0 == 0x48 || b0 == 0x4c) && sec[i + 1] == 0x8d && (sec[i + 2] & 0xc7) == 0x05 {
            let disp = i32::from_le_bytes([sec[i + 3], sec[i + 4], sec[i + 5], sec[i + 6]]);
            let tgt = (sec_va + i as u64 + 7).wrapping_add(i64::from(disp) as u64);
            if tgt == target_rva {
                hits.push(sec_va + i as u64);
            }
        }
        i += 1;
    }
    hits
}

fn find_rip_mov_refs(sec: &[u8], sec_va: u64, target_rva: u64) -> Vec<u64> {
    let mut hits = Vec::new();
    if sec.len() < 7 {
        return hits;
    }
    let end = sec.len() - 7;
    let mut i = 0;
    while i <= end {
        let b0 = sec[i];
        if (b0 == 0x48 || b0 == 0x4c)
            && (sec[i + 1] == 0x8b || sec[i + 1] == 0x03)
            && (sec[i + 2] & 0xc7) == 0x05
        {
            let disp = i32::from_le_bytes([sec[i + 3], sec[i + 4], sec[i + 5], sec[i + 6]]);
            let tgt = (sec_va + i as u64 + 7).wrapping_add(i64::from(disp) as u64);
            if tgt == target_rva {
                hits.push(sec_va + i as u64);
            }
        }
        i += 1;
    }
    hits
}

fn find_direct_calls_to(
    sec: &[u8],
    sec_va: u64,
    win_start: u64,
    win_end: u64,
    target: u64,
) -> Vec<u64> {
    let mut hits = Vec::new();
    let s_off = win_start.saturating_sub(sec_va) as usize;
    let e_off = (win_end.saturating_sub(sec_va) as usize).min(sec.len());
    if e_off < s_off + 5 {
        return hits;
    }
    for i in s_off..=(e_off - 5) {
        if sec[i] == 0xe8 || sec[i] == 0xe9 {
            let rel = i32::from_le_bytes([sec[i + 1], sec[i + 2], sec[i + 3], sec[i + 4]]);
            let tgt = (sec_va + i as u64 + 5).wrapping_add(i64::from(rel) as u64);
            if tgt == target {
                hits.push(sec_va + i as u64);
            }
        }
    }
    hits
}

fn decode_rva_slice(sec: &[u8], sec_va: u64, rva: u64, len: usize) -> Vec<Instruction> {
    let Some(off) = rva
        .checked_sub(sec_va)
        .and_then(|d| usize::try_from(d).ok())
    else {
        return Vec::new();
    };
    if off >= sec.len() {
        return Vec::new();
    }
    let end = (off + len).min(sec.len());
    let mut dec = Decoder::with_ip(64, &sec[off..end], rva, DecoderOptions::NONE);
    let mut out = Vec::new();
    while dec.can_decode() {
        let ins = dec.decode();
        if !ins.is_invalid() {
            out.push(ins);
        }
    }
    out
}

fn is_imm_eq(ins: &Instruction, op_idx: u32, val: u64) -> bool {
    matches!(
        ins.op_kind(op_idx),
        OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate64
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
            | OpKind::Immediate8to64
            | OpKind::Immediate32to64
    ) && ins.immediate(op_idx) == val
}

fn find_func_start_backward(sec: &[u8], sec_va: u64, rva: u64, max_back: usize) -> u64 {
    let off = (rva - sec_va) as usize;
    let lo = off.saturating_sub(max_back);
    // Look backwards for `0xCC` (int3 padding) followed by non-CC, aligned to 16 bytes
    for p in (lo..off).rev() {
        if sec[p] == 0xcc && p + 1 < off && sec[p + 1] != 0xcc {
            let cand = sec_va + (p + 1) as u64;
            if cand % 16 == 0 {
                return cand;
            }
        }
    }
    // Fallback: look for `c3` (ret) followed by nop/padding up to 16-byte alignment
    for p in (lo..off).rev() {
        if sec[p] == 0xc3 {
            let next_aligned = ((sec_va + p as u64 + 1) + 15) & !15;
            if next_aligned <= rva {
                return next_aligned;
            }
        }
    }
    rva
}

// =============================================================================
// Step 1: il2cpp_codegen_register
// =============================================================================

#[derive(Debug, Clone, Copy)]
struct CodeGenRegisterGlobals {
    codegen_mod_rva: u64,
    codegen_mod_slot: u64,
    meta_reg_rva: u64,
    meta_reg_slot: u64,
    code_reg_rva: u64,
    code_reg_slot: u64,
    meta_hdr_slot: u64,
}

fn discover_codegen_register(
    text: &[u8],
    text_va: u64,
    meta_hdr_rva: u64,
) -> Result<CodeGenRegisterGlobals, Il2CppError> {
    let leas = find_rip_lea_refs(text, text_va, meta_hdr_rva);
    if leas.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "il2cpp_codegen_register",
            detail: format!(
                "expected 1 LEA xref to s_GlobalMetadataHeader (0x{meta_hdr_rva:x}) in .text, found {}",
                leas.len()
            ),
        });
    }
    let lea_rva = leas[0];
    let func_start = find_func_start_backward(text, text_va, lea_rva, 0x80);
    let insns = decode_rva_slice(
        text,
        text_va,
        func_start,
        ((lea_rva - func_start) as usize) + 0x30,
    );

    let mut pairs: Vec<(u64, u64)> = Vec::new();
    let mut i = 0;
    while i + 1 < insns.len() {
        let a = &insns[i];
        let b = &insns[i + 1];
        if a.mnemonic() == Mnemonic::Lea
            && a.is_ip_rel_memory_operand()
            && b.mnemonic() == Mnemonic::Mov
            && b.op_kind(0) == OpKind::Memory
            && b.is_ip_rel_memory_operand()
        {
            pairs.push((a.ip_rel_memory_address(), b.ip_rel_memory_address()));
            if a.ip_rel_memory_address() == meta_hdr_rva {
                break;
            }
            i += 2;
        } else {
            i += 1;
        }
    }

    if pairs.len() < 5 || pairs[pairs.len() - 1].0 != meta_hdr_rva {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "il2cpp_codegen_register",
            detail: format!(
                "expected 5 (LEA, MOV) pairs ending at s_GlobalMetadataHeader, found {}",
                pairs.len()
            ),
        });
    }
    let base = pairs.len() - 5;
    Ok(CodeGenRegisterGlobals {
        codegen_mod_rva: pairs[base].0,
        codegen_mod_slot: pairs[base].1,
        meta_reg_rva: pairs[base + 1].0,
        meta_reg_slot: pairs[base + 1].1,
        code_reg_rva: pairs[base + 2].0,
        code_reg_slot: pairs[base + 2].1,
        meta_hdr_slot: pairs[base + 4].1,
    })
}

// =============================================================================
// Step 2: MetadataCache::Initialize
// =============================================================================

struct MetadataCacheInitInfo {
    header_skip: usize,
    startup_meta_slot: u64,
    typedefs_count: usize,
    methods_count: usize,
    images_count: usize,
    img_type_count_unmask: u32,
    img_type_start_unmask: u32,
    gen_cls_count: usize,
    gen_cls_off: usize,
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn analyze_metadata_cache_init(
    text: &[u8],
    text_va: u64,
    init_rva: u64,
    gm_str_rva: u64,
    sm_str_rva: u64,
    hdr_bytes: &[u8],
    rdata: &[u8],
    rdata_va: u64,
    global_slots: &mut HashMap<u64, PtrTag>,
) -> Result<MetadataCacheInitInfo, Il2CppError> {
    let insns = decode_rva_slice(text, text_va, init_rva, 0x650);
    let mut vm = MicroVm::new();

    let mut pending_load: Option<PtrTag> = None;
    let mut header_skip: Option<usize> = None;
    let mut global_meta_slot: Option<u64> = None;
    let mut startup_meta_slot: Option<u64> = None;
    let mut typedefs_count: Option<usize> = None;
    let mut methods_count: Option<usize> = None;
    let mut images_count: Option<usize> = None;
    let mut in_img_init_loop = false;
    let mut img_type_count_unmask: Option<u32> = None;
    let mut img_type_start_unmask: Option<u32> = None;
    let mut saw_assemblies_58 = false;
    let mut gen_cls_count: Option<usize> = None;
    let mut gen_cls_off: Option<usize> = None;

    for ins in &insns {
        // Track LoadMetadataFile calls for global-metadata.dat & startup-metadata.dat
        if ins.mnemonic() == Mnemonic::Lea && ins.is_ip_rel_memory_operand() {
            let tgt = ins.ip_rel_memory_address();
            if tgt == gm_str_rva {
                pending_load = Some(PtrTag::GlobalMeta);
            } else if tgt == sm_str_rva {
                pending_load = Some(PtrTag::StartupMeta);
            }
        }
        if ins.mnemonic() == Mnemonic::Call {
            if let Some(tag) = pending_load.take() {
                vm.set_reg(Register::RAX, SymVal::ptr(tag, 0));
            }
            continue;
        }

        // Capture stores to .data slots for s_GlobalMetadata / s_StartupMetadata
        if ins.mnemonic() == Mnemonic::Mov
            && ins.op_kind(0) == OpKind::Memory
            && ins.is_ip_rel_memory_operand()
            && ins.op_kind(1) == OpKind::Register
        {
            let slot = ins.ip_rel_memory_address();
            let src = vm.get_reg(ins.op_register(1)).clone();
            if src.origin == SymOrigin::Ptr(PtrTag::GlobalMeta) && global_meta_slot.is_none() {
                header_skip = usize::try_from(src.ptr_disp).ok();
                global_meta_slot = Some(slot);
                global_slots.insert(slot, PtrTag::GlobalMeta);
            } else if src.origin == SymOrigin::Ptr(PtrTag::StartupMeta)
                && startup_meta_slot.is_none()
            {
                startup_meta_slot = Some(slot);
                global_slots.insert(slot, PtrTag::StartupMeta);
            }
        }

        // Check compiler magic division multipliers BEFORE executing Mul!
        if ins.mnemonic() == Mnemonic::Mul && ins.op_kind(0) == OpKind::Register {
            let mult = vm.read_reg_sized(ins.op_register(0)).concrete;
            let num = vm.regs[0].concrete as u32;
            match mult {
                0xea0e_a0ea_0ea0_ea0f => {
                    typedefs_count = Some((num / 70) as usize);
                }
                0x4ec4_ec4e_c4ec_4ec5 => {
                    methods_count = Some((num / 26) as usize);
                }
                0xcccc_cccc_cccc_cccd => {
                    images_count = Some((num / 40) as usize);
                    in_img_init_loop = true;
                }
                _ => {}
            }
        }

        // Capture Il2CppImage init masks inside the 0x48-stride loop after div-40!
        if in_img_init_loop {
            if ins.mnemonic() == Mnemonic::Imul && ins.op_count() == 3 && ins.immediate(2) == 0x58 {
                in_img_init_loop = false;
                saw_assemblies_58 = true;
            } else if ins.mnemonic() == Mnemonic::Mov && ins.op_kind(0) == OpKind::Memory {
                let disp = ins.memory_displacement64();
                let rhs = match ins.op_kind(1) {
                    OpKind::Register => Some(vm.read_reg_sized(ins.op_register(1)).concrete),
                    OpKind::Immediate32 | OpKind::Immediate32to64 | OpKind::Immediate64 => {
                        Some(ins.immediate(1))
                    }
                    _ => None,
                };
                if let Some(v) = rhs {
                    if disp == 0 && v != 0 && img_type_count_unmask.is_none() {
                        img_type_count_unmask = Some(v as u32);
                    } else if disp == 8 && v != 0 && img_type_start_unmask.is_none() {
                        img_type_start_unmask = Some(v as u32);
                    }
                }
            }
        }

        // After assemblies (`imul *, *, 0x58`), capture genericClasses count (`sar 3` + `xor`) and offset (`add [StartupMeta]`)
        let env = MicroEnv {
            hdr_bytes,
            rdata,
            rdata_va,
            global_slots: global_slots.clone(),
        };
        vm.step(ins, &env);

        if saw_assemblies_58 {
            // `gen_cls_count`: MetaHdr-derived value right after `Xor` following `Sar _, 3`
            if ins.mnemonic() == Mnemonic::Xor
                && ins.op_kind(0) == OpKind::Register
                && gen_cls_count.is_none()
            {
                let v = vm.get_reg(ins.op_register(0));
                if v.origin == SymOrigin::Const && v.hdr_off.is_some() && v.concrete > 10_000 {
                    gen_cls_count = Some((v.concrete as u32) as usize);
                }
            }
            // `gen_cls_off`: `Add reg, [StartupMeta]` produces `PtrTag::Table(off)`
            if ins.mnemonic() == Mnemonic::Add
                && ins.op_kind(0) == OpKind::Register
                && gen_cls_count.is_some()
                && gen_cls_off.is_none()
            {
                let v = vm.get_reg(ins.op_register(0));
                if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                    && v.hdr_off.is_some()
                {
                    gen_cls_off = Some(off);
                }
            }
        }
    }

    Ok(MetadataCacheInitInfo {
        header_skip: header_skip.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "header_skip",
            detail: "failed to recover global-metadata header skip in MetadataCache::Initialize"
                .into(),
        })?,
        startup_meta_slot: startup_meta_slot.ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "s_StartupMetadata",
            detail: "failed to locate s_StartupMetadata slot in MetadataCache::Initialize".into(),
        })?,
        typedefs_count: typedefs_count.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "typedefs_count",
            detail: "failed to recover typedefs_count via div-70 multiplier".into(),
        })?,
        methods_count: methods_count.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "methods_count",
            detail: "failed to recover methods_count via div-26 multiplier".into(),
        })?,
        images_count: images_count.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "images_count",
            detail: "failed to recover images_count via div-40 multiplier".into(),
        })?,
        img_type_count_unmask: img_type_count_unmask.ok_or_else(|| {
            Il2CppError::MicroEvalFailed {
                target: "img_type_count_unmask",
                detail: "failed to recover Il2CppImage+0x0 unmask constant".into(),
            }
        })?,
        img_type_start_unmask: img_type_start_unmask.ok_or_else(|| {
            Il2CppError::MicroEvalFailed {
                target: "img_type_start_unmask",
                detail: "failed to recover Il2CppImage+0x8 unmask constant".into(),
            }
        })?,
        gen_cls_count: gen_cls_count.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "gen_cls_count",
            detail: "failed to recover genericClasses count in MetadataCache::Initialize".into(),
        })?,
        gen_cls_off: gen_cls_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "gen_cls_off",
            detail: "failed to recover genericClasses offset in MetadataCache::Initialize".into(),
        })?,
    })
}

// =============================================================================
// Step 3: Structural discovery of types[], arrayTypes[], genericInsts[], methodPointers[]
// =============================================================================

#[derive(Debug, Clone, Copy)]
struct RegistrationArrays {
    types_rva: u64,
    types_disp: u64,
    array_types_rva: u64,
    generic_insts_rva: u64,
    method_pointers_rva: u64,
}

fn discover_registration_arrays(
    pe: &PeImage,
    rdata: &[u8],
    rdata_va: u64,
    meta_reg_rva: u64,
    codegen_mod_rva: u64,
    methods_count: usize,
) -> Result<RegistrationArrays, Il2CppError> {
    let img_base = pe.image_base();
    let rdata_end = rdata_va + rdata.len() as u64;
    let mr_off = (meta_reg_rva - rdata_va) as usize;

    // 1. types[]: unique .rdata pointer in MetaReg whose first 32 x 8B records have
    //    1 <= ty <= 0x21 && (bits & 0x3f) == 0
    let mut types_candidates = Vec::new();
    for disp in (0..0xc0usize).step_by(8) {
        let Ok(va) = read_u64_le(rdata, mr_off + disp) else {
            break;
        };
        let Some(rva) = pe.va_to_rva(va) else {
            continue;
        };
        if rva < rdata_va || rva + 32 * 8 > rdata_end {
            continue;
        }
        let to = (rva - rdata_va) as usize;
        let mut valid = 0;
        for k in 0..32 {
            let ty = rdata[to + k * 8 + 6];
            let bits = rdata[to + k * 8 + 7];
            if (1..=0x21).contains(&ty) && bits.trailing_zeros() >= 6 {
                valid += 1;
            }
        }
        if valid == 32 {
            types_candidates.push((rva, disp as u64));
        }
    }
    if types_candidates.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "MetadataRegistration::types",
            detail: format!(
                "expected 1 types[] candidate, found {}",
                types_candidates.len()
            ),
        });
    }
    let (types_rva, types_disp) = types_candidates[0];
    let types_va = img_base + types_rva;
    // Upper bound for valid pointers inside types[] (conservatively up to end of .rdata)
    let types_va_end = img_base + rdata_end;

    // 2. arrayTypes[]: unique .rdata pointer of 32-byte records starting with VA inside types[]
    //    (8-byte aligned) + small rank (1..=32) at +8
    let mut array_candidates = Vec::new();
    for disp in (0..0xc0usize).step_by(8) {
        let Ok(va) = read_u64_le(rdata, mr_off + disp) else {
            break;
        };
        let Some(rva) = pe.va_to_rva(va) else {
            continue;
        };
        if rva == types_rva || rva < rdata_va || rva + 16 * 32 > rdata_end {
            continue;
        }
        let to = (rva - rdata_va) as usize;
        let mut valid = 0;
        for k in 0..16 {
            let Ok(etype_va) = read_u64_le(rdata, to + k * 32) else {
                break;
            };
            let rank = rdata[to + k * 32 + 8];
            if etype_va >= types_va
                && etype_va < types_va_end
                && (etype_va - types_va) % 8 == 0
                && (1..=32).contains(&rank)
            {
                valid += 1;
            }
        }
        if valid == 16 {
            array_candidates.push(rva);
        }
    }
    if array_candidates.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "MetadataRegistration::arrayTypes",
            detail: format!(
                "expected 1 arrayTypes[] candidate, found {}",
                array_candidates.len()
            ),
        });
    }
    let array_types_rva = array_candidates[0];

    // 3. genericInsts[]: unique .rdata pointer of 16-byte `(argc in 1..=32, argv_va)` records
    //    where argv[0..argc] (in .data or .rdata) are VAs inside types[]
    let mut reader = pe.open_reader()?;
    let mut gi_candidates = Vec::new();
    for disp in (0..0xc0usize).step_by(8) {
        let Ok(va) = read_u64_le(rdata, mr_off + disp) else {
            break;
        };
        let Some(rva) = pe.va_to_rva(va) else {
            continue;
        };
        if rva == types_rva || rva == array_types_rva || rva < rdata_va || rva + 16 * 16 > rdata_end
        {
            continue;
        }
        let to = (rva - rdata_va) as usize;
        let mut valid = 0;
        for k in 0..16 {
            let Ok(argc) = read_u64_le(rdata, to + k * 16) else {
                break;
            };
            let Ok(argv_va) = read_u64_le(rdata, to + k * 16 + 8) else {
                break;
            };
            if !(1..=32).contains(&argc) {
                continue;
            }
            let Some(argv_rva) = pe.va_to_rva(argv_va) else {
                continue;
            };
            let Ok(argv_bytes) = reader.read_rva_clamped(argv_rva, (argc as usize) * 8) else {
                continue;
            };
            if argv_bytes.len() < (argc as usize) * 8 {
                continue;
            }
            let mut all_ok = true;
            for j in 0..(argc as usize) {
                let Ok(tva) = read_u64_le(&argv_bytes, j * 8) else {
                    all_ok = false;
                    break;
                };
                if tva < types_va || tva >= types_va_end || (tva - types_va) % 8 != 0 {
                    all_ok = false;
                    break;
                }
            }
            if all_ok {
                valid += 1;
            }
        }
        if valid == 16 {
            gi_candidates.push(rva);
        }
    }
    if gi_candidates.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "MetadataRegistration::genericInsts",
            detail: format!(
                "expected 1 genericInsts[] candidate, found {}",
                gi_candidates.len()
            ),
        });
    }
    let generic_insts_rva = gi_candidates[0];

    // 4. methodPointers[] inside s_CodeGenModule: unique .rdata pointer with exact contiguous
    //    run of (0 or executable VA) == methods_count
    let exec_ranges: Vec<(u64, u64)> = pe
        .sections()
        .iter()
        .filter(|s| s.is_executable())
        .map(|s| {
            (
                img_base + u64::from(s.virtual_address),
                img_base + s.virtual_end(),
            )
        })
        .collect();
    let is_code_or_null =
        |q: u64| -> bool { q == 0 || exec_ranges.iter().any(|&(lo, hi)| q >= lo && q < hi) };

    let cgm_off = (codegen_mod_rva - rdata_va) as usize;
    let mut mp_candidates = Vec::new();
    for disp in (0..0x90usize).step_by(8) {
        let Ok(va) = read_u64_le(rdata, cgm_off + disp) else {
            break;
        };
        let Some(rva) = pe.va_to_rva(va) else {
            continue;
        };
        if rva < rdata_va || rva >= rdata_end {
            continue;
        }
        let to = (rva - rdata_va) as usize;
        if to + methods_count * 8 > rdata.len() {
            continue;
        }
        let mut cnt = 0usize;
        while to + (cnt + 1) * 8 <= rdata.len() && cnt <= methods_count + 1 {
            let Ok(q) = read_u64_le(rdata, to + cnt * 8) else {
                break;
            };
            if is_code_or_null(q) {
                cnt += 1;
            } else {
                break;
            }
        }
        if cnt == methods_count {
            mp_candidates.push(rva);
        }
    }
    if mp_candidates.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "CodeGenModule::methodPointers",
            detail: format!(
                "expected 1 methodPointers[] of exact len {methods_count}, found {}",
                mp_candidates.len()
            ),
        });
    }

    Ok(RegistrationArrays {
        types_rva,
        types_disp,
        array_types_rva,
        generic_insts_rva,
        method_pointers_rva: mp_candidates[0],
    })
}

// =============================================================================
// Step 4: GetStringFromIndex
// =============================================================================

struct GetStringInfo {
    func_rva: u64,
    str_off: usize,
    key_init: AluProgram,
    key_step: u64,
}

fn discover_get_string(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    env: &MicroEnv<'_>,
) -> Result<GetStringInfo, Il2CppError> {
    let s_off = (win_start - text_va) as usize;
    let e_off = (win_end - text_va) as usize;
    let win = &text[s_off..e_off];

    // Unique signature: `c1 e8..ef 17` (`shr r32, 0x17`) within 0x40 bytes of `c1 e8..ef 19` (`shr r32, 0x19`)
    let mut hits = Vec::new();
    for i in 2..win.len() {
        if win[i] == 0x17 && win[i - 2] == 0xc1 && (win[i - 1] & 0xf8) == 0xe8 {
            let lo = i.saturating_sub(0x40);
            let hi = (i + 0x40).min(win.len());
            let mut has_19 = false;
            for j in (lo + 2)..hi {
                if win[j] == 0x19 && win[j - 2] == 0xc1 && (win[j - 1] & 0xf8) == 0xe8 {
                    has_19 = true;
                    break;
                }
            }
            if has_19 {
                hits.push(win_start + (i - 2) as u64);
            }
        }
    }
    if hits.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "GetStringFromIndex",
            detail: format!(
                "expected 1 (shr 23 + shr 25) hit in runtime window, found {}",
                hits.len()
            ),
        });
    }
    let anchor_rva = hits[0];
    let func_rva = find_func_start_backward(text, text_va, anchor_rva, 0x300);

    // Search forward up to 0x1400 bytes for `0x007f_ffff` (bit-packed offset mask)
    let tail_insns = decode_rva_slice(text, text_va, anchor_rva, 0x1400);
    let mask_idx = tail_insns
        .iter()
        .position(|ins| {
            ins.mnemonic() == Mnemonic::Mov
                && ins.op_kind(1) == OpKind::Immediate32
                && ins.immediate32() == 0x007f_ffff
        })
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "GetStringFromIndex",
            detail: "failed to locate 0x7fffff offset mask inside GetStringFromIndex".into(),
        })?;

    // Find the `and reg, idx_reg` right after `cmovs`
    let and_pos = tail_insns[mask_idx..(mask_idx + 10).min(tail_insns.len())]
        .iter()
        .position(|ins| ins.mnemonic() == Mnemonic::And && ins.op_kind(0) == OpKind::Register)
        .map(|p| mask_idx + p)
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "GetStringFromIndex",
            detail: "failed to locate `and offset_reg, idx_reg`".into(),
        })?;
    let offset_reg = tail_insns[and_pos].op_register(0);

    let mut vm = MicroVm::new();
    vm.set_reg(offset_reg, SymVal::input(0));

    let mut str_off: Option<usize> = None;
    let mut key_init: Option<AluProgram> = None;
    let mut key_step: Option<u64> = None;

    for ins in &tail_insns[(and_pos + 1)..(and_pos + 90).min(tail_insns.len())] {
        vm.step(ins, env);

        // str_off comes from `[MetaHdr + off]` added to `GlobalMeta`
        if str_off.is_none() && ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
            let v = vm.get_reg(ins.op_register(0));
            if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                && v.hdr_off.is_some()
            {
                str_off = Some(off);
            }
        }

        // Scalar QWORD-XOR loop: `xor r64, key_reg` followed shortly by `add key_reg, step_reg`
        if ins.mnemonic() == Mnemonic::Xor
            && ins.op_kind(0) == OpKind::Register
            && ins.op_kind(1) == OpKind::Register
        {
            let rhs = vm.get_reg(ins.op_register(1));
            if rhs.origin == SymOrigin::Input && rhs.ops.len() >= 2 && key_init.is_none() {
                key_init = Some(rhs.to_program());
            }
        }
        if ins.mnemonic() == Mnemonic::Add
            && ins.op_kind(0) == OpKind::Register
            && ins.op_kind(1) == OpKind::Register
            && key_init.is_some()
            && key_step.is_none()
        {
            let lhs = vm.get_reg(ins.op_register(0));
            let rhs = vm.get_reg(ins.op_register(1));
            if lhs.origin == SymOrigin::Input
                && rhs.origin == SymOrigin::Const
                && rhs.concrete > 0x1_0000_0000
            {
                key_step = Some(rhs.concrete);
                break;
            }
        }
    }

    Ok(GetStringInfo {
        func_rva,
        str_off: str_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "GetStringFromIndex::str_off",
            detail: "failed to recover strings table offset".into(),
        })?,
        key_init: key_init.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "GetStringFromIndex::key_init",
            detail: "failed to recover initial QWORD-XOR key formula".into(),
        })?,
        key_step: key_step.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "GetStringFromIndex::key_step",
            detail: "failed to recover QWORD-XOR key step".into(),
        })?,
    })
}

// =============================================================================
// Step 5: ParseImages
// =============================================================================

struct ParseImagesInfo {
    images_off: usize,
    key: AluProgram,
    name_idx: AluProgram,
    type_count: AluProgram,
    type_start: AluProgram,
}

#[allow(clippy::too_many_arguments)]
fn discover_parse_images(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    startup_meta_slot: u64,
    get_string_rva: u64,
    img_type_count_unmask: u32,
    img_type_start_unmask: u32,
    env: &MicroEnv<'_>,
) -> Result<ParseImagesInfo, Il2CppError> {
    let sm_refs = find_rip_mov_refs(
        &text[(win_start - text_va) as usize..(win_end - text_va) as usize],
        win_start,
        startup_meta_slot,
    );
    let str_calls = find_direct_calls_to(text, text_va, win_start, win_end, get_string_rva);

    // Find unique StartupMeta load followed within 0x120 bytes by a call to GetStringFromIndex
    let mut hits = Vec::new();
    for &sm_rva in &sm_refs {
        if let Some(&call_rva) = str_calls
            .iter()
            .find(|&&c| c > sm_rva && c - sm_rva < 0x120)
        {
            hits.push((sm_rva, call_rva));
        }
    }
    if hits.len() != 1 {
        return Err(Il2CppError::AnchorNotFound {
            anchor: "ParseImages",
            detail: format!(
                "expected 1 StartupMeta->GetStringFromIndex site, found {}",
                hits.len()
            ),
        });
    }
    let (sm_rva, call_rva) = hits[0];
    let insns = decode_rva_slice(text, text_va, sm_rva, 0x360);

    // Phase 1: recover `images_off`, `xmm7` mask, `img_key`, and `img_name_idx` up to `call GetStringFromIndex`
    let mut vm = MicroVm::new();
    let mut images_off: Option<usize> = None;
    let mut key_reg_idx: Option<usize> = None;
    let mut loop_started = false;
    let mut name_idx_prog: Option<AluProgram> = None;

    for ins in &insns {
        if ins.ip() == call_rva {
            let ecx = vm.get_reg(Register::RCX);
            if matches!(ecx.origin, SymOrigin::MemLoad { offset: 0xc, .. }) {
                name_idx_prog = Some(ecx.to_program());
            }
            break;
        }
        // Loop starts at `imul reg, idx_reg, imm` after `images_off` is computed
        if images_off.is_some()
            && !loop_started
            && ins.mnemonic() == Mnemonic::Imul
            && ins.op_count() == 3
            && ins.op_kind(1) == OpKind::Register
        {
            let idx_reg = ins.op_register(1);
            vm.set_reg(idx_reg, SymVal::input(0));
            loop_started = true;
        }
        vm.step(ins, env);

        if images_off.is_none() && ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
            let v = vm.get_reg(ins.op_register(0));
            if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                && v.hdr_off.is_some()
            {
                images_off = Some(off);
            }
        }
        if loop_started
            && ins.op_count() > 0
            && ins.op_kind(0) == OpKind::Register
            && matches!(
                ins.mnemonic(),
                Mnemonic::Add | Mnemonic::Xor | Mnemonic::Sub | Mnemonic::Imul
            )
        {
            let dst = ins.op_register(0);
            let v = vm.get_reg(dst);
            if v.origin == SymOrigin::Input && v.ops.len() >= 4 {
                key_reg_idx = gpr_index(dst);
            }
        }
    }

    let images_off = images_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
        target: "ParseImages::images_off",
        detail: "failed to recover images table offset".into(),
    })?;
    let img_key =
        vm.captured_keys
            .first()
            .cloned()
            .ok_or_else(|| Il2CppError::MicroEvalFailed {
                target: "ParseImages::img_key",
                detail: "failed to recover ImageDef per-index key LCG".into(),
            })?;
    let name_idx = name_idx_prog.ok_or_else(|| Il2CppError::MicroEvalFailed {
        target: "ParseImages::name_idx",
        detail: "failed to recover ImageDef+0xc name_idx formula".into(),
    })?;

    // Phase 2: recover `type_count` ([rsi+4] -> [rdi]) and `type_start` (movq [rsi+0x10] ^ k ^ xmm7 -> [out+4])
    // Find the `mov eax, [rsi + 4]` (or `mov reg, [reg + 4]` after `call 0x431c8f0` memcpy).
    // Specifically: find the `pxor xmm, xmm7` (`movq [out+4], xmm`) and the `[rsi+4]` store right before it!
    let mut vm2 = MicroVm::new();
    vm2.xmms = vm.xmms; // preserves `xmm7` loaded from `.rdata` before loop!
    let k_idx = key_reg_idx.unwrap_or(14); // e.g. r14
    vm2.regs[k_idx] = SymVal::key(0);

    // Find `movq xmm?, [reg + 0x10]` in `insns` after `call_rva`
    let movq_pos = insns
        .iter()
        .position(|ins| {
            ins.ip() > call_rva
                && ins.mnemonic() == Mnemonic::Movq
                && ins.op_kind(1) == OpKind::Memory
                && ins.memory_displacement64() == 0x10
        })
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "ParseImages::type_start",
            detail: "failed to locate movq [ImageDef+0x10] for type_start".into(),
        })?;

    let rec_reg = insns[movq_pos].memory_base();
    vm2.set_reg(rec_reg, SymVal::ptr(PtrTag::Record, 0));

    // Also find the store right before `movq_pos` (which stores `type_count` from `[rec_reg + 4]`)
    let tc_start = movq_pos.saturating_sub(8);
    // Find destination pointer register of `mov [rdi], reg`
    for ins in &insns[tc_start..movq_pos] {
        if ins.mnemonic() == Mnemonic::Mov
            && ins.op_kind(0) == OpKind::Memory
            && ins.memory_displacement64() == 0
            && ins.memory_base() != Register::None
        {
            vm2.set_reg(ins.memory_base(), SymVal::ptr(PtrTag::OutStruct, 0));
        }
    }
    // Also mark base register of `movq [base + idx*8 + 4], xmm` as OutStruct
    for ins in &insns[movq_pos..(movq_pos + 10).min(insns.len())] {
        if ins.mnemonic() == Mnemonic::Movq
            && ins.op_kind(0) == OpKind::Memory
            && ins.memory_displacement64() == 4
            && ins.memory_base() != Register::None
        {
            vm2.set_reg(ins.memory_base(), SymVal::ptr(PtrTag::OutStruct, 0));
        }
    }

    for ins in &insns[tc_start..(movq_pos + 10).min(insns.len())] {
        vm2.step(ins, env);
    }

    let mut type_count = vm2
        .out_stores
        .iter()
        .find(|s| s.offset == 0 && matches!(s.value.origin, SymOrigin::MemLoad { offset: 4, .. }))
        .map(|s| s.value.to_program())
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "ParseImages::type_count",
            detail: "failed to recover ImageDef+0x4 type_count formula".into(),
        })?;
    type_count
        .ops
        .push(AluOp::XorImm(u64::from(img_type_count_unmask)));
    type_count.ops.push(AluOp::Mask32);

    let xmm_store = vm2
        .out_xmm_stores
        .iter()
        .find(|s| s.offset == 4)
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "ParseImages::type_start",
            detail: "failed to capture movq [Il2CppImage+0x4] XMM mask".into(),
        })?;
    let u20_xmm_mask = ((xmm_store.value >> 32) & 0xffff_ffff) as u32;
    let type_start = AluProgram {
        ops: vec![
            AluOp::XorKey,
            AluOp::XorImm(u64::from(u20_xmm_mask ^ img_type_start_unmask)),
            AluOp::Mask32,
        ],
    };

    Ok(ParseImagesInfo {
        images_off,
        key: img_key,
        name_idx,
        type_count,
        type_start,
    })
}

// =============================================================================
// Step 6: InitializeMethodMetadata + StringLiteralDecoder
// =============================================================================

struct InitializeMethodMetadataInfo {
    func_rva: u64,
    get_method_info_rva: u64,
    class_from_il2cpp_type_rva: u64,
    typeinfo_table_rva: u64,
    methodinfo_table_rva: u64,
    string_literal_table_rva: u64,
    usage_lists_off: usize,
    usage_pairs_off: usize,
    str_lit_idx_off: usize,
    str_lit_data_off: usize,
    usage_list_key: AluProgram,
    usage_list_entry: AluProgram,
    usage_pair_key: AluProgram,
    usage_pair_dest: AluProgram,
    usage_pair_enc: AluProgram,
    str_lit_off_k0: AluProgram,
    str_lit_off_k1: AluProgram,
    str_lit_data_add: u32,
    str_lit_key_init: AluProgram,
    str_lit_key_step: u64,
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn discover_initialize_method_metadata(
    pe: &PeImage,
    text: &[u8],
    text_va: u64,
    rdata: &[u8],
    rdata_va: u64,
    win_start: u64,
    win_end: u64,
    meta_hdr_slot: u64,
    code_reg_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<InitializeMethodMetadataInfo, Il2CppError> {
    // 1. Count all direct `E8` calls in `.text` targeting addresses inside `runtime_win`
    let mut call_counts: HashMap<u64, u32> = HashMap::new();
    let end = text.len().saturating_sub(5);
    for i in 0..=end {
        if text[i] == 0xe8 {
            let rel = i32::from_le_bytes([text[i + 1], text[i + 2], text[i + 3], text[i + 4]]);
            let tgt = (text_va + i as u64 + 5).wrapping_add(i64::from(rel) as u64);
            if tgt >= win_start && tgt < win_end {
                *call_counts.entry(tgt).or_insert(0) += 1;
            }
        }
    }

    // Pick highest-call-count function whose first 0x60 bytes reference `meta_hdr_slot`
    let mut candidates: Vec<(u32, u64)> = call_counts
        .into_iter()
        .filter(|&(_, cnt)| cnt >= 50)
        .map(|(rva, cnt)| (cnt, rva))
        .collect();
    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));

    let func_rva = candidates
        .into_iter()
        .find_map(|(_, rva)| {
            let insns = decode_rva_slice(text, text_va, rva, 0x60);
            let refs_hdr = insns.iter().any(|i| {
                i.is_ip_rel_memory_operand() && i.ip_rel_memory_address() == meta_hdr_slot
            });
            refs_hdr.then_some(rva)
        })
        .ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "InitializeMethodMetadata",
            detail: "no high-call-count function referencing s_GlobalMetadataHeader found".into(),
        })?;

    let insns = decode_rva_slice(text, text_va, func_rva, 0x560);

    // 2. Prologue: usage_lists_off + usage_list_key + usage_list_entry
    let mut vm_list = MicroVm::new();
    vm_list.set_reg(Register::RCX, SymVal::input(0));
    let mut usage_lists_off: Option<usize> = None;
    let mut usage_list_entry: Option<AluProgram> = None;
    let mut usage_list_key: Option<AluProgram> = None;

    // Locate the `jne` after `sub r12d, ebx` that jumps to `lea r13d, ...; add r13d, imm`
    let mut list_target_rva: Option<u64> = None;
    for ins in &insns {
        if ins.mnemonic() == Mnemonic::Jne && list_target_rva.is_none() {
            list_target_rva = Some(ins.near_branch_target());
            break;
        }
        vm_list.step(ins, env);
        if usage_lists_off.is_none() && ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
            let v = vm_list.get_reg(ins.op_register(0));
            if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                && v.hdr_off.is_some()
            {
                usage_lists_off = Some(off);
            }
        }
        // Only track `idx` (first load, before `inc ecx`)
        if ins.mnemonic() == Mnemonic::Inc && ins.op_register(0) == Register::ECX {
            // Save snapshot of first key once computed; continue stepping so `lea ebx, [rdi+rsi]` runs
            vm_list.set_reg(Register::RCX, SymVal::unknown());
        }
    }
    if let Some(tgt) = list_target_rva {
        let mut stepped = 0;
        for ins in insns.iter().filter(|i| i.ip() >= tgt) {
            if ins.mnemonic() == Mnemonic::Jmp {
                break;
            }
            vm_list.step(ins, env);
            if ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
                let v = vm_list.get_reg(ins.op_register(0));
                if matches!(v.origin, SymOrigin::MemLoad { offset: 0, .. }) {
                    usage_list_entry = Some(v.to_program());
                }
            }
            stepped += 1;
            if stepped >= 6 {
                break;
            }
        }
        usage_list_key = vm_list.captured_keys.first().cloned();
    }

    // 3. Main pair loop -> 8-entry jump table (`cmp reg, 7; ja ...; lea tbl, [rip+...]; jmp reg`)
    let jmp_tbl_pos = insns
        .iter()
        .position(|ins| ins.mnemonic() == Mnemonic::Cmp && is_imm_eq(ins, 1, 7))
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "InitializeMethodMetadata::switch",
            detail: "failed to locate 8-case switch (`cmp reg, 7`)".into(),
        })?;

    // Find start of pair loop (the `jmp pair_loop` target or immediately after `dec r12; je ...`)
    let loop_start_pos = insns[..jmp_tbl_pos]
        .iter()
        .rposition(|ins| ins.mnemonic() == Mnemonic::Je)
        .map(|p| p + 1)
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "InitializeMethodMetadata::pair_loop",
            detail: "failed to locate usage pair loop start".into(),
        })?;

    let mut vm_pair = MicroVm::new();
    vm_pair.set_reg(Register::RDX, SymVal::ptr(PtrTag::MetaHdr, 0));
    vm_pair.set_reg(Register::R14, SymVal::ptr(PtrTag::GlobalMeta, 0));
    // Seed the source register of the first `mov reg, idx_reg` in the pair loop
    if insns[loop_start_pos].mnemonic() == Mnemonic::Mov
        && insns[loop_start_pos].op_kind(1) == OpKind::Register
    {
        vm_pair.set_reg(insns[loop_start_pos].op_register(1), SymVal::input(0));
    } else {
        vm_pair.set_reg(Register::R13, SymVal::input(0));
    }

    let mut usage_pairs_off: Option<usize> = None;
    let mut usage_pair_enc: Option<AluProgram> = None;
    let mut usage_pair_dest: Option<AluProgram> = None;
    let mut jump_table_rva: Option<u64> = None;

    for ins in &insns[loop_start_pos..(jmp_tbl_pos + 16).min(insns.len())] {
        if ins.mnemonic() == Mnemonic::Shr && is_imm_eq(ins, 1, 0x1d) {
            let v = vm_pair.get_reg(ins.op_register(0));
            if matches!(v.origin, SymOrigin::MemLoad { offset: 4, .. }) {
                usage_pair_enc = Some(v.to_program());
            }
        }
        if ins.mnemonic() == Mnemonic::Lea && ins.is_ip_rel_memory_operand() {
            jump_table_rva = Some(ins.ip_rel_memory_address());
            // Find whichever register currently holds `MemLoad { offset: 0 }`
            for r in &vm_pair.regs {
                if matches!(r.origin, SymOrigin::MemLoad { offset: 0, .. }) && !r.ops.is_empty() {
                    usage_pair_dest = Some(r.to_program());
                    break;
                }
            }
            break;
        }
        vm_pair.step(ins, env);
        if usage_pairs_off.is_none() && ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
            let v = vm_pair.get_reg(ins.op_register(0));
            if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                && v.hdr_off.is_some()
            {
                usage_pairs_off = Some(off);
            }
        }
    }

    let jump_table_rva = jump_table_rva.ok_or_else(|| Il2CppError::MicroEvalFailed {
        target: "InitializeMethodMetadata::jump_table",
        detail: "failed to locate switch jump table LEA".into(),
    })?;
    let jt_off = (jump_table_rva - text_va) as usize;
    let mut case_rvas = [0u64; 8];
    for (c, slot) in case_rvas.iter_mut().enumerate() {
        let rel = read_i32_le(text, jt_off + c * 4)?;
        *slot = jump_table_rva.wrapping_add(i64::from(rel) as u64);
    }

    let read_code_reg_slot = |case_rva: u64| -> Result<u64, Il2CppError> {
        let c_insns = decode_rva_slice(text, text_va, case_rva, 0x30);
        let mut vm_c = MicroVm::new();
        for ci in &c_insns {
            if ci.mnemonic() == Mnemonic::Mov
                && ci.op_kind(0) == OpKind::Register
                && ci.op_kind(1) == OpKind::Memory
                && !ci.is_ip_rel_memory_operand()
                && ci.memory_base() != Register::None
                && vm_c.get_reg(ci.memory_base()).origin == SymOrigin::Ptr(PtrTag::CodeReg)
            {
                let disp = ci.memory_displacement64() as usize;
                let va = read_u64_le(rdata, (code_reg_rva - rdata_va) as usize + disp)?;
                return pe.va_to_rva(va).ok_or(Il2CppError::UnmappedRva(va));
            }
            vm_c.step(ci, env);
        }
        Err(Il2CppError::MicroEvalFailed {
            target: "CodeRegistration::table_slot",
            detail: format!("failed to find [CodeReg + disp] in case @ 0x{case_rva:x}"),
        })
    };

    // Case 1: TypeInfo table + Class::FromIl2CppType
    let typeinfo_table_rva = read_code_reg_slot(case_rvas[1])?;
    let case1_insns = decode_rva_slice(text, text_va, case_rvas[1], 0x80);
    let class_from_il2cpp_type_rva = case1_insns
        .iter()
        .find(|i| i.mnemonic() == Mnemonic::Call && i.op_kind(0) == OpKind::NearBranch64)
        .map(Instruction::near_branch_target)
        .ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "Class::FromIl2CppType",
            detail: "failed to find call to Class::FromIl2CppType in Case 1".into(),
        })?;

    // Case 3: MethodInfo table + GetMethodInfoFromMethodDefinitionIndex
    let methodinfo_table_rva = read_code_reg_slot(case_rvas[3])?;
    let case3_insns = decode_rva_slice(text, text_va, case_rvas[3], 0x40);
    let get_method_info_rva = case3_insns
        .iter()
        .find_map(|i| {
            if i.mnemonic() == Mnemonic::Jne && i.near_branch_target() < case_rvas[3] {
                let target_insns = decode_rva_slice(text, text_va, i.near_branch_target(), 0x18);
                target_insns
                    .iter()
                    .find(|ti| {
                        ti.mnemonic() == Mnemonic::Call && ti.op_kind(0) == OpKind::NearBranch64
                    })
                    .map(Instruction::near_branch_target)
            } else {
                None
            }
        })
        .ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "GetMethodInfoFromMethodDefinitionIndex",
            detail: "failed to locate call in Case 3 of InitializeMethodMetadata".into(),
        })?;

    // Case 5: StringLiteral table + offset LCG + StringLiteralDecoder
    let string_literal_table_rva = read_code_reg_slot(case_rvas[5])?;
    let case5_insns = decode_rva_slice(text, text_va, case_rvas[5], 0xc0);
    let mut vm_c5 = MicroVm::new();
    vm_c5.set_reg(Register::RCX, SymVal::input(0));
    vm_c5.set_reg(Register::RDX, SymVal::ptr(PtrTag::MetaHdr, 0));
    vm_c5.set_reg(Register::R14, SymVal::ptr(PtrTag::GlobalMeta, 0));

    let mut str_lit_idx_off: Option<usize> = None;
    let mut str_lit_data_off: Option<usize> = None;
    let mut str_lit_data_add: Option<u32> = None;
    let mut str_lit_decoder_rva: Option<u64> = None;

    for ci in &case5_insns {
        if ci.mnemonic() == Mnemonic::Call && ci.op_kind(0) == OpKind::NearBranch64 {
            str_lit_decoder_rva = Some(ci.near_branch_target());
            break;
        }
        if ci.mnemonic() == Mnemonic::Lea
            && ci.memory_base() != Register::None
            && ci.memory_index() == Register::None
            && ci.memory_displacement64() != 0
        {
            let bv = vm_c5.get_reg(ci.memory_base());
            if matches!(bv.origin, SymOrigin::MemLoad { offset: 0, .. }) {
                str_lit_data_add = Some(ci.memory_displacement64() as u32);
            }
        }
        vm_c5.step(ci, env);
        if ci.op_count() > 0 && ci.op_kind(0) == OpKind::Register {
            let v = vm_c5.get_reg(ci.op_register(0));
            if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                && v.hdr_off.is_some()
            {
                if str_lit_idx_off.is_none() {
                    str_lit_idx_off = Some(off);
                } else if str_lit_data_off.is_none() && Some(off) != str_lit_idx_off {
                    str_lit_data_off = Some(off);
                }
            }
        }
    }

    let str_lit_decoder_rva = str_lit_decoder_rva.ok_or_else(|| Il2CppError::AnchorNotFound {
        anchor: "StringLiteralDecoder",
        detail: "failed to locate call to StringLiteralDecoder in Case 5".into(),
    })?;
    let (str_lit_key_init, str_lit_key_step) =
        analyze_string_literal_decoder(text, text_va, str_lit_decoder_rva, env)?;

    if vm_c5.captured_keys.len() < 2 {
        return Err(Il2CppError::MicroEvalFailed {
            target: "StringLiteralOffsetTable",
            detail: format!(
                "expected 2 offset LCG keys (k0, k1), got {}",
                vm_c5.captured_keys.len()
            ),
        });
    }

    Ok(InitializeMethodMetadataInfo {
        func_rva,
        get_method_info_rva,
        class_from_il2cpp_type_rva,
        typeinfo_table_rva,
        methodinfo_table_rva,
        string_literal_table_rva,
        usage_lists_off: usage_lists_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "usage_lists_off",
            detail: "failed to recover usage_lists offset".into(),
        })?,
        usage_pairs_off: usage_pairs_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "usage_pairs_off",
            detail: "failed to recover usage_pairs offset".into(),
        })?,
        str_lit_idx_off: str_lit_idx_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "str_lit_idx_off",
            detail: "failed to recover stringLiteralOffsetTable offset".into(),
        })?,
        str_lit_data_off: str_lit_data_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "str_lit_data_off",
            detail: "failed to recover stringLiteralData offset".into(),
        })?,
        usage_list_key: usage_list_key.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "usage_list_key",
            detail: "failed to recover usage_lists LCG key".into(),
        })?,
        usage_list_entry: usage_list_entry.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "usage_list_entry",
            detail: "failed to recover usage_lists entry transform".into(),
        })?,
        usage_pair_key: vm_pair.captured_keys.first().cloned().ok_or_else(|| {
            Il2CppError::MicroEvalFailed {
                target: "usage_pair_key",
                detail: "failed to recover usage_pairs LCG key".into(),
            }
        })?,
        usage_pair_dest: usage_pair_dest.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "usage_pair_dest",
            detail: "failed to recover usage_pairs dest slot transform".into(),
        })?,
        usage_pair_enc: usage_pair_enc.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "usage_pair_enc",
            detail: "failed to recover usage_pairs encoded value transform".into(),
        })?,
        str_lit_off_k0: vm_c5.captured_keys[0].clone(),
        str_lit_off_k1: vm_c5.captured_keys[1].clone(),
        str_lit_data_add: str_lit_data_add.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "str_lit_data_add",
            detail: "failed to recover stringLiteralData additive constant".into(),
        })?,
        str_lit_key_init,
        str_lit_key_step,
    })
}

fn analyze_string_literal_decoder(
    text: &[u8],
    text_va: u64,
    decoder_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<(AluProgram, u64), Il2CppError> {
    let insns = decode_rva_slice(text, text_va, decoder_rva, 0x1e0);
    let mut vm = MicroVm::new();
    vm.set_reg(Register::RCX, SymVal::input(0));

    let mut key_init: Option<AluProgram> = None;
    let mut key_reg_idx: Option<usize> = None;
    let mut key_step: Option<u64> = None;

    for ins in &insns {
        // Ignore the stack probe call (`__chkstk`)
        if ins.mnemonic() == Mnemonic::Call {
            continue;
        }
        vm.step(ins, env);

        // Capture `key_init` at `movq xmm0, key_reg`
        if ins.mnemonic() == Mnemonic::Movq
            && ins.op_kind(1) == OpKind::Register
            && key_init.is_none()
        {
            let v = vm.get_reg(ins.op_register(1));
            if v.origin == SymOrigin::Input && v.ops.len() >= 2 {
                key_init = Some(v.to_program());
                key_reg_idx = gpr_index(ins.op_register(1));
            }
        }
        // Step is loaded into a 64-bit constant register (e.g. R11) and added to `key_reg` in the scalar loop
        if ins.mnemonic() == Mnemonic::Add
            && ins.op_kind(0) == OpKind::Register
            && ins.op_kind(1) == OpKind::Register
            && key_reg_idx.is_some()
            && gpr_index(ins.op_register(0)) == key_reg_idx
            && key_step.is_none()
        {
            let rhs = vm.get_reg(ins.op_register(1));
            if rhs.origin == SymOrigin::Const && rhs.concrete > 0x1_0000_0000 {
                key_step = Some(rhs.concrete);
                break;
            }
        }
    }

    Ok((
        key_init.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "StringLiteralDecoder::key_init",
            detail: "failed to recover string literal initial QWORD-XOR key formula".into(),
        })?,
        key_step.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "StringLiteralDecoder::key_step",
            detail: "failed to recover string literal QWORD-XOR key step".into(),
        })?,
    ))
}

// =============================================================================
// Step 7: GetMethodInfoFromMethodDefinitionIndex
// =============================================================================

struct GetMethodInfoResult {
    methods_off: usize,
    methods_hdr_off: usize,
    method_key: AluProgram,
    get_type_info_wrapper_rva: u64,
    get_type_info_upx_rva: u64,
    setup_methods_rva: u64,
}

fn analyze_get_method_info(
    text: &[u8],
    text_va: u64,
    upx0: &[u8],
    upx0_va: u64,
    gmi_rva: u64,
    meta_hdr_slot: u64,
    env: &MicroEnv<'_>,
) -> Result<GetMethodInfoResult, Il2CppError> {
    let insns = decode_rva_slice(text, text_va, gmi_rva, 0x160);
    let mut vm = MicroVm::new();
    vm.set_reg(Register::RCX, SymVal::input(0));

    let mut methods_off: Option<usize> = None;
    let mut methods_hdr_off: Option<usize> = None;
    let mut get_type_info_wrapper_rva: Option<u64> = None;
    let mut setup_methods_rva: Option<u64> = None;
    let mut saw_iat_call = false;

    for ins in &insns {
        if ins.mnemonic() == Mnemonic::Call {
            if ins.op_kind(0) == OpKind::NearBranch64 {
                let tgt = ins.near_branch_target();
                if get_type_info_wrapper_rva.is_none() && methods_off.is_some() {
                    get_type_info_wrapper_rva = Some(tgt);
                } else if saw_iat_call && setup_methods_rva.is_none() {
                    setup_methods_rva = Some(tgt);
                    break;
                }
            } else if ins.is_ip_rel_memory_operand() {
                saw_iat_call = true;
            }
            continue;
        }
        vm.step(ins, env);
        if methods_off.is_none() && ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
            let v = vm.get_reg(ins.op_register(0));
            if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                && let Some(ho) = v.hdr_off
            {
                methods_off = Some(off);
                methods_hdr_off = Some(ho);
            }
        }
    }

    let get_type_info_wrapper_rva =
        get_type_info_wrapper_rva.ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "GetTypeInfoFromTypeDefIndex",
            detail: "failed to locate call inside GetMethodInfoFromMethodDefinitionIndex".into(),
        })?;

    // Follow thunk into `.upx0` (and verify `.upx0` contains `meta_hdr_slot` ref)
    let wrapper_insns = decode_rva_slice(text, text_va, get_type_info_wrapper_rva, 0x30);
    let mut get_type_info_upx_rva = wrapper_insns.iter().find_map(|i| {
        if matches!(i.mnemonic(), Mnemonic::Jmp | Mnemonic::Call)
            && i.op_kind(0) == OpKind::NearBranch64
        {
            let t = i.near_branch_target();
            (t >= upx0_va && t < upx0_va + upx0.len() as u64).then_some(t)
        } else {
            None
        }
    });

    if get_type_info_upx_rva.is_none() {
        // Fallback: scan `.upx0` directly for the unique function referencing `meta_hdr_slot`
        let upx_refs = find_rip_mov_refs(upx0, upx0_va, meta_hdr_slot);
        if let Some(&r) = upx_refs.first() {
            get_type_info_upx_rva = Some(find_func_start_backward(upx0, upx0_va, r, 0x200));
        }
    }

    Ok(GetMethodInfoResult {
        methods_off: methods_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "methods_off",
            detail: "failed to recover methods offset in GetMethodInfoFromMethodDefinitionIndex"
                .into(),
        })?,
        methods_hdr_off: methods_hdr_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "methods_hdr_off",
            detail: "failed to recover methods header offset".into(),
        })?,
        method_key: vm.captured_keys.first().cloned().ok_or_else(|| {
            Il2CppError::MicroEvalFailed {
                target: "method_key",
                detail: "failed to recover MethodDef LCG key".into(),
            }
        })?,
        get_type_info_wrapper_rva,
        get_type_info_upx_rva: get_type_info_upx_rva.ok_or_else(|| {
            Il2CppError::AnchorNotFound {
                anchor: "GetTypeInfoFromTypeDefIndex(.upx0)",
                detail: "failed to locate .upx0 TypeDef unpacker".into(),
            }
        })?,
        setup_methods_rva: setup_methods_rva.ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "SetupMethods",
            detail:
                "failed to locate SetupMethods call inside GetMethodInfoFromMethodDefinitionIndex"
                    .into(),
        })?,
    })
}

// =============================================================================
// Step 8: GetTypeInfoFromTypeDefIndex (.upx0) + td_namespace
// =============================================================================

struct TypeDefInfo {
    typedefs_off: usize,
    td_size_idx_off: usize,
    td_size_tbl_off: usize,
    name: AluProgram,
    flags: AluProgram,
    method_count: AluProgram,
    gcont_idx: AluProgram,
    parent: AluProgram,
    declaring_type: AluProgram,
    elem_type: AluProgram,
}

#[allow(clippy::too_many_lines)]
fn analyze_get_type_info_upx(
    upx0: &[u8],
    upx0_va: u64,
    upx_func_rva: u64,
    get_string_rva: u64,
    class_from_il2cpp_type_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<TypeDefInfo, Il2CppError> {
    let start_off = (upx_func_rva - upx0_va) as usize;
    let end_off = (start_off + 0xb80).min(upx0.len());
    let code = &upx0[start_off..end_off];

    // Helper to decode one instruction at `ip` inside `code`
    let decode_one = |ip: u64| -> Option<Instruction> {
        let rel = usize::try_from(ip.checked_sub(upx_func_rva)?).ok()?;
        if rel >= code.len() {
            return None;
        }
        let mut dec = Decoder::with_ip(64, &code[rel..], ip, DecoderOptions::NONE);
        if dec.can_decode() {
            let ins = dec.decode();
            (!ins.is_invalid()).then_some(ins)
        } else {
            None
        }
    };

    // Part A: Head (`upx_func_rva ..` first ~120 instructions following unconditional jmps)
    // Extract typedefs_off (used with imul 0x46), td_size_idx_off (indexed *4), td_size_tbl_off (stride 12).
    let mut vm_head = MicroVm::new();
    let mut ip = upx_func_rva;
    let mut typedefs_off: Option<usize> = None;
    let mut td_size_idx_off: Option<usize> = None;
    let mut td_size_tbl_off: Option<usize> = None;
    let mut table_offsets_seen: Vec<usize> = Vec::new();
    let mut body_start_ip: Option<u64> = None;

    for _ in 0..220 {
        let Some(ins) = decode_one(ip) else {
            break;
        };
        let next_ip = ins.next_ip();
        if ins.mnemonic() == Mnemonic::Jmp && ins.op_kind(0) == OpKind::NearBranch64 {
            let tgt = ins.near_branch_target();
            if tgt > ip && tgt - ip < 0x40 {
                ip = tgt;
                continue;
            }
        }
        vm_head.step(&ins, env);
        if ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
            let v = vm_head.get_reg(ins.op_register(0));
            if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                && v.hdr_off.is_some()
                && !table_offsets_seen.contains(&off)
            {
                table_offsets_seen.push(off);
                if table_offsets_seen.len() == 1 {
                    typedefs_off = Some(off);
                } else if table_offsets_seen.len() == 2 {
                    td_size_idx_off = Some(off);
                } else if table_offsets_seen.len() == 3 {
                    td_size_tbl_off = Some(off);
                    break;
                }
            }
        }
        ip = next_ip;
    }

    // Locate the `call GetStringFromIndex` inside this `.upx0` function -> body starts right before it!
    let gs_calls = find_direct_calls_to(
        upx0,
        upx0_va,
        upx_func_rva,
        upx_func_rva + code.len() as u64,
        get_string_rva,
    );
    let gs_call_rva = *gs_calls
        .first()
        .ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "GetTypeInfoFromTypeDefIndex::GetStringFromIndex",
            detail: "failed to locate call to GetStringFromIndex inside .upx0 TypeDef unpacker"
                .into(),
        })?;

    // Find the `mov [r13], rdi` right before `gs_call_rva` (within 0x20 bytes) to identify Record (`r12`) & OutStruct (`r13`)!
    let pre_insns = decode_rva_slice(upx0, upx0_va, gs_call_rva.saturating_sub(0x20), 0x30);
    let mut rec_reg = Register::R12;
    let mut out_reg = Register::R13;
    for pi in &pre_insns {
        if pi.ip() < gs_call_rva
            && pi.op_count() >= 2
            && pi.op_kind(1) == OpKind::Memory
            && pi.memory_displacement64() == 0x28
            && pi.memory_base() != Register::None
        {
            rec_reg = pi.memory_base();
            body_start_ip = Some(gs_call_rva.saturating_sub(0x16));
        }
    }
    // Check `mov [out_reg + 0x20], rax` immediately after `gs_call_rva`
    let post_gs = decode_rva_slice(upx0, upx0_va, gs_call_rva + 5, 0x10);
    if let Some(first) = post_gs.first()
        && first.mnemonic() == Mnemonic::Mov
        && first.op_kind(0) == OpKind::Memory
        && first.memory_base() != Register::None
    {
        out_reg = first.memory_base();
    }

    // Walk forward from `body_start_ip` (taking unconditional `jmp`s and skipping conditional jumps so
    // we visit the non-`-1` paths for parent, declaring_type, and enum element_type!)
    let mut vm_body = MicroVm::new();
    vm_body.set_reg(rec_reg, SymVal::ptr(PtrTag::Record, 0));
    vm_body.set_reg(out_reg, SymVal::ptr(PtrTag::OutStruct, 0));

    let mut td_name: Option<AluProgram> = None;
    let mut td_flags: Option<AluProgram> = None;
    let mut td_method_count: Option<AluProgram> = None;
    let mut td_gcont_idx: Option<AluProgram> = None;
    let mut td_parent: Option<AluProgram> = None;
    let mut td_declaring_type: Option<AluProgram> = None;
    let mut td_elem_type: Option<AluProgram> = None;

    // Also track the most recent `MemLoad(Record, off)` tested against `-1` before `call Class::FromIl2CppType`
    let mut pending_type_load: Option<(i64, AluProgram)> = None;

    ip = body_start_ip.unwrap_or(gs_call_rva.saturating_sub(0x14));
    for _ in 0..500 {
        let Some(ins) = decode_one(ip) else {
            break;
        };
        let next_ip = ins.next_ip();

        // Follow short forward unconditional jmps (obfuscator `jmp $+5` trampolines)
        if ins.mnemonic() == Mnemonic::Jmp && ins.op_kind(0) == OpKind::NearBranch64 {
            let tgt = ins.near_branch_target();
            if tgt > ip && tgt - ip < 0x30 {
                ip = tgt;
                continue;
            }
            // Longer forward jmp (e.g. skipping else branch) -> follow if inside function
            if tgt > ip && tgt < upx_func_rva + code.len() as u64 {
                ip = tgt;
                continue;
            }
            break;
        }

        // Calls
        if ins.mnemonic() == Mnemonic::Call {
            if ins.op_kind(0) == OpKind::NearBranch64 {
                let tgt = ins.near_branch_target();
                if tgt == get_string_rva {
                    let ecx = vm_body.get_reg(Register::RCX);
                    if matches!(ecx.origin, SymOrigin::MemLoad { offset: 0x28, .. }) {
                        td_name = Some(ecx.to_program());
                    }
                } else if tgt == class_from_il2cpp_type_rva
                    && let Some((off, prog)) = pending_type_load.take()
                {
                    match off {
                        0x04 if td_parent.is_none() => td_parent = Some(prog),
                        0x0c if td_declaring_type.is_none() => td_declaring_type = Some(prog),
                        0x00 if td_elem_type.is_none() => td_elem_type = Some(prog),
                        _ => {}
                    }
                }
            } else if ins.is_ip_rel_memory_operand() {
                // LeaveCriticalSection -> end of body
                break;
            }
            ip = next_ip;
            continue;
        }

        // Detect `cmp reg, -1` on a Record field (parent +4, declaring_type +0xc, elem_type +0x0)
        if ins.mnemonic() == Mnemonic::Cmp && ins.op_kind(0) == OpKind::Register {
            let lhs = vm_body.get_reg(ins.op_register(0));
            let is_neg1 = matches!(
                ins.op_kind(1),
                OpKind::Immediate8to32 | OpKind::Immediate8to64 | OpKind::Immediate32
            ) && (ins.immediate(1) as u32 == u32::MAX);
            if is_neg1
                && let SymOrigin::MemLoad {
                    base: PtrTag::Record,
                    offset,
                    ..
                } = lhs.origin
            {
                pending_type_load = Some((offset, lhs.to_program()));
            }
            // Detect `cmp reg, imm` on `[rec_reg + 0x3c]` (`gcont_idx != -1`, where raw + add_c == 0xffff)
            if td_gcont_idx.is_none()
                && matches!(
                    lhs.origin,
                    SymOrigin::MemLoad {
                        base: PtrTag::Record,
                        offset: 0x3c,
                        ..
                    }
                )
                && matches!(ins.op_kind(1), OpKind::Immediate32 | OpKind::Immediate16)
            {
                let sentinel = ins.immediate(1) as u16;
                let add_c = 0xffffu16.wrapping_sub(sentinel);
                td_gcont_idx = Some(AluProgram {
                    ops: vec![AluOp::AddImm(u64::from(add_c)), AluOp::Mask16],
                });
            }
        }

        // Preserve `rec_reg` and `out_reg` even if an obfuscator junk instruction tries to clobber a subreg
        vm_body.step(&ins, env);
        vm_body.set_reg(rec_reg, SymVal::ptr(PtrTag::Record, 0));
        vm_body.set_reg(out_reg, SymVal::ptr(PtrTag::OutStruct, 0));

        // Capture direct stores into OutStruct (`flags` from +0x14, `method_count` from +0x34)
        for st in &vm_body.out_stores {
            if let SymOrigin::MemLoad {
                base: PtrTag::Record,
                offset,
                ..
            } = st.value.origin
            {
                if offset == 0x14 && td_flags.is_none() {
                    td_flags = Some(st.value.to_program());
                } else if offset == 0x34 && td_method_count.is_none() {
                    td_method_count = Some(st.value.to_program());
                }
            }
        }

        ip = next_ip;
    }

    Ok(TypeDefInfo {
        typedefs_off: typedefs_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "typedefs_off",
            detail: "failed to recover typeDefinitions offset in .upx0".into(),
        })?,
        td_size_idx_off: td_size_idx_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "td_size_idx_off",
            detail: "failed to recover typeDefSizeIndex offset in .upx0".into(),
        })?,
        td_size_tbl_off: td_size_tbl_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "td_size_tbl_off",
            detail: "failed to recover typeDefSizesTable offset in .upx0".into(),
        })?,
        name: td_name.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::name",
            detail: "failed to recover TypeDef+0x28 name formula".into(),
        })?,
        flags: td_flags.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::flags",
            detail: "failed to recover TypeDef+0x14 flags formula".into(),
        })?,
        method_count: td_method_count.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::method_count",
            detail: "failed to recover TypeDef+0x34 method_count formula".into(),
        })?,
        gcont_idx: td_gcont_idx.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::gcont_idx",
            detail: "failed to recover TypeDef+0x3c gcont_idx formula".into(),
        })?,
        parent: td_parent.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::parent",
            detail: "failed to recover TypeDef+0x04 parent formula".into(),
        })?,
        declaring_type: td_declaring_type.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::declaring_type",
            detail: "failed to recover TypeDef+0x0c declaring_type formula".into(),
        })?,
        elem_type: td_elem_type.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::elem_type",
            detail: "failed to recover TypeDef+0x00 elem_type formula".into(),
        })?,
    })
}

fn discover_td_namespace(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    get_string_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<AluProgram, Il2CppError> {
    let calls = find_direct_calls_to(text, text_va, win_start, win_end, get_string_rva);
    for call_rva in calls {
        let start = call_rva.saturating_sub(0x18);
        let insns = decode_rva_slice(text, text_va, start, 0x20);
        // Look for `[reg + 0x24]` read right before `call get_string_rva`
        let Some(load_pos) = insns.iter().position(|i| {
            i.ip() < call_rva
                && i.op_count() >= 2
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == 0x24
                && i.memory_base() != Register::None
        }) else {
            continue;
        };
        let base_reg = insns[load_pos].memory_base();
        // Run MicroVm from 2 instructions before `load_pos` up to `call_rva`
        let mut vm = MicroVm::new();
        vm.set_reg(base_reg, SymVal::ptr(PtrTag::Record, 0));
        let lo = load_pos.saturating_sub(2);
        for ins in &insns[lo..] {
            if ins.ip() >= call_rva {
                break;
            }
            // Don't overwrite `base_reg` if `lo` starts on `mov base_reg, [rax + 0x60]`
            if ins.ip() < insns[load_pos].ip()
                && ins.op_count() > 0
                && ins.op_kind(0) == OpKind::Register
                && gpr_index(ins.op_register(0)) == gpr_index(base_reg)
            {
                continue;
            }
            vm.step(ins, env);
        }
        let ecx = vm.get_reg(Register::RCX);
        if matches!(
            ecx.origin,
            SymOrigin::MemLoad {
                base: PtrTag::Record,
                offset: 0x24,
                ..
            }
        ) {
            return Ok(ecx.to_program());
        }
    }
    Err(Il2CppError::MicroEvalFailed {
        target: "TypeDef::namespace",
        detail: "failed to locate [TypeDef+0x24] -> GetStringFromIndex caller".into(),
    })
}

// =============================================================================
// Step 9: SetupMethods + GetMethodName + GetMethodReturnType
// =============================================================================

struct SetupMethodsInfo {
    td_method_start: AluProgram,
    method_gcont_idx: AluProgram,
    method_flags: AluProgram,
    method_param_cnt: AluProgram,
}

fn analyze_setup_methods(
    text: &[u8],
    text_va: u64,
    setup_methods_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<SetupMethodsInfo, Il2CppError> {
    let insns = decode_rva_slice(text, text_va, setup_methods_rva, 0x560);

    // 1. Find `td_method_start`: `mov rcx, [r15 + 0x60]; movsxd r8, [rcx + 8]; xor/add r8, imm`
    let mut td_method_start: Option<AluProgram> = None;
    let mut xmm_mask_ins: Option<&Instruction> = None;
    let mut vm_pre = MicroVm::new();
    for (idx, ins) in insns.iter().enumerate() {
        if ins.mnemonic() == Mnemonic::Mov
            && ins.op_kind(0) == OpKind::Register
            && ins.op_kind(1) == OpKind::Memory
            && ins.memory_displacement64() == 0x60
        {
            vm_pre.set_reg(ins.op_register(0), SymVal::ptr(PtrTag::Record, 0));
            for sub in &insns[(idx + 1)..(idx + 6).min(insns.len())] {
                vm_pre.step(sub, env);
                if sub.op_count() > 0 && sub.op_kind(0) == OpKind::Register {
                    let v = vm_pre.get_reg(sub.op_register(0));
                    if matches!(
                        v.origin,
                        SymOrigin::MemLoad {
                            base: PtrTag::Record,
                            offset: 8,
                            ..
                        }
                    ) && !v.ops.is_empty()
                    {
                        td_method_start = Some(v.to_program());
                    }
                }
            }
        }
        if ins.mnemonic() == Mnemonic::Movdqa && ins.is_ip_rel_memory_operand() {
            xmm_mask_ins = Some(ins);
        }
    }

    // 2. Find the record-unpacking block after `add r12, r11` (where `r12` = MethodDef* and `r13` = k)
    // Anchor on `movzx reg, byte ptr [rec + 0x18]` (param_cnt) and walk backwards ~0x90 bytes to `[rec + 0x14]` (gcont_idx)!
    let gcont_pos = insns
        .iter()
        .position(|i| {
            i.mnemonic() == Mnemonic::Movzx
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == 0x14
                && i.memory_base() != Register::None
        })
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "SetupMethods::gcont_idx",
            detail: "failed to locate [MethodDef+0x14] load".into(),
        })?;
    let rec_reg = insns[gcont_pos].memory_base();

    // Find the `add key_reg, imm` right before `gcont_pos` (within 10 insns) to identify `key_reg` (`r13`)
    let key_reg = insns[gcont_pos.saturating_sub(12)..gcont_pos]
        .iter()
        .find(|i| i.mnemonic() == Mnemonic::Add && i.op_kind(1) == OpKind::Immediate32to64)
        .map_or(Register::R13, |i| i.op_register(0));

    // Find `out_reg` (`rbx`) from `mov [out_reg + 0x10], ecx` shortly after `gcont_pos`
    let out_reg = insns[gcont_pos..(gcont_pos + 10).min(insns.len())]
        .iter()
        .find(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op_kind(0) == OpKind::Memory
                && i.memory_displacement64() == 0x10
                && i.memory_base() != Register::None
        })
        .map_or(Register::RBX, Instruction::memory_base);

    let mut vm = MicroVm::new();
    if let Some(xi) = xmm_mask_ins {
        vm.step(xi, env);
    }
    vm.set_reg(rec_reg, SymVal::ptr(PtrTag::Record, 0));
    vm.set_reg(key_reg, SymVal::key(0));
    vm.set_reg(out_reg, SymVal::ptr(PtrTag::OutStruct, 0));

    for ins in &insns[gcont_pos..(gcont_pos + 45).min(insns.len())] {
        vm.step(ins, env);
        // Keep `key_reg` intact if an earlier conditional path clobbered nothing
        if ins.mnemonic() == Mnemonic::Mov
            && ins.op_kind(0) == OpKind::Memory
            && ins.memory_displacement64() == 0x2e
        {
            break;
        }
    }

    let method_gcont_idx = vm
        .out_stores
        .iter()
        .find(|s| matches!(s.value.origin, SymOrigin::MemLoad { offset: 0x14, .. }))
        .map(|s| s.value.to_program())
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "MethodDef::gcont_idx",
            detail: "failed to recover MethodDef+0x14 gcont_idx formula".into(),
        })?;

    let method_param_cnt = vm
        .out_stores
        .iter()
        .find(|s| matches!(s.value.origin, SymOrigin::MemLoad { offset: 0x18, .. }))
        .map(|s| s.value.to_program())
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "MethodDef::param_cnt",
            detail: "failed to recover MethodDef+0x18 param_cnt formula".into(),
        })?;

    let flags_xmm = vm
        .out_xmm_stores
        .iter()
        .find(|s| s.offset == 0x2a)
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "MethodDef::flags",
            detail: "failed to capture movd [MethodInfo+0x2a] XMM flags mask".into(),
        })?;
    let flags_xor = (flags_xmm.value & 0xffff) as u16;
    let method_flags = AluProgram {
        ops: vec![
            AluOp::XorKey,
            AluOp::XorImm(u64::from(flags_xor)),
            AluOp::Mask16,
        ],
    };

    Ok(SetupMethodsInfo {
        td_method_start: td_method_start.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::method_start",
            detail: "failed to recover TypeDef+0x08 method_start formula".into(),
        })?,
        method_gcont_idx,
        method_flags,
        method_param_cnt,
    })
}

fn discover_method_name_formula(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    methods_hdr_off: usize,
    get_string_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<AluProgram, Il2CppError> {
    let calls = find_direct_calls_to(text, text_va, win_start, win_end, get_string_rva);
    for call_rva in calls {
        let start = call_rva.saturating_sub(0x70);
        let insns = decode_rva_slice(text, text_va, start, 0x78);
        // Check if this block reads `[MetaHdr + methods_hdr_off]`
        let Some(hdr_pos) = insns.iter().position(|i| {
            i.ip() < call_rva
                && i.op_count() >= 2
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == methods_hdr_off as u64
        }) else {
            continue;
        };
        let mut vm = MicroVm::new();
        // Seed the MetaHdr base register and the index register of the first `imul` after `hdr_pos`
        let hdr_base = insns[hdr_pos].memory_base();
        if hdr_base != Register::None {
            vm.set_reg(hdr_base, SymVal::ptr(PtrTag::MetaHdr, 0));
        }
        let mut seeded_idx = false;
        let lo = hdr_pos.saturating_sub(2);
        for ins in &insns[lo..] {
            if ins.ip() >= call_rva {
                break;
            }
            if !seeded_idx
                && ins.mnemonic() == Mnemonic::Imul
                && ins.op_count() == 3
                && ins.op_kind(1) == OpKind::Register
            {
                vm.set_reg(ins.op_register(1), SymVal::input(0));
                seeded_idx = true;
            }
            vm.step(ins, env);
        }
        let ecx = vm.get_reg(Register::RCX);
        if matches!(ecx.origin, SymOrigin::MemLoad { offset: 0, .. })
            && !vm.captured_keys.is_empty()
        {
            return Ok(ecx.to_program());
        }
    }
    Err(Il2CppError::MicroEvalFailed {
        target: "MethodDef::name_idx",
        detail: "failed to locate MethodDef+0x0 -> GetStringFromIndex caller".into(),
    })
}

fn discover_method_ret_type_formula(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    methods_hdr_off: usize,
    types_disp: u64,
    env: &MicroEnv<'_>,
) -> Result<AluProgram, Il2CppError> {
    // Find MetaHdr references in `runtime_win` followed by `[hdr + methods_hdr_off]`, `[table + 8]`, `cmp -1`, `[MetaReg + types_disp]`
    let meta_hdr_slot = env
        .global_slots
        .iter()
        .find_map(|(&k, &v)| (v == PtrTag::MetaHdr).then_some(k))
        .ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "MetaHdr",
            detail: "missing MetaHdr slot in env".into(),
        })?;
    let refs = find_rip_mov_refs(
        &text[(win_start - text_va) as usize..(win_end - text_va) as usize],
        win_start,
        meta_hdr_slot,
    );

    for rva in refs {
        let insns = decode_rva_slice(text, text_va, rva, 0x85);
        let reads_methods_hdr = insns.iter().take(6).any(|i| {
            i.op_count() >= 2
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == methods_hdr_off as u64
        });
        if !reads_methods_hdr {
            continue;
        }
        let uses_types_disp = insns.iter().any(|i| {
            i.op_count() >= 2
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == types_disp
        });
        if !uses_types_disp {
            continue;
        }
        let mut vm = MicroVm::new();
        let mut seeded = false;
        for ins in &insns {
            if !seeded
                && ins.mnemonic() == Mnemonic::Imul
                && ins.op_count() == 3
                && ins.op_kind(1) == OpKind::Register
            {
                vm.set_reg(ins.op_register(1), SymVal::input(0));
                seeded = true;
            }
            if ins.mnemonic() == Mnemonic::Cmp
                && ins.op_kind(0) == OpKind::Register
                && (ins.immediate(1) as u32 == u32::MAX)
            {
                let v = vm.get_reg(ins.op_register(0));
                if matches!(v.origin, SymOrigin::MemLoad { offset: 8, .. })
                    && !vm.captured_keys.is_empty()
                {
                    return Ok(v.to_program());
                }
            }
            vm.step(ins, env);
        }
    }
    Err(Il2CppError::MicroEvalFailed {
        target: "MethodDef::ret_type",
        detail: "failed to locate MethodDef+0x8 return type decoder".into(),
    })
}

// =============================================================================
// Step 10: SetupFields
// =============================================================================

struct SetupFieldsInfo {
    fields_off: usize,
    field_offs_off: usize,
    td_field_count: AluProgram,
    td_field_start: AluProgram,
    r12_init: AluProgram,
    r12_step: u32,
    field_type_idx: AluProgram,
    field_name_idx: AluProgram,
}

#[allow(clippy::too_many_lines)]
fn discover_setup_fields(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    get_string_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<SetupFieldsInfo, Il2CppError> {
    // Anchor: `test r32, 0x0100_0000` (`f7 c0..c7 00 00 00 01`) preceded within 0x80 bytes by `call get_string_rva`
    let s_off = (win_start - text_va) as usize;
    let e_off = (win_end - text_va) as usize;
    let win = &text[s_off..e_off];
    let str_calls = find_direct_calls_to(text, text_va, win_start, win_end, get_string_rva);

    let mut test_hit: Option<(u64, u64)> = None;
    for i in 0..win.len().saturating_sub(6) {
        if win[i] == 0xf7
            && (win[i + 1] & 0xf8) == 0xc0
            && win[i + 2..i + 6] == [0x00, 0x00, 0x00, 0x01]
        {
            let rva = win_start + i as u64;
            if let Some(&call_rva) = str_calls.iter().find(|&&c| c < rva && rva - c < 0x80) {
                test_hit = Some((rva, call_rva));
                break;
            }
        }
    }
    let (test_rva, call_rva) = test_hit.ok_or_else(|| Il2CppError::AnchorNotFound {
        anchor: "SetupFields",
        detail: "failed to locate `test r32, 0x1000000` after GetStringFromIndex call".into(),
    })?;

    // Decode window covering `td.field_count` (`-0x300`), `td.field_start` + `r12_init` (`-0x1a0`),
    // loop body (`call_rva`), and `field_offs_off` (`test_rva`).
    let block_start = test_rva.saturating_sub(0x300);
    let insns = decode_rva_slice(text, text_va, block_start, 0x340);

    // 1. td_field_count (`[rax + 0x32]`)
    let mut td_field_count: Option<AluProgram> = None;
    for (idx, ins) in insns.iter().enumerate() {
        if ins.mnemonic() == Mnemonic::Movzx
            && ins.op_kind(1) == OpKind::Memory
            && ins.memory_displacement64() == 0x32
        {
            let mut vm = MicroVm::new();
            vm.set_reg(ins.memory_base(), SymVal::ptr(PtrTag::Record, 0));
            vm.step(ins, env);
            if let Some(next) = insns.get(idx + 1) {
                vm.step(next, env);
                let v = vm.get_reg(next.op_register(0));
                if matches!(v.origin, SymOrigin::MemLoad { offset: 0x32, .. }) {
                    td_field_count = Some(v.to_program());
                    break;
                }
            }
        }
    }

    // 2. td_field_start (`[rbx + 0x20]`), r12_init (`imul + sub`), r12_step (`add r12d, imm`)
    let fs_pos = insns
        .iter()
        .position(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == 0x20
                && i.ip() < call_rva
                && call_rva - i.ip() < 0x180
        })
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "SetupFields::field_start",
            detail: "failed to locate [TypeDef+0x20] field_start load".into(),
        })?;

    let mut vm_pre = MicroVm::new();
    let raw_fs_reg = insns[fs_pos].op_register(0);
    vm_pre.set_reg(insns[fs_pos].memory_base(), SymVal::ptr(PtrTag::Record, 0));

    let mut td_field_start: Option<AluProgram> = None;
    let mut r12_init: Option<AluProgram> = None;
    let mut r12_reg = Register::R12;
    let mut r12_step: Option<u32> = None;

    // First extract `td_field_start` from the 3 instructions at `fs_pos`
    for ins in &insns[fs_pos..(fs_pos + 4).min(insns.len())] {
        vm_pre.step(ins, env);
        if ins.mnemonic() == Mnemonic::Lea
            && ins.memory_index() == Register::None
            && td_field_start.is_none()
        {
            let v = vm_pre.get_reg(ins.op_register(0));
            if matches!(v.origin, SymOrigin::MemLoad { offset: 0x20, .. }) {
                td_field_start = Some(v.to_program());
            }
        }
    }

    // Now seed `raw_fs_reg` as `Input` and scan forward to `call_rva` for `r12_init` and `r12_step`
    let mut vm_r12 = MicroVm::new();
    vm_r12.set_reg(raw_fs_reg, SymVal::input(0));
    for ins in &insns[(fs_pos + 1)..] {
        if ins.ip() >= call_rva {
            break;
        }
        // `add r12d, step_c` in the loop tail (right before `add r13, 0x20`)
        if ins.mnemonic() == Mnemonic::Add
            && ins.op_kind(0) == OpKind::Register
            && ins.op_kind(1) == OpKind::Immediate32
            && gpr_index(ins.op_register(0)) == gpr_index(r12_reg)
            && r12_init.is_some()
            && r12_step.is_none()
        {
            r12_step = Some(ins.immediate32());
        }
        vm_r12.step(ins, env);
        if r12_init.is_none()
            && matches!(
                ins.mnemonic(),
                Mnemonic::Sub | Mnemonic::Add | Mnemonic::Xor
            )
            && ins.op_kind(0) == OpKind::Register
        {
            let v = vm_r12.get_reg(ins.op_register(0));
            if v.origin == SymOrigin::Input && v.ops.len() >= 2 {
                r12_init = Some(v.to_program());
                r12_reg = ins.op_register(0);
            }
        }
    }

    // 3. Loop body (`fields_off`, `field_type_idx`, `field_name_idx`, `field_offs_off`)
    let loop_pos = insns
        .iter()
        .position(|i| {
            i.ip() < call_rva
                && call_rva - i.ip() < 0x60
                && i.mnemonic() == Mnemonic::Lea
                && i.memory_index() != Register::None
        })
        .ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "SetupFields::loop_body",
            detail: "failed to locate FieldDef loop entry".into(),
        })?;

    let mut vm_loop = MicroVm::new();
    vm_loop.set_reg(Register::RAX, SymVal::ptr(PtrTag::MetaHdr, 0));
    vm_loop.set_reg(Register::RCX, SymVal::ptr(PtrTag::GlobalMeta, 0));
    vm_loop.set_reg(r12_reg, SymVal::key(0));

    let mut fields_off: Option<usize> = None;
    let mut field_type_idx: Option<AluProgram> = None;
    let mut field_name_idx: Option<AluProgram> = None;
    let mut field_offs_off: Option<usize> = None;

    for ins in &insns[loop_pos..] {
        if ins.ip() == call_rva {
            let ecx = vm_loop.get_reg(Register::RCX);
            if matches!(ecx.origin, SymOrigin::MemLoad { offset: 0, .. }) {
                field_name_idx = Some(ecx.to_program());
            }
            continue;
        }
        if ins.ip() > test_rva {
            break;
        }
        if ins.mnemonic() == Mnemonic::Cmp
            && ins.op_kind(0) == OpKind::Register
            && (ins.immediate(1) as u32 == u32::MAX)
            && field_type_idx.is_none()
        {
            let v = vm_loop.get_reg(ins.op_register(0));
            if matches!(v.origin, SymOrigin::MemLoad { offset: 4, .. }) {
                field_type_idx = Some(v.to_program());
            }
        }
        // Skip the `xor ecx, ecx` else-branch between `jmp` and `r15`
        if ins.mnemonic() == Mnemonic::Jmp && ins.ip() < call_rva {
            continue;
        }
        vm_loop.step(ins, env);

        if ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
            let v = vm_loop.get_reg(ins.op_register(0));
            if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                && v.hdr_off.is_some()
            {
                if fields_off.is_none() && ins.ip() < call_rva {
                    fields_off = Some(off);
                } else if field_offs_off.is_none() && ins.ip() > call_rva {
                    field_offs_off = Some(off);
                }
            }
        }
    }

    Ok(SetupFieldsInfo {
        fields_off: fields_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "fields_off",
            detail: "failed to recover fields offset in SetupFields".into(),
        })?,
        field_offs_off: field_offs_off.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "field_offs_off",
            detail: "failed to recover fieldOffsets offset in SetupFields".into(),
        })?,
        td_field_count: td_field_count.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::field_count",
            detail: "failed to recover TypeDef+0x32 field_count".into(),
        })?,
        td_field_start: td_field_start.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "TypeDef::field_start",
            detail: "failed to recover TypeDef+0x20 field_start".into(),
        })?,
        r12_init: r12_init.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "FieldDef::r12_init",
            detail: "failed to recover FieldDef initial r12 formula".into(),
        })?,
        r12_step: r12_step.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "FieldDef::r12_step",
            detail: "failed to recover FieldDef r12 step".into(),
        })?,
        field_type_idx: field_type_idx.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "FieldDef::type_idx",
            detail: "failed to recover FieldDef+0x4 type_idx".into(),
        })?,
        field_name_idx: field_name_idx.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "FieldDef::name_idx",
            detail: "failed to recover FieldDef+0x0 name_idx".into(),
        })?,
    })
}

// =============================================================================
// Step 11: GetParameters
// =============================================================================

struct GetParametersInfo {
    params_off: usize,
    method_param_start: AluProgram,
    param_key: AluProgram,
    param_type_idx: AluProgram,
    param_name_idx: AluProgram,
}

#[allow(clippy::too_many_arguments)]
fn discover_get_parameters(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    methods_hdr_off: usize,
    types_disp: u64,
    get_string_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<GetParametersInfo, Il2CppError> {
    let calls = find_direct_calls_to(text, text_va, win_start, win_end, get_string_rva);
    for call_rva in calls {
        // Check if followed within 0x28 bytes by `cmp reg, -1` and `[MetaReg + types_disp]` nearby (before or after)
        let around = decode_rva_slice(text, text_va, call_rva.saturating_sub(0x80), 0xb0);
        let has_cmp_neg1_after = around.iter().any(|i| {
            i.ip() > call_rva
                && i.ip() - call_rva < 0x24
                && i.mnemonic() == Mnemonic::Cmp
                && (i.immediate(1) as u32 == u32::MAX)
        });
        if !has_cmp_neg1_after {
            continue;
        }
        // Check if `types_disp` is referenced within -0x90..+0x20 of `call_rva` (remember `0x3f87bbd` is right above `0x3f87c4a`!)
        let wide = decode_rva_slice(text, text_va, call_rva.saturating_sub(0x230), 0x260);
        let has_types = wide.iter().any(|i| {
            i.op_count() >= 2
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == types_disp
        });
        let has_methods = wide.iter().any(|i| {
            i.ip() < call_rva
                && i.op_count() >= 2
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == methods_hdr_off as u64
        });
        if !has_types || !has_methods {
            continue;
        }

        // Locate the `mov reg, [rip -> MetaHdr]` load inside `around` before `call_rva`
        let Some(hdr_load_pos) = around.iter().rposition(|i| {
            i.ip() < call_rva
                && i.is_ip_rel_memory_operand()
                && env.global_slots.get(&i.ip_rel_memory_address()) == Some(&PtrTag::MetaHdr)
        }) else {
            continue;
        };

        // 1. Recover `method_param_start` from the ~6 instructions right before `hdr_load_pos` (`[r13 + 4]`)
        let mut method_param_start: Option<AluProgram> = None;
        if let Some(ps_pos) = around[..hdr_load_pos].iter().rposition(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == 4
                && i.memory_base() != Register::None
        }) {
            let mut vm_ps = MicroVm::new();
            vm_ps.set_reg(around[ps_pos].memory_base(), SymVal::ptr(PtrTag::Record, 0));
            // Any `[rbp + disp]` read in these 4 instructions holds the saved MethodDef key!
            for ins in &around[ps_pos..hdr_load_pos] {
                if ins.op_count() >= 2
                    && ins.op_kind(1) == OpKind::Memory
                    && ins.memory_base() == Register::RBP
                {
                    let off = vm_ps.get_reg(Register::RBP).ptr_disp
                        + (ins.memory_displacement64() as i64);
                    vm_ps.stack.insert(off, SymVal::key(0));
                }
                if ins.mnemonic() == Mnemonic::Add && ins.op_kind(1) == OpKind::Register {
                    // Stop before `add ebx, esi` (loop counter addition)
                    break;
                }
                vm_ps.step(ins, env);
            }
            let dst = around[ps_pos].op_register(0);
            let v = vm_ps.get_reg(dst);
            if matches!(v.origin, SymOrigin::MemLoad { offset: 4, .. }) {
                method_param_start = Some(v.to_program());
            }
        }

        // 2. Recover `params_off`, `param_key`, `param_name_idx`, `param_type_idx`
        let start_p = hdr_load_pos;
        let mut vm = MicroVm::new();
        // Identify index register (`rbx`) from `mov rax, rbx` right after `add r14, [GlobalMeta]`
        let mut params_off: Option<usize> = None;
        let mut param_name_idx: Option<AluProgram> = None;
        let mut param_type_idx: Option<AluProgram> = None;
        let mut seeded_pidx = false;

        for ins in &around[start_p..] {
            if ins.ip() == call_rva {
                let ecx = vm.get_reg(Register::RCX);
                if matches!(ecx.origin, SymOrigin::MemLoad { offset: 4, .. }) {
                    param_name_idx = Some(ecx.to_program());
                }
                continue;
            }
            if ins.mnemonic() == Mnemonic::Cmp
                && ins.op_kind(0) == OpKind::Register
                && (ins.immediate(1) as u32 == u32::MAX)
                && ins.ip() > call_rva
            {
                let v = vm.get_reg(ins.op_register(0));
                if matches!(v.origin, SymOrigin::MemLoad { offset: 0, .. }) {
                    param_type_idx = Some(v.to_program());
                }
                break;
            }
            if !seeded_pidx
                && params_off.is_some()
                && ins.mnemonic() == Mnemonic::Mov
                && ins.op_kind(0) == OpKind::Register
                && ins.op_kind(1) == OpKind::Register
            {
                vm.set_reg(ins.op_register(1), SymVal::input(0));
                seeded_pidx = true;
            }
            vm.step(ins, env);
            if params_off.is_none() && ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
                let v = vm.get_reg(ins.op_register(0));
                if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                    && v.hdr_off.is_some()
                {
                    params_off = Some(off);
                }
            }
        }

        if let (Some(po), Some(mps), Some(pk), Some(pni), Some(pti)) = (
            params_off,
            method_param_start,
            vm.captured_keys.first().cloned(),
            param_name_idx,
            param_type_idx,
        ) {
            return Ok(GetParametersInfo {
                params_off: po,
                method_param_start: mps,
                param_key: pk,
                param_type_idx: pti,
                param_name_idx: pni,
            });
        }
    }

    Err(Il2CppError::AnchorNotFound {
        anchor: "GetParameters",
        detail: "failed to locate ParameterDef decoder block".into(),
    })
}

// =============================================================================
// Step 12a: FieldDefaultValues & DefaultValueData
// =============================================================================

struct FieldDefaultValuesInfo {
    fld_def_off: usize,
    fld_def_count: usize,
    def_data_off: usize,
}

fn discover_field_default_values(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    env: &MicroEnv<'_>,
) -> Result<FieldDefaultValuesInfo, Il2CppError> {
    // Anchor: magic div-12 (`0xaaaaaaaaaaaaaaab` = `ab aa aa aa aa aa aa aa`) in `runtime_win`
    // where `[reg + 0x20]` (`td.field_start`) is read AND `[reg + 8]` is compared inside an `add reg, 0xc` loop!
    let s_off = (win_start - text_va) as usize;
    let e_off = (win_end - text_va) as usize;
    let magic = 0xaaaa_aaaa_aaaa_aaabu64.to_le_bytes();
    let hits = find_all_subslice(&text[s_off..e_off], &magic);

    for rel in hits {
        let rva = win_start + rel as u64;
        let insns = decode_rva_slice(text, text_va, rva.saturating_sub(0x20), 0x160);

        let has_field_start_20 = insns.iter().any(|i| {
            i.op_count() >= 2 && i.op_kind(1) == OpKind::Memory && i.memory_displacement64() == 0x20
        });
        let has_stride_12 = insns
            .iter()
            .any(|i| i.mnemonic() == Mnemonic::Add && is_imm_eq(i, 1, 0xc));
        let compares_plus8 = insns.iter().any(|i| {
            i.mnemonic() == Mnemonic::Movsxd
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == 8
        });
        if !(has_field_start_20 && has_stride_12 && compares_plus8) {
            continue;
        }

        let mut vm = MicroVm::new();
        let mut fld_def_count: Option<usize> = None;
        let mut fld_def_off: Option<usize> = None;
        let mut def_data_off: Option<usize> = None;

        for ins in &insns {
            if ins.mnemonic() == Mnemonic::Mul && ins.op_kind(0) == OpKind::Register {
                let mult = vm.read_reg_sized(ins.op_register(0)).concrete;
                if mult == 0xaaaa_aaaa_aaaa_aaab {
                    let sz = vm.regs[0].concrete as u32;
                    fld_def_count = Some((sz / 12) as usize);
                }
            }
            vm.step(ins, env);
            if ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
                let v = vm.get_reg(ins.op_register(0));
                if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                    && v.hdr_off.is_some()
                {
                    if fld_def_off.is_none() {
                        fld_def_off = Some(off);
                    } else if def_data_off.is_none() && Some(off) != fld_def_off {
                        def_data_off = Some(off);
                    }
                }
            }
        }

        if let (Some(cnt), Some(off), Some(ddo)) = (fld_def_count, fld_def_off, def_data_off) {
            return Ok(FieldDefaultValuesInfo {
                fld_def_off: off,
                fld_def_count: cnt,
                def_data_off: ddo,
            });
        }
    }

    Err(Il2CppError::AnchorNotFound {
        anchor: "FieldDefaultValues",
        detail: "failed to locate div-12 FieldDefaultValues lookup in runtime window".into(),
    })
}

// =============================================================================
// Step 12b: GetGenericParameter (stride-14 + GetStringFromIndex)
// =============================================================================

struct GenericParameterInfo {
    gparam_off: usize,
    gparam_hdr_off: usize,
    key: AluProgram,
    name_idx: AluProgram,
}

fn discover_generic_parameter(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    get_string_rva: u64,
    env: &MicroEnv<'_>,
) -> Result<GenericParameterInfo, Il2CppError> {
    let calls = find_direct_calls_to(text, text_va, win_start, win_end, get_string_rva);
    for call_rva in calls {
        let start = call_rva.saturating_sub(0x80);
        let insns = decode_rva_slice(text, text_va, start, 0x88);

        // Look for stride-14 (`shl r, 4; sub r, idx; sub r, idx`) before `call_rva`
        let Some(shl4_pos) = insns.windows(3).position(|w| {
            w[0].ip() < call_rva
                && w[0].mnemonic() == Mnemonic::Shl
                && is_imm_eq(&w[0], 1, 4)
                && w[1].mnemonic() == Mnemonic::Sub
                && w[2].mnemonic() == Mnemonic::Sub
                && w[1].op_register(0) == w[0].op_register(0)
                && w[2].op_register(0) == w[0].op_register(0)
                && w[1].op_register(1) == w[2].op_register(1)
        }) else {
            continue;
        };

        let idx_reg = insns[shl4_pos + 1].op_register(1);
        // Find the `MetaHdr` load right before `shl4_pos` (or within 0x80 before `call_rva`)
        let hdr_start = insns
            .iter()
            .position(|i| {
                i.ip() < call_rva
                    && i.is_ip_rel_memory_operand()
                    && env.global_slots.get(&i.ip_rel_memory_address()) == Some(&PtrTag::MetaHdr)
            })
            .unwrap_or(0);

        let mut vm = MicroVm::new();
        vm.set_reg(idx_reg, SymVal::input(0));
        let mut gparam_off: Option<usize> = None;
        let mut gparam_hdr_off: Option<usize> = None;

        for ins in &insns[hdr_start..] {
            if ins.ip() >= call_rva {
                break;
            }
            // If `idx_reg` is initialized from another reg before `shl4_pos`, keep `idx_reg` as Input!
            if ins.ip() < insns[shl4_pos].ip()
                && ins.op_count() > 0
                && ins.op_kind(0) == OpKind::Register
                && gpr_index(ins.op_register(0)) == gpr_index(idx_reg)
            {
                vm.set_reg(idx_reg, SymVal::input(0));
                continue;
            }
            vm.step(ins, env);
            if gparam_off.is_none() && ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
                let v = vm.get_reg(ins.op_register(0));
                if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                    && let Some(ho) = v.hdr_off
                {
                    gparam_off = Some(off);
                    gparam_hdr_off = Some(ho);
                }
            }
        }

        let ecx = vm.get_reg(Register::RCX);
        if let (Some(off), Some(ho), Some(key)) = (
            gparam_off,
            gparam_hdr_off,
            vm.captured_keys.first().cloned(),
        ) && matches!(ecx.origin, SymOrigin::MemLoad { offset: 0, .. })
        {
            return Ok(GenericParameterInfo {
                gparam_off: off,
                gparam_hdr_off: ho,
                key,
                name_idx: ecx.to_program(),
            });
        }
    }

    Err(Il2CppError::AnchorNotFound {
        anchor: "GetGenericParameter",
        detail: "failed to locate stride-14 GenericParameter -> GetStringFromIndex block".into(),
    })
}

// =============================================================================
// Step 12c: GetGenericContainer
// =============================================================================

struct GenericContainerInfo {
    gcont_off: usize,
    key: AluProgram,
    type_argc: AluProgram,
    gp_start: AluProgram,
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn discover_generic_container(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    get_type_info_wrapper_rva: u64,
    get_method_info_rva: u64,
    gparam_hdr_off: usize,
    env: &MicroEnv<'_>,
) -> Result<GenericContainerInfo, Il2CppError> {
    // Part 1: Anchor `gcont_off` + `gcont_key` on the unique block calling BOTH
    // `GetTypeInfoFromTypeDefIndex` and `GetMethodInfoFromMethodDefinitionIndex` within 0x20 bytes!
    let ti_calls =
        find_direct_calls_to(text, text_va, win_start, win_end, get_type_info_wrapper_rva);
    let mi_calls = find_direct_calls_to(text, text_va, win_start, win_end, get_method_info_rva);

    let meta_hdr_slot = env
        .global_slots
        .iter()
        .find_map(|(&k, &v)| (v == PtrTag::MetaHdr).then_some(k))
        .ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "MetaHdr",
            detail: "missing MetaHdr slot".into(),
        })?;

    let mut found_gcont: Option<(usize, usize, AluProgram)> = None;
    for &t in &ti_calls {
        if !mi_calls.iter().any(|&m| m > t && m - t < 0x20) {
            continue;
        }
        let search_lo = t.saturating_sub(0xa0);
        let hdr_refs = find_rip_mov_refs(
            &text[(search_lo - text_va) as usize..(t - text_va) as usize],
            search_lo,
            meta_hdr_slot,
        );
        let Some(&hdr_rva) = hdr_refs.last() else {
            continue;
        };
        let insns = decode_rva_slice(text, text_va, hdr_rva, ((t - hdr_rva) as usize) + 0x10);
        if !insns
            .iter()
            .any(|i| i.mnemonic() == Mnemonic::Shl && is_imm_eq(i, 1, 4))
        {
            continue;
        }

        let mut vm = MicroVm::new();
        let mut gcont_off: Option<usize> = None;
        let mut gcont_hdr_off: Option<usize> = None;
        let mut gcont_key: Option<AluProgram> = None;
        let mut seeded = false;

        for ins in &insns {
            if ins.ip() >= t {
                break;
            }
            if !seeded
                && ins.mnemonic() == Mnemonic::Imul
                && ins.op_count() == 2
                && ins.op_kind(1) == OpKind::Register
            {
                vm.set_reg(ins.op_register(1), SymVal::input(0));
                seeded = true;
            }
            if ins.mnemonic() == Mnemonic::Cmp
                && ins.op_kind(0) == OpKind::Register
                && ins.op_kind(1) == OpKind::Register
                && gcont_key.is_none()
            {
                let a = vm.get_reg(ins.op_register(0));
                let b = vm.get_reg(ins.op_register(1));
                if a.origin == SymOrigin::Input && a.ops.len() >= 3 {
                    gcont_key = Some(a.to_program());
                } else if b.origin == SymOrigin::Input && b.ops.len() >= 3 {
                    gcont_key = Some(b.to_program());
                }
            }
            vm.step(ins, env);
            if gcont_off.is_none() && ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
                let v = vm.get_reg(ins.op_register(0));
                if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                    && let Some(ho) = v.hdr_off
                {
                    gcont_off = Some(off);
                    gcont_hdr_off = Some(ho);
                }
            }
        }
        let key = gcont_key.or_else(|| vm.captured_keys.first().cloned());
        if let (Some(off), Some(ho), Some(k)) = (gcont_off, gcont_hdr_off, key) {
            found_gcont = Some((off, ho, k));
            break;
        }
    }

    let (gcont_off, gcont_hdr_off, gcont_key) =
        found_gcont.ok_or_else(|| Il2CppError::AnchorNotFound {
            anchor: "GetGenericContainer",
            detail: "failed to locate GenericContainer stride-16 dispatch block".into(),
        })?;

    // Part 2: Recover `type_argc` ([ptr + 0]) and `gp_start` ([ptr + 0xc]) from a caller that reads
    // BOTH `[MetaHdr + gcont_hdr_off]` and `[MetaHdr + gparam_hdr_off]` within 0x180 bytes!
    let refs = find_rip_mov_refs(
        &text[(win_start - text_va) as usize..(win_end - text_va) as usize],
        win_start,
        meta_hdr_slot,
    );

    let mut type_argc: Option<AluProgram> = None;
    let mut gp_start: Option<AluProgram> = None;

    for rva in refs {
        let block = decode_rva_slice(text, text_va, rva, 0x160);
        let reads_gcont = block.iter().take(6).any(|i| {
            i.op_count() >= 2
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == gcont_hdr_off as u64
        });
        if !reads_gcont {
            continue;
        }
        let reads_gparam = block.iter().any(|i| {
            i.op_count() >= 2
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == gparam_hdr_off as u64
        });
        if !reads_gparam {
            continue;
        }

        // Run MicroVm across `block`, seeding the 2-operand `imul reg, idx` input!
        let mut vm2 = MicroVm::new();
        let mut seeded2 = false;
        for ins in &block {
            if !seeded2
                && ins.mnemonic() == Mnemonic::Imul
                && ins.op_count() == 2
                && ins.op_kind(1) == OpKind::Register
            {
                vm2.set_reg(ins.op_register(1), SymVal::input(0));
                seeded2 = true;
            }
            if ins.mnemonic() == Mnemonic::Call {
                continue;
            }
            vm2.step(ins, env);
            if ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
                let v = vm2.get_reg(ins.op_register(0));
                if let SymOrigin::MemLoad {
                    base: PtrTag::Table(off),
                    offset,
                    ..
                } = v.origin
                    && off == gcont_off
                    && v.ops
                        .iter()
                        .any(|o| matches!(o, AluOp::XorKey | AluOp::AddKey | AluOp::SubKey))
                {
                    if offset == 0 && type_argc.is_none() {
                        type_argc = Some(v.to_program());
                    } else if offset == 0xc && gp_start.is_none() {
                        gp_start = Some(v.to_program());
                    }
                }
            }
        }
        if type_argc.is_some() && gp_start.is_some() {
            break;
        }
    }

    // Fallback: if `type_argc` & `gp_start` are spilled to `[rsp+0x30]` (like `0x03f7038c`)
    if type_argc.is_none() || gp_start.is_none() {
        for rva in &find_rip_mov_refs(
            &text[(win_start - text_va) as usize..(win_end - text_va) as usize],
            win_start,
            meta_hdr_slot,
        ) {
            let block = decode_rva_slice(text, text_va, rva.saturating_sub(0x80), 0xa0);
            let reads_gparam = block.iter().any(|i| {
                i.ip() >= *rva
                    && i.op_count() >= 2
                    && i.op_kind(1) == OpKind::Memory
                    && i.memory_displacement64() == gparam_hdr_off as u64
            });
            if !reads_gparam {
                continue;
            }
            // Look for `[reg + 0]` and `[reg + 0xc]` with `xor reg, [rsp+disp]` before `*rva`
            let mut vm3 = MicroVm::new();
            for ins in &block {
                if ins.ip() >= *rva {
                    break;
                }
                if ins.mnemonic() == Mnemonic::Mov
                    && ins.op_kind(0) == OpKind::Register
                    && ins.op_kind(1) == OpKind::Memory
                    && ins.memory_base() == Register::RSP
                {
                    vm3.set_reg(ins.op_register(0), SymVal::ptr(PtrTag::Record, 0));
                    continue;
                }
                if ins.mnemonic() == Mnemonic::Xor
                    && ins.op_kind(1) == OpKind::Memory
                    && ins.memory_base() == Register::RSP
                {
                    let dst = ins.op_register(0);
                    let mut v = vm3.read_reg_sized(dst);
                    if matches!(v.origin, SymOrigin::MemLoad { .. }) {
                        v.ops.push(AluOp::XorKey);
                        vm3.write_reg_sized(dst, v.clone());
                        if let SymOrigin::MemLoad { offset, .. } = v.origin {
                            if offset == 0 && type_argc.is_none() {
                                type_argc = Some(v.to_program());
                            } else if offset == 0xc && gp_start.is_none() {
                                gp_start = Some(v.to_program());
                            }
                        }
                    }
                    continue;
                }
                vm3.step(ins, env);
            }
            if type_argc.is_some() && gp_start.is_some() {
                break;
            }
        }
    }

    Ok(GenericContainerInfo {
        gcont_off,
        key: gcont_key,
        type_argc: type_argc.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "GenericContainer::type_argc",
            detail: "failed to recover GenericContainer+0x0 type_argc formula".into(),
        })?,
        gp_start: gp_start.ok_or_else(|| Il2CppError::MicroEvalFailed {
            target: "GenericContainer::gp_start",
            detail: "failed to recover GenericContainer+0xc gp_start formula".into(),
        })?,
    })
}

// =============================================================================
// Step 12d: SetupInterfaces (optional)
// =============================================================================

struct SetupInterfacesInfo {
    ifaces_off: usize,
    td_ifaces_start: AluProgram,
    td_ifaces_count: AluProgram,
}

fn discover_setup_interfaces(
    text: &[u8],
    text_va: u64,
    win_start: u64,
    win_end: u64,
    class_from_il2cpp_type_rva: u64,
    env: &MicroEnv<'_>,
) -> Option<SetupInterfacesInfo> {
    let calls = find_direct_calls_to(
        text,
        text_va,
        win_start,
        win_end,
        class_from_il2cpp_type_rva,
    );
    for call_rva in calls {
        let block = decode_rva_slice(text, text_va, call_rva, 0x90);
        let pos36 = block.iter().position(|i| {
            i.mnemonic() == Mnemonic::Movzx
                && i.op_kind(1) == OpKind::Memory
                && i.memory_displacement64() == 0x36
        })?;
        let mut vm = MicroVm::new();
        vm.set_reg(block[pos36].memory_base(), SymVal::ptr(PtrTag::Record, 0));
        let mut td_ifaces_start = None;
        let mut ifaces_off = None;
        let mut td_ifaces_count = None;

        for ins in &block[pos36..] {
            if ins.mnemonic() == Mnemonic::Movzx
                && ins.op_kind(1) == OpKind::Memory
                && ins.memory_displacement64() == 0x44
            {
                vm.set_reg(ins.memory_base(), SymVal::ptr(PtrTag::Record, 0));
            }
            vm.step(ins, env);
            if ins.op_count() > 0 && ins.op_kind(0) == OpKind::Register {
                let v = vm.get_reg(ins.op_register(0));
                if matches!(v.origin, SymOrigin::MemLoad { offset: 0x36, .. })
                    && !v.ops.is_empty()
                    && td_ifaces_start.is_none()
                {
                    td_ifaces_start = Some(v.to_program());
                }
                if let SymOrigin::Ptr(PtrTag::Table(off)) = v.origin
                    && v.hdr_off.is_some()
                    && ifaces_off.is_none()
                {
                    ifaces_off = Some(off);
                }
                if matches!(v.origin, SymOrigin::MemLoad { offset: 0x44, .. })
                    && !v.ops.is_empty()
                    && td_ifaces_count.is_none()
                {
                    td_ifaces_count = Some(v.to_program());
                }
            }
        }
        if let (Some(off), Some(st), Some(cnt)) = (ifaces_off, td_ifaces_start, td_ifaces_count) {
            return Some(SetupInterfacesInfo {
                ifaces_off: off,
                td_ifaces_start: st,
                td_ifaces_count: cnt,
            });
        }
    }
    None
}
