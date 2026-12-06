//! Category 16: `system_and_ui/` — Achievements (per official `AchievementSeries`), tutorials
//! (per `TutorialGuideGroup` with fixed `TutorialGuideIDList` join + sharded talks + Strategic
//! Training), per-mail documents (`mails/{mail_id}`), loading tips, sharded dailies/quests,
//! shops/gacha, UI/errors/`TextJoin`, v4.8+ `extra_tables/`, and pure-payload residual `TextMap`
//! shards (`residual_textmap_NN`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::BuildHasher;

use hsr_designdata::Value;
use hsr_text::ParamSpec;
use serde_json::json;

use crate::context::{LangContext, extract_struct_fixpoint_growth_params, value_to_text_hash64};
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Maximum number of uncovered `TextMap` keys emitted per `residual_textmap_{nn}` shard (`02` §5).
pub const RESIDUAL_SHARD_SIZE: usize = 2_000;

const CATALOG_SHARD_SIZE: usize = 500;
const TUTORIAL_TALK_SHARD_SIZE: usize = 300;

/// Extracts all structured documents for `system_and_ui/`.
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let mut docs: Vec<Document> = Vec::new();

    // 1. Achievements (`system_and_ui/achievements/{series_id}` + `team_towers`)
    docs.extend(extract_achievements(ctx));

    // 2. Tutorials (`system_and_ui/tutorials/{group_id}` + sharded talks + strategic training)
    docs.extend(extract_tutorials(ctx));

    // 3. Loading tips (`system_and_ui/loading_tips`)
    docs.extend(extract_loading_tips(ctx));

    // 4. System mails (1 file per non-empty mail: `system_and_ui/mails/{mail_id}`)
    docs.extend(extract_mails(ctx));

    // 5. Dailies & quests (`system_and_ui/dailies_and_quests*`)
    docs.extend(extract_dailies_and_quests(ctx));

    // 6. Shops & gacha (`system_and_ui/shops_and_gacha*`)
    docs.extend(extract_shops_and_gacha(ctx));

    // 7. UI, errors & TextJoin (`system_and_ui/ui_and_errors*`)
    docs.extend(extract_ui_and_errors(ctx));

    // 8. v4.8+ Catch-all for ANY remaining unclaimed text-referencing ExcelOutput tables
    docs.extend(extract_extra_tables(ctx));

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

/// Captures every `TextMap` `u64 hash64` key not covered by structured categories `1..=16`
/// into deterministic `system_and_ui/residual_textmap_{nn}` shards (`2,000` keys per shard,
/// sorted in ascending `u64 hash64` order) so full extraction achieves 100.00% coverage.
///
/// Emits ONLY pure rendered `TextMap` strings in `.txt` (zero synthetic headers or hex IDs)
/// and sets `title: ""` in `.txt.metadata.json`.
pub fn extract_residual<S: BuildHasher>(
    ctx: &LangContext<'_>,
    covered_hash64: &HashSet<u64, S>,
) -> Result<Vec<Document>, ExtractError> {
    let mut residual_keys: Vec<u64> = ctx
        .textmap()
        .keys()
        .filter(|h| !covered_hash64.contains(h))
        .collect();
    residual_keys.sort_unstable();

    if residual_keys.is_empty() {
        return Ok(Vec::new());
    }

    let source_path = format!(
        "BakedConfig/ExcelOutput/Textmap_{}.bytes",
        ctx.language().as_code()
    );
    let mut docs = Vec::with_capacity(residual_keys.len().div_ceil(RESIDUAL_SHARD_SIZE));

    for (shard_idx, chunk) in residual_keys.chunks(RESIDUAL_SHARD_SIZE).enumerate() {
        let mut doc_hashes = BTreeSet::new();
        let mut body = String::with_capacity(chunk.len() * 64);

        for &h64 in chunk {
            let rendered = if h64 == 0 {
                doc_hashes.insert(0);
                ctx.textmap()
                    .get_text(0)
                    .map(|raw| ctx.render_raw(raw, &mut doc_hashes))
                    .unwrap_or_default()
            } else {
                ctx.resolve_hash(h64, &mut doc_hashes).unwrap_or_default()
            };
            let trimmed = rendered.trim();
            if !trimmed.is_empty() {
                let _ = writeln!(body, "{trimmed}");
            }
        }

        let first = chunk.first().copied().unwrap_or(0);
        let last = chunk.last().copied().unwrap_or(0);
        let doc = Document::new(
            format!("system_and_ui/residual_textmap_{shard_idx:02}"),
            Category::SystemAndUi,
            "residual_textmap",
            "",
            body,
        )
        .with_source_file(&source_path)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({
            "shard_index": shard_idx,
        }))
        .with_details(json!({
            "subsystem": "residual_textmap",
            "shard_index": shard_idx,
            "hash64_range": [format!("0x{first:016x}"), format!("0x{last:016x}")],
            "entry_count": chunk.len(),
        }));

        docs.push(doc);
    }

    Ok(docs)
}

// ---------------------------------------------------------------------------
// 1. Achievements (1 file per official AchievementSeries + TeamTowersAchievement)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_achievements(ctx: &LangContext<'_>) -> Vec<Document> {
    let ach_tables = claim_matching_tables(ctx, |stem| {
        stem.starts_with("Achievement") || stem == "TeamTowersAchievement"
    });
    if ach_tables.is_empty() {
        return Vec::new();
    }

    let mut series_rows: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("AchievementSeries") {
        if let Some(sid) = first_i64(row, &["SeriesID", "ID"]) {
            series_rows.insert(sid, row);
        }
    }

    let mut by_series: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("AchievementData") {
        let sid = first_i64(row, &["SeriesID"]).unwrap_or(0);
        by_series.entry(sid).or_default().push(row);
    }
    for rows in by_series.values_mut() {
        rows.sort_by_key(|r| {
            (
                first_i64(r, &["Priority", "SortID"]).unwrap_or(i64::MAX),
                first_i64(r, &["AchievementID", "ID"]).unwrap_or(0),
            )
        });
    }

    let mut all_series_ids: BTreeSet<i64> = BTreeSet::new();
    all_series_ids.extend(series_rows.keys().copied());
    all_series_ids.extend(by_series.keys().copied());

    let mut docs = Vec::new();
    for sid in all_series_ids {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();

        let title = series_rows
            .get(&sid)
            .and_then(|srow| {
                if let Some(p) = ctx.repo().baked_path("AchievementSeries") {
                    source_files.insert(p.to_owned());
                }
                let t = resolve_first_text(
                    ctx,
                    srow,
                    &["SeriesTitle", "Title", "Name"],
                    &mut doc_hashes,
                );
                let _ = ctx.extract_all_value_texts_pure(srow, &mut doc_hashes);
                t
            })
            .unwrap_or_default();

        let arows = by_series.get(&sid).map_or(&[][..], Vec::as_slice);
        let mut blocks = Vec::new();
        for row in arows {
            let params = ctx.find_sibling_numeric_params(row);
            let atitle = resolve_with_f64_params(
                ctx,
                row,
                &["AchievementTitle", "Title", "Name"],
                &params,
                &mut doc_hashes,
            )
            .unwrap_or_default();
            let adesc = resolve_with_f64_params(
                ctx,
                row,
                &["AchievementDesc", "Desc"],
                &params,
                &mut doc_hashes,
            )
            .unwrap_or_default();
            let hide_desc = resolve_with_f64_params(
                ctx,
                row,
                &["HideAchievementDesc"],
                &params,
                &mut doc_hashes,
            )
            .filter(|s| s != &adesc)
            .unwrap_or_default();

            let mut extras = Vec::new();
            for text in ctx.extract_all_value_texts_pure(row, &mut doc_hashes) {
                if text != atitle && text != adesc && text != hide_desc && !extras.contains(&text) {
                    extras.push(text);
                }
            }

            if atitle.is_empty() && adesc.is_empty() && hide_desc.is_empty() && extras.is_empty() {
                continue;
            }
            let mut block = String::new();
            if !atitle.is_empty()
                && (!adesc.is_empty() || !hide_desc.is_empty() || !extras.is_empty())
            {
                let _ = writeln!(block, "## {atitle}");
            } else if !atitle.is_empty() {
                let _ = writeln!(block, "{atitle}");
            }
            if !adesc.is_empty() {
                let _ = writeln!(block, "{adesc}");
            }
            if !hide_desc.is_empty() {
                let _ = writeln!(block, "{hide_desc}");
            }
            for ex in extras {
                let _ = writeln!(block, "{ex}");
            }
            blocks.push(block.trim_end().to_owned());
        }

        if blocks.is_empty() || doc_hashes.is_empty() {
            continue;
        }
        if let Some(p) = ctx.repo().baked_path("AchievementData") {
            source_files.insert(p.to_owned());
        }

        docs.push(
            Document::new(
                format!("system_and_ui/achievements/{sid}"),
                Category::SystemAndUi,
                "achievements",
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "series_id": sid }))
            .with_details(json!({
                "subsystem": "achievements",
                "series_id": sid,
                "entry_count": blocks.len(),
            })),
        );
    }

    // TeamTowersAchievement + any extra Achievement* tables -> `achievements/team_towers`
    let extra_ach: Vec<&str> = ach_tables
        .iter()
        .map(String::as_str)
        .filter(|&s| s != "AchievementSeries" && s != "AchievementData")
        .collect();
    if !extra_ach.is_empty() {
        let mut title_hashes = BTreeSet::new();
        let tt_title = ctx
            .lookup_activity_title(50_114, &mut title_hashes)
            .unwrap_or_default();
        let mut extra_docs = build_sharded_pure_catalog_docs(
            ctx,
            "system_and_ui/achievements/team_towers",
            "achievements",
            &tt_title,
            "achievements",
            &extra_ach,
            CATALOG_SHARD_SIZE,
        );
        if let Some(first_doc) = extra_docs.first_mut() {
            first_doc.referenced_hash64.extend(title_hashes);
        }
        docs.extend(extra_docs);
    }

    docs
}

// ---------------------------------------------------------------------------
// 2. Tutorials (FIXED `TutorialGuideIDList` join -> 1 file per TutorialGuideGroup!)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_tutorials(ctx: &LangContext<'_>) -> Vec<Document> {
    let tut_tables = claim_matching_tables(ctx, |stem| {
        stem.starts_with("Tutorial")
            || stem.starts_with("GuideChallenge")
            || stem.starts_with("GuideRogue")
            || stem.starts_with("BattleCollege")
    });

    let b1_tutorial_paths: Vec<String> = ctx
        .repo()
        .iter_paths_with_prefix("Config/Level/Tutorial/")
        .into_iter()
        .map(str::to_owned)
        .collect();

    if tut_tables.is_empty() && b1_tutorial_paths.is_empty() {
        return Vec::new();
    }

    let mut guide_data: HashMap<i64, &Value> = HashMap::new();
    for row in ctx.repo().rows("TutorialGuideData") {
        if let Some(id) = first_i64(row, &["ID", "GuideDataID"]) {
            guide_data.insert(id, row);
        }
    }

    let mut talk_data: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("TutorialGuideTalkData") {
        if let Some(id) = first_i64(row, &["ID", "TalkDataID"]) {
            talk_data.insert(id, row);
        }
    }

    let mut used_guide_data: HashSet<i64> = HashSet::new();
    let mut docs = Vec::new();

    // 2a. 1 clean file per TutorialGuideGroup (`system_and_ui/tutorials/{group_id}`)
    let mut groups: Vec<(i64, &Value)> = ctx
        .repo()
        .rows("TutorialGuideGroup")
        .iter()
        .filter_map(|row| Some((first_i64(row, &["GroupID", "ID"])?, row)))
        .collect();
    groups.sort_by_key(|(gid, _)| *gid);

    let mut seen_gids = HashSet::new();
    for (gid, grow) in groups {
        if !seen_gids.insert(gid) {
            continue;
        }
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = ctx.repo().baked_path("TutorialGuideGroup") {
            source_files.insert(p.to_owned());
        }

        let gtype = first_i64(grow, &["TutorialType", "TutorialGuideType", "Type"]);
        let title = resolve_first_text(
            ctx,
            grow,
            &["MessageText", "Title", "Name"],
            &mut doc_hashes,
        )
        .unwrap_or_default();

        // FIX: v4.7 field is `TutorialGuideIDList` (with fallback to `OrderIDList`)!
        let mut page_texts: Vec<String> = Vec::new();
        let mut used_data = false;
        let page_id_list = grow
            .field("TutorialGuideIDList")
            .or_else(|| grow.field("OrderIDList"))
            .and_then(Value::as_list);

        if let Some(id_list) = page_id_list {
            for item in id_list {
                let Some(did) = item.as_i64() else {
                    continue;
                };
                let Some(drow) = guide_data.get(&did) else {
                    continue;
                };
                used_guide_data.insert(did);
                let mut page_parts = Vec::new();
                if let Some(desc) =
                    resolve_first_text(ctx, drow, &["DescText", "Desc", "Text"], &mut doc_hashes)
                {
                    page_parts.push(desc);
                }
                for text in ctx.extract_all_value_texts_pure(drow, &mut doc_hashes) {
                    if !page_parts.contains(&text) {
                        page_parts.push(text);
                    }
                }
                if !page_parts.is_empty() {
                    used_data = true;
                    let joined = page_parts.join("\n");
                    if !page_texts.contains(&joined) {
                        page_texts.push(joined);
                    }
                }
            }
        }

        for text in ctx.extract_all_value_texts_pure(grow, &mut doc_hashes) {
            if text != title && !page_texts.contains(&text) {
                page_texts.push(text);
            }
        }

        // Skip hollow groups with zero page/body prose
        if page_texts.is_empty() || doc_hashes.is_empty() {
            continue;
        }
        if used_data && let Some(p) = ctx.repo().baked_path("TutorialGuideData") {
            source_files.insert(p.to_owned());
        }

        docs.push(
            Document::new(
                format!("system_and_ui/tutorials/{gid}"),
                Category::SystemAndUi,
                "tutorials",
                title,
                page_texts.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "tutorial_group_id": gid }))
            .with_details(json!({
                "subsystem": "tutorials",
                "tutorial_group_id": gid,
                "tutorial_type_id": gtype,
                "page_count": page_texts.len(),
            })),
        );
    }

    // 2b. B1 Tutorial scripts + TutorialGuideTalkData + any unreferenced TutorialGuideData (sharded!)
    docs.extend(build_sharded_tutorial_talks(
        ctx,
        &b1_tutorial_paths,
        &talk_data,
        &guide_data,
        &used_guide_data,
    ));

    // 2c. Strategic Training (`BattleCollege*` relocated cleanly into `tutorials/strategic_training`)
    let bc_tables: Vec<&str> = tut_tables
        .iter()
        .map(String::as_str)
        .filter(|s| s.starts_with("BattleCollege"))
        .collect();
    if !bc_tables.is_empty() {
        let mut h = BTreeSet::new();
        let bc_title = ctx
            .resolve_hash(8_193_397_947_177_275_613, &mut h)
            .unwrap_or_default();
        let mut bc_docs = build_sharded_pure_catalog_docs(
            ctx,
            "system_and_ui/tutorials/strategic_training",
            "tutorials",
            &bc_title,
            "tutorials",
            &bc_tables,
            CATALOG_SHARD_SIZE,
        );
        if let Some(first_doc) = bc_docs.first_mut() {
            first_doc.referenced_hash64.extend(h);
        }
        docs.extend(bc_docs);
    }

    // 2d. Remaining GuideChallenge*, GuideRogue*, Tutorial* tables
    let remaining_tut: Vec<&str> = tut_tables
        .iter()
        .map(String::as_str)
        .filter(|&s| {
            !s.starts_with("BattleCollege")
                && !matches!(
                    s,
                    "TutorialData"
                        | "TutorialGuideData"
                        | "TutorialGuideTalkData"
                        | "TutorialGuideGroup"
                        | "TutorialGuideType"
                )
        })
        .collect();
    if !remaining_tut.is_empty() {
        docs.extend(build_sharded_pure_catalog_docs(
            ctx,
            "system_and_ui/tutorials/guides",
            "tutorials",
            "",
            "tutorials",
            &remaining_tut,
            CATALOG_SHARD_SIZE,
        ));
    }

    docs
}

#[allow(clippy::too_many_lines)]
fn build_sharded_tutorial_talks(
    ctx: &LangContext<'_>,
    b1_paths: &[String],
    talk_data: &BTreeMap<i64, &Value>,
    guide_data: &HashMap<i64, &Value>,
    used_guide_data: &HashSet<i64>,
) -> Vec<Document> {
    struct TalkChunk {
        block: String,
        hashes: BTreeSet<u64>,
        sources: BTreeSet<String>,
    }

    let mut all_b1: BTreeSet<String> = b1_paths.iter().cloned().collect();
    for row in ctx.repo().rows("TutorialData") {
        if let Some(json_p) = first_str(row, &["TutorialJsonPath", "JsonPath"])
            && let Some(baked) = ctx.repo().resolve_json_to_baked_path(json_p)
        {
            all_b1.insert(baked);
        }
    }

    let mut used_talk_ids = HashSet::new();
    let mut chunks: Vec<TalkChunk> = Vec::new();
    let mut seen_blocks: HashMap<String, usize> = HashMap::new();

    for path in &all_b1 {
        let Ok(Some(val)) = ctx.repo().decode_config_shared(path) else {
            continue;
        };
        let mut local_hashes = BTreeSet::new();
        let mut sources = BTreeSet::new();
        let mut talk_ids = Vec::new();
        collect_tutorial_talk_ids(&val, &mut talk_ids);
        let mut lines = Vec::new();
        let mut seen = HashSet::new();
        let mut used_td = false;

        for tid in talk_ids {
            if let Some(trow) = talk_data.get(&tid) {
                used_talk_ids.insert(tid);
                if let Some(text) = resolve_first_text(
                    ctx,
                    trow,
                    &["TalkDataText", "DescText", "Text"],
                    &mut local_hashes,
                ) && seen.insert(text.clone())
                {
                    used_td = true;
                    lines.push(text);
                }
            }
        }
        for text in ctx.extract_all_value_texts_pure(&val, &mut local_hashes) {
            if !text.is_empty() && seen.insert(text.clone()) {
                lines.push(text);
            }
        }
        if lines.is_empty() || local_hashes.is_empty() {
            continue;
        }
        sources.insert(path.clone());
        if used_td && let Some(p) = ctx.repo().baked_path("TutorialGuideTalkData") {
            sources.insert(p.to_owned());
        }
        let block = lines.join("\n");
        if let Some(&idx) = seen_blocks.get(&block) {
            chunks[idx].hashes.extend(local_hashes);
            chunks[idx].sources.extend(sources);
        } else {
            seen_blocks.insert(block.clone(), chunks.len());
            chunks.push(TalkChunk {
                block,
                hashes: local_hashes,
                sources,
            });
        }
    }

    // Remaining TutorialGuideTalkData rows not hit via B1
    let td_baked = ctx.repo().baked_path("TutorialGuideTalkData");
    for (&tid, &trow) in talk_data {
        if used_talk_ids.contains(&tid) {
            continue;
        }
        let mut local_hashes = BTreeSet::new();
        let Some(block) = render_pure_row(ctx, trow, &mut local_hashes) else {
            continue;
        };
        if local_hashes.is_empty() {
            continue;
        }
        let mut sources = BTreeSet::new();
        if let Some(p) = td_baked {
            sources.insert(p.to_owned());
        }
        if let Some(&idx) = seen_blocks.get(&block) {
            chunks[idx].hashes.extend(local_hashes);
            chunks[idx].sources.extend(sources);
        } else {
            seen_blocks.insert(block.clone(), chunks.len());
            chunks.push(TalkChunk {
                block,
                hashes: local_hashes,
                sources,
            });
        }
    }

    // Remaining TutorialGuideData rows not referenced by any TutorialGuideGroup
    let gd_baked = ctx.repo().baked_path("TutorialGuideData");
    let mut unref_data: Vec<(i64, &Value)> = guide_data
        .iter()
        .filter(|(id, _)| !used_guide_data.contains(id))
        .map(|(&id, &row)| (id, row))
        .collect();
    unref_data.sort_by_key(|(id, _)| *id);
    for (_, drow) in unref_data {
        let mut local_hashes = BTreeSet::new();
        let Some(block) = render_pure_row(ctx, drow, &mut local_hashes) else {
            continue;
        };
        if local_hashes.is_empty() {
            continue;
        }
        let mut sources = BTreeSet::new();
        if let Some(p) = gd_baked {
            sources.insert(p.to_owned());
        }
        if let Some(&idx) = seen_blocks.get(&block) {
            chunks[idx].hashes.extend(local_hashes);
            chunks[idx].sources.extend(sources);
        } else {
            seen_blocks.insert(block.clone(), chunks.len());
            chunks.push(TalkChunk {
                block,
                hashes: local_hashes,
                sources,
            });
        }
    }

    // Direct texts on TutorialData if any
    if let Some(table) = ctx.repo().table("TutorialData") {
        for row in &table.rows {
            let mut local_hashes = BTreeSet::new();
            let Some(block) = render_pure_row(ctx, row, &mut local_hashes) else {
                continue;
            };
            if local_hashes.is_empty() {
                continue;
            }
            let mut sources = BTreeSet::new();
            sources.insert(table.baked_path.clone());
            if let Some(&idx) = seen_blocks.get(&block) {
                chunks[idx].hashes.extend(local_hashes);
                chunks[idx].sources.extend(sources);
            } else {
                seen_blocks.insert(block.clone(), chunks.len());
                chunks.push(TalkChunk {
                    block,
                    hashes: local_hashes,
                    sources,
                });
            }
        }
    }

    if chunks.is_empty() {
        return Vec::new();
    }

    let mut docs = Vec::new();
    let multi = chunks.len() > TUTORIAL_TALK_SHARD_SIZE;
    for (shard_idx, slice) in chunks.chunks(TUTORIAL_TALK_SHARD_SIZE).enumerate() {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut blocks = Vec::with_capacity(slice.len());
        for c in slice {
            doc_hashes.extend(c.hashes.iter().copied());
            source_files.extend(c.sources.iter().cloned());
            blocks.push(c.block.as_str());
        }
        if doc_hashes.is_empty() {
            continue;
        }
        let rel_path = if multi {
            format!("system_and_ui/tutorials/talks_{shard_idx:02}")
        } else {
            "system_and_ui/tutorials/talks".to_owned()
        };
        docs.push(
            Document::new(
                rel_path,
                Category::SystemAndUi,
                "tutorials",
                "",
                blocks.join("\n\n---\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "tutorial_group": "talks", "shard_index": shard_idx }))
            .with_details(json!({
                "subsystem": "tutorials",
                "shard_index": shard_idx,
                "entry_count": slice.len(),
            })),
        );
    }

    docs
}

fn collect_tutorial_talk_ids(val: &Value, out: &mut Vec<i64>) {
    match val {
        Value::Obj(fields) => {
            for f in ["TalkDataID", "GuideTalkID", "TutorialGuideTalkID"] {
                if let Some(id) = val.field(f).and_then(Value::as_i64)
                    && id > 0
                {
                    out.push(id);
                }
            }
            for (k, v) in fields {
                if k != "$type" && k != "$type_id" {
                    collect_tutorial_talk_ids(v, out);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                collect_tutorial_talk_ids(item, out);
            }
        }
        Value::Map(entries) => {
            for (_, v) in entries {
                collect_tutorial_talk_ids(v, out);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 3. Loading Tips
// ---------------------------------------------------------------------------

fn extract_loading_tips(ctx: &LangContext<'_>) -> Vec<Document> {
    let tables = claim_matching_tables(ctx, |stem| {
        stem == "LoadingDesc" || stem.starts_with("LoadingTips") || stem.starts_with("Loading")
    });
    let refs: Vec<&str> = tables.iter().map(String::as_str).collect();
    build_sharded_pure_catalog_docs(
        ctx,
        "system_and_ui/loading_tips",
        "loading_tips",
        "",
        "loading_tips",
        &refs,
        CATALOG_SHARD_SIZE,
    )
}

// ---------------------------------------------------------------------------
// 4. Mails (1 file per non-empty mail: `system_and_ui/mails/{mail_id}`)
// ---------------------------------------------------------------------------

fn extract_mails(ctx: &LangContext<'_>) -> Vec<Document> {
    let tables = claim_matching_tables(ctx, |stem| {
        stem.starts_with("SysMail") || stem.starts_with("MailConfig") || stem.starts_with("Mail")
    });
    if tables.is_empty() {
        return Vec::new();
    }

    let mut docs = Vec::new();
    let mut handled_stems = HashSet::new();
    let mut emitted_ids = HashSet::new();

    for stem in ["SysMailConfig", "MailConfig"] {
        let Some(table) = ctx.repo().table(stem) else {
            continue;
        };
        handled_stems.insert(stem);
        let mut rows: Vec<(i64, &Value)> = table
            .rows
            .iter()
            .filter_map(|r| Some((first_i64(r, &["MailID", "ID"])?, r)))
            .collect();
        rows.sort_by_key(|(id, _)| *id);

        for (mid, row) in rows {
            if !emitted_ids.insert(mid) {
                continue;
            }
            let mut doc_hashes = BTreeSet::new();
            let title =
                resolve_first_text(ctx, row, &["MailTitle", "Title", "Name"], &mut doc_hashes)
                    .unwrap_or_default();
            let sender = resolve_first_text(ctx, row, &["MailSender", "Sender"], &mut doc_hashes);
            let detail = resolve_first_text(
                ctx,
                row,
                &["MailDetail", "MailContent", "Detail", "Content"],
                &mut doc_hashes,
            )
            .unwrap_or_default();

            let mut parts = Vec::new();
            if !detail.is_empty() {
                parts.push(detail);
            }
            for (field, text) in ctx.extract_all_value_texts(row, &mut doc_hashes) {
                let leaf = field.rsplit('.').next().unwrap_or(&field);
                if !is_title_field(&field)
                    && leaf != "MailSender"
                    && leaf != "Sender"
                    && text != title
                    && sender.as_deref() != Some(text.as_str())
                    && !parts.contains(&text)
                {
                    parts.push(text);
                }
            }
            if parts.is_empty() && !title.is_empty() {
                parts.push(title.clone());
            }
            if parts.is_empty() || doc_hashes.is_empty() {
                continue;
            }

            docs.push(
                Document::new(
                    format!("system_and_ui/mails/{mid}"),
                    Category::SystemAndUi,
                    "mails",
                    title,
                    parts.join("\n\n"),
                )
                .with_source_file(&table.baked_path)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "mail_id": mid }))
                .with_details(json!({
                    "subsystem": "mails",
                    "mail_id": mid,
                    "sender": sender,
                })),
            );
        }
    }

    let other_mail_tables: Vec<&str> = tables
        .iter()
        .map(String::as_str)
        .filter(|s| !handled_stems.contains(s))
        .collect();
    if !other_mail_tables.is_empty() {
        docs.extend(build_sharded_pure_catalog_docs(
            ctx,
            "system_and_ui/mails/other",
            "mails",
            "",
            "mails",
            &other_mail_tables,
            CATALOG_SHARD_SIZE,
        ));
    }

    docs
}

// ---------------------------------------------------------------------------
// 5. Dailies & Quests, 6. Shops & Gacha
// ---------------------------------------------------------------------------

fn extract_dailies_and_quests(ctx: &LangContext<'_>) -> Vec<Document> {
    let tables = claim_matching_tables(ctx, |stem| {
        stem.starts_with("DailyActive")
            || stem.starts_with("QuestData")
            || stem.starts_with("Guide")
            || stem.starts_with("Expedition")
            || stem.starts_with("BattlePass")
            || stem.starts_with("NamelessHonor")
    });
    let refs: Vec<&str> = tables.iter().map(String::as_str).collect();
    build_sharded_pure_catalog_docs(
        ctx,
        "system_and_ui/dailies_and_quests",
        "dailies_and_quests",
        "",
        "dailies_and_quests",
        &refs,
        CATALOG_SHARD_SIZE,
    )
}

fn extract_shops_and_gacha(ctx: &LangContext<'_>) -> Vec<Document> {
    let tables = claim_matching_tables(ctx, |stem| {
        stem == "ShopConfig"
            || stem == "ShopGoodsConfig"
            || stem == "ShopGoodsPackConfig"
            || stem == "CityShopConfig"
            || stem.starts_with("Shop")
            || stem.starts_with("Gacha")
    });
    let refs: Vec<&str> = tables.iter().map(String::as_str).collect();
    build_sharded_pure_catalog_docs(
        ctx,
        "system_and_ui/shops_and_gacha",
        "shops_and_gacha",
        "",
        "shops_and_gacha",
        &refs,
        CATALOG_SHARD_SIZE,
    )
}

// ---------------------------------------------------------------------------
// 7. UI, Errors & TextJoin (sharded cleanly if >500 entries, single doc when small!)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_ui_and_errors(ctx: &LangContext<'_>) -> Vec<Document> {
    let tables = claim_matching_tables(ctx, |stem| {
        stem == "TextJoinConfig"
            || stem == "TextJoinItem"
            || stem == "AtlasConfig"
            || stem.starts_with("ErrorCode")
            || stem.starts_with("RetCode")
            || stem.starts_with("ConstValue")
            || stem.starts_with("UI")
            || stem.starts_with("Setting")
            || stem.starts_with("System")
            || stem.starts_with("Tips")
            || stem.starts_with("Toast")
            || stem.starts_with("Filter")
            || stem.starts_with("KeyMap")
            || stem.starts_with("MainMenu")
            || stem.starts_with("Menu")
            || stem.starts_with("PomPom")
            || stem.starts_with("Func")
            || stem.starts_with("Unlock")
            || stem.starts_with("Emoji")
            || stem.starts_with("Recommend")
    });
    if tables.is_empty() {
        return Vec::new();
    }

    let mut entries: Vec<CatalogEntry> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();

    // Structured TextJoinConfig + TextJoinItem (including ALL non-default choices, pure text!)
    collect_text_join_entries(ctx, &mut entries, &mut seen);

    for stem in &tables {
        if stem == "TextJoinConfig" || stem == "TextJoinItem" {
            continue;
        }
        collect_table_entries(ctx, stem, &mut entries, &mut seen);
    }

    shard_catalog_entries(
        "system_and_ui/ui_and_errors",
        "ui_and_errors",
        "",
        "ui",
        &entries,
        CATALOG_SHARD_SIZE,
    )
}

fn collect_text_join_entries(
    ctx: &LangContext<'_>,
    entries: &mut Vec<CatalogEntry>,
    seen: &mut HashMap<String, usize>,
) {
    let mut items_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("TextJoinItem") {
        if let Some(id) = first_i64(row, &["TextJoinItemID", "ID"]) {
            items_by_id.insert(id, row);
        }
    }

    let mut cfg_rows: Vec<(i64, &Value)> = ctx
        .repo()
        .rows("TextJoinConfig")
        .iter()
        .filter_map(|r| Some((first_i64(r, &["TextJoinID", "ID"])?, r)))
        .collect();
    cfg_rows.sort_by_key(|(id, _)| *id);

    let cfg_baked = ctx.repo().baked_path("TextJoinConfig");
    let item_baked = ctx.repo().baked_path("TextJoinItem");
    let mut used_items = HashSet::new();

    for (_, crow) in cfg_rows {
        let mut choice_ids = Vec::new();
        if let Some(def_id) = first_i64(crow, &["DefaultItem"]) {
            choice_ids.push(def_id);
        }
        if let Some(list) = crow.field("TextJoinItemList").and_then(Value::as_list) {
            for v in list {
                if let Some(id) = v.as_i64()
                    && !choice_ids.contains(&id)
                {
                    choice_ids.push(id);
                }
            }
        }
        let mut local_hashes = BTreeSet::new();
        let mut rendered_choices = Vec::new();
        for cid in choice_ids {
            if let Some(irow) = items_by_id.get(&cid) {
                used_items.insert(cid);
                if let Some(t) =
                    resolve_first_text(ctx, irow, &["TextJoinText", "Text"], &mut local_hashes)
                    && !rendered_choices.contains(&t)
                {
                    rendered_choices.push(t);
                }
            }
        }
        if !rendered_choices.is_empty() && !local_hashes.is_empty() {
            let block = rendered_choices.join(" / ");
            let mut sources = BTreeSet::new();
            if let Some(p) = cfg_baked {
                sources.insert(p.to_owned());
            }
            if let Some(p) = item_baked {
                sources.insert(p.to_owned());
            }
            push_catalog_entry(
                entries,
                seen,
                block,
                local_hashes,
                sources,
                "TextJoinConfig",
            );
        }
    }

    for (&cid, &irow) in &items_by_id {
        if used_items.contains(&cid) {
            continue;
        }
        let mut local_hashes = BTreeSet::new();
        if let Some(t) = resolve_first_text(ctx, irow, &["TextJoinText", "Text"], &mut local_hashes)
            && !local_hashes.is_empty()
        {
            let mut sources = BTreeSet::new();
            if let Some(p) = item_baked {
                sources.insert(p.to_owned());
            }
            push_catalog_entry(entries, seen, t, local_hashes, sources, "TextJoinItem");
        }
    }
}

// ---------------------------------------------------------------------------
// 8. v4.8+ Catch-All Extra Tables (`system_and_ui/extra_tables/{slug}`)
// ---------------------------------------------------------------------------

fn extract_extra_tables(ctx: &LangContext<'_>) -> Vec<Document> {
    let remaining = ctx.unclaimed_text_table_stems();
    if remaining.is_empty() {
        return Vec::new();
    }

    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for stem in remaining {
        if ctx.is_table_claimed(&stem) {
            continue;
        }
        ctx.claim_table(&stem);
        let slug = derive_extra_table_slug(&stem);
        grouped.entry(slug).or_default().push(stem);
    }

    let mut docs = Vec::new();
    for (slug, stems) in grouped {
        let refs: Vec<&str> = stems.iter().map(String::as_str).collect();
        docs.extend(build_sharded_pure_catalog_docs(
            ctx,
            &format!("system_and_ui/extra_tables/{slug}"),
            "extra_tables",
            "",
            "extra_tables",
            &refs,
            CATALOG_SHARD_SIZE,
        ));
    }

    docs
}

fn derive_extra_table_slug(stem: &str) -> String {
    let words = split_camel_words(stem);
    let mut slug = String::new();
    for (idx, word) in words.iter().take(2).enumerate() {
        let lower = word.to_ascii_lowercase();
        if matches!(lower.as_str(), "config" | "data" | "info" | "table" | "ld") && !slug.is_empty()
        {
            break;
        }
        if idx > 0 && !slug.is_empty() {
            slug.push('_');
        }
        slug.push_str(&lower);
    }
    let sanitized = sanitize_slug(&slug);
    if sanitized.is_empty() {
        "misc".to_owned()
    } else {
        sanitized
    }
}

// ---------------------------------------------------------------------------
// Shared pure-payload catalog & sharding helpers
// ---------------------------------------------------------------------------

struct CatalogEntry {
    block: String,
    hashes: BTreeSet<u64>,
    sources: BTreeSet<String>,
    tables: BTreeSet<String>,
}

fn push_catalog_entry(
    entries: &mut Vec<CatalogEntry>,
    seen: &mut HashMap<String, usize>,
    block: String,
    hashes: BTreeSet<u64>,
    sources: BTreeSet<String>,
    table_name: &str,
) {
    if let Some(&idx) = seen.get(&block) {
        entries[idx].hashes.extend(hashes);
        entries[idx].sources.extend(sources);
        entries[idx].tables.insert(table_name.to_owned());
    } else {
        let mut tables = BTreeSet::new();
        tables.insert(table_name.to_owned());
        seen.insert(block.clone(), entries.len());
        entries.push(CatalogEntry {
            block,
            hashes,
            sources,
            tables,
        });
    }
}

fn build_sharded_pure_catalog_docs(
    ctx: &LangContext<'_>,
    base_rel_path: &str,
    subcategory: &str,
    title: &str,
    subsystem: &str,
    tables: &[&str],
    shard_size: usize,
) -> Vec<Document> {
    let mut entries: Vec<CatalogEntry> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for &stem in tables {
        collect_table_entries(ctx, stem, &mut entries, &mut seen);
    }
    shard_catalog_entries(
        base_rel_path,
        subcategory,
        title,
        subsystem,
        &entries,
        shard_size,
    )
}

fn collect_table_entries(
    ctx: &LangContext<'_>,
    stem: &str,
    entries: &mut Vec<CatalogEntry>,
    seen: &mut HashMap<String, usize>,
) {
    let Some(table) = ctx.repo().table(stem) else {
        return;
    };
    if table.rows.is_empty() {
        return;
    }

    let mut sorted: Vec<(Option<i64>, usize, &Value)> = table
        .rows
        .iter()
        .enumerate()
        .map(|(idx, r)| (extract_primary_i64(r), idx, r))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    for (_, _, row) in sorted {
        let mut local_hashes = BTreeSet::new();
        let block_opt = if stem == "ILBattleAvatarSkill" {
            render_il_battle_skill_row(ctx, row, &mut local_hashes)
        } else {
            render_pure_row(ctx, row, &mut local_hashes)
        };
        let Some(block) = block_opt else {
            continue;
        };
        if local_hashes.is_empty() {
            continue;
        }
        let mut sources = BTreeSet::new();
        sources.insert(table.baked_path.clone());
        push_catalog_entry(entries, seen, block, local_hashes, sources, stem);
    }
}

/// Renders `ILBattleAvatarSkill` expanding struct-wrapped `FixPoint` growth arrays (`ParamList`).
fn render_il_battle_skill_row(
    ctx: &LangContext<'_>,
    row: &Value,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let growth = extract_struct_fixpoint_growth_params(row, "ParamList");
    let Some((mins, maxs)) = growth else {
        return render_pure_row(ctx, row, doc_hashes);
    };
    let max_lv = row
        .field("MaxLevel")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .unwrap_or(10);
    let spec = if mins == maxs {
        ParamSpec::Single(&mins)
    } else {
        ParamSpec::Range {
            min_params: &mins,
            max_params: &maxs,
            min_lv: 1,
            max_lv,
        }
    };

    let fields = row.as_obj()?;
    let mut texts: Vec<(String, String)> = Vec::new();
    for (k, v) in fields {
        if k == "$type" || k == "$type_id" {
            continue;
        }
        if let Some(h64) = value_to_text_hash64(v)
            && let Some(rendered) = ctx.resolve_hash_with_params(h64, &spec, doc_hashes)
            && !rendered.is_empty()
        {
            texts.push((k.clone(), rendered));
        }
    }
    format_pure_field_texts(&texts)
}

fn shard_catalog_entries(
    base_rel_path: &str,
    subcategory: &str,
    title: &str,
    subsystem: &str,
    entries: &[CatalogEntry],
    shard_size: usize,
) -> Vec<Document> {
    if entries.is_empty() {
        return Vec::new();
    }

    let multi = entries.len() > shard_size;
    let mut docs = Vec::new();
    for (shard_idx, chunk) in entries.chunks(shard_size).enumerate() {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut used_tables = BTreeSet::new();
        let mut blocks = Vec::with_capacity(chunk.len());
        for e in chunk {
            doc_hashes.extend(e.hashes.iter().copied());
            source_files.extend(e.sources.iter().cloned());
            used_tables.extend(e.tables.iter().cloned());
            blocks.push(e.block.as_str());
        }
        if doc_hashes.is_empty() {
            continue;
        }
        let rel_path = if multi {
            format!("{base_rel_path}_{shard_idx:02}")
        } else {
            base_rel_path.to_owned()
        };
        docs.push(
            Document::new(
                rel_path,
                Category::SystemAndUi,
                subcategory,
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "subsystem": subsystem, "shard_index": shard_idx }))
            .with_details(json!({
                "subsystem": subsystem,
                "table_names": used_tables.into_iter().collect::<Vec<_>>(),
                "entry_count": chunk.len(),
            })),
        );
    }
    docs
}

fn claim_matching_tables<F>(ctx: &LangContext<'_>, predicate: F) -> Vec<String>
where
    F: Fn(&str) -> bool,
{
    let mut matched = Vec::new();
    for stem in ctx.repo().all_tables_sorted() {
        if !ctx.is_table_claimed(stem) && predicate(stem) {
            ctx.claim_table(stem);
            matched.push(stem.clone());
        }
    }
    matched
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
    format_pure_field_texts(&texts)
}

fn format_pure_field_texts(texts: &[(String, String)]) -> Option<String> {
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
        for (_, val) in texts {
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

fn first_str<'a>(row: &'a Value, fields: &[&str]) -> Option<&'a str> {
    for &f in fields {
        if let Some(s) = row.field(f).and_then(Value::as_str) {
            return Some(s);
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

fn split_camel_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = s.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if c.is_ascii_uppercase() && !cur.is_empty() {
            let prev_lower = chars[i - 1].is_ascii_lowercase();
            let next_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if prev_lower || next_lower {
                words.push(std::mem::take(&mut cur));
            }
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn sanitize_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_us = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    out.trim_matches('_').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_table_slug_derivation_is_ascii_snake_case() {
        assert_eq!(
            derive_extra_table_slug("FutureFeatureConfig"),
            "future_feature"
        );
        assert_eq!(derive_extra_table_slug("WidgetConfig"), "widget");
        assert_eq!(derive_extra_table_slug("NewV48ModeData"), "new_v48");
        assert_eq!(RESIDUAL_SHARD_SIZE, 2_000);
    }
}
