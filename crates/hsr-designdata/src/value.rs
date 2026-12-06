//! Dynamic AST representation for decoded `FCOEMCEDLNL` binary records.

use serde::{Deserialize, Serialize};

/// Decoded value from an `ExcelOutput` table row or `GameCoreConfigLoader` binary config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Value {
    /// Null / absent value (e.g. unknown `DynamicValue` tag or empty optional).
    Null,
    /// Boolean scalar.
    Bool(bool),
    /// Signed 64-bit integer (`sbyte`, `short`, `int`, `long`, signed enums, `StringHash`, `DateTime`).
    Int(i64),
    /// Unsigned 64-bit integer (`byte`, `ushort`, `uint`, `ulong`, unsigned/`byte` enums, `$type_id`).
    UInt(u64),
    /// IEEE-754 floating point scalar (`float`, `double`).
    Float(f64),
    /// UTF-8 string (`string`, `FilePath`, `FormatString`).
    Str(String),
    /// Dual-hash `RPG.Client.TextID` (`hash32` DJB2 + authoritative `hash64` `xxHash64`).
    TextId {
        /// 32-bit two-lane DJB2 `StableHash32`.
        hash32: i32,
        /// Authoritative 64-bit `xxHash64(UTF-8, seed = 0)`.
        hash64: u64,
    },
    /// Dual-mode `RPG.GameCore.FixPoint` raw `i64` representation.
    FixPoint(i64),
    /// Ordered sequence (`T[]`, `List<T>`, `HashSet<T>`, `PooledList<T>`, fixed vectors, etc.).
    List(Vec<Self>),
    /// Ordered key-value map (`Dictionary<K, V>`, `PooledDictionary<K, V>`, `DynamicValue` maps).
    Map(Vec<(Self, Self)>),
    /// Structured C# class/struct object storing set `(field_name, value)` pairs.
    ///
    /// Polymorphic instances also carry `"$type"` (`Value::Str`) and `"$type_id"` (`Value::UInt`).
    Obj(Vec<(String, Self)>),
}

impl Value {
    /// Returns `true` if this value is [`Value::Null`].
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Returns the inner string slice if this value is [`Value::Str`].
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns a signed integer value if this is [`Value::Int`], or a lossless conversion from
    /// [`Value::UInt`] (when `<= i64::MAX`) or [`Value::FixPoint`].
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Self::Int(v) | Self::FixPoint(v) => Some(v),
            Self::UInt(v) => i64::try_from(v).ok(),
            _ => None,
        }
    }

    /// Returns an unsigned integer value if this is [`Value::UInt`], or a lossless conversion from
    /// non-negative [`Value::Int`].
    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Self::UInt(v) => Some(v),
            Self::Int(v) => u64::try_from(v).ok(),
            _ => None,
        }
    }

    /// Returns a floating-point value if this is [`Value::Float`].
    #[must_use]
    pub const fn as_f64(&self) -> Option<f64> {
        match *self {
            Self::Float(v) => Some(v),
            _ => None,
        }
    }

    /// Returns a boolean value if this is [`Value::Bool`].
    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match *self {
            Self::Bool(v) => Some(v),
            _ => None,
        }
    }

    /// Returns `(hash32, hash64)` if this is [`Value::TextId`].
    #[must_use]
    pub const fn as_text_id(&self) -> Option<(i32, u64)> {
        match *self {
            Self::TextId { hash32, hash64 } => Some((hash32, hash64)),
            _ => None,
        }
    }

    /// Returns the raw `i64` payload if this is [`Value::FixPoint`].
    #[must_use]
    pub const fn as_fixpoint(&self) -> Option<i64> {
        match *self {
            Self::FixPoint(raw) => Some(raw),
            _ => None,
        }
    }

    /// Returns the element slice if this is [`Value::List`].
    #[must_use]
    pub fn as_list(&self) -> Option<&[Self]> {
        match self {
            Self::List(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    /// Returns the key-value entry slice if this is [`Value::Map`].
    #[must_use]
    pub fn as_map(&self) -> Option<&[(Self, Self)]> {
        match self {
            Self::Map(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    /// Returns the `(field_name, value)` slice if this is [`Value::Obj`].
    #[must_use]
    pub fn as_obj(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Obj(fields) => Some(fields.as_slice()),
            _ => None,
        }
    }

    /// Looks up a named field inside [`Value::Obj`].
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Self> {
        let fields = self.as_obj()?;
        fields.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    /// Returns the polymorphic `"$type"` tag if present on a [`Value::Obj`].
    #[must_use]
    pub fn type_name(&self) -> Option<&str> {
        self.field("$type").and_then(Self::as_str)
    }
}
