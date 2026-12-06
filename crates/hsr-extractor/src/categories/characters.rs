//! Category 6: `characters/` — Playable characters (standard + `*LD`), skills, enhanced kits,
//! memosprites/servants, traces, eidolons (including structurally parsed `AvatarExRankConfig`),
//! stories (`StoryAtlas` + `StoryAtlasTextmap`), and voice transcripts (`VoiceAtlas` + CVs).
//!
//! Strict metadata vs payload separation:
//! - `.txt.metadata.json` holds `title` (`AvatarName` from `TextMap`), `avatar_id`, `rarity`,
//!   `damage_type`, `path`, `camp`, `cv`, `sources`, `ultimate_note`, etc.
//! - `.txt` holds pure, clean, readable in-game text only — zero synthetic headings, zero IDs,
//!   zero metadata banners, and zero duplicated bio prose.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use hsr_text::{Language, ParamSpec, text_hash64};
use serde_json::json;

use crate::categories::light_cones::canonical_path_enum;
use crate::context::{LangContext, extract_fixpoints_from_value};
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Skill scaling cap for Basic ATK (`AttackType == 1`) and Memosprite skills (`02` §3.4).
const BASIC_AND_SERVANT_SKILL_CAP: u32 = 6;
/// Skill scaling cap for Skill / Ultimate / Talent / Elation / Assist (`02` §3.4).
const STANDARD_SKILL_CAP: u32 = 10;
/// Data Bank `AtlasConfig.ID` for Characters (`キャラクター` / `Characters` / `角色`).
const ATLAS_CHARACTERS_ID: i64 = 1;

/// Structurally resolved row from obfuscated `AvatarExRankConfig` (zero hardcoded obfuscated
/// field names; discovered purely via value/type structure per `#65`).
struct ParsedExRank {
    name_key: Option<String>,
    desc_key: Option<String>,
    tag_hash64: Option<u64>,
    params: Vec<i64>,
}

/// Extracts all structured documents for `characters/`.
#[allow(clippy::too_many_lines)]
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let claimed = claim_character_tables(ctx);
    let repo = ctx.repo();

    // -------------------------------------------------------------------------
    // 1. Collect all playable avatars: AvatarConfig (95) + AvatarConfigLD (4) = 99
    // -------------------------------------------------------------------------
    let mut avatars: BTreeMap<i64, (&Value, bool, &str)> = BTreeMap::new();
    for (stem, is_ld) in [("AvatarConfig", false), ("AvatarConfigLD", true)] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
                avatars.insert(aid, (row, is_ld, bpath));
            }
        }
    }
    let valid_avatar_ids: HashSet<i64> = avatars.keys().copied().collect();

    // -------------------------------------------------------------------------
    // 2. Build indexed lookup maps across all character-related tables
    // -------------------------------------------------------------------------
    let path_rows: HashMap<i64, &Value> = repo
        .rows("AvatarBaseType")
        .iter()
        .filter_map(|r| Some((r.field("ID")?.as_i64()?, r)))
        .collect();
    let elem_rows: HashMap<i64, &Value> = repo
        .rows("DamageType")
        .iter()
        .filter_map(|r| Some((r.field("ID")?.as_i64()?, r)))
        .collect();
    let camp_rows: HashMap<i64, &Value> = repo
        .rows("AvatarCamp")
        .iter()
        .filter_map(|r| Some((r.field("ID")?.as_i64()?, r)))
        .collect();

    // Skills (AvatarSkillConfig + LD) grouped by SkillID, sorted by Level ascending.
    let mut skills_by_id: HashMap<i64, Vec<(&Value, &str)>> = HashMap::new();
    for stem in ["AvatarSkillConfig", "AvatarSkillConfigLD"] {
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
        lvls.sort_by_key(|(r, _)| r.field("Level").and_then(Value::as_i64).unwrap_or(0));
    }

    // Paired Memosprite Servants (ServantID % 10000 == AvatarID)
    let mut servant_by_avatar: HashMap<i64, (&Value, &str)> = HashMap::new();
    if let Some(table) = repo.table("AvatarServantConfig") {
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(sid) = row.field("ServantID").and_then(Value::as_i64) {
                servant_by_avatar.insert(sid % 10_000, (row, bpath));
            }
        }
    }
    let mut servant_skills_by_id: HashMap<i64, Vec<(&Value, &str)>> = HashMap::new();
    if let Some(table) = repo.table("AvatarServantSkillConfig") {
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(skid) = row.field("SkillID").and_then(Value::as_i64) {
                servant_skills_by_id
                    .entry(skid)
                    .or_default()
                    .push((row, bpath));
            }
        }
    }
    for lvls in servant_skills_by_id.values_mut() {
        lvls.sort_by_key(|(r, _)| r.field("Level").and_then(Value::as_i64).unwrap_or(0));
    }

    // Skill trees / Traces (AvatarSkillTreeConfig + LD) grouped by AvatarID, sorted by (PointID, Level).
    let mut trees_by_avatar: HashMap<i64, Vec<(&Value, &str)>> = HashMap::new();
    let mut tree_by_point_id: HashMap<i64, &Value> = HashMap::new();
    for stem in ["AvatarSkillTreeConfig", "AvatarSkillTreeConfigLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
                trees_by_avatar.entry(aid).or_default().push((row, bpath));
            }
            if let Some(pid) = row.field("PointID").and_then(Value::as_i64) {
                let lv = row.field("Level").and_then(Value::as_i64).unwrap_or(1);
                if lv == 1 || !tree_by_point_id.contains_key(&pid) {
                    tree_by_point_id.insert(pid, row);
                }
            }
        }
    }
    for nodes in trees_by_avatar.values_mut() {
        nodes.sort_by_key(|(r, _)| {
            (
                r.field("PointID").and_then(Value::as_i64).unwrap_or(0),
                r.field("Level").and_then(Value::as_i64).unwrap_or(0),
            )
        });
    }

    // Eidolons (AvatarRankConfig + LD)
    let mut ranks_by_id: HashMap<i64, (&Value, &str)> = HashMap::new();
    for stem in ["AvatarRankConfig", "AvatarRankConfigLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(rid) = row.field("RankID").and_then(Value::as_i64) {
                ranks_by_id.insert(rid, (row, bpath));
            }
        }
    }

    // Structurally parsed AvatarExRankConfig (zero hardcoded obfuscated names!)
    let ex_ranks_by_avatar = parse_avatar_ex_ranks(ctx, &valid_avatar_ids);

    // Enhanced Kit tables
    let mut enhanced_cfg_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarConfigEnhanced") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            enhanced_cfg_by_avatar.entry(aid).or_default().push(row);
        }
    }
    let mut enhanced_ranks_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarEnhancedRank") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            enhanced_ranks_by_avatar.entry(aid).or_default().push(row);
        }
    }
    for list in enhanced_ranks_by_avatar.values_mut() {
        list.sort_by_key(|r| r.field("RankID").and_then(Value::as_i64).unwrap_or(0));
    }

    let mut enhanced_skills_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarEnhancedSkill") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            enhanced_skills_by_avatar.entry(aid).or_default().push(row);
        }
    }
    for list in enhanced_skills_by_avatar.values_mut() {
        list.sort_by_key(|r| r.field("SkillID").and_then(Value::as_i64).unwrap_or(0));
    }

    let mut enhanced_trees_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarEnhancedSkillTree") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            enhanced_trees_by_avatar.entry(aid).or_default().push(row);
        }
    }
    for list in enhanced_trees_by_avatar.values_mut() {
        list.sort_by_key(|r| r.field("SkillTreeID").and_then(Value::as_i64).unwrap_or(0));
    }

    let mut enhanced_hints_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarEnhancedHintConfig") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            enhanced_hints_by_avatar.entry(aid).or_default().push(row);
        }
    }

    // MultiplePathAvatarConfig (Trailblazer / March 7th path blurbs attached to each AvatarID)
    let mut multi_path_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("MultiplePathAvatarConfig") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            multi_path_by_avatar.entry(aid).or_default().push(row);
        }
    }

    // Global buffs, series skills, skins, comefrom, path transfer, ultra skill, demo guides
    let mut global_buffs_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarGlobalBuffConfig") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            global_buffs_by_avatar.entry(aid).or_default().push(row);
        }
    }
    let mut series_skills_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarSeriesSkill") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            series_skills_by_avatar.entry(aid).or_default().push(row);
        }
    }
    let mut skins_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarSkin") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            skins_by_avatar.entry(aid).or_default().push(row);
        }
    }
    let mut comefrom_by_avatar: HashMap<i64, Vec<(&Value, &str)>> = HashMap::new();
    for stem in ["AvatarComefrom", "AvatarComefromLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(id) = row.field("ID").and_then(Value::as_i64) {
                comefrom_by_avatar.entry(id).or_default().push((row, bpath));
            }
        }
    }
    for list in comefrom_by_avatar.values_mut() {
        list.sort_by_key(|(r, _)| r.field("Sort").and_then(Value::as_i64).unwrap_or(0));
    }

    let mut path_transfer_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarPathItemTransfer") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            path_transfer_by_avatar.entry(aid).or_default().push(row);
        }
    }
    let mut ultra_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarUltraSkillConfig") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            ultra_by_avatar.entry(aid).or_default().push(row);
        }
    }

    // Demo stages & guides
    let mut demo_cfg_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarDemoConfig") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            demo_cfg_by_avatar.entry(aid).or_default().push(row);
        }
    }
    let mut demo_guides_by_stage: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("AvatarDemoGuide") {
        if let Some(sid) = row.field("StageID").and_then(Value::as_i64) {
            demo_guides_by_stage.entry(sid).or_default().push(row);
        }
    }
    for list in demo_guides_by_stage.values_mut() {
        list.sort_by_key(|r| {
            (
                r.field("Type").and_then(Value::as_i64).unwrap_or(0),
                r.field("Index").and_then(Value::as_i64).unwrap_or(0),
            )
        });
    }

    // Atlas, Stories, StoryAtlasTextmap, Voices
    let atlas_by_avatar: HashMap<i64, &Value> = repo
        .rows("AvatarAtlas")
        .iter()
        .filter_map(|r| Some((r.field("AvatarID")?.as_i64()?, r)))
        .collect();

    let story_heading_by_id: HashMap<i64, &Value> = repo
        .rows("StoryAtlasTextmap")
        .iter()
        .filter_map(|r| Some((r.field("StoryID")?.as_i64()?, r)))
        .collect();

    let mut stories_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("StoryAtlas") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            stories_by_avatar.entry(aid).or_default().push(row);
        }
    }
    for list in stories_by_avatar.values_mut() {
        list.sort_by_key(|r| {
            (
                r.field("SortID").and_then(Value::as_i64).unwrap_or(0),
                r.field("StoryID").and_then(Value::as_i64).unwrap_or(0),
            )
        });
    }

    let mut voices_by_avatar: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("VoiceAtlas") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64) {
            voices_by_avatar.entry(aid).or_default().push(row);
        }
    }
    for list in voices_by_avatar.values_mut() {
        list.sort_by_key(|r| {
            (
                r.field("SortID").and_then(Value::as_i64).unwrap_or(0),
                r.field("VoiceID").and_then(Value::as_i64).unwrap_or(0),
            )
        });
    }

    // ItemConfigAvatar (+LD), ItemConfigAvatarRank (+LD), AvatarPlayerIcon (+LD) -> ItemConfigAvatarPlayerIcon (+LD), ItemConfigAvatarSkin
    let mut item_avatar_by_id: HashMap<i64, (&Value, &str)> = HashMap::new();
    for stem in ["ItemConfigAvatar", "ItemConfigAvatarLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(id) = row.field("ID").and_then(Value::as_i64) {
                item_avatar_by_id.insert(id, (row, bpath));
            }
        }
    }
    let mut item_rank_by_avatar: HashMap<i64, Vec<(&Value, &str)>> = HashMap::new();
    for stem in ["ItemConfigAvatarRank", "ItemConfigAvatarRankLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(id) = row.field("ID").and_then(Value::as_i64) {
                let candidate_aid = id % 10_000;
                if valid_avatar_ids.contains(&candidate_aid) {
                    item_rank_by_avatar
                        .entry(candidate_aid)
                        .or_default()
                        .push((row, bpath));
                }
            }
        }
    }
    let mut player_icon_ids_by_avatar: HashMap<i64, Vec<i64>> = HashMap::new();
    for stem in ["AvatarPlayerIcon", "AvatarPlayerIconLD"] {
        for row in repo.rows(stem) {
            if let Some(aid) = row.field("AvatarID").and_then(Value::as_i64)
                && let Some(icon_id) = row.field("ID").and_then(Value::as_i64)
            {
                player_icon_ids_by_avatar
                    .entry(aid)
                    .or_default()
                    .push(icon_id);
            }
        }
    }
    let mut item_player_icon_by_id: HashMap<i64, (&Value, &str)> = HashMap::new();
    for stem in ["ItemConfigAvatarPlayerIcon", "ItemConfigAvatarPlayerIcLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(id) = row.field("ID").and_then(Value::as_i64) {
                item_player_icon_by_id.insert(id, (row, bpath));
            }
        }
    }
    let item_skin_by_id: HashMap<i64, &Value> = repo
        .rows("ItemConfigAvatarSkin")
        .iter()
        .filter_map(|r| Some((r.field("ID")?.as_i64()?, r)))
        .collect();

    // -------------------------------------------------------------------------
    // 3. Build one integrated Document per playable AvatarID
    // -------------------------------------------------------------------------
    let mut docs = Vec::with_capacity(avatars.len() + 1);
    let mut covered_hashes: HashSet<u64> = HashSet::new();

    for (aid, (av_row, is_ld, av_bpath)) in &avatars {
        let aid = *aid;
        let is_ld = *is_ld;
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        source_files.insert((*av_bpath).to_owned());

        let name = ctx.resolve_title_field(av_row, "AvatarName", &mut doc_hashes);
        let full_name = ctx
            .resolve_field(av_row, "AvatarFullName", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let rarity = av_row
            .field("Rarity")
            .and_then(Value::as_i64)
            .filter(|&r| r > 0)
            .unwrap_or(0);

        let base_type_id = av_row
            .field("AvatarBaseType")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let canonical_path = canonical_path_enum(base_type_id);
        let path_name = path_rows
            .get(&base_type_id)
            .and_then(|pr| {
                if let Some(p) = repo.baked_path("AvatarBaseType") {
                    source_files.insert(p.to_owned());
                }
                ctx.resolve_field(pr, "BaseTypeText", &mut doc_hashes)
            })
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let damage_type_id = av_row
            .field("DamageType")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let canonical_damage = canonical_damage_type_enum(damage_type_id);
        let damage_type_name = elem_rows
            .get(&damage_type_id)
            .and_then(|er| {
                if let Some(p) = repo.baked_path("DamageType") {
                    source_files.insert(p.to_owned());
                }
                ctx.resolve_field(er, "DamageTypeName", &mut doc_hashes)
            })
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        // Voice actors (AvatarAtlas) & Camp (AvatarCamp) — metadata only
        let mut voice_jp = String::new();
        let mut voice_en = String::new();
        let mut voice_zh = String::new();
        let mut voice_kr = String::new();
        let mut camp_id_opt: Option<i64> = None;
        let mut camp_name = String::new();

        if let Some(&atlas_row) = atlas_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarAtlas") {
                source_files.insert(p.to_owned());
            }
            voice_jp = ctx
                .resolve_field(atlas_row, "CV_JP", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            voice_en = ctx
                .resolve_field(atlas_row, "CV_EN", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            voice_zh = ctx
                .resolve_field(atlas_row, "CV_CN", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            voice_kr = ctx
                .resolve_field(atlas_row, "CV_KR", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            if let Some(camp_id) = atlas_row.field("CampID").and_then(Value::as_i64) {
                camp_id_opt = Some(camp_id);
                if let Some(&crow) = camp_rows.get(&camp_id) {
                    if let Some(p) = repo.baked_path("AvatarCamp") {
                        source_files.insert(p.to_owned());
                    }
                    camp_name = ctx
                        .resolve_field(crow, "Name", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                }
            }
        }

        // Sources (AvatarComefrom + LD) — metadata only (hashes recorded in doc_hashes)
        let mut sources: Vec<String> = Vec::new();
        if let Some(cfs) = comefrom_by_avatar.get(&aid) {
            for &(cf_row, cf_bpath) in cfs {
                source_files.insert(cf_bpath.to_owned());
                if let Some(d) = ctx.resolve_field(cf_row, "Desc", &mut doc_hashes) {
                    let trimmed = d.trim();
                    if !trimmed.is_empty() && !sources.iter().any(|x| x == trimmed) {
                        sources.push(trimmed.to_owned());
                    }
                }
            }
        }

        // Ultimate Note (AvatarUltraSkillConfig) — UI toast string; metadata only (not in prose!)
        let mut ultimate_notes: Vec<String> = Vec::new();
        if let Some(ultras) = ultra_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarUltraSkillConfig") {
                source_files.insert(p.to_owned());
            }
            for ul in ultras {
                if let Some(u) = ctx.resolve_field(ul, "UltraSkillUse", &mut doc_hashes) {
                    let trimmed = u.trim();
                    if !trimmed.is_empty() && !ultimate_notes.iter().any(|x| x == trimmed) {
                        ultimate_notes.push(trimmed.to_owned());
                    }
                }
            }
        }

        // Record player icon item hashes & rank item hashes cleanly for coverage without prose noise.
        if let Some(icon_ids) = player_icon_ids_by_avatar.get(&aid) {
            for icon_id in icon_ids {
                if let Some(&(it_row, it_bpath)) = item_player_icon_by_id.get(icon_id) {
                    source_files.insert(it_bpath.to_owned());
                    let _ = ctx.resolve_field(it_row, "ItemName", &mut doc_hashes);
                    let _ = ctx.resolve_field(it_row, "ItemDesc", &mut doc_hashes);
                    let _ = ctx.resolve_field(it_row, "ItemBGDesc", &mut doc_hashes);
                }
            }
        }
        if let Some(ritems) = item_rank_by_avatar.get(&aid) {
            for &(it_row, it_bpath) in ritems {
                source_files.insert(it_bpath.to_owned());
                let _ = ctx.resolve_field(it_row, "ItemName", &mut doc_hashes);
                let _ = ctx.resolve_field(it_row, "ItemDesc", &mut doc_hashes);
                let _ = ctx.resolve_field(it_row, "ItemBGDesc", &mut doc_hashes);
            }
        }

        // Pre-resolve Character Stories so Bio paragraphs deduplicate against StoryAtlas
        // (eliminating the duplicate `キャラクター詳細` / `AvatarDesc` bio bug!).
        let mut story_count = 0usize;
        let mut story_blocks: Vec<String> = Vec::new();
        let mut story_text_set: HashSet<String> = HashSet::new();
        if let Some(stories) = stories_by_avatar.get(&aid) {
            for st in stories {
                let st_id = st.field("StoryID").and_then(Value::as_i64).unwrap_or(0);
                let st_text = ctx
                    .resolve_field(st, "Story", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                if st_text.is_empty() {
                    continue;
                }
                if let Some(p) = repo.baked_path("StoryAtlas") {
                    source_files.insert(p.to_owned());
                }
                story_text_set.insert(st_text.clone());
                let heading = story_heading_by_id
                    .get(&st_id)
                    .copied()
                    .and_then(|hrow| {
                        if let Some(p) = repo.baked_path("StoryAtlasTextmap") {
                            source_files.insert(p.to_owned());
                        }
                        ctx.resolve_field(hrow, "StoryName", &mut doc_hashes)
                    })
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());

                story_count += 1;
                if let Some(h) = heading {
                    story_blocks.push(format!("## {h}\n{st_text}"));
                } else {
                    story_blocks.push(st_text);
                }
            }
        }

        let mut body_sections: Vec<String> = Vec::new();

        // ---------------------------------------------------------------------
        // Section 1: Character Bio & Outfit/Skin Prose (deduplicated against StoryAtlas)
        // ---------------------------------------------------------------------
        let intro = ctx
            .resolve_field(av_row, "AvatarCutinIntroText", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let av_desc = ctx
            .resolve_field(av_row, "AvatarDesc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let init_skin_name = ctx
            .resolve_field(av_row, "AvatarInitialSkinName", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let init_skin_desc = ctx
            .resolve_field(av_row, "AvatarInitialSkinDesc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let mut item_bg_desc = String::new();
        let mut item_desc = String::new();
        if let Some(&(it_row, it_bpath)) = item_avatar_by_id.get(&aid) {
            source_files.insert(it_bpath.to_owned());
            let _ = ctx.resolve_field(it_row, "ItemName", &mut doc_hashes);
            item_desc = ctx
                .resolve_field(it_row, "ItemDesc", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            item_bg_desc = ctx
                .resolve_field(it_row, "ItemBGDesc", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
        }

        let mut bio_blocks: Vec<String> = Vec::new();
        let mut seen_bio: HashSet<String> = story_text_set;

        for text in [intro, av_desc, item_bg_desc, item_desc] {
            if !text.is_empty() && seen_bio.insert(text.clone()) {
                bio_blocks.push(text);
            }
        }

        if let Some(mpaths) = multi_path_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("MultiplePathAvatarConfig") {
                source_files.insert(p.to_owned());
            }
            for mp in mpaths {
                for txt in ctx.extract_all_value_texts_pure(mp, &mut doc_hashes) {
                    let trimmed = txt.trim();
                    if !trimmed.is_empty() && seen_bio.insert(trimmed.to_owned()) {
                        bio_blocks.push(trimmed.to_owned());
                    }
                }
            }
        }

        if !init_skin_name.is_empty() || !init_skin_desc.is_empty() {
            if !init_skin_name.is_empty() && !init_skin_desc.is_empty() {
                let blk = format!("### {init_skin_name}\n{init_skin_desc}");
                if seen_bio.insert(blk.clone()) {
                    bio_blocks.push(blk);
                }
            } else if !init_skin_desc.is_empty() && seen_bio.insert(init_skin_desc.clone()) {
                bio_blocks.push(init_skin_desc);
            } else if !init_skin_name.is_empty() && seen_bio.insert(init_skin_name.clone()) {
                bio_blocks.push(init_skin_name);
            }
        }

        if let Some(skins) = skins_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarSkin") {
                source_files.insert(p.to_owned());
            }
            for skin in skins {
                let sname = ctx
                    .resolve_field(skin, "ActivitySkinName", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let ssyn = ctx
                    .resolve_field(skin, "AvatarSkinSynopsis", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let mut item_skin_name = String::new();
                let mut item_skin_bg = String::new();
                if let Some(skin_id) = skin.field("ID").and_then(Value::as_i64)
                    && let Some(&it_skin) = item_skin_by_id.get(&skin_id)
                {
                    if let Some(p) = repo.baked_path("ItemConfigAvatarSkin") {
                        source_files.insert(p.to_owned());
                    }
                    item_skin_name = ctx
                        .resolve_field(it_skin, "ItemName", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                    item_skin_bg = ctx
                        .resolve_field(it_skin, "ItemBGDesc", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                    let _ = ctx.resolve_field(it_skin, "ItemDesc", &mut doc_hashes);
                }

                let heading = if item_skin_name.is_empty() {
                    sname
                } else {
                    item_skin_name
                };
                let mut paras = Vec::new();
                if !ssyn.is_empty() && seen_bio.insert(ssyn.clone()) {
                    paras.push(ssyn);
                }
                if !item_skin_bg.is_empty() && seen_bio.insert(item_skin_bg.clone()) {
                    paras.push(item_skin_bg);
                }
                if !heading.is_empty() && !paras.is_empty() {
                    bio_blocks.push(format!("### {heading}\n{}", paras.join("\n")));
                } else if !paras.is_empty() {
                    bio_blocks.push(paras.join("\n"));
                } else if !heading.is_empty() && seen_bio.insert(heading.clone()) {
                    bio_blocks.push(heading);
                }
            }
        }

        if let Some(transfers) = path_transfer_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarPathItemTransfer") {
                source_files.insert(p.to_owned());
            }
            for tr in transfers {
                let dt = ctx
                    .resolve_field(tr, "DialogTitle", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let dd = ctx
                    .resolve_field(tr, "DialogDesc", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                if !dt.is_empty() && !dd.is_empty() {
                    bio_blocks.push(format!("### {dt}\n{dd}"));
                } else if !dd.is_empty() {
                    bio_blocks.push(dd);
                } else if !dt.is_empty() {
                    bio_blocks.push(dt);
                }
            }
        }

        if !bio_blocks.is_empty() {
            body_sections.push(bio_blocks.join("\n\n"));
        }

        // ---------------------------------------------------------------------
        // Section 2: Skills (base + GlobalBuff + Memosprite + Enhanced skills)
        // ---------------------------------------------------------------------
        let mut skill_count = 0usize;
        let mut rendered_skill_ids: HashSet<i64> = HashSet::new();
        let mut seen_skill_keys: HashSet<(String, String)> = HashSet::new();
        let mut skill_blocks: Vec<String> = Vec::new();

        if let Some(skill_ids) = av_row.field("SkillList").and_then(Value::as_list) {
            for sk_val in skill_ids {
                let Some(skid) = sk_val.as_i64() else {
                    continue;
                };
                rendered_skill_ids.insert(skid);
                let Some(lvls) = skills_by_id.get(&skid) else {
                    continue;
                };
                if let Some((key, block)) =
                    render_skill_block(ctx, lvls, false, &mut doc_hashes, &mut source_files)
                    && seen_skill_keys.insert(key)
                {
                    skill_count += 1;
                    skill_blocks.push(block);
                }
            }
        }

        if let Some(gbuffs) = global_buffs_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarGlobalBuffConfig") {
                source_files.insert(p.to_owned());
            }
            for gb in gbuffs {
                let gname = ctx
                    .resolve_field(gb, "Name", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let gtag = ctx
                    .resolve_field(gb, "SkillTag", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let params = ctx.extract_fixpoints(gb, "ParamList");
                let gdesc = ctx
                    .resolve_field_with_params(
                        gb,
                        "Desc",
                        &ParamSpec::Single(&params),
                        &mut doc_hashes,
                    )
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let sparams = ctx.extract_fixpoints(gb, "SimpleParamList");
                let _ = ctx.resolve_field_with_params(
                    gb,
                    "SimpleDesc",
                    &ParamSpec::Single(if sparams.is_empty() {
                        &params
                    } else {
                        &sparams
                    }),
                    &mut doc_hashes,
                );
                if !gname.is_empty() || !gdesc.is_empty() {
                    skill_count += 1;
                    let header = format_skill_heading(&gname, &gtag, "", ctx.language());
                    let mut blk = String::new();
                    if !header.is_empty() {
                        let _ = writeln!(blk, "## {header}");
                    }
                    if !gdesc.is_empty() {
                        let _ = writeln!(blk, "{gdesc}");
                    }
                    skill_blocks.push(blk.trim().to_owned());
                }
            }
        }

        if let Some(series_list) = series_skills_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarSeriesSkill") {
                source_files.insert(p.to_owned());
            }
            for ss in series_list {
                let _ = ctx.resolve_field(ss, "SpecialTag", &mut doc_hashes);
            }
        }

        // Enhanced skills (AvatarEnhancedSkill + AvatarConfigEnhanced.SkillList)
        let has_enhanced_kit = enhanced_cfg_by_avatar.contains_key(&aid)
            || enhanced_ranks_by_avatar.contains_key(&aid)
            || enhanced_skills_by_avatar.contains_key(&aid)
            || enhanced_trees_by_avatar.contains_key(&aid)
            || enhanced_hints_by_avatar.contains_key(&aid);

        if let Some(eskills) = enhanced_skills_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarEnhancedSkill") {
                source_files.insert(p.to_owned());
            }
            for es in eskills {
                let skid = es.field("SkillID").and_then(Value::as_i64).unwrap_or(0);
                let Some(lvls) = skills_by_id.get(&skid) else {
                    continue;
                };
                let Some(&(first_row, _)) = lvls.first() else {
                    continue;
                };
                for &(_, sbpath) in lvls {
                    source_files.insert(sbpath.to_owned());
                }
                let sname = ctx
                    .resolve_field(first_row, "SkillName", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let stype = ctx
                    .resolve_field(first_row, "SkillTypeDesc", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let (min_lv, min_p, max_lv, max_p) = pick_skill_level_bounds(lvls, false);
                let spec = make_skill_param_spec(min_lv, &min_p, max_lv, &max_p);

                let _ = ctx.resolve_field_with_params(es, "DescBefore", &spec, &mut doc_hashes);
                let _ =
                    ctx.resolve_field_with_params(es, "SimpleDescBefore", &spec, &mut doc_hashes);
                let _ =
                    ctx.resolve_field_with_params(es, "SimpleDescAfter", &spec, &mut doc_hashes);
                let after = ctx
                    .resolve_field_with_params(es, "DescAfter", &spec, &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let c1 = ctx
                    .resolve_field(es, "Comment01", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let c2 = ctx
                    .resolve_field(es, "Comment02", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();

                let mut lines = Vec::new();
                let heading = format_skill_heading(&sname, &stype, "", ctx.language());
                if !heading.is_empty() && (!after.is_empty() || !c1.is_empty() || !c2.is_empty()) {
                    lines.push(format!("## {heading}"));
                }
                if !after.is_empty() {
                    lines.push(after);
                }
                if !c1.is_empty() {
                    lines.push(c1);
                }
                if !c2.is_empty() {
                    lines.push(c2);
                }
                if !lines.is_empty() {
                    skill_blocks.push(lines.join("\n"));
                }
            }
        }

        if let Some(ec_list) = enhanced_cfg_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarConfigEnhanced") {
                source_files.insert(p.to_owned());
            }
            for ec in ec_list {
                if let Some(sk_list) = ec.field("SkillList").and_then(Value::as_list) {
                    for sk_val in sk_list {
                        let Some(skid) = sk_val.as_i64() else {
                            continue;
                        };
                        if !rendered_skill_ids.insert(skid) {
                            continue;
                        }
                        if let Some(lvls) = skills_by_id.get(&skid)
                            && let Some((_, block)) = render_skill_block(
                                ctx,
                                lvls,
                                false,
                                &mut doc_hashes,
                                &mut source_files,
                            )
                        {
                            skill_blocks.push(block);
                        }
                    }
                }
            }
        }

        if !skill_blocks.is_empty() {
            body_sections.push(skill_blocks.join("\n\n"));
        }

        // Paired Memosprite / Servant (ServantID % 10000 == AvatarID)
        let mut servant_id: Option<i64> = None;
        let mut servant_name: Option<String> = None;

        if let Some(&(sv_row, sv_bpath)) = servant_by_avatar.get(&aid) {
            source_files.insert(sv_bpath.to_owned());
            let sv_id = sv_row
                .field("ServantID")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let sname = ctx
                .resolve_field(sv_row, "ServantName", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            servant_id = Some(sv_id);
            servant_name = (!sname.is_empty()).then(|| sname.clone());

            let mut sv_blocks: Vec<String> = Vec::new();
            if !sname.is_empty() {
                sv_blocks.push(format!("## {sname}"));
            }
            let mut seen_sv_keys: HashSet<(String, String)> = HashSet::new();
            if let Some(sv_skills) = sv_row.field("SkillIDList").and_then(Value::as_list) {
                for sk_val in sv_skills {
                    let Some(skill_id) = sk_val.as_i64() else {
                        continue;
                    };
                    let Some(lvls) = servant_skills_by_id.get(&skill_id) else {
                        continue;
                    };
                    if let Some((key, block)) =
                        render_skill_block(ctx, lvls, true, &mut doc_hashes, &mut source_files)
                        && seen_sv_keys.insert(key)
                    {
                        sv_blocks.push(block);
                    }
                }
            }
            if !sv_blocks.is_empty() {
                body_sections.push(sv_blocks.join("\n\n"));
            }
        }

        // ---------------------------------------------------------------------
        // Section 3: Traces (AvatarSkillTreeConfig + LD + AvatarEnhancedSkillTree)
        // ---------------------------------------------------------------------
        let mut trace_blocks: Vec<String> = Vec::new();
        if let Some(nodes) = trees_by_avatar.get(&aid) {
            let mut seen_points: HashSet<i64> = HashSet::new();

            for &(tnode, tbpath) in nodes {
                source_files.insert(tbpath.to_owned());
                let pid = tnode.field("PointID").and_then(Value::as_i64).unwrap_or(0);
                let params = ctx.extract_fixpoints(tnode, "ParamList");
                let spec = ParamSpec::Single(&params);

                let pname = ctx
                    .resolve_field(tnode, "PointName", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let pdesc = ctx
                    .resolve_field_with_params(tnode, "PointDesc", &spec, &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let _ =
                    ctx.resolve_field_with_params(tnode, "SimplePointDesc", &spec, &mut doc_hashes);

                // Emit once per PointID (first level that carries a description).
                if !pdesc.is_empty() && seen_points.insert(pid) {
                    if pname.is_empty() {
                        trace_blocks.push(pdesc);
                    } else {
                        trace_blocks.push(format!("## {pname}\n{pdesc}"));
                    }
                }
            }
        }

        if let Some(etrees) = enhanced_trees_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarEnhancedSkillTree") {
                source_files.insert(p.to_owned());
            }
            for et in etrees {
                let tid = et.field("SkillTreeID").and_then(Value::as_i64).unwrap_or(0);
                let tnode = tree_by_point_id.get(&tid).copied();
                let tname = tnode
                    .and_then(|t| ctx.resolve_field(t, "PointName", &mut doc_hashes))
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let params = tnode
                    .map(|t| ctx.extract_fixpoints(t, "ParamList"))
                    .unwrap_or_default();
                let spec = ParamSpec::Single(&params);

                let _ = ctx.resolve_field_with_params(et, "DescBefore", &spec, &mut doc_hashes);
                let after = ctx
                    .resolve_field_with_params(et, "DescAfter", &spec, &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let c1 = ctx
                    .resolve_field(et, "Comment01", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let c2 = ctx
                    .resolve_field(et, "Comment02", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();

                let mut lines = Vec::new();
                if !tname.is_empty() && (!after.is_empty() || !c1.is_empty() || !c2.is_empty()) {
                    lines.push(format!("## {tname}"));
                }
                if !after.is_empty() {
                    lines.push(after);
                }
                if !c1.is_empty() {
                    lines.push(c1);
                }
                if !c2.is_empty() {
                    lines.push(c2);
                }
                if !lines.is_empty() {
                    trace_blocks.push(lines.join("\n"));
                }
            }
        }

        if let Some(ehints) = enhanced_hints_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarEnhancedHintConfig") {
                source_files.insert(p.to_owned());
            }
            for eh in ehints {
                for fld in ["EnhancedDesc1", "EnhancedDesc2", "EnhancedDesc3"] {
                    if let Some(txt) = ctx.resolve_field(eh, fld, &mut doc_hashes) {
                        let trimmed = txt.trim();
                        if !trimmed.is_empty() {
                            trace_blocks.push(trimmed.to_owned());
                        }
                    }
                }
            }
        }

        if !trace_blocks.is_empty() {
            body_sections.push(trace_blocks.join("\n\n"));
        }

        // ---------------------------------------------------------------------
        // Section 4: Eidolons (AvatarRankConfig + LD + Enhanced + AvatarExRankConfig)
        // ---------------------------------------------------------------------
        let mut eidolon_blocks: Vec<String> = Vec::new();
        let mut rendered_rank_ids: HashSet<i64> = HashSet::new();

        if let Some(rank_ids) = av_row.field("RankIDList").and_then(Value::as_list) {
            for r_val in rank_ids {
                let Some(rid) = r_val.as_i64() else {
                    continue;
                };
                rendered_rank_ids.insert(rid);
                let Some(&(rk_row, rk_bpath)) = ranks_by_id.get(&rid) else {
                    continue;
                };
                source_files.insert(rk_bpath.to_owned());
                let rname = collapse_title_newlines(
                    &ctx.resolve_field(rk_row, "Name", &mut doc_hashes)
                        .unwrap_or_default(),
                    ctx.language(),
                );
                let params = ctx.extract_fixpoints(rk_row, "Param");
                let rdesc = ctx
                    .resolve_field_with_params(
                        rk_row,
                        "Desc",
                        &ParamSpec::Single(&params),
                        &mut doc_hashes,
                    )
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                if !rname.is_empty() && !rdesc.is_empty() {
                    eidolon_blocks.push(format!("## {rname}\n{rdesc}"));
                } else if !rdesc.is_empty() {
                    eidolon_blocks.push(rdesc);
                } else if !rname.is_empty() {
                    eidolon_blocks.push(format!("## {rname}"));
                }
            }
        }

        // Enhanced ranks (AvatarEnhancedRank + AvatarConfigEnhanced.RankIDList)
        if let Some(eranks) = enhanced_ranks_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarEnhancedRank") {
                source_files.insert(p.to_owned());
            }
            for er in eranks {
                let rid = er.field("RankID").and_then(Value::as_i64).unwrap_or(0);
                let rk = ranks_by_id.get(&rid).map(|(r, _)| *r);
                let rname = rk
                    .and_then(|r| ctx.resolve_field(r, "Name", &mut doc_hashes))
                    .map(|s| collapse_title_newlines(&s, ctx.language()))
                    .unwrap_or_default();
                let params = rk
                    .map(|r| ctx.extract_fixpoints(r, "Param"))
                    .unwrap_or_default();
                let spec = ParamSpec::Single(&params);

                let _ = ctx.resolve_field_with_params(er, "RankDescBefore", &spec, &mut doc_hashes);
                let after = ctx
                    .resolve_field_with_params(er, "RankDescAfter", &spec, &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let c1 = ctx
                    .resolve_field(er, "Comment01", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let c2 = ctx
                    .resolve_field(er, "Comment02", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();

                let mut lines = Vec::new();
                if !rname.is_empty() && (!after.is_empty() || !c1.is_empty() || !c2.is_empty()) {
                    lines.push(format!("## {rname}"));
                }
                if !after.is_empty() {
                    lines.push(after);
                }
                if !c1.is_empty() {
                    lines.push(c1);
                }
                if !c2.is_empty() {
                    lines.push(c2);
                }
                if !lines.is_empty() {
                    eidolon_blocks.push(lines.join("\n"));
                }
            }
        }

        if let Some(ec_list) = enhanced_cfg_by_avatar.get(&aid) {
            for ec in ec_list {
                if let Some(rk_list) = ec.field("RankIDList").and_then(Value::as_list) {
                    for r_val in rk_list {
                        let Some(rid) = r_val.as_i64() else {
                            continue;
                        };
                        if !rendered_rank_ids.insert(rid) {
                            continue;
                        }
                        if let Some(&(rk_row, rk_bpath)) = ranks_by_id.get(&rid) {
                            source_files.insert(rk_bpath.to_owned());
                            let rname = collapse_title_newlines(
                                &ctx.resolve_field(rk_row, "Name", &mut doc_hashes)
                                    .unwrap_or_default(),
                                ctx.language(),
                            );
                            let params = ctx.extract_fixpoints(rk_row, "Param");
                            let rdesc = ctx
                                .resolve_field_with_params(
                                    rk_row,
                                    "Desc",
                                    &ParamSpec::Single(&params),
                                    &mut doc_hashes,
                                )
                                .map(|s| s.trim().to_owned())
                                .unwrap_or_default();
                            if !rdesc.is_empty() {
                                if rname.is_empty() {
                                    eidolon_blocks.push(rdesc);
                                } else {
                                    eidolon_blocks.push(format!("## {rname}\n{rdesc}"));
                                }
                            }
                        }
                    }
                }
            }
        }

        // Structurally resolved AvatarExRankConfig entries
        if let Some(ex_ranks) = ex_ranks_by_avatar.get(&aid) {
            if let Some(p) = repo.baked_path("AvatarExRankConfig") {
                source_files.insert(p.to_owned());
            }
            for ex in ex_ranks {
                let ex_name = ex
                    .name_key
                    .as_deref()
                    .and_then(|k| ctx.resolve_key(k, &mut doc_hashes))
                    .map(|s| collapse_title_newlines(&s, ctx.language()))
                    .unwrap_or_default();
                let ex_tag = ex
                    .tag_hash64
                    .and_then(|h| ctx.resolve_hash(h, &mut doc_hashes))
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let ex_desc = ex
                    .desc_key
                    .as_deref()
                    .and_then(|k| {
                        ctx.resolve_key_with_params(
                            k,
                            &ParamSpec::Single(&ex.params),
                            &mut doc_hashes,
                        )
                    })
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                if !ex_name.is_empty() || !ex_desc.is_empty() {
                    let heading = format_skill_heading(&ex_name, &ex_tag, "", ctx.language());
                    if !heading.is_empty() && !ex_desc.is_empty() {
                        eidolon_blocks.push(format!("## {heading}\n{ex_desc}"));
                    } else if !ex_desc.is_empty() {
                        eidolon_blocks.push(ex_desc);
                    } else if !heading.is_empty() {
                        eidolon_blocks.push(format!("## {heading}"));
                    }
                }
            }
        }

        if !eidolon_blocks.is_empty() {
            body_sections.push(eidolon_blocks.join("\n\n"));
        }

        // ---------------------------------------------------------------------
        // Section 5: Character Stories (StoryAtlas + StoryAtlasTextmap)
        // ---------------------------------------------------------------------
        if !story_blocks.is_empty() {
            body_sections.push(story_blocks.join("\n\n"));
        }

        // ---------------------------------------------------------------------
        // Section 6: Voice Lines (VoiceAtlas, SortID ascending)
        // ---------------------------------------------------------------------
        let mut voice_count = 0usize;
        if let Some(voices) = voices_by_avatar.get(&aid) {
            let mut voice_blocks = Vec::new();
            for vo in voices {
                let vt = ctx
                    .resolve_field(vo, "VoiceTitle", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let vm = ctx
                    .resolve_field(vo, "Voice_M", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let vf = ctx
                    .resolve_field(vo, "Voice_F", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();

                if vt.is_empty() && vm.is_empty() && vf.is_empty() {
                    continue;
                }
                if let Some(p) = repo.baked_path("VoiceAtlas") {
                    source_files.insert(p.to_owned());
                }
                voice_count += 1;
                let content = if !vf.is_empty() && !vm.is_empty() && vf != vm {
                    format!("{vm}\n{vf}")
                } else if !vm.is_empty() {
                    vm
                } else {
                    vf
                };

                if !vt.is_empty() && !content.is_empty() {
                    voice_blocks.push(format!("## {vt}\n{content}"));
                } else if !content.is_empty() {
                    voice_blocks.push(content);
                } else {
                    voice_blocks.push(format!("## {vt}"));
                }
            }
            if !voice_blocks.is_empty() {
                body_sections.push(voice_blocks.join("\n\n"));
            }
        }

        // ---------------------------------------------------------------------
        // Section 7: Trial Guide (AvatarDemoConfig + AvatarDemoGuide, if present)
        // ---------------------------------------------------------------------
        if let Some(demos) = demo_cfg_by_avatar.get(&aid) {
            let mut demo_blocks = Vec::new();
            for dc in demos {
                if let Some(p) = repo.baked_path("AvatarDemoConfig") {
                    source_files.insert(p.to_owned());
                }
                let dtitle = ctx
                    .resolve_field(dc, "AvatarDemoTitle", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let dguide = ctx
                    .resolve_field(dc, "AvatarDemoGuide", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                if !dtitle.is_empty() {
                    demo_blocks.push(format!("## {dtitle}"));
                }
                if !dguide.is_empty() {
                    demo_blocks.push(dguide);
                }
                if let Some(stage_id) = dc.field("StageID").and_then(Value::as_i64)
                    && let Some(guides) = demo_guides_by_stage.get(&stage_id)
                {
                    if let Some(p) = repo.baked_path("AvatarDemoGuide") {
                        source_files.insert(p.to_owned());
                    }
                    for g in guides {
                        if let Some(intro_txt) =
                            ctx.resolve_field(g, "AvatarDemoIntroduction", &mut doc_hashes)
                        {
                            let trimmed = intro_txt.trim();
                            if !trimmed.is_empty() {
                                demo_blocks.push(trimmed.to_owned());
                            }
                        }
                    }
                }
            }
            if !demo_blocks.is_empty() {
                body_sections.push(demo_blocks.join("\n\n"));
            }
        }

        let body = if body_sections.is_empty() {
            name.clone()
        } else {
            body_sections.join("\n\n---\n\n")
        };
        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        covered_hashes.extend(doc_hashes.iter().copied());

        let rel_path = format!("characters/{aid}");
        let subcategory = if is_ld { "collab_ld" } else { "playable" };
        let doc = Document::new(rel_path, Category::Characters, subcategory, name, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "avatar_id": aid }))
            .with_details(json!({
                "avatar_id": aid,
                "is_collab_ld": is_ld,
                "full_name": full_name,
                "rarity": rarity,
                "damage_type": canonical_damage,
                "damage_type_name": damage_type_name,
                "path": canonical_path,
                "path_name": path_name,
                "camp_id": camp_id_opt,
                "camp_name": camp_name,
                "has_enhanced_kit": has_enhanced_kit,
                "servant_id": servant_id,
                "servant_name": servant_name,
                "cv": {
                    "jp": voice_jp,
                    "en": voice_en,
                    "cn": voice_zh,
                    "kr": voice_kr,
                },
                "sources": sources,
                "ultimate_notes": ultimate_notes,
                "skill_count": skill_count,
                "story_count": story_count,
                "voice_count": voice_count,
            }));
        docs.push(doc);
    }

    // -------------------------------------------------------------------------
    // 4. Shared character mechanics & reference (`characters/common.txt`)
    //    Captures shared claimed character tables not 1:1 with a single AvatarID,
    //    joining AvatarMazeBuff(+LD).BuffDescParamByAvatarSkillID -> AvatarSkillConfig(+LD)
    //    Lv.1 ParamList so `#N[...]` expands cleanly!
    // -------------------------------------------------------------------------
    if let Some(common_doc) =
        extract_shared_character_reference(ctx, &claimed, &skills_by_id, &covered_hashes)
    {
        docs.push(common_doc);
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

/// Claims all `Avatar*`, `StoryAtlas`, `StoryAtlasTextmap`, `VoiceAtlas`, `DamageType`,
/// `AvatarBaseType`, `AvatarCamp`, `ItemConfigAvatar*`, and shared avatar tables.
/// Leaves `ExtraEffectConfig` unclaimed (owned by `enemies/`).
fn claim_character_tables(ctx: &LangContext<'_>) -> Vec<String> {
    let mut claimed = Vec::new();
    for stem in ctx.repo().all_tables_sorted() {
        if is_character_table(stem) {
            ctx.claim_table(stem);
            claimed.push(stem.clone());
        }
    }
    for base in [
        "AvatarConfig",
        "AvatarSkillConfig",
        "AvatarSkillTreeConfig",
        "AvatarRankConfig",
        "AvatarConfigEnhanced",
        "AvatarEnhancedSkill",
        "AvatarEnhancedRank",
        "AvatarEnhancedSkillTree",
        "AvatarEnhancedHintConfig",
        "AvatarExRankConfig",
        "AvatarServantConfig",
        "AvatarServantSkillConfig",
        "AvatarAtlas",
        "AvatarBaseType",
        "AvatarCamp",
        "AvatarComefrom",
        "AvatarDemoConfig",
        "AvatarDemoGuide",
        "AvatarDemoGuideGroup",
        "AvatarDetailTabConfig",
        "AvatarGlobalBuffConfig",
        "AvatarMazeBuff",
        "AvatarPathItemTransfer",
        "AvatarPlayerIcon",
        "AvatarPropertyConfig",
        "AvatarSeriesSkill",
        "AvatarSkin",
        "AvatarStatusConfig",
        "AvatarUltraSkillConfig",
        "ItemConfigAvatar",
        "ItemConfigAvatarPlayerIcon",
        "ItemConfigAvatarRank",
        "ItemConfigAvatarSkin",
    ] {
        ctx.claim_table_with_ld(base);
    }
    for single in [
        "StoryAtlas",
        "StoryAtlasTextmap",
        "VoiceAtlas",
        "DamageType",
        "ItemConfigAvatarPlayerIcLD",
        "CommonAvatarSkillConfig",
        "MultiplePathAvatarConfig",
        "PreAvatarTextmapConfig",
        "ElationBattleModifiedAvatar",
    ] {
        ctx.claim_table(single);
    }
    claimed
}

fn is_character_table(stem: &str) -> bool {
    stem.starts_with("Avatar")
        || stem.starts_with("ItemConfigAvatar")
        || matches!(
            stem,
            "StoryAtlas"
                | "StoryAtlasTextmap"
                | "VoiceAtlas"
                | "DamageType"
                | "CommonAvatarSkillConfig"
                | "MultiplePathAvatarConfig"
                | "PreAvatarTextmapConfig"
                | "ElationBattleModifiedAvatar"
        )
}

/// Maps `AttackDamageType` integer enum to canonical language-independent enum key (`02` §4.2).
fn canonical_damage_type_enum(damage_type: i64) -> String {
    match damage_type {
        1 => "Physical".to_owned(),
        2 => "Fire".to_owned(),
        4 => "Ice".to_owned(),
        8 => "Thunder".to_owned(),
        16 => "Wind".to_owned(),
        32 => "Quantum".to_owned(),
        64 => "Imaginary".to_owned(),
        other => other.to_string(),
    }
}

/// Formats `<SkillName>（<SkillTypeDesc>）` (CJK) or `<SkillName> (<SkillTypeDesc>)` (non-CJK)
/// using only authentic in-game `TextMap` strings.
fn format_skill_heading(
    name: &str,
    primary_tag: &str,
    secondary_tag: &str,
    lang: Language,
) -> String {
    let mut tags = Vec::new();
    if !primary_tag.is_empty() {
        tags.push(primary_tag);
    }
    if !secondary_tag.is_empty() && secondary_tag != primary_tag {
        tags.push(secondary_tag);
    }
    if tags.is_empty() {
        return name.to_owned();
    }
    let is_cjk = matches!(lang, Language::Jp | Language::Cn | Language::Cht);
    let tag_str = if is_cjk {
        tags.join("・")
    } else {
        tags.join(" / ")
    };
    if name.is_empty() {
        tag_str
    } else if is_cjk {
        format!("{name}（{tag_str}）")
    } else {
        format!("{name} ({tag_str})")
    }
}

/// Collapses embedded newlines in Eidolon titles cleanly per language.
fn collapse_title_newlines(s: &str, lang: Language) -> String {
    let trimmed = s.trim();
    if matches!(lang, Language::Jp | Language::Cn | Language::Cht) {
        trimmed.replace('\n', "")
    } else {
        trimmed.replace('\n', " ")
    }
}

/// Picks `(min_lv, min_params, max_lv, max_params)` using standard gameplay level caps:
/// Basic ATK (`AttackType == 1`) and Memosprite skills cap at `Lv.6`; Skill/Ultimate/Talent
/// cap at `Lv.10` (`02` §3.4).
fn pick_skill_level_bounds(
    lvls: &[(&Value, &str)],
    is_servant: bool,
) -> (u32, Vec<i64>, u32, Vec<i64>) {
    let Some(&(first_row, _)) = lvls.first() else {
        return (1, Vec::new(), 1, Vec::new());
    };
    let attack_type = first_row
        .field("AttackType")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let cap = if is_servant || attack_type == 1 {
        BASIC_AND_SERVANT_SKILL_CAP
    } else {
        STANDARD_SKILL_CAP
    };

    let min_lv = first_row
        .field("Level")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .unwrap_or(1);
    let min_params =
        extract_fixpoints_from_value(first_row.field("ParamList").unwrap_or(&Value::Null));

    // Choose the highest level row with Level <= cap (or fallback to last row if all exceed cap).
    let max_row = lvls
        .iter()
        .rev()
        .find(|(r, _)| {
            r.field("Level")
                .and_then(Value::as_u64)
                .is_some_and(|lv| lv <= u64::from(cap))
        })
        .or_else(|| lvls.last())
        .map_or(first_row, |(r, _)| *r);

    let max_lv = max_row
        .field("Level")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .unwrap_or(min_lv);
    let max_params =
        extract_fixpoints_from_value(max_row.field("ParamList").unwrap_or(&Value::Null));

    (min_lv, min_params, max_lv, max_params)
}

fn make_skill_param_spec<'a>(
    min_lv: u32,
    min_params: &'a [i64],
    max_lv: u32,
    max_params: &'a [i64],
) -> ParamSpec<'a> {
    if min_lv < max_lv && min_params != max_params {
        ParamSpec::Range {
            min_lv,
            min_params,
            max_lv,
            max_params,
        }
    } else {
        ParamSpec::Single(min_params)
    }
}

/// Renders a single skill (character or memosprite) and records all its text hashes.
fn render_skill_block(
    ctx: &LangContext<'_>,
    lvls: &[(&Value, &str)],
    is_servant: bool,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> Option<((String, String), String)> {
    let &(first_row, _) = lvls.first()?;
    for &(_, bpath) in lvls {
        source_files.insert(bpath.to_owned());
    }

    let sname = ctx
        .resolve_field(first_row, "SkillName", doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let stype = ctx
        .resolve_field(first_row, "SkillTypeDesc", doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let stag = ctx
        .resolve_field(first_row, "SkillTag", doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let _ = ctx.resolve_field(first_row, "SkillNeed", doc_hashes);

    let (min_lv, min_p, max_lv, max_p) = pick_skill_level_bounds(lvls, is_servant);
    let spec = make_skill_param_spec(min_lv, &min_p, max_lv, &max_p);

    let sdesc = ctx
        .resolve_field_with_params(first_row, "SkillDesc", &spec, doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();

    // Also record SimpleSkillDesc hashes for complete coverage.
    let s_min_p = ctx.extract_fixpoints(first_row, "SimpleParamList");
    let simple_spec = if s_min_p.is_empty() {
        spec
    } else {
        ParamSpec::Single(&s_min_p)
    };
    let _ = ctx.resolve_field_with_params(first_row, "SimpleSkillDesc", &simple_spec, doc_hashes);

    if sname.is_empty() && sdesc.is_empty() {
        return None;
    }

    let heading = format_skill_heading(&sname, &stype, &stag, ctx.language());
    let mut block = String::new();
    if !heading.is_empty() {
        let _ = writeln!(block, "## {heading}");
    }
    if !sdesc.is_empty() {
        let _ = writeln!(block, "{sdesc}");
    }
    Some(((sname, stype), block.trim().to_owned()))
}

/// Structurally parses `AvatarExRankConfig` with ZERO hardcoded obfuscated field names (`#65`).
#[allow(clippy::too_many_lines)]
fn parse_avatar_ex_ranks(
    ctx: &LangContext<'_>,
    valid_avatar_ids: &HashSet<i64>,
) -> HashMap<i64, Vec<ParsedExRank>> {
    let rows = ctx.repo().rows("AvatarExRankConfig");
    if rows.is_empty() || valid_avatar_ids.is_empty() {
        return HashMap::new();
    }

    // Step 1: Identify the AvatarID join column across all rows structurally.
    let mut int_field_stats: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for row in rows {
        let Some(fields) = row.as_obj() else {
            continue;
        };
        for (fname, fval) in fields {
            if let Some(n) = fval.as_i64()
                && !matches!(fval, Value::FixPoint(_))
            {
                let entry = int_field_stats.entry(fname.clone()).or_insert((0, 0));
                entry.0 += 1;
                if valid_avatar_ids.contains(&n) {
                    entry.1 += 1;
                }
            }
        }
    }

    let avatar_id_col = int_field_stats
        .into_iter()
        .filter(|(_, (total, matched))| *total > 0 && *total == *matched)
        .max_by_key(|(_, (total, _))| *total)
        .map(|(name, _)| name);

    let Some(avatar_id_col) = avatar_id_col else {
        return HashMap::new();
    };

    // Step 2: Parse each row structurally without referencing any obfuscated field name.
    let mut by_avatar: HashMap<i64, Vec<ParsedExRank>> = HashMap::new();
    for row in rows {
        let Some(fields) = row.as_obj() else {
            continue;
        };
        let Some(avatar_id) = row.field(&avatar_id_col).and_then(Value::as_i64) else {
            continue;
        };
        if !valid_avatar_ids.contains(&avatar_id) {
            continue;
        }

        let mut tag_hash64: Option<u64> = None;
        let mut params: Vec<i64> = Vec::new();
        let mut str_hits: Vec<(String, usize)> = Vec::new();

        for (fname, fval) in fields {
            if fname == "$type" || fname == "$type_id" || fname == &avatar_id_col {
                continue;
            }
            match fval {
                Value::TextId { hash64, .. } if *hash64 != 0 && tag_hash64.is_none() => {
                    tag_hash64 = Some(*hash64);
                }
                Value::List(items)
                    if params.is_empty()
                        && !items.is_empty()
                        && items.iter().all(|v| v.as_fixpoint().is_some()) =>
                {
                    params = extract_fixpoints_from_value(fval);
                }
                Value::Str(s) if !s.is_empty() => {
                    let h64 = text_hash64(s);
                    if let Some(txt) = ctx.textmap().get_text(h64) {
                        str_hits.push((s.clone(), txt.len()));
                    }
                }
                _ => {}
            }
        }

        let mut name_key: Option<String> = None;
        let mut desc_key: Option<String> = None;

        for (key, _) in &str_hits {
            let lower = key.to_ascii_lowercase();
            if name_key.is_none() && lower.contains("name") {
                name_key = Some(key.clone());
            } else if desc_key.is_none() && lower.contains("desc") {
                desc_key = Some(key.clone());
            }
        }

        if (name_key.is_none() || desc_key.is_none()) && !str_hits.is_empty() {
            let mut remaining: Vec<(String, usize)> = str_hits
                .into_iter()
                .filter(|(k, _)| {
                    name_key.as_deref() != Some(k.as_str())
                        && desc_key.as_deref() != Some(k.as_str())
                })
                .collect();
            remaining.sort_by_key(|(_, len)| *len);
            for (k, _) in remaining {
                if name_key.is_none() {
                    name_key = Some(k);
                } else if desc_key.is_none() {
                    desc_key = Some(k);
                }
            }
        }

        by_avatar.entry(avatar_id).or_default().push(ParsedExRank {
            name_key,
            desc_key,
            tag_hash64,
            params,
        });
    }

    by_avatar
}

/// Emits `characters/common.txt` capturing shared claimed character tables whose text keys
/// were not already emitted inside an individual `characters/{avatar_id}.txt`.
///
/// Joins `AvatarMazeBuff(+LD).BuffDescParamByAvatarSkillID` -> `AvatarSkillConfig(+LD)` Lv.1
/// `ParamList` so `#N[...]` expands cleanly (`report_macros.md` §5.2 #6), uses official
/// `AtlasConfig` title in metadata, and writes pure deduplicated in-game text with zero raw
/// table names or `[id]` prefixes.
#[allow(clippy::too_many_lines)]
fn extract_shared_character_reference(
    ctx: &LangContext<'_>,
    claimed: &[String],
    skills_by_id: &HashMap<i64, Vec<(&Value, &str)>>,
    already_covered: &HashSet<u64>,
) -> Option<Document> {
    let repo = ctx.repo();
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut seen_blocks: HashSet<String> = HashSet::new();
    let mut entry_count = 0usize;

    // 1. AvatarMazeBuff (+LD) joined with AvatarSkillConfig (+LD) Lv.1 ParamList
    for stem in ["AvatarMazeBuff", "AvatarMazeBuffLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let mut table_used = false;
        for row in &table.rows {
            let mut row_hashes = BTreeSet::new();
            let mut params = ctx.extract_fixpoints(row, "ParamList");
            if params.is_empty()
                && let Some(skid) = row
                    .field("BuffDescParamByAvatarSkillID")
                    .and_then(Value::as_i64)
                && skid > 0
                && let Some(lvls) = skills_by_id.get(&skid)
                && let Some(&(first_sk, sk_bpath)) = lvls.first()
            {
                params = ctx.extract_fixpoints(first_sk, "ParamList");
                if !params.is_empty() {
                    source_files.insert(sk_bpath.to_owned());
                }
            }
            let spec = ParamSpec::Single(&params);

            let bname = ctx
                .resolve_field(row, "BuffName", &mut row_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let bdesc = ctx
                .resolve_field_with_params(row, "BuffDesc", &spec, &mut row_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let bdesc_battle = ctx
                .resolve_field_with_params(row, "BuffDescBattle", &spec, &mut row_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();

            let has_new = row_hashes
                .iter()
                .any(|h| !already_covered.contains(h) && !doc_hashes.contains(h));
            if !has_new {
                continue;
            }
            doc_hashes.extend(row_hashes);
            table_used = true;

            let mut descs = Vec::new();
            if !bdesc.is_empty() {
                descs.push(bdesc);
            }
            if !bdesc_battle.is_empty() && !descs.iter().any(|p| p == &bdesc_battle) {
                descs.push(bdesc_battle);
            }
            let block = format_named_block(&bname, &descs);
            if !block.is_empty() && seen_blocks.insert(block.clone()) {
                blocks.push(block);
                entry_count += 1;
            }
        }
        if table_used {
            source_files.insert(table.baked_path.clone());
        }
    }

    // 2. Remaining shared character tables (pure text, deduplicated, zero raw table names/IDs)
    for stem in claimed {
        if matches!(stem.as_str(), "AvatarMazeBuff" | "AvatarMazeBuffLD") {
            continue;
        }
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let mut table_used = false;
        for row in &table.rows {
            let mut row_hashes = BTreeSet::new();
            let vals = dedup_clean_texts(ctx.extract_all_value_texts_pure(row, &mut row_hashes));
            let has_new = row_hashes
                .iter()
                .any(|h| !already_covered.contains(h) && !doc_hashes.contains(h));
            if !has_new || vals.is_empty() {
                continue;
            }
            doc_hashes.extend(row_hashes);
            table_used = true;
            let block = if vals.len() >= 2 {
                format_named_block(&vals[0], &vals[1..])
            } else {
                vals[0].clone()
            };
            if !block.is_empty() && seen_blocks.insert(block.clone()) {
                blocks.push(block);
                entry_count += 1;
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
        .lookup_atlas_name(ATLAS_CHARACTERS_ID, &mut doc_hashes)
        .unwrap_or_default();
    let body = blocks.join("\n\n");
    Some(
        Document::new(
            "characters/common",
            Category::Characters,
            "reference",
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

fn format_named_block(name: &str, paras: &[String]) -> String {
    let mut lines = Vec::new();
    if !name.is_empty() {
        lines.push(format!("## {name}"));
    }
    for p in paras {
        if !p.is_empty() && p != name {
            lines.push(p.clone());
        }
    }
    lines.join("\n")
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
    use hsr_text::f64_to_fixpoint_standard;

    #[test]
    fn canonical_damage_and_path_enums_match_design_spec() {
        assert_eq!(canonical_damage_type_enum(1), "Physical");
        assert_eq!(canonical_damage_type_enum(4), "Ice");
        assert_eq!(canonical_damage_type_enum(32), "Quantum");
        assert_eq!(canonical_damage_type_enum(64), "Imaginary");
        assert_eq!(canonical_path_enum(6), "Knight");
        assert_eq!(canonical_path_enum(8), "Memory");
        assert_eq!(canonical_path_enum(9), "Elation");
    }

    #[test]
    fn skill_level_bounds_cap_basic_at_6_and_ult_at_10() {
        let make_row = |attack_type: i64, lv: i64, dmg: f64| -> Value {
            Value::Obj(vec![
                ("AttackType".to_owned(), Value::Int(attack_type)),
                ("Level".to_owned(), Value::Int(lv)),
                (
                    "ParamList".to_owned(),
                    Value::List(vec![Value::FixPoint(f64_to_fixpoint_standard(dmg))]),
                ),
            ])
        };

        let basic_rows: Vec<Value> = (1..=10)
            .map(|lv| make_row(1, lv, 0.5 + 0.1 * (lv - 1) as f64))
            .collect();
        let basic_refs: Vec<(&Value, &str)> = basic_rows.iter().map(|r| (r, "p")).collect();
        let (min_lv, min_p, max_lv, max_p) = pick_skill_level_bounds(&basic_refs, false);
        assert_eq!(min_lv, 1);
        assert_eq!(max_lv, 6);
        assert_ne!(min_p, max_p);

        let ult_rows: Vec<Value> = (1..=15)
            .map(|lv| make_row(3, lv, 1.0 + 0.1 * (lv - 1) as f64))
            .collect();
        let ult_refs: Vec<(&Value, &str)> = ult_rows.iter().map(|r| (r, "p")).collect();
        let (min_lv, _, max_lv, _) = pick_skill_level_bounds(&ult_refs, false);
        assert_eq!(min_lv, 1);
        assert_eq!(max_lv, 10);

        let sv_rows: Vec<Value> = (1..=10)
            .map(|lv| make_row(12, lv, 0.2 + 0.04 * (lv - 1) as f64))
            .collect();
        let sv_refs: Vec<(&Value, &str)> = sv_rows.iter().map(|r| (r, "p")).collect();
        let (min_lv, _, max_lv, _) = pick_skill_level_bounds(&sv_refs, true);
        assert_eq!(min_lv, 1);
        assert_eq!(max_lv, 6);
    }

    #[test]
    fn extra_effect_config_not_claimed_by_characters() {
        assert!(!is_character_table("ExtraEffectConfig"));
        assert!(is_character_table("AvatarConfig"));
        assert!(is_character_table("AvatarConfigLD"));
        assert!(is_character_table("AvatarExRankConfig"));
        assert!(is_character_table("StoryAtlas"));
        assert!(is_character_table("StoryAtlasTextmap"));
        assert!(is_character_table("VoiceAtlas"));
    }

    #[test]
    fn skill_heading_uses_native_delimiters() {
        assert_eq!(
            format_skill_heading("開幕", "通常攻撃", "単体攻撃", Language::Jp),
            "開幕（通常攻撃・単体攻撃）"
        );
        assert_eq!(
            format_skill_heading("Opening", "Basic ATK", "Single Target", Language::En),
            "Opening (Basic ATK / Single Target)"
        );
    }
}
