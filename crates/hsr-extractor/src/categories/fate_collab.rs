//! Category 11: `fate_collab/` — Per-Master files (`masters/{id}` joining `FateMaster`,
//! `FateHandbookMaster`, `FateMasterTalk`, `FateAvatarDescription`, and `TalkSentenceConfig`),
//! plus clean files for Noble Phantasms, Command Spells, Traits & Buffs, and Case Board
//! using ONLY official localized `ActivityPanel` / `TextMap` titles.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use serde_json::json;

use crate::context::LangContext;
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Extracts all structured documents for `fate_collab/`.
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let fate_tables: Vec<String> = ctx
        .repo()
        .all_tables_sorted()
        .iter()
        .filter(|stem| stem.starts_with("Fate") && !ctx.is_table_claimed(stem))
        .cloned()
        .collect();

    for stem in &fate_tables {
        ctx.claim_table(stem);
    }

    if fate_tables.is_empty() {
        return Ok(Vec::new());
    }

    let mut talk_sentences: HashMap<i64, &Value> = HashMap::new();
    for row in ctx.repo().rows("TalkSentenceConfig") {
        if let Some(id) = row.field("TalkSentenceID").and_then(Value::as_i64)
            && id != 0
        {
            talk_sentences.insert(id, row);
        }
    }

    let mut handled_tables: HashSet<String> = HashSet::new();
    let mut docs: Vec<Document> = Vec::new();

    // 1. Per-Master files (`fate_collab/masters/{master_id}`)
    docs.extend(extract_masters(ctx, &talk_sentences, &mut handled_tables));

    // 2. Remaining Fate* tables cleanly grouped into 4 compact subsystem files
    let mut grouped: BTreeMap<&'static str, Vec<&str>> = BTreeMap::new();
    for stem in &fate_tables {
        if handled_tables.contains(stem) {
            continue;
        }
        let slug = classify_fate_table(stem);
        grouped.entry(slug).or_default().push(stem.as_str());
    }

    for (slug, tables) in grouped {
        if let Some(doc) = build_subsystem_doc(ctx, slug, &tables, &talk_sentences) {
            docs.push(doc);
        }
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

fn resolve_fate_event_title(
    ctx: &LangContext<'_>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> String {
    let title = ctx
        .lookup_activity_title(50_048, doc_hashes)
        .or_else(|| ctx.lookup_activity_title(50_116, doc_hashes))
        .or_else(|| ctx.lookup_activity_title(50_045, doc_hashes))
        .unwrap_or_default();
    if !title.is_empty()
        && let Some(p) = ctx.repo().baked_path("ActivityPanel")
    {
        source_files.insert(p.to_owned());
    }
    title
}

// ---------------------------------------------------------------------------
// 1. Per-Master Files (`fate_collab/masters/{master_id}`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_masters(
    ctx: &LangContext<'_>,
    talk_sentences: &HashMap<i64, &Value>,
    handled_tables: &mut HashSet<String>,
) -> Vec<Document> {
    for stem in [
        "FateMaster",
        "FateHandbookMaster",
        "FateMasterTalk",
        "FateAvatarDescription",
    ] {
        if ctx.repo().table(stem).is_some() {
            handled_tables.insert(stem.to_owned());
        }
    }

    let mut avatar_rows: HashMap<i64, &Value> = HashMap::new();
    for row in ctx.repo().rows_with_ld("AvatarConfig") {
        if let Some(aid) = first_i64(row, &["AvatarID", "ID"]) {
            avatar_rows.entry(aid).or_insert(row);
        }
    }

    let mut master_rows: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("FateMaster") {
        if let Some(mid) = extract_primary_i64(row) {
            master_rows.insert(mid, row);
        }
    }

    let mut handbook_rows: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("FateHandbookMaster") {
        if let Some(mid) = extract_primary_i64(row) {
            handbook_rows.insert(mid, row);
        }
    }

    let mut avatar_desc_rows: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("FateAvatarDescription") {
        if let Some(aid) = extract_primary_i64(row) {
            avatar_desc_rows.entry(aid).or_default().push(row);
        }
    }

    let known_masters: HashSet<i64> = master_rows
        .keys()
        .chain(handbook_rows.keys())
        .copied()
        .collect();

    // Group FateMasterTalk by Master ID (second int field `LJPJOPFFGGF` or first_int / 10000)
    let mut talks_by_master: BTreeMap<i64, Vec<(i64, &Value)>> = BTreeMap::new();
    let mut orphan_talks: Vec<(i64, &Value)> = Vec::new();
    for (idx, row) in ctx.repo().rows("FateMasterTalk").iter().enumerate() {
        let talk_id =
            extract_primary_i64(row).unwrap_or_else(|| i64::try_from(idx).unwrap_or(i64::MAX));
        let master_id = extract_master_id_from_talk(row, &known_masters);
        if let Some(mid) = master_id {
            talks_by_master.entry(mid).or_default().push((talk_id, row));
        } else {
            orphan_talks.push((talk_id, row));
        }
    }
    for list in talks_by_master.values_mut() {
        list.sort_by_key(|(tid, _)| *tid);
    }

    let mut all_master_ids: BTreeSet<i64> = BTreeSet::new();
    all_master_ids.extend(master_rows.keys().copied());
    all_master_ids.extend(handbook_rows.keys().copied());
    all_master_ids.extend(talks_by_master.keys().copied());

    let mut used_avatar_descs: HashSet<i64> = HashSet::new();
    let mut docs = Vec::new();

    for mid in all_master_ids {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut profile_blocks: Vec<String> = Vec::new();
        let mut talk_lines: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut used_ts = false;

        let mut title = avatar_rows
            .get(&mid)
            .and_then(|arow| {
                for p in ctx.repo().baked_paths_with_ld("AvatarConfig") {
                    source_files.insert(p.to_owned());
                }
                resolve_first_text(ctx, arow, &["AvatarName", "Name"], &mut doc_hashes)
            })
            .unwrap_or_default();

        if let Some(&mrow) = master_rows.get(&mid) {
            if let Some(p) = ctx.repo().baked_path("FateMaster") {
                source_files.insert(p.to_owned());
            }
            let texts = ctx.extract_all_value_texts_pure(mrow, &mut doc_hashes);
            for text in texts {
                if title.is_empty() {
                    title.clone_from(&text);
                } else if text != title && seen.insert(text.clone()) {
                    profile_blocks.push(text);
                }
            }
        }

        if let Some(&hrow) = handbook_rows.get(&mid) {
            if let Some(p) = ctx.repo().baked_path("FateHandbookMaster") {
                source_files.insert(p.to_owned());
            }
            for text in ctx.extract_all_value_texts_pure(hrow, &mut doc_hashes) {
                if text != title && seen.insert(text.clone()) {
                    profile_blocks.push(text);
                }
            }
        }

        if let Some(drows) = avatar_desc_rows.get(&mid) {
            used_avatar_descs.insert(mid);
            if let Some(p) = ctx.repo().baked_path("FateAvatarDescription") {
                source_files.insert(p.to_owned());
            }
            for &drow in drows {
                for text in ctx.extract_all_value_texts_pure(drow, &mut doc_hashes) {
                    if text != title && seen.insert(text.clone()) {
                        profile_blocks.push(text);
                    }
                }
            }
        }

        if let Some(trows) = talks_by_master.get(&mid) {
            if let Some(p) = ctx.repo().baked_path("FateMasterTalk") {
                source_files.insert(p.to_owned());
            }
            for &(_, trow) in trows {
                for text in ctx.extract_all_value_texts_pure(trow, &mut doc_hashes) {
                    if seen.insert(text.clone()) {
                        talk_lines.push(text);
                    }
                }
                if let Some(sid) = trow.field("TalkSentenceID").and_then(Value::as_i64)
                    && let Some(line) =
                        resolve_talk_sentence(ctx, sid, talk_sentences, &mut doc_hashes)
                {
                    used_ts = true;
                    if seen.insert(line.clone()) {
                        talk_lines.push(line);
                    }
                }
            }
        }

        if used_ts && let Some(p) = ctx.repo().baked_path("TalkSentenceConfig") {
            source_files.insert(p.to_owned());
        }

        let mut body_parts = Vec::new();
        if !profile_blocks.is_empty() {
            body_parts.push(profile_blocks.join("\n\n"));
        }
        if !talk_lines.is_empty() {
            if !body_parts.is_empty() {
                body_parts.push("---".to_owned());
            }
            body_parts.push(talk_lines.join("\n"));
        }
        if body_parts.is_empty() && !title.is_empty() {
            body_parts.push(title.clone());
        }
        if body_parts.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        docs.push(
            Document::new(
                format!("fate_collab/masters/{mid}"),
                Category::FateCollab,
                "masters",
                title,
                body_parts.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "master_id": mid }))
            .with_details(json!({
                "master_id": mid,
                "talk_count": talk_lines.len(),
            })),
        );
    }

    // Any remaining unattached FateAvatarDescription or orphan FateMasterTalk rows
    let mut rem_hashes = BTreeSet::new();
    let mut rem_sources = BTreeSet::new();
    let mut rem_blocks = Vec::new();
    let mut seen_rem = HashSet::new();
    let mut rem_used_ts = false;

    for (&aid, drows) in &avatar_desc_rows {
        if used_avatar_descs.contains(&aid) {
            continue;
        }
        for &drow in drows {
            if let Some(b) = render_pure_row(ctx, drow, &mut rem_hashes)
                && seen_rem.insert(b.clone())
            {
                if let Some(p) = ctx.repo().baked_path("FateAvatarDescription") {
                    rem_sources.insert(p.to_owned());
                }
                rem_blocks.push(b);
            }
        }
    }
    orphan_talks.sort_by_key(|(tid, _)| *tid);
    for (_, trow) in orphan_talks {
        for text in ctx.extract_all_value_texts_pure(trow, &mut rem_hashes) {
            if seen_rem.insert(text.clone()) {
                if let Some(p) = ctx.repo().baked_path("FateMasterTalk") {
                    rem_sources.insert(p.to_owned());
                }
                rem_blocks.push(text);
            }
        }
        if let Some(sid) = trow.field("TalkSentenceID").and_then(Value::as_i64)
            && let Some(line) = resolve_talk_sentence(ctx, sid, talk_sentences, &mut rem_hashes)
            && seen_rem.insert(line.clone())
        {
            rem_used_ts = true;
            rem_blocks.push(line);
        }
    }
    if rem_used_ts && let Some(p) = ctx.repo().baked_path("TalkSentenceConfig") {
        rem_sources.insert(p.to_owned());
    }
    if !rem_blocks.is_empty() && !rem_hashes.is_empty() {
        let title = resolve_fate_event_title(ctx, &mut rem_hashes, &mut rem_sources);
        docs.push(
            Document::new(
                "fate_collab/masters/other",
                Category::FateCollab,
                "masters",
                title,
                rem_blocks.join("\n\n"),
            )
            .with_source_files(rem_sources)
            .with_referenced_hash64(rem_hashes)
            .with_primary_ids(json!({ "subsystem": "masters_other" }))
            .with_details(json!({ "entry_count": rem_blocks.len() })),
        );
    }

    docs
}

fn extract_master_id_from_talk(row: &Value, known_masters: &HashSet<i64>) -> Option<i64> {
    if let Some(mid) = first_i64(row, &["MasterID", "AvatarID"])
        && known_masters.contains(&mid)
    {
        return Some(mid);
    }
    // Structurally scan integer fields (e.g. `LJPJOPFFGGF` = 1221) against known master IDs
    let fields = row.as_obj()?;
    let mut ints = Vec::new();
    for (k, v) in fields {
        if k == "$type" || k == "$type_id" {
            continue;
        }
        if let Some(n) = v.as_i64() {
            ints.push(n);
        }
    }
    for &n in ints.iter().skip(1) {
        if known_masters.contains(&n) {
            return Some(n);
        }
    }
    if let Some(&first) = ints.first() {
        let prefix = first / 10_000;
        if known_masters.contains(&prefix) {
            return Some(prefix);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 2. Remaining Subsystems (noble_phantasms, command_spells, traits_and_buffs, case_board)
// ---------------------------------------------------------------------------

fn classify_fate_table(stem: &str) -> &'static str {
    let lower = stem.to_ascii_lowercase();
    if lower.contains("hougu") || lower.contains("noble") {
        "noble_phantasms"
    } else if lower.contains("reiju") || lower.contains("command") {
        "command_spells"
    } else if lower.contains("trait")
        || lower.contains("buff")
        || lower.contains("status")
        || lower.contains("affix")
        || lower.contains("effect")
        || lower.contains("clazz")
    {
        "traits_and_buffs"
    } else {
        "case_board"
    }
}

fn build_subsystem_doc(
    ctx: &LangContext<'_>,
    slug: &str,
    tables: &[&str],
    talk_sentences: &HashMap<i64, &Value>,
) -> Option<Document> {
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut used_tables = BTreeSet::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut used_ts = false;

    for &stem in tables {
        let Some(table) = ctx.repo().table(stem) else {
            continue;
        };
        if table.rows.is_empty() {
            continue;
        }
        let mut sorted: Vec<(Option<i64>, i64, usize, &Value)> = table
            .rows
            .iter()
            .enumerate()
            .map(|(idx, row)| {
                (
                    extract_primary_i64(row),
                    first_i64(row, &["Lv", "Level", "Rank", "Stage", "Step"]).unwrap_or(0),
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
            let block_opt = if stem == "FateRinHouguConfig" {
                render_rin_hougu_row(ctx, row, &mut doc_hashes)
            } else {
                render_pure_row(ctx, row, &mut doc_hashes)
            };

            let mut combined_parts = Vec::new();
            if let Some(b) = block_opt {
                combined_parts.push(b);
            }
            if let Some(sid) = row.field("TalkSentenceID").and_then(Value::as_i64)
                && let Some(line) = resolve_talk_sentence(ctx, sid, talk_sentences, &mut doc_hashes)
            {
                used_ts = true;
                combined_parts.push(line);
            }

            if !combined_parts.is_empty() {
                hit = true;
                let joined = combined_parts.join("\n");
                if seen.insert(joined.clone()) {
                    blocks.push(joined);
                }
            }
        }
        if hit {
            source_files.insert(table.baked_path.clone());
            used_tables.insert(stem.to_owned());
        }
    }

    if used_ts && let Some(p) = ctx.repo().baked_path("TalkSentenceConfig") {
        source_files.insert(p.to_owned());
    }
    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let title = resolve_fate_event_title(ctx, &mut doc_hashes, &mut source_files);
    Some(
        Document::new(
            format!("fate_collab/{slug}"),
            Category::FateCollab,
            slug,
            title,
            blocks.join("\n\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "subsystem": slug }))
        .with_details(json!({
            "subsystem": slug,
            "table_names": used_tables.into_iter().collect::<Vec<_>>(),
            "entry_count": blocks.len(),
        })),
    )
}

/// Renders `FateRinHouguConfig` expanding BOTH `#1[...]` AND offset-+10 `#11[...]` placeholders
/// from its sibling `FixPoint[]` parameter array (`PBLPLDJKPEI`).
fn render_rin_hougu_row(
    ctx: &LangContext<'_>,
    row: &Value,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let base_params = ctx.find_sibling_numeric_params(row);
    let mut ext_params = base_params.clone();
    if !base_params.is_empty() {
        if ext_params.len() < 10 {
            ext_params.resize(10, 0.0);
        }
        ext_params.extend_from_slice(&base_params);
    }

    let fields = row.as_obj()?;
    let mut rendered_texts: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for (k, v) in fields {
        if k == "$type" || k == "$type_id" {
            continue;
        }
        if let Some(h64) = crate::context::value_to_text_hash64(v) {
            let rendered = if ext_params.is_empty() {
                ctx.resolve_hash(h64, doc_hashes)
            } else {
                ctx.resolve_hash_with_f64_params(h64, &ext_params, doc_hashes)
            };
            if let Some(s) = rendered
                && !s.is_empty()
                && seen.insert(s.clone())
            {
                rendered_texts.push(s);
            }
        }
    }

    if rendered_texts.is_empty() {
        return None;
    }
    if rendered_texts.len() == 1 {
        return Some(rendered_texts.swap_remove(0));
    }
    let mut out = String::new();
    let _ = writeln!(out, "## {}", rendered_texts[0]);
    for part in rendered_texts.iter().skip(1) {
        let _ = writeln!(out, "{part}");
    }
    Some(out.trim_end().to_owned())
}

// ---------------------------------------------------------------------------
// Shared pure-payload helpers
// ---------------------------------------------------------------------------

fn resolve_talk_sentence(
    ctx: &LangContext<'_>,
    sid: i64,
    talk_sentences: &HashMap<i64, &Value>,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let row = talk_sentences.get(&sid)?;
    let text = ctx
        .resolve_field(row, "TalkSentenceText", doc_hashes)
        .filter(|s| !s.is_empty())?;
    let spk = ctx
        .resolve_field(row, "TextmapTalkSentenceName", doc_hashes)
        .filter(|s| !s.is_empty());
    Some(spk.map_or(text.clone(), |s| format!("{s}: {text}")))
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
    fn fate_table_classification_covers_subsystems() {
        assert_eq!(classify_fate_table("FateRinHouguConfig"), "noble_phantasms");
        assert_eq!(classify_fate_table("FateHougu"), "noble_phantasms");
        assert_eq!(classify_fate_table("FateReiju"), "command_spells");
        assert_eq!(classify_fate_table("FateMazeBuff"), "traits_and_buffs");
        assert_eq!(classify_fate_table("FateStatusConfig"), "traits_and_buffs");
        assert_eq!(classify_fate_table("FateRinCaseBoardInfo"), "case_board");
    }
}
