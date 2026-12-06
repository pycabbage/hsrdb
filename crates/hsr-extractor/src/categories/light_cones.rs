//! Category 7: `light_cones/` — Light Cone profiles, lore, and S1–S5 superimposed skill effects.
//!
//! Outputs:
//! - `light_cones/{equipment_id}.txt` — `EquipmentConfig(+LD)` joined with
//!   `EquipmentSkillConfig(+LD)` (S1–S5 `ParamSpec::Multi` slash-separated scaling, e.g.
//!   `30%/38%/45%/53%/60%`) and `ItemConfigEquipment(+LD)` (`ID == EquipmentID`).
//!   Metadata (`title`, `equipment_id`, `rarity`, `path`, `path_name`, `skill_name`) lives
//!   exclusively in `.txt.metadata.json`; `.txt` holds pure in-game text only.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use hsr_text::ParamSpec;
use serde_json::json;

use crate::context::LangContext;
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Data Bank `AtlasConfig.ID` for Light Cones (`光円錐` / `Light Cones` / `光锥`).
const ATLAS_LIGHT_CONES_ID: i64 = 7;

/// Extracts all structured documents for `light_cones/`.
#[allow(clippy::too_many_lines)]
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let claimed = claim_light_cone_tables(ctx);
    let repo = ctx.repo();

    // Index AvatarBaseType for localized Path names (read-only lookup; claimed by `characters`).
    let mut path_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in repo.rows("AvatarBaseType") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            path_by_id.insert(id, row);
        }
    }

    // Index EquipmentSkillConfig (+LD) grouped by SkillID, sorted by Level ascending.
    let mut skills_by_id: HashMap<i64, Vec<(&Value, &str)>> = HashMap::new();
    for stem in ["EquipmentSkillConfig", "EquipmentSkillConfigLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(skid) = row.field("SkillID").and_then(Value::as_i64) {
                skills_by_id.entry(skid).or_default().push((row, bpath));
            }
        }
    }
    for lvls in skills_by_id.values_mut() {
        lvls.sort_by_key(|(row, _)| row.field("Level").and_then(Value::as_i64).unwrap_or(0));
    }

    // Index ItemConfigEquipment (+LD) by ID.
    let mut items_by_id: HashMap<i64, (&Value, &str)> = HashMap::new();
    for stem in ["ItemConfigEquipment", "ItemConfigEquipmentLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(id) = row.field("ID").and_then(Value::as_i64) {
                items_by_id.insert(id, (row, bpath));
            }
        }
    }

    // Collect EquipmentConfig (+LD) ordered deterministically by EquipmentID.
    let mut equip_by_id: BTreeMap<i64, (&Value, &str)> = BTreeMap::new();
    for stem in ["EquipmentConfig", "EquipmentConfigLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(id) = row.field("EquipmentID").and_then(Value::as_i64) {
                equip_by_id.insert(id, (row, bpath));
            }
        }
    }

    let mut docs = Vec::with_capacity(equip_by_id.len());
    let mut consumed_items: HashSet<i64> = HashSet::new();

    for (eq_id, (eq_row, eq_bpath)) in equip_by_id {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        source_files.insert(eq_bpath.to_owned());

        let title = ctx
            .resolve_field(eq_row, "EquipmentName", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                items_by_id
                    .get(&eq_id)
                    .and_then(|(it, _)| ctx.resolve_field(it, "ItemName", &mut doc_hashes))
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();

        let rarity = eq_row
            .field("Rarity")
            .and_then(Value::as_i64)
            .filter(|&r| r > 0)
            .unwrap_or(0);

        let base_type_id = eq_row
            .field("AvatarBaseType")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let canonical_path = canonical_path_enum(base_type_id);
        let path_name = path_by_id
            .get(&base_type_id)
            .and_then(|pr| ctx.resolve_field(pr, "BaseTypeText", &mut doc_hashes))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let eq_desc = ctx
            .resolve_field(eq_row, "EquipmentDesc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let skill_id = eq_row.field("SkillID").and_then(Value::as_i64).unwrap_or(0);
        let mut skill_name = String::new();
        let mut skill_desc = String::new();

        if let Some(lvls) = skills_by_id.get(&skill_id)
            && let Some(&(first_row, _)) = lvls.first()
        {
            for &(_, sbpath) in lvls {
                source_files.insert(sbpath.to_owned());
            }
            skill_name = ctx
                .resolve_field(first_row, "SkillName", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();

            let param_vecs: Vec<Vec<i64>> = lvls
                .iter()
                .map(|(row, _)| ctx.extract_fixpoints(row, "ParamList"))
                .collect();
            let param_slices: Vec<&[i64]> = param_vecs.iter().map(Vec::as_slice).collect();
            let spec = if param_slices.len() > 1 {
                ParamSpec::Multi(&param_slices)
            } else {
                ParamSpec::Single(param_slices.first().copied().unwrap_or(&[]))
            };
            skill_desc = ctx
                .resolve_field_with_params(first_row, "SkillDesc", &spec, &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
        }

        let mut lore = String::new();
        let mut item_desc = String::new();
        if let Some(&(item_row, item_bpath)) = items_by_id.get(&eq_id) {
            consumed_items.insert(eq_id);
            source_files.insert(item_bpath.to_owned());
            // Record ItemName hash as well (often matches EquipmentName, ensures coverage if distinct).
            let _ = ctx.resolve_field(item_row, "ItemName", &mut doc_hashes);
            item_desc = ctx
                .resolve_field(item_row, "ItemDesc", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            lore = ctx
                .resolve_field(item_row, "ItemBGDesc", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
        }

        // Build pure in-game text body: skill (name + S1-S5 description) and deduplicated lore.
        let mut sections: Vec<String> = Vec::new();

        if !skill_name.is_empty() || !skill_desc.is_empty() {
            let mut skill_block = String::new();
            if !skill_name.is_empty() {
                let _ = writeln!(skill_block, "## {skill_name}");
            }
            if !skill_desc.is_empty() {
                let _ = writeln!(skill_block, "{skill_desc}");
            }
            let trimmed = skill_block.trim();
            if !trimmed.is_empty() {
                sections.push(trimmed.to_owned());
            }
        }

        let mut lore_paras: Vec<String> = Vec::new();
        let mut seen_lore: HashSet<String> = HashSet::new();
        for para in [eq_desc, item_desc, lore] {
            if !para.is_empty() && seen_lore.insert(para.clone()) {
                lore_paras.push(para);
            }
        }
        if !lore_paras.is_empty() {
            sections.push(lore_paras.join("\n\n"));
        }

        let body = sections.join("\n\n---\n\n");
        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let rel_path = format!("light_cones/{eq_id}");
        let doc = Document::new(rel_path, Category::LightCones, "equipment", title, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "equipment_id": eq_id }))
            .with_details(json!({
                "equipment_id": eq_id,
                "rarity": rarity,
                "path": canonical_path,
                "path_name": path_name,
                "skill_id": skill_id,
                "skill_name": skill_name,
            }));
        docs.push(doc);
    }

    // Forward-compat safety net: capture any remaining unconsumed ItemConfigEquipment rows or
    // additional claimed Equipment* tables if they ever hold text.
    if let Some(extra_doc) = extract_extra_equipment_texts(ctx, &claimed, &consumed_items) {
        docs.push(extra_doc);
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

/// Claims all `Equipment*` and `ItemConfigEquipment*` `ExcelOutput` tables.
fn claim_light_cone_tables(ctx: &LangContext<'_>) -> Vec<String> {
    let mut claimed = Vec::new();
    for stem in ctx.repo().all_tables_sorted() {
        if is_light_cone_table(stem) {
            ctx.claim_table(stem);
            claimed.push(stem.clone());
        }
    }
    for base in [
        "EquipmentConfig",
        "EquipmentSkillConfig",
        "EquipmentAtlas",
        "EquipmentPromotionConfig",
        "EquipmentExpItemConfig",
        "EquipmentExpType",
        "ItemConfigEquipment",
    ] {
        ctx.claim_table_with_ld(base);
    }
    claimed
}

fn is_light_cone_table(stem: &str) -> bool {
    stem.starts_with("Equipment") || stem.starts_with("ItemConfigEquipment")
}

/// Maps `AvatarBaseType` integer enum to canonical language-independent enum key (`02` §4.2).
pub(crate) fn canonical_path_enum(base_type: i64) -> String {
    match base_type {
        1 => "Warrior".to_owned(),
        2 => "Rogue".to_owned(),
        3 => "Mage".to_owned(),
        4 => "Shaman".to_owned(),
        5 => "Warlock".to_owned(),
        6 => "Knight".to_owned(),
        7 => "Priest".to_owned(),
        8 => "Memory".to_owned(),
        9 => "Elation".to_owned(),
        other => other.to_string(),
    }
}

fn extract_extra_equipment_texts(
    ctx: &LangContext<'_>,
    claimed: &[String],
    consumed_items: &HashSet<i64>,
) -> Option<Document> {
    let repo = ctx.repo();
    let handled: HashSet<&str> = [
        "EquipmentConfig",
        "EquipmentConfigLD",
        "EquipmentSkillConfig",
        "EquipmentSkillConfigLD",
        "ItemConfigEquipment",
        "ItemConfigEquipmentLD",
    ]
    .into_iter()
    .collect();

    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut seen_blocks: HashSet<String> = HashSet::new();
    let mut entry_count = 0usize;

    // Unreferenced ItemConfigEquipment rows (if any).
    for stem in ["ItemConfigEquipment", "ItemConfigEquipmentLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let mut table_used = false;
        for row in &table.rows {
            let id = row.field("ID").and_then(Value::as_i64).unwrap_or(0);
            if consumed_items.contains(&id) {
                continue;
            }
            let vals = dedup_clean_texts(ctx.extract_all_value_texts_pure(row, &mut doc_hashes));
            if !vals.is_empty() {
                table_used = true;
                let joined = vals.join("\n");
                if seen_blocks.insert(joined.clone()) {
                    blocks.push(joined);
                    entry_count += 1;
                }
            }
        }
        if table_used {
            source_files.insert(table.baked_path.clone());
        }
    }

    // Any other Equipment* tables that hold text.
    for stem in claimed {
        if handled.contains(stem.as_str()) {
            continue;
        }
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let mut table_used = false;
        for row in &table.rows {
            let vals = dedup_clean_texts(ctx.extract_all_value_texts_pure(row, &mut doc_hashes));
            if !vals.is_empty() {
                table_used = true;
                let joined = vals.join("\n");
                if seen_blocks.insert(joined.clone()) {
                    blocks.push(joined);
                    entry_count += 1;
                }
            }
        }
        if table_used {
            source_files.insert(table.baked_path.clone());
        }
    }

    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let title = ctx
        .lookup_atlas_name(ATLAS_LIGHT_CONES_ID, &mut doc_hashes)
        .unwrap_or_default();
    let body = blocks.join("\n\n");
    Some(
        Document::new(
            "light_cones/misc",
            Category::LightCones,
            "misc",
            title,
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({}))
        .with_details(json!({
            "entry_count": entry_count,
        })),
    )
}

fn dedup_clean_texts(texts: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for text in texts {
        let trimmed = text.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_cone_table_classifier_and_paths() {
        assert!(is_light_cone_table("EquipmentConfig"));
        assert!(is_light_cone_table("EquipmentSkillConfig"));
        assert!(is_light_cone_table("ItemConfigEquipment"));
        assert!(!is_light_cone_table("RelicConfig"));
        assert_eq!(canonical_path_enum(1), "Warrior");
        assert_eq!(canonical_path_enum(6), "Knight");
        assert_eq!(canonical_path_enum(8), "Memory");
    }
}
