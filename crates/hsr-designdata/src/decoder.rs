//! Schema-driven `FCOEMCEDLNL` dynamic binary decoder for `ExcelOutput` tables and
//! `GameCoreConfigLoader` (`B1`/`B6`) configs.

use crate::error::DecodeError;
use crate::manifest::{designv_sub_id, stable_hash32};
use crate::reader::FcoReader;
use crate::value::Value;
use hsr_schema::{EnumWireKind, ExcelFileSchema, FieldWire, SchemaRegistry, TypeSchema};

/// Maximum nesting depth for objects/collections to protect against corrupted streams.
const MAX_DECODE_DEPTH: usize = 96;

/// Maximum permitted row count in an `ExcelOutput` table.
const MAX_EXCEL_ROWS: i32 = 2_000_000;

/// Maximum permitted element count in a single array/list/dictionary field.
const MAX_COLLECTION_COUNT: i32 = 500_000;

/// Schema-driven binary decoder powered by a runtime-derived [`SchemaRegistry`].
///
/// Uses [`SchemaRegistry::special_types`] for all obfuscated primitive types (`quat_4f`,
/// `mat_16f`, `dynamic_value_lookup`), containing zero hardcoded obfuscated class names.
#[derive(Debug, Clone, Copy)]
pub struct DynamicDecoder<'a> {
    registry: &'a SchemaRegistry,
}

impl<'a> DynamicDecoder<'a> {
    /// Creates a new [`DynamicDecoder`] backed by `registry`.
    #[must_use]
    pub const fn new(registry: &'a SchemaRegistry) -> Self {
        Self { registry }
    }

    /// Returns the underlying [`SchemaRegistry`].
    #[must_use]
    pub const fn registry(&self) -> &'a SchemaRegistry {
        self.registry
    }

    /// Decodes an entire `ExcelOutput` binary table file into rows with strict EOF verification.
    ///
    /// Handles optional 1-byte `has_hash_index` prefixes as well as empty (`[]`, `[0x00]`,
    /// `[0x00, 0x00]`) tables.
    pub fn decode_excel_table(
        &self,
        bytes: &[u8],
        file_schema: &ExcelFileSchema,
    ) -> Result<Vec<Value>, DecodeError> {
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        let mut reader = FcoReader::new(bytes);
        if file_schema.has_hash_index {
            let _hash_idx = reader.read_u8()?;
            if reader.remaining() == 0 {
                return Ok(Vec::new());
            }
        }
        let count_off = reader.position();
        let row_count = reader.read_svarint32()?;
        if !(0..=MAX_EXCEL_ROWS).contains(&row_count) {
            return Err(DecodeError::InvalidCount {
                context: file_schema.row_class.clone(),
                count: i64::from(row_count),
                offset: count_off,
            });
        }

        let schema = self
            .registry
            .get_type(&file_schema.row_class)
            .ok_or_else(|| DecodeError::UnknownType(file_schema.row_class.clone()))?;

        let mut rows = Vec::with_capacity(row_count as usize);
        for _ in 0..row_count {
            rows.push(self.read_object_with_schema(schema, &mut reader, 0)?);
        }
        reader.ensure_eof(&file_schema.path)?;
        Ok(rows)
    }

    /// Decodes a single `GameCoreConfigLoader` (`B1`/`B5`/`B6`) binary config file from byte 0
    /// with strict EOF verification.
    ///
    /// Automatically handles both concrete roots (e.g. `"RPG.GameCore.LevelGraphConfig"`) and
    /// polymorphic roots (either `"RPG.GameCore.RtLevelGroupInfoBase"` or
    /// `"poly:RPG.GameCore.RtLevelGroupInfoBase"`).
    pub fn decode_config_root(&self, bytes: &[u8], root_type: &str) -> Result<Value, DecodeError> {
        let mut reader = FcoReader::new(bytes);
        let value = if let Some(base) = root_type.strip_prefix("poly:") {
            self.read_poly(base, &mut reader, 0)?
        } else if self.registry.dispatchers.contains_key(root_type) {
            self.read_poly(root_type, &mut reader, 0)?
        } else {
            self.read_object(root_type, &mut reader, 0)?
        };
        reader.ensure_eof(root_type)?;
        Ok(value)
    }

    /// Decodes a concrete C# class or struct object from `reader`.
    pub fn read_object(
        &self,
        type_name: &str,
        reader: &mut FcoReader<'_>,
        depth: usize,
    ) -> Result<Value, DecodeError> {
        let schema = self
            .registry
            .get_type(type_name)
            .ok_or_else(|| DecodeError::UnknownType(type_name.to_string()))?;
        self.read_object_with_schema(schema, reader, depth)
    }

    fn read_object_with_schema(
        self,
        schema: &TypeSchema,
        reader: &mut FcoReader<'_>,
        depth: usize,
    ) -> Result<Value, DecodeError> {
        if depth > MAX_DECODE_DEPTH {
            return Err(DecodeError::RecursionLimitExceeded {
                context: schema.name.clone(),
                limit: MAX_DECODE_DEPTH,
            });
        }
        if !schema.reads_bytes {
            return Ok(Value::Obj(Vec::new()));
        }

        let mask_words = usize::from(schema.mask_words);
        let mask_start = reader.position();
        let mut mask = [0u64; 4];
        if mask_words == 0 {
            // Tail-call 0-field type with reads_bytes=true still consumes 1 uvarint mask.
            mask[0] = reader.read_uvarint64()?;
        } else if mask_words <= 4 {
            for slot in mask.iter_mut().take(mask_words) {
                *slot = reader.read_uvarint64()?;
            }
        } else {
            return Err(DecodeError::InvalidCount {
                context: format!("{}.mask_words", schema.name),
                count: i64::from(schema.mask_words),
                offset: mask_start,
            });
        }

        let mut handled = [0u64; 4];
        let mut fields = Vec::new();

        for field in &schema.fields {
            let bit = usize::from(field.bit);
            let word_idx = bit / 64;
            let bit_in_word = bit % 64;
            if word_idx < 4 && ((mask[word_idx] >> bit_in_word) & 1) != 0 {
                handled[word_idx] |= 1u64 << bit_in_word;
                let val = self.read_value(&field.type_name, &field.wire, reader, depth + 1)?;
                fields.push((field.name.clone(), val));
            }
        }

        let check_words = mask_words.max(1);
        for wi in 0..check_words {
            let extra = mask[wi] & !handled[wi];
            if extra != 0 {
                return Err(DecodeError::UnhandledMaskBits {
                    type_name: schema.name.clone(),
                    word: wi,
                    extra_bits: extra,
                    offset: reader.position(),
                });
            }
        }

        Ok(Value::Obj(fields))
    }

    /// Decodes a polymorphic value (`uvarint type_id` followed by the resolved concrete subclass).
    pub fn read_poly(
        &self,
        base_type: &str,
        reader: &mut FcoReader<'_>,
        depth: usize,
    ) -> Result<Value, DecodeError> {
        if depth > MAX_DECODE_DEPTH {
            return Err(DecodeError::RecursionLimitExceeded {
                context: base_type.to_string(),
                limit: MAX_DECODE_DEPTH,
            });
        }
        let tid_off = reader.position();
        let type_id = reader.read_uvarint32()?;
        let concrete_name = self
            .registry
            .get_dispatcher(base_type)
            .and_then(|slots| slots.get(&type_id))
            .ok_or_else(|| DecodeError::UnknownPolymorphicSlot {
                base_type: base_type.to_string(),
                type_id,
                offset: tid_off,
            })?;

        let schema = self
            .registry
            .get_type(concrete_name)
            .ok_or_else(|| DecodeError::UnknownType(concrete_name.clone()))?;

        let mut obj_fields = if schema.reads_bytes {
            match self.read_object_with_schema(schema, reader, depth + 1)? {
                Value::Obj(f) => f,
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };

        obj_fields.push(("$type".to_string(), Value::Str(concrete_name.clone())));
        obj_fields.push(("$type_id".to_string(), Value::UInt(u64::from(type_id))));
        Ok(Value::Obj(obj_fields))
    }

    /// Decodes any wire value by C# `type_name` and optional [`FieldWire`] override.
    #[allow(clippy::too_many_lines)]
    pub fn read_value(
        &self,
        type_name: &str,
        wire: &FieldWire,
        reader: &mut FcoReader<'_>,
        depth: usize,
    ) -> Result<Value, DecodeError> {
        if depth > MAX_DECODE_DEPTH {
            return Err(DecodeError::RecursionLimitExceeded {
                context: type_name.to_string(),
                limit: MAX_DECODE_DEPTH,
            });
        }

        if let FieldWire::Poly(base) = wire {
            return self.read_poly(base, reader, depth);
        }

        // Fast dispatch for primitive & well-known public RPG/System wire types
        match type_name {
            "uint" | "ulong" | "ushort" => return Ok(Value::UInt(reader.read_uvarint64()?)),
            "int" | "long" | "short" | "RPG.GameCore.StringHash" | "System.DateTime" => {
                return Ok(Value::Int(reader.read_svarint64()?));
            }
            "RPG.GameCore.FixPoint" => return Ok(Value::FixPoint(reader.read_svarint64()?)),
            "byte" => return Ok(Value::UInt(u64::from(reader.read_u8()?))),
            "sbyte" => return Ok(Value::Int(i64::from(reader.read_i8()?))),
            "bool" => return Ok(Value::Bool(reader.read_bool()?)),
            "float" => return Ok(Value::Float(f64::from(reader.read_f32()?))),
            "double" => return Ok(Value::Float(reader.read_f64()?)),
            "string" | "RPG.GameCore.FilePath" | "RPG.GameCore.FormatString" => {
                return Ok(Value::Str(reader.read_str()?));
            }
            "RPG.Client.TextID" => {
                if *wire == FieldWire::TextIdStr {
                    let s = reader.read_str()?;
                    if s.is_empty() {
                        return Ok(Value::TextId {
                            hash32: 0,
                            hash64: 0,
                        });
                    }
                    return Ok(Value::TextId {
                        hash32: stable_hash32(&s),
                        hash64: designv_sub_id(&s),
                    });
                }
                let (hash32, hash64) = reader.read_text_id_bin()?;
                return Ok(Value::TextId { hash32, hash64 });
            }
            "RPG.GameCore.JsonEnum" => {
                let (cat, val) = reader.read_json_enum()?;
                return Ok(Value::List(vec![Value::UInt(cat), Value::UInt(val)]));
            }
            "RPG.GameCore.FixVec2" => {
                let x = reader.read_svarint64()?;
                let y = reader.read_svarint64()?;
                return Ok(Value::List(vec![Value::FixPoint(x), Value::FixPoint(y)]));
            }
            "RPG.GameCore.IVec2" | "RPG.IVec2" => {
                let x = reader.read_svarint64()?;
                let y = reader.read_svarint64()?;
                return Ok(Value::List(vec![Value::Int(x), Value::Int(y)]));
            }
            "RPG.GameCore.FixVec3" => {
                let x = reader.read_svarint64()?;
                let y = reader.read_svarint64()?;
                let z = reader.read_svarint64()?;
                return Ok(Value::List(vec![
                    Value::FixPoint(x),
                    Value::FixPoint(y),
                    Value::FixPoint(z),
                ]));
            }
            "RPG.IVec3" | "RPG.GameCore.IVec3" => {
                let x = reader.read_svarint64()?;
                let y = reader.read_svarint64()?;
                let z = reader.read_svarint64()?;
                return Ok(Value::List(vec![
                    Value::Int(x),
                    Value::Int(y),
                    Value::Int(z),
                ]));
            }
            "RPG.MVector2" | "RPG.FloatCurveFrame" => return read_f32_vec(reader, 2),
            "RPG.MVector3" => return read_f32_vec(reader, 3),
            "RPG.MColor" | "RPG.MRect" | "RPG.Vector3CurveFrame" => return read_f32_vec(reader, 4),
            "RPG.Vector4CurveFrame" => return read_f32_vec(reader, 5),
            "RPG.GameCore.DynamicFloat" => return reader.read_dynamic_float(),
            "RPG.GameCore.DynamicValue" => return reader.read_dynamic_value(),
            _ => {}
        }

        // Structurally discovered obfuscated special types (zero hardcoded names!)
        let special = &self.registry.special_types;
        if !special.quat_4f.is_empty() && type_name == special.quat_4f {
            return read_f32_vec(reader, 4);
        }
        if !special.mat_16f.is_empty() && type_name == special.mat_16f {
            return read_f32_vec(reader, 16);
        }
        if !special.dynamic_value_lookup.is_empty() && type_name == special.dynamic_value_lookup {
            return reader.read_dynamic_value_lookup(
                |r| self.read_poly("RPG.GameCore.TaskConfig", r, depth + 1),
                |r| self.read_object("RPG.GameCore.PropertyAdsorptionConfig", r, depth + 1),
            );
        }

        // 3-way enum wire encoding
        if let Some(enum_wire) = self.registry.get_enum_wire(type_name) {
            return match enum_wire {
                EnumWireKind::SignedVarint => Ok(Value::Int(reader.read_svarint64()?)),
                EnumWireKind::UnsignedVarint => Ok(Value::UInt(reader.read_uvarint64()?)),
                EnumWireKind::RawU8 => Ok(Value::UInt(u64::from(reader.read_u8()?))),
            };
        }

        // Polymorphic base class
        if self.registry.dispatchers.contains_key(type_name) {
            return self.read_poly(type_name, reader, depth);
        }

        // Arrays & single-type collections (ZigZag svarint32 count)
        if let Some(elem_type) = type_name.strip_suffix("[]") {
            return self.read_list_of(elem_type, type_name, reader, depth);
        }
        for prefix in [
            "System.Collections.Generic.List<",
            "System.Collections.Generic.HashSet<",
            "Collections.Pooled.PooledList<",
            "RPG.GameCore.NativeContainer<",
        ] {
            if let Some(rest) = type_name.strip_prefix(prefix)
                && let Some(elem_type) = rest.strip_suffix('>')
            {
                return self.read_list_of(elem_type, type_name, reader, depth);
            }
        }

        // Key-value collections (ZigZag svarint32 count)
        for prefix in [
            "System.Collections.Generic.Dictionary<",
            "Collections.Pooled.PooledDictionary<",
        ] {
            if let Some(rest) = type_name.strip_prefix(prefix)
                && let Some(inner) = rest.strip_suffix('>')
            {
                let (key_type, val_type) = split_generic_pair(inner)
                    .ok_or_else(|| DecodeError::MalformedGenericType(type_name.to_string()))?;
                let off = reader.position();
                let count = reader.read_svarint32()?;
                if !(0..=MAX_COLLECTION_COUNT).contains(&count) {
                    return Err(DecodeError::InvalidCount {
                        context: type_name.to_string(),
                        count: i64::from(count),
                        offset: off,
                    });
                }
                let mut pairs = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    let k = self.read_value(key_type, &FieldWire::Default, reader, depth + 1)?;
                    let v = self.read_value(val_type, &FieldWire::Default, reader, depth + 1)?;
                    pairs.push((k, v));
                }
                return Ok(Value::Map(pairs));
            }
        }

        // Concrete schema object
        if let Some(schema) = self.registry.get_type(type_name) {
            return self.read_object_with_schema(schema, reader, depth);
        }

        Err(DecodeError::UnknownType(type_name.to_string()))
    }

    fn read_list_of(
        self,
        elem_type: &str,
        context: &str,
        reader: &mut FcoReader<'_>,
        depth: usize,
    ) -> Result<Value, DecodeError> {
        let off = reader.position();
        let count = reader.read_svarint32()?;
        if !(0..=MAX_COLLECTION_COUNT).contains(&count) {
            return Err(DecodeError::InvalidCount {
                context: context.to_string(),
                count: i64::from(count),
                offset: off,
            });
        }
        let mut items = Vec::with_capacity(count as usize);
        for _ in 0..count {
            items.push(self.read_value(elem_type, &FieldWire::Default, reader, depth + 1)?);
        }
        Ok(Value::List(items))
    }
}

fn read_f32_vec(reader: &mut FcoReader<'_>, count: usize) -> Result<Value, DecodeError> {
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        items.push(Value::Float(f64::from(reader.read_f32()?)));
    }
    Ok(Value::List(items))
}

fn split_generic_pair(inner: &str) -> Option<(&str, &str)> {
    let mut depth: usize = 0;
    for (idx, ch) in inner.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let left = inner[..idx].trim();
                let right = inner[idx + 1..].trim();
                return Some((left, right));
            }
            _ => {}
        }
    }
    None
}

/// Maps a `BakedConfig/...` (or relative `Config/...` / `Story/...`) path to its
/// `GameCoreConfigLoader` root C# config class name.
///
/// Polymorphic roots (e.g. `"RPG.GameCore.RtLevelGroupInfoBase"`) are returned as their plain
/// base class name and automatically dispatched by [`DynamicDecoder::decode_config_root`].
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn infer_config_root_type(baked_path: &str) -> Option<&'static str> {
    let p = baked_path
        .strip_prefix("BakedConfig/")
        .unwrap_or(baked_path);
    let base = p.rsplit('/').next().unwrap_or(p);

    if p.starts_with("Story/Discussion/Mission/")
        || p.starts_with("Story/Mission/")
        || p.starts_with("Story/BattlePerformance/")
    {
        if base.contains("BPCharacterMoveConfig") {
            return Some("RPG.GameCore.BPCharacterMoveConfig");
        }
        if base.contains("BattlePerformConfig") {
            return Some("RPG.GameCore.BattlePerformConfig");
        }
        if base.contains("BattlePerformStage") {
            return Some("RPG.GameCore.BattlePerformStageConfig");
        }
        return Some("RPG.GameCore.LevelGraphConfig");
    }

    if p.starts_with("Story/CameraRegionCheck/") {
        if base == "PerformanceIDs.bytes" || base == "PerformanceIDs.json" {
            return Some("RPG.GameCore.LegacyNullRegionPerformace");
        }
        return Some("RPG.GameCore.PerformanceRegionConfig");
    }

    if p.starts_with("Config/Level/Mission/") {
        if base.starts_with("MissionInfo_") {
            return Some("RPG.GameCore.MainMissionInfoConfig");
        }
        if base.starts_with("MissionPartialInfo_") {
            return Some("RPG.GameCore.MainMissionPartialInfoConfig");
        }
        return Some("RPG.GameCore.LevelGraphConfig");
    }

    if p.starts_with("Config/Level/NPCDialogue/")
        || p.starts_with("Config/Level/PropDialogue/")
        || p.starts_with("Config/Level/CrowdBubble/")
        || p.starts_with("Config/Level/GroupGraph/")
        || p.starts_with("Config/Level/SubLevelGraph/")
        || p.starts_with("Config/Level/LevelInstanceGraph/")
        || p.starts_with("Config/Level/Tutorial/")
        || p.starts_with("Config/Level/NPC/")
        || p.starts_with("Config/Level/Maze/")
        || p.starts_with("Config/Level/Props/")
        || p.starts_with("Config/Level/TarotBook/")
        || p.starts_with("Config/PerformanceReplay/PerformanceReplayPatchLG/")
    {
        return Some("RPG.GameCore.LevelGraphConfig");
    }

    if p.starts_with("Config/Level/MunicipalChatConfig/") {
        return Some("RPG.GameCore.MunicipalChatConfig");
    }

    if p.starts_with("Config/Level/RogueDialogue/") {
        return if p.contains("/Opt/") || base.starts_with("Opt") {
            Some("RPG.GameCore.RogueDialogueEventConfig")
        } else {
            Some("RPG.GameCore.LevelGraphConfig")
        };
    }

    if p.starts_with("Config/Level/Rogue/") {
        if base.starts_with("Opt") || p.contains("/Opt/") {
            return Some("RPG.GameCore.RogueDialogueEventConfig");
        }
        if base.contains("RogueAdvRoomCandyCrashConfig") {
            return Some("RPG.GameCore.RogueAdvRoomCandyCrashConfig");
        }
        if p.contains("/RogueNPC/") || base.starts_with("RogueNPC") {
            return Some("RPG.GameCore.RogueNPCConfig");
        }
        if p.contains("/RogueMagicPower/") || base.starts_with("RogueMagicPower") {
            return Some("RPG.GameCore.RogueMagicPowerConfig");
        }
        if p.contains("/RogueChestMap/") || base.starts_with("RogueChestMap") {
            return Some("RPG.GameCore.RogueChestMapConfig");
        }
        if base.starts_with("RogueTournBuildRefFallbackLangConfig") {
            return Some("RPG.GameCore.RogueTournBuildRefFallbackLangConfig");
        }
        if base.starts_with("RogueTournBuildRefMatchConfig") {
            return Some("RPG.GameCore.RogueTournBuildRefMatchConfig");
        }
        if base.starts_with("RogueTournBuildRefSortConfig") {
            return Some("RPG.GameCore.RogueTournBuildRefSortConfig");
        }
        return Some("RPG.GameCore.LevelGraphConfig");
    }

    if p.starts_with("Config/Level/TrainParty/") {
        if p.contains("/DialogueEvent/")
            || base.contains("DialogueEvent")
            || base.starts_with("TPEventEffect_")
        {
            return Some("RPG.GameCore.TrainPartyDialogueEventConfig");
        }
        if base.starts_with("TPCardEffect_") || p.contains("/CardEffect/") {
            return Some("RPG.GameCore.TrainPartyCardEffectConfig");
        }
        if base.starts_with("TPPerformance_ActionConfig") {
            return Some("RPG.GameCore.TrainPartyPerformanceActionConfig");
        }
        if base.starts_with("TPPerformance_Act_") || p.contains("/Perform/") {
            return Some("RPG.GameCore.TrainPartyPerformanceConfig");
        }
        return Some("RPG.GameCore.LevelGraphConfig");
    }

    if p.starts_with("Config/Level/LittleGame/") {
        if p.contains("/NPC/")
            && (base.ends_with("_Config.bytes") || base.ends_with("_Config.json"))
        {
            return Some("RPG.GameCore.AdventureCharacterConfig");
        }
        if base.starts_with("ElfSpecialEventConfig_") {
            return Some("RPG.GameCore.ElfSpecialEventConfig");
        }
        if p.contains("/ElfRestaurant/") && base.starts_with("Elf") {
            return None;
        }
        return Some("RPG.GameCore.LevelGraphConfig");
    }

    if p.starts_with("Config/CutSceneCaption/")
        || p.starts_with("Config/BattleCollegeCaption/")
        || p.starts_with("Config/VideoCaption/")
    {
        return Some("RPG.GameCore.VideoCaptionConfig");
    }

    if p.starts_with("Config/Performance/PerformanceRollingSubtitles") {
        return Some("RPG.GameCore.PerformanceRollingSubtitlesConfig");
    }

    if p.starts_with("Config/LevelOutput/RuntimeFloor/")
        || p.starts_with("LevelOutput/RuntimeFloor/")
    {
        return Some("RPG.GameCore.RtLevelFloorInfo");
    }

    if p.starts_with("Config/LevelOutput/SharedRuntimeGroup/")
        || p.starts_with("LevelOutput/SharedRuntimeGroup/")
    {
        return Some("RPG.GameCore.RtLevelGroupInfoBase");
    }

    if p.starts_with("Config/LevelOutput/HeartDial/HeartDial_Floor_") {
        return Some("RPG.GameCore.GameLevelHeartDialConfigCollection");
    }

    if p.starts_with("Config/LevelOutput/HeartDial/HeartDial_Script_") {
        return Some("RPG.GameCore.GameLevelHeartDialScriptConfig");
    }

    if p.starts_with("Config/ConfigActivityClockPark/") {
        return if base.starts_with("GamePlayPageChapterStoryConfig") {
            Some("RPG.GameCore.ClockParkStoryConfig")
        } else {
            Some("RPG.GameCore.LevelGraphConfig")
        };
    }

    if p.starts_with("Config/ConfigBooklet/TarotBook/TarotBookConfig") {
        return Some("RPG.GameCore.Booklet.BookConfig");
    }

    if p.starts_with("Config/ConfigBooklet/TarotBook/Section_") {
        return Some("RPG.GameCore.Booklet.SectionConfig");
    }

    if p.starts_with("Config/Gameplays/Hipplen/Incident/") {
        return Some("RPG.GameCore.HipplenIncidentConfig");
    }

    if p.starts_with("Config/Chronicle/") {
        if base.starts_with("ChronicleMiddleMissionPack") {
            return Some("RPG.GameCore.ChronicleMiddleMissionPackConfig");
        }
        if base.starts_with("ChronicleMainGraph") || base.starts_with("ChronicleSubGraph_") {
            return Some("RPG.GameCore.MissionChronicleConfig");
        }
    }

    if p.starts_with("Config/Gameplays/LittleGame/FourRotateVoxel/Level/") {
        return Some("RPG.GameCore.LittleGameLevelConfig");
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infer_chronicle_and_four_rotate_voxel_root_types() {
        assert_eq!(
            infer_config_root_type("BakedConfig/Config/Chronicle/ChronicleMainGraph.bytes"),
            Some("RPG.GameCore.MissionChronicleConfig")
        );
        assert_eq!(
            infer_config_root_type("Config/Chronicle/ChronicleSubGraph_501.bytes"),
            Some("RPG.GameCore.MissionChronicleConfig")
        );
        assert_eq!(
            infer_config_root_type("BakedConfig/Config/Chronicle/ChronicleMiddleMissionPack.bytes"),
            Some("RPG.GameCore.ChronicleMiddleMissionPackConfig")
        );
        assert_eq!(
            infer_config_root_type(
                "BakedConfig/Config/Gameplays/LittleGame/FourRotateVoxel/Level/Mission/MAZ_B402/MAZ_B402_Mission_01.bytes"
            ),
            Some("RPG.GameCore.LittleGameLevelConfig")
        );
        assert_eq!(
            infer_config_root_type(
                "BakedConfig/Config/Level/LittleGame/FourRotateVoxel/Mission/MAZ_B402/LG_LittleGame_FourRotateVoxel_MAZ_B402_Mission_01.bytes"
            ),
            Some("RPG.GameCore.LevelGraphConfig")
        );
    }
}
