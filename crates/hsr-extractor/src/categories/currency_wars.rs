//! Category 10: `currency_wars/` — Per-role files (`roles/{role_id}` joining front/back skills,
//! ranks, and `GridFightSkillDescMod` -> `GridFightBackSkillExtraDesc`/`FrontSkill` params),
//! per-bonfire events (`bonfires/{id}`), per-trait files (`traits/{id}`), and cleanly sharded
//! augments, items, stages, and misc subsystems with official `ActivityPanel` titles.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use hsr_text::ParamSpec;
use serde_json::json;

use crate::context::{LangContext, extract_fixpoints_from_value, value_to_text_hash64};
use crate::error::ExtractError;
use crate::model::{Category, Document};

const SUBSYSTEM_SHARD_SIZE: usize = 400;

/// Extracts all structured documents for `currency_wars/`.
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let gridfight_tables: Vec<String> = ctx
        .repo()
        .all_tables_sorted()
        .iter()
        .filter(|stem| stem.starts_with("GridFight") && !ctx.is_table_claimed(stem))
        .cloned()
        .collect();

    for stem in &gridfight_tables {
        ctx.claim_table(stem);
    }

    if gridfight_tables.is_empty() {
        return Ok(Vec::new());
    }

    let mut handled_tables: HashSet<String> = HashSet::new();
    let mut docs: Vec<Document> = Vec::new();

    // 1. Per-role files (`currency_wars/roles/{role_id}`)
    docs.extend(extract_roles(ctx, &mut handled_tables));

    // 2. Per-bonfire event files (`currency_wars/bonfires/{event_id}`)
    docs.extend(extract_bonfires(ctx, &mut handled_tables));

    // 3. Per-trait files (`currency_wars/traits/{trait_id}`)
    docs.extend(extract_traits(ctx, &mut handled_tables));

    // 4. Remaining GridFight* tables partitioned cleanly into compact subsystem files
    let mut grouped: BTreeMap<&'static str, Vec<&str>> = BTreeMap::new();
    for stem in &gridfight_tables {
        if handled_tables.contains(stem) {
            continue;
        }
        let slug = classify_remaining_gridfight_table(stem);
        grouped.entry(slug).or_default().push(stem.as_str());
    }

    for (slug, tables) in grouped {
        docs.extend(build_sharded_subsystem_docs(ctx, slug, &tables));
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

fn resolve_currency_wars_title(
    ctx: &LangContext<'_>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> String {
    let title = ctx
        .lookup_activity_title(71_002, doc_hashes)
        .or_else(|| ctx.lookup_activity_title(71_101, doc_hashes))
        .unwrap_or_default();
    if !title.is_empty()
        && let Some(p) = ctx.repo().baked_path("ActivityPanel")
    {
        source_files.insert(p.to_owned());
    }
    title
}

// ---------------------------------------------------------------------------
// 1. Per-Role Extraction (`currency_wars/roles/{role_id}`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_roles(ctx: &LangContext<'_>, handled_tables: &mut HashSet<String>) -> Vec<Document> {
    let role_tables = [
        "GridFightRoleBasicInfo",
        "GridFightRoleBasicInfoOld",
        "GridFightRoleStar",
        "GridFightFrontSkill",
        "GridFightBackBESkillConfig",
        "GridFightBackSkillExtraDesc",
        "GridFightBackRoleRank",
        "GridFightBackRoleExRank",
        "GridFightSkillDescMod",
        "GridFightRoleRemark",
        "GridFightRoleSkillDisplay",
        "GridFightRoleSkillRemark",
        "GridFightRoleSpecSkillRem",
    ];
    for stem in role_tables {
        if ctx.repo().table(stem).is_some() {
            handled_tables.insert(stem.to_owned());
        }
    }

    // AvatarID -> AvatarConfig row (for official localized character name!)
    let mut avatar_rows: HashMap<i64, &Value> = HashMap::new();
    for row in ctx.repo().rows_with_ld("AvatarConfig") {
        if let Some(aid) = first_i64(row, &["AvatarID", "ID"]) {
            avatar_rows.entry(aid).or_insert(row);
        }
    }

    // Index GridFightFrontSkill by SkillID (collapsing Level 1..Max!)
    let mut front_skills_by_id: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightFrontSkill") {
        if let Some(sid) = first_i64(row, &["SkillID", "ID"]) {
            front_skills_by_id.entry(sid).or_default().push(row);
        }
    }
    for rows in front_skills_by_id.values_mut() {
        rows.sort_by_key(|r| first_i64(r, &["Level", "Lv"]).unwrap_or(1));
    }

    // Index GridFightBackBESkillConfig by SkillID
    let mut back_be_by_id: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightBackBESkillConfig") {
        if let Some(sid) = first_i64(row, &["SkillID", "ID"]) {
            back_be_by_id.entry(sid).or_default().push(row);
        }
    }

    // Index GridFightBackSkillExtraDesc by SkillID (also provides ParamList for GridFightSkillDescMod!)
    let mut back_extra_by_id: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightBackSkillExtraDesc") {
        if let Some(sid) = first_i64(row, &["SkillID", "ID"]) {
            back_extra_by_id.entry(sid).or_default().push(row);
        }
    }

    // Index GridFightBackRoleRank & ExRank by RankID
    let mut back_ranks_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightBackRoleRank") {
        if let Some(rid) = first_i64(row, &["RankID", "ID"]) {
            back_ranks_by_id.insert(rid, row);
        }
    }
    let mut back_ex_ranks_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightBackRoleExRank") {
        if let Some(rid) = first_i64(row, &["RankID", "ExRankID", "ID"]) {
            back_ex_ranks_by_id.insert(rid, row);
        }
    }

    // Index GridFightSkillDescMod by ModifySkillID
    let mut desc_mods_by_skill: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightSkillDescMod") {
        if let Some(sid) = first_i64(row, &["ModifySkillID", "SkillID", "ID"]) {
            desc_mods_by_skill.entry(sid).or_default().push(row);
        }
    }

    // Index GridFightRoleStar by role ID
    let mut stars_by_role: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightRoleStar") {
        if let Some(rid) = first_i64(row, &["ID", "RoleID"]) {
            stars_by_role.entry(rid).or_default().push(row);
        }
    }
    for rows in stars_by_role.values_mut() {
        rows.sort_by_key(|r| first_i64(r, &["Star"]).unwrap_or(0));
    }

    // Index role remarks/displays by RoleID / AvatarID / SkillID
    let mut remarks_by_role: BTreeMap<i64, Vec<(&str, &Value)>> = BTreeMap::new();
    let mut unattached_remark_rows: Vec<(&str, &Value)> = Vec::new();
    for stem in [
        "GridFightRoleRemark",
        "GridFightRoleSkillDisplay",
        "GridFightRoleSkillRemark",
        "GridFightRoleSpecSkillRem",
    ] {
        for row in ctx.repo().rows(stem) {
            if let Some(rid) = first_i64(row, &["RoleID", "AvatarID"]) {
                remarks_by_role.entry(rid).or_default().push((stem, row));
            } else {
                unattached_remark_rows.push((stem, row));
            }
        }
    }

    // Collect distinct roles keyed by AvatarID (merging season variants of the same character cleanly!)
    let mut roles_by_avatar: BTreeMap<i64, Vec<(&str, i64, &Value)>> = BTreeMap::new();
    for stem in ["GridFightRoleBasicInfo", "GridFightRoleBasicInfoOld"] {
        for row in ctx.repo().rows(stem) {
            let Some(rid) = first_i64(row, &["ID", "RoleID"]) else {
                continue;
            };
            let aid = first_i64(row, &["AvatarID"]).unwrap_or(rid);
            roles_by_avatar
                .entry(aid)
                .or_default()
                .push((stem, rid, row));
        }
    }

    let mut used_front_skills: HashSet<i64> = HashSet::new();
    let mut used_back_be: HashSet<i64> = HashSet::new();
    let mut used_back_extra: HashSet<i64> = HashSet::new();
    let mut used_ranks: HashSet<i64> = HashSet::new();
    let mut used_ex_ranks: HashSet<i64> = HashSet::new();
    let mut used_desc_mods: HashSet<i64> = HashSet::new();
    let mut used_role_stars: HashSet<i64> = HashSet::new();
    let mut used_remark_keys: HashSet<i64> = HashSet::new();

    let mut docs: Vec<Document> = Vec::new();

    for (avatar_id, role_rows) in &roles_by_avatar {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut blocks: Vec<String> = Vec::new();
        let mut seen_blocks: HashSet<String> = HashSet::new();

        let title = avatar_rows
            .get(avatar_id)
            .and_then(|arow| {
                for p in ctx.repo().baked_paths_with_ld("AvatarConfig") {
                    source_files.insert(p.to_owned());
                }
                resolve_first_text(ctx, arow, &["AvatarName", "Name"], &mut doc_hashes)
            })
            .unwrap_or_default();

        let mut role_ids: BTreeSet<i64> = BTreeSet::new();
        let mut linked_skill_ids: BTreeSet<i64> = BTreeSet::new();
        let mut linked_rank_ids: BTreeSet<i64> = BTreeSet::new();
        let mut trait_ids: BTreeSet<i64> = BTreeSet::new();

        for &(stem, rid, rrow) in role_rows {
            role_ids.insert(rid);
            if let Some(p) = ctx.repo().baked_path(stem) {
                source_files.insert(p.to_owned());
            }
            if let Some(list) = rrow.field("BackendRankList").and_then(Value::as_list) {
                for v in list {
                    if let Some(rk) = v.as_i64() {
                        linked_rank_ids.insert(rk);
                    }
                }
            }
            if let Some(list) = rrow.field("TraitList").and_then(Value::as_list) {
                for v in list {
                    if let Some(tid) = v.as_i64() {
                        trait_ids.insert(tid);
                    }
                }
            }
            for text in ctx.extract_all_value_texts_pure(rrow, &mut doc_hashes) {
                if text != title && seen_blocks.insert(text.clone()) {
                    blocks.push(text);
                }
            }

            // GridFightRoleStar for this role_id
            if let Some(srows) = stars_by_role.get(&rid) {
                used_role_stars.insert(rid);
                if let Some(p) = ctx.repo().baked_path("GridFightRoleStar") {
                    source_files.insert(p.to_owned());
                }
                for &srow in srows {
                    for f in [
                        "SkillOverrideDest",
                        "FrontShowSkillIDList",
                        "BESkillIDList",
                        "BackShowSkillIDList",
                    ] {
                        if let Some(list) = srow.field(f).and_then(Value::as_list) {
                            for v in list {
                                if let Some(sid) = v.as_i64()
                                    && sid > 0
                                {
                                    linked_skill_ids.insert(sid);
                                }
                            }
                        }
                    }
                    for text in ctx.extract_all_value_texts_pure(srow, &mut doc_hashes) {
                        if text != title && seen_blocks.insert(text.clone()) {
                            blocks.push(text);
                        }
                    }
                }
            }
        }

        // Also match skills & ranks belonging to this avatar_id by canonical ID prefix
        let mut candidate_prefixes: HashSet<i64> = HashSet::new();
        candidate_prefixes.insert(*avatar_id);
        for &rid in &role_ids {
            candidate_prefixes.insert(rid);
        }

        for &sid in front_skills_by_id.keys() {
            if matches_avatar_skill_id(sid, &candidate_prefixes) {
                linked_skill_ids.insert(sid);
            }
        }
        for &sid in back_be_by_id.keys() {
            if matches_avatar_skill_id(sid, &candidate_prefixes) {
                linked_skill_ids.insert(sid);
            }
        }
        for &sid in back_extra_by_id.keys() {
            if matches_avatar_skill_id(sid, &candidate_prefixes) {
                linked_skill_ids.insert(sid);
            }
        }
        for &sid in desc_mods_by_skill.keys() {
            if matches_avatar_skill_id(sid, &candidate_prefixes) {
                linked_skill_ids.insert(sid);
            }
        }
        for &rk in back_ranks_by_id.keys() {
            if candidate_prefixes.contains(&(rk / 100)) {
                linked_rank_ids.insert(rk);
            }
        }
        for &rk in back_ex_ranks_by_id.keys() {
            if candidate_prefixes.contains(&(rk / 100)) {
                linked_rank_ids.insert(rk);
            }
        }

        // Render Front Skills (collapsed across levels!)
        for &sid in &linked_skill_ids {
            if let Some(frows) = front_skills_by_id.get(&sid) {
                used_front_skills.insert(sid);
                if let Some(p) = ctx.repo().baked_path("GridFightFrontSkill") {
                    source_files.insert(p.to_owned());
                }
                if let Some(block) = render_multi_level_skill(ctx, frows, &mut doc_hashes)
                    && seen_blocks.insert(block.clone())
                {
                    blocks.push(block);
                }
            }
            if let Some(brows) = back_be_by_id.get(&sid) {
                used_back_be.insert(sid);
                if let Some(p) = ctx.repo().baked_path("GridFightBackBESkillConfig") {
                    source_files.insert(p.to_owned());
                }
                if let Some(block) = render_multi_level_skill(ctx, brows, &mut doc_hashes)
                    && seen_blocks.insert(block.clone())
                {
                    blocks.push(block);
                }
            }
            if let Some(erows) = back_extra_by_id.get(&sid) {
                used_back_extra.insert(sid);
                if let Some(p) = ctx.repo().baked_path("GridFightBackSkillExtraDesc") {
                    source_files.insert(p.to_owned());
                }
                for &erow in erows {
                    if let Some(block) = render_pure_row(ctx, erow, &mut doc_hashes)
                        && seen_blocks.insert(block.clone())
                    {
                        blocks.push(block);
                    }
                }
            }
            if let Some(mrows) = desc_mods_by_skill.get(&sid) {
                used_desc_mods.insert(sid);
                if let Some(p) = ctx.repo().baked_path("GridFightSkillDescMod") {
                    source_files.insert(p.to_owned());
                }
                for &mrow in mrows {
                    if let Some(rendered) = render_skill_desc_mod(
                        ctx,
                        sid,
                        mrow,
                        &back_extra_by_id,
                        &front_skills_by_id,
                        &back_be_by_id,
                        &mut doc_hashes,
                    ) && seen_blocks.insert(rendered.clone())
                    {
                        blocks.push(rendered);
                    }
                }
            }
        }

        // Render Back Ranks & ExRanks (Float[] DescParamList auto-expanded!)
        for &rk in &linked_rank_ids {
            if let Some(&rrow) = back_ranks_by_id.get(&rk) {
                used_ranks.insert(rk);
                if let Some(p) = ctx.repo().baked_path("GridFightBackRoleRank") {
                    source_files.insert(p.to_owned());
                }
                if let Some(block) = render_pure_row(ctx, rrow, &mut doc_hashes)
                    && seen_blocks.insert(block.clone())
                {
                    blocks.push(block);
                }
            }
            if let Some(&erow) = back_ex_ranks_by_id.get(&rk) {
                used_ex_ranks.insert(rk);
                if let Some(p) = ctx.repo().baked_path("GridFightBackRoleExRank") {
                    source_files.insert(p.to_owned());
                }
                if let Some(block) = render_pure_row(ctx, erow, &mut doc_hashes)
                    && seen_blocks.insert(block.clone())
                {
                    blocks.push(block);
                }
            }
        }

        // Role remarks
        for &key in &candidate_prefixes {
            if let Some(rlist) = remarks_by_role.get(&key) {
                used_remark_keys.insert(key);
                for &(stem, rrow) in rlist {
                    if let Some(p) = ctx.repo().baked_path(stem) {
                        source_files.insert(p.to_owned());
                    }
                    if let Some(block) = render_pure_row(ctx, rrow, &mut doc_hashes)
                        && seen_blocks.insert(block.clone())
                    {
                        blocks.push(block);
                    }
                }
            }
        }

        if blocks.is_empty() && !title.is_empty() {
            blocks.push(title.clone());
        }
        if blocks.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        docs.push(
            Document::new(
                format!("currency_wars/roles/{avatar_id}"),
                Category::CurrencyWars,
                "roles",
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "avatar_id": avatar_id }))
            .with_details(json!({
                "avatar_id": avatar_id,
                "role_ids": role_ids.into_iter().collect::<Vec<_>>(),
                "trait_ids": trait_ids.into_iter().collect::<Vec<_>>(),
                "entry_count": blocks.len(),
            })),
        );
    }

    // Collect any remaining unlinked role/skill rows cleanly (zero hash loss!)
    let mut rem_blocks: Vec<(String, BTreeSet<u64>, String)> = Vec::new();
    let mut seen_rem: HashSet<String> = HashSet::new();

    for (&sid, frows) in &front_skills_by_id {
        if used_front_skills.contains(&sid) {
            continue;
        }
        let mut h = BTreeSet::new();
        if let Some(block) = render_multi_level_skill(ctx, frows, &mut h)
            && !h.is_empty()
            && seen_rem.insert(block.clone())
        {
            rem_blocks.push((block, h, "GridFightFrontSkill".to_owned()));
        }
    }
    for (&sid, brows) in &back_be_by_id {
        if used_back_be.contains(&sid) {
            continue;
        }
        let mut h = BTreeSet::new();
        if let Some(block) = render_multi_level_skill(ctx, brows, &mut h)
            && !h.is_empty()
            && seen_rem.insert(block.clone())
        {
            rem_blocks.push((block, h, "GridFightBackBESkillConfig".to_owned()));
        }
    }
    for (&sid, erows) in &back_extra_by_id {
        if used_back_extra.contains(&sid) {
            continue;
        }
        for &erow in erows {
            let mut h = BTreeSet::new();
            if let Some(block) = render_pure_row(ctx, erow, &mut h)
                && !h.is_empty()
                && seen_rem.insert(block.clone())
            {
                rem_blocks.push((block, h, "GridFightBackSkillExtraDesc".to_owned()));
            }
        }
    }
    for (&sid, mrows) in &desc_mods_by_skill {
        if used_desc_mods.contains(&sid) {
            continue;
        }
        for &mrow in mrows {
            let mut h = BTreeSet::new();
            if let Some(rendered) = render_skill_desc_mod(
                ctx,
                sid,
                mrow,
                &back_extra_by_id,
                &front_skills_by_id,
                &back_be_by_id,
                &mut h,
            ) && !h.is_empty()
                && seen_rem.insert(rendered.clone())
            {
                rem_blocks.push((rendered, h, "GridFightSkillDescMod".to_owned()));
            }
        }
    }
    for (&rk, &rrow) in &back_ranks_by_id {
        if used_ranks.contains(&rk) {
            continue;
        }
        let mut h = BTreeSet::new();
        if let Some(block) = render_pure_row(ctx, rrow, &mut h)
            && !h.is_empty()
            && seen_rem.insert(block.clone())
        {
            rem_blocks.push((block, h, "GridFightBackRoleRank".to_owned()));
        }
    }
    for (&rk, &erow) in &back_ex_ranks_by_id {
        if used_ex_ranks.contains(&rk) {
            continue;
        }
        let mut h = BTreeSet::new();
        if let Some(block) = render_pure_row(ctx, erow, &mut h)
            && !h.is_empty()
            && seen_rem.insert(block.clone())
        {
            rem_blocks.push((block, h, "GridFightBackRoleExRank".to_owned()));
        }
    }
    for (&rid, srows) in &stars_by_role {
        if used_role_stars.contains(&rid) {
            continue;
        }
        for &srow in srows {
            let mut h = BTreeSet::new();
            if let Some(block) = render_pure_row(ctx, srow, &mut h)
                && !h.is_empty()
                && seen_rem.insert(block.clone())
            {
                rem_blocks.push((block, h, "GridFightRoleStar".to_owned()));
            }
        }
    }
    for (&key, rlist) in &remarks_by_role {
        if used_remark_keys.contains(&key) {
            continue;
        }
        for &(stem, rrow) in rlist {
            let mut h = BTreeSet::new();
            if let Some(block) = render_pure_row(ctx, rrow, &mut h)
                && !h.is_empty()
                && seen_rem.insert(block.clone())
            {
                rem_blocks.push((block, h, stem.to_owned()));
            }
        }
    }
    for &(stem, rrow) in &unattached_remark_rows {
        let mut h = BTreeSet::new();
        if let Some(block) = render_pure_row(ctx, rrow, &mut h)
            && !h.is_empty()
            && seen_rem.insert(block.clone())
        {
            rem_blocks.push((block, h, stem.to_owned()));
        }
    }

    if !rem_blocks.is_empty() {
        for (shard_idx, chunk) in rem_blocks.chunks(SUBSYSTEM_SHARD_SIZE).enumerate() {
            let mut doc_hashes = BTreeSet::new();
            let mut source_files = BTreeSet::new();
            let mut used_tables = BTreeSet::new();
            let mut body_parts = Vec::with_capacity(chunk.len());
            for (b, h, stem) in chunk {
                doc_hashes.extend(h.iter().copied());
                if let Some(p) = ctx.repo().baked_path(stem) {
                    source_files.insert(p.to_owned());
                }
                used_tables.insert(stem.clone());
                body_parts.push(b.as_str());
            }
            if doc_hashes.is_empty() {
                continue;
            }
            let title = resolve_currency_wars_title(ctx, &mut doc_hashes, &mut source_files);
            let rel_path = if rem_blocks.len() <= SUBSYSTEM_SHARD_SIZE {
                "currency_wars/roles/other_skills".to_owned()
            } else {
                format!("currency_wars/roles/other_skills_{shard_idx:02}")
            };
            docs.push(
                Document::new(
                    rel_path,
                    Category::CurrencyWars,
                    "roles",
                    title,
                    body_parts.join("\n\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "subsystem": "other_skills", "shard_index": shard_idx }))
                .with_details(json!({
                    "table_names": used_tables.into_iter().collect::<Vec<_>>(),
                    "entry_count": chunk.len(),
                })),
            );
        }
    }

    docs
}

fn matches_avatar_skill_id(skill_id: i64, candidate_ids: &HashSet<i64>) -> bool {
    let prefix4 = skill_id / 10_000;
    if candidate_ids.contains(&prefix4) {
        return true;
    }
    let stripped = (skill_id % 10_000_000) / 10_000;
    if stripped > 0 && candidate_ids.contains(&stripped) {
        return true;
    }
    let prefix2 = skill_id / 100;
    candidate_ids.contains(&prefix2)
}

fn render_skill_desc_mod(
    ctx: &LangContext<'_>,
    skill_id: i64,
    mrow: &Value,
    back_extra_by_id: &BTreeMap<i64, Vec<&Value>>,
    front_skills_by_id: &BTreeMap<i64, Vec<&Value>>,
    back_be_by_id: &BTreeMap<i64, Vec<&Value>>,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let h64 = mrow
        .field("ModifySkillDesc")
        .and_then(value_to_text_hash64)?;

    // Join ModifySkillID -> GridFightBackSkillExtraDesc[SkillID].ParamList (fallback FrontSkill / BackBESkill)
    let param_rows: Option<&[&Value]> = back_extra_by_id
        .get(&skill_id)
        .or_else(|| front_skills_by_id.get(&skill_id))
        .or_else(|| back_be_by_id.get(&skill_id))
        .map(Vec::as_slice);

    if let Some(rows) = param_rows {
        let fp_vecs: Vec<Vec<i64>> = rows
            .iter()
            .filter_map(|r| {
                for f in ["ParamList", "SimpleParamList"] {
                    if let Some(val) = r.field(f) {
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
            return ctx
                .resolve_hash_with_params(h64, &ParamSpec::Multi(&slices), doc_hashes)
                .filter(|s| !s.is_empty());
        } else if let Some(single) = fp_vecs.first() {
            return ctx
                .resolve_hash_with_params(h64, &ParamSpec::Single(single), doc_hashes)
                .filter(|s| !s.is_empty());
        }
    }

    ctx.resolve_hash(h64, doc_hashes).filter(|s| !s.is_empty())
}

fn render_multi_level_skill(
    ctx: &LangContext<'_>,
    rows: &[&Value],
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let first = rows.first()?;
    let name = resolve_first_text(ctx, first, &["SkillName", "Name", "Title"], doc_hashes)
        .unwrap_or_default();
    let type_desc = resolve_first_text(ctx, first, &["SkillTypeDesc", "TypeDesc"], doc_hashes)
        .unwrap_or_default();
    let tag = resolve_first_text(ctx, first, &["SkillTag"], doc_hashes).unwrap_or_default();

    let fp_vecs: Vec<Vec<i64>> = rows
        .iter()
        .filter_map(|r| {
            r.field("ParamList")
                .map(extract_fixpoints_from_value)
                .filter(|v| !v.is_empty())
        })
        .collect();

    let desc = first
        .field("SkillDesc")
        .and_then(value_to_text_hash64)
        .and_then(|h| {
            if fp_vecs.len() > 1 {
                let slices: Vec<&[i64]> = fp_vecs.iter().map(Vec::as_slice).collect();
                ctx.resolve_hash_with_params(h, &ParamSpec::Multi(&slices), doc_hashes)
            } else if let Some(single) = fp_vecs.first() {
                ctx.resolve_hash_with_params(h, &ParamSpec::Single(single), doc_hashes)
            } else {
                ctx.resolve_hash(h, doc_hashes)
            }
        })
        .unwrap_or_default();

    // Track SimpleSkillDesc hash without duplicating identical prose
    let simple_fp_vecs: Vec<Vec<i64>> = rows
        .iter()
        .filter_map(|r| {
            r.field("SimpleParamList")
                .map(extract_fixpoints_from_value)
                .filter(|v| !v.is_empty())
        })
        .collect();
    let _simple = first
        .field("SimpleSkillDesc")
        .and_then(value_to_text_hash64)
        .and_then(|h| {
            if simple_fp_vecs.len() > 1 {
                let slices: Vec<&[i64]> = simple_fp_vecs.iter().map(Vec::as_slice).collect();
                ctx.resolve_hash_with_params(h, &ParamSpec::Multi(&slices), doc_hashes)
            } else if let Some(single) = simple_fp_vecs.first() {
                ctx.resolve_hash_with_params(h, &ParamSpec::Single(single), doc_hashes)
            } else {
                ctx.resolve_hash(h, doc_hashes)
            }
        });

    // Also record any remaining level-row text hashes
    for &r in rows.iter().skip(1) {
        let _ = ctx.extract_all_value_texts_pure(r, doc_hashes);
    }

    if name.is_empty() && desc.is_empty() {
        return None;
    }
    let mut out = String::new();
    if !name.is_empty() {
        let _ = writeln!(out, "## {name}");
    }
    let mut tags = Vec::new();
    if !type_desc.is_empty() {
        tags.push(type_desc);
    }
    if !tag.is_empty() && !tags.contains(&tag) {
        tags.push(tag);
    }
    if !tags.is_empty() {
        let _ = writeln!(out, "{}", tags.join(" / "));
    }
    if !desc.is_empty() {
        let _ = writeln!(out, "{desc}");
    }
    Some(out.trim_end().to_owned())
}

// ---------------------------------------------------------------------------
// 2. Per-Bonfire Events (`currency_wars/bonfires/{event_id}`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_bonfires(ctx: &LangContext<'_>, handled_tables: &mut HashSet<String>) -> Vec<Document> {
    for stem in [
        "GridFightBonfireEvent",
        "GridFightBonfireEventDialog",
        "GridFightBonfireEventOption",
    ] {
        if ctx.repo().table(stem).is_some() {
            handled_tables.insert(stem.to_owned());
        }
    }

    let mut dialogs_by_id: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightBonfireEventDialog") {
        if let Some(did) = first_i64(row, &["ID", "DialogID"]) {
            dialogs_by_id.entry(did).or_default().push(row);
        }
    }
    for rows in dialogs_by_id.values_mut() {
        rows.sort_by_key(|r| first_i64(r, &["SentenceID"]).unwrap_or(0));
    }

    let mut options_by_event: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("GridFightBonfireEventOption") {
        if let Some(eid) = first_i64(row, &["EventID"]) {
            options_by_event.entry(eid).or_default().push(row);
        }
    }
    for rows in options_by_event.values_mut() {
        rows.sort_by_key(|r| first_i64(r, &["OptionID"]).unwrap_or(0));
    }

    let mut used_dialogs: HashSet<i64> = HashSet::new();
    let mut used_option_events: HashSet<i64> = HashSet::new();
    let mut docs = Vec::new();

    let mut events: Vec<(i64, &Value)> = ctx
        .repo()
        .rows("GridFightBonfireEvent")
        .iter()
        .filter_map(|r| Some((first_i64(r, &["ID", "EventID"])?, r)))
        .collect();
    events.sort_by_key(|(id, _)| *id);

    for (eid, erow) in events {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = ctx.repo().baked_path("GridFightBonfireEvent") {
            source_files.insert(p.to_owned());
        }

        let title = resolve_first_text(
            ctx,
            erow,
            &["EventCardTitle", "Title", "Name"],
            &mut doc_hashes,
        )
        .unwrap_or_default();
        let desc = resolve_first_text(ctx, erow, &["EventCardDesc", "Desc"], &mut doc_hashes)
            .unwrap_or_default();

        let mut lines: Vec<String> = Vec::new();
        if !desc.is_empty() {
            lines.push(desc);
        }

        if let Some(did) = first_i64(erow, &["DialogID"])
            && let Some(drows) = dialogs_by_id.get(&did)
        {
            used_dialogs.insert(did);
            if let Some(p) = ctx.repo().baked_path("GridFightBonfireEventDialog") {
                source_files.insert(p.to_owned());
            }
            for &drow in drows {
                for text in ctx.extract_all_value_texts_pure(drow, &mut doc_hashes) {
                    lines.push(text);
                }
            }
        }

        if let Some(orows) = options_by_event.get(&eid) {
            used_option_events.insert(eid);
            if let Some(p) = ctx.repo().baked_path("GridFightBonfireEventOption") {
                source_files.insert(p.to_owned());
            }
            for &orow in orows {
                let params = ctx.find_sibling_numeric_params(orow);
                let otitle = if params.is_empty() {
                    resolve_first_text(ctx, orow, &["Title", "Name"], &mut doc_hashes)
                } else {
                    ctx.resolve_field_with_f64_params(orow, "Title", &params, &mut doc_hashes)
                }
                .unwrap_or_default();
                let odesc = if params.is_empty() {
                    resolve_first_text(ctx, orow, &["Desc"], &mut doc_hashes)
                } else {
                    ctx.resolve_field_with_f64_params(orow, "Desc", &params, &mut doc_hashes)
                }
                .unwrap_or_default();
                let choice = match (otitle.is_empty(), odesc.is_empty()) {
                    (false, false) => format!("> {otitle} — {odesc}"),
                    (false, true) => format!("> {otitle}"),
                    (true, false) => format!("> {odesc}"),
                    (true, true) => String::new(),
                };
                if !choice.is_empty() {
                    lines.push(choice);
                }
                if let Some(odid) = first_i64(orow, &["DialogID"])
                    && let Some(drows) = dialogs_by_id.get(&odid)
                {
                    used_dialogs.insert(odid);
                    if let Some(p) = ctx.repo().baked_path("GridFightBonfireEventDialog") {
                        source_files.insert(p.to_owned());
                    }
                    for &drow in drows {
                        for text in ctx.extract_all_value_texts_pure(drow, &mut doc_hashes) {
                            lines.push(text);
                        }
                    }
                }
            }
        }

        if lines.is_empty() && !title.is_empty() {
            lines.push(title.clone());
        }
        if lines.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        docs.push(
            Document::new(
                format!("currency_wars/bonfires/{eid}"),
                Category::CurrencyWars,
                "bonfires",
                title,
                lines.join("\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "bonfire_event_id": eid }))
            .with_details(json!({ "bonfire_event_id": eid })),
        );
    }

    // Any remaining unreferenced bonfire dialogs/options
    let mut rem_hashes = BTreeSet::new();
    let mut rem_sources = BTreeSet::new();
    let mut rem_blocks = Vec::new();
    for (&did, drows) in &dialogs_by_id {
        if used_dialogs.contains(&did) {
            continue;
        }
        let mut lines = Vec::new();
        for &drow in drows {
            lines.extend(ctx.extract_all_value_texts_pure(drow, &mut rem_hashes));
        }
        if !lines.is_empty() {
            if let Some(p) = ctx.repo().baked_path("GridFightBonfireEventDialog") {
                rem_sources.insert(p.to_owned());
            }
            rem_blocks.push(lines.join("\n"));
        }
    }
    for (&eid, orows) in &options_by_event {
        if used_option_events.contains(&eid) {
            continue;
        }
        for &orow in orows {
            if let Some(b) = render_pure_row(ctx, orow, &mut rem_hashes) {
                if let Some(p) = ctx.repo().baked_path("GridFightBonfireEventOption") {
                    rem_sources.insert(p.to_owned());
                }
                rem_blocks.push(b);
            }
        }
    }
    if !rem_blocks.is_empty() && !rem_hashes.is_empty() {
        let title = resolve_currency_wars_title(ctx, &mut rem_hashes, &mut rem_sources);
        docs.push(
            Document::new(
                "currency_wars/bonfires/other",
                Category::CurrencyWars,
                "bonfires",
                title,
                rem_blocks.join("\n\n---\n\n"),
            )
            .with_source_files(rem_sources)
            .with_referenced_hash64(rem_hashes)
            .with_primary_ids(json!({ "subsystem": "bonfires_other" }))
            .with_details(json!({ "entry_count": rem_blocks.len() })),
        );
    }

    docs
}

// ---------------------------------------------------------------------------
// 3. Per-Trait Files (`currency_wars/traits/{trait_id}`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_traits(ctx: &LangContext<'_>, handled_tables: &mut HashSet<String>) -> Vec<Document> {
    let trait_tables = [
        "GridFightTraitBasicInfo",
        "GridFightSubTraitBasicInfo",
        "GridFightTraitLayer",
        "GridFightTraitLayerOld",
        "GridFightTraitEffectLayerPa",
        "GridFightTraitRemark",
        "GridFightTraitMazebuff",
        "GridFightTraitMazebuffPlus",
        "GridFightTraitMazebuffS2",
        "GridFightJadeUniqueTrait",
        "GridFightPhanionUniqueTrait",
    ];
    for stem in trait_tables {
        if ctx.repo().table(stem).is_some() {
            handled_tables.insert(stem.to_owned());
        }
    }

    // Group related trait rows by TraitID
    let mut extras_by_trait: BTreeMap<i64, Vec<(&str, &Value)>> = BTreeMap::new();
    let mut unlinked_rows: Vec<(&str, &Value)> = Vec::new();
    for stem in [
        "GridFightSubTraitBasicInfo",
        "GridFightTraitLayer",
        "GridFightTraitLayerOld",
        "GridFightTraitEffectLayerPa",
        "GridFightTraitRemark",
        "GridFightTraitMazebuff",
        "GridFightTraitMazebuffPlus",
        "GridFightTraitMazebuffS2",
        "GridFightJadeUniqueTrait",
        "GridFightPhanionUniqueTrait",
    ] {
        for row in ctx.repo().rows(stem) {
            if let Some(tid) = first_i64(row, &["TraitID", "MainTraitID"]) {
                extras_by_trait.entry(tid).or_default().push((stem, row));
            } else {
                unlinked_rows.push((stem, row));
            }
        }
    }

    let mut used_trait_ids: HashSet<i64> = HashSet::new();
    let mut docs = Vec::new();

    let mut base_traits: Vec<(i64, &Value)> = ctx
        .repo()
        .rows("GridFightTraitBasicInfo")
        .iter()
        .filter_map(|r| Some((first_i64(r, &["TraitID", "ID"])?, r)))
        .collect();
    base_traits.sort_by_key(|(id, _)| *id);

    for (tid, trow) in base_traits {
        if !used_trait_ids.insert(tid) {
            continue;
        }
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = ctx.repo().baked_path("GridFightTraitBasicInfo") {
            source_files.insert(p.to_owned());
        }

        let title = resolve_first_text(ctx, trow, &["TraitName", "Name", "Title"], &mut doc_hashes)
            .unwrap_or_default();
        let mut blocks = Vec::new();
        let mut seen = HashSet::new();
        for (field, text) in ctx.extract_all_value_texts(trow, &mut doc_hashes) {
            if !is_title_field(&field) && text != title && seen.insert(text.clone()) {
                blocks.push(text);
            }
        }

        if let Some(erows) = extras_by_trait.get(&tid) {
            for &(stem, erow) in erows {
                if let Some(p) = ctx.repo().baked_path(stem) {
                    source_files.insert(p.to_owned());
                }
                if let Some(b) = render_pure_row(ctx, erow, &mut doc_hashes)
                    && seen.insert(b.clone())
                {
                    blocks.push(b);
                }
            }
        }

        if blocks.is_empty() && !title.is_empty() {
            blocks.push(title.clone());
        }
        if blocks.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        docs.push(
            Document::new(
                format!("currency_wars/traits/{tid}"),
                Category::CurrencyWars,
                "traits",
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "trait_id": tid }))
            .with_details(json!({
                "trait_id": tid,
                "entry_count": blocks.len(),
            })),
        );
    }

    // Any remaining unlinked trait rows
    let mut rem_hashes = BTreeSet::new();
    let mut rem_sources = BTreeSet::new();
    let mut rem_blocks = Vec::new();
    let mut seen_rem = HashSet::new();
    for (&tid, erows) in &extras_by_trait {
        if used_trait_ids.contains(&tid) {
            continue;
        }
        for &(stem, erow) in erows {
            if let Some(b) = render_pure_row(ctx, erow, &mut rem_hashes)
                && seen_rem.insert(b.clone())
            {
                if let Some(p) = ctx.repo().baked_path(stem) {
                    rem_sources.insert(p.to_owned());
                }
                rem_blocks.push(b);
            }
        }
    }
    for &(stem, erow) in &unlinked_rows {
        if let Some(b) = render_pure_row(ctx, erow, &mut rem_hashes)
            && seen_rem.insert(b.clone())
        {
            if let Some(p) = ctx.repo().baked_path(stem) {
                rem_sources.insert(p.to_owned());
            }
            rem_blocks.push(b);
        }
    }
    if !rem_blocks.is_empty() && !rem_hashes.is_empty() {
        let title = resolve_currency_wars_title(ctx, &mut rem_hashes, &mut rem_sources);
        docs.push(
            Document::new(
                "currency_wars/traits/other",
                Category::CurrencyWars,
                "traits",
                title,
                rem_blocks.join("\n\n"),
            )
            .with_source_files(rem_sources)
            .with_referenced_hash64(rem_hashes)
            .with_primary_ids(json!({ "subsystem": "traits_other" }))
            .with_details(json!({ "entry_count": rem_blocks.len() })),
        );
    }

    docs
}

// ---------------------------------------------------------------------------
// 4. Remaining Subsystems (augments, items, stages, pet_pals, misc)
// ---------------------------------------------------------------------------

fn classify_remaining_gridfight_table(stem: &str) -> &'static str {
    let lower = stem.to_ascii_lowercase();
    if lower.contains("augment")
        || lower.contains("trait")
        || lower.contains("buff")
        || lower.contains("status")
        || lower.contains("affix")
        || lower.contains("portal")
        || lower.contains("spotlight")
        || lower.contains("talent")
        || lower.contains("hex")
        || lower.contains("strategy")
        || lower.contains("projection")
        || lower.contains("proj")
    {
        "augments"
    } else if lower.contains("equip")
        || lower.contains("item")
        || lower.contains("consumable")
        || lower.contains("orb")
        || lower.contains("goods")
        || lower.contains("shop")
        || lower.contains("forge")
        || lower.contains("craft")
        || lower.contains("coin")
        || lower.contains("currency")
        || lower.contains("supply")
        || lower.contains("present")
        || lower.contains("treasury")
    {
        "items"
    } else if lower.contains("petpal")
        || lower.contains("pray")
        || lower.contains("chimera")
        || lower.contains("bonfire")
        || lower.contains("assistant")
    {
        "companions"
    } else if lower.contains("stage")
        || lower.contains("quest")
        || lower.contains("division")
        || lower.contains("level")
        || lower.contains("monster")
        || lower.contains("enemy")
        || lower.contains("wave")
        || lower.contains("node")
        || lower.contains("season")
        || lower.contains("handbook")
        || lower.contains("score")
        || lower.contains("reward")
        || lower.contains("tutorial")
        || lower.contains("guide")
        || lower.contains("settle")
        || lower.contains("victory")
    {
        "stages"
    } else {
        "misc"
    }
}

fn build_sharded_subsystem_docs(
    ctx: &LangContext<'_>,
    slug: &str,
    tables: &[&str],
) -> Vec<Document> {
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
            if let Some(&idx) = seen.get(&block) {
                entries[idx].hashes.extend(local_hashes);
            } else {
                seen.insert(block.clone(), entries.len());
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

    let mut docs = Vec::new();
    let multi = entries.len() > SUBSYSTEM_SHARD_SIZE;
    for (shard_idx, chunk) in entries.chunks(SUBSYSTEM_SHARD_SIZE).enumerate() {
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
        let title = resolve_currency_wars_title(ctx, &mut doc_hashes, &mut source_files);
        let rel_path = if multi {
            format!("currency_wars/{slug}/{shard_idx:02}")
        } else {
            format!("currency_wars/{slug}")
        };
        docs.push(
            Document::new(
                rel_path,
                Category::CurrencyWars,
                slug,
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "subsystem": slug, "shard_index": shard_idx }))
            .with_details(json!({
                "subsystem": slug,
                "table_names": used_tables.into_iter().collect::<Vec<_>>(),
                "entry_count": chunk.len(),
            })),
        );
    }

    docs
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gridfight_remaining_table_classification() {
        assert_eq!(
            classify_remaining_gridfight_table("GridFightAugment"),
            "augments"
        );
        assert_eq!(
            classify_remaining_gridfight_table("GridFightEquipment"),
            "items"
        );
        assert_eq!(
            classify_remaining_gridfight_table("GridFightItems"),
            "items"
        );
        assert_eq!(
            classify_remaining_gridfight_table("GridFightPetPal"),
            "companions"
        );
        assert_eq!(
            classify_remaining_gridfight_table("GridFightDivisionStage"),
            "stages"
        );
        assert_eq!(
            classify_remaining_gridfight_table("GridFightConstCommon"),
            "misc"
        );
    }
}
