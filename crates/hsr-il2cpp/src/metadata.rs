#![allow(
    clippy::cast_possible_wrap,
    clippy::too_many_lines,
    clippy::similar_names
)]
//! High-level IL2CPP metadata decoder and queryable schema model.
//!
//! Decodes all images, types, fields, methods, parameters, enum underlying types,
//! `TypeInfo`/`MethodInfo` `.data` slot maps, and code string literals in parallel using
//! `rayon`, self-validates immediately, and drops all raw section/metadata buffers before
//! returning so resident memory stays compact.

use crate::anchor::{RecoveredParams, discover_params};
use crate::error::Il2CppError;
use crate::pe::{PeImage, locate_game_files, read_i32_le, read_u16_le, read_u32_le, read_u64_le};
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;
use tracing::info;

/// Wire encoding category for C# `enum` types in `FCOEMCEDLNL` binary streams
/// (matches `HSRS` `enum_wire: u8` specification).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EnumWireKind {
    /// Signed underlying type (`sbyte`, `short`, `int`, `long`) -> `ZigZag` LEB128 (`svarint`).
    SignedVarint = 0,
    /// Multi-byte unsigned underlying type (`ushort`, `uint`, `ulong`) -> unsigned LEB128 (`uvarint`).
    UnsignedVarint = 1,
    /// `byte` (`u8`) underlying type -> raw single byte (`raw_u8`).
    RawU8 = 2,
}

/// Classification of an IL2CPP type definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeKind {
    /// Reference class.
    Class,
    /// Value-type `struct`.
    Struct,
    /// `enum` (value type with underlying integer type).
    Enum,
    /// `interface`.
    Interface,
}

/// Decoded IL2CPP assembly image entry (`startup-metadata.dat`).
#[derive(Debug, Clone)]
pub struct ImageDef {
    /// 0-based image index.
    pub index: u32,
    /// Assembly image file name (e.g. `"mscorlib.dll"`, `"RPG.GameCore.Config.dll"`).
    pub name: String,
    /// First `TypeDef` index belonging to this image.
    pub type_start: u32,
    /// Number of `TypeDef`s belonging to this image.
    pub type_count: u32,
}

/// Decoded field definition on a `TypeDef`.
#[derive(Debug, Clone)]
pub struct FieldDef {
    /// Field name.
    pub name: String,
    /// Formatted C# field type name (e.g. `"int"`, `"RPG.Client.TextID"`, `"List<string>"`).
    pub type_name: String,
    /// ECMA-335 field attribute flags (`Il2CppType.attrs`).
    pub attrs: u16,
    /// Instance byte offset (`>= 0` for instance fields; boxed offset for structs; `-1` if unavailable).
    pub offset: i32,
    /// `true` if `FIELD_ATTRIBUTE_STATIC` (`0x0010`) is set.
    pub is_static: bool,
    /// Decoded default integer value (present for enum values and integer `const` fields).
    pub default_int_value: Option<i64>,
}

/// Decoded parameter of an IL2CPP method.
#[derive(Debug, Clone)]
pub struct MethodParam {
    /// Parameter name.
    pub name: String,
    /// Formatted C# type name (without `"ref "` prefix).
    pub type_name: String,
    /// `true` if passed by reference (`ref` / `out` / `in`).
    pub is_ref: bool,
}

/// Decoded method definition on a `TypeDef`.
#[derive(Debug, Clone)]
pub struct MethodDef {
    /// Global `MethodDef` index (also indexes `methodPointers[]` and `rva_to_methodinfo`).
    pub index: u32,
    /// Method name (e.g. `"FromBinary"`, `".ctor"`, `".cctor"`).
    pub name: String,
    /// Native code RVA inside `GameAssembly.dll` (`0` if abstract / no body).
    pub rva: u64,
    /// ECMA-335 method attribute flags.
    pub flags: u16,
    /// `true` if `METHOD_ATTRIBUTE_STATIC` (`0x0010`) is set.
    pub is_static: bool,
    /// Formatted C# return type name.
    pub return_type: String,
    /// Ordered parameter list.
    pub params: Vec<MethodParam>,
    /// Generic type parameter names on this method, if any.
    pub generic_params: Vec<String>,
}

/// Decoded IL2CPP type definition.
#[derive(Debug, Clone)]
pub struct TypeDef {
    /// 0-based `TypeDef` index.
    pub index: u32,
    /// Short unqualified type name.
    pub name: String,
    /// Namespace (empty string for global namespace or nested types).
    pub namespace: String,
    /// Full dotted name including namespace and enclosing declaring types (e.g. `"RPG.GameCore.TextmapRow"`).
    pub full_name: String,
    /// Owning image index into `Il2CppMetadata::images`.
    pub image_idx: u32,
    /// `Class` / `Struct` / `Enum` / `Interface`.
    pub kind: TypeKind,
    /// ECMA-335 type attribute flags.
    pub flags: u32,
    /// Formatted base type name, if any.
    pub parent_type: Option<String>,
    /// Implemented interfaces.
    pub interfaces: Vec<String>,
    /// Generic type parameter names on this type, if any.
    pub generic_params: Vec<String>,
    /// Underlying primitive type name if `kind == TypeKind::Enum` (e.g. `"int"`, `"byte"`).
    pub element_type: Option<String>,
    /// Raw IL2CPP primitive type enum code (`0x04..=0x0b`) for enums.
    pub enum_underlying_code: Option<u8>,
    /// Declared fields (in metadata order).
    pub fields: Vec<FieldDef>,
    /// Declared methods (in metadata order).
    pub methods: Vec<MethodDef>,
}

/// Fully decoded, self-validated IL2CPP metadata for Honkai: Star Rail.
///
/// All raw PE sections (`.text`, `.rdata`, `.data`, `.upx0`) and raw metadata files
/// (`global-metadata.dat`, `startup-metadata.dat`) are dropped before `load()` returns.
#[derive(Debug)]
pub struct Il2CppMetadata {
    pe: PeImage,
    /// All decoded assembly images.
    pub images: Vec<ImageDef>,
    /// All decoded type definitions.
    pub types: Vec<TypeDef>,
    /// Total number of `MethodDef` entries reported by the metadata header.
    pub total_methods: usize,
    /// Map from `.data` `TypeInfo*` slot RVA -> `TypeDef` index (for concrete class/valuetype slots).
    pub rva_to_typeinfo: HashMap<u64, u32>,
    /// Map from `.data` `TypeInfo*` slot RVA -> formatted C# type name (covers generic/array slots too).
    pub rva_to_typeinfo_name: HashMap<u64, String>,
    /// Map from `.data` `MethodInfo*` slot RVA -> global `method_idx`.
    pub rva_to_methodinfo: HashMap<u64, u32>,
    /// Decoded code string literals indexed by `lit_idx` (compact, 0 UTF-8 errors).
    string_literals: Vec<String>,
    /// Map from `.data` `Il2CppString*` slot RVA -> index into `string_literals`.
    rva_to_string_literal_idx: HashMap<u64, u32>,
    /// Index: `full_name` -> `TypeDef` index.
    full_name_to_type: HashMap<String, u32>,
    /// Index: global `method_idx` -> `(type_idx, local_method_pos)`.
    method_idx_to_loc: Vec<(u32, u32)>,
    /// Index: method native RVA -> `(type_idx, local_method_pos)`.
    rva_to_method_loc: HashMap<u64, (u32, u32)>,
    /// Sorted, deduplicated list of all non-zero method RVAs (for bounding disassembly spans).
    sorted_method_rvas: Vec<u64>,
    /// Count of UTF-8 decoding errors encountered while decrypting code string literals.
    string_literal_utf8_errors: usize,
}

impl Il2CppMetadata {
    /// Loads, dynamically anchors, decrypts, and self-validates IL2CPP metadata from `game_dir`.
    ///
    /// Never loads the ~340 MiB `il2cpp` PE section into memory and drops all raw section and
    /// metadata buffers immediately after decoding.
    #[allow(clippy::too_many_lines)]
    pub fn load(game_dir: &Path) -> Result<Self, Il2CppError> {
        let t0 = Instant::now();
        let files = locate_game_files(game_dir)?;
        let pe = PeImage::open(&files.game_assembly)?;

        // Read ONLY the sections needed for bootstrap (NEVER `il2cpp`!)
        let text = pe.read_section(".text")?;
        let rdata = pe.read_section(".rdata")?;
        let upx0 = pe.read_section(".upx0")?;
        let data_sec_bytes = pe.read_section(".data").unwrap_or_default();

        // Read leading 8-byte magic from global-metadata.dat
        let mut gm_file = File::open(&files.global_metadata).map_err(|source| Il2CppError::Io {
            path: files.global_metadata.clone(),
            source,
        })?;
        let mut gm_magic = [0u8; 8];
        gm_file
            .read_exact(&mut gm_magic)
            .map_err(|source| Il2CppError::Io {
                path: files.global_metadata.clone(),
                source,
            })?;

        let params = discover_params(&pe, &text, &rdata, &upx0, &gm_magic)?;

        // Drop `.text` and `.upx0` immediately before loading `global-metadata.dat` (~89 MiB freed!)
        drop(text);
        drop(upx0);

        let gm_len = gm_file
            .metadata()
            .map_err(|source| Il2CppError::Io {
                path: files.global_metadata.clone(),
                source,
            })?
            .len() as usize;
        if params.header_skip >= gm_len {
            return Err(Il2CppError::ValidationFailed(format!(
                "header_skip 0x{:x} >= global-metadata.dat size 0x{gm_len:x}",
                params.header_skip
            )));
        }
        gm_file
            .seek(SeekFrom::Start(params.header_skip as u64))
            .map_err(|source| Il2CppError::Io {
                path: files.global_metadata.clone(),
                source,
            })?;
        let mut gm = Vec::with_capacity(gm_len - params.header_skip);
        gm_file
            .read_to_end(&mut gm)
            .map_err(|source| Il2CppError::Io {
                path: files.global_metadata.clone(),
                source,
            })?;
        drop(gm_file);

        let sm = std::fs::read(&files.startup_metadata).map_err(|source| Il2CppError::Io {
            path: files.startup_metadata.clone(),
            source,
        })?;

        let rdata_va = u64::from(
            pe.section_by_name(".rdata")
                .ok_or_else(|| Il2CppError::InvalidPe("missing .rdata".into()))?
                .virtual_address,
        );
        let data_va = pe
            .section_by_name(".data")
            .map_or(0u64, |s| u64::from(s.virtual_address));

        let ctx = DecodeCtx {
            img_base: pe.image_base(),
            rdata: &rdata,
            rdata_va,
            data_sec: &data_sec_bytes,
            data_va,
            gm: &gm,
            sm: &sm,
            p: &params,
        };

        // ---------------------------------------------------------------------
        // 1. Parse images and validate images[0] == "mscorlib.dll" immediately
        // ---------------------------------------------------------------------
        let images = ctx.parse_images()?;
        if images.first().map(|img| img.name.as_str()) != Some("mscorlib.dll") {
            return Err(Il2CppError::ValidationFailed(format!(
                "expected images[0] == \"mscorlib.dll\", got {:?}",
                images.first().map(|i| i.name.as_str())
            )));
        }

        let mut td_to_img = vec![0u32; params.typedefs_count];
        for img in &images {
            let start = img.type_start as usize;
            let end = start
                .saturating_add(img.type_count as usize)
                .min(params.typedefs_count);
            for slot in &mut td_to_img[start..end] {
                *slot = img.index;
            }
        }

        // ---------------------------------------------------------------------
        // 2. Pass 1 (parallel): Parse all TypeDef headers & build full names
        // ---------------------------------------------------------------------
        let raw_tds: Vec<RawTypeDef> = (0..params.typedefs_count)
            .into_par_iter()
            .map(|idx| ctx.parse_raw_typedef(idx))
            .collect::<Result<Vec<_>, _>>()?;

        let full_names: Vec<String> = (0..params.typedefs_count)
            .into_par_iter()
            .map(|idx| ctx.resolve_td_full_name(idx, &raw_tds, 0))
            .collect();

        // ---------------------------------------------------------------------
        // 3. Index field default values (for enum integer values & const fields)
        // ---------------------------------------------------------------------
        let mut field_defaults: HashMap<u32, (i32, i32)> =
            HashMap::with_capacity(params.fld_def_count);
        for i in 0..params.fld_def_count {
            let off = params.fld_def_off + i * 12;
            if off + 12 > gm.len() {
                break;
            }
            let t_idx = read_i32_le(&gm, off)?;
            let d_idx = read_i32_le(&gm, off + 4)?;
            let f_idx = read_u32_le(&gm, off + 8)?;
            field_defaults.insert(f_idx, (t_idx, d_idx));
        }

        // ---------------------------------------------------------------------
        // 4. Pass 2 (parallel): Decode all types' fields, methods, params, etc.
        // ---------------------------------------------------------------------
        let types: Vec<TypeDef> = (0..params.typedefs_count)
            .into_par_iter()
            .map(|idx| {
                ctx.build_typedef(idx, td_to_img[idx], &raw_tds, &full_names, &field_defaults)
            })
            .collect::<Result<Vec<_>, _>>()?;

        // Build lookup indexes
        let mut full_name_to_type = HashMap::with_capacity(types.len());
        let mut method_idx_to_loc = vec![(u32::MAX, u32::MAX); params.methods_count];
        let mut rva_to_method_loc = HashMap::with_capacity(params.methods_count / 2);
        let mut sorted_method_rvas = Vec::with_capacity(params.methods_count);

        for td in &types {
            full_name_to_type.insert(td.full_name.clone(), td.index);
            for (local_i, m) in td.methods.iter().enumerate() {
                let mi = m.index as usize;
                if mi < method_idx_to_loc.len() {
                    method_idx_to_loc[mi] = (td.index, local_i as u32);
                }
                if m.rva != 0 {
                    rva_to_method_loc
                        .entry(m.rva)
                        .or_insert((td.index, local_i as u32));
                    sorted_method_rvas.push(m.rva);
                }
            }
        }
        sorted_method_rvas.sort_unstable();
        sorted_method_rvas.dedup();

        // Self-validate key public anchor types immediately!
        if !full_name_to_type.contains_key("RPG.GameCore.TextmapRow") {
            return Err(Il2CppError::ValidationFailed(
                "required public type RPG.GameCore.TextmapRow not found in decoded metadata".into(),
            ));
        }

        // ---------------------------------------------------------------------
        // 5. Pass 3: MetadataUsagePairs -> rva_to_typeinfo, rva_to_methodinfo,
        //    and parallel QWORD-XOR decryption of all code string literals!
        // ---------------------------------------------------------------------
        let usage_res = ctx.parse_metadata_usages(&raw_tds, &full_names)?;

        // Explicitly drop all large raw buffers before returning
        drop(rdata);
        drop(data_sec_bytes);
        drop(gm);
        drop(sm);

        if usage_res.utf8_errors > 0 {
            return Err(Il2CppError::ValidationFailed(format!(
                "string literal decryption produced {} invalid UTF-8 entries",
                usage_res.utf8_errors
            )));
        }

        info!(
            elapsed_ms = t0.elapsed().as_millis(),
            images = images.len(),
            types = types.len(),
            methods = params.methods_count,
            typeinfo_slots = usage_res.rva_to_typeinfo.len(),
            methodinfo_slots = usage_res.rva_to_methodinfo.len(),
            string_literals = usage_res.string_literals.len(),
            strlit_utf8_errors = usage_res.utf8_errors,
            "loaded IL2CPP metadata"
        );

        Ok(Self {
            pe,
            images,
            types,
            total_methods: params.methods_count,
            rva_to_typeinfo: usage_res.rva_to_typeinfo,
            rva_to_typeinfo_name: usage_res.rva_to_typeinfo_name,
            rva_to_methodinfo: usage_res.rva_to_methodinfo,
            string_literals: usage_res.string_literals,
            rva_to_string_literal_idx: usage_res.rva_to_string_literal_idx,
            full_name_to_type,
            method_idx_to_loc,
            rva_to_method_loc,
            sorted_method_rvas,
            string_literal_utf8_errors: usage_res.utf8_errors,
        })
    }

    /// Lightweight `PeImage` handle for on-demand `il2cpp` slice reading in `hsr-schema`.
    #[must_use]
    pub fn pe(&self) -> &PeImage {
        &self.pe
    }

    /// Looks up a `TypeDef` by exact C# `full_name` (e.g. `"RPG.GameCore.TextmapRow"`).
    #[must_use]
    pub fn type_by_full_name(&self, full_name: &str) -> Option<&TypeDef> {
        let &idx = self.full_name_to_type.get(full_name)?;
        self.types.get(idx as usize)
    }

    /// Looks up a `TypeDef` by its `TypeDef` index.
    #[must_use]
    pub fn type_by_index(&self, type_idx: u32) -> Option<&TypeDef> {
        self.types.get(type_idx as usize)
    }

    /// Returns the image name for `image_idx`, or `""` if out of bounds.
    #[must_use]
    pub fn image_name(&self, image_idx: u32) -> &str {
        self.images
            .get(image_idx as usize)
            .map_or("", |img| img.name.as_str())
    }

    /// Returns all `TypeDef`s belonging to the named assembly image (e.g. `"RPG.GameCore.Config.dll"`).
    #[must_use]
    pub fn types_in_image(&self, image_name: &str) -> &[TypeDef] {
        let Some(img) = self.images.iter().find(|i| i.name == image_name) else {
            return &[];
        };
        let start = img.type_start as usize;
        let end = start
            .saturating_add(img.type_count as usize)
            .min(self.types.len());
        &self.types[start..end]
    }

    /// Returns the underlying primitive type name for an enum `TypeDef` (e.g. `"int"`, `"byte"`).
    #[must_use]
    pub fn enum_underlying_type(&self, type_idx: u32) -> Option<&str> {
        let td = self.types.get(type_idx as usize)?;
        if td.kind != TypeKind::Enum {
            return None;
        }
        td.element_type.as_deref()
    }

    /// Returns the `FCOEMCEDLNL` wire encoding kind for an enum `TypeDef`.
    #[must_use]
    pub fn enum_wire_kind(&self, type_idx: u32) -> Option<EnumWireKind> {
        let td = self.types.get(type_idx as usize)?;
        if td.kind != TypeKind::Enum {
            return None;
        }
        match td.enum_underlying_code? {
            0x04 | 0x06 | 0x08 | 0x0a => Some(EnumWireKind::SignedVarint),
            0x05 => Some(EnumWireKind::RawU8),
            0x07 | 0x09 | 0x0b => Some(EnumWireKind::UnsignedVarint),
            _ => None,
        }
    }

    /// Resolves a global `method_idx` (e.g. from `rva_to_methodinfo`) to `(&TypeDef, &MethodDef)`.
    #[must_use]
    pub fn method_by_index(&self, method_idx: u32) -> Option<(&TypeDef, &MethodDef)> {
        let &(td_idx, local_i) = self.method_idx_to_loc.get(method_idx as usize)?;
        let td = self.types.get(td_idx as usize)?;
        let m = td.methods.get(local_i as usize)?;
        Some((td, m))
    }

    /// Resolves a method's native RVA in `GameAssembly.dll` to `(&TypeDef, &MethodDef)`.
    #[must_use]
    pub fn method_by_rva(&self, rva: u64) -> Option<(&TypeDef, &MethodDef)> {
        let &(td_idx, local_i) = self.rva_to_method_loc.get(&rva)?;
        let td = self.types.get(td_idx as usize)?;
        let m = td.methods.get(local_i as usize)?;
        Some((td, m))
    }

    /// Sorted, deduplicated list of all non-zero method RVAs in `GameAssembly.dll`.
    #[must_use]
    pub fn sorted_method_rvas(&self) -> &[u64] {
        &self.sorted_method_rvas
    }

    /// Resolves a `.data` `TypeInfo*` slot RVA to its formatted C# type name.
    #[must_use]
    pub fn resolve_typeinfo_slot(&self, slot_rva: u64) -> Option<&str> {
        self.rva_to_typeinfo_name.get(&slot_rva).map(String::as_str)
    }

    /// Resolves a `.data` `Il2CppString*` slot RVA (used by RIP-relative loads in Excel loaders)
    /// to its decrypted UTF-8 string literal.
    #[must_use]
    pub fn resolve_string_literal_slot(&self, slot_rva: u64) -> Option<&str> {
        let &lit_idx = self.rva_to_string_literal_idx.get(&slot_rva)?;
        self.string_literals
            .get(lit_idx as usize)
            .map(String::as_str)
    }

    /// Returns a borrowed slice of all decoded code string literals.
    #[must_use]
    pub fn string_literals_slice(&self) -> &[String] {
        &self.string_literals
    }

    /// Returns all decoded code string literals as an owned `Vec<String>`.
    pub fn string_literals(&self) -> Result<Vec<String>, Il2CppError> {
        Ok(self.string_literals.clone())
    }

    /// Returns the map from `.data` `Il2CppString*` slot RVA -> index into `string_literals_slice()`.
    #[must_use]
    pub fn rva_to_string_literal_idx(&self) -> &HashMap<u64, u32> {
        &self.rva_to_string_literal_idx
    }

    /// Returns the number of mapped `.data` string-literal slots (`rva_to_string_literal`).
    #[must_use]
    pub fn string_literal_slot_count(&self) -> usize {
        self.rva_to_string_literal_idx.len()
    }

    /// Returns the count of invalid UTF-8 sequences encountered while decoding string literals
    /// (expected to be `0` on valid builds).
    #[must_use]
    pub fn string_literal_utf8_errors(&self) -> usize {
        self.string_literal_utf8_errors
    }
}

// =============================================================================
// Internal decoding context & helpers
// =============================================================================

struct DecodeCtx<'a> {
    img_base: u64,
    rdata: &'a [u8],
    rdata_va: u64,
    data_sec: &'a [u8],
    data_va: u64,
    gm: &'a [u8],
    sm: &'a [u8],
    p: &'a RecoveredParams,
}

struct RawTypeDef {
    name: String,
    namespace: String,
    elem_type_idx: i32,
    parent_idx: i32,
    method_start: i32,
    declaring_type_idx: i32,
    flags: u32,
    field_start: i32,
    raw_field_start: u32,
    field_count: u16,
    method_count: u16,
    ifaces_start: u16,
    bitfield: u16,
    gcont_idx: i16,
    ifaces_count: u8,
}

struct UsageParseResult {
    rva_to_typeinfo: HashMap<u64, u32>,
    rva_to_typeinfo_name: HashMap<u64, String>,
    rva_to_methodinfo: HashMap<u64, u32>,
    string_literals: Vec<String>,
    rva_to_string_literal_idx: HashMap<u64, u32>,
    utf8_errors: usize,
}

impl DecodeCtx<'_> {
    #[inline]
    fn get_string(&self, idx: u32) -> String {
        if idx == u32::MAX {
            return String::new();
        }
        let (length, offset) = if (idx & 0x8000_0000) != 0 {
            (((idx >> 23) & 0xff) as usize, (idx & 0x007f_ffff) as usize)
        } else {
            (((idx >> 25) & 0x3f) as usize, (idx & 0x01ff_ffff) as usize)
        };
        if length == 0 {
            return String::new();
        }
        let base = self.p.str_off.saturating_add(offset);
        let qwords = (length + 7) >> 3;
        if base.saturating_add(qwords * 8) > self.gm.len() {
            return String::new();
        }
        let mut key = self.p.str_key_init.eval(offset as u64, 0);
        let step = self.p.str_key_step;
        let mut buf = [0u8; 256];
        let use_stack = qwords * 8 <= buf.len();
        let mut heap_buf = Vec::new();
        let out: &mut [u8] = if use_stack {
            &mut buf[..qwords * 8]
        } else {
            heap_buf.resize(qwords * 8, 0);
            &mut heap_buf
        };

        for q in 0..qwords {
            let s = &self.gm[base + q * 8..base + q * 8 + 8];
            let cipher = u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]);
            let plain = (cipher ^ key).to_le_bytes();
            out[q * 8..q * 8 + 8].copy_from_slice(&plain);
            key = key.wrapping_add(step);
        }
        String::from_utf8_lossy(&out[..length]).into_owned()
    }

    fn parse_images(&self) -> Result<Vec<ImageDef>, Il2CppError> {
        let mut images = Vec::with_capacity(self.p.images_count);
        for i in 0..self.p.images_count {
            let k = u64::from(self.p.img_key.eval_u32(i as u64, 0));
            let off = self.p.images_off + i * 40;
            let u4 = u64::from(read_u32_le(self.sm, off + 4)?);
            let u12 = u64::from(read_u32_le(self.sm, off + 12)?);
            let u20 = u64::from(read_u32_le(self.sm, off + 20)?);

            let type_count = self.p.img_type_count.eval_u32(u4, k);
            let name_idx = self.p.img_name_idx.eval_u32(u12, k);
            let type_start = self.p.img_type_start.eval_u32(u20, k);
            let name = self.get_string(name_idx);

            images.push(ImageDef {
                index: i as u32,
                name,
                type_start,
                type_count,
            });
        }
        Ok(images)
    }

    fn parse_raw_typedef(&self, idx: usize) -> Result<RawTypeDef, Il2CppError> {
        let off = self.p.typedefs_off + idx * 70;
        let u00 = u64::from(read_u32_le(self.gm, off)?);
        let u04 = u64::from(read_u32_le(self.gm, off + 0x04)?);
        let u08 = u64::from(read_u32_le(self.gm, off + 0x08)?);
        let u0c = u64::from(read_u32_le(self.gm, off + 0x0c)?);
        let u14 = u64::from(read_u32_le(self.gm, off + 0x14)?);
        let u20 = read_u32_le(self.gm, off + 0x20)?;
        let u24 = u64::from(read_u32_le(self.gm, off + 0x24)?);
        let u28 = u64::from(read_u32_le(self.gm, off + 0x28)?);

        let w32 = u64::from(read_u16_le(self.gm, off + 0x32)?);
        let w34 = u64::from(read_u16_le(self.gm, off + 0x34)?);
        let w36 = u64::from(read_u16_le(self.gm, off + 0x36)?);
        let bitfield = read_u16_le(self.gm, off + 0x38)?;
        let w3c = u64::from(read_u16_le(self.gm, off + 0x3c)?);
        let b44 = u64::from(*self.gm.get(off + 0x44).ok_or(Il2CppError::OutOfBounds {
            offset: off + 0x44,
            len: 1,
            limit: self.gm.len(),
        })?);

        let name = self.get_string(self.p.td_name.eval_u32(u28, 0));
        let namespace = self.get_string(self.p.td_namespace.eval_u32(u24, 0));
        let ifaces_start = self
            .p
            .td_ifaces_start
            .as_ref()
            .map_or(0, |prog| prog.eval_u16(w36, 0));
        let ifaces_count = self
            .p
            .td_ifaces_count
            .as_ref()
            .map_or(0, |prog| prog.eval_u8(b44, 0));

        Ok(RawTypeDef {
            name,
            namespace,
            elem_type_idx: self.p.td_elem_type.eval_i32(u00, 0),
            parent_idx: self.p.td_parent.eval_i32(u04, 0),
            method_start: self.p.td_method_start.eval_i32(u08, 0),
            declaring_type_idx: self.p.td_declaring_type.eval_i32(u0c, 0),
            flags: self.p.td_flags.eval_u32(u14, 0),
            field_start: self.p.td_field_start.eval_i32(u64::from(u20), 0),
            raw_field_start: u20,
            field_count: self.p.td_field_count.eval_u16(w32, 0),
            method_count: self.p.td_method_count.eval_u16(w34, 0),
            ifaces_start,
            bitfield,
            gcont_idx: self.p.td_gcont_idx.eval_i16(w3c, 0),
            ifaces_count,
        })
    }

    #[inline]
    fn get_il2cpp_type(&self, type_idx: i32) -> Option<(u32, u16, u8, u8)> {
        if type_idx < 0 {
            return None;
        }
        let base = (self.p.types_rva.checked_sub(self.rdata_va)?) as usize;
        let off = base.checked_add((type_idx as usize).checked_mul(8)?)?;
        let s = self.rdata.get(off..off + 8)?;
        let data = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        let attrs = u16::from_le_bytes([s[4], s[5]]);
        Some((data, attrs, s[6], s[7]))
    }

    #[inline]
    fn read_va_u64(&self, va: u64) -> Option<u64> {
        let rva = va.checked_sub(self.img_base)?;
        if rva >= self.rdata_va {
            let off = (rva - self.rdata_va) as usize;
            if off + 8 <= self.rdata.len() {
                return read_u64_le(self.rdata, off).ok();
            }
        }
        if !self.data_sec.is_empty() && rva >= self.data_va {
            let off = (rva - self.data_va) as usize;
            if off + 8 <= self.data_sec.len() {
                return read_u64_le(self.data_sec, off).ok();
            }
        }
        None
    }

    fn resolve_td_full_name(&self, idx: usize, raw_tds: &[RawTypeDef], depth: usize) -> String {
        let td = &raw_tds[idx];
        if depth < 16 && td.declaring_type_idx >= 0 {
            if let Some((data, _, ty, _)) = self.get_il2cpp_type(td.declaring_type_idx) {
                let d_idx = data as usize;
                if (ty == 0x11 || ty == 0x12) && d_idx < raw_tds.len() && d_idx != idx {
                    let parent = self.resolve_td_full_name(d_idx, raw_tds, depth + 1);
                    return format!("{parent}.{}", td.name);
                }
            }
        }
        if td.namespace.is_empty() {
            td.name.clone()
        } else {
            format!("{}.{}", td.namespace, td.name)
        }
    }

    fn get_gparam_name(&self, gp_idx: u32) -> String {
        let r = self.p.gparam_key.eval(u64::from(gp_idx), 0);
        let off = self.p.gparam_off + (gp_idx as usize) * 14;
        let Ok(raw) = read_u32_le(self.gm, off) else {
            return String::new();
        };
        let ni = self.p.gparam_name_idx.eval_u32(u64::from(raw), r);
        self.get_string(ni)
    }

    fn get_generic_container(&self, gc_idx: i16) -> Option<(i32, i32)> {
        if gc_idx < 0 {
            return None;
        }
        let k = self.p.gcont_key.eval(gc_idx as u64, 0) & 0xffff_ffff;
        let off = self.p.gcont_off + (gc_idx as usize) * 16;
        let u0 = u64::from(read_u32_le(self.gm, off).ok()?);
        let u12 = u64::from(read_u32_le(self.gm, off + 12).ok()?);
        let type_argc = self.p.gcont_type_argc.eval_i32(u0, k);
        let gp_start = self.p.gcont_gp_start.eval_i32(u12, k);
        Some((type_argc, gp_start))
    }

    fn format_type_no_ref(
        &self,
        type_idx: i32,
        full_names: &[String],
        depth: usize,
    ) -> (String, bool) {
        if type_idx < 0 {
            return (String::new(), false);
        }
        if depth > 12 {
            return ("...".to_string(), false);
        }
        let Some((data, _, ty, bits)) = self.get_il2cpp_type(type_idx) else {
            return (String::new(), false);
        };
        let is_ref = (bits & 0x40) != 0;
        let name = self.format_type_inner(data, ty, full_names, depth);
        (name, is_ref)
    }

    fn format_type(&self, type_idx: i32, full_names: &[String], depth: usize) -> String {
        let (name, is_ref) = self.format_type_no_ref(type_idx, full_names, depth);
        if is_ref { format!("ref {name}") } else { name }
    }

    fn format_type_inner(&self, data: u32, ty: u8, full_names: &[String], depth: usize) -> String {
        if let Some(prim) = primitive_type_name(ty) {
            return prim.to_string();
        }
        match ty {
            0x11 | 0x12 => full_names
                .get(data as usize)
                .cloned()
                .unwrap_or_else(|| format!("TypeDef#{data}")),
            0x0f => format!("{}*", self.format_type(data as i32, full_names, depth + 1)),
            0x1d => format!("{}[]", self.format_type(data as i32, full_names, depth + 1)),
            0x14 => {
                let arr_base = (self.p.array_types_rva - self.rdata_va) as usize;
                let off = arr_base + (data as usize) * 32;
                let types_va = self.img_base + self.p.types_rva;
                if let (Ok(etype_va), Some(&rank)) =
                    (read_u64_le(self.rdata, off), self.rdata.get(off + 8))
                    && etype_va >= types_va
                {
                    let etype_idx = ((etype_va - types_va) / 8) as i32;
                    let commas = ",".repeat(usize::from(rank.saturating_sub(1)));
                    return format!(
                        "{}[{commas}]",
                        self.format_type(etype_idx, full_names, depth + 1)
                    );
                }
                format!("Array#{data}")
            }
            0x15 => {
                if (data as usize) >= self.p.gen_cls_count {
                    return format!("GenericInst#{data}");
                }
                let gc_off = self.p.gen_cls_off + (data as usize) * 8;
                let (Ok(td_idx), Ok(gi_idx)) = (
                    read_i32_le(self.sm, gc_off),
                    read_i32_le(self.sm, gc_off + 4),
                ) else {
                    return format!("GenericInst#{data}");
                };
                let base_name = full_names.get(td_idx as usize).map_or("?", String::as_str);
                if gi_idx < 0 {
                    return base_name.to_string();
                }
                let gi_base = (self.p.generic_insts_rva - self.rdata_va) as usize;
                let gi_off = gi_base + (gi_idx as usize) * 16;
                let (Ok(argc), Ok(argv_va)) = (
                    read_u64_le(self.rdata, gi_off),
                    read_u64_le(self.rdata, gi_off + 8),
                ) else {
                    return base_name.to_string();
                };
                if argc == 0 || argc > 32 {
                    return base_name.to_string();
                }
                let types_va = self.img_base + self.p.types_rva;
                let mut args = Vec::with_capacity(argc as usize);
                for k in 0..argc {
                    if let Some(t_va) = self.read_va_u64(argv_va + k * 8)
                        && t_va >= types_va
                    {
                        let t_idx = ((t_va - types_va) / 8) as i32;
                        args.push(self.format_type(t_idx, full_names, depth + 1));
                    } else {
                        args.push("?".to_string());
                    }
                }
                let base_clean = base_name
                    .rsplit_once('`')
                    .map_or(base_name, |(prefix, _)| prefix);
                format!("{base_clean}<{}>", args.join(", "))
            }
            0x13 | 0x1e => self.get_gparam_name(data),
            _ => format!("Il2CppType(0x{ty:02x},{data})"),
        }
    }

    fn decode_default_int(
        &self,
        type_idx: i32,
        data_idx: i32,
        raw_tds: &[RawTypeDef],
    ) -> Option<i64> {
        if data_idx < 0 {
            return None;
        }
        let (data, _, mut ty, _) = self.get_il2cpp_type(type_idx)?;
        if ty == 0x11
            && let Some(td) = raw_tds.get(data as usize)
            && td.elem_type_idx >= 0
            && let Some((_, _, ety, _)) = self.get_il2cpp_type(td.elem_type_idx)
        {
            ty = ety;
        }
        let p = self.p.def_data_off.checked_add(data_idx as usize)?;
        match ty {
            0x02 => self.gm.get(p).map(|&b| i64::from(b != 0)),
            0x03 | 0x07 => read_u16_le(self.gm, p).ok().map(i64::from),
            0x04 => self.gm.get(p).map(|&b| i64::from(b as i8)),
            0x05 => self.gm.get(p).map(|&b| i64::from(b)),
            0x06 => read_u16_le(self.gm, p).ok().map(|v| i64::from(v as i16)),
            0x08 => read_i32_le(self.gm, p).ok().map(i64::from),
            0x09 => read_u32_le(self.gm, p).ok().map(i64::from),
            0x0a | 0x0b => read_u64_le(self.gm, p).ok().map(|v| v as i64),
            _ => None,
        }
    }

    fn get_field_offsets(&self, td_idx: usize, field_count: usize) -> Vec<i32> {
        if field_count == 0 {
            return Vec::new();
        }
        let Ok(size_idx) = read_i32_le(self.gm, self.p.td_size_idx_off + td_idx * 4) else {
            return vec![-1; field_count];
        };
        if size_idx < 0 {
            return vec![-1; field_count];
        }
        let Ok(fo_start) = read_i32_le(
            self.gm,
            self.p.td_size_tbl_off + (size_idx as usize) * 12 + 8,
        ) else {
            return vec![-1; field_count];
        };
        if fo_start < 0 {
            return vec![-1; field_count];
        }
        let base = self.p.field_offs_off + (fo_start as usize) * 4;
        let mut res = Vec::with_capacity(field_count);
        for i in 0..field_count {
            let Ok(v) = read_u32_le(self.gm, base + i * 4) else {
                res.push(-1);
                continue;
            };
            if (v & 0xff00_0000) == 0 {
                res.push(v as i32);
            } else if (v & 0x0200_0000) != 0 {
                res.push(-((v & 0x00ff_ffff) as i32) - 1);
            } else {
                res.push(-1);
            }
        }
        res
    }

    fn build_typedef(
        &self,
        idx: usize,
        image_idx: u32,
        raw_tds: &[RawTypeDef],
        full_names: &[String],
        field_defaults: &HashMap<u32, (i32, i32)>,
    ) -> Result<TypeDef, Il2CppError> {
        let td = &raw_tds[idx];
        let is_valuetype = (td.bitfield & 1) != 0;
        let is_enum = (td.bitfield & 2) != 0;
        let kind = if is_enum {
            TypeKind::Enum
        } else if is_valuetype {
            TypeKind::Struct
        } else if (td.flags & 0x20) != 0 {
            TypeKind::Interface
        } else {
            TypeKind::Class
        };

        let parent_type =
            (td.parent_idx >= 0).then(|| self.format_type(td.parent_idx, full_names, 0));

        let (element_type, enum_underlying_code) = if is_enum && td.elem_type_idx >= 0 {
            let code = self
                .get_il2cpp_type(td.elem_type_idx)
                .map(|(_, _, ty, _)| ty);
            (
                Some(self.format_type(td.elem_type_idx, full_names, 0)),
                code,
            )
        } else {
            (None, None)
        };

        let mut interfaces = Vec::new();
        if let Some(ifaces_off) = self.p.ifaces_off
            && td.ifaces_count > 0
        {
            interfaces.reserve(usize::from(td.ifaces_count));
            for i in 0..usize::from(td.ifaces_count) {
                let off = ifaces_off + (usize::from(td.ifaces_start) + i) * 4;
                if let Ok(ti) = read_i32_le(self.gm, off)
                    && ti >= 0
                {
                    interfaces.push(self.format_type(ti, full_names, 0));
                }
            }
        }

        let mut generic_params = Vec::new();
        if td.gcont_idx >= 0
            && let Some((argc, gp_start)) = self.get_generic_container(td.gcont_idx)
            && argc > 0
            && argc <= 32
            && gp_start >= 0
        {
            generic_params.reserve(argc as usize);
            for gi in 0..argc {
                generic_params.push(self.get_gparam_name((gp_start + gi) as u32));
            }
        }

        // Decode fields
        let fc = usize::from(td.field_count);
        let mut fields = Vec::with_capacity(fc);
        if fc > 0 && td.field_start >= 0 {
            let offsets = self.get_field_offsets(idx, fc);
            let mut r12 = self
                .p
                .field_r12_init
                .eval_u32(u64::from(td.raw_field_start), 0);
            for (i, &field_off) in offsets.iter().enumerate() {
                let f_idx = (td.field_start as usize + i) as u32;
                let off = self.p.fields_off + (f_idx as usize) * 8;
                let u0 = u64::from(read_u32_le(self.gm, off)?);
                let u4 = u64::from(read_u32_le(self.gm, off + 4)?);
                let type_idx = self.p.field_type_idx.eval_i32(u4, u64::from(r12));
                let name_idx = self.p.field_name_idx.eval_u32(u0, u64::from(r12));
                let name = self.get_string(name_idx);
                let attrs = self.get_il2cpp_type(type_idx).map_or(0, |(_, a, _, _)| a);
                let type_name = if type_idx >= 0 {
                    self.format_type(type_idx, full_names, 0)
                } else {
                    "?".to_string()
                };
                let is_static = (attrs & 0x0010) != 0;
                let default_int_value = field_defaults
                    .get(&f_idx)
                    .and_then(|&(dt, dd)| self.decode_default_int(dt, dd, raw_tds));
                fields.push(FieldDef {
                    name,
                    type_name,
                    attrs,
                    offset: field_off,
                    is_static,
                    default_int_value,
                });
                r12 = r12.wrapping_add(self.p.field_r12_step);
            }
        }

        // Decode methods
        let mc = usize::from(td.method_count);
        let mut methods = Vec::with_capacity(mc);
        let mptr_base = (self.p.method_pointers_rva - self.rdata_va) as usize;
        if mc > 0 && td.method_start >= 0 {
            for i in 0..mc {
                let m_idx = (td.method_start as usize + i) as u32;
                let k = u64::from(self.p.method_key.eval_u32(u64::from(m_idx), 0));
                let off = self.p.methods_off + (m_idx as usize) * 26;
                let u00 = u64::from(read_u32_le(self.gm, off)?);
                let u04 = u64::from(read_u32_le(self.gm, off + 0x04)?);
                let u08 = u64::from(read_u32_le(self.gm, off + 0x08)?);
                let w0e = u64::from(read_u16_le(self.gm, off + 0x0e)?);
                let w14 = u64::from(read_u16_le(self.gm, off + 0x14)?);
                let b18 = u64::from(*self.gm.get(off + 0x18).ok_or(Il2CppError::OutOfBounds {
                    offset: off + 0x18,
                    len: 1,
                    limit: self.gm.len(),
                })?);

                let name_idx = self.p.method_name_idx.eval_u32(u00, k);
                let param_start = self.p.method_param_start.eval_i32(u04, k);
                let ret_type_idx = self.p.method_ret_type.eval_i32(u08, k);
                let flags = self.p.method_flags.eval_u16(w0e, k);
                let gcont_idx = self.p.method_gcont_idx.eval_i16(w14, k);
                let param_cnt = usize::from(self.p.method_param_cnt.eval_u8(b18, k));

                let name = self.get_string(name_idx);
                let return_type = if ret_type_idx >= 0 {
                    self.format_type(ret_type_idx, full_names, 0)
                } else {
                    "void".to_string()
                };

                let mut params = Vec::with_capacity(param_cnt);
                if param_cnt > 0 && param_start >= 0 {
                    for p_i in 0..param_cnt {
                        let p_idx = (param_start as usize + p_i) as u32;
                        let pk = u64::from(self.p.param_key.eval_u32(u64::from(p_idx), 0));
                        let poff = self.p.params_off + (p_idx as usize) * 8;
                        let pu0 = u64::from(read_u32_le(self.gm, poff)?);
                        let pu4 = u64::from(read_u32_le(self.gm, poff + 4)?);
                        let pt_idx = self.p.param_type_idx.eval_i32(pu0, pk);
                        let pn_idx = self.p.param_name_idx.eval_u32(pu4, pk);
                        let pname = self.get_string(pn_idx);
                        let (ptype, is_ref) = if pt_idx >= 0 {
                            self.format_type_no_ref(pt_idx, full_names, 0)
                        } else {
                            ("?".to_string(), false)
                        };
                        params.push(MethodParam {
                            name: pname,
                            type_name: ptype,
                            is_ref,
                        });
                    }
                }

                let mut m_gparams = Vec::new();
                if gcont_idx >= 0
                    && let Some((argc, gp_start)) = self.get_generic_container(gcont_idx)
                    && argc > 0
                    && argc <= 32
                    && gp_start >= 0
                {
                    m_gparams.reserve(argc as usize);
                    for gi in 0..argc {
                        m_gparams.push(self.get_gparam_name((gp_start + gi) as u32));
                    }
                }

                let mptr_va = read_u64_le(self.rdata, mptr_base + (m_idx as usize) * 8)?;
                let rva = mptr_va.saturating_sub(self.img_base);
                let is_static = (flags & 0x0010) != 0;

                methods.push(MethodDef {
                    index: m_idx,
                    name,
                    rva,
                    flags,
                    is_static,
                    return_type,
                    params,
                    generic_params: m_gparams,
                });
            }
        }

        Ok(TypeDef {
            index: idx as u32,
            name: td.name.clone(),
            namespace: td.namespace.clone(),
            full_name: full_names[idx].clone(),
            image_idx,
            kind,
            flags: td.flags,
            parent_type,
            interfaces,
            generic_params,
            element_type,
            enum_underlying_code,
            fields,
            methods,
        })
    }

    fn decrypt_string_literal(&self, lit_idx: u32) -> Option<Result<String, String>> {
        let idx_off = self.p.str_lit_idx_off.checked_add((lit_idx as usize) * 4)?;
        let raw0 = read_u32_le(self.gm, idx_off).ok()?;
        let raw1 = read_u32_le(self.gm, idx_off + 4).ok()?;

        let k0 = self.p.str_lit_off_k0.eval_u32(u64::from(lit_idx), 0);
        let k1 = self.p.str_lit_off_k1.eval_u32(u64::from(lit_idx), 0);
        let start = raw0.wrapping_sub(k0);
        let length = raw1.wrapping_sub(k1.wrapping_add(start)) as usize;
        if length == 0 {
            return Some(Ok(String::new()));
        }
        let data_pos = self
            .p
            .str_lit_data_off
            .checked_add(start.wrapping_add(self.p.str_lit_data_add) as usize)?;
        let qwords = (length + 7) >> 3;
        if data_pos.checked_add(qwords * 8)? > self.gm.len() {
            return None;
        }
        let mut key = self.p.str_lit_key_init.eval(u64::from(lit_idx), 0);
        let step = self.p.str_lit_key_step;
        let mut out = vec![0u8; qwords * 8];
        for q in 0..qwords {
            let s = &self.gm[data_pos + q * 8..data_pos + q * 8 + 8];
            let cipher = u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]);
            let plain = (cipher ^ key).to_le_bytes();
            out[q * 8..q * 8 + 8].copy_from_slice(&plain);
            key = key.wrapping_add(step);
        }
        out.truncate(length);
        match String::from_utf8(out) {
            Ok(s) => Some(Ok(s)),
            Err(e) => Some(Err(String::from_utf8_lossy(e.as_bytes()).into_owned())),
        }
    }

    fn parse_metadata_usages(
        &self,
        _raw_tds: &[RawTypeDef],
        full_names: &[String],
    ) -> Result<UsageParseResult, Il2CppError> {
        // 1. Determine upper bound from usage_lists AND contiguous valid usage_pairs scan
        let mut max_pair_lists = 0usize;
        if self.p.usage_lists_off + 4 <= self.gm.len() {
            let k0 = u64::from(self.p.usage_list_key.eval_u32(0, 0));
            let raw0 = u64::from(read_u32_le(self.gm, self.p.usage_lists_off)?);
            let mut prev = self.p.usage_list_entry.eval_u32(raw0, k0) as usize;
            for i in 1..1_000_000usize {
                let off = self.p.usage_lists_off + i * 4;
                if off + 4 > self.gm.len() {
                    break;
                }
                let ki = u64::from(self.p.usage_list_key.eval_u32(i as u64, 0));
                let rawi = u64::from(read_u32_le(self.gm, off)?);
                let cur = self.p.usage_list_entry.eval_u32(rawi, ki) as usize;
                if cur < prev
                    || cur - prev > 100_000
                    || self.p.usage_pairs_off + cur * 8 > self.gm.len()
                {
                    break;
                }
                prev = cur;
                max_pair_lists = cur;
            }
        }

        // Scan usage_pairs sequentially up to max(max_pair_lists, contiguous valid run stopping after 30 invalid)
        let mut rva_to_typeinfo: HashMap<u64, u32> = HashMap::new();
        let mut rva_to_typeinfo_name: HashMap<u64, String> = HashMap::new();
        let mut rva_to_methodinfo: HashMap<u64, u32> = HashMap::new();
        let mut rva_to_lit_idx: HashMap<u64, u32> = HashMap::new();
        let mut max_lit_idx: u32 = 0;
        let mut has_any_lit = false;

        let max_possible = (self.gm.len().saturating_sub(self.p.usage_pairs_off)) / 8;
        let limit = max_possible.min(2_500_000);
        let mut bad_run = 0usize;

        for idx in 0..limit {
            let k = u64::from(self.p.usage_pair_key.eval_u32(idx as u64, 0));
            let off = self.p.usage_pairs_off + idx * 8;
            let raw0 = u64::from(read_u32_le(self.gm, off)?);
            let raw1 = u64::from(read_u32_le(self.gm, off + 4)?);
            let enc = self.p.usage_pair_enc.eval_u32(raw1, k);
            let usage = enc >> 29;
            if !(1..=6).contains(&usage) {
                bad_run += 1;
                if idx >= max_pair_lists && bad_run >= 30 {
                    break;
                }
                continue;
            }
            bad_run = 0;
            let dest = u64::from(self.p.usage_pair_dest.eval_u32(raw0, k));
            let enc_idx = enc & 0x1fff_ffff;
            match usage {
                1 => {
                    let slot_rva = self.p.typeinfo_table_rva + dest * 8;
                    if let Some((data, _, ty, _)) = self.get_il2cpp_type(enc_idx as i32)
                        && (ty == 0x11 || ty == 0x12)
                        && (data as usize) < full_names.len()
                    {
                        rva_to_typeinfo.insert(slot_rva, data);
                    }
                    rva_to_typeinfo_name
                        .entry(slot_rva)
                        .or_insert_with(|| self.format_type(enc_idx as i32, full_names, 0));
                }
                3 => {
                    let slot_rva = self.p.methodinfo_table_rva + dest * 8;
                    if (enc_idx as usize) < self.p.methods_count {
                        rva_to_methodinfo.insert(slot_rva, enc_idx);
                    }
                }
                5 => {
                    let slot_rva = self.p.string_literal_table_rva + dest * 8;
                    rva_to_lit_idx.insert(slot_rva, enc_idx);
                    if !has_any_lit || enc_idx > max_lit_idx {
                        max_lit_idx = enc_idx;
                        has_any_lit = true;
                    }
                }
                _ => {}
            }
        }

        // Parallel decode of all referenced string literals `0..=max_lit_idx`!
        let lit_count = if has_any_lit {
            (max_lit_idx as usize) + 1
        } else {
            0
        };
        let decoded: Vec<(String, bool)> = (0..lit_count)
            .into_par_iter()
            .map(|li| match self.decrypt_string_literal(li as u32) {
                Some(Ok(s)) => (s, false),
                Some(Err(s)) => (s, true),
                None => (String::new(), true),
            })
            .collect();

        let mut string_literals = Vec::with_capacity(lit_count);
        let mut utf8_errors = 0usize;
        for (li, (s, is_err)) in decoded.into_iter().enumerate() {
            if is_err {
                // The final literal in global-metadata.dat may include trailing alignment padding
                // before the end-of-table sentinel; all interior literals must decode cleanly.
                if li + 1 < lit_count {
                    utf8_errors += 1;
                }
            }
            string_literals.push(s);
        }

        Ok(UsageParseResult {
            rva_to_typeinfo,
            rva_to_typeinfo_name,
            rva_to_methodinfo,
            string_literals,
            rva_to_string_literal_idx: rva_to_lit_idx,
            utf8_errors,
        })
    }
}

#[inline]
fn primitive_type_name(ty: u8) -> Option<&'static str> {
    match ty {
        0x01 => Some("void"),
        0x02 => Some("bool"),
        0x03 => Some("char"),
        0x04 => Some("sbyte"),
        0x05 => Some("byte"),
        0x06 => Some("short"),
        0x07 => Some("ushort"),
        0x08 => Some("int"),
        0x09 => Some("uint"),
        0x0a => Some("long"),
        0x0b => Some("ulong"),
        0x0c => Some("float"),
        0x0d => Some("double"),
        0x0e => Some("string"),
        0x16 => Some("TypedReference"),
        0x18 => Some("IntPtr"),
        0x19 => Some("UIntPtr"),
        0x1c => Some("object"),
        _ => None,
    }
}
