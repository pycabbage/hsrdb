//! Category 8: `relics/` — Relic and Planar Ornament sets (2pc/4pc effects + all piece lore).
//!
//! Outputs:
//! - `relics/{set_id}.txt` — `RelicSetConfig` joined with `RelicSetSkillConfig` (str-key bonuses +
//!   `AbilityParamList`), `RelicDataInfo` (str-key piece names & stories), `RelicBaseType` (slot
//!   labels), and `ItemConfigRelic` (`ItemConfigRelic.ID -> RelicConfig.ID -> RelicConfig.SetID`).
//!   Metadata (`title`, `set_id`, `is_planar_ornament`, `piece_count`, `piece_names`) lives
//!   exclusively in `.txt.metadata.json`; `.txt` holds pure in-game text only.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use hsr_text::ParamSpec;
use serde_json::json;

use crate::context::LangContext;
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Data Bank `AtlasConfig.ID` for Relics (`遺物` / `Relics` / `遗器`).
const ATLAS_RELICS_ID: i64 = 6;
/// Official `TextMap` `hash64` for `2セット` / `2-Pc` / `二件套`.
const TEXTMAP_RELIC_2PC_HASH: u64 = 2_975_653_673_402_842_833;
/// Official `TextMap` `hash64` for `4セット` / `4-Pc` / `四件套`.
const TEXTMAP_RELIC_4PC_HASH: u64 = 16_610_016_711_199_541_295;

/// Extracts all structured documents for `relics/`.
#[allow(clippy::too_many_lines)]
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let claimed = claim_relic_tables(ctx);
    let repo = ctx.repo();

    // Index RelicBaseType by slot Type.
    let mut slot_by_type: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in repo.rows("RelicBaseType") {
        if let Some(ty) = row.field("Type").and_then(Value::as_i64) {
            slot_by_type.insert(ty, row);
        }
    }

    // Index RelicSetSkillConfig grouped by SetID, sorted by RequireNum ascending.
    let mut skills_by_set: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("RelicSetSkillConfig") {
        if let Some(sid) = row.field("SetID").and_then(Value::as_i64) {
            skills_by_set.entry(sid).or_default().push(row);
        }
    }
    for list in skills_by_set.values_mut() {
        list.sort_by_key(|r| r.field("RequireNum").and_then(Value::as_i64).unwrap_or(0));
    }

    // Index RelicDataInfo grouped by SetID, sorted by Type ascending.
    let mut pieces_by_set: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("RelicDataInfo") {
        if let Some(sid) = row.field("SetID").and_then(Value::as_i64) {
            pieces_by_set.entry(sid).or_default().push(row);
        }
    }
    for list in pieces_by_set.values_mut() {
        list.sort_by_key(|r| r.field("Type").and_then(Value::as_i64).unwrap_or(0));
    }

    // Map RelicConfig.ID -> (SetID, Type) for joining ItemConfigRelic.ID -> SetID.
    let mut relic_to_set: HashMap<i64, (i64, i64)> = HashMap::new();
    for row in repo.rows("RelicConfig") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64)
            && let Some(set_id) = row.field("SetID").and_then(Value::as_i64)
        {
            let ty = row.field("Type").and_then(Value::as_i64).unwrap_or(0);
            relic_to_set.insert(id, (set_id, ty));
        }
    }

    let mut items_by_set: HashMap<i64, Vec<&Value>> = HashMap::new();
    let mut unlinked_relic_items: Vec<&Value> = Vec::new();
    for row in repo.rows("ItemConfigRelic") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64)
            && let Some(&(set_id, _)) = relic_to_set.get(&id)
        {
            items_by_set.entry(set_id).or_default().push(row);
        } else {
            unlinked_relic_items.push(row);
        }
    }
    for list in items_by_set.values_mut() {
        list.sort_by_key(|r| r.field("ID").and_then(Value::as_i64).unwrap_or(0));
    }

    // Collect RelicSetConfig ordered deterministically by SetID.
    let mut sets_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in repo.rows("RelicSetConfig") {
        if let Some(sid) = row.field("SetID").and_then(Value::as_i64) {
            sets_by_id.insert(sid, row);
        }
    }

    let mut docs = Vec::with_capacity(sets_by_id.len() + 1);
    let mut used_slot_types: HashSet<i64> = HashSet::new();

    for (set_id, set_row) in sets_by_id {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = repo.baked_path("RelicSetConfig") {
            source_files.insert(p.to_owned());
        }

        let title = ctx.resolve_title_field(set_row, "SetName", &mut doc_hashes);

        let is_planar = set_row
            .field("IsPlanarSuit")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let subcategory = if is_planar {
            "planar_ornament"
        } else {
            "cavern_relic"
        };

        let mut sections: Vec<String> = Vec::new();

        // 1. Set Bonuses (2pc / 4pc using authentic TextMap labels if present)
        if let Some(skills) = skills_by_set.get(&set_id)
            && !skills.is_empty()
        {
            if let Some(p) = repo.baked_path("RelicSetSkillConfig") {
                source_files.insert(p.to_owned());
            }
            let mut bonus_blocks: Vec<String> = Vec::new();
            for ssk in skills {
                let req = ssk.field("RequireNum").and_then(Value::as_i64).unwrap_or(0);
                let params = ctx.extract_fixpoints(ssk, "AbilityParamList");
                let spec = ParamSpec::Single(&params);
                let desc = ctx
                    .resolve_field_with_params(ssk, "SkillDesc", &spec, &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                if desc.is_empty() {
                    continue;
                }
                let req_label = match req {
                    2 => ctx.resolve_hash(TEXTMAP_RELIC_2PC_HASH, &mut doc_hashes),
                    4 => ctx.resolve_hash(TEXTMAP_RELIC_4PC_HASH, &mut doc_hashes),
                    _ => None,
                }
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());

                if let Some(lbl) = req_label {
                    bonus_blocks.push(format!("## {lbl}\n{desc}"));
                } else {
                    bonus_blocks.push(desc);
                }
            }
            if !bonus_blocks.is_empty() {
                sections.push(bonus_blocks.join("\n\n"));
            }
        }

        // 2. Pieces & Lore from RelicDataInfo + RelicBaseType slot names
        let mut piece_names: Vec<String> = Vec::new();
        let mut seen_descs: HashSet<String> = HashSet::new();
        if let Some(pieces) = pieces_by_set.get(&set_id)
            && !pieces.is_empty()
        {
            if let Some(p) = repo.baked_path("RelicDataInfo") {
                source_files.insert(p.to_owned());
            }
            let mut piece_blocks: Vec<String> = Vec::new();
            for pc in pieces {
                let pname = ctx
                    .resolve_field(pc, "RelicName", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let pdesc = ctx
                    .resolve_field(pc, "ItemBGDesc", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let stitle = ctx
                    .resolve_field(pc, "BGStoryTitle", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let scontent = ctx
                    .resolve_field(pc, "BGStoryContent", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();

                let slot_ty = pc.field("Type").and_then(Value::as_i64).unwrap_or(0);
                let slot_txt = slot_by_type
                    .get(&slot_ty)
                    .copied()
                    .and_then(|srow| {
                        used_slot_types.insert(slot_ty);
                        if let Some(p) = repo.baked_path("RelicBaseType") {
                            source_files.insert(p.to_owned());
                        }
                        ctx.resolve_field(srow, "BaseTypeText", &mut doc_hashes)
                    })
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();

                if !pname.is_empty() {
                    piece_names.push(pname.clone());
                }
                if !pdesc.is_empty() {
                    seen_descs.insert(pdesc.clone());
                }
                if !scontent.is_empty() {
                    seen_descs.insert(scontent.clone());
                }

                let mut block = String::new();
                if !pname.is_empty() {
                    let _ = writeln!(block, "## {pname}");
                }
                if !slot_txt.is_empty() {
                    let _ = writeln!(block, "{slot_txt}");
                }
                if !pdesc.is_empty() {
                    if !block.is_empty() {
                        block.push('\n');
                    }
                    let _ = writeln!(block, "{pdesc}");
                }
                if !stitle.is_empty() && stitle != pname {
                    if !block.is_empty() {
                        block.push('\n');
                    }
                    let _ = writeln!(block, "### {stitle}");
                }
                if !scontent.is_empty() {
                    if !block.is_empty() && !block.ends_with("\n\n") && stitle.is_empty() {
                        block.push('\n');
                    }
                    let _ = writeln!(block, "{scontent}");
                }
                let trimmed = block.trim();
                if !trimmed.is_empty() {
                    piece_blocks.push(trimmed.to_owned());
                }
            }
            if !piece_blocks.is_empty() {
                sections.push(piece_blocks.join("\n\n"));
            }
        }

        // 3. Join ItemConfigRelic rows (ID -> RelicConfig.ID -> SetID) to cover item names/descs.
        if let Some(items) = items_by_set.get(&set_id)
            && !items.is_empty()
        {
            if let Some(p) = repo.baked_path("RelicConfig") {
                source_files.insert(p.to_owned());
            }
            if let Some(p) = repo.baked_path("ItemConfigRelic") {
                source_files.insert(p.to_owned());
            }
            let mut extra_item_blocks: Vec<String> = Vec::new();
            let mut seen_extra: HashSet<String> = HashSet::new();
            for item in items {
                let iname = ctx
                    .resolve_field(item, "ItemName", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let idesc = ctx
                    .resolve_field(item, "ItemDesc", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let ibg = ctx
                    .resolve_field(item, "ItemBGDesc", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();

                let mut item_lines = Vec::new();
                if !idesc.is_empty()
                    && !seen_descs.contains(&idesc)
                    && seen_extra.insert(idesc.clone())
                {
                    item_lines.push(idesc);
                }
                if !ibg.is_empty() && !seen_descs.contains(&ibg) && seen_extra.insert(ibg.clone()) {
                    item_lines.push(ibg);
                }
                if !item_lines.is_empty() {
                    if iname.is_empty() {
                        extra_item_blocks.push(item_lines.join("\n"));
                    } else {
                        extra_item_blocks.push(format!("### {iname}\n{}", item_lines.join("\n")));
                    }
                }
            }
            if !extra_item_blocks.is_empty() {
                sections.push(extra_item_blocks.join("\n\n"));
            }
        }

        let body = sections.join("\n\n---\n\n");
        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let rel_path = format!("relics/{set_id}");
        let doc = Document::new(rel_path, Category::Relics, subcategory, title, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "set_id": set_id }))
            .with_details(json!({
                "set_id": set_id,
                "is_planar_ornament": is_planar,
                "piece_count": piece_names.len(),
                "piece_names": piece_names,
            }));
        docs.push(doc);
    }

    // Forward-compat safety net for RelicMainAffixConfig / RelicSubAffixConfig / unconsumed
    // RelicBaseType / unlinked ItemConfigRelic / any other Relic* tables if they hold text.
    if let Some(affix_doc) = extract_affixes_and_misc(
        ctx,
        &claimed,
        &slot_by_type,
        &used_slot_types,
        &unlinked_relic_items,
    ) {
        docs.push(affix_doc);
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

/// Claims all `Relic*` and `ItemConfigRelic*` `ExcelOutput` tables.
fn claim_relic_tables(ctx: &LangContext<'_>) -> Vec<String> {
    let mut claimed = Vec::new();
    for stem in ctx.repo().all_tables_sorted() {
        if is_relic_table(stem) {
            ctx.claim_table(stem);
            claimed.push(stem.clone());
        }
    }
    for core in [
        "RelicSetConfig",
        "RelicSetSkillConfig",
        "RelicDataInfo",
        "RelicConfig",
        "RelicBaseType",
        "RelicMainAffixConfig",
        "RelicSubAffixConfig",
        "ItemConfigRelic",
    ] {
        ctx.claim_table(core);
    }
    claimed
}

fn is_relic_table(stem: &str) -> bool {
    stem.starts_with("Relic") || stem.starts_with("ItemConfigRelic")
}

fn extract_affixes_and_misc(
    ctx: &LangContext<'_>,
    claimed: &[String],
    slot_by_type: &BTreeMap<i64, &Value>,
    used_slot_types: &HashSet<i64>,
    unlinked_relic_items: &[&Value],
) -> Option<Document> {
    let repo = ctx.repo();
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut seen_blocks: HashSet<String> = HashSet::new();
    let mut entry_count = 0usize;

    // 1. Any RelicBaseType rows not already consumed by a RelicSetConfig
    let mut slot_used = false;
    for (&ty, &row) in slot_by_type {
        if used_slot_types.contains(&ty) {
            continue;
        }
        if let Some(txt) = ctx.resolve_field(row, "BaseTypeText", &mut doc_hashes) {
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                slot_used = true;
                if seen_blocks.insert(trimmed.to_owned()) {
                    blocks.push(trimmed.to_owned());
                    entry_count += 1;
                }
            }
        }
    }
    if slot_used && let Some(p) = repo.baked_path("RelicBaseType") {
        source_files.insert(p.to_owned());
    }

    // 2. RelicMainAffixConfig, RelicSubAffixConfig, and any other Relic* tables if they hold text
    let handled: HashSet<&str> = [
        "RelicSetConfig",
        "RelicSetSkillConfig",
        "RelicDataInfo",
        "RelicConfig",
        "RelicBaseType",
        "ItemConfigRelic",
    ]
    .into_iter()
    .collect();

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

    // 3. Any unlinked ItemConfigRelic rows (e.g. if RelicConfig didn't contain their ID)
    let mut item_used = false;
    for row in unlinked_relic_items {
        let vals = dedup_clean_texts(ctx.extract_all_value_texts_pure(row, &mut doc_hashes));
        if !vals.is_empty() {
            item_used = true;
            let joined = vals.join("\n");
            if seen_blocks.insert(joined.clone()) {
                blocks.push(joined);
                entry_count += 1;
            }
        }
    }
    if item_used && let Some(p) = repo.baked_path("ItemConfigRelic") {
        source_files.insert(p.to_owned());
    }

    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let title = ctx
        .lookup_atlas_name(ATLAS_RELICS_ID, &mut doc_hashes)
        .unwrap_or_default();
    let body = blocks.join("\n\n");
    Some(
        Document::new("relics/affixes", Category::Relics, "affixes", title, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({}))
            .with_details(json!({
                "set_id": null,
                "is_planar_ornament": false,
                "piece_count": entry_count,
                "piece_names": [],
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
    fn relic_table_classifier_excludes_event_activity_tables() {
        assert!(is_relic_table("RelicSetConfig"));
        assert!(is_relic_table("RelicSetSkillConfig"));
        assert!(is_relic_table("RelicDataInfo"));
        assert!(is_relic_table("ItemConfigRelic"));
        assert!(!is_relic_table("ActivityRelicBoxQuestTab"));
    }
}
