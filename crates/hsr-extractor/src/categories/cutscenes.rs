//! Category 3: `cutscenes/` — Video/battle-college captions (`VideoCaptionConfig`) and
//! rolling epilogue/credits subtitles (`PerformanceRollingSubtitlesConfig`).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use hsr_designdata::Value;
use serde_json::json;

use crate::context::LangContext;
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Metadata joined from `VideoConfig`, `CutSceneConfig`, `LoopCGConfig`, or `PerformanceVideo`.
#[derive(Debug, Clone, Default)]
struct VideoMeta {
    video_id: Option<u64>,
    is_loop_cg: bool,
    video_path: Option<String>,
    cutscene_name: Option<String>,
    source_tables: BTreeSet<String>,
}

/// Extracts all structured documents for `cutscenes/`.
///
/// Outputs:
/// - `cutscenes/videos/{video_id_or_stem}.txt`
/// - `cutscenes/rolling_subtitles/{name}.txt`
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    ctx.claim_table_with_ld("VideoConfig");
    ctx.claim_table("CutSceneConfig");
    ctx.claim_table_with_ld("LoopCGConfig");
    ctx.claim_table_with_ld("PerformanceVideo");

    let mut docs = Vec::new();
    docs.extend(extract_video_captions(ctx)?);
    docs.extend(extract_rolling_subtitles(ctx)?);
    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

#[allow(clippy::too_many_lines)]
fn extract_video_captions(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let repo = ctx.repo();
    let caption_meta = build_caption_metadata(ctx);

    let mut caption_paths: BTreeSet<String> = BTreeSet::new();
    for prefix in [
        "Config/CutSceneCaption/",
        "Config/BattleCollegeCaption/",
        "Config/VideoCaption/",
    ] {
        for p in repo.iter_paths_with_prefix(prefix) {
            caption_paths.insert(p.to_owned());
        }
    }
    for baked in caption_meta.keys() {
        caption_paths.insert(baked.clone());
    }

    let mut docs = Vec::with_capacity(caption_paths.len());
    let mut used_ids_lower: HashSet<String> = HashSet::new();

    for baked_path in caption_paths {
        let Some(val) = repo.decode_config_shared(&baked_path)? else {
            continue;
        };

        let meta = caption_meta.get(&baked_path);
        let file_stem = path_stem(&baked_path);
        let clean_stem = file_stem
            .strip_suffix("_Caption")
            .or_else(|| file_stem.strip_suffix("_caption"))
            .unwrap_or(&file_stem);

        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut caption_lines: Vec<String> = Vec::new();
        let mut max_end_sec = 0.0_f64;

        if let Some(cap_list) = val.field("CaptionList").and_then(Value::as_list) {
            for cap in cap_list {
                let start = cap
                    .field("StartTime")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let end = cap.field("EndTime").and_then(Value::as_f64).unwrap_or(0.0);
                if end > max_end_sec {
                    max_end_sec = end;
                }
                let text = cap
                    .field("CaptionTextID")
                    .and_then(|v| ctx.resolve_text_id(v, &mut doc_hashes))
                    .unwrap_or_default();
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    caption_lines.push(format!(
                        "[{} - {}] {}",
                        format_timestamp(start),
                        format_timestamp(end),
                        trimmed
                    ));
                }
            }
        }

        // Capture any unexpected extra TextIDs outside CaptionList for v4.8+ forward compat
        let mut extra_texts: Vec<String> = Vec::new();
        if let Some(fields) = val.as_obj() {
            for (k, v) in fields {
                if k == "CaptionList" || k == "$type" || k == "$type_id" {
                    continue;
                }
                for txt in ctx.extract_all_value_texts_pure(v, &mut doc_hashes) {
                    let t = txt.trim();
                    if !t.is_empty() {
                        extra_texts.push(t.to_owned());
                    }
                }
            }
        }

        // Drop empty/hollow videos with zero real caption or text content
        if (caption_lines.is_empty() && extra_texts.is_empty()) || doc_hashes.is_empty() {
            continue;
        }

        let mut sections: Vec<String> = Vec::new();
        if !caption_lines.is_empty() {
            sections.push(caption_lines.join("\n"));
        }
        if !extra_texts.is_empty() {
            sections.push(extra_texts.join("\n"));
        }
        let body = sections.join("\n\n");
        if body.trim().is_empty() {
            continue;
        }

        let doc_stem = choose_video_doc_stem(meta, clean_stem, &mut used_ids_lower);

        let duration_rounded = (max_end_sec * 100.0).round() / 100.0;
        let video_id_val = meta.and_then(|m| m.video_id);
        let video_path_val = meta.and_then(|m| m.video_path.clone());
        let cutscene_name_val = meta.and_then(|m| m.cutscene_name.clone());

        let primary_ids = match video_id_val {
            Some(vid) => json!({ "video_id": vid }),
            None => json!({ "config_name": file_stem }),
        };

        let mut doc = Document::new(
            format!("cutscenes/videos/{doc_stem}"),
            Category::Cutscenes,
            "videos",
            "",
            body,
        )
        .with_source_file(&baked_path)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(primary_ids)
        .with_details(json!({
            "cutscene_type": "video_caption",
            "video_id": video_id_val,
            "video_path": video_path_val,
            "config_name": file_stem,
            "cutscene_name": cutscene_name_val,
            "caption_count": caption_lines.len(),
            "duration_sec": duration_rounded,
        }));

        if let Some(m) = meta {
            for src in &m.source_tables {
                doc.add_source_file(src);
            }
        }

        docs.push(doc);
    }

    Ok(docs)
}

#[allow(clippy::too_many_lines)]
fn extract_rolling_subtitles(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let repo = ctx.repo();
    let paths = repo.iter_paths_with_prefix("Config/Performance/PerformanceRollingSubtitles");

    let mut docs = Vec::with_capacity(paths.len());
    let mut used_ids_lower: HashSet<String> = HashSet::new();

    for baked_path in paths {
        let Some(val) = repo.decode_config_shared(baked_path)? else {
            continue;
        };

        let stem = path_stem(baked_path);
        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let role_connector = val
            .field("ActThePartTextmap")
            .and_then(|v| ctx.resolve_text_id(v, &mut doc_hashes))
            .unwrap_or_default()
            .trim()
            .to_owned();

        let pages = val
            .field("pageList")
            .and_then(Value::as_list)
            .unwrap_or(&[]);

        let mut sections: Vec<String> = Vec::new();
        let mut non_empty_page_count = 0usize;

        for page in pages {
            let mut page_lines: Vec<String> = Vec::new();
            if let Some(contents) = page.field("pageContent").and_then(Value::as_list) {
                for row in contents {
                    let vals: Vec<String> = ctx
                        .extract_all_value_texts_pure(row, &mut doc_hashes)
                        .into_iter()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if vals.is_empty() {
                        continue;
                    }
                    if vals.len() == 2 && !role_connector.is_empty() {
                        page_lines.push(format!("{} {role_connector} {}", vals[0], vals[1]));
                    } else {
                        page_lines.push(vals.join(" — "));
                    }
                }
            }
            // Capture any non-pageContent fields on the page object
            if let Some(fields) = page.as_obj() {
                for (k, v) in fields {
                    if k == "pageContent" || k == "$type" || k == "$type_id" {
                        continue;
                    }
                    for s in ctx.extract_all_value_texts_pure(v, &mut doc_hashes) {
                        let t = s.trim();
                        if !t.is_empty() {
                            page_lines.push(t.to_owned());
                        }
                    }
                }
            }
            if !page_lines.is_empty() {
                non_empty_page_count += 1;
                sections.push(page_lines.join("\n"));
            }
        }

        // Capture any additional top-level fields outside ActThePartTextmap / pageList
        if let Some(fields) = val.as_obj() {
            let mut extra = Vec::new();
            for (k, v) in fields {
                if k == "ActThePartTextmap" || k == "pageList" || k == "$type" || k == "$type_id" {
                    continue;
                }
                for s in ctx.extract_all_value_texts_pure(v, &mut doc_hashes) {
                    let t = s.trim();
                    if !t.is_empty() {
                        extra.push(t.to_owned());
                    }
                }
            }
            if !extra.is_empty() {
                sections.push(extra.join("\n"));
            }
        }

        if sections.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let body = sections.join("\n\n");
        if body.trim().is_empty() {
            continue;
        }

        let doc_stem = disambiguate_stem(&stem, &mut used_ids_lower);

        let doc = Document::new(
            format!("cutscenes/rolling_subtitles/{doc_stem}"),
            Category::Cutscenes,
            "rolling_subtitles",
            "",
            body,
        )
        .with_source_file(baked_path)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "config_name": stem }))
        .with_details(json!({
            "cutscene_type": "rolling_subtitles",
            "video_id": null,
            "video_path": null,
            "config_name": stem,
            "role_connector": (!role_connector.is_empty()).then_some(role_connector),
            "caption_count": non_empty_page_count,
            "duration_sec": null,
        }));

        docs.push(doc);
    }

    Ok(docs)
}

fn build_caption_metadata(ctx: &LangContext<'_>) -> BTreeMap<String, VideoMeta> {
    let repo = ctx.repo();
    let mut map: BTreeMap<String, VideoMeta> = BTreeMap::new();

    // 1. VideoConfig (+LD) — highest priority for VideoID
    for stem in ["VideoConfig", "VideoConfigLD"] {
        let Some(tbl) = repo.table(stem) else {
            continue;
        };
        for row in &tbl.rows {
            let Some(cap_path) = row.field("CaptionPath").and_then(Value::as_str) else {
                continue;
            };
            let Some(baked) = repo.resolve_json_to_baked_path(cap_path) else {
                continue;
            };
            let vid = row.field("VideoID").and_then(Value::as_u64);
            let vpath = row
                .field("VideoPath")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let entry = map.entry(baked).or_default();
            entry.source_tables.insert(tbl.baked_path.clone());
            if entry.video_id.is_none() || entry.is_loop_cg {
                entry.video_id = vid;
                entry.is_loop_cg = false;
            }
            if entry.video_path.is_none() {
                entry.video_path = vpath;
            }
        }
    }

    // 2. CutSceneConfig
    if let Some(tbl) = repo.table("CutSceneConfig") {
        for row in &tbl.rows {
            let Some(cap_path) = row.field("CaptionPath").and_then(Value::as_str) else {
                continue;
            };
            let Some(baked) = repo.resolve_json_to_baked_path(cap_path) else {
                continue;
            };
            let cname = row
                .field("CutSceneName")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let cpath = row
                .field("CutScenePath")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let entry = map.entry(baked).or_default();
            entry.source_tables.insert(tbl.baked_path.clone());
            if entry.cutscene_name.is_none() {
                entry.cutscene_name = cname;
            }
            if entry.video_path.is_none() {
                entry.video_path = cpath;
            }
        }
    }

    // 3. LoopCGConfig (+LD)
    for stem in ["LoopCGConfig", "LoopCGConfigLD"] {
        let Some(tbl) = repo.table(stem) else {
            continue;
        };
        for row in &tbl.rows {
            let Some(cap_path) = row.field("CaptionPath").and_then(Value::as_str) else {
                continue;
            };
            let Some(baked) = repo.resolve_json_to_baked_path(cap_path) else {
                continue;
            };
            let vid = row.field("VideoID").and_then(Value::as_u64);
            let vpath = row
                .field("VideoPath")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let entry = map.entry(baked).or_default();
            entry.source_tables.insert(tbl.baked_path.clone());
            if entry.video_id.is_none() {
                entry.video_id = vid;
                entry.is_loop_cg = true;
            }
            if entry.video_path.is_none() {
                entry.video_path = vpath;
            }
        }
    }

    map
}

fn choose_video_doc_stem(
    meta: Option<&VideoMeta>,
    clean_stem: &str,
    used_lower: &mut HashSet<String>,
) -> String {
    if let Some(m) = meta
        && let Some(vid) = m.video_id
    {
        let candidate = if m.is_loop_cg {
            let plain = vid.to_string();
            if used_lower.contains(&plain) {
                format!("loop_{vid}")
            } else {
                plain
            }
        } else {
            vid.to_string()
        };
        let lower = candidate.to_ascii_lowercase();
        if used_lower.insert(lower) {
            return candidate;
        }
    }

    let sanitized = sanitize_filename(clean_stem);
    disambiguate_stem(&sanitized, used_lower)
}

fn disambiguate_stem(stem: &str, used_lower: &mut HashSet<String>) -> String {
    let base = if stem.is_empty() { "unnamed" } else { stem };
    let lower = base.to_ascii_lowercase();
    if used_lower.insert(lower) {
        return base.to_owned();
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base}_{n}");
        if used_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

fn sanitize_filename(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "cutscene".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn path_stem(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or(&norm);
    match base.rfind('.') {
        Some(idx) if idx > 0 => base[..idx].to_owned(),
        _ => base.to_owned(),
    }
}

fn format_timestamp(sec: f64) -> String {
    let clamped = if sec.is_finite() && sec > 0.0 {
        sec
    } else {
        0.0
    };
    let total_centis = (clamped * 100.0).round() as u64;
    let mins = total_centis / 6000;
    let rem_centis = total_centis % 6000;
    let secs = rem_centis / 100;
    let centis = rem_centis % 100;
    format!("{mins:02}:{secs:02}.{centis:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_formatting_handles_rollover_and_zero() {
        assert_eq!(format_timestamp(0.0), "00:00.00");
        assert_eq!(format_timestamp(-1.5), "00:00.00");
        assert_eq!(format_timestamp(2.23), "00:02.23");
        assert_eq!(format_timestamp(33.5), "00:33.50");
        assert_eq!(format_timestamp(59.999), "01:00.00");
        assert_eq!(format_timestamp(125.04), "02:05.04");
    }

    #[test]
    fn stem_disambiguation_is_case_insensitive_safe() {
        let mut used = HashSet::new();
        assert_eq!(disambiguate_stem("CutScene_A", &mut used), "CutScene_A");
        assert_eq!(disambiguate_stem("cutscene_a", &mut used), "cutscene_a_2");
        assert_eq!(disambiguate_stem("CUTSCENE_A", &mut used), "CUTSCENE_A_3");
    }
}
