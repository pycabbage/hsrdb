//! Core schema registry, polymorphic dispatcher, Excel file table, and path table types.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use xxhash_rust::xxh64::xxh64;

/// Wire encoding category for C# `enum` types in `FCOEMCEDLNL` binary streams
/// (matches `HSRS` `enum_wire: u8` specification).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EnumWireKind {
    /// Signed underlying type (`sbyte`, `short`, `int`, `long`) -> `ZigZag` LEB128 (`svarint`).
    SignedVarint = 0,
    /// Multi-byte unsigned underlying type (`ushort`, `uint`, `ulong`) -> unsigned LEB128 (`uvarint`).
    UnsignedVarint = 1,
    /// `byte` (`u8`) underlying type -> raw single byte (`raw_u8`).
    RawU8 = 2,
}

impl EnumWireKind {
    /// Returns the compact `HSRS` wire discriminant (`0`, `1`, or `2`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a compact `HSRS` wire discriminant (`0`, `1`, or `2`).
    #[must_use]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::SignedVarint),
            1 => Some(Self::UnsignedVarint),
            2 => Some(Self::RawU8),
            _ => None,
        }
    }
}

impl From<hsr_il2cpp::EnumWireKind> for EnumWireKind {
    fn from(kind: hsr_il2cpp::EnumWireKind) -> Self {
        match kind {
            hsr_il2cpp::EnumWireKind::SignedVarint => Self::SignedVarint,
            hsr_il2cpp::EnumWireKind::UnsignedVarint => Self::UnsignedVarint,
            hsr_il2cpp::EnumWireKind::RawU8 => Self::RawU8,
        }
    }
}

/// Non-enum field-level wire override discovered during x86-64 disassembly.
///
/// Enum wire encodings are stored exclusively in [`SchemaRegistry::enums`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FieldWire {
    /// Standard wire encoding determined directly by [`FieldSchema::type_name`].
    #[default]
    Default,
    /// Standard binary `RPG.Client.TextID` (`svarint32 hash32` + `uvarint64 hash64`).
    TextIdBin,
    /// Rare string-encoded `RPG.Client.TextID` (`string` hashed via `xxHash64`).
    TextIdStr,
    /// Explicit polymorphic dispatch override naming the dispatcher base type.
    Poly(String),
}

impl FieldWire {
    /// Serializes to the compact `HSRS` string-pool representation.
    #[must_use]
    pub fn to_wire_str(&self) -> String {
        match self {
            Self::Default => String::new(),
            Self::TextIdBin => "textid_bin".to_string(),
            Self::TextIdStr => "textid_str".to_string(),
            Self::Poly(base) => format!("poly:{base}"),
        }
    }

    /// Parses from the compact `HSRS` string-pool representation.
    #[must_use]
    pub fn from_wire_str(s: &str) -> Self {
        if s.is_empty() || s.starts_with("enum_") {
            Self::Default
        } else if s == "textid_bin" {
            Self::TextIdBin
        } else if s == "textid_str" {
            Self::TextIdStr
        } else if let Some(base) = s.strip_prefix("poly:") {
            Self::Poly(base.to_string())
        } else {
            Self::Default
        }
    }
}

/// Single bit-indexed field inside a [`TypeSchema`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSchema {
    /// 0-based presence bit index in the object's bitmask.
    pub bit: u16,
    /// C# field name (from IL2CPP metadata).
    pub name: String,
    /// Formatted C# field type name (e.g. `"int"`, `"RPG.Client.TextID"`, `"List<string>"`).
    pub type_name: String,
    /// Non-enum wire override, if any.
    pub wire: FieldWire,
}

/// Binary deserialization schema for a single C# class or struct.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeSchema {
    /// Full dotted C# type name.
    pub name: String,
    /// `true` if deserializing an instance consumes a presence bitmask (`false` for 0-byte subclasses).
    pub reads_bytes: bool,
    /// `true` if this type is a C# value-type `struct`.
    pub is_struct: bool,
    /// Exact number of `uvarint64` presence bitmask words read on the wire (`0`, `1`, `2`, or `4` verbatim!).
    pub mask_words: u8,
    /// Fields sorted in ascending [`FieldSchema::bit`] order.
    pub fields: Vec<FieldSchema>,
}

/// Metadata mapping a `DesignV` `ExcelOutput` data file (`hash64`) to its Row class and framing flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExcelFileSchema {
    /// `xxHash64(path.as_bytes(), 0)` matching `DesignV` `sub_id`.
    pub hash64: u64,
    /// Logical `DesignV` path (e.g. `"BakedConfig/ExcelOutput/AchievementData.bytes"`).
    pub path: String,
    /// Full C# Row type name in [`SchemaRegistry::types`].
    pub row_class: String,
    /// `true` if the binary file starts with a 1-byte `HashIndex` before `row_count`.
    pub has_hash_index: bool,
    /// `true` if the loader uses `TableLRUCache` (indexed/sharded table).
    pub is_indexed: bool,
}

/// Structurally discovered obfuscated primitive type names from the serializer helper class.
///
/// Persisted inside `HSRS` so warm-cache runs in `hsr-designdata` need zero IL2CPP access
/// and zero hardcoded obfuscated names.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SpecialTypes {
    /// 64-bit presence bitmask struct (`1 x ulong`).
    pub bitmask64: String,
    /// 128-bit presence bitmask struct (`2 x ulong`).
    pub bitmask128: String,
    /// 256-bit presence bitmask struct (`4 x ulong`).
    pub bitmask256: String,
    /// Fixed 4-float struct (`Quaternion`, `<4f>`).
    pub quat_4f: String,
    /// Fixed 16-float struct (`Matrix4x4`, `<16f>`).
    pub mat_16f: String,
    /// Obfuscated `DynamicValueLookup` class (`Dictionary<RPG.GameCore.StringHash, ...>`).
    pub dynamic_value_lookup: String,
}

impl SpecialTypes {
    /// Returns `true` if `type_name` matches any of the 6 discovered obfuscated primitive types.
    #[must_use]
    pub fn contains(&self, type_name: &str) -> bool {
        !type_name.is_empty()
            && (type_name == self.bitmask64
                || type_name == self.bitmask128
                || type_name == self.bitmask256
                || type_name == self.quat_4f
                || type_name == self.mat_16f
                || type_name == self.dynamic_value_lookup)
    }
}

/// Unified runtime schema registry covering all `ExcelOutput` tables, Story/Level configs,
/// polymorphic dispatchers, enum wire kinds, and structurally discovered primitive types.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SchemaRegistry {
    /// Game/build version string (e.g. `"StarRail_4.7"` or `BinaryVersion` build tag).
    pub game_version: String,
    /// All binary-deserializable types (`full_name -> TypeSchema`).
    pub types: HashMap<String, TypeSchema>,
    /// All polymorphic dispatchers (`base_type -> (type_id -> concrete_deser_class_name)`).
    ///
    /// Note: `reads_bytes` is stored exclusively on [`SchemaRegistry::types`] as single source of truth.
    pub dispatchers: HashMap<String, HashMap<u32, String>>,
    /// All mapped `ExcelOutput` data files (`designv_hash64 -> ExcelFileSchema`).
    pub excel_files: HashMap<u64, ExcelFileSchema>,
    /// Wire encoding for every referenced enum (`enum_full_name -> EnumWireKind`).
    pub enums: HashMap<String, EnumWireKind>,
    /// Structurally discovered obfuscated primitive type names.
    pub special_types: SpecialTypes,
}

impl SchemaRegistry {
    /// Looks up a [`TypeSchema`] by full C# type name.
    #[must_use]
    pub fn get_type(&self, type_name: &str) -> Option<&TypeSchema> {
        self.types.get(type_name)
    }

    /// Looks up a polymorphic dispatcher table by base type name.
    #[must_use]
    pub fn get_dispatcher(&self, base_type: &str) -> Option<&HashMap<u32, String>> {
        self.dispatchers.get(base_type)
    }

    /// Resolves `(base_type, type_id)` to the concrete target [`TypeSchema`].
    #[must_use]
    pub fn resolve_polymorphic(&self, base_type: &str, type_id: u32) -> Option<&TypeSchema> {
        let concrete = self.dispatchers.get(base_type)?.get(&type_id)?;
        self.types.get(concrete)
    }

    /// Looks up an [`ExcelFileSchema`] by `DesignV` `sub_id` (`xxHash64`).
    #[must_use]
    pub fn get_excel_file(&self, hash64: u64) -> Option<&ExcelFileSchema> {
        self.excel_files.get(&hash64)
    }

    /// Looks up an [`ExcelFileSchema`] by its logical `DesignV` path.
    #[must_use]
    pub fn get_excel_file_by_path(&self, path: &str) -> Option<&ExcelFileSchema> {
        let h = xxh64(path.as_bytes(), 0);
        self.excel_files.get(&h)
    }

    /// Looks up the 3-way wire encoding for an enum type.
    #[must_use]
    pub fn get_enum_wire(&self, enum_name: &str) -> Option<EnumWireKind> {
        self.enums.get(enum_name).copied()
    }

    /// Returns the total number of polymorphic slots across all dispatchers.
    #[must_use]
    pub fn total_dispatcher_slots(&self) -> usize {
        self.dispatchers.values().map(HashMap::len).sum()
    }
}

/// Single resolved path entry in a [`PathTable`] (`HSRP`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathEntry {
    /// `DesignV` bundle index (e.g. `1` for `B1`, `5` for `B5`, `6` for `B6`).
    pub bundle_idx: u8,
    /// Normalized forward-slash `DesignV` short name (e.g. `"BakedConfig/Story/..."`).
    pub path: String,
}

/// Resolved `DesignV` `sub_id` (`xxHash64`) -> [`PathEntry`] lookup table (`HSRP`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PathTable {
    /// Map from `xxHash64(path.as_bytes(), 0)` to its bundle index and logical path.
    pub entries: HashMap<u64, PathEntry>,
}

impl PathTable {
    /// Creates an empty [`PathTable`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// Creates an empty [`PathTable`] with pre-allocated capacity.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: HashMap::with_capacity(capacity),
        }
    }

    /// Inserts a path into the table, computing its `xxHash64(path, 0)` key automatically.
    pub fn insert(&mut self, bundle_idx: u8, path: String) -> u64 {
        let hash64 = xxh64(path.as_bytes(), 0);
        self.entries.insert(hash64, PathEntry { bundle_idx, path });
        hash64
    }

    /// Inserts a path with a pre-computed `hash64` key.
    pub fn insert_with_hash(&mut self, hash64: u64, bundle_idx: u8, path: String) {
        self.entries.insert(hash64, PathEntry { bundle_idx, path });
    }

    /// Looks up a [`PathEntry`] by `DesignV` `sub_id` (`xxHash64`).
    #[must_use]
    pub fn get(&self, hash64: u64) -> Option<&PathEntry> {
        self.entries.get(&hash64)
    }

    /// Looks up a [`PathEntry`] by logical path string.
    #[must_use]
    pub fn get_by_path(&self, path: &str) -> Option<&PathEntry> {
        let h = xxh64(path.as_bytes(), 0);
        self.entries.get(&h)
    }

    /// Number of path entries in the table.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the table contains no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over all `(hash64, &PathEntry)` whose `path` starts with `prefix`.
    pub fn iter_by_prefix<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = (u64, &'a PathEntry)> {
        self.entries
            .iter()
            .filter(move |(_, entry)| entry.path.starts_with(prefix))
            .map(|(&h, entry)| (h, entry))
    }
}
