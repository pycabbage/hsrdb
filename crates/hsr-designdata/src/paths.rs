//! 4-pass runtime `HSRP` path-index derivation (`113,876+` `B1`/`B5`/`B6` paths)
//! purely from live `DesignData` + decrypted IL2CPP string literals (zero external files).

use crate::archive::DesignDataArchive;
use crate::decoder::{DynamicDecoder, infer_config_root_type};
use crate::error::DecodeError;
use crate::manifest::designv_sub_id;
use crate::value::Value;
use hsr_schema::{PathTable, SchemaRegistry};
use rayon::prelude::*;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use tracing::debug;
use xxhash_rust::xxh64::xxh64;

/// Chunk size (~2 MiB) used to parallelize raw byte scanning of large bundles (e.g. 128 MiB `B1`).
const RAW_SCAN_CHUNK_BYTES: usize = 2 * 1024 * 1024;

/// Overlap between adjacent scan chunks so no embedded path or ID straddling a boundary is split.
const RAW_SCAN_OVERLAP_BYTES: usize = 256;

/// Known starter `TextMap` language codes (used to exclude `StartTextMap` bundles from config targets).
const START_TEXTMAP_LANGS: &[&str] = &[
    "cn", "cht", "en", "kr", "jp", "fr", "de", "es", "pt", "ru", "th", "vi", "id",
];

/// Standard directory prefixes tried against relative path strings harvested from `ExcelOutput`.
const EXCEL_PATH_PREFIXES: &[&str] = &[
    "Config/Level/Mission/",
    "Config/Story/Discussion/Mission/",
    "Config/Story/Mission/",
    "Config/Story/",
    "Story/Discussion/Mission/",
    "Story/Mission/",
    "Story/BattlePerformance/",
    "Config/Level/NPCDialogue/",
    "Config/Level/PropDialogue/",
    "Config/Level/RogueDialogue/",
    "Config/Level/MunicipalChatConfig/",
    "Config/Level/CrowdBubble/",
    "Config/Level/Tutorial/",
    "Config/LevelOutput/",
    "Config/VideoCaption/",
    "Config/ConfigSubtitle/",
    "Config/ConfigPerformance/",
    "Config/ConfigAdventure/",
    "Config/ConfigBattle/",
    "Config/ConfigStage/",
    "Config/ConfigAbility/",
    "Config/ConfigCharacter/",
    "Config/ConfigMonster/",
    "Config/ConfigNPC/",
    "Config/ConfigProp/",
    "Config/ConfigCamera/",
    "Config/ConfigGlobal/",
    "Config/ConfigBooklet/TarotBook/",
    "Config/Gameplays/Hipplen/Incident/",
];

/// Keywords identifying `ExcelOutput` row classes or field names likely to hold relative config paths.
const EXCEL_PATH_KEYWORDS: &[&str] = &[
    "Performance",
    "Story",
    "Dialogue",
    "Caption",
    "Mission",
    "Floor",
    "Group",
    "Stage",
    "Subtitle",
    "Rogue",
    "Battle",
    "Map",
    "Video",
    "CG",
    "CutScene",
    "Tarot",
    "Book",
    "TrainParty",
    "ClockPark",
    "Hipplen",
    "Elf",
    "FiveDim",
    "ChenLing",
    "Activity",
];

/// Known root directory markers inside raw `B1..B6` binary payloads.
const EMBEDDED_ROOT_PREFIXES: &[&str] = &[
    "BakedConfig/",
    "Config/",
    "Story/",
    "Stages/",
    "LevelOutput/",
    "ExcelOutput/",
];

/// Container config classes whose decoded string fields reference child config files
/// (Pass 3 recursive container walk).
const CONTAINER_ROOT_TYPES: &[&str] = &[
    "RPG.GameCore.Booklet.BookConfig",
    "RPG.GameCore.RtLevelFloorInfo",
    "RPG.GameCore.MainMissionInfoConfig",
    "RPG.GameCore.MainMissionPartialInfoConfig",
    "RPG.GameCore.RogueNPCConfig",
    "RPG.GameCore.ClockParkStoryConfig",
    "RPG.GameCore.HipplenIncidentConfig",
    "RPG.GameCore.PerformanceRegionConfig",
];

/// Derives the complete `HSRP` [`PathTable`] for non-Excel config bundles (`B1`/`B5`/`B6`)
/// using 4 deterministic passes purely from `archive`, `registry`, and IL2CPP `string_literals`.
///
/// - **Pass 1**: `B0` `ConfigManifest.json` + parallel raw byte scan of common bundles (`B1..B6`)
///   for embedded paths and Mission/SubMission/Act/Plane-Floor-Group/DS/Story/BattlePerform ID
///   templates.
/// - **Pass 2**: Parallel decoding of all `ExcelOutput` tables (`B2`/`B3`/`B4`) to harvest path
///   string fields and integer ID pools.
/// - **Pass 3**: Parallel decoding of resolved container configs (`TarotBookConfig`,
///   `RtLevelFloorInfo`, `MainMissionInfoConfig`, `RogueNPCConfig`, etc.) + `CameraRegionCheck`
///   `DS`/`Story` templates.
/// - **Pass 4**: Direct matching & `{0}` template expansion over decrypted `global-metadata.dat`
///   IL2CPP string literals using Excel ID pools.
#[allow(clippy::too_many_lines)]
pub fn derive_path_table(
    archive: &DesignDataArchive,
    registry: &SchemaRegistry,
    string_literals: &[String],
) -> Result<PathTable, DecodeError> {
    let index = archive.index();
    let config_manifest_hash = designv_sub_id("BakedConfig/ConfigManifest.json");
    let start_tm_hashes: HashSet<u64> = START_TEXTMAP_LANGS
        .iter()
        .map(|lang| designv_sub_id(&format!("BakedConfig/ExcelOutput/TextmapMain_{lang}.bytes")))
        .collect();

    // Classify bundles structurally without hardcoding bundle indices.
    let mut target_hashes: HashMap<u64, u8> = HashMap::new();
    let mut raw_scan_bundles: Vec<usize> = Vec::new();
    let mut b0_bundle_idx: Option<usize> = None;

    for bundle in &index.bundles {
        if !bundle.tag.is_empty() {
            continue;
        }
        let is_b0 = bundle
            .entries
            .iter()
            .any(|e| e.sub_id == config_manifest_hash);
        if is_b0 {
            b0_bundle_idx = Some(bundle.index);
            continue;
        }
        let is_start_tm = bundle.entries.len() <= 4
            && bundle
                .entries
                .iter()
                .any(|e| start_tm_hashes.contains(&e.sub_id));
        if is_start_tm {
            continue;
        }
        let is_excel = bundle
            .entries
            .iter()
            .any(|e| registry.excel_files.contains_key(&e.sub_id));

        if archive.has_bundle_file(bundle.index) {
            raw_scan_bundles.push(bundle.index);
        }
        if !is_excel {
            let b_idx_u8 = bundle.index as u8;
            for entry in &bundle.entries {
                target_hashes.insert(entry.sub_id, b_idx_u8);
            }
        }
    }

    let mut resolved: HashMap<u64, (u8, String)> = HashMap::with_capacity(target_hashes.len());
    let mut scratch = String::with_capacity(256);

    // -------------------------------------------------------------------------
    // Pass 1A: B0 ConfigManifest.json
    // -------------------------------------------------------------------------
    if b0_bundle_idx.is_some()
        && let Some(raw_cm) = archive.get_entry(config_manifest_hash)?
        && let Ok(cm_val) = serde_json::from_slice::<serde_json::Value>(raw_cm)
    {
        walk_json_candidates(&cm_val, &target_hashes, &mut resolved, &mut scratch);
    }

    // -------------------------------------------------------------------------
    // Pass 1B: Parallel raw byte scan of B1..B6 for embedded paths + IDs
    // -------------------------------------------------------------------------
    let mut chunk_slices: Vec<&[u8]> = Vec::new();
    for &bi in &raw_scan_bundles {
        let raw = archive.bundle_bytes(bi)?;
        if raw.is_empty() {
            continue;
        }
        let mut start = 0usize;
        while start < raw.len() {
            let end = (start + RAW_SCAN_CHUNK_BYTES + RAW_SCAN_OVERLAP_BYTES).min(raw.len());
            chunk_slices.push(&raw[start..end]);
            if end == raw.len() {
                break;
            }
            start += RAW_SCAN_CHUNK_BYTES;
        }
    }

    let scan_results: Vec<ChunkScanOut> = chunk_slices
        .par_iter()
        .map(|chunk| scan_raw_chunk(chunk, &target_hashes))
        .collect();

    let mut main_missions: HashSet<String> = HashSet::new();
    let mut sub_missions: HashSet<String> = HashSet::new();
    let mut acts: HashSet<String> = HashSet::new();
    let mut plane_floors: HashSet<(String, String)> = HashSet::new();
    let mut pfg_triples: HashSet<(String, String, String)> = HashSet::new();
    let mut perf_ids: HashSet<String> = HashSet::new();

    for res in scan_results {
        for (h, v) in res.hits {
            resolved.entry(h).or_insert(v);
        }
        main_missions.extend(res.main_missions);
        sub_missions.extend(res.sub_missions);
        acts.extend(res.acts);
        plane_floors.extend(res.plane_floors);
        pfg_triples.extend(res.pfg_triples);
        perf_ids.extend(res.perf_ids);
    }

    // Pass 1C: Expand Mission / SubMission / Act / Floor / Group / DS / Story templates
    expand_pass1_templates(
        &main_missions,
        &sub_missions,
        &acts,
        &plane_floors,
        &pfg_triples,
        &perf_ids,
        &target_hashes,
        &mut resolved,
        &mut scratch,
    );

    // -------------------------------------------------------------------------
    // Pass 2: Parallel ExcelOutput decode -> path strings & Excel ID pools
    // -------------------------------------------------------------------------
    let decoder = DynamicDecoder::new(registry);
    let excel_list: Vec<_> = registry
        .excel_files
        .values()
        .filter(|ef| {
            archive
                .index()
                .lookup(ef.hash64)
                .is_some_and(|(bi, _, _)| archive.has_bundle_file(bi))
        })
        .collect();

    let excel_results: Vec<ExcelHarvestOut> = excel_list
        .par_iter()
        .filter_map(|ef| {
            let raw = archive.get_entry(ef.hash64).ok()??;
            let rows = decoder.decode_excel_table(raw, ef).ok()?;
            Some(harvest_excel_rows(&ef.row_class, &rows, &target_hashes))
        })
        .collect();

    let mut excel_ids: HashMap<(String, String), HashSet<i64>> = HashMap::new();
    for er in excel_results {
        for (h, v) in er.hits {
            resolved.entry(h).or_insert(v);
        }
        for (key, ids) in er.ids {
            excel_ids.entry(key).or_default().extend(ids);
        }
    }

    // -------------------------------------------------------------------------
    // Pass 4: IL2CPP decrypted string literals & {0} format templates
    // (Executed before Pass 3 so TarotBookConfig.bytes discovered via literals
    //  feeds directly into Pass 3 container recursion!)
    // -------------------------------------------------------------------------
    let mut single_templates: Vec<&str> = Vec::new();
    let mut seen_templates: HashSet<&str> = HashSet::new();

    for lit in string_literals {
        let s = lit.as_str();
        if s.len() < 3 || s.len() > 260 {
            continue;
        }
        let has_path_char = s.contains('/') || s.contains(".json") || s.contains(".bytes");
        if has_path_char {
            probe_candidate(s, &target_hashes, &mut resolved, &mut scratch);
            // Also check exact raw literal hash without prefix normalization.
            let raw_h = xxh64(s.as_bytes(), 0);
            if let Some(&bi) = target_hashes.get(&raw_h) {
                resolved.entry(raw_h).or_insert_with(|| (bi, s.to_owned()));
            }
        }
        if s.len() < 200
            && s.contains("{0}")
            && !s.contains("{1}")
            && (s.contains("Config/")
                || s.contains("BakedConfig/")
                || s.contains(".json")
                || s.contains("Story/")
                || s.contains("Stages/"))
            && seen_templates.insert(s)
        {
            single_templates.push(s);
        }
    }

    // Expand {0} templates in parallel across templates using matching Excel ID pools + 0..300
    let excel_id_entries: Vec<(String, Vec<String>, Vec<i64>)> = excel_ids
        .into_iter()
        .filter(|(_, ids)| !ids.is_empty() && ids.len() <= 15_000)
        .map(|((rc_short, _field), ids)| {
            let words = extract_camel_words(&rc_short);
            let id_vec: Vec<i64> = ids.into_iter().collect();
            (rc_short, words, id_vec)
        })
        .collect();

    let tmpl_hits: Vec<HashMap<u64, (u8, String)>> = single_templates
        .par_iter()
        .map(|&tmpl| {
            let mut local_hits = HashMap::new();
            let mut local_scratch = String::with_capacity(256);
            let mut formatted = String::with_capacity(256);
            let mut tested_ids: HashSet<i64> = HashSet::new();
            let tmpl_lower = tmpl.to_ascii_lowercase();

            if let Some((prefix, suffix)) = tmpl.split_once("{0}") {
                // Always test small integers 0..300
                for i_val in 0i64..300 {
                    tested_ids.insert(i_val);
                    formatted.clear();
                    formatted.push_str(prefix);
                    push_i64(&mut formatted, i_val);
                    formatted.push_str(suffix);
                    probe_candidate(
                        &formatted,
                        &target_hashes,
                        &mut local_hits,
                        &mut local_scratch,
                    );
                }
                // Match against relevant Excel ID sets sharing a domain-specific CamelCase keyword
                for (_rc_short, words, id_vec) in &excel_id_entries {
                    if words.iter().any(|w| tmpl_lower.contains(w.as_str())) {
                        for &i_val in id_vec {
                            if tested_ids.insert(i_val) {
                                formatted.clear();
                                formatted.push_str(prefix);
                                push_i64(&mut formatted, i_val);
                                formatted.push_str(suffix);
                                probe_candidate(
                                    &formatted,
                                    &target_hashes,
                                    &mut local_hits,
                                    &mut local_scratch,
                                );
                            }
                        }
                    }
                }
            }
            local_hits
        })
        .collect();

    for local in tmpl_hits {
        for (h, v) in local {
            resolved.entry(h).or_insert(v);
        }
    }

    // BattlePerformStage{i} templates (0..500, zero-padded 2/3 digits)
    for i in 0u32..500 {
        probe_candidate(
            &format!("Story/BattlePerformance/StageConfig/BattlePerformStage{i}.json"),
            &target_hashes,
            &mut resolved,
            &mut scratch,
        );
        probe_candidate(
            &format!("Story/BattlePerformance/StageConfig/BattlePerformStage{i:02}.json"),
            &target_hashes,
            &mut resolved,
            &mut scratch,
        );
        probe_candidate(
            &format!("Story/BattlePerformance/StageConfig/BattlePerformStage{i:03}.json"),
            &target_hashes,
            &mut resolved,
            &mut scratch,
        );
    }

    // -------------------------------------------------------------------------
    // Pass 3: Recursive decoded B1/B6 container configs + CameraRegionCheck
    // -------------------------------------------------------------------------
    let mut visited_containers: HashSet<u64> = HashSet::new();
    for _round in 0..3 {
        let to_decode: Vec<(u64, String, &'static str)> = resolved
            .iter()
            .filter(|(h, _)| !visited_containers.contains(h))
            .filter_map(|(&h, &(bi, ref path))| {
                if !archive.has_bundle_file(usize::from(bi)) {
                    return None;
                }
                let rt = infer_config_root_type(path)?;
                if CONTAINER_ROOT_TYPES.contains(&rt) {
                    Some((h, path.clone(), rt))
                } else {
                    None
                }
            })
            .collect();

        if to_decode.is_empty() {
            break;
        }
        for &(h, _, _) in &to_decode {
            visited_containers.insert(h);
        }

        let container_hits: Vec<HashMap<u64, (u8, String)>> = to_decode
            .par_iter()
            .filter_map(|(h, path, root_type)| {
                let raw = archive.get_entry(*h).ok()??;
                let val = decoder.decode_config_root(raw, root_type).ok()?;
                let parent_dir = path
                    .strip_prefix("BakedConfig/")
                    .unwrap_or(path)
                    .rsplit_once('/')
                    .map_or("", |(dir, _)| dir);
                let mut local_hits = HashMap::new();
                let mut local_scratch = String::with_capacity(256);
                walk_container_value(
                    &val,
                    parent_dir,
                    &target_hashes,
                    &mut local_hits,
                    &mut local_scratch,
                );
                Some(local_hits)
            })
            .collect();

        let prev_len = resolved.len();
        for local in container_hits {
            for (h, v) in local {
                resolved.entry(h).or_insert(v);
            }
        }
        if resolved.len() == prev_len {
            break;
        }
    }

    // CameraRegionCheck Discussion/DS* & Story/Story* derived from all resolved B1/B6 paths
    let mut ds_ids: Vec<String> = Vec::new();
    let mut story_ids: Vec<String> = Vec::new();
    for (_, path) in resolved.values() {
        if let Some(base) = path.rsplit('/').next()
            && let Some(stem) = base.strip_suffix(".bytes")
        {
            if let Some(num) = stem.strip_prefix("DS")
                && !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_digit())
            {
                ds_ids.push(num.to_owned());
            } else if let Some(num) = stem.strip_prefix("Story")
                && !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_digit())
            {
                story_ids.push(num.to_owned());
            }
        }
    }
    for num in &ds_ids {
        probe_candidate(
            &format!("Story/CameraRegionCheck/Discussion/DS{num}.json"),
            &target_hashes,
            &mut resolved,
            &mut scratch,
        );
    }
    for num in &story_ids {
        probe_candidate(
            &format!("Story/CameraRegionCheck/Story/Story{num}.json"),
            &target_hashes,
            &mut resolved,
            &mut scratch,
        );
    }

    // Build final PathTable
    debug!(
        resolved = resolved.len(),
        targets = target_hashes.len(),
        "4-pass HSRP path derivation complete"
    );
    let mut table = PathTable::with_capacity(resolved.len());
    for (hash64, (bundle_idx, path)) in resolved {
        table.insert_with_hash(hash64, bundle_idx, path);
    }
    Ok(table)
}

// ---------------------------------------------------------------------------
// Candidate hashing & normalization
// ---------------------------------------------------------------------------

fn probe_exact(candidate: &str, targets: &HashMap<u64, u8>, out: &mut HashMap<u64, (u8, String)>) {
    let h = xxh64(candidate.as_bytes(), 0);
    if let Some(&bi) = targets.get(&h) {
        out.entry(h).or_insert_with(|| (bi, candidate.to_owned()));
    }
}

fn probe_candidate(
    cand: &str,
    targets: &HashMap<u64, u8>,
    out: &mut HashMap<u64, (u8, String)>,
    buf: &mut String,
) {
    let trimmed = cand.trim();
    if trimmed.len() < 3 || trimmed.len() > 300 {
        return;
    }

    // Normalize backslashes and strip leading slashes without extra allocation when clean
    let cleaned_owned;
    let c = if trimmed.contains('\\') {
        cleaned_owned = trimmed.replace('\\', "/");
        cleaned_owned.trim_start_matches('/')
    } else {
        trimmed.trim_start_matches('/')
    };
    if c.len() < 3 {
        return;
    }

    if let Some(stem) = c.strip_suffix(".json") {
        if stem.starts_with("BakedConfig/") {
            buf.clear();
            buf.push_str(stem);
            buf.push_str(".bytes");
            probe_exact(buf, targets, out);
        } else {
            buf.clear();
            buf.push_str("BakedConfig/");
            buf.push_str(stem);
            buf.push_str(".bytes");
            probe_exact(buf, targets, out);

            if !stem.starts_with("Config/") {
                buf.clear();
                buf.push_str("BakedConfig/Config/");
                buf.push_str(stem);
                buf.push_str(".bytes");
                probe_exact(buf, targets, out);
            }
        }
    } else if c.strip_suffix(".bytes").is_some() {
        if c.starts_with("BakedConfig/") {
            probe_exact(c, targets, out);
        } else {
            buf.clear();
            buf.push_str("BakedConfig/");
            buf.push_str(c);
            probe_exact(buf, targets, out);

            if !c.starts_with("Config/") {
                buf.clear();
                buf.push_str("BakedConfig/Config/");
                buf.push_str(c);
                probe_exact(buf, targets, out);
            }
        }
    } else if c.starts_with("BakedConfig/") {
        buf.clear();
        buf.push_str(c);
        buf.push_str(".bytes");
        probe_exact(buf, targets, out);
    } else {
        buf.clear();
        buf.push_str("BakedConfig/");
        buf.push_str(c);
        buf.push_str(".bytes");
        probe_exact(buf, targets, out);

        if !c.starts_with("Config/") {
            buf.clear();
            buf.push_str("BakedConfig/Config/");
            buf.push_str(c);
            buf.push_str(".bytes");
            probe_exact(buf, targets, out);
        }
    }
}

fn walk_json_candidates(
    val: &serde_json::Value,
    targets: &HashMap<u64, u8>,
    out: &mut HashMap<u64, (u8, String)>,
    scratch: &mut String,
) {
    match val {
        serde_json::Value::String(s) => probe_candidate(s, targets, out, scratch),
        serde_json::Value::Array(items) => {
            for item in items {
                walk_json_candidates(item, targets, out, scratch);
            }
        }
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                probe_candidate(k, targets, out, scratch);
                walk_json_candidates(v, targets, out, scratch);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Pass 1: Single-pass linear raw byte scanner
// ---------------------------------------------------------------------------

struct ChunkScanOut {
    hits: HashMap<u64, (u8, String)>,
    main_missions: HashSet<String>,
    sub_missions: HashSet<String>,
    acts: HashSet<String>,
    plane_floors: HashSet<(String, String)>,
    pfg_triples: HashSet<(String, String, String)>,
    perf_ids: HashSet<String>,
}

#[inline]
const fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-')
}

#[inline]
const fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn scan_raw_chunk(chunk: &[u8], targets: &HashMap<u64, u8>) -> ChunkScanOut {
    let mut out = ChunkScanOut {
        hits: HashMap::new(),
        main_missions: HashSet::new(),
        sub_missions: HashSet::new(),
        acts: HashSet::new(),
        plane_floors: HashSet::new(),
        pfg_triples: HashSet::new(),
        perf_ids: HashSet::new(),
    };
    let mut scratch = String::with_capacity(256);

    let len = chunk.len();
    let mut i = 0usize;
    while i < len {
        // Fast skip non-path bytes
        if !is_path_byte(chunk[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < len && is_path_byte(chunk[i]) {
            i += 1;
        }
        let run_len = i - start;
        if run_len < 5 {
            continue;
        }
        // Safe: all bytes satisfy is_path_byte (pure ASCII).
        let Ok(tok) = std::str::from_utf8(&chunk[start..i]) else {
            continue;
        };

        // 1) Direct path probes
        if tok.contains('/') || tok.contains(".json") || tok.contains(".bytes") {
            scan_token_paths(tok, targets, &mut out.hits, &mut scratch);
        }

        // 2) Embedded Mission / SubMission / Act / P_F_G / DS / Story / BattlePerform IDs
        scan_token_ids(tok, &mut out);
    }

    out
}

fn scan_token_paths(
    tok: &str,
    targets: &HashMap<u64, u8>,
    hits: &mut HashMap<u64, (u8, String)>,
    scratch: &mut String,
) {
    // Check slices anchored at any known root prefix inside the token
    // (handles cases where a preceding ASCII length byte merged onto the token head!)
    for &prefix in EMBEDDED_ROOT_PREFIXES {
        let mut search_from = 0usize;
        while let Some(rel_pos) = tok[search_from..].find(prefix) {
            let abs_pos = search_from + rel_pos;
            let sub = &tok[abs_pos..];
            if sub.len() <= 260 {
                probe_embedded_subpath(sub, targets, hits, scratch);
            }
            search_from = abs_pos + prefix.len();
        }
    }

    // Check any ".json" terminator in the token (covers non-prefixed relative .json paths)
    let mut search_from = 0usize;
    while let Some(rel_pos) = tok[search_from..].find(".json") {
        let end = search_from + rel_pos + 5;
        let sub = &tok[..end];
        if sub.len() >= 6 && sub.len() <= 220 {
            probe_candidate(sub, targets, hits, scratch);
            // If byte 0 looks like a 1-byte ASCII varint length prefix for the rest of sub
            if usize::from(sub.as_bytes()[0]) == sub.len() - 1 {
                probe_candidate(&sub[1..], targets, hits, scratch);
            }
        }
        search_from = end;
    }
}

fn probe_embedded_subpath(
    sub: &str,
    targets: &HashMap<u64, u8>,
    hits: &mut HashMap<u64, (u8, String)>,
    scratch: &mut String,
) {
    // Probe full sub directly (covers Config/... without extension)
    probe_candidate(sub, targets, hits, scratch);

    // If sub contains a known extension followed by trailing binary-ASCII noise, also probe the
    // slice truncated right at the extension.
    for ext in [".json", ".bytes", ".prefab", ".playable"] {
        if let Some(pos) = sub.find(ext) {
            let trimmed = &sub[..pos + ext.len()];
            if ext == ".prefab" {
                if let Some(base) = trimmed.strip_suffix(".prefab")
                    && base.starts_with("Story/")
                {
                    let mut cand = String::with_capacity(base.len() + 5);
                    cand.push_str(base);
                    cand.push_str(".json");
                    probe_candidate(&cand, targets, hits, scratch);
                }
            } else if ext != ".playable" {
                probe_candidate(trimmed, targets, hits, scratch);
            }
        }
    }
}

fn scan_token_ids(tok: &str, out: &mut ChunkScanOut) {
    let bytes = tok.as_bytes();
    let n = bytes.len();

    // Scan Mission / MainMission / SubMission
    let mut pos = 0usize;
    while let Some(rel) = tok[pos..].find("Mission") {
        let after = pos + rel + 7;
        let dig_start = if after < n && bytes[after] == b'_' {
            after + 1
        } else {
            after
        };
        let dig_end = count_digits(bytes, dig_start);
        let dlen = dig_end - dig_start;
        if (7..=9).contains(&dlen) {
            let num = &tok[dig_start..dig_end];
            if dlen == 7 {
                out.main_missions.insert(num.to_owned());
            } else if dlen == 9 {
                out.sub_missions.insert(num.to_owned());
                out.main_missions.insert(num[..7].to_owned());
            }
        }
        pos = after;
    }

    // Scan Act_?(\d{7,11})
    pos = 0;
    while let Some(rel) = tok[pos..].find("Act") {
        let after = pos + rel + 3;
        let dig_start = if after < n && bytes[after] == b'_' {
            after + 1
        } else {
            after
        };
        let dig_end = count_digits(bytes, dig_start);
        let dlen = dig_end - dig_start;
        if (7..=11).contains(&dlen) {
            let num = &tok[dig_start..dig_end];
            out.acts.insert(num.to_owned());
            out.main_missions.insert(num[..7].to_owned());
        }
        pos = after;
    }

    // Scan P(\d{4,6})_F(\d{6,9})(?:_G(\d+))?
    pos = 0;
    while let Some(rel) = tok[pos..].find("_F") {
        let f_pos = pos + rel;
        let f_dig_start = f_pos + 2;
        let f_dig_end = count_digits(bytes, f_dig_start);
        let flen = f_dig_end - f_dig_start;
        if (6..=9).contains(&flen) {
            // Walk backwards from f_pos to find P(\d{4,6})
            let mut p_dig_start = f_pos;
            while p_dig_start > 0 && bytes[p_dig_start - 1].is_ascii_digit() {
                p_dig_start -= 1;
            }
            let plen = f_pos - p_dig_start;
            if (4..=6).contains(&plen) && p_dig_start > 0 && bytes[p_dig_start - 1] == b'P' {
                let plane = &tok[p_dig_start..f_pos];
                let floor = &tok[f_dig_start..f_dig_end];
                out.plane_floors
                    .insert((plane.to_owned(), floor.to_owned()));

                if f_dig_end + 2 < n && bytes[f_dig_end] == b'_' && bytes[f_dig_end + 1] == b'G' {
                    let g_start = f_dig_end + 2;
                    let g_end = count_digits(bytes, g_start);
                    if g_end > g_start {
                        out.pfg_triples.insert((
                            plane.to_owned(),
                            floor.to_owned(),
                            tok[g_start..g_end].to_owned(),
                        ));
                    }
                }
            }
        }
        pos = f_pos + 2;
    }

    // Scan \b((?:DS|Story|BattlePerform)\d{7,10})\b
    for &prefix in &["DS", "Story", "BattlePerform"] {
        pos = 0;
        while let Some(rel) = tok[pos..].find(prefix) {
            let p_start = pos + rel;
            let p_after = p_start + prefix.len();
            let boundary_before = p_start == 0 || !is_word_byte(bytes[p_start - 1]);
            if boundary_before {
                let dig_end = count_digits(bytes, p_after);
                let dlen = dig_end - p_after;
                let boundary_after = dig_end == n || !is_word_byte(bytes[dig_end]);
                if (7..=10).contains(&dlen) && boundary_after {
                    out.perf_ids.insert(tok[p_start..dig_end].to_owned());
                }
            }
            pos = p_after;
        }
    }
}

#[inline]
fn count_digits(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    i
}

#[allow(clippy::too_many_arguments)]
fn expand_pass1_templates(
    main_missions: &HashSet<String>,
    sub_missions: &HashSet<String>,
    acts: &HashSet<String>,
    plane_floors: &HashSet<(String, String)>,
    pfg_triples: &HashSet<(String, String, String)>,
    perf_ids: &HashSet<String>,
    targets: &HashMap<u64, u8>,
    resolved: &mut HashMap<u64, (u8, String)>,
    scratch: &mut String,
) {
    for mm in main_missions {
        for cand in [
            format!("Config/Level/Mission/{mm}/MissionInfo_{mm}.json"),
            format!("Config/Level/Mission/{mm}/Mission_{mm}.json"),
            format!("Config/Level/Mission/{mm}/MainMission_{mm}.json"),
            format!("Config/Level/Mission/{mm}/MissionPartial_{mm}.json"),
            format!("Config/Level/Mission/{mm}/MissionInfo_{mm}_Partial.json"),
            format!("Config/Level/Mission/{mm}/Act/Act{mm}.json"),
        ] {
            probe_candidate(&cand, targets, resolved, scratch);
        }
    }

    for sm in sub_missions {
        let mm = &sm[..7];
        for cand in [
            format!("Config/Level/Mission/{mm}/Mission_{sm}.json"),
            format!("Config/Level/Mission/{mm}/SubMission_{sm}.json"),
            format!("Config/Level/Mission/{mm}/Act/Act{sm}.json"),
            format!("Config/Level/Mission/{mm}/Act/Act_{sm}.json"),
        ] {
            probe_candidate(&cand, targets, resolved, scratch);
        }
    }

    for act in acts {
        let mm = &act[..7];
        for cand in [
            format!("Config/Level/Mission/{mm}/Act/Act{act}.json"),
            format!("Config/Level/Mission/{mm}/Act/Act_{act}.json"),
            format!("Config/Story/Act/Act{act}.json"),
        ] {
            probe_candidate(&cand, targets, resolved, scratch);
        }
    }

    for (pl, fl) in plane_floors {
        for cand in [
            format!("Config/LevelOutput/Floor/P{pl}_F{fl}.json"),
            format!("Config/LevelOutput/RuntimeFloor/P{pl}_F{fl}.json"),
            format!("Config/LevelOutput/Map/MapInfo_P{pl}_F{fl}.json"),
            format!("Config/LevelOutput/Floor/P{pl}_F{fl}_Layout.json"),
            format!("Config/LevelOutput/Floor/P{pl}_F{fl}_BakeLayout.json"),
            format!("Config/LevelOutput/SharedRuntimeFloor/P{pl}_F{fl}.json"),
        ] {
            probe_candidate(&cand, targets, resolved, scratch);
        }
    }

    for (pl, fl, gr) in pfg_triples {
        for cand in [
            format!(
                "Config/LevelOutput/Group/Groups_P{pl}_F{fl}/LevelGroup_P{pl}_F{fl}_G{gr}.json"
            ),
            format!(
                "Config/LevelOutput/RuntimeGroup/Groups_P{pl}_F{fl}/LevelGroup_P{pl}_F{fl}_G{gr}.json"
            ),
            format!(
                "Config/LevelOutput/SharedRuntimeGroup/Groups_P{pl}_F{fl}/LevelGroup_P{pl}_F{fl}_G{gr}.json"
            ),
            format!("Config/Level/GroupGraph/F{fl}/Group_F{fl}_G{gr}.json"),
        ] {
            probe_candidate(&cand, targets, resolved, scratch);
        }
    }

    for pid in perf_ids {
        if pid.starts_with("DS") && pid.len() >= 9 {
            let mm = &pid[2..9];
            for suf in ["", "_Region", "_Camera", "_Config", "_PerformanceRegion"] {
                for cand in [
                    format!("Story/Discussion/Mission/{mm}/{pid}{suf}.json"),
                    format!("Config/Story/Discussion/Mission/{mm}/{pid}{suf}.json"),
                    format!("Config/PerformanceRegion/{pid}{suf}.json"),
                    format!("Story/PerformanceRegion/{pid}{suf}.json"),
                ] {
                    probe_candidate(&cand, targets, resolved, scratch);
                }
            }
        } else if pid.starts_with("Story") && pid.len() >= 12 {
            let mm = &pid[5..12];
            for suf in ["", "_Region", "_Camera"] {
                for cand in [
                    format!("Story/Mission/{mm}/{pid}{suf}.json"),
                    format!("Config/Story/Mission/{mm}/{pid}{suf}.json"),
                    format!("Config/PerformanceRegion/{pid}{suf}.json"),
                ] {
                    probe_candidate(&cand, targets, resolved, scratch);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pass 2: ExcelOutput decoded string & ID harvester
// ---------------------------------------------------------------------------

struct ExcelHarvestOut {
    hits: HashMap<u64, (u8, String)>,
    ids: HashMap<(String, String), HashSet<i64>>,
}

fn harvest_excel_rows(
    row_class: &str,
    rows: &[Value],
    targets: &HashMap<u64, u8>,
) -> ExcelHarvestOut {
    let mut hits = HashMap::new();
    let mut ids: HashMap<(String, String), HashSet<i64>> = HashMap::new();
    let mut seen_direct: HashSet<String> = HashSet::new();
    let mut seen_prefixed: HashSet<String> = HashSet::new();
    let mut scratch = String::with_capacity(256);
    let mut joined = String::with_capacity(256);

    let rc_short = row_class.rsplit('.').next().unwrap_or(row_class);
    let rc_has_path_kw = EXCEL_PATH_KEYWORDS.iter().any(|kw| row_class.contains(kw));
    let collect_ids = [
        "Video",
        "CutScene",
        "LoopCG",
        "Tarot",
        "Book",
        "Subtitle",
        "FiveDim",
        "Elf",
        "Formula",
        "ClockPark",
        "Performance",
        "Dialogue",
        "Mission",
        "Rogue",
        "Story",
        "TrainParty",
        "Activity",
        "ChenLing",
        "Hipplen",
        "HeartDial",
        "Floor",
        "Plane",
        "Map",
    ]
    .iter()
    .any(|kw| row_class.contains(kw));

    for row in rows {
        if let Value::Obj(fields) = row {
            for (fname, fval) in fields {
                let field_has_path_kw =
                    rc_has_path_kw || EXCEL_PATH_KEYWORDS.iter().any(|kw| fname.contains(kw));
                if collect_ids
                    && (fname.contains("ID") || fname.contains("Id") || fname.contains("Key"))
                    && let Some(iv) = fval.as_i64()
                {
                    let set = ids.entry((rc_short.to_owned(), fname.clone())).or_default();
                    if set.len() < 15_001 {
                        set.insert(iv);
                    }
                }
                walk_excel_value(
                    fval,
                    field_has_path_kw,
                    targets,
                    &mut hits,
                    &mut seen_direct,
                    &mut seen_prefixed,
                    &mut scratch,
                    &mut joined,
                );
            }
        }
    }

    ExcelHarvestOut { hits, ids }
}

#[allow(clippy::too_many_arguments)]
fn walk_excel_value(
    val: &Value,
    try_prefixes: bool,
    targets: &HashMap<u64, u8>,
    hits: &mut HashMap<u64, (u8, String)>,
    seen_direct: &mut HashSet<String>,
    seen_prefixed: &mut HashSet<String>,
    scratch: &mut String,
    joined: &mut String,
) {
    match val {
        Value::Str(s) => {
            if s.len() < 3 || s.len() > 280 {
                return;
            }
            if (s.contains('/')
                || s.contains(".json")
                || s.contains(".bytes")
                || s.starts_with("Config"))
                && !seen_direct.contains(s.as_str())
            {
                seen_direct.insert(s.clone());
                probe_candidate(s, targets, hits, scratch);
            }
            if try_prefixes && !s.starts_with("BakedConfig/") && !seen_prefixed.contains(s.as_str())
            {
                seen_prefixed.insert(s.clone());
                for &pref in EXCEL_PATH_PREFIXES {
                    joined.clear();
                    joined.push_str(pref);
                    joined.push_str(s);
                    probe_candidate(joined, targets, hits, scratch);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                walk_excel_value(
                    item,
                    try_prefixes,
                    targets,
                    hits,
                    seen_direct,
                    seen_prefixed,
                    scratch,
                    joined,
                );
            }
        }
        Value::Map(pairs) => {
            for (k, v) in pairs {
                walk_excel_value(
                    k,
                    try_prefixes,
                    targets,
                    hits,
                    seen_direct,
                    seen_prefixed,
                    scratch,
                    joined,
                );
                walk_excel_value(
                    v,
                    try_prefixes,
                    targets,
                    hits,
                    seen_direct,
                    seen_prefixed,
                    scratch,
                    joined,
                );
            }
        }
        Value::Obj(fields) => {
            for (fname, fval) in fields {
                let nested_pref =
                    try_prefixes || EXCEL_PATH_KEYWORDS.iter().any(|kw| fname.contains(kw));
                walk_excel_value(
                    fval,
                    nested_pref,
                    targets,
                    hits,
                    seen_direct,
                    seen_prefixed,
                    scratch,
                    joined,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Pass 3: Recursive decoded container string harvester
// ---------------------------------------------------------------------------

fn walk_container_value(
    val: &Value,
    parent_dir: &str,
    targets: &HashMap<u64, u8>,
    hits: &mut HashMap<u64, (u8, String)>,
    scratch: &mut String,
) {
    match val {
        Value::Str(s) => {
            if s.len() < 3 || s.len() > 280 {
                return;
            }
            probe_candidate(s, targets, hits, scratch);
            if !parent_dir.is_empty() && !s.starts_with("BakedConfig/") {
                let mut rel = String::with_capacity(parent_dir.len() + s.len() + 12);
                rel.push_str(parent_dir);
                rel.push('/');
                rel.push_str(s);
                probe_candidate(&rel, targets, hits, scratch);

                rel.clear();
                rel.push_str(parent_dir);
                rel.push_str("/Section/");
                rel.push_str(s);
                probe_candidate(&rel, targets, hits, scratch);

                rel.clear();
                rel.push_str(parent_dir);
                rel.push_str("/Sections/");
                rel.push_str(s);
                probe_candidate(&rel, targets, hits, scratch);
            }
        }
        Value::List(items) => {
            for item in items {
                walk_container_value(item, parent_dir, targets, hits, scratch);
            }
        }
        Value::Map(pairs) => {
            for (k, v) in pairs {
                walk_container_value(k, parent_dir, targets, hits, scratch);
                walk_container_value(v, parent_dir, targets, hits, scratch);
            }
        }
        Value::Obj(fields) => {
            for (_, v) in fields {
                walk_container_value(v, parent_dir, targets, hits, scratch);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Small pure helpers
// ---------------------------------------------------------------------------

/// Extracts lowercase CamelCase words of length >= 3 (`[A-Z][a-z]{2,}`).
fn extract_camel_words(name: &str) -> Vec<String> {
    static CAMEL_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(re) = CAMEL_RE
        .get_or_init(|| Regex::new(r"[A-Z][a-z]{2,}").ok())
        .as_ref()
    else {
        return Vec::new();
    };
    re.find_iter(name)
        .map(|m| m.as_str().to_ascii_lowercase())
        .collect()
}

fn push_i64(buf: &mut String, v: i64) {
    use std::fmt::Write as _;
    let _ = write!(buf, "{v}");
}
