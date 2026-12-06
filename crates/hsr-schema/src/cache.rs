//! Binary `HSRS` / `HSRP` cache codec with Zstd compression and atomic `.part` writes.
//!
//! Cache directory layout (`04` §8.5):
//! ```text
//! <cache_dir>/schema/<fingerprint>/
//!   ├── schema.hsrs.zst
//!   └── paths.hsrp.zst
//! ```

use crate::error::SchemaError;
use crate::types::{
    EnumWireKind, ExcelFileSchema, FieldSchema, FieldWire, PathEntry, PathTable, SchemaRegistry,
    SpecialTypes, TypeSchema,
};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use xxhash_rust::xxh64::xxh64;

/// Magic header for `HSRS` binary schema registry blobs.
pub const HSRS_MAGIC: &[u8; 4] = b"HSRS";

/// Magic header for `HSRP` front-coded binary path table blobs.
pub const HSRP_MAGIC: &[u8; 4] = b"HSRP";

/// Binary format version for `HSRS` payloads.
pub const HSRS_FORMAT_VERSION: u16 = 1;

/// Binary format version for `HSRP` payloads.
pub const HSRP_FORMAT_VERSION: u16 = 1;

/// Default Zstd compression level for `schema.hsrs.zst` and `paths.hsrp.zst`.
pub const DEFAULT_ZSTD_LEVEL: i32 = 19;

/// Filename for the compressed schema registry inside `<cache_dir>/schema/<fingerprint>/`.
pub const SCHEMA_CACHE_FILENAME: &str = "schema.hsrs.zst";

/// Filename for the compressed path table inside `<cache_dir>/schema/<fingerprint>/`.
pub const PATHS_CACHE_FILENAME: &str = "paths.hsrp.zst";

// =============================================================================
// Compact LEB128 + interned string pool helpers
// =============================================================================

#[inline]
fn write_uvarint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}

#[inline]
fn write_str(out: &mut Vec<u8>, s: &str) {
    write_uvarint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    #[inline]
    fn read_u8(&mut self) -> Result<u8, SchemaError> {
        let b = *self
            .buf
            .get(self.pos)
            .ok_or_else(|| SchemaError::InvalidCache("unexpected EOF reading u8".into()))?;
        self.pos += 1;
        Ok(b)
    }

    #[inline]
    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], SchemaError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| SchemaError::InvalidCache("length overflow".into()))?;
        let slice = self.buf.get(self.pos..end).ok_or_else(|| {
            SchemaError::InvalidCache(format!(
                "unexpected EOF reading {len} bytes at offset {}",
                self.pos
            ))
        })?;
        self.pos = end;
        Ok(slice)
    }

    #[inline]
    fn read_u16_le(&mut self) -> Result<u16, SchemaError> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    #[inline]
    fn read_u64_le(&mut self) -> Result<u64, SchemaError> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    #[inline]
    fn read_uvarint(&mut self) -> Result<u64, SchemaError> {
        let mut val: u64 = 0;
        let mut shift: u32 = 0;
        loop {
            let b = self.read_u8()?;
            if shift >= 64 {
                return Err(SchemaError::InvalidCache("uvarint overflow".into()));
            }
            val |= u64::from(b & 0x7f) << shift;
            if (b & 0x80) == 0 {
                return Ok(val);
            }
            shift += 7;
        }
    }

    #[inline]
    fn read_usize(&mut self) -> Result<usize, SchemaError> {
        let v = self.read_uvarint()?;
        usize::try_from(v).map_err(|_| SchemaError::InvalidCache("usize overflow".into()))
    }

    #[inline]
    fn read_str(&mut self) -> Result<String, SchemaError> {
        let len = self.read_usize()?;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .map(ToOwned::to_owned)
            .map_err(|e| SchemaError::InvalidCache(format!("invalid UTF-8 string: {e}")))
    }

    #[inline]
    fn ensure_eof(&self) -> Result<(), SchemaError> {
        if self.pos != self.buf.len() {
            return Err(SchemaError::InvalidCache(format!(
                "trailing bytes after payload: pos {} != len {}",
                self.pos,
                self.buf.len()
            )));
        }
        Ok(())
    }
}

struct StringInterner {
    map: HashMap<String, usize>,
    list: Vec<String>,
}

impl StringInterner {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            list: Vec::new(),
        }
    }

    fn intern(&mut self, s: &str) -> u64 {
        if let Some(&idx) = self.map.get(s) {
            return idx as u64;
        }
        let idx = self.list.len();
        self.list.push(s.to_owned());
        self.map.insert(s.to_owned(), idx);
        idx as u64
    }
}

#[inline]
fn pool_get(pool: &[String], idx: usize) -> Result<&str, SchemaError> {
    pool.get(idx).map(String::as_str).ok_or_else(|| {
        SchemaError::InvalidCache(format!(
            "string pool index {idx} out of bounds (pool len {})",
            pool.len()
        ))
    })
}

// =============================================================================
// HSRS binary codec (SchemaRegistry)
// =============================================================================

/// Encodes a [`SchemaRegistry`] into uncompressed `HSRS` binary format.
pub fn encode_hsrs(schema: &SchemaRegistry) -> Result<Vec<u8>, SchemaError> {
    let mut interner = StringInterner::new();
    let mut body = Vec::with_capacity(1024 * 1024);

    // 0. SpecialTypes (6 interned string indices)
    write_uvarint(&mut body, interner.intern(&schema.special_types.bitmask64));
    write_uvarint(&mut body, interner.intern(&schema.special_types.bitmask128));
    write_uvarint(&mut body, interner.intern(&schema.special_types.bitmask256));
    write_uvarint(&mut body, interner.intern(&schema.special_types.quat_4f));
    write_uvarint(&mut body, interner.intern(&schema.special_types.mat_16f));
    write_uvarint(
        &mut body,
        interner.intern(&schema.special_types.dynamic_value_lookup),
    );

    // 1. Type table (deterministically sorted by type name)
    let mut type_entries: Vec<(&String, &TypeSchema)> = schema.types.iter().collect();
    type_entries.sort_unstable_by(|a, b| a.0.cmp(b.0));

    write_uvarint(&mut body, type_entries.len() as u64);
    for (tname, ts) in type_entries {
        write_uvarint(&mut body, interner.intern(tname));
        let flags = u8::from(ts.reads_bytes) | (u8::from(ts.is_struct) << 1);
        body.push(flags);
        write_uvarint(&mut body, u64::from(ts.mask_words));

        let mut fields: Vec<&FieldSchema> = ts.fields.iter().collect();
        fields.sort_unstable_by_key(|f| f.bit);
        write_uvarint(&mut body, fields.len() as u64);
        for f in fields {
            write_uvarint(&mut body, u64::from(f.bit));
            write_uvarint(&mut body, interner.intern(&f.name));
            write_uvarint(&mut body, interner.intern(&f.type_name));
            let wire_str = f.wire.to_wire_str();
            write_uvarint(&mut body, interner.intern(&wire_str));
        }
    }

    // 2. Polymorphic dispatchers table (deterministically sorted by base type and slot id)
    let mut disp_entries: Vec<(&String, &HashMap<u32, String>)> =
        schema.dispatchers.iter().collect();
    disp_entries.sort_unstable_by(|a, b| a.0.cmp(b.0));

    write_uvarint(&mut body, disp_entries.len() as u64);
    for (base, slots) in disp_entries {
        write_uvarint(&mut body, interner.intern(base));
        let mut sorted_slots: Vec<(u32, &String)> =
            slots.iter().map(|(&id, cls)| (id, cls)).collect();
        sorted_slots.sort_unstable_by_key(|&(id, _)| id);

        write_uvarint(&mut body, sorted_slots.len() as u64);
        for (type_id, deser_cls) in sorted_slots {
            write_uvarint(&mut body, u64::from(type_id));
            write_uvarint(&mut body, interner.intern(deser_cls));
        }
    }

    // 3. Excel file table (deterministically sorted by path)
    let mut excel_entries: Vec<&ExcelFileSchema> = schema.excel_files.values().collect();
    excel_entries
        .sort_unstable_by(|a, b| a.path.cmp(&b.path).then_with(|| a.hash64.cmp(&b.hash64)));

    write_uvarint(&mut body, excel_entries.len() as u64);
    for ef in excel_entries {
        body.extend_from_slice(&ef.hash64.to_le_bytes());
        write_uvarint(&mut body, interner.intern(&ef.path));
        write_uvarint(&mut body, interner.intern(&ef.row_class));
        let flags = u8::from(ef.has_hash_index) | (u8::from(ef.is_indexed) << 1);
        body.push(flags);
    }

    // 4. Enum wire table (deterministically sorted by enum name)
    let mut enum_entries: Vec<(&String, EnumWireKind)> =
        schema.enums.iter().map(|(k, &v)| (k, v)).collect();
    enum_entries.sort_unstable_by(|a, b| a.0.cmp(b.0));

    write_uvarint(&mut body, enum_entries.len() as u64);
    for (ename, kind) in enum_entries {
        write_uvarint(&mut body, interner.intern(ename));
        body.push(kind.as_u8());
    }

    // Assemble final HSRS buffer: header + string pool + body
    let pool_est: usize = interner.list.iter().map(|s| s.len() + 2).sum();
    let mut out = Vec::with_capacity(32 + schema.game_version.len() + pool_est + body.len());
    out.extend_from_slice(HSRS_MAGIC);
    out.extend_from_slice(&HSRS_FORMAT_VERSION.to_le_bytes());
    write_str(&mut out, &schema.game_version);
    write_uvarint(&mut out, interner.list.len() as u64);
    for s in &interner.list {
        write_str(&mut out, s);
    }
    out.extend_from_slice(&body);
    Ok(out)
}

/// Decodes a [`SchemaRegistry`] from uncompressed `HSRS` binary bytes.
#[allow(clippy::too_many_lines)]
pub fn decode_hsrs(bytes: &[u8]) -> Result<SchemaRegistry, SchemaError> {
    let mut cur = Cursor::new(bytes);
    let magic = cur.read_bytes(4)?;
    if magic != HSRS_MAGIC {
        return Err(SchemaError::InvalidCache(format!(
            "bad HSRS magic: {magic:?}"
        )));
    }
    let version = cur.read_u16_le()?;
    if version != HSRS_FORMAT_VERSION {
        return Err(SchemaError::InvalidCache(format!(
            "unsupported HSRS format version {version} (expected {HSRS_FORMAT_VERSION})"
        )));
    }
    let game_version = cur.read_str()?;

    // String pool
    let pool_len = cur.read_usize()?;
    let mut pool = Vec::with_capacity(pool_len);
    for _ in 0..pool_len {
        pool.push(cur.read_str()?);
    }

    // 0. SpecialTypes
    let special_types = SpecialTypes {
        bitmask64: pool_get(&pool, cur.read_usize()?)?.to_owned(),
        bitmask128: pool_get(&pool, cur.read_usize()?)?.to_owned(),
        bitmask256: pool_get(&pool, cur.read_usize()?)?.to_owned(),
        quat_4f: pool_get(&pool, cur.read_usize()?)?.to_owned(),
        mat_16f: pool_get(&pool, cur.read_usize()?)?.to_owned(),
        dynamic_value_lookup: pool_get(&pool, cur.read_usize()?)?.to_owned(),
    };

    // 1. Type table
    let type_count = cur.read_usize()?;
    let mut types = HashMap::with_capacity(type_count);
    for _ in 0..type_count {
        let name = pool_get(&pool, cur.read_usize()?)?.to_owned();
        let flags = cur.read_u8()?;
        let reads_bytes = (flags & 1) != 0;
        let is_struct = (flags & 2) != 0;
        let mask_words_u64 = cur.read_uvarint()?;
        let mask_words = u8::try_from(mask_words_u64).map_err(|_| {
            SchemaError::InvalidCache(format!("invalid mask_words {mask_words_u64}"))
        })?;
        let field_count = cur.read_usize()?;
        let mut fields = Vec::with_capacity(field_count);
        for _ in 0..field_count {
            let bit_u64 = cur.read_uvarint()?;
            let bit = u16::try_from(bit_u64)
                .map_err(|_| SchemaError::InvalidCache(format!("invalid bit index {bit_u64}")))?;
            let fname = pool_get(&pool, cur.read_usize()?)?.to_owned();
            let ftype = pool_get(&pool, cur.read_usize()?)?.to_owned();
            let wire_str = pool_get(&pool, cur.read_usize()?)?;
            fields.push(FieldSchema {
                bit,
                name: fname,
                type_name: ftype,
                wire: FieldWire::from_wire_str(wire_str),
            });
        }
        types.insert(
            name.clone(),
            TypeSchema {
                name,
                reads_bytes,
                is_struct,
                mask_words,
                fields,
            },
        );
    }

    // 2. Polymorphic dispatchers
    let disp_count = cur.read_usize()?;
    let mut dispatchers = HashMap::with_capacity(disp_count);
    for _ in 0..disp_count {
        let base = pool_get(&pool, cur.read_usize()?)?.to_owned();
        let slot_count = cur.read_usize()?;
        let mut slots = HashMap::with_capacity(slot_count);
        for _ in 0..slot_count {
            let type_id_u64 = cur.read_uvarint()?;
            let type_id = u32::try_from(type_id_u64).map_err(|_| {
                SchemaError::InvalidCache(format!("invalid dispatcher type_id {type_id_u64}"))
            })?;
            let deser_cls = pool_get(&pool, cur.read_usize()?)?.to_owned();
            slots.insert(type_id, deser_cls);
        }
        dispatchers.insert(base, slots);
    }

    // 3. Excel file table
    let excel_count = cur.read_usize()?;
    let mut excel_files = HashMap::with_capacity(excel_count);
    for _ in 0..excel_count {
        let hash64 = cur.read_u64_le()?;
        let path = pool_get(&pool, cur.read_usize()?)?.to_owned();
        let row_class = pool_get(&pool, cur.read_usize()?)?.to_owned();
        let flags = cur.read_u8()?;
        let has_hash_index = (flags & 1) != 0;
        let is_indexed = (flags & 2) != 0;
        excel_files.insert(
            hash64,
            ExcelFileSchema {
                hash64,
                path,
                row_class,
                has_hash_index,
                is_indexed,
            },
        );
    }

    // 4. Enum wire table
    let enum_count = cur.read_usize()?;
    let mut enums = HashMap::with_capacity(enum_count);
    for _ in 0..enum_count {
        let ename = pool_get(&pool, cur.read_usize()?)?.to_owned();
        let wire_byte = cur.read_u8()?;
        let kind = EnumWireKind::from_u8(wire_byte).ok_or_else(|| {
            SchemaError::InvalidCache(format!("invalid enum wire code {wire_byte}"))
        })?;
        enums.insert(ename, kind);
    }

    cur.ensure_eof()?;

    Ok(SchemaRegistry {
        game_version,
        types,
        dispatchers,
        excel_files,
        enums,
        special_types,
    })
}

// =============================================================================
// HSRP binary codec (PathTable)
// =============================================================================

/// Encodes a [`PathTable`] into uncompressed front-coded `HSRP` binary format.
pub fn encode_hsrp(paths: &PathTable) -> Result<Vec<u8>, SchemaError> {
    let mut sorted: Vec<(&str, u8)> = paths
        .entries
        .values()
        .map(|e| (e.path.as_str(), e.bundle_idx))
        .collect();
    sorted.sort_unstable_by(|a, b| {
        a.0.as_bytes()
            .cmp(b.0.as_bytes())
            .then_with(|| a.1.cmp(&b.1))
    });

    let mut out = Vec::with_capacity(16 + sorted.len() * 18);
    out.extend_from_slice(HSRP_MAGIC);
    out.extend_from_slice(&HSRP_FORMAT_VERSION.to_le_bytes());
    write_uvarint(&mut out, sorted.len() as u64);

    let mut prev: &[u8] = &[];
    for (path, bundle_idx) in sorted {
        let pb = path.as_bytes();
        let max_lcp = prev.len().min(pb.len()).min(255);
        let mut lcp = 0usize;
        while lcp < max_lcp && prev[lcp] == pb[lcp] {
            lcp += 1;
        }
        let suffix = &pb[lcp..];
        out.push(bundle_idx);
        out.push(lcp as u8);
        write_uvarint(&mut out, suffix.len() as u64);
        out.extend_from_slice(suffix);
        prev = pb;
    }

    Ok(out)
}

/// Decodes a [`PathTable`] from uncompressed front-coded `HSRP` binary bytes.
pub fn decode_hsrp(bytes: &[u8]) -> Result<PathTable, SchemaError> {
    let mut cur = Cursor::new(bytes);
    let magic = cur.read_bytes(4)?;
    if magic != HSRP_MAGIC {
        return Err(SchemaError::InvalidCache(format!(
            "bad HSRP magic: {magic:?}"
        )));
    }
    let version = cur.read_u16_le()?;
    if version != HSRP_FORMAT_VERSION {
        return Err(SchemaError::InvalidCache(format!(
            "unsupported HSRP format version {version} (expected {HSRP_FORMAT_VERSION})"
        )));
    }

    let count = cur.read_usize()?;
    let mut entries = HashMap::with_capacity(count);
    let mut prev = Vec::<u8>::with_capacity(256);

    for _ in 0..count {
        let bundle_idx = cur.read_u8()?;
        let lcp = usize::from(cur.read_u8()?);
        if lcp > prev.len() {
            return Err(SchemaError::InvalidCache(format!(
                "HSRP front-coding lcp {lcp} exceeds previous path length {}",
                prev.len()
            )));
        }
        let suffix_len = cur.read_usize()?;
        let suffix = cur.read_bytes(suffix_len)?;
        prev.truncate(lcp);
        prev.extend_from_slice(suffix);

        let path = std::str::from_utf8(&prev)
            .map(ToOwned::to_owned)
            .map_err(|e| SchemaError::InvalidCache(format!("invalid UTF-8 in HSRP path: {e}")))?;
        let hash64 = xxh64(path.as_bytes(), 0);
        entries.insert(hash64, PathEntry { bundle_idx, path });
    }

    cur.ensure_eof()?;

    Ok(PathTable { entries })
}

// =============================================================================
// Zstd + atomic filesystem cache API
// =============================================================================

/// Compresses raw bytes with Zstd at `level`.
pub fn compress_zstd(raw: &[u8], level: i32) -> Result<Vec<u8>, SchemaError> {
    zstd::bulk::compress(raw, level).map_err(|e| SchemaError::Compression(e.to_string()))
}

/// Decompresses Zstd-compressed bytes using a streaming decoder (no fixed output-size cap needed).
pub fn decompress_zstd(compressed: &[u8]) -> Result<Vec<u8>, SchemaError> {
    zstd::stream::decode_all(compressed).map_err(|e| SchemaError::Compression(e.to_string()))
}

/// Returns the cache directory for a given build `fingerprint`:
/// `<cache_dir>/schema/<fingerprint>/`.
pub fn schema_cache_dir(cache_dir: &Path, fingerprint: &str) -> Result<PathBuf, SchemaError> {
    validate_fingerprint(fingerprint)?;
    Ok(cache_dir.join("schema").join(fingerprint))
}

fn validate_fingerprint(fingerprint: &str) -> Result<(), SchemaError> {
    if fingerprint.is_empty()
        || fingerprint.contains('/')
        || fingerprint.contains('\\')
        || fingerprint.contains("..")
    {
        return Err(SchemaError::InvalidCache(format!(
            "invalid cache fingerprint: {fingerprint:?}"
        )));
    }
    Ok(())
}

/// Atomically writes `data` to `target_path` using a sibling `.part` file and rename.
fn atomic_write_bytes(target_path: &Path, data: &[u8]) -> Result<(), SchemaError> {
    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent).map_err(|source| SchemaError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let file_name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cache");
    let part_path = target_path.with_file_name(format!("{file_name}.{}.part", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&part_path)?;
        f.write_all(data)?;
        f.sync_all()?;
        Ok(())
    })();

    if let Err(source) = write_res {
        let _ = fs::remove_file(&part_path);
        return Err(SchemaError::Io {
            path: part_path,
            source,
        });
    }

    if let Err(source) = fs::rename(&part_path, target_path) {
        let _ = fs::remove_file(&part_path);
        return Err(SchemaError::Io {
            path: target_path.to_path_buf(),
            source,
        });
    }

    Ok(())
}

/// Saves a [`SchemaRegistry`] to `<cache_dir>/schema/<fingerprint>/schema.hsrs.zst`
/// using atomic `.part` write + rename.
pub fn save_cached_schema(
    cache_dir: &Path,
    fingerprint: &str,
    schema: &SchemaRegistry,
) -> Result<PathBuf, SchemaError> {
    save_cached_schema_with_level(cache_dir, fingerprint, schema, DEFAULT_ZSTD_LEVEL)
}

/// Saves a [`SchemaRegistry`] with an explicit Zstd compression level.
pub fn save_cached_schema_with_level(
    cache_dir: &Path,
    fingerprint: &str,
    schema: &SchemaRegistry,
    zstd_level: i32,
) -> Result<PathBuf, SchemaError> {
    let dir = schema_cache_dir(cache_dir, fingerprint)?;
    let path = dir.join(SCHEMA_CACHE_FILENAME);
    let raw = encode_hsrs(schema)?;
    let compressed = compress_zstd(&raw, zstd_level)?;
    atomic_write_bytes(&path, &compressed)?;
    Ok(path)
}

/// Loads a cached [`SchemaRegistry`] from `<cache_dir>/schema/<fingerprint>/schema.hsrs.zst`.
///
/// Returns `Ok(None)` if the cache file does not exist.
pub fn load_cached_schema(
    cache_dir: &Path,
    fingerprint: &str,
) -> Result<Option<SchemaRegistry>, SchemaError> {
    let dir = schema_cache_dir(cache_dir, fingerprint)?;
    let path = dir.join(SCHEMA_CACHE_FILENAME);
    if !path.is_file() {
        return Ok(None);
    }
    let compressed = fs::read(&path).map_err(|source| SchemaError::Io {
        path: path.clone(),
        source,
    })?;
    let raw = decompress_zstd(&compressed)?;
    let schema = decode_hsrs(&raw)?;
    Ok(Some(schema))
}

/// Saves a [`PathTable`] to `<cache_dir>/schema/<fingerprint>/paths.hsrp.zst`
/// using atomic `.part` write + rename.
pub fn save_cached_paths(
    cache_dir: &Path,
    fingerprint: &str,
    paths: &PathTable,
) -> Result<PathBuf, SchemaError> {
    save_cached_paths_with_level(cache_dir, fingerprint, paths, DEFAULT_ZSTD_LEVEL)
}

/// Saves a [`PathTable`] with an explicit Zstd compression level.
pub fn save_cached_paths_with_level(
    cache_dir: &Path,
    fingerprint: &str,
    paths: &PathTable,
    zstd_level: i32,
) -> Result<PathBuf, SchemaError> {
    let dir = schema_cache_dir(cache_dir, fingerprint)?;
    let path = dir.join(PATHS_CACHE_FILENAME);
    let raw = encode_hsrp(paths)?;
    let compressed = compress_zstd(&raw, zstd_level)?;
    atomic_write_bytes(&path, &compressed)?;
    Ok(path)
}

/// Loads a cached [`PathTable`] from `<cache_dir>/schema/<fingerprint>/paths.hsrp.zst`.
///
/// Returns `Ok(None)` if the cache file does not exist.
pub fn load_cached_paths(
    cache_dir: &Path,
    fingerprint: &str,
) -> Result<Option<PathTable>, SchemaError> {
    let dir = schema_cache_dir(cache_dir, fingerprint)?;
    let path = dir.join(PATHS_CACHE_FILENAME);
    if !path.is_file() {
        return Ok(None);
    }
    let compressed = fs::read(&path).map_err(|source| SchemaError::Io {
        path: path.clone(),
        source,
    })?;
    let raw = decompress_zstd(&compressed)?;
    let table = decode_hsrp(&raw)?;
    Ok(Some(table))
}
