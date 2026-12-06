//! Category 12: `enemies/` — Per-enemy files (`standard/{template_id}`, `unique/{template_id}`),
//! enemy guides, combat statuses/buffs by family, and official endgame challenge modes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use hsr_text::ParamSpec;
use serde_json::json;

use crate::context::{LangContext, extract_fixpoints_from_value, value_to_text_hash64};
use crate::error::ExtractError;
use crate::model::{Category, Document};

const STATUS_SHARD_SIZE: usize = 500;
const STAGE_SHARD_SIZE: usize = 1_000;

/// Extracts all structured documents for `enemies/`.
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let all_claimed = claim_enemy_tables(ctx);

    let mut skill_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in ctx.repo().rows("MonsterSkillConfig") {
        if let Some(id) = first_i64(row, &["SkillID", "ID"]) {
            skill_by_id.insert(id, row);
        }
    }

    let mut used_skill_ids: HashSet<i64> = HashSet::new();
    let mut docs: Vec<Document> = Vec::new();
    let mut already_emitted: HashSet<String> = HashSet::new();

    // 1. Standard enemies — 1 file per MonsterTemplateConfig (`enemies/standard/{template_id}`)
    let (standard_docs, std_consumed) =
        extract_standard_enemies(ctx, &skill_by_id, &mut used_skill_ids);
    docs.extend(standard_docs);
    already_emitted.extend(std_consumed);

    // 2. Unique bosses — 1 file per MonsterTemplateUniqueConfig (`enemies/unique/{template_id}`)
    let (unique_docs, uniq_consumed) =
        extract_unique_enemies(ctx, &skill_by_id, &mut used_skill_ids);
    docs.extend(unique_docs);
    already_emitted.extend(uniq_consumed);

    // 3. Any unreferenced MonsterSkillConfig rows -> `enemies/unlinked_skills`
    already_emitted.insert("MonsterSkillConfig".to_owned());
    let unreferenced_skills: Vec<(i64, &Value)> = {
        let mut v: Vec<(i64, &Value)> = skill_by_id
            .iter()
            .filter(|(id, _)| !used_skill_ids.contains(id))
            .map(|(&id, &row)| (id, row))
            .collect();
        v.sort_by_key(|(id, _)| *id);
        v
    };
    if let Some(doc) = build_unlinked_skills_doc(ctx, &unreferenced_skills) {
        docs.push(doc);
    }

    // 4. Extra Monster* guide/research tables (`MonsterDifficultyGuide`, `MonsterGuideTag`, etc.)
    let mut guide_tables: Vec<&str> = Vec::new();
    for stem in &all_claimed {
        if already_emitted.contains(stem) {
            continue;
        }
        if stem.starts_with("Monster")
            && stem != "MonsterStatusConfig"
            && !stem.starts_with("MonsterDrop")
        {
            guide_tables.push(stem.as_str());
            already_emitted.insert(stem.clone());
        }
    }
    docs.extend(extract_monster_guides(ctx, &guide_tables));

    // 5. Partition remaining claimed tables into endgame modes vs combat status/buff families
    let mut endgame_tables: Vec<&str> = Vec::new();
    let mut status_tables: Vec<&str> = Vec::new();
    for stem in &all_claimed {
        if already_emitted.contains(stem) {
            continue;
        }
        if is_endgame_table(stem) {
            endgame_tables.push(stem.as_str());
        } else {
            status_tables.push(stem.as_str());
        }
    }

    docs.extend(extract_endgame_modes(ctx, &endgame_tables));
    docs.extend(extract_status_families(ctx, &status_tables));

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

fn claim_enemy_tables(ctx: &LangContext<'_>) -> Vec<String> {
    let mut matched = Vec::new();
    for stem in ctx.repo().all_tables_sorted() {
        if ctx.is_table_claimed(stem) {
            continue;
        }
        if is_enemy_owned_table(stem) {
            ctx.claim_table(stem);
            matched.push(stem.clone());
        }
    }
    matched
}

fn is_enemy_owned_table(stem: &str) -> bool {
    stem.starts_with("Monster")
        || stem.starts_with("Challenge")
        || stem.starts_with("Peak")
        || stem.starts_with("Stage")
        || stem.starts_with("ExtraEffect")
        || stem.starts_with("Status")
        || stem.starts_with("BattleEvent")
        || stem.starts_with("BattleCondition")
        || stem.starts_with("Abyss")
        || stem.starts_with("Boss")
        || stem == "MazeBuff"
        || stem == "EvoBdSCMazeBuff"
        || stem == "TreasureDungeonBuff"
        || stem == "RaidConfig"
        || stem == "RaidConfigLD"
        || stem == "RaidLimitCondition"
        || stem == "RaidPerformance"
        || stem == "RaidTypeConfig"
        || stem.starts_with("RaidTarget")
        || stem.starts_with("RaidMonster")
}

fn is_endgame_table(stem: &str) -> bool {
    stem.starts_with("Challenge")
        || stem.starts_with("Peak")
        || stem.starts_with("Raid")
        || stem.starts_with("Stage")
        || stem.starts_with("Abyss")
        || stem.starts_with("Boss")
}

// ---------------------------------------------------------------------------
// 1. Standard Enemies (1 file per MonsterTemplateConfig)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_standard_enemies(
    ctx: &LangContext<'_>,
    skill_by_id: &HashMap<i64, &Value>,
    used_skill_ids: &mut HashSet<i64>,
) -> (Vec<Document>, HashSet<String>) {
    let mut consumed = HashSet::new();
    for core in ["MonsterCamp", "MonsterTemplateConfig", "MonsterConfig"] {
        if ctx.repo().table(core).is_some() {
            consumed.insert(core.to_owned());
        }
    }

    let mut camps: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("MonsterCamp") {
        if let Some(id) = first_i64(row, &["ID", "MonsterCampID", "CampID"]) {
            camps.insert(id, row);
        }
    }

    let mut templates: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("MonsterTemplateConfig") {
        if let Some(tid) = first_i64(row, &["MonsterTemplateID", "ID"]) {
            templates.insert(tid, row);
        }
    }

    let mut configs_by_template: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    let mut orphan_configs: Vec<&Value> = Vec::new();
    for row in ctx.repo().rows("MonsterConfig") {
        if let Some(tid) = first_i64(row, &["MonsterTemplateID"])
            && templates.contains_key(&tid)
        {
            configs_by_template.entry(tid).or_default().push(row);
        } else {
            orphan_configs.push(row);
        }
    }
    for list in configs_by_template.values_mut() {
        list.sort_by_key(|r| first_i64(r, &["MonsterID", "ID"]).unwrap_or(0));
    }

    let mut docs = Vec::new();
    for (&tid, &trow) in &templates {
        let camp_id =
            first_i64(trow, &["MonsterCampID", "CampID"]).filter(|cid| camps.contains_key(cid));
        let camp_row = camp_id.and_then(|cid| camps.get(&cid).copied());
        let variants = configs_by_template.get(&tid).map_or(&[][..], Vec::as_slice);

        if let Some(doc) = build_single_enemy_doc(
            ctx,
            tid,
            trow,
            variants,
            camp_id,
            camp_row,
            false,
            skill_by_id,
            used_skill_ids,
        ) {
            docs.push(doc);
        }
    }

    // Emit any orphan MonsterConfig rows cleanly per monster ID
    orphan_configs.sort_by_key(|r| first_i64(r, &["MonsterID", "ID"]).unwrap_or(0));
    let mut seen_orphan_ids = HashSet::new();
    for vrow in orphan_configs {
        let Some(mid) = first_i64(vrow, &["MonsterID", "ID"]) else {
            continue;
        };
        if !seen_orphan_ids.insert(mid) {
            continue;
        }
        if let Some(doc) =
            build_orphan_enemy_doc(ctx, mid, vrow, false, skill_by_id, used_skill_ids)
        {
            docs.push(doc);
        }
    }

    (docs, consumed)
}

// ---------------------------------------------------------------------------
// 2. Unique Bosses (1 file per MonsterTemplateUniqueConfig)
// ---------------------------------------------------------------------------

fn extract_unique_enemies(
    ctx: &LangContext<'_>,
    skill_by_id: &HashMap<i64, &Value>,
    used_skill_ids: &mut HashSet<i64>,
) -> (Vec<Document>, HashSet<String>) {
    let mut consumed = HashSet::new();
    for stem in ["MonsterUniqueConfig", "MonsterTemplateUniqueConfig"] {
        if ctx.repo().table(stem).is_some() {
            consumed.insert(stem.to_owned());
        }
    }

    let mut camps: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("MonsterCamp") {
        if let Some(id) = first_i64(row, &["ID", "MonsterCampID", "CampID"]) {
            camps.insert(id, row);
        }
    }

    let mut templates: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("MonsterTemplateUniqueConfig") {
        if let Some(tid) = first_i64(row, &["MonsterTemplateID", "ID"]) {
            templates.insert(tid, row);
        }
    }

    let mut uniques_by_template: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    let mut orphan_uniques: Vec<&Value> = Vec::new();
    for row in ctx.repo().rows("MonsterUniqueConfig") {
        if let Some(tid) = first_i64(row, &["MonsterTemplateID"])
            && templates.contains_key(&tid)
        {
            uniques_by_template.entry(tid).or_default().push(row);
        } else {
            orphan_uniques.push(row);
        }
    }
    for list in uniques_by_template.values_mut() {
        list.sort_by_key(|r| first_i64(r, &["MonsterID", "ID"]).unwrap_or(0));
    }

    let mut docs = Vec::new();
    for (&tid, &trow) in &templates {
        let camp_id =
            first_i64(trow, &["MonsterCampID", "CampID"]).filter(|cid| camps.contains_key(cid));
        let camp_row = camp_id.and_then(|cid| camps.get(&cid).copied());
        let variants = uniques_by_template.get(&tid).map_or(&[][..], Vec::as_slice);

        if let Some(doc) = build_single_enemy_doc(
            ctx,
            tid,
            trow,
            variants,
            camp_id,
            camp_row,
            true,
            skill_by_id,
            used_skill_ids,
        ) {
            docs.push(doc);
        }
    }

    orphan_uniques.sort_by_key(|r| first_i64(r, &["MonsterID", "ID"]).unwrap_or(0));
    let mut seen_orphan_ids = HashSet::new();
    for vrow in orphan_uniques {
        let Some(mid) = first_i64(vrow, &["MonsterID", "ID"]) else {
            continue;
        };
        if !seen_orphan_ids.insert(mid) {
            continue;
        }
        if let Some(doc) = build_orphan_enemy_doc(ctx, mid, vrow, true, skill_by_id, used_skill_ids)
        {
            docs.push(doc);
        }
    }

    (docs, consumed)
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn build_single_enemy_doc(
    ctx: &LangContext<'_>,
    tid: i64,
    trow: &Value,
    variants: &[&Value],
    camp_id: Option<i64>,
    camp_row: Option<&Value>,
    is_unique: bool,
    skill_by_id: &HashMap<i64, &Value>,
    used_skill_ids: &mut HashSet<i64>,
) -> Option<Document> {
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();

    let camp_name = camp_row.and_then(|crow| {
        if let Some(p) = ctx.repo().baked_path("MonsterCamp") {
            source_files.insert(p.to_owned());
        }
        let n = resolve_first_text(ctx, crow, &["Name", "CampName", "Title"], &mut doc_hashes);
        let _ = ctx.extract_all_value_texts_pure(crow, &mut doc_hashes);
        n
    });

    let t_name = resolve_first_text(
        ctx,
        trow,
        &["MonsterName", "Name", "Title"],
        &mut doc_hashes,
    )
    .unwrap_or_default();
    let t_intro = resolve_first_text(
        ctx,
        trow,
        &["MonsterIntroduction", "Introduction", "Desc"],
        &mut doc_hashes,
    )
    .unwrap_or_default();

    let mut descriptions: Vec<String> = Vec::new();
    let mut seen_descs: HashSet<String> = HashSet::new();
    if !t_intro.is_empty() && seen_descs.insert(t_intro.clone()) {
        descriptions.push(t_intro.clone());
    }

    for (field, text) in ctx.extract_all_value_texts(trow, &mut doc_hashes) {
        if !is_title_field(&field) && text != t_name && seen_descs.insert(text.clone()) {
            descriptions.push(text);
        }
    }

    let mut variant_names: Vec<String> = Vec::new();
    let mut monster_ids: Vec<i64> = Vec::new();
    let mut skill_ids: BTreeSet<i64> = BTreeSet::new();
    collect_skill_ids(trow, &mut skill_ids);

    let mut used_variant_table = false;
    for &vrow in variants {
        used_variant_table = true;
        if let Some(mid) = first_i64(vrow, &["MonsterID", "ID"]) {
            monster_ids.push(mid);
        }
        if let Some(vn) = resolve_first_text(ctx, vrow, &["MonsterName", "Name"], &mut doc_hashes)
            && vn != t_name
            && !variant_names.contains(&vn)
        {
            variant_names.push(vn);
        }
        if let Some(vi) = resolve_first_text(
            ctx,
            vrow,
            &["MonsterIntroduction", "Introduction", "Desc"],
            &mut doc_hashes,
        ) && seen_descs.insert(vi.clone())
        {
            descriptions.push(vi);
        }
        for (field, text) in ctx.extract_all_value_texts(vrow, &mut doc_hashes) {
            if is_title_field(&field) {
                if text != t_name && !variant_names.contains(&text) {
                    variant_names.push(text);
                }
            } else if text != t_name
                && !variant_names.contains(&text)
                && seen_descs.insert(text.clone())
            {
                descriptions.push(text);
            }
        }
        collect_skill_ids(vrow, &mut skill_ids);
    }

    let mut skill_blocks: Vec<String> = Vec::new();
    let mut seen_skills: HashSet<String> = HashSet::new();
    let mut used_skill_table = false;
    for sid in skill_ids {
        if let Some(srow) = skill_by_id.get(&sid) {
            used_skill_ids.insert(sid);
            if let Some(block) = render_monster_skill_block(ctx, srow, &mut doc_hashes) {
                used_skill_table = true;
                if seen_skills.insert(block.clone()) {
                    skill_blocks.push(block);
                }
            }
        }
    }

    let title = if !t_name.is_empty() {
        t_name
    } else if let Some(first_vn) = variant_names.first() {
        first_vn.clone()
    } else {
        String::new()
    };

    if title.is_empty() && descriptions.is_empty() && skill_blocks.is_empty() {
        return None;
    }

    let mut body = String::new();
    for (idx, desc) in descriptions.iter().enumerate() {
        if idx > 0 {
            let _ = writeln!(body);
        }
        let _ = writeln!(body, "{desc}");
    }
    if !skill_blocks.is_empty() {
        if !body.is_empty() {
            let _ = writeln!(body);
            let _ = writeln!(body, "---");
            let _ = writeln!(body);
        }
        for (idx, block) in skill_blocks.iter().enumerate() {
            if idx > 0 {
                let _ = writeln!(body);
            }
            body.push_str(block);
        }
    }
    // If an enemy has only a name (and optional variant names) with zero intro/skills,
    // emit the name(s) so the file is non-empty and TextMap hashes stay covered.
    if body.trim().is_empty() {
        if !title.is_empty() {
            let _ = writeln!(body, "{title}");
        }
        for vn in &variant_names {
            if vn != &title {
                let _ = writeln!(body, "{vn}");
            }
        }
    }

    if body.trim().is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let tpl_table = if is_unique {
        "MonsterTemplateUniqueConfig"
    } else {
        "MonsterTemplateConfig"
    };
    let cfg_table = if is_unique {
        "MonsterUniqueConfig"
    } else {
        "MonsterConfig"
    };
    if let Some(p) = ctx.repo().baked_path(tpl_table) {
        source_files.insert(p.to_owned());
    }
    if used_variant_table && let Some(p) = ctx.repo().baked_path(cfg_table) {
        source_files.insert(p.to_owned());
    }
    if used_skill_table && let Some(p) = ctx.repo().baked_path("MonsterSkillConfig") {
        source_files.insert(p.to_owned());
    }

    let sub = if is_unique { "unique" } else { "standard" };
    let rel_path = format!("enemies/{sub}/{tid}");
    let filtered_variants: Vec<&str> = variant_names
        .iter()
        .map(String::as_str)
        .filter(|&n| n != title)
        .collect();

    Some(
        Document::new(rel_path, Category::Enemies, sub, title, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "monster_template_id": tid }))
            .with_details(json!({
                "camp_id": camp_id,
                "camp_name": camp_name,
                "is_unique_boss": is_unique,
                "variant_names": filtered_variants,
                "monster_ids": monster_ids,
                "skill_count": skill_blocks.len(),
            })),
    )
}

fn build_orphan_enemy_doc(
    ctx: &LangContext<'_>,
    mid: i64,
    vrow: &Value,
    is_unique: bool,
    skill_by_id: &HashMap<i64, &Value>,
    used_skill_ids: &mut HashSet<i64>,
) -> Option<Document> {
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();

    let name = resolve_first_text(ctx, vrow, &["MonsterName", "Name"], &mut doc_hashes)
        .unwrap_or_default();
    let mut descriptions = Vec::new();
    let mut seen = HashSet::new();
    for (field, text) in ctx.extract_all_value_texts(vrow, &mut doc_hashes) {
        if !is_title_field(&field) && text != name && seen.insert(text.clone()) {
            descriptions.push(text);
        }
    }

    let mut skill_ids = BTreeSet::new();
    collect_skill_ids(vrow, &mut skill_ids);
    let mut skill_blocks = Vec::new();
    let mut seen_skills = HashSet::new();
    let mut used_skill_table = false;
    for sid in skill_ids {
        if let Some(srow) = skill_by_id.get(&sid) {
            used_skill_ids.insert(sid);
            if let Some(block) = render_monster_skill_block(ctx, srow, &mut doc_hashes) {
                used_skill_table = true;
                if seen_skills.insert(block.clone()) {
                    skill_blocks.push(block);
                }
            }
        }
    }

    let mut body = String::new();
    for (idx, desc) in descriptions.iter().enumerate() {
        if idx > 0 {
            let _ = writeln!(body);
        }
        let _ = writeln!(body, "{desc}");
    }
    if !skill_blocks.is_empty() {
        if !body.is_empty() {
            let _ = writeln!(body);
            let _ = writeln!(body, "---");
            let _ = writeln!(body);
        }
        for (idx, block) in skill_blocks.iter().enumerate() {
            if idx > 0 {
                let _ = writeln!(body);
            }
            body.push_str(block);
        }
    }
    if body.trim().is_empty() && !name.is_empty() {
        let _ = writeln!(body, "{name}");
    }

    if body.trim().is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let cfg_table = if is_unique {
        "MonsterUniqueConfig"
    } else {
        "MonsterConfig"
    };
    if let Some(p) = ctx.repo().baked_path(cfg_table) {
        source_files.insert(p.to_owned());
    }
    if used_skill_table && let Some(p) = ctx.repo().baked_path("MonsterSkillConfig") {
        source_files.insert(p.to_owned());
    }

    let sub = if is_unique { "unique" } else { "standard" };
    Some(
        Document::new(
            format!("enemies/{sub}/m_{mid}"),
            Category::Enemies,
            sub,
            name,
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "monster_id": mid }))
        .with_details(json!({
            "camp_id": serde_json::Value::Null,
            "camp_name": serde_json::Value::Null,
            "is_unique_boss": is_unique,
            "variant_names": [],
            "monster_ids": [mid],
            "skill_count": skill_blocks.len(),
        })),
    )
}

fn build_unlinked_skills_doc(
    ctx: &LangContext<'_>,
    unreferenced: &[(i64, &Value)],
) -> Option<Document> {
    if unreferenced.is_empty() {
        return None;
    }
    let mut doc_hashes = BTreeSet::new();
    let mut blocks = Vec::new();
    let mut seen = HashSet::new();
    for &(_, srow) in unreferenced {
        if let Some(block) = render_monster_skill_block(ctx, srow, &mut doc_hashes)
            && seen.insert(block.clone())
        {
            blocks.push(block);
        }
    }
    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let mut body = String::new();
    for (idx, block) in blocks.iter().enumerate() {
        if idx > 0 {
            let _ = writeln!(body);
        }
        body.push_str(block);
    }

    let mut doc = Document::new(
        "enemies/unlinked_skills",
        Category::Enemies,
        "unlinked_skills",
        "",
        body,
    )
    .with_referenced_hash64(doc_hashes)
    .with_primary_ids(json!({ "subsystem": "unlinked_skills" }))
    .with_details(json!({
        "entry_count": blocks.len(),
    }));
    if let Some(p) = ctx.repo().baked_path("MonsterSkillConfig") {
        doc.add_source_file(p);
    }
    Some(doc)
}

fn render_monster_skill_block(
    ctx: &LangContext<'_>,
    row: &Value,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let f64_params = ctx.find_sibling_numeric_params(row);
    let name = resolve_first_text(ctx, row, &["SkillName", "Name"], doc_hashes).unwrap_or_default();
    let type_desc = resolve_first_text(ctx, row, &["SkillTypeDesc", "TypeDesc"], doc_hashes)
        .unwrap_or_default();
    let tag = resolve_first_text(ctx, row, &["SkillTag"], doc_hashes).unwrap_or_default();
    let desc = resolve_with_f64_params(
        ctx,
        row,
        &["SkillDesc", "SPHitBase", "Desc"],
        &f64_params,
        doc_hashes,
    )
    .unwrap_or_default();

    let mut tags = Vec::new();
    if !type_desc.is_empty() {
        tags.push(type_desc.clone());
    }
    if !tag.is_empty() && !tags.contains(&tag) {
        tags.push(tag.clone());
    }

    let mut extras = Vec::new();
    for text in ctx.extract_all_value_texts_pure(row, doc_hashes) {
        if text != name
            && text != type_desc
            && text != tag
            && text != desc
            && !extras.contains(&text)
        {
            extras.push(text);
        }
    }

    if name.is_empty() && desc.is_empty() && extras.is_empty() {
        return None;
    }

    let mut out = String::new();
    if !name.is_empty() {
        let _ = writeln!(out, "## {name}");
    }
    if !tags.is_empty() {
        let _ = writeln!(out, "{}", tags.join(" / "));
    }
    if !desc.is_empty() {
        let _ = writeln!(out, "{desc}");
    }
    for ex in extras {
        let _ = writeln!(out, "{ex}");
    }
    Some(out)
}

fn collect_skill_ids(row: &Value, out: &mut BTreeSet<i64>) {
    for field in ["SkillList", "MonsterSkillList"] {
        if let Some(list) = row.field(field).and_then(Value::as_list) {
            for item in list {
                if let Some(id) = item.as_i64()
                    && id > 0
                {
                    out.insert(id);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Extra Monster* Guide / Research Tables
// ---------------------------------------------------------------------------

fn extract_monster_guides(ctx: &LangContext<'_>, tables: &[&str]) -> Vec<Document> {
    let mut docs = Vec::new();
    for &stem in tables {
        let slug = sanitize_slug(stem.strip_prefix("Monster").unwrap_or(stem));
        if let Some(doc) = build_pure_table_doc(
            ctx,
            &format!("enemies/guides/{slug}"),
            "guides",
            "",
            &[stem],
            json!({ "guide_group": slug }),
            true,
        ) {
            docs.push(doc);
        }
    }
    docs
}

// ---------------------------------------------------------------------------
// 5. Endgame Challenges Split by Official Mode (`enemies/endgame/{mode}`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_endgame_modes(ctx: &LangContext<'_>, tables: &[&str]) -> Vec<Document> {
    let mut by_mode: BTreeMap<&'static str, Vec<&str>> = BTreeMap::new();
    for &stem in tables {
        let mode = classify_endgame_mode(stem);
        by_mode.entry(mode).or_default().push(stem);
    }

    let mut docs = Vec::new();
    for (mode, mode_tables) in by_mode {
        if mode == "stages" {
            docs.extend(build_sharded_dedup_docs(
                ctx,
                "enemies/endgame/stages",
                "endgame",
                "",
                &mode_tables,
                STAGE_SHARD_SIZE,
            ));
            continue;
        }

        let mut title_hashes = BTreeSet::new();
        let official_title = resolve_endgame_mode_title(ctx, mode, &mut title_hashes);

        let mut doc_hashes = title_hashes;
        let mut source_files = BTreeSet::new();
        let mut used_tables = BTreeSet::new();
        let mut blocks: Vec<String> = Vec::new();
        let mut seen_blocks: HashSet<String> = HashSet::new();

        for &stem in &mode_tables {
            collect_pure_table_blocks(
                ctx,
                stem,
                &mut blocks,
                &mut seen_blocks,
                &mut doc_hashes,
                &mut source_files,
                &mut used_tables,
                true,
            );
        }

        if blocks.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let body = blocks.join("\n\n");
        let doc = Document::new(
            format!("enemies/endgame/{mode}"),
            Category::Enemies,
            "endgame",
            official_title,
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "endgame_mode": mode }))
        .with_details(json!({
            "endgame_mode": mode,
            "table_names": used_tables.into_iter().collect::<Vec<_>>(),
            "entry_count": blocks.len(),
        }));
        docs.push(doc);
    }

    docs
}

fn classify_endgame_mode(stem: &str) -> &'static str {
    if stem.starts_with("ChallengeStory") {
        "pure_fiction"
    } else if stem.starts_with("ChallengeBoss") {
        "apocalyptic_shadow"
    } else if stem.starts_with("ChallengePeak") || stem.starts_with("Peak") {
        "anomaly_arbitration"
    } else if stem.starts_with("Challenge") {
        "forgotten_hall"
    } else if stem.starts_with("Raid") {
        "raids"
    } else {
        "stages"
    }
}

fn resolve_endgame_mode_title(
    ctx: &LangContext<'_>,
    mode: &str,
    doc_hashes: &mut BTreeSet<u64>,
) -> String {
    match mode {
        "forgotten_hall" => ctx
            .lookup_activity_title(10_061, doc_hashes)
            .or_else(|| {
                ctx.repo()
                    .rows("ChallengeGroupConfig")
                    .first()
                    .and_then(|r| resolve_first_text(ctx, r, &["GroupName", "Name"], doc_hashes))
            })
            .unwrap_or_default(),
        "pure_fiction" => ctx
            .repo()
            .rows("ChallengeStoryTheme")
            .first()
            .and_then(|r| resolve_first_text(ctx, r, &["ThemeName", "Title", "Name"], doc_hashes))
            .or_else(|| {
                ctx.repo()
                    .rows("ChallengeStoryGroupConfig")
                    .first()
                    .and_then(|r| resolve_first_text(ctx, r, &["GroupName", "Name"], doc_hashes))
            })
            .unwrap_or_default(),
        "apocalyptic_shadow" => ctx
            .repo()
            .rows("ChallengeBossGroupConfig")
            .first()
            .and_then(|r| resolve_first_text(ctx, r, &["GroupName", "Name"], doc_hashes))
            .unwrap_or_default(),
        "anomaly_arbitration" => ctx
            .lookup_activity_title(21_001, doc_hashes)
            .or_else(|| {
                ctx.repo()
                    .rows("ChallengePeakGroupConfig")
                    .first()
                    .and_then(|r| resolve_first_text(ctx, r, &["Title", "GroupName"], doc_hashes))
            })
            .unwrap_or_default(),
        "raids" => ctx
            .repo()
            .rows("RaidTypeConfig")
            .first()
            .and_then(|r| resolve_first_text(ctx, r, &["Name", "Title"], doc_hashes))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

// ---------------------------------------------------------------------------
// 6. Combat Statuses & Buffs Split by Family (`enemies/statuses/{group}`)
// ---------------------------------------------------------------------------

fn extract_status_families(ctx: &LangContext<'_>, tables: &[&str]) -> Vec<Document> {
    let mut by_family: BTreeMap<&'static str, Vec<&str>> = BTreeMap::new();
    for &stem in tables {
        let family = if stem.starts_with("ExtraEffect") {
            "extra_effects"
        } else if stem == "MazeBuff" || stem == "EvoBdSCMazeBuff" || stem == "TreasureDungeonBuff" {
            "maze_buffs"
        } else if stem.starts_with("BattleEvent") || stem.starts_with("BattleCondition") {
            "battle_events"
        } else if stem == "MonsterStatusConfig" {
            "monster_statuses"
        } else {
            "status_effects"
        };
        by_family.entry(family).or_default().push(stem);
    }

    let mut docs = Vec::new();
    for (family, fam_tables) in by_family {
        if family == "maze_buffs" {
            docs.extend(extract_maze_buffs_family(ctx, &fam_tables));
        } else if family == "status_effects" || family == "monster_statuses" {
            docs.extend(build_sharded_dedup_docs(
                ctx,
                &format!("enemies/statuses/{family}"),
                "statuses",
                "",
                &fam_tables,
                STATUS_SHARD_SIZE,
            ));
        } else if let Some(doc) = build_pure_table_doc(
            ctx,
            &format!("enemies/statuses/{family}"),
            "statuses",
            "",
            &fam_tables,
            json!({ "status_family": family }),
            true,
        ) {
            docs.push(doc);
        }
    }

    docs
}

#[allow(clippy::too_many_lines)]
fn extract_maze_buffs_family(ctx: &LangContext<'_>, tables: &[&str]) -> Vec<Document> {
    struct Entry {
        block: String,
        hashes: BTreeSet<u64>,
        baked_path: String,
        stem: String,
    }

    let mut entries: Vec<Entry> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();

    for &stem in tables {
        let Some(table) = ctx.repo().table(stem) else {
            continue;
        };
        if table.rows.is_empty() {
            continue;
        }
        let mut by_id: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
        let mut no_id_rows: Vec<&Value> = Vec::new();
        for row in &table.rows {
            if let Some(id) = first_i64(row, &["ID", "BuffID", "MazeBuffID"]) {
                by_id.entry(id).or_default().push(row);
            } else {
                no_id_rows.push(row);
            }
        }

        for mut rows in by_id.into_values() {
            rows.sort_by_key(|r| first_i64(r, &["Lv", "Level"]).unwrap_or(0));
            let mut local_h = BTreeSet::new();
            let Some(block) = render_grouped_maze_buff(ctx, &rows, &mut local_h) else {
                continue;
            };
            if local_h.is_empty() {
                continue;
            }
            if let Some(&idx) = seen.get(&block) {
                entries[idx].hashes.extend(local_h);
            } else {
                seen.insert(block.clone(), entries.len());
                entries.push(Entry {
                    block,
                    hashes: local_h,
                    baked_path: table.baked_path.clone(),
                    stem: stem.to_owned(),
                });
            }
        }
        for row in no_id_rows {
            let mut local_h = BTreeSet::new();
            let Some(block) = render_pure_row(ctx, row, &mut local_h) else {
                continue;
            };
            if local_h.is_empty() {
                continue;
            }
            if let Some(&idx) = seen.get(&block) {
                entries[idx].hashes.extend(local_h);
            } else {
                seen.insert(block.clone(), entries.len());
                entries.push(Entry {
                    block,
                    hashes: local_h,
                    baked_path: table.baked_path.clone(),
                    stem: stem.to_owned(),
                });
            }
        }
    }

    if entries.is_empty() {
        return Vec::new();
    }

    let multi = entries.len() > STATUS_SHARD_SIZE;
    let mut docs = Vec::new();
    for (shard_idx, chunk) in entries.chunks(STATUS_SHARD_SIZE).enumerate() {
        let mut sh_hashes = BTreeSet::new();
        let mut src_files = BTreeSet::new();
        let mut used_tables = BTreeSet::new();
        let mut sh_blocks = Vec::with_capacity(chunk.len());
        for e in chunk {
            sh_hashes.extend(e.hashes.iter().copied());
            src_files.insert(e.baked_path.clone());
            used_tables.insert(e.stem.clone());
            sh_blocks.push(e.block.as_str());
        }
        if sh_hashes.is_empty() {
            continue;
        }
        let rel_path = if multi {
            format!("enemies/statuses/maze_buffs_{shard_idx:02}")
        } else {
            "enemies/statuses/maze_buffs".to_owned()
        };
        docs.push(
            Document::new(
                rel_path,
                Category::Enemies,
                "statuses",
                "",
                sh_blocks.join("\n\n"),
            )
            .with_source_files(src_files)
            .with_referenced_hash64(sh_hashes)
            .with_primary_ids(json!({ "status_family": "maze_buffs", "shard_index": shard_idx }))
            .with_details(json!({
                "status_family": "maze_buffs",
                "shard_index": shard_idx,
                "table_names": used_tables.into_iter().collect::<Vec<_>>(),
                "entry_count": chunk.len(),
            })),
        );
    }

    docs
}

fn render_grouped_maze_buff(
    ctx: &LangContext<'_>,
    rows: &[&Value],
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let first = rows.first()?;
    let name = resolve_first_text(ctx, first, &["BuffName", "Name", "Title"], doc_hashes)
        .unwrap_or_default();

    let desc_field = ["BuffDesc", "BuffSimpleDesc", "BuffDescBattle", "Desc"]
        .into_iter()
        .find(|&f| {
            first
                .field(f)
                .and_then(value_to_text_hash64)
                .is_some_and(|h| ctx.textmap().get(h).is_some())
        });

    let desc = if let Some(df) = desc_field
        && let Some(h64) = first.field(df).and_then(value_to_text_hash64)
    {
        let fp_vecs: Vec<Vec<i64>> = rows
            .iter()
            .filter_map(|r| {
                for pf in ["ParamList", "SimpleParamList", "DescParamList", "Param"] {
                    if let Some(val) = r.field(pf) {
                        let fps = extract_fixpoints_from_value(val);
                        if !fps.is_empty() {
                            return Some(fps);
                        }
                    }
                }
                None
            })
            .collect();
        if fp_vecs.len() > 1 {
            let slices: Vec<&[i64]> = fp_vecs.iter().map(Vec::as_slice).collect();
            ctx.resolve_hash_with_params(h64, &ParamSpec::Multi(&slices), doc_hashes)
                .unwrap_or_default()
        } else if let Some(single) = fp_vecs.first() {
            ctx.resolve_hash_with_params(h64, &ParamSpec::Single(single), doc_hashes)
                .unwrap_or_default()
        } else {
            let f64_p = ctx.find_sibling_numeric_params(first);
            if f64_p.is_empty() {
                ctx.resolve_hash(h64, doc_hashes).unwrap_or_default()
            } else {
                ctx.resolve_hash_with_f64_params(h64, &f64_p, doc_hashes)
                    .unwrap_or_default()
            }
        }
    } else {
        String::new()
    };

    let mut extras = Vec::new();
    for row in rows {
        for (field, text) in ctx.extract_all_value_texts(row, doc_hashes) {
            let leaf = field.rsplit('.').next().unwrap_or(&field);
            if !is_title_field(&field)
                && !matches!(leaf, "BuffDesc" | "BuffSimpleDesc" | "BuffDescBattle")
                && text != name
                && text != desc
                && !extras.contains(&text)
            {
                extras.push(text);
            }
        }
    }

    if name.is_empty() && desc.is_empty() && extras.is_empty() {
        return None;
    }

    let mut out = String::new();
    if !name.is_empty() && (!desc.is_empty() || !extras.is_empty()) {
        let _ = writeln!(out, "## {name}");
    } else if !name.is_empty() {
        let _ = writeln!(out, "{name}");
    }
    if !desc.is_empty() {
        let _ = writeln!(out, "{desc}");
    }
    for ex in extras {
        let _ = writeln!(out, "{ex}");
    }
    Some(out.trim_end().to_owned())
}

// ---------------------------------------------------------------------------
// Shared pure-payload helpers
// ---------------------------------------------------------------------------

fn build_pure_table_doc(
    ctx: &LangContext<'_>,
    rel_path: &str,
    subcategory: &str,
    title: &str,
    tables: &[&str],
    primary_ids: serde_json::Value,
    dedup: bool,
) -> Option<Document> {
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut used_tables = BTreeSet::new();
    let mut blocks = Vec::new();
    let mut seen_blocks = HashSet::new();

    for &stem in tables {
        collect_pure_table_blocks(
            ctx,
            stem,
            &mut blocks,
            &mut seen_blocks,
            &mut doc_hashes,
            &mut source_files,
            &mut used_tables,
            dedup,
        );
    }

    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    Some(
        Document::new(
            rel_path,
            Category::Enemies,
            subcategory,
            title,
            blocks.join("\n\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(primary_ids)
        .with_details(json!({
            "table_names": used_tables.into_iter().collect::<Vec<_>>(),
            "entry_count": blocks.len(),
        })),
    )
}

#[allow(clippy::too_many_lines)]
fn build_sharded_dedup_docs(
    ctx: &LangContext<'_>,
    base_rel_path: &str,
    subcategory: &str,
    title: &str,
    tables: &[&str],
    shard_size: usize,
) -> Vec<Document> {
    struct Entry {
        block: String,
        hashes: BTreeSet<u64>,
        baked_path: String,
        stem: String,
    }

    let mut entries: Vec<Entry> = Vec::new();
    let mut seen_blocks: HashMap<String, usize> = HashMap::new();

    for &stem in tables {
        let Some(table) = ctx.repo().table(stem) else {
            continue;
        };
        if table.rows.is_empty() {
            continue;
        }
        let mut sorted: Vec<(Option<i64>, usize, &Value)> = table
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (extract_primary_i64(r), i, r))
            .collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        for (_, _, row) in sorted {
            let mut local_hashes = BTreeSet::new();
            let Some(block) = render_pure_row(ctx, row, &mut local_hashes) else {
                continue;
            };
            if local_hashes.is_empty() {
                continue;
            }
            if let Some(&existing_idx) = seen_blocks.get(&block) {
                // Still absorb hashes from duplicate rows so 100% coverage is maintained!
                entries[existing_idx].hashes.extend(local_hashes);
            } else {
                seen_blocks.insert(block.clone(), entries.len());
                entries.push(Entry {
                    block,
                    hashes: local_hashes,
                    baked_path: table.baked_path.clone(),
                    stem: stem.to_owned(),
                });
            }
        }
    }

    if entries.is_empty() {
        return Vec::new();
    }

    if entries.len() <= shard_size {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut used_tables = BTreeSet::new();
        let mut blocks = Vec::with_capacity(entries.len());
        for e in entries {
            doc_hashes.extend(e.hashes);
            source_files.insert(e.baked_path);
            used_tables.insert(e.stem);
            blocks.push(e.block);
        }
        return vec![
            Document::new(
                base_rel_path,
                Category::Enemies,
                subcategory,
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "group": base_rel_path }))
            .with_details(json!({
                "table_names": used_tables.into_iter().collect::<Vec<_>>(),
                "entry_count": blocks.len(),
            })),
        ];
    }

    let mut docs = Vec::new();
    for (shard_idx, chunk) in entries.chunks(shard_size).enumerate() {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut used_tables = BTreeSet::new();
        let mut blocks = Vec::with_capacity(chunk.len());
        for e in chunk {
            doc_hashes.extend(e.hashes.iter().copied());
            source_files.insert(e.baked_path.clone());
            used_tables.insert(e.stem.clone());
            blocks.push(e.block.as_str());
        }
        if doc_hashes.is_empty() {
            continue;
        }
        docs.push(
            Document::new(
                format!("{base_rel_path}_{shard_idx:02}"),
                Category::Enemies,
                subcategory,
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "group": base_rel_path, "shard_index": shard_idx }))
            .with_details(json!({
                "shard_index": shard_idx,
                "table_names": used_tables.into_iter().collect::<Vec<_>>(),
                "entry_count": chunk.len(),
            })),
        );
    }
    docs
}

#[allow(clippy::too_many_arguments)]
fn collect_pure_table_blocks(
    ctx: &LangContext<'_>,
    stem: &str,
    blocks: &mut Vec<String>,
    seen_blocks: &mut HashSet<String>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
    used_tables: &mut BTreeSet<String>,
    dedup: bool,
) {
    let Some(table) = ctx.repo().table(stem) else {
        return;
    };
    if table.rows.is_empty() {
        return;
    }

    let mut sorted: Vec<(Option<i64>, i64, usize, &Value)> = table
        .rows
        .iter()
        .enumerate()
        .map(|(idx, row)| {
            (
                extract_primary_i64(row),
                first_i64(row, &["Lv", "Level", "Floor", "Stage"]).unwrap_or(0),
                idx,
                row,
            )
        })
        .collect();
    sorted.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut hit = false;
    for (_, _, _, row) in sorted {
        if let Some(block) = render_pure_row(ctx, row, doc_hashes) {
            hit = true;
            if !dedup || seen_blocks.insert(block.clone()) {
                blocks.push(block);
            }
        }
    }
    if hit {
        source_files.insert(table.baked_path.clone());
        used_tables.insert(stem.to_owned());
    }
}

fn render_pure_row(
    ctx: &LangContext<'_>,
    row: &Value,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let texts = ctx.extract_all_value_texts(row, doc_hashes);
    if texts.is_empty() {
        return None;
    }
    if texts.len() == 1 {
        return Some(texts[0].1.clone());
    }
    let title_idx = texts.iter().position(|(k, _)| is_title_field(k));
    let mut out = String::new();
    let mut seen = HashSet::new();
    if let Some(ti) = title_idx {
        let title_val = &texts[ti].1;
        seen.insert(title_val.as_str());
        let mut body_parts = Vec::new();
        for (i, (_, val)) in texts.iter().enumerate() {
            if i != ti && seen.insert(val.as_str()) {
                body_parts.push(val.as_str());
            }
        }
        if body_parts.is_empty() {
            out.push_str(title_val);
        } else {
            let _ = writeln!(out, "## {title_val}");
            for part in body_parts {
                let _ = writeln!(out, "{part}");
            }
        }
    } else {
        for (_, val) in &texts {
            if seen.insert(val.as_str()) {
                let _ = writeln!(out, "{val}");
            }
        }
    }
    let trimmed = out.trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn resolve_with_f64_params(
    ctx: &LangContext<'_>,
    row: &Value,
    fields: &[&str],
    params: &[f64],
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    for &field in fields {
        let rendered = if params.is_empty() {
            ctx.resolve_field(row, field, doc_hashes)
        } else {
            ctx.resolve_field_with_f64_params(row, field, params, doc_hashes)
        };
        if let Some(s) = rendered
            && !s.is_empty()
        {
            return Some(s);
        }
    }
    None
}

fn resolve_first_text(
    ctx: &LangContext<'_>,
    row: &Value,
    fields: &[&str],
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    for &field in fields {
        if let Some(s) = ctx.resolve_field(row, field, doc_hashes)
            && !s.is_empty()
        {
            return Some(s);
        }
    }
    None
}

fn first_i64(row: &Value, fields: &[&str]) -> Option<i64> {
    for &f in fields {
        if let Some(v) = row.field(f).and_then(Value::as_i64) {
            return Some(v);
        }
    }
    None
}

fn extract_primary_i64(row: &Value) -> Option<i64> {
    let fields = row.as_obj()?;
    for (k, v) in fields {
        if (k == "ID" || k.ends_with("ID"))
            && let Some(n) = v.as_i64()
        {
            return Some(n);
        }
    }
    for (k, v) in fields {
        if k != "$type"
            && k != "$type_id"
            && let Some(n) = v.as_i64()
        {
            return Some(n);
        }
    }
    None
}

fn is_title_field(field: &str) -> bool {
    let leaf = field.rsplit('.').next().unwrap_or(field);
    let lower = leaf.to_ascii_lowercase();
    lower.ends_with("name") || lower.ends_with("title")
}

fn sanitize_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_lower = false;
    let mut last_us = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && prev_lower && !last_us {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
            prev_lower = false;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "misc".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enemy_table_ownership_and_endgame_split() {
        assert!(is_enemy_owned_table("MonsterTemplateUniqueConfig"));
        assert!(is_enemy_owned_table("MonsterUniqueConfig"));
        assert!(is_enemy_owned_table("ChallengeMazeConfig"));
        assert!(is_enemy_owned_table("RaidConfig"));
        assert!(is_enemy_owned_table("RaidConfigLD"));
        assert!(is_enemy_owned_table("ExtraEffectConfig"));
        assert!(is_enemy_owned_table("StatusConfig"));
        assert!(is_enemy_owned_table("MazeBuff"));

        assert!(!is_enemy_owned_table("NPCMonsterData"));
        assert!(!is_enemy_owned_table("BattlePassConfig"));
        assert!(!is_enemy_owned_table("GuideChallengeConfig"));
        assert!(!is_enemy_owned_table("RaidCollectionConfig"));

        assert_eq!(
            classify_endgame_mode("ChallengeMazeConfig"),
            "forgotten_hall"
        );
        assert_eq!(
            classify_endgame_mode("ChallengeStoryMazeConfig"),
            "pure_fiction"
        );
        assert_eq!(
            classify_endgame_mode("ChallengeBossMazeConfig"),
            "apocalyptic_shadow"
        );
        assert_eq!(
            classify_endgame_mode("ChallengePeakGroupConfig"),
            "anomaly_arbitration"
        );
        assert_eq!(classify_endgame_mode("RaidConfig"), "raids");
        assert_eq!(classify_endgame_mode("StageConfig"), "stages");
    }
}
