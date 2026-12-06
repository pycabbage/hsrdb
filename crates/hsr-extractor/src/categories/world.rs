//! Category 14: `world/` — Real named worlds (`world/areas/{world_id}.txt`), individual
//! Data Bank Terms categorized by official `NounAtlas.Type`
//! (`world/terms/{nouns,aeons,factions}/{term_id}.txt`), individual Amphoreus Titans
//! (`world/titans/{titan_id}.txt`), and global landmarks & exploration mechanics
//! (`world/landmarks/{common,exploration}.txt`).
//!
//! Strict metadata vs payload separation:
//! - `.txt.metadata.json` holds `title` (real `TextMap` string or `""`), IDs, plane/floor
//!   hierarchies, space types, map shortcuts, room sub-areas, and atlas category metadata.
//! - `.txt` holds pure, clean, readable in-game text only — zero synthetic headings, zero
//!   `[id]` prefixes, zero `WorldID:`/`Updated By:`/`Unlock:` metadata leaks, and zero hollow
//!   worlds (such as unnamed internal `World 999`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use hsr_designdata::Value;
use hsr_text::ParamSpec;
use rayon::prelude::*;
use serde_json::json;

use crate::context::LangContext;
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Data Bank `AtlasConfig.ID` for Terms (`固有名詞` / `Terms` / `专有名词`).
const ATLAS_TERMS_ID: i64 = 5;

/// Deduplicated `(Name, Desc)` entry for a single `MappingInfo.ID` across `WorldLevel` rows.
struct MappingInfoEntry {
    variants: Vec<(String, String)>,
    hashes: BTreeSet<u64>,
    source_files: BTreeSet<String>,
}

/// Extracts all structured documents for `world/`.
#[allow(clippy::too_many_lines)]
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let claimed = claim_world_tables(ctx);
    let repo = ctx.repo();

    // -------------------------------------------------------------------------
    // 1. Collect real named worlds from WorldDataConfig (skip unnamed internal worlds like 999)
    // -------------------------------------------------------------------------
    let mut worlds: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in repo.rows("WorldDataConfig") {
        let Some(wid) = row.field("ID").and_then(Value::as_i64) else {
            continue;
        };
        let has_name = ctx
            .resolve_field_untracked(row, "WorldName")
            .is_some_and(|s| !s.trim().is_empty());
        if has_name {
            worlds.insert(wid, row);
        }
    }

    let mut planes_by_id: BTreeMap<i64, (&Value, &str)> = BTreeMap::new();
    let mut plane_to_world: HashMap<i64, i64> = HashMap::new();
    let mut planes_by_world: HashMap<i64, Vec<i64>> = HashMap::new();
    for stem in ["MazePlane", "MazePlaneLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(pid) = row.field("PlaneID").and_then(Value::as_i64) {
                planes_by_id.insert(pid, (row, bpath));
                if let Some(wid) = row.field("WorldID").and_then(Value::as_i64) {
                    plane_to_world.insert(pid, wid);
                    planes_by_world.entry(wid).or_default().push(pid);
                }
            }
        }
    }
    for pids in planes_by_world.values_mut() {
        pids.sort_unstable();
        pids.dedup();
    }

    let mut floors_by_id: BTreeMap<i64, (&Value, &str)> = BTreeMap::new();
    let mut floors_by_plane: HashMap<i64, Vec<i64>> = HashMap::new();
    for stem in ["MazeFloor", "MazeFloorLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(fid) = row.field("FloorID").and_then(Value::as_i64) {
                floors_by_id.insert(fid, (row, bpath));
            }
        }
    }
    let mut floor_to_plane: HashMap<i64, i64> = HashMap::new();
    for (&pid, &(prow, _)) in &planes_by_id {
        if let Some(sfid) = prow.field("StartFloorID").and_then(Value::as_i64)
            && sfid > 0
        {
            floor_to_plane.insert(sfid, pid);
            floors_by_plane.entry(pid).or_default().push(sfid);
        }
        if let Some(flist) = prow.field("FloorIDList").and_then(Value::as_list) {
            for fv in flist {
                if let Some(fid) = fv.as_i64()
                    && fid > 0
                {
                    floor_to_plane.insert(fid, pid);
                    floors_by_plane.entry(pid).or_default().push(fid);
                }
            }
        }
    }
    for &fid in floors_by_id.keys() {
        if let std::collections::hash_map::Entry::Vacant(e) = floor_to_plane.entry(fid) {
            let inferred_pid = fid / 1_000;
            if planes_by_id.contains_key(&inferred_pid) {
                e.insert(inferred_pid);
                floors_by_plane.entry(inferred_pid).or_default().push(fid);
            }
        }
    }
    for fids in floors_by_plane.values_mut() {
        fids.sort_unstable();
        fids.dedup();
    }

    // Entrance -> PlaneID
    let mut entrance_to_plane: HashMap<i64, i64> = HashMap::new();
    for stem in ["MapEntrance", "MapEntranceLD"] {
        for row in repo.rows(stem) {
            if let Some(eid) = row.field("ID").and_then(Value::as_i64)
                && let Some(pid) = row.field("PlaneID").and_then(Value::as_i64)
            {
                entrance_to_plane.insert(eid, pid);
            }
        }
    }

    // TeleportConfig.ID -> PlaneID (491/491 Space Anchors)
    let mut teleport_to_plane: HashMap<i64, i64> = HashMap::new();
    for row in repo.rows("TeleportConfig") {
        if let Some(tid) = row.field("ID").and_then(Value::as_i64)
            && let Some(pid) = row.field("PlaneID").and_then(Value::as_i64)
        {
            teleport_to_plane.insert(tid, pid);
        }
    }

    // MappingInfoEntranceConfig.ID -> EntranceID
    let mut mi_entrance_to_eid: HashMap<i64, i64> = HashMap::new();
    for row in repo.rows("MappingInfoEntranceConfig") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64)
            && let Some(eid) = row.field("EntranceID").and_then(Value::as_i64)
        {
            mi_entrance_to_eid.insert(id, eid);
        }
    }

    // MapShortCutConfig: MappingInfoID -> EntranceID & shortcuts by WorldID
    let mut shortcut_mi_to_eid: HashMap<i64, i64> = HashMap::new();
    let mut shortcuts_by_world: HashMap<i64, Vec<&Value>> = HashMap::new();
    let mut unlinked_shortcuts: Vec<&Value> = Vec::new();
    for row in repo.rows("MapShortCutConfig") {
        let eid = row.field("EntranceID").and_then(Value::as_i64);
        let mi_id = row.field("MappingInfoID").and_then(Value::as_i64);
        if let (Some(mid), Some(e)) = (mi_id, eid)
            && mid > 0
            && e > 0
        {
            shortcut_mi_to_eid.insert(mid, e);
        }
        let wid = eid
            .and_then(|e| entrance_to_plane.get(&e))
            .and_then(|pid| plane_to_world.get(pid))
            .copied();
        if let Some(w) = wid
            && worlds.contains_key(&w)
        {
            shortcuts_by_world.entry(w).or_default().push(row);
        } else {
            unlinked_shortcuts.push(row);
        }
    }

    // NavMapTab (82 rows, 81 zone lore descriptions!) grouped by WorldID
    let mut nav_tabs_by_world: HashMap<i64, Vec<&Value>> = HashMap::new();
    let mut unlinked_nav_tabs: Vec<&Value> = Vec::new();
    for row in repo.rows("NavMapTab") {
        if let Some(wid) = row.field("WorldID").and_then(Value::as_i64)
            && worlds.contains_key(&wid)
        {
            nav_tabs_by_world.entry(wid).or_default().push(row);
        } else {
            unlinked_nav_tabs.push(row);
        }
    }
    for tabs in nav_tabs_by_world.values_mut() {
        tabs.sort_by_key(|r| {
            (
                r.field("SortID").and_then(Value::as_i64).unwrap_or(0),
                r.field("ID").and_then(Value::as_i64).unwrap_or(0),
            )
        });
    }

    // MapSpaceTypeConfig by MapSpaceType
    let mut space_type_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in repo.rows("MapSpaceTypeConfig") {
        if let Some(st) = row.field("MapSpaceType").and_then(Value::as_i64) {
            space_type_by_id.insert(st, row);
        }
    }

    // SubNavMapName grouped by FloorID
    let mut sub_nav_by_floor: HashMap<i64, Vec<&Value>> = HashMap::new();
    for row in repo.rows("SubNavMapName") {
        if let Some(fid) = row.field("FloorID").and_then(Value::as_i64) {
            sub_nav_by_floor.entry(fid).or_default().push(row);
        }
    }

    // Index AvatarSkillConfig(+LD) Lv.1 ParamList for MazeSkill(+LD).RelatedAvatarSkill join
    let mut avatar_skill_lv1_params: HashMap<i64, (Vec<i64>, &str)> = HashMap::new();
    for stem in ["AvatarSkillConfig", "AvatarSkillConfigLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let bpath = table.baked_path.as_str();
        for row in &table.rows {
            if let Some(skid) = row.field("SkillID").and_then(Value::as_i64) {
                let lv = row.field("Level").and_then(Value::as_i64).unwrap_or(1);
                if lv == 1 || !avatar_skill_lv1_params.contains_key(&skid) {
                    let params = ctx.extract_fixpoints(row, "ParamList");
                    if !params.is_empty() {
                        avatar_skill_lv1_params.insert(skid, (params, bpath));
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 2. Group & deduplicate MappingInfo across WorldLevel, then run 6-tier FK join
    // -------------------------------------------------------------------------
    let mut mi_rows_by_id: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in repo.rows("MappingInfo") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            mi_rows_by_id.entry(id).or_default().push(row);
        }
    }
    for list in mi_rows_by_id.values_mut() {
        list.sort_by_key(|r| r.field("WorldLevel").and_then(Value::as_i64).unwrap_or(0));
    }

    // Tiers (1)-(5) first
    let mut mi_world_map: HashMap<i64, (i64, BTreeSet<String>)> = HashMap::new();
    let mut unresolved_mi_ids: HashSet<i64> = HashSet::new();

    for &mid in mi_rows_by_id.keys() {
        if let Some((wid, bridge_tables)) = resolve_mapping_info_tiers_1_to_5(
            mid,
            &teleport_to_plane,
            &entrance_to_plane,
            &mi_entrance_to_eid,
            &shortcut_mi_to_eid,
            &plane_to_world,
            &worlds,
        ) {
            let mut srcs = BTreeSet::new();
            for tbl in bridge_tables {
                if let Some(p) = repo.baked_path(tbl) {
                    srcs.insert(p.to_owned());
                }
            }
            mi_world_map.insert(mid, (wid, srcs));
        } else {
            unresolved_mi_ids.insert(mid);
        }
    }

    // Tier (6): B1 SharedRuntimeGroup PropList[].MappingInfoID (only for unresolved IDs!)
    if !unresolved_mi_ids.is_empty() {
        let srg_paths = repo.iter_paths_with_prefix("Config/LevelOutput/SharedRuntimeGroup/");
        if !srg_paths.is_empty() {
            let hits: Vec<(i64, i64, String)> = srg_paths
                .par_iter()
                .filter_map(|&bpath| {
                    let plane_id = parse_plane_id_from_path(bpath)?;
                    let wid = *plane_to_world.get(&plane_id)?;
                    if !worlds.contains_key(&wid) {
                        return None;
                    }
                    let cfg = repo.decode_config_shared(bpath).ok()??;
                    let mut found = Vec::new();
                    collect_prop_mapping_info_ids(&cfg, &unresolved_mi_ids, &mut found);
                    if found.is_empty() {
                        None
                    } else {
                        Some(
                            found
                                .into_iter()
                                .map(|mid| (mid, wid, bpath.to_owned()))
                                .collect::<Vec<_>>(),
                        )
                    }
                })
                .flatten()
                .collect();

            let mut by_mid: HashMap<i64, (BTreeSet<i64>, BTreeSet<String>)> = HashMap::new();
            for (mid, wid, bpath) in hits {
                let entry = by_mid.entry(mid).or_default();
                entry.0.insert(wid);
                entry.1.insert(bpath);
            }
            for (mid, (wids, bpaths)) in by_mid {
                if wids.len() == 1
                    && let Some(&only_wid) = wids.iter().next()
                {
                    mi_world_map.insert(mid, (only_wid, bpaths));
                }
            }
        }
    }

    // Deduplicate identical (Name, Desc) across WorldLevel for every MappingInfo ID
    let mi_bpath = repo.baked_path("MappingInfo").map(str::to_owned);
    let mut world_landmarks: HashMap<i64, Vec<MappingInfoEntry>> = HashMap::new();
    let mut common_landmarks: Vec<MappingInfoEntry> = Vec::new();

    for (mid, rows) in &mi_rows_by_id {
        let mut entry_hashes = BTreeSet::new();
        let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
        let mut variants: Vec<(String, String)> = Vec::new();

        for row in rows {
            let name = ctx
                .resolve_field(row, "Name", &mut entry_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let desc = ctx
                .resolve_field(row, "Desc", &mut entry_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            if name.is_empty() && desc.is_empty() {
                continue;
            }
            if seen_pairs.insert((name.clone(), desc.clone())) {
                variants.push((name, desc));
            }
        }

        if variants.is_empty() && entry_hashes.is_empty() {
            continue;
        }

        let mut sources = BTreeSet::new();
        if let Some(ref p) = mi_bpath {
            sources.insert(p.clone());
        }
        if let Some((wid, bridge_srcs)) = mi_world_map.get(mid) {
            sources.extend(bridge_srcs.iter().cloned());
            world_landmarks
                .entry(*wid)
                .or_default()
                .push(MappingInfoEntry {
                    variants,
                    hashes: entry_hashes,
                    source_files: sources,
                });
        } else {
            common_landmarks.push(MappingInfoEntry {
                variants,
                hashes: entry_hashes,
                source_files: sources,
            });
        }
    }

    // -------------------------------------------------------------------------
    // 3. Emit `world/areas/{world_id}.txt` for each real named world
    // -------------------------------------------------------------------------
    let mut docs = Vec::with_capacity(worlds.len() + 120);
    let mut covered_hashes: HashSet<u64> = HashSet::new();
    let mut consumed_planes: HashSet<i64> = HashSet::new();
    let mut consumed_floors: HashSet<i64> = HashSet::new();

    for (&wid, &wrow) in &worlds {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = repo.baked_path("WorldDataConfig") {
            source_files.insert(p.to_owned());
        }

        let title = ctx.resolve_title_field(wrow, "WorldName", &mut doc_hashes);
        let world_desc = ctx
            .resolve_field(wrow, "WorldDesc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let simple_desc = ctx
            .resolve_field(wrow, "SimpleWorldDesc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let lang_name = ctx
            .resolve_field(wrow, "WorldLanguageName", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        // Collect space types into metadata (recording hashes cleanly)
        let mut space_types: Vec<String> = Vec::new();
        if let Some(st_list) = wrow.field("MapSpaceTypeList").and_then(Value::as_list) {
            for st_val in st_list {
                if let Some(st_id) = st_val.as_i64()
                    && let Some(&st_row) = space_type_by_id.get(&st_id)
                    && let Some(sname) = ctx.resolve_field(st_row, "Name", &mut doc_hashes)
                {
                    let trimmed = sname.trim();
                    if !trimmed.is_empty() {
                        if let Some(p) = repo.baked_path("MapSpaceTypeConfig") {
                            source_files.insert(p.to_owned());
                        }
                        if !space_types.iter().any(|x| x == trimmed) {
                            space_types.push(trimmed.to_owned());
                        }
                    }
                }
            }
        }

        // Collect Planes, Floors, MapLayers, SubNavMapName into structured metadata (recording all hashes!)
        let mut plane_count = 0usize;
        let mut floor_count = 0usize;
        let mut plane_meta: Vec<serde_json::Value> = Vec::new();
        if let Some(pids) = planes_by_world.get(&wid) {
            for &pid in pids {
                let Some(&(prow, pbpath)) = planes_by_id.get(&pid) else {
                    continue;
                };
                consumed_planes.insert(pid);
                source_files.insert(pbpath.to_owned());
                plane_count += 1;

                let pname = ctx
                    .resolve_field(prow, "PlaneName", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();

                let mut floor_names: Vec<String> = Vec::new();
                if let Some(fids) = floors_by_plane.get(&pid) {
                    for &fid in fids {
                        let Some(&(frow, fbpath)) = floors_by_id.get(&fid) else {
                            continue;
                        };
                        consumed_floors.insert(fid);
                        source_files.insert(fbpath.to_owned());
                        floor_count += 1;

                        let fname = ctx
                            .resolve_field(frow, "FloorName", &mut doc_hashes)
                            .map(|s| s.trim().to_owned())
                            .unwrap_or_default();
                        if !fname.is_empty() && !floor_names.iter().any(|x| x == &fname) {
                            floor_names.push(fname);
                        }
                        if let Some(layers) =
                            frow.field("MapLayerNameList").and_then(Value::as_list)
                        {
                            for lv in layers {
                                let _ = ctx.resolve_text_id(lv, &mut doc_hashes);
                            }
                        }
                        if let Some(sub_rows) = sub_nav_by_floor.get(&fid) {
                            if let Some(p) = repo.baked_path("SubNavMapName") {
                                source_files.insert(p.to_owned());
                            }
                            for sr in sub_rows {
                                if let Some(sn) = ctx.resolve_field(sr, "Name", &mut doc_hashes) {
                                    let trimmed = sn.trim();
                                    if !trimmed.is_empty()
                                        && !floor_names.iter().any(|x| x == trimmed)
                                    {
                                        floor_names.push(trimmed.to_owned());
                                    }
                                }
                            }
                        }
                    }
                }

                if !pname.is_empty() || !floor_names.is_empty() {
                    plane_meta.push(json!({
                        "plane_id": pid,
                        "plane_name": pname,
                        "floors": floor_names,
                    }));
                }
            }
        }

        // Map shortcuts linked to this world -> metadata (recording hashes!)
        let mut shortcuts_meta: Vec<String> = Vec::new();
        if let Some(scs) = shortcuts_by_world.get(&wid) {
            for sc in scs {
                if let Some(sname) = ctx.resolve_field(sc, "Name", &mut doc_hashes) {
                    let trimmed = sname.trim();
                    if !trimmed.is_empty() {
                        if let Some(p) = repo.baked_path("MapShortCutConfig") {
                            source_files.insert(p.to_owned());
                        }
                        if !shortcuts_meta.iter().any(|x| x == trimmed) {
                            shortcuts_meta.push(trimmed.to_owned());
                        }
                    }
                }
            }
        }

        // Astral Express Party Car / Room Sub-Areas (WorldID == 100) -> metadata (recording hashes!)
        let mut room_sub_areas: Vec<String> = Vec::new();
        if wid == 100 {
            for sa in repo.rows("PlayerRoomSubAreaConfig") {
                if let Some(name) = ctx.resolve_field(sa, "Name", &mut doc_hashes) {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        if let Some(p) = repo.baked_path("PlayerRoomSubAreaConfig") {
                            source_files.insert(p.to_owned());
                        }
                        if !room_sub_areas.iter().any(|x| x == trimmed) {
                            room_sub_areas.push(trimmed.to_owned());
                        }
                    }
                }
            }
        }

        // Build clean pure in-game text body:
        // 1. World description(s)
        // 2. NavMapTab area names + zone lore descriptions
        // 3. Space Anchors / Waypoints / Landmarks (MappingInfo)
        let mut sections: Vec<String> = Vec::new();

        let mut world_intro: Vec<String> = Vec::new();
        if !world_desc.is_empty() {
            world_intro.push(world_desc.clone());
        }
        if !simple_desc.is_empty() && simple_desc != world_desc {
            world_intro.push(simple_desc);
        }
        if !world_intro.is_empty() {
            sections.push(world_intro.join("\n\n"));
        }

        let mut seen_blocks: HashSet<String> = HashSet::new();

        if let Some(tabs) = nav_tabs_by_world.get(&wid) {
            let mut area_blocks: Vec<String> = Vec::new();
            for tab in tabs {
                let tid = tab.field("ID").and_then(Value::as_i64).unwrap_or(0);
                let tname = ctx
                    .resolve_field(tab, "Name", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let tdesc = ctx
                    .resolve_field(tab, "Desc", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let floor_label = if tname.is_empty() {
                    floors_by_id
                        .get(&tid)
                        .and_then(|(frow, _)| ctx.resolve_field(frow, "FloorName", &mut doc_hashes))
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default()
                } else {
                    tname
                };
                if floor_label.is_empty() && tdesc.is_empty() {
                    continue;
                }
                if let Some(p) = repo.baked_path("NavMapTab") {
                    source_files.insert(p.to_owned());
                }
                let blk = if !floor_label.is_empty() && !tdesc.is_empty() {
                    format!("## {floor_label}\n{tdesc}")
                } else if !tdesc.is_empty() {
                    tdesc
                } else {
                    format!("## {floor_label}")
                };
                if seen_blocks.insert(blk.clone()) {
                    area_blocks.push(blk);
                }
            }
            if !area_blocks.is_empty() {
                sections.push(area_blocks.join("\n\n"));
            }
        }

        let mut landmark_count = 0usize;
        if let Some(entries) = world_landmarks.get(&wid)
            && !entries.is_empty()
        {
            let mut lm_blocks: Vec<String> = Vec::new();
            for entry in entries {
                doc_hashes.extend(entry.hashes.iter().copied());
                source_files.extend(entry.source_files.iter().cloned());
                for (name, desc) in &entry.variants {
                    let blk = if !name.is_empty() && !desc.is_empty() {
                        format!("## {name}\n{desc}")
                    } else if !desc.is_empty() {
                        desc.clone()
                    } else if !name.is_empty() {
                        name.clone()
                    } else {
                        continue;
                    };
                    if seen_blocks.insert(blk.clone()) {
                        landmark_count += 1;
                        lm_blocks.push(blk);
                    }
                }
            }
            if !lm_blocks.is_empty() {
                sections.push(lm_blocks.join("\n\n"));
            }
        }

        let body = sections.join("\n\n---\n\n");
        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        covered_hashes.extend(doc_hashes.iter().copied());

        let rel_path = format!("world/areas/{wid}");
        let doc = Document::new(rel_path, Category::World, "areas", title, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "world_id": wid }))
            .with_details(json!({
                "world_id": wid,
                "world_language_name": lang_name,
                "space_types": space_types,
                "planes": plane_meta,
                "shortcuts": shortcuts_meta,
                "room_sub_areas": room_sub_areas,
                "plane_count": plane_count,
                "floor_count": floor_count,
                "landmark_count": landmark_count,
            }));
        docs.push(doc);
    }

    // -------------------------------------------------------------------------
    // 4. Emit `world/terms/{term_id}.txt` (1 file per Data Bank Term, merging revisions)
    // -------------------------------------------------------------------------
    let term_docs = extract_data_bank_terms(ctx);
    for doc in term_docs {
        covered_hashes.extend(doc.referenced_hash64.iter().copied());
        docs.push(doc);
    }

    // -------------------------------------------------------------------------
    // 5. Emit `world/titans/{titan_id}.txt` (1 file per Titan, merging revisions)
    // -------------------------------------------------------------------------
    let titan_docs = extract_amphoreus_titans(ctx);
    for doc in titan_docs {
        covered_hashes.extend(doc.referenced_hash64.iter().copied());
        docs.push(doc);
    }

    // -------------------------------------------------------------------------
    // 6. Emit `world/landmarks/common.txt` (global multi-world MappingInfo with real descs)
    //    and `world/landmarks/exploration.txt` (MazeSkill+LD joined to AvatarSkillConfig +
    //    shared exploration/puzzle tables)
    // -------------------------------------------------------------------------
    if let Some(doc) = extract_global_landmarks(ctx, &common_landmarks) {
        covered_hashes.extend(doc.referenced_hash64.iter().copied());
        docs.push(doc);
    }

    if let Some(doc) = extract_shared_exploration(
        ctx,
        &claimed,
        &avatar_skill_lv1_params,
        &unlinked_nav_tabs,
        &unlinked_shortcuts,
        &planes_by_id,
        &consumed_planes,
        &floors_by_id,
        &consumed_floors,
        &covered_hashes,
    ) {
        docs.push(doc);
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

/// Claims all world/map/landmark/exploration/atlas `ExcelOutput` tables (`02` §5 Cat 14 + `#93`).
fn claim_world_tables(ctx: &LangContext<'_>) -> Vec<String> {
    let mut claimed = Vec::new();
    for stem in ctx.repo().all_tables_sorted() {
        if is_world_table(stem) {
            ctx.claim_table(stem);
            claimed.push(stem.clone());
        }
    }
    for base in [
        "MazePlane",
        "MazeFloor",
        "MapEntrance",
        "MazeProp",
        "MazeSkill",
    ] {
        ctx.claim_table_with_ld(base);
    }
    for single in [
        "WorldDataConfig",
        "WorldLevelConfig",
        "MappingInfo",
        "MappingInfoConnection",
        "MappingInfoEntranceConfig",
        "TeleportConfig",
        "NavMapTab",
        "MapSpaceTypeConfig",
        "SubNavMap",
        "SubNavMapName",
        "MapProgressConfig",
        "MapShortCutConfig",
        "MapEntranceGroup",
        "MapEntranceUnlock",
        "MazeFloorConnectivity",
        "MazeFloorUnlock",
        "MazeSkillTest",
        "SpecialNPCMazeSkill",
        "NounAtlas",
        "NounAtlasChangeInfo",
        "TitanAtlas",
        "TitanAtlasGroup",
        "TitanAtlasChangeInfo",
        "TitanAtlasVoicePool",
        "MiniMapIcon",
        "PlayerRoomSubAreaConfig",
    ] {
        ctx.claim_table(single);
    }
    claimed
}

fn is_world_table(stem: &str) -> bool {
    stem.starts_with("WorldDataConfig")
        || stem.starts_with("WorldLevel")
        || stem.starts_with("MazePlane")
        || stem.starts_with("MazeFloor")
        || stem.starts_with("MapEntrance")
        || stem.starts_with("MappingInfo")
        || stem.starts_with("TeleportConfig")
        || stem.starts_with("NavMapTab")
        || stem.starts_with("MapSpaceType")
        || stem.starts_with("SubNavMap")
        || stem.starts_with("MapProgress")
        || stem.starts_with("MapShortCut")
        || stem.starts_with("MazeProp")
        || stem.starts_with("MazeSkill")
        || stem.starts_with("MazePuzzle")
        || stem.starts_with("MazeGroup")
        || stem.starts_with("FloorName")
        || stem.starts_with("Area")
        || stem.starts_with("NounAtlas")
        || stem.starts_with("TitanAtlas")
        || stem.starts_with("MiniMapIcon")
        || stem.starts_with("PlayerRoomSubArea")
        || stem == "SpecialNPCMazeSkill"
}

/// Resolves `MappingInfo.ID -> WorldID` across Tiers (1)–(5) (`#93`).
fn resolve_mapping_info_tiers_1_to_5(
    mid: i64,
    teleport_to_plane: &HashMap<i64, i64>,
    entrance_to_plane: &HashMap<i64, i64>,
    mi_entrance_to_eid: &HashMap<i64, i64>,
    shortcut_mi_to_eid: &HashMap<i64, i64>,
    plane_to_world: &HashMap<i64, i64>,
    worlds: &BTreeMap<i64, &Value>,
) -> Option<(i64, Vec<&'static str>)> {
    if let Some(&pid) = teleport_to_plane.get(&mid)
        && let Some(&wid) = plane_to_world.get(&pid)
        && worlds.contains_key(&wid)
    {
        return Some((wid, vec!["TeleportConfig", "MazePlane"]));
    }

    if let Some(&pid) = entrance_to_plane.get(&mid)
        && let Some(&wid) = plane_to_world.get(&pid)
        && worlds.contains_key(&wid)
    {
        return Some((wid, vec!["MapEntrance", "MazePlane"]));
    }

    if let Some(&eid) = mi_entrance_to_eid.get(&mid)
        && let Some(&pid) = entrance_to_plane.get(&eid)
        && let Some(&wid) = plane_to_world.get(&pid)
        && worlds.contains_key(&wid)
    {
        return Some((
            wid,
            vec!["MappingInfoEntranceConfig", "MapEntrance", "MazePlane"],
        ));
    }

    if let Some(&eid) = shortcut_mi_to_eid.get(&mid)
        && let Some(&pid) = entrance_to_plane.get(&eid)
        && let Some(&wid) = plane_to_world.get(&pid)
        && worlds.contains_key(&wid)
    {
        return Some((wid, vec!["MapShortCutConfig", "MapEntrance", "MazePlane"]));
    }

    let div_pid = mid / 100;
    if div_pid > 0
        && let Some(&wid) = plane_to_world.get(&div_pid)
        && worlds.contains_key(&wid)
    {
        return Some((wid, vec!["MazePlane"]));
    }

    None
}

/// Parses `PlaneID` from a `SharedRuntimeGroup` path such as
/// `BakedConfig/Config/LevelOutput/SharedRuntimeGroup/Groups_P20332_F20332001/LevelGroup_P20332_F20332001_G9.bytes`.
fn parse_plane_id_from_path(path: &str) -> Option<i64> {
    let bytes = path.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'P' && (i == 0 || bytes[i - 1] == b'_' || bytes[i - 1] == b'/') {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end - start >= 4
                && let Ok(pid) = path[start..end].parse::<i64>()
            {
                return Some(pid);
            }
        }
    }
    None
}

/// Collects `PropList[].MappingInfoID` matching `target_ids` from a decoded `SharedRuntimeGroup`.
fn collect_prop_mapping_info_ids(val: &Value, target_ids: &HashSet<i64>, out: &mut Vec<i64>) {
    if let Some(prop_list) = val.field("PropList").and_then(Value::as_list) {
        for prop in prop_list {
            if let Some(mid) = prop.field("MappingInfoID").and_then(Value::as_i64)
                && target_ids.contains(&mid)
            {
                out.push(mid);
            }
        }
        return;
    }
    match val {
        Value::Obj(fields) => {
            for (k, v) in fields {
                if k == "MappingInfoID" {
                    if let Some(mid) = v.as_i64()
                        && target_ids.contains(&mid)
                    {
                        out.push(mid);
                    }
                } else if k == "PropList" {
                    collect_prop_mapping_info_ids(v, target_ids, out);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                if let Some(mid) = item.field("MappingInfoID").and_then(Value::as_i64)
                    && target_ids.contains(&mid)
                {
                    out.push(mid);
                }
            }
        }
        _ => {}
    }
}

/// Maps official `NounAtlas.Type` (`1`, `2`, `3`) to its clean path slug and subcategory.
const fn noun_type_bucket(noun_type: i64) -> (&'static str, &'static str) {
    match noun_type {
        1 => ("nouns", "terms/nouns"),
        2 => ("aeons", "terms/aeons"),
        3 => ("factions", "terms/factions"),
        _ => ("other", "terms/other"),
    }
}

/// Resolves the `MainMissionID` referenced by an `AtlasUnlockData` row (`Type == 1` holds
/// `MainMissionID`; `Type == 7` holds `SubMissionID`, where `SubMissionID / 100` is the
/// owning `MainMissionID`).
fn resolve_atlas_unlock_mission_id(
    unlock_row: &Value,
    main_missions_by_id: &HashMap<i64, &Value>,
) -> Option<i64> {
    let conds = unlock_row.field("Conditions").and_then(Value::as_list)?;
    for cond in conds {
        let cond_type = cond.field("Type").and_then(Value::as_i64).unwrap_or(0);
        let raw_param = cond.field("Param").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str()?.trim().parse::<i64>().ok())
        });
        let Some(param) = raw_param else {
            continue;
        };
        if param <= 0 {
            continue;
        }
        if cond_type == 7 {
            let mm_id = param / 100;
            if main_missions_by_id.contains_key(&mm_id) {
                return Some(mm_id);
            }
        } else if main_missions_by_id.contains_key(&param) {
            return Some(param);
        } else {
            let mm_id = param / 100;
            if main_missions_by_id.contains_key(&mm_id) {
                return Some(mm_id);
            }
        }
    }
    None
}

/// Resolves `NounAtlas.Unlock` -> `AtlasUnlockData` + `AtlasUnlockTextmap`, expanding `#1` with
/// the official `MainMission.Name` so zero raw `#1` placeholders leak.
#[allow(clippy::too_many_arguments)]
fn resolve_noun_unlock_info(
    ctx: &LangContext<'_>,
    unlock_id: i64,
    atlas_unlock_data: &HashMap<i64, &Value>,
    atlas_unlock_textmap: &HashMap<i64, &Value>,
    main_missions_by_id: &HashMap<i64, &Value>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> (Option<i64>, String, String) {
    if unlock_id <= 0 {
        return (None, String::new(), String::new());
    }
    let repo = ctx.repo();
    let mut mission_id = None;
    let mut mission_name = String::new();
    if let Some(&udata) = atlas_unlock_data.get(&unlock_id) {
        if let Some(p) = repo.baked_path("AtlasUnlockData") {
            source_files.insert(p.to_owned());
        }
        if let Some(mm_id) = resolve_atlas_unlock_mission_id(udata, main_missions_by_id) {
            mission_id = Some(mm_id);
            if let Some(&mm_row) = main_missions_by_id.get(&mm_id) {
                for p in repo.baked_paths_with_ld("MainMission") {
                    source_files.insert(p.to_owned());
                }
                mission_name = ctx
                    .resolve_field(mm_row, "Name", doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
            }
        }
    }

    let unlock_desc = if let Some(&tm_row) = atlas_unlock_textmap.get(&unlock_id) {
        if let Some(p) = repo.baked_path("AtlasUnlockTextmap") {
            source_files.insert(p.to_owned());
        }
        let resolved = if mission_name.is_empty() {
            ctx.resolve_field(tm_row, "UnlockDesc", doc_hashes)
        } else {
            let params = [mission_name.as_str()];
            ctx.resolve_field_with_params(
                tm_row,
                "UnlockDesc",
                &ParamSpec::SingleStrs(&params),
                doc_hashes,
            )
        };
        resolved.map(|s| s.trim().to_owned()).unwrap_or_default()
    } else {
        String::new()
    };

    (mission_id, mission_name, unlock_desc)
}

/// Filters a full-snapshot revision string down to only novel paragraphs/lines not already
/// present in `seen_lines`, preserving paragraph breaks and updating `seen_lines` afterward.
fn filter_novel_revision_paragraphs(rev_text: &str, seen_lines: &mut HashSet<String>) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut new_keys: Vec<String> = Vec::new();
    let mut pending_blank = false;

    for raw_line in rev_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !kept.is_empty() {
                pending_blank = true;
            }
            continue;
        }
        if seen_lines.contains(trimmed) {
            continue;
        }
        if pending_blank && !kept.is_empty() {
            kept.push("");
        }
        pending_blank = false;
        kept.push(trimmed);
        new_keys.push(trimmed.to_owned());
    }

    for k in new_keys {
        seen_lines.insert(k);
    }

    kept.join("\n").trim().to_owned()
}

/// Extracts `world/terms/{nouns,aeons,factions}/{term_id}.txt` — 1 file per Data Bank Term from
/// `NounAtlas`, routing by official `NounAtlas.Type`, joining `AtlasUnlockData`/`AtlasUnlockTextmap`,
/// and deduplicating `NounAtlasChangeInfo` full-snapshot revisions.
#[allow(clippy::too_many_lines)]
fn extract_data_bank_terms(ctx: &LangContext<'_>) -> Vec<Document> {
    let repo = ctx.repo();
    let rows = repo.rows("NounAtlas");
    if rows.is_empty() {
        return Vec::new();
    }

    let mut row_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    let mut intro_row_by_type: HashMap<i64, &Value> = HashMap::new();
    for row in rows {
        let id = row.field("ID").and_then(Value::as_i64).unwrap_or(0);
        row_by_id.insert(id, row);
        if row
            .field("IsIntroPage")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && let Some(ntype) = row.field("Type").and_then(Value::as_i64)
        {
            intro_row_by_type.insert(ntype, row);
        }
    }

    let atlas_unlock_data: HashMap<i64, &Value> = repo
        .rows("AtlasUnlockData")
        .iter()
        .filter_map(|r| Some((r.field("UnlockID")?.as_i64()?, r)))
        .collect();
    let atlas_unlock_textmap: HashMap<i64, &Value> = repo
        .rows("AtlasUnlockTextmap")
        .iter()
        .filter_map(|r| Some((r.field("UnlockID")?.as_i64()?, r)))
        .collect();
    let main_missions_by_id: HashMap<i64, &Value> = repo
        .rows_with_ld("MainMission")
        .into_iter()
        .filter_map(|r| Some((r.field("MainMissionID")?.as_i64()?, r)))
        .collect();

    let mut change_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut revision_targets: HashSet<i64> = HashSet::new();
    for crow in repo.rows("NounAtlasChangeInfo") {
        if let Some(nid) = crow.field("NounID").and_then(Value::as_i64)
            && let Some(list) = crow.field("ChangeNounIDList").and_then(Value::as_list)
        {
            let ids: Vec<i64> = list.iter().filter_map(Value::as_i64).collect();
            if !ids.is_empty() {
                for &cid in &ids {
                    if row_by_id.contains_key(&cid) {
                        revision_targets.insert(cid);
                    }
                }
                change_map.insert(nid, ids);
            }
        }
    }

    let mut docs = Vec::with_capacity(row_by_id.len());
    let mut emitted_ids: HashSet<i64> = HashSet::new();

    for (&base_id, &base_row) in &row_by_id {
        // Skip rows that are merged as revisions of an existing base term.
        if revision_targets.contains(&base_id) {
            continue;
        }
        let mut chain_ids = vec![base_id];
        if let Some(revs) = change_map.get(&base_id) {
            for &rid in revs {
                if rid != base_id && row_by_id.contains_key(&rid) && !chain_ids.contains(&rid) {
                    chain_ids.push(rid);
                }
            }
        }
        for &cid in &chain_ids {
            emitted_ids.insert(cid);
        }

        if let Some(doc) = build_term_document(
            ctx,
            base_id,
            base_row,
            &chain_ids,
            &row_by_id,
            &intro_row_by_type,
            &atlas_unlock_data,
            &atlas_unlock_textmap,
            &main_missions_by_id,
        ) {
            docs.push(doc);
        }
    }

    // Safety net: if any cycle or orphan left a NounAtlas row unemitted, emit it individually.
    for (&id, &row) in &row_by_id {
        if emitted_ids.contains(&id) {
            continue;
        }
        if let Some(doc) = build_term_document(
            ctx,
            id,
            row,
            &[id],
            &row_by_id,
            &intro_row_by_type,
            &atlas_unlock_data,
            &atlas_unlock_textmap,
            &main_missions_by_id,
        ) {
            docs.push(doc);
        }
    }

    docs
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn build_term_document(
    ctx: &LangContext<'_>,
    base_id: i64,
    base_row: &Value,
    chain_ids: &[i64],
    row_by_id: &BTreeMap<i64, &Value>,
    intro_row_by_type: &HashMap<i64, &Value>,
    atlas_unlock_data: &HashMap<i64, &Value>,
    atlas_unlock_textmap: &HashMap<i64, &Value>,
    main_missions_by_id: &HashMap<i64, &Value>,
) -> Option<Document> {
    let repo = ctx.repo();
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    if let Some(p) = repo.baked_path("NounAtlas") {
        source_files.insert(p.to_owned());
    }
    if chain_ids.len() > 1
        && let Some(p) = repo.baked_path("NounAtlasChangeInfo")
    {
        source_files.insert(p.to_owned());
    }

    let atlas_category_name = ctx
        .lookup_atlas_name(ATLAS_TERMS_ID, &mut doc_hashes)
        .unwrap_or_default();

    let noun_type = base_row.field("Type").and_then(Value::as_i64).unwrap_or(0);
    let noun_type_name = intro_row_by_type
        .get(&noun_type)
        .and_then(|intro_row| ctx.resolve_field(intro_row, "NounTitle", &mut doc_hashes))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let is_intro_page = base_row
        .field("IsIntroPage")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let sort_id = base_row.field("SortID").and_then(Value::as_i64);
    let mut related_term_ids: Vec<i64> = Vec::new();
    for &cid in chain_ids {
        if let Some(&row) = row_by_id.get(&cid)
            && let Some(list) = row.field("RelatedTerms").and_then(Value::as_list)
        {
            for v in list {
                if let Some(tid) = v.as_i64()
                    && !related_term_ids.contains(&tid)
                {
                    related_term_ids.push(tid);
                }
            }
        }
    }

    let mut title = ctx.resolve_title_field(base_row, "NounTitle", &mut doc_hashes);
    let mut unlock_descs: Vec<String> = Vec::new();
    let mut revisions_meta: Vec<serde_json::Value> = Vec::new();
    let mut body = String::new();
    let mut seen_lines: HashSet<String> = HashSet::new();

    for &cid in chain_ids {
        let Some(&row) = row_by_id.get(&cid) else {
            continue;
        };
        let rtitle = ctx
            .resolve_field(row, "NounTitle", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let rdesc = ctx
            .resolve_field(row, "NounDesc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let unlock_id = row.field("Unlock").and_then(Value::as_i64);
        let (mission_id, mission_name, udesc) = unlock_id.map_or_else(
            || (None, String::new(), String::new()),
            |uid| {
                resolve_noun_unlock_info(
                    ctx,
                    uid,
                    atlas_unlock_data,
                    atlas_unlock_textmap,
                    main_missions_by_id,
                    &mut doc_hashes,
                    &mut source_files,
                )
            },
        );
        if !udesc.is_empty() && !unlock_descs.iter().any(|x| x == &udesc) {
            unlock_descs.push(udesc.clone());
        }
        if title.is_empty() && !rtitle.is_empty() {
            title.clone_from(&rtitle);
        }

        if cid == base_id {
            if !rdesc.is_empty() {
                for line in rdesc.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    seen_lines.insert(line.to_owned());
                }
                body.push_str(&rdesc);
            }
        } else {
            revisions_meta.push(json!({
                "noun_id": cid,
                "title": rtitle,
                "unlock_id": unlock_id,
                "mission_id": mission_id,
                "mission_name": mission_name,
                "unlock_desc": udesc,
            }));

            let novel = filter_novel_revision_paragraphs(&rdesc, &mut seen_lines);
            let title_changed = !rtitle.is_empty() && rtitle != title;
            if novel.is_empty() && !title_changed {
                continue;
            }

            if udesc.is_empty() {
                if !body.is_empty() {
                    body.push_str("\n\n---\n\n");
                }
                if title_changed {
                    body.push_str("## ");
                    body.push_str(&rtitle);
                    if !novel.is_empty() {
                        body.push('\n');
                    }
                }
                body.push_str(&novel);
            } else {
                if !body.is_empty() {
                    body.push_str("\n\n");
                }
                body.push_str("## ");
                body.push_str(&udesc);
                if title_changed {
                    body.push_str("\n### ");
                    body.push_str(&rtitle);
                }
                if !novel.is_empty() {
                    body.push('\n');
                    body.push_str(&novel);
                }
            }
        }
    }

    if body.trim().is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let revision_ids: Vec<i64> = chain_ids
        .iter()
        .copied()
        .filter(|&id| id != base_id)
        .collect();
    let (bucket_slug, subcategory) = noun_type_bucket(noun_type);
    let rel_path = format!("world/terms/{bucket_slug}/{base_id}");
    Some(
        Document::new(rel_path, Category::World, subcategory, title, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "noun_id": base_id }))
            .with_details(json!({
                "noun_id": base_id,
                "noun_type": noun_type,
                "noun_type_name": noun_type_name,
                "is_intro_page": is_intro_page,
                "sort_id": sort_id,
                "related_term_ids": related_term_ids,
                "revision_ids": revision_ids,
                "revisions": revisions_meta,
                "atlas_category_id": ATLAS_TERMS_ID,
                "atlas_category_name": atlas_category_name,
                "unlock_descs": unlock_descs,
            })),
    )
}

/// Extracts `world/titans/{titan_id}.txt` — 1 file per Titan from `TitanAtlas` +
/// `TitanAtlasGroup` + `TitanAtlasChangeInfo`, merging pre/post-Coreflame revisions cleanly.
#[allow(clippy::too_many_lines)]
fn extract_amphoreus_titans(ctx: &LangContext<'_>) -> Vec<Document> {
    let repo = ctx.repo();
    let titan_rows = repo.rows("TitanAtlas");
    let group_rows = repo.rows("TitanAtlasGroup");
    if titan_rows.is_empty() {
        return Vec::new();
    }

    let mut groups: BTreeMap<i64, &Value> = BTreeMap::new();
    for g in group_rows {
        if let Some(gid) = g.field("TitanGroupID").and_then(Value::as_i64) {
            groups.insert(gid, g);
        }
    }

    let mut titan_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for t in titan_rows {
        if let Some(tid) = t.field("TitanID").and_then(Value::as_i64) {
            titan_by_id.insert(tid, t);
        }
    }

    let mut change_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut revision_targets: HashSet<i64> = HashSet::new();
    for crow in repo.rows("TitanAtlasChangeInfo") {
        if let Some(tid) = crow.field("TitanID").and_then(Value::as_i64)
            && let Some(list) = crow.field("ChangeTitanIDList").and_then(Value::as_list)
        {
            let ids: Vec<i64> = list.iter().filter_map(Value::as_i64).collect();
            if !ids.is_empty() {
                for &cid in &ids {
                    if titan_by_id.contains_key(&cid) {
                        revision_targets.insert(cid);
                    }
                }
                change_map.insert(tid, ids);
            }
        }
    }

    let mut docs = Vec::with_capacity(titan_by_id.len());
    let mut emitted_ids: HashSet<i64> = HashSet::new();

    for (&base_id, &base_row) in &titan_by_id {
        if revision_targets.contains(&base_id) {
            continue;
        }
        let mut chain_ids = vec![base_id];
        if let Some(revs) = change_map.get(&base_id) {
            for &rid in revs {
                if rid != base_id && titan_by_id.contains_key(&rid) && !chain_ids.contains(&rid) {
                    chain_ids.push(rid);
                }
            }
        }
        for &cid in &chain_ids {
            emitted_ids.insert(cid);
        }

        if let Some(doc) =
            build_titan_document(ctx, base_id, base_row, &chain_ids, &titan_by_id, &groups)
        {
            docs.push(doc);
        }
    }

    for (&id, &row) in &titan_by_id {
        if emitted_ids.contains(&id) {
            continue;
        }
        if let Some(doc) = build_titan_document(ctx, id, row, &[id], &titan_by_id, &groups) {
            docs.push(doc);
        }
    }

    docs
}

fn build_titan_document(
    ctx: &LangContext<'_>,
    base_id: i64,
    base_row: &Value,
    chain_ids: &[i64],
    titan_by_id: &BTreeMap<i64, &Value>,
    groups: &BTreeMap<i64, &Value>,
) -> Option<Document> {
    let repo = ctx.repo();
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    if let Some(p) = repo.baked_path("TitanAtlas") {
        source_files.insert(p.to_owned());
    }
    if chain_ids.len() > 1
        && let Some(p) = repo.baked_path("TitanAtlasChangeInfo")
    {
        source_files.insert(p.to_owned());
    }

    let group_id = base_row
        .field("TitanGroupID")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut group_name = String::new();
    let mut group_desc = String::new();
    if let Some(&grow) = groups.get(&group_id) {
        if let Some(p) = repo.baked_path("TitanAtlasGroup") {
            source_files.insert(p.to_owned());
        }
        group_name = ctx
            .resolve_field(grow, "TitanGroupName", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        group_desc = ctx
            .resolve_field(grow, "TitanGroupDesc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
    }

    let mut title = ctx.resolve_title_field(base_row, "TitanName", &mut doc_hashes);
    let mut sections: Vec<String> = Vec::new();
    let mut seen_descs: HashSet<String> = HashSet::new();

    for &cid in chain_ids {
        let Some(&row) = titan_by_id.get(&cid) else {
            continue;
        };
        let tname = ctx
            .resolve_field(row, "TitanName", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let tdesc = ctx
            .resolve_field(row, "TitanDesc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        if title.is_empty() && !tname.is_empty() {
            title.clone_from(&tname);
        }
        if !tdesc.is_empty() && seen_descs.insert(tdesc.clone()) {
            if cid != base_id && !tname.is_empty() && tname != title {
                sections.push(format!("## {tname}\n{tdesc}"));
            } else {
                sections.push(tdesc);
            }
        }
    }

    let body = sections.join("\n\n---\n\n");
    if body.trim().is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let revision_ids: Vec<i64> = chain_ids
        .iter()
        .copied()
        .filter(|&id| id != base_id)
        .collect();
    let rel_path = format!("world/titans/{base_id}");
    Some(
        Document::new(rel_path, Category::World, "titans", title, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "titan_id": base_id }))
            .with_details(json!({
                "titan_id": base_id,
                "revision_ids": revision_ids,
                "world_id": 501,
                "titan_group_id": group_id,
                "titan_group_name": group_name,
                "titan_group_desc": group_desc,
            })),
    )
}

/// Emits `world/landmarks/common.txt` for genuinely multi-world/global `MappingInfo` entries
/// with real non-empty descriptions (pure `## {name}\n{desc}` blocks, zero `[id]` prefixes).
fn extract_global_landmarks(
    ctx: &LangContext<'_>,
    common_landmarks: &[MappingInfoEntry],
) -> Option<Document> {
    let _ = ctx;
    if common_landmarks.is_empty() {
        return None;
    }

    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut seen_blocks: HashSet<String> = HashSet::new();
    let mut entry_count = 0usize;

    for entry in common_landmarks {
        let mut entry_emitted = false;
        for (name, desc) in &entry.variants {
            let blk = if !name.is_empty() && !desc.is_empty() {
                format!("## {name}\n{desc}")
            } else if !desc.is_empty() {
                desc.clone()
            } else if !name.is_empty() {
                name.clone()
            } else {
                continue;
            };
            entry_emitted = true;
            if seen_blocks.insert(blk.clone()) {
                blocks.push(blk);
                entry_count += 1;
            }
        }
        if entry_emitted {
            doc_hashes.extend(entry.hashes.iter().copied());
            source_files.extend(entry.source_files.iter().cloned());
        }
    }

    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let body = blocks.join("\n\n");
    Some(
        Document::new(
            "world/landmarks/common",
            Category::World,
            "landmarks",
            "",
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "world_id": null }))
        .with_details(json!({
            "landmark_count": entry_count,
        })),
    )
}

/// Emits `world/landmarks/exploration.txt` for shared exploration tables (`MazeSkill(+LD)`
/// joined with `AvatarSkillConfig(+LD)` Lv.1 `ParamList` so `#N[...]` expands cleanly,
/// plus `MazePuzzle*`, `MazeProp`, `WorldLevelConfig`, and any unlinked named planes/tabs).
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn extract_shared_exploration(
    ctx: &LangContext<'_>,
    claimed: &[String],
    avatar_skill_lv1_params: &HashMap<i64, (Vec<i64>, &str)>,
    unlinked_nav_tabs: &[&Value],
    unlinked_shortcuts: &[&Value],
    planes_by_id: &BTreeMap<i64, (&Value, &str)>,
    consumed_planes: &HashSet<i64>,
    floors_by_id: &BTreeMap<i64, (&Value, &str)>,
    consumed_floors: &HashSet<i64>,
    already_covered: &HashSet<u64>,
) -> Option<Document> {
    let repo = ctx.repo();
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut seen_blocks: HashSet<String> = HashSet::new();
    let mut entry_count = 0usize;

    // 1. MazeSkill (+LD) joined with AvatarSkillConfig(+LD).ParamList via RelatedAvatarSkill
    for stem in ["MazeSkill", "MazeSkillLD"] {
        let Some(table) = repo.table(stem) else {
            continue;
        };
        let mut table_used = false;
        for row in &table.rows {
            let mut row_hashes = BTreeSet::new();
            let params: &[i64] = row
                .field("RelatedAvatarSkill")
                .and_then(Value::as_i64)
                .and_then(|skid| avatar_skill_lv1_params.get(&skid))
                .map_or(&[], |(p, sk_bpath)| {
                    source_files.insert((*sk_bpath).to_owned());
                    p.as_slice()
                });
            let spec = ParamSpec::Single(params);

            let mname = ctx
                .resolve_field(row, "MazeSkillName", &mut row_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let mdesc = ctx
                .resolve_field_with_params(row, "MazeSkillDesc", &spec, &mut row_hashes)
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
            let blk = if !mname.is_empty() && !mdesc.is_empty() {
                format!("## {mname}\n{mdesc}")
            } else if !mdesc.is_empty() {
                mdesc
            } else if !mname.is_empty() {
                mname
            } else {
                continue;
            };
            if seen_blocks.insert(blk.clone()) {
                blocks.push(blk);
                entry_count += 1;
            }
        }
        if table_used {
            source_files.insert(table.baked_path.clone());
        }
    }

    // 2. Unlinked named planes & floors (skip unnamed/blank internal floors!)
    for (&pid, &(prow, pbpath)) in planes_by_id {
        if consumed_planes.contains(&pid) {
            continue;
        }
        let mut row_hashes = BTreeSet::new();
        if let Some(pname) = ctx.resolve_field(prow, "PlaneName", &mut row_hashes) {
            let trimmed = pname.trim();
            let has_new = row_hashes
                .iter()
                .any(|h| !already_covered.contains(h) && !doc_hashes.contains(h));
            if !trimmed.is_empty() && has_new {
                doc_hashes.extend(row_hashes);
                source_files.insert(pbpath.to_owned());
                if seen_blocks.insert(trimmed.to_owned()) {
                    blocks.push(trimmed.to_owned());
                    entry_count += 1;
                }
            }
        }
    }
    for (&fid, &(frow, fbpath)) in floors_by_id {
        if consumed_floors.contains(&fid) {
            continue;
        }
        let mut row_hashes = BTreeSet::new();
        if let Some(fname) = ctx.resolve_field(frow, "FloorName", &mut row_hashes) {
            let trimmed = fname.trim();
            let has_new = row_hashes
                .iter()
                .any(|h| !already_covered.contains(h) && !doc_hashes.contains(h));
            if !trimmed.is_empty() && has_new {
                doc_hashes.extend(row_hashes);
                source_files.insert(fbpath.to_owned());
                if seen_blocks.insert(trimmed.to_owned()) {
                    blocks.push(trimmed.to_owned());
                    entry_count += 1;
                }
            }
        }
    }

    // 3. Unlinked NavMapTab & MapShortCutConfig
    for tab in unlinked_nav_tabs {
        let mut row_hashes = BTreeSet::new();
        let n = ctx
            .resolve_field(tab, "Name", &mut row_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let d = ctx
            .resolve_field(tab, "Desc", &mut row_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let has_new = row_hashes
            .iter()
            .any(|h| !already_covered.contains(h) && !doc_hashes.contains(h));
        if (!n.is_empty() || !d.is_empty()) && has_new {
            doc_hashes.extend(row_hashes);
            if let Some(p) = repo.baked_path("NavMapTab") {
                source_files.insert(p.to_owned());
            }
            let blk = if !n.is_empty() && !d.is_empty() {
                format!("## {n}\n{d}")
            } else if !d.is_empty() {
                d
            } else {
                n
            };
            if seen_blocks.insert(blk.clone()) {
                blocks.push(blk);
                entry_count += 1;
            }
        }
    }
    for sc in unlinked_shortcuts {
        let mut row_hashes = BTreeSet::new();
        if let Some(sname) = ctx.resolve_field(sc, "Name", &mut row_hashes) {
            let trimmed = sname.trim();
            let has_new = row_hashes
                .iter()
                .any(|h| !already_covered.contains(h) && !doc_hashes.contains(h));
            if !trimmed.is_empty() && has_new {
                doc_hashes.extend(row_hashes);
                if let Some(p) = repo.baked_path("MapShortCutConfig") {
                    source_files.insert(p.to_owned());
                }
                if seen_blocks.insert(trimmed.to_owned()) {
                    blocks.push(trimmed.to_owned());
                    entry_count += 1;
                }
            }
        }
    }

    // 4. Remaining shared world exploration tables (MazePuzzle*, MazeProp, WorldLevelConfig, etc.)
    for stem in claimed {
        if matches!(
            stem.as_str(),
            "MazeSkill"
                | "MazeSkillLD"
                | "MazePlane"
                | "MazePlaneLD"
                | "MazeFloor"
                | "MazeFloorLD"
                | "WorldDataConfig"
        ) {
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
            let blk = if vals.len() >= 2 {
                format!("## {}\n{}", vals[0], vals[1..].join("\n"))
            } else {
                vals[0].clone()
            };
            if seen_blocks.insert(blk.clone()) {
                blocks.push(blk);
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

    let body = blocks.join("\n\n");
    Some(
        Document::new(
            "world/landmarks/exploration",
            Category::World,
            "landmarks",
            "",
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "world_id": null }))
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
    fn parse_plane_id_from_shared_runtime_group_path() {
        assert_eq!(
            parse_plane_id_from_path(
                "BakedConfig/Config/LevelOutput/SharedRuntimeGroup/Groups_P20332_F20332001/LevelGroup_P20332_F20332001_G9.bytes"
            ),
            Some(20_332)
        );
        assert_eq!(
            parse_plane_id_from_path("BakedConfig/Config/Level/NPCDialogue/P10101/F10101007.bytes"),
            Some(10_101)
        );
        assert_eq!(parse_plane_id_from_path("BakedConfig/NoPlane.bytes"), None);
    }

    #[test]
    fn mapping_info_tiers_1_to_5_resolve_in_priority_order() {
        let dummy = Value::Null;
        let mut worlds = BTreeMap::new();
        worlds.insert(401, &dummy);

        let mut plane_to_world = HashMap::new();
        plane_to_world.insert(20_332, 401);

        let mut teleport_to_plane = HashMap::new();
        teleport_to_plane.insert(2_033_202, 20_332);

        let mut entrance_to_plane = HashMap::new();
        entrance_to_plane.insert(2_033_201, 20_332);

        let mut mi_entrance_to_eid = HashMap::new();
        mi_entrance_to_eid.insert(99_001, 2_033_201);

        let mut shortcut_mi_to_eid = HashMap::new();
        shortcut_mi_to_eid.insert(99_002, 2_033_201);

        let r1 = resolve_mapping_info_tiers_1_to_5(
            2_033_202,
            &teleport_to_plane,
            &entrance_to_plane,
            &mi_entrance_to_eid,
            &shortcut_mi_to_eid,
            &plane_to_world,
            &worlds,
        );
        assert_eq!(r1.map(|(w, _)| w), Some(401));

        let r2 = resolve_mapping_info_tiers_1_to_5(
            2_033_201,
            &teleport_to_plane,
            &entrance_to_plane,
            &mi_entrance_to_eid,
            &shortcut_mi_to_eid,
            &plane_to_world,
            &worlds,
        );
        assert_eq!(r2.map(|(w, _)| w), Some(401));

        let r3 = resolve_mapping_info_tiers_1_to_5(
            99_001,
            &teleport_to_plane,
            &entrance_to_plane,
            &mi_entrance_to_eid,
            &shortcut_mi_to_eid,
            &plane_to_world,
            &worlds,
        );
        assert_eq!(r3.map(|(w, _)| w), Some(401));

        let r4 = resolve_mapping_info_tiers_1_to_5(
            99_002,
            &teleport_to_plane,
            &entrance_to_plane,
            &mi_entrance_to_eid,
            &shortcut_mi_to_eid,
            &plane_to_world,
            &worlds,
        );
        assert_eq!(r4.map(|(w, _)| w), Some(401));

        let r5 = resolve_mapping_info_tiers_1_to_5(
            2_033_299,
            &teleport_to_plane,
            &entrance_to_plane,
            &mi_entrance_to_eid,
            &shortcut_mi_to_eid,
            &plane_to_world,
            &worlds,
        );
        assert_eq!(r5.map(|(w, _)| w), Some(401));

        let r_none = resolve_mapping_info_tiers_1_to_5(
            2_102,
            &teleport_to_plane,
            &entrance_to_plane,
            &mi_entrance_to_eid,
            &shortcut_mi_to_eid,
            &plane_to_world,
            &worlds,
        );
        assert!(r_none.is_none());
    }

    #[test]
    fn noun_type_buckets_and_atlas_unlock_mission_resolution() {
        assert_eq!(noun_type_bucket(1), ("nouns", "terms/nouns"));
        assert_eq!(noun_type_bucket(2), ("aeons", "terms/aeons"));
        assert_eq!(noun_type_bucket(3), ("factions", "terms/factions"));
        assert_eq!(noun_type_bucket(99), ("other", "terms/other"));

        let dummy = Value::Null;
        let mut missions = HashMap::new();
        missions.insert(1_034_109, &dummy);
        missions.insert(1_054_706, &dummy);

        let type1 = Value::Obj(vec![(
            "Conditions".to_owned(),
            Value::List(vec![Value::Obj(vec![
                ("Type".to_owned(), Value::Int(1)),
                ("Param".to_owned(), Value::Str("1034109".to_owned())),
            ])]),
        )]);
        assert_eq!(
            resolve_atlas_unlock_mission_id(&type1, &missions),
            Some(1_034_109)
        );

        let type7 = Value::Obj(vec![(
            "Conditions".to_owned(),
            Value::List(vec![Value::Obj(vec![
                ("Type".to_owned(), Value::Int(7)),
                ("Param".to_owned(), Value::Str("105470603".to_owned())),
            ])]),
        )]);
        assert_eq!(
            resolve_atlas_unlock_mission_id(&type7, &missions),
            Some(1_054_706)
        );
    }

    #[test]
    fn filter_novel_revision_paragraphs_emits_only_changed_paragraphs() {
        let mut seen: HashSet<String> = ["Intro", "Lord Ravager A", "Lord Ravager B (old)"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let rev = "Intro\n\nLord Ravager A\n\nLord Ravager B (updated)";
        assert_eq!(
            filter_novel_revision_paragraphs(rev, &mut seen),
            "Lord Ravager B (updated)"
        );
        assert_eq!(filter_novel_revision_paragraphs(rev, &mut seen), "");
    }
}
