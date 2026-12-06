//! Category 1: `stories/` — Main, finality, gap, companion, branch, daily, and other missions
//! (`stories/{type}/{main_mission_id}.txt`), official story chronology index
//! (`stories/chronicle_index.txt` derived from `ChronicleMainGraph` + `ChronicleSubGraph_*` +
//! `ChronicleMiddleMissionPack`), chapter/story summaries (`ChronicleConclusion`, structurally-
//! joined `EndmostChronicle`), per-`PerformanceID` summaries (`PerformanceSkipOverride`,
//! `PerformanceReplayOverride`, `PerformanceRecallData`), dual-mode dialogue (`B1`/`B6` task
//! graphs + mission-linked `FourRotateVoxel` minigames + `hsr-asb` `.playable` `m_Start`
//! timelines with `--no-asb` anchored/prefix fallback), cleanly split standalone/unattached
//! story groups (`stories/unattached/{group}.txt`), and `stories/recaps.txt`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_asb::TimelineEventKind;
use hsr_designdata::{Value, infer_config_root_type};
use hsr_text::{fixpoint_to_f64, text_hash64};
use rayon::prelude::*;
use serde_json::json;

use crate::categories::conversations;
use crate::context::{LangContext, value_to_text_hash64};
use crate::error::ExtractError;
use crate::model::{Category, Document};
use crate::repo::GameDataRepo;

/// `MainMission.Type` for Trailblaze / Finality main-story missions (`MainMissionType::Main`).
const MAIN_MISSION_TYPE_MAIN: i64 = 1;
/// `MainMission.Type` for Adventure / Side missions (`MainMissionType::Branch`).
const MAIN_MISSION_TYPE_BRANCH: i64 = 2;
/// `MainMission.Type` for Trailblaze Continuance missions (`MainMissionType::Gap`).
const MAIN_MISSION_TYPE_GAP: i64 = 7;
/// `MainMission.SubType` for Finality Missions (`MainMissionSubType::Endmost`, e.g. `CH 104009`).
const MAIN_MISSION_SUBTYPE_ENDMOST: i64 = 6;
/// `MissionChapterConfig.ID` for non-narrative Equilibrium Trial missions (`宇宙の均衡`).
const EQUILIBRIUM_CHAPTER_ID: u64 = 100_000;
/// `ChronicleMainGraph.bytes` path (`RPG.GameCore.MissionChronicleConfig`).
const CHRONICLE_MAIN_GRAPH_PATH: &str = "BakedConfig/Config/Chronicle/ChronicleMainGraph.bytes";
/// `ChronicleMiddleMissionPack.bytes` path (`RPG.GameCore.ChronicleMiddleMissionPackConfig`).
const CHRONICLE_MIDDLE_PACK_PATH: &str =
    "BakedConfig/Config/Chronicle/ChronicleMiddleMissionPack.bytes";
/// Mission-linked `FourRotateVoxel` `B1` config prefix (`RPG.GameCore.LittleGameLevelConfig`).
const FOUR_ROTATE_VOXEL_MISSION_PREFIX: &str =
    "Config/Gameplays/LittleGame/FourRotateVoxel/Level/Mission/";
/// `TutorialGuideGroup.GroupID` holding the official Fate's Atlas title (`開拓行路` / `Fate's Atlas`).
const FATES_ATLAS_TUTORIAL_GROUP_ID: i64 = 3211;
/// Fallback `TextMap` hash for Fate's Atlas (`開拓行路` / `Fate's Atlas` / `命路歧图`).
const FATES_ATLAS_FALLBACK_HASH: u64 = 0x2216_6136_825b_52bc;
/// `MissionStoryEvent.ID` holding the official Finality Mission label (`終焉クエスト` / `Finality Mission`).
const FINALITY_STORY_EVENT_ID: i64 = 4;
/// Fallback `ActivityPanel.PanelID` holding the official Finality Mission tab label.
const FINALITY_ACTIVITY_PANEL_ID: i64 = 80_023;
/// Fallback `TextMap` hash for Finality Mission (`終焉クエスト` / `Finality Mission` / `终末任务`).
const FINALITY_FALLBACK_HASH: u64 = 0x6e45_d513_1709_3350;

/// Direct integer field names carrying `TalkSentenceID`s in `B1`/`B6` graphs.
const DIRECT_SID_KEYS: &[&str] = &[
    "TalkSentenceID",
    "TalkSentenceId",
    "SentenceID",
    "SentenceId",
    "LastToBeginTalkSentenceID",
    "MobileSentenceID",
    "PcSentenceID",
    "PadSentenceID",
];

/// Story `B1`/`B6` path prefixes.
const STORY_CONFIG_PREFIXES: &[&str] = &[
    "Config/Level/Mission/",
    "Story/Discussion/Mission/",
    "Story/Mission/",
    "Story/BattlePerformance/",
    "Story/CameraRegionCheck/",
    "Config/PerformanceReplay/PerformanceReplayPatchLG/",
];

/// `conversations/` prefixes that should not be duplicated into `stories/unattached/` when they
/// have no owning `MainMissionID` and no `.playable` timeline reference.
const CONVERSATION_OWNED_PREFIXES: &[&str] = &[
    "Config/Level/NPCDialogue/",
    "Config/Level/PropDialogue/",
    "Config/Level/NPC/",
    "Config/Level/CrowdBubble/",
];

/// Non-story, non-conversation `B1` prefixes that own `TalkSentenceID`s (simulated universe,
/// tarot books, events) so `stories/unattached/` avoids duplicating them.
const OTHER_CATEGORY_SID_PREFIXES: &[&str] = &[
    "Config/Level/RogueDialogue/",
    "Config/Level/Rogue/",
    "Config/Level/TarotBook/",
    "Config/Level/TrainParty/",
    "Config/Level/LittleGame/",
    "Config/ConfigActivityClockPark/",
    "Config/Level/Mission/8001301/",
];

/// `Config/Level/Mission/` prefixes that are actually event minigame exhibits/dialogues owned
/// by `events/` (e.g., Belobog History and Culture Museum exhibit captions `8001301`).
const EVENT_OWNED_MISSION_PREFIXES: &[&str] = &["Config/Level/Mission/8001301/"];

#[derive(Debug, Clone)]
struct GraphOption {
    sentence_id: Option<u32>,
    text_hash64: Option<u64>,
}

#[derive(Debug, Clone)]
enum StoryGraphEvent {
    Talk(Vec<u32>),
    OptionGroup(Vec<GraphOption>),
    PlayableRef(String),
    TextHash(u64),
}

#[derive(Debug, Clone)]
struct SceneItem {
    sid: Option<u32>,
    line: String,
    is_option: bool,
}

impl SceneItem {
    const fn speech(sid: Option<u32>, line: String) -> Self {
        Self {
            sid,
            line,
            is_option: false,
        }
    }

    const fn option(sid: Option<u32>, line: String) -> Self {
        Self {
            sid,
            line,
            is_option: true,
        }
    }
}

#[derive(Debug, Clone)]
struct ExtractedStoryGraph {
    baked_path: String,
    stem: String,
    mission_id: Option<u64>,
    performance_id: Option<u64>,
    events: Vec<StoryGraphEvent>,
    direct_sids: Vec<u32>,
    anchor_sids: Vec<u32>,
    has_playable_ref: bool,
}

#[derive(Debug, Clone)]
struct EndmostEntry {
    mission_ids: Vec<u64>,
    title_hash: Option<u64>,
    summary_hash: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChronicleCategory {
    Trailblaze,
    Continuance,
    Finality,
    Side,
}

#[derive(Debug, Clone)]
struct ChronicleChapterNode {
    category: ChronicleCategory,
    chronicle_order: usize,
    chapter_id: u64,
    world_id: u64,
    story_act_id: u64,
    pos_x: f64,
    ordered_missions: Vec<u64>,
    prev_chapter_id: Option<u64>,
    next_chapter_id: Option<u64>,
}

#[derive(Debug, Default)]
struct ChronicleIndexData {
    chapters: Vec<ChronicleChapterNode>,
    chapter_idx_by_id: HashMap<u64, usize>,
    mission_order_by_ch_mm: HashMap<(u64, u64), usize>,
    raid_links: HashMap<u64, BTreeSet<u64>>,
    source_files: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct EmittedMissionSummary {
    document_id: String,
    title: String,
    chapter_id: u64,
    world_id: u64,
    mtype_code: i64,
    msub_type_code: i64,
}

#[derive(Debug, Clone)]
struct PendingMissionDoc {
    mm_id: u64,
    mtype_str: &'static str,
    mtype_code: i64,
    msub_type_code: i64,
    chapter_id: u64,
    world_id: u64,
    title: String,
    dialogue_mode: &'static str,
    header_blocks: Vec<String>,
    obj_lines: Vec<String>,
    remaining_summaries: Vec<String>,
    scene_blocks: Vec<String>,
    sub_ids: BTreeSet<u64>,
    perf_ids: BTreeSet<u64>,
    cast_names: BTreeSet<String>,
    choice_cnt: usize,
    source_files: BTreeSet<String>,
    doc_hashes: BTreeSet<u64>,
    details: serde_json::Map<String, serde_json::Value>,
    primary_ids: serde_json::Value,
    merged_mission_ids: BTreeSet<u64>,
}

#[derive(Debug, Clone)]
struct PerfSummaryEntry {
    perf_id: u64,
    is_replay: bool,
    desc_hash: u64,
    actor_keys: Vec<String>,
    source_table: String,
}

/// Extracts all structured documents for `stories/`.
///
/// Outputs:
/// - `stories/{main,finality,gap,companion,branch,daily,other}/{main_mission_id}.txt` (non-empty only)
/// - `stories/chronicle_index.txt` (official Fate's Atlas chronological chapter/mission index)
/// - `stories/unattached/{group_id}.txt` (split standalone scenes & unattached dialogue groups)
/// - `stories/recaps.txt` (unjoined act/storyline/recall metadata)
#[allow(clippy::too_many_lines)]
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    claim_story_tables(ctx);

    let repo = ctx.repo();
    let talk_map = build_talk_sentence_index(repo);

    // 1. Index MainMission (+LD), MainMissionType, and WorldDataConfig
    let mut main_missions: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows_with_ld("MainMission") {
        if let Some(id) = row.field("MainMissionID").and_then(Value::as_u64) {
            main_missions.insert(id, row);
        }
    }
    let main_mission_ids: HashSet<u64> = main_missions.keys().copied().collect();

    let mut mission_type_rows: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in repo.rows("MainMissionType") {
        if let Some(tid) = row.field("Type").and_then(Value::as_i64) {
            mission_type_rows.insert(tid, row);
        }
    }

    let mut worlds_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows("WorldDataConfig") {
        if let Some(id) = row.field("ID").and_then(Value::as_u64) {
            worlds_by_id.insert(id, row);
        }
    }

    // 2. Index MissionChapterConfig (+LD), ChronicleConclusion, MainStoryActView,
    //    and decode ChronicleMainGraph + ChronicleSubGraph_* + ChronicleMiddleMissionPack
    let mut chapters_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows_with_ld("MissionChapterConfig") {
        if let Some(id) = row.field("ID").and_then(Value::as_u64) {
            chapters_by_id.insert(id, row);
        }
    }
    let chronicle = build_chronicle_index_data(repo, &main_missions);
    let mut conclusions_by_mm: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows("ChronicleConclusion") {
        if let Some(mid) = row.field("MissionID").and_then(Value::as_u64) {
            conclusions_by_mm.insert(mid, row);
        }
    }
    let mut act_views_by_world: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows("MainStoryActView") {
        if let Some(id) = row.field("ID").and_then(Value::as_u64) {
            act_views_by_world.insert(id, row);
        }
    }

    // Structurally resolve EndmostChronicle (zero hardcoded obfuscated field names)
    let endmost_entries = resolve_endmost_chronicle(ctx, &main_mission_ids);
    let mut endmost_by_mm: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    let mut unjoined_endmost: Vec<usize> = Vec::new();
    for (idx, entry) in endmost_entries.iter().enumerate() {
        if entry.mission_ids.is_empty() {
            unjoined_endmost.push(idx);
        } else {
            for &mid in &entry.mission_ids {
                endmost_by_mm.entry(mid).or_default().push(idx);
            }
        }
    }

    // 3. Index SubMission (+LD) by SubMissionID and default SubMissionID / 100
    let mut sub_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    let mut subs_by_mm: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for row in repo.rows_with_ld("SubMission") {
        if let Some(sid) = row.field("SubMissionID").and_then(Value::as_u64) {
            sub_by_id.insert(sid, row);
            let mm = sid / 100;
            if main_mission_ids.contains(&mm) {
                subs_by_mm.entry(mm).or_default().insert(sid);
            }
        }
    }

    // 4. Discover cross-mission TriggerPerformance callers (e.g. MainMission 1054506 calling
    //    PerformanceIDs 105450500/105450508 under non-MainMission folder 1054505) and build
    //    PerformanceA/C/D/DS/E/CG/Video bridge tables
    let (cross_pid_owner, cross_folder_owner) =
        discover_cross_mission_perf_owners(repo, &main_mission_ids);
    let perf_bridge = build_performance_bridge(
        repo,
        &main_mission_ids,
        &cross_pid_owner,
        &cross_folder_owner,
    );

    // 5. Index PerformanceSkipFlagC/D/E actors and PerformanceSkipOverride / PerformanceReplayOverride / PerformanceRecallData
    let skip_actors_by_pid = build_skip_flag_actors(repo);
    let mut skip_actors_by_mm: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
    let mut skip_actor_pids_by_mm: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (&pid, keys) in &skip_actors_by_pid {
        let mm_id = perf_bridge
            .pid_to_mm
            .get(&pid)
            .copied()
            .or_else(|| (pid >= 100).then_some(pid / 100))
            .filter(|id| main_mission_ids.contains(id))
            .or_else(|| cross_pid_owner.get(&pid).copied())
            .or_else(|| {
                (pid >= 100)
                    .then_some(pid / 100)
                    .and_then(|f| cross_folder_owner.get(&f).copied())
            });
        if let Some(mid) = mm_id {
            skip_actors_by_mm
                .entry(mid)
                .or_default()
                .extend(keys.iter().cloned());
            skip_actor_pids_by_mm.entry(mid).or_default().push(pid);
        }
    }

    let (perf_summaries_by_mm, unjoined_perf_summaries, mut joined_actor_pids) =
        build_performance_summaries(
            ctx,
            &perf_bridge,
            &main_mission_ids,
            &cross_pid_owner,
            &cross_folder_owner,
            &skip_actors_by_pid,
        );

    // 6. Decode B1 MainMissionInfoConfig files (to enrich sub_missions and discover extra graph paths)
    let mut extra_mission_graph_paths: BTreeMap<String, u64> = BTreeMap::new();
    let mission_info_paths: Vec<&str> = repo
        .iter_paths_with_prefix("Config/Level/Mission/")
        .into_iter()
        .filter(|p| {
            let base = p.rsplit('/').next().unwrap_or(p);
            base.starts_with("MissionInfo_")
        })
        .collect();

    for info_path in mission_info_paths {
        let Some(mm_id) = extract_mission_id_from_path(info_path) else {
            continue;
        };
        if !main_mission_ids.contains(&mm_id) {
            continue;
        }
        let Ok(Some(val)) = repo.decode_config_shared(info_path) else {
            continue;
        };
        if let Some(list) = val.field("SubMissionList").and_then(Value::as_list) {
            for sm in list {
                if let Some(sm_id) = sm.field("ID").and_then(Value::as_u64) {
                    subs_by_mm.entry(mm_id).or_default().insert(sm_id);
                }
                if let Some(jpath) = sm.field("MissionJsonPath").and_then(Value::as_str)
                    && let Some(baked) = repo.resolve_json_to_baked_path(jpath)
                {
                    extra_mission_graph_paths.entry(baked).or_insert(mm_id);
                }
            }
        }
    }

    // 7. Gather all story B1/B6 LevelGraphConfig paths and decode them in parallel
    let graphs = scan_story_graphs(
        ctx,
        &talk_map,
        &main_mission_ids,
        &perf_bridge,
        &cross_folder_owner,
        &extra_mission_graph_paths,
    );

    let mut graphs_by_mm: BTreeMap<u64, Vec<ExtractedStoryGraph>> = BTreeMap::new();
    let mut standalone_graphs: Vec<ExtractedStoryGraph> = Vec::new();
    for g in graphs {
        if let Some(mm_id) = g.mission_id {
            graphs_by_mm.entry(mm_id).or_default().push(g);
        } else if (!is_conversation_owned_path(&g.baked_path) || g.has_playable_ref)
            && !is_event_owned_mission_path(&g.baked_path)
        {
            standalone_graphs.push(g);
        }
    }
    for list in graphs_by_mm.values_mut() {
        list.sort_by(|a, b| {
            a.performance_id
                .unwrap_or(u64::MAX)
                .cmp(&b.performance_id.unwrap_or(u64::MAX))
                .then_with(|| a.baked_path.cmp(&b.baked_path))
        });
    }
    standalone_graphs.sort_by(|a, b| a.baked_path.cmp(&b.baked_path));

    // 8. Compute empirical TalkSentenceID prefix -> MainMission ownership:
    //    - In --no-asb mode: standard majority-vote ownership (attaches missing timeline lines).
    //    - In full ASB mode: strict single-mission dominance (>=95% votes & >=5 hits across
    //      direct + playable SIDs) so mission-namespaced lines (e.g. Q4 block 15413 -> 1054413,
    //      Q8 block 13807 -> 1033807) attach cleanly to their owning mission instead of
    //      stranding in stories/unattached/.
    let has_asb = repo.playables().is_some();
    let mut directly_claimed_sids: HashSet<u32> = HashSet::new();
    let mut playable_sids_by_mm: HashMap<u64, Vec<u32>> = HashMap::new();

    for (&mm_id, list) in &graphs_by_mm {
        for g in list {
            directly_claimed_sids.extend(g.direct_sids.iter().copied());
            if let Some(playables) = repo.playables() {
                for ev in &g.events {
                    if let StoryGraphEvent::PlayableRef(p) = ev
                        && let Some(tl) = playables.get(p)
                    {
                        let sids = collect_playable_timeline_sids(tl, &talk_map);
                        directly_claimed_sids.extend(sids.iter().copied());
                        playable_sids_by_mm.entry(mm_id).or_default().extend(sids);
                    }
                }
            }
        }
    }
    for g in &standalone_graphs {
        directly_claimed_sids.extend(g.direct_sids.iter().copied());
        if let Some(playables) = repo.playables() {
            for ev in &g.events {
                if let StoryGraphEvent::PlayableRef(p) = ev
                    && let Some(tl) = playables.get(p)
                {
                    let sids = collect_playable_timeline_sids(tl, &talk_map);
                    directly_claimed_sids.extend(sids);
                }
            }
        }
    }

    let (prefix_to_mm, learned_prefixes_by_mm) = if has_asb {
        learn_strict_asb_prefix_ownership(&graphs_by_mm, &playable_sids_by_mm)
    } else {
        learn_no_asb_prefix_ownership(&graphs_by_mm)
    };

    // Collect non-story TalkSentenceIDs owned by conversations / simulated_universe / books / events
    let non_story_owned_sids = collect_non_story_talk_sentence_ids(repo, &talk_map);

    // Pre-bucket prefix-assigned SIDs per mission
    let mut fallback_sids_by_mm: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
    if !prefix_to_mm.is_empty() {
        let mut all_sids: Vec<u32> = talk_map.keys().copied().collect();
        all_sids.sort_unstable();
        for sid in all_sids {
            if directly_claimed_sids.contains(&sid) || non_story_owned_sids.contains(&sid) {
                continue;
            }
            let prefix = sid / 10_000;
            if let Some(&mm_id) = prefix_to_mm.get(&prefix) {
                fallback_sids_by_mm.entry(mm_id).or_default().push(sid);
            }
        }
    }

    // 9. Build one pure-text document per non-empty MainMission (dropping all empty/hollow stubs)
    let mut docs: Vec<Document> = Vec::with_capacity(main_missions.len() + 64);
    let mut pending_missions: Vec<PendingMissionDoc> = Vec::with_capacity(main_missions.len());
    let mut emitted_sids: HashSet<u32> = HashSet::with_capacity(talk_map.len());
    let mut emitted_missions: HashMap<u64, EmittedMissionSummary> = HashMap::new();
    let mut doc_idx_by_mm: HashMap<u64, usize> = HashMap::new();
    let mut used_chapter_ids: HashSet<u64> = HashSet::new();
    let mut used_conclusion_mms: HashSet<u64> = HashSet::new();
    let mut used_endmost_idxs: HashSet<usize> = HashSet::new();
    let mut used_mission_types: HashSet<i64> = HashSet::new();

    for (&mm_id, &mm_row) in &main_missions {
        let mtype_code = mm_row.field("Type").and_then(Value::as_i64).unwrap_or(0);
        let msub_type_code = mm_row.field("SubType").and_then(Value::as_i64).unwrap_or(0);
        let is_finality =
            mtype_code == MAIN_MISSION_TYPE_MAIN && msub_type_code == MAIN_MISSION_SUBTYPE_ENDMOST;
        let chapter_id = mm_row
            .field("ChapterID")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let is_narrative_chapter = chapter_id != 0 && chapter_id != EQUILIBRIUM_CHAPTER_ID;
        // Route non-narrative Type == 1 missions (e.g. Equilibrium Trials CH 100000) to
        // `stories/other/` so `stories/main/` contains exclusively narrative Trailblaze chapters.
        let mtype_str =
            if mtype_code == MAIN_MISSION_TYPE_MAIN && !is_finality && !is_narrative_chapter {
                "other"
            } else {
                mission_type_dir(mtype_code, msub_type_code)
            };
        let world_id = mm_row.field("WorldID").and_then(Value::as_u64).unwrap_or(0);

        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        for p in repo.baked_paths_with_ld("MainMission") {
            source_files.insert(p.to_owned());
        }

        let mut header_blocks: Vec<String> = Vec::new();
        let mut cast_names: BTreeSet<String> = BTreeSet::new();

        // 9a. Chapter description, ChronicleConclusion, and EndmostChronicle summaries
        let chapter_row = (chapter_id != 0)
            .then(|| chapters_by_id.get(&chapter_id).copied())
            .flatten();
        if let Some(ch_row) = chapter_row
            && let Some(desc) = ctx
                .resolve_field(ch_row, "ChapterDesc", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        {
            header_blocks.push(desc);
        }

        let conclusion_txt = conclusions_by_mm
            .get(&mm_id)
            .and_then(|r| ctx.resolve_field(r, "MissionConclusion", &mut doc_hashes))
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !conclusion_txt.is_empty() {
            if let Some(p) = repo.baked_path("ChronicleConclusion") {
                source_files.insert(p.to_owned());
            }
            header_blocks.push(conclusion_txt);
        }

        let endmost_idxs = endmost_by_mm.get(&mm_id).map_or(&[][..], Vec::as_slice);
        for &eidx in endmost_idxs {
            let entry = &endmost_entries[eidx];
            let etitle = entry
                .title_hash
                .and_then(|h| ctx.resolve_hash(h, &mut doc_hashes))
                .unwrap_or_default()
                .trim()
                .to_owned();
            let esum = entry
                .summary_hash
                .and_then(|h| ctx.resolve_hash(h, &mut doc_hashes))
                .unwrap_or_default()
                .trim()
                .to_owned();
            let mut lines = Vec::new();
            if !etitle.is_empty() {
                lines.push(etitle);
            }
            if !esum.is_empty() {
                lines.push(esum);
            }
            if !lines.is_empty() {
                if let Some(p) = repo.baked_path("EndmostChronicle") {
                    source_files.insert(p.to_owned());
                }
                header_blocks.push(lines.join("\n"));
            }
        }

        // 9b. Deduplicated SubMission target/description lines
        let sub_ids: Vec<u64> = subs_by_mm
            .get(&mm_id)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        let obj_lines = if sub_ids.is_empty() {
            Vec::new()
        } else {
            let lines = render_collapsed_objectives(ctx, &sub_ids, &sub_by_id, &mut doc_hashes);
            if !lines.is_empty() {
                for p in repo.baked_paths_with_ld("SubMission") {
                    source_files.insert(p.to_owned());
                }
            }
            lines
        };

        // Prepare per-PerformanceID summaries for this mission
        let mission_summaries = perf_summaries_by_mm
            .get(&mm_id)
            .map_or(&[][..], Vec::as_slice);
        let mut summary_by_pid: BTreeMap<u64, Vec<&PerfSummaryEntry>> = BTreeMap::new();
        for s in mission_summaries {
            summary_by_pid.entry(s.perf_id).or_default().push(s);
        }
        let mut emitted_summary_pids: HashSet<u64> = HashSet::new();

        // Collect all PerformanceIDs linked to this mission
        let mut perf_ids: BTreeSet<u64> = perf_bridge
            .pids_by_mm
            .get(&mm_id)
            .cloned()
            .unwrap_or_default();
        if let Some(srcs) = perf_bridge.source_tables_by_mm.get(&mm_id) {
            source_files.extend(srcs.iter().cloned());
        }

        // 9c. Dialogue scenes (with per-PerformanceID summaries placed right before each performance)
        let mut speakers: BTreeSet<String> = BTreeSet::new();
        let mut talk_cnt = 0usize;
        let mut choice_cnt = 0usize;
        let mut used_task_graph = false;
        let mut used_asb_timeline = false;
        let mut used_anchored = false;
        let mut used_fallback_prefix = false;
        let mut used_talk_table = false;
        let mut seen_scene_sigs: HashSet<Vec<String>> = HashSet::new();
        let mut mission_emitted_sids: HashSet<u32> = HashSet::new();
        let mut mission_emitted_non_sid_lines: HashSet<String> = HashSet::new();
        let mut mission_emitted_option_lines: HashSet<String> = HashSet::new();
        let mut scene_blocks: Vec<String> = Vec::new();

        if let Some(mm_graphs) = graphs_by_mm.get(&mm_id) {
            for g in mm_graphs {
                if let Some(pid) = g.performance_id {
                    perf_ids.insert(pid);
                }

                let mut scene_items: Vec<SceneItem> = Vec::new();
                let mut local_seen_sids: HashSet<u32> = HashSet::new();
                let mut local_seen_hashes: HashSet<u64> = HashSet::new();

                for ev in &g.events {
                    match ev {
                        StoryGraphEvent::Talk(sids) => {
                            for &sid in sids {
                                if !local_seen_sids.insert(sid) {
                                    continue;
                                }
                                if let Some(line) = render_talk_line(
                                    ctx,
                                    &talk_map,
                                    sid,
                                    None,
                                    &mut doc_hashes,
                                    &mut speakers,
                                ) {
                                    scene_items.push(SceneItem::speech(Some(sid), line));
                                    used_talk_table = true;
                                    used_task_graph = true;
                                    talk_cnt += 1;
                                }
                            }
                        }
                        StoryGraphEvent::OptionGroup(opts) => {
                            for opt in opts {
                                let mut otxt = String::new();
                                let mut opt_sid = None;
                                if let Some(osid) = opt.sentence_id
                                    && let Some(&(_, tx_h64)) = talk_map.get(&osid)
                                    && let Some(s) = ctx.resolve_hash(tx_h64, &mut doc_hashes)
                                {
                                    let trimmed = s.trim();
                                    if !trimmed.is_empty() {
                                        trimmed.clone_into(&mut otxt);
                                        opt_sid = Some(osid);
                                        used_talk_table = true;
                                    }
                                }
                                if otxt.is_empty()
                                    && let Some(h64) = opt.text_hash64
                                    && let Some(s) = ctx.resolve_hash(h64, &mut doc_hashes)
                                {
                                    s.trim().clone_into(&mut otxt);
                                }
                                if !otxt.is_empty() {
                                    scene_items
                                        .push(SceneItem::option(opt_sid, format!("- {otxt}")));
                                    choice_cnt += 1;
                                }
                            }
                        }
                        StoryGraphEvent::PlayableRef(playable_path) => {
                            if let Some(playables) = repo.playables()
                                && let Some(tl) = playables.get(playable_path)
                            {
                                let added = emit_playable_timeline_events(
                                    ctx,
                                    &talk_map,
                                    tl,
                                    &mut doc_hashes,
                                    &mut speakers,
                                    &mut local_seen_sids,
                                    &mut scene_items,
                                    &mut talk_cnt,
                                    &mut used_talk_table,
                                );
                                if added > 0 {
                                    used_asb_timeline = true;
                                }
                            }
                        }
                        StoryGraphEvent::TextHash(h64) => {
                            if !local_seen_hashes.insert(*h64) {
                                continue;
                            }
                            if let Some(s) = ctx.resolve_hash(*h64, &mut doc_hashes) {
                                let trimmed = s.trim();
                                if !trimmed.is_empty() {
                                    scene_items.push(SceneItem::speech(None, trimmed.to_owned()));
                                }
                            }
                        }
                    }
                }

                // If --no-asb and this graph had TalkSentence_N anchors, emit anchored SIDs here
                if !has_asb && !g.anchor_sids.is_empty() {
                    let mut sorted_anc = g.anchor_sids.clone();
                    sorted_anc.sort_unstable();
                    sorted_anc.dedup();
                    for sid in sorted_anc {
                        if !local_seen_sids.insert(sid) {
                            continue;
                        }
                        if let Some(line) = render_talk_line(
                            ctx,
                            &talk_map,
                            sid,
                            None,
                            &mut doc_hashes,
                            &mut speakers,
                        ) {
                            scene_items.push(SceneItem::speech(Some(sid), line));
                            used_talk_table = true;
                            used_anchored = true;
                            talk_cnt += 1;
                        }
                    }
                }

                // Deduplicate high-overlap repeat Act/DS scenes (>= 70% speech SIDs already emitted
                // or option-only duplicate scenes) and collapse consecutive duplicate option runs
                let scene_lines = filter_high_overlap_scene(
                    &scene_items,
                    &mut mission_emitted_sids,
                    &mut mission_emitted_non_sid_lines,
                    &mut mission_emitted_option_lines,
                );

                // Inline per-PerformanceID summary cleanly before its performance's dialogue
                let mut scene_summary_lines = Vec::new();
                if let Some(pid) = g.performance_id
                    && let Some(entries) = summary_by_pid.get(&pid)
                    && emitted_summary_pids.insert(pid)
                {
                    let mut seen_sum: HashSet<String> = HashSet::new();
                    for entry in entries {
                        if let Some(line) = render_perf_summary(
                            ctx,
                            entry,
                            &mut doc_hashes,
                            &mut source_files,
                            &mut cast_names,
                        ) && seen_sum.insert(line.clone())
                        {
                            scene_summary_lines.push(line);
                        }
                    }
                }

                let has_new_dialogue =
                    !scene_lines.is_empty() && seen_scene_sigs.insert(scene_lines.clone());
                if has_new_dialogue || !scene_summary_lines.is_empty() {
                    source_files.insert(g.baked_path.clone());
                    if !scene_summary_lines.is_empty() {
                        scene_blocks.push(scene_summary_lines.join("\n"));
                    }
                    if has_new_dialogue {
                        scene_blocks.push(scene_lines.join("\n"));
                    }
                }
            }
        }

        // In --no-asb mode, emit remaining empirically learned prefix SIDs for this mission
        if let Some(fb_sids) = fallback_sids_by_mm.get(&mm_id) {
            let mut fb_lines = Vec::new();
            for &sid in fb_sids {
                if mission_emitted_sids.contains(&sid) {
                    continue;
                }
                if let Some(line) =
                    render_talk_line(ctx, &talk_map, sid, None, &mut doc_hashes, &mut speakers)
                {
                    fb_lines.push(line);
                    mission_emitted_sids.insert(sid);
                    used_talk_table = true;
                    used_fallback_prefix = true;
                    talk_cnt += 1;
                }
            }
            if !fb_lines.is_empty() {
                scene_blocks.push(fb_lines.join("\n"));
            }
        }

        // Emit any remaining mission-owned per-PerformanceID summaries not attached inline to a scene
        let mut remaining_summaries: Vec<String> = Vec::new();
        let mut seen_rem_sum: HashSet<String> = HashSet::new();
        for (&pid, entries) in &summary_by_pid {
            if emitted_summary_pids.contains(&pid) {
                continue;
            }
            perf_ids.insert(pid);
            for entry in entries {
                if let Some(line) = render_perf_summary(
                    ctx,
                    entry,
                    &mut doc_hashes,
                    &mut source_files,
                    &mut cast_names,
                ) && seen_rem_sum.insert(line.clone())
                {
                    remaining_summaries.push(line);
                }
            }
        }
        // HARD EMPTY/HOLLOW MISSION GATE: drop ALL missions with zero actual body content!
        let has_body = header_blocks.iter().any(|b| !b.trim().is_empty())
            || obj_lines.iter().any(|l| !l.trim().is_empty())
            || remaining_summaries.iter().any(|l| !l.trim().is_empty())
            || scene_blocks.iter().any(|b| !b.trim().is_empty());
        if !has_body {
            continue;
        }

        // Mission is real & non-empty: commit emitted tracking sets & resolve metadata-only fields
        emitted_sids.extend(mission_emitted_sids);
        if conclusions_by_mm.contains_key(&mm_id) {
            used_conclusion_mms.insert(mm_id);
        }
        for &eidx in endmost_idxs {
            used_endmost_idxs.insert(eidx);
        }

        // Attach all mission-owned PerformanceSkipFlagC/D/E actor names into metadata + doc_hashes
        if let Some(actor_keys) = skip_actors_by_mm.get(&mm_id) {
            let mut added_actor = false;
            for key in actor_keys {
                if let Some(name) = ctx
                    .resolve_key(key, &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                {
                    cast_names.insert(name);
                    added_actor = true;
                }
            }
            if added_actor {
                for flag_tbl in [
                    "PerformanceSkipFlagC",
                    "PerformanceSkipFlagD",
                    "PerformanceSkipFlagE",
                ] {
                    if let Some(p) = repo.baked_path(flag_tbl) {
                        source_files.insert(p.to_owned());
                    }
                }
            }
            if let Some(pids) = skip_actor_pids_by_mm.get(&mm_id) {
                joined_actor_pids.extend(pids.iter().copied());
                perf_ids.extend(pids.iter().copied());
            }
        }

        // Resolve real in-game title & chapter/type/chronicle metadata strictly into .txt.metadata.json
        let title = ctx.resolve_title_field(mm_row, "Name", &mut doc_hashes);
        let mission_type_name = if is_finality {
            resolve_finality_mission_type_name(ctx, &mut doc_hashes, &mut source_files)
        } else {
            mission_type_rows
                .get(&mtype_code)
                .map(|&r| {
                    used_mission_types.insert(mtype_code);
                    if let Some(p) = repo.baked_path("MainMissionType") {
                        source_files.insert(p.to_owned());
                    }
                    ctx.resolve_title_field(r, "TypeName", &mut doc_hashes)
                })
                .unwrap_or_default()
        };

        let chronicle_node = (chapter_id != 0)
            .then(|| {
                chronicle
                    .chapter_idx_by_id
                    .get(&chapter_id)
                    .map(|&idx| &chronicle.chapters[idx])
            })
            .flatten();
        let chronicle_order = chronicle_node.map(|n| n.chronicle_order);
        let chronicle_pos_x = chronicle_node.map(|n| n.pos_x);
        let order_in_chapter = (chapter_id != 0)
            .then(|| {
                chronicle
                    .mission_order_by_ch_mm
                    .get(&(chapter_id, mm_id))
                    .copied()
            })
            .flatten();
        let effective_world_id = chronicle_node
            .map(|n| n.world_id)
            .filter(|&w| w != 0)
            .unwrap_or(world_id);
        let world_name = (effective_world_id != 0)
            .then(|| worlds_by_id.get(&effective_world_id).copied())
            .flatten()
            .map(|wrow| {
                if let Some(p) = repo.baked_path("WorldDataConfig") {
                    source_files.insert(p.to_owned());
                }
                ctx.resolve_title_field(wrow, "WorldName", &mut doc_hashes)
            })
            .unwrap_or_default();

        let (chapter_name, stage_name, chapter_sequence, act_name) =
            if let Some(ch_row) = chapter_row {
                used_chapter_ids.insert(chapter_id);
                for p in repo.baked_paths_with_ld("MissionChapterConfig") {
                    source_files.insert(p.to_owned());
                }
                let cname = ctx.resolve_title_field(ch_row, "ChapterName", &mut doc_hashes);
                let sname = ctx.resolve_title_field(ch_row, "StageName", &mut doc_hashes);
                let cseq = ctx.resolve_title_field(ch_row, "ChapterSequence", &mut doc_hashes);
                let aname = chronicle_node
                    .map(|n| n.story_act_id)
                    .filter(|&id| id != 0)
                    .and_then(|id| act_views_by_world.get(&id))
                    .or_else(|| act_views_by_world.get(&world_id))
                    .or_else(|| act_views_by_world.get(&effective_world_id))
                    .map(|av| {
                        if let Some(p) = repo.baked_path("MainStoryActView") {
                            source_files.insert(p.to_owned());
                        }
                        ctx.resolve_title_field(av, "Name", &mut doc_hashes)
                    })
                    .unwrap_or_default();
                (cname, sname, cseq, aname)
            } else {
                (String::new(), String::new(), String::new(), String::new())
            };

        let prev_chapter_id = chronicle_node.and_then(|n| n.prev_chapter_id);
        let prev_chapter_name = prev_chapter_id
            .and_then(|cid| chapters_by_id.get(&cid).copied())
            .and_then(|r| ctx.resolve_field_untracked(r, "ChapterName"))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let next_chapter_id = chronicle_node.and_then(|n| n.next_chapter_id);
        let next_chapter_name = next_chapter_id
            .and_then(|cid| chapters_by_id.get(&cid).copied())
            .and_then(|r| ctx.resolve_field_untracked(r, "ChapterName"))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        if used_talk_table && let Some(p) = repo.baked_path("TalkSentenceConfig") {
            source_files.insert(p.to_owned());
        }

        let dialogue_mode = resolve_dialogue_mode(
            used_task_graph,
            used_asb_timeline,
            used_anchored,
            used_fallback_prefix,
        );

        let mut details = serde_json::Map::new();
        details.insert("mission_type".to_owned(), json!(mtype_str));
        details.insert("mission_type_code".to_owned(), json!(mtype_code));
        details.insert("mission_sub_type_code".to_owned(), json!(msub_type_code));
        details.insert("mission_type_name".to_owned(), json!(mission_type_name));
        details.insert("chronicle_order".to_owned(), json!(chronicle_order));
        details.insert("chronicle_pos_x".to_owned(), json!(chronicle_pos_x));
        details.insert("order_in_chapter".to_owned(), json!(order_in_chapter));
        details.insert(
            "is_narrative_chapter".to_owned(),
            json!(is_narrative_chapter),
        );
        details.insert(
            "world_id".to_owned(),
            if effective_world_id != 0 {
                json!(effective_world_id)
            } else {
                json!(null)
            },
        );
        details.insert("world_name".to_owned(), json!(world_name));
        details.insert(
            "chapter_id".to_owned(),
            if chapter_id != 0 {
                json!(chapter_id)
            } else {
                json!(null)
            },
        );
        details.insert("chapter_name".to_owned(), json!(chapter_name));
        details.insert("stage_name".to_owned(), json!(stage_name));
        details.insert("chapter_sequence".to_owned(), json!(chapter_sequence));
        details.insert("act_name".to_owned(), json!(act_name));
        if let Some(pid) = prev_chapter_id {
            details.insert("prev_chapter_id".to_owned(), json!(pid));
            details.insert("prev_chapter_name".to_owned(), json!(prev_chapter_name));
        }
        if let Some(nid) = next_chapter_id {
            details.insert("next_chapter_id".to_owned(), json!(nid));
            details.insert("next_chapter_name".to_owned(), json!(next_chapter_name));
        }
        details.insert("dialogue_mode".to_owned(), json!(dialogue_mode));
        if !has_asb
            && let Some(prefs) = learned_prefixes_by_mm.get(&mm_id)
            && !prefs.is_empty()
        {
            details.insert(
                "learned_sid_prefixes".to_owned(),
                json!(prefs.iter().copied().collect::<Vec<_>>()),
            );
        }
        details.insert(
            "speakers".to_owned(),
            json!(speakers.into_iter().collect::<Vec<_>>()),
        );
        details.insert("talk_sentence_count".to_owned(), json!(talk_cnt));

        let primary_ids = if chapter_id != 0 {
            json!({ "main_mission_id": mm_id, "chapter_id": chapter_id })
        } else {
            json!({ "main_mission_id": mm_id })
        };

        pending_missions.push(PendingMissionDoc {
            mm_id,
            mtype_str,
            mtype_code,
            msub_type_code,
            chapter_id,
            world_id,
            title,
            dialogue_mode,
            header_blocks,
            obj_lines,
            remaining_summaries,
            scene_blocks,
            sub_ids: sub_ids.into_iter().collect(),
            perf_ids,
            cast_names,
            choice_cnt,
            source_files,
            doc_hashes,
            details,
            primary_ids,
            merged_mission_ids: BTreeSet::new(),
        });
    }

    // Consolidate redundant `objectives_only` siblings in `stories/finality/` and `stories/main/`
    // into their same-chapter, same-title dialogue-bearing sibling before finalizing documents.
    let folded_into =
        consolidate_objectives_only_siblings(&mut pending_missions, &chronicle.raid_links);

    for mut pending in pending_missions {
        let mut body_blocks = Vec::new();
        body_blocks.extend(pending.header_blocks);
        if !pending.obj_lines.is_empty() {
            body_blocks.push(pending.obj_lines.join("\n"));
        }
        if !pending.remaining_summaries.is_empty() {
            body_blocks.push(pending.remaining_summaries.join("\n"));
        }
        body_blocks.extend(pending.scene_blocks);
        let body = body_blocks.join("\n\n");
        if body.trim().is_empty() {
            continue;
        }

        pending.details.insert(
            "sub_mission_ids".to_owned(),
            json!(pending.sub_ids.into_iter().collect::<Vec<_>>()),
        );
        pending.details.insert(
            "performance_ids".to_owned(),
            json!(pending.perf_ids.into_iter().collect::<Vec<_>>()),
        );
        if !pending.cast_names.is_empty() {
            pending.details.insert(
                "cast".to_owned(),
                json!(pending.cast_names.into_iter().collect::<Vec<_>>()),
            );
        }
        pending
            .details
            .insert("choice_count".to_owned(), json!(pending.choice_cnt));
        if !pending.merged_mission_ids.is_empty() {
            pending.details.insert(
                "merged_mission_ids".to_owned(),
                json!(pending.merged_mission_ids.into_iter().collect::<Vec<_>>()),
            );
        }

        let doc_id = format!("stories/{}/{}", pending.mtype_str, pending.mm_id);
        emitted_missions.insert(
            pending.mm_id,
            EmittedMissionSummary {
                document_id: doc_id.clone(),
                title: pending.title.clone(),
                chapter_id: pending.chapter_id,
                world_id: pending.world_id,
                mtype_code: pending.mtype_code,
                msub_type_code: pending.msub_type_code,
            },
        );

        let doc = Document::new(
            doc_id,
            Category::Stories,
            pending.mtype_str,
            pending.title,
            body,
        )
        .with_source_files(pending.source_files)
        .with_referenced_hash64(pending.doc_hashes)
        .with_primary_ids(pending.primary_ids)
        .with_details(serde_json::Value::Object(pending.details));

        doc_idx_by_mm.insert(pending.mm_id, docs.len());
        docs.push(doc);
    }

    // Populate canonical `order_in_chapter` (`1..=N`) on every chapter-linked emitted mission
    // (including all `stories/finality/` missions and any chapter mission absent from a
    // `ChronicleSubGraph`), matching `stories/chronicle_index.txt.metadata.json` identically.
    apply_canonical_chapter_orders(
        &chronicle,
        &emitted_missions,
        &doc_idx_by_mm,
        &folded_into,
        &mut docs,
    );

    // 9d. Emit official Fate's Atlas chronological index (`stories/chronicle_index.txt`)
    if let Some(chron_doc) = build_chronicle_index_doc(
        ctx,
        &chronicle,
        &chapters_by_id,
        &worlds_by_id,
        &act_views_by_world,
        &mission_type_rows,
        &emitted_missions,
        &folded_into,
    ) {
        docs.push(chron_doc);
    }

    // 10. Split truly standalone story graphs & matching unjoined PerformanceSkip/Replay/Recall,
    //     routing world NPC PerformanceE dialogues cleanly into `conversations/npcs/{id}.txt` and
    //     enriching remaining `stories/unattached/{group_id}.txt` with world/plane/speaker metadata.
    let (standalone_docs, consumed_unjoined_perf_idxs) = build_unattached_scene_group_docs(
        ctx,
        &talk_map,
        &worlds_by_id,
        &standalone_graphs,
        &unjoined_perf_summaries,
        &mut emitted_sids,
    );
    docs.extend(standalone_docs);

    // 11. Emit remaining unattached TalkSentenceConfig rows grouped by `sid / 10000`
    //     under `stories/unattached/dialogue_{prefix}.txt` (omitting SIDs already emitted or
    //     owned by conversations/SU/books/events)
    docs.extend(build_unattached_dialogue_docs(
        ctx,
        &talk_map,
        &emitted_sids,
        &non_story_owned_sids,
    ));

    // 12. Build concise `stories/recaps.txt` for genuine story acts, storylines, recall indices,
    //     and any remaining unjoined chapter/conclusion/endmost/actor metadata
    let remaining_unjoined_perf: Vec<&PerfSummaryEntry> = unjoined_perf_summaries
        .iter()
        .enumerate()
        .filter(|(idx, _)| !consumed_unjoined_perf_idxs.contains(idx))
        .map(|(_, e)| e)
        .collect();
    let remaining_unjoined_endmost: Vec<usize> = unjoined_endmost
        .into_iter()
        .chain((0..endmost_entries.len()).filter(|idx| {
            !endmost_entries[*idx].mission_ids.is_empty() && !used_endmost_idxs.contains(idx)
        }))
        .collect();

    if let Some(recaps_doc) = build_recaps_doc(
        ctx,
        &remaining_unjoined_perf,
        &skip_actors_by_pid,
        &joined_actor_pids,
        &chapters_by_id,
        &used_chapter_ids,
        &conclusions_by_mm,
        &used_conclusion_mms,
        &endmost_entries,
        &remaining_unjoined_endmost,
        &mission_type_rows,
        &used_mission_types,
    ) {
        docs.push(recaps_doc);
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

fn claim_story_tables(ctx: &LangContext<'_>) {
    ctx.claim_table_with_ld("MainMission");
    ctx.claim_table("MainMissionType");
    ctx.claim_table_with_ld("SubMission");
    ctx.claim_table_with_ld("MissionChapterConfig");
    ctx.claim_table("ChronicleConclusion");
    ctx.claim_table("EndmostChronicle");
    ctx.claim_table("EndmostChronicleMissionPack");
    ctx.claim_table("EndmostChroniclePerformance");
    ctx.claim_table("MainStoryActView");
    ctx.claim_table("StroyLineUIData");
    ctx.claim_table("StoryLine");
    ctx.claim_table("StoryLineFloorData");
    ctx.claim_table("StroyLineTrialAvatarData");
    ctx.claim_table("PerformanceA");
    ctx.claim_table_with_ld("PerformanceC");
    ctx.claim_table_with_ld("PerformanceD");
    ctx.claim_table_with_ld("PerformanceDS");
    ctx.claim_table_with_ld("PerformanceE");
    ctx.claim_table("PerformanceCG");
    ctx.claim_table_with_ld("PerformanceVideo");
    ctx.claim_table("PerformanceSkipOverride");
    ctx.claim_table("PerformanceReplayOverride");
    ctx.claim_table("PerformanceRecallData");
    ctx.claim_table("PerformanceCategoryData");
    ctx.claim_table("PerformanceSkipFlagC");
    ctx.claim_table("PerformanceSkipFlagD");
    ctx.claim_table("PerformanceSkipFlagE");
    ctx.claim_table("PerformanceSkipCharacter");
    ctx.claim_table("TalkSentenceConfig");
    ctx.claim_table("TalkSentenceMultiVoice");
    ctx.claim_table("TalkSentenceImage");
    ctx.claim_table_with_ld("VoiceConfig");
    ctx.claim_table("MissionStoryEvent");
    ctx.claim_table("MissionGotoConfig");
    if ctx.repo().table("MissionTalkConfig").is_some() {
        ctx.claim_table("MissionTalkConfig");
    }
}

/// Structurally resolves `EndmostChronicle` rows without hardcoding any obfuscated field names:
/// - Matches integer / integer-list columns against `main_mission_ids`.
/// - Distinguishes Title vs Summary `TextID` columns by shorter vs longer average rendered length.
fn resolve_endmost_chronicle(
    ctx: &LangContext<'_>,
    main_mission_ids: &HashSet<u64>,
) -> Vec<EndmostEntry> {
    let rows = ctx.repo().rows("EndmostChronicle");
    if rows.is_empty() {
        return Vec::new();
    }

    // Measure average resolved text length per TextID field name across all rows
    let mut text_field_stats: HashMap<String, (usize, usize)> = HashMap::new();
    for row in rows {
        let Some(fields) = row.as_obj() else {
            continue;
        };
        for (fname, fval) in fields {
            if let Some((_, h64)) = fval.as_text_id()
                && h64 != 0
                && let Some(raw) = ctx.textmap().get_text(h64)
            {
                let entry = text_field_stats.entry(fname.clone()).or_insert((0, 0));
                entry.0 += raw.chars().count();
                entry.1 += 1;
            }
        }
    }

    // Order text fields by ascending average length (shortest = title, longest = summary)
    let mut ranked_text_fields: Vec<(String, usize)> = text_field_stats
        .into_iter()
        .filter(|(_, (_, cnt))| *cnt > 0)
        .map(|(name, (tot, cnt))| (name, tot / cnt))
        .collect();
    ranked_text_fields.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let title_field = ranked_text_fields.first().map(|(n, _)| n.as_str());
    let summary_field = (ranked_text_fields.len() >= 2)
        .then(|| ranked_text_fields.last().map(|(n, _)| n.as_str()))
        .flatten();

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(fields) = row.as_obj() else {
            continue;
        };
        let mut linked_mms: BTreeSet<u64> = BTreeSet::new();
        let mut title_hash: Option<u64> = None;
        let mut summary_hash: Option<u64> = None;

        for (fname, fval) in fields {
            if Some(fname.as_str()) == title_field {
                title_hash = value_to_text_hash64(fval);
            } else if Some(fname.as_str()) == summary_field {
                summary_hash = value_to_text_hash64(fval);
            } else if let Some(id) = fval.as_u64() {
                if main_mission_ids.contains(&id) {
                    linked_mms.insert(id);
                }
            } else if let Some(list) = fval.as_list() {
                for item in list {
                    if let Some(id) = item.as_u64()
                        && main_mission_ids.contains(&id)
                    {
                        linked_mms.insert(id);
                    }
                }
            }
        }

        if title_hash.is_some() || summary_hash.is_some() {
            out.push(EndmostEntry {
                mission_ids: linked_mms.into_iter().collect(),
                title_hash,
                summary_hash,
            });
        }
    }

    out
}

struct PerformanceBridge {
    pid_to_mm: HashMap<u64, u64>,
    baked_path_to_pid: HashMap<String, u64>,
    baked_path_to_mm: HashMap<String, u64>,
    pids_by_mm: HashMap<u64, BTreeSet<u64>>,
    source_tables_by_mm: HashMap<u64, BTreeSet<String>>,
}

/// Scans `Config/Level/Mission/{caller_mm}/*` graphs belonging to valid `MainMission` rows to
/// find `TriggerPerformance` / `PerformanceID` calls targeting non-`MainMission` folders
/// (e.g. `MainMission 1054506` calling `PerformanceID`s `105450500` & `105450508` in folder
/// `1054505`). Returns `(unique_pid_owner, unique_folder_owner)` where a unique `MainMission`
/// caller owns the performance or folder.
fn discover_cross_mission_perf_owners(
    repo: &GameDataRepo<'_>,
    main_mission_ids: &HashSet<u64>,
) -> (HashMap<u64, u64>, HashMap<u64, u64>) {
    let targets: Vec<(&str, u64, &'static str)> = repo
        .iter_paths_with_prefix("Config/Level/Mission/")
        .into_iter()
        .filter_map(|p| {
            let caller_mm = extract_mission_id_from_path(p)?;
            if !main_mission_ids.contains(&caller_mm) {
                return None;
            }
            let base = p.rsplit('/').next().unwrap_or(p);
            if base.starts_with("MissionInfo_") {
                return None;
            }
            let rt = infer_config_root_type(p)?;
            if rt != "RPG.GameCore.LevelGraphConfig" {
                return None;
            }
            Some((p, caller_mm, rt))
        })
        .collect();

    let decoder = repo.decoder();
    let batches: Vec<(u64, Vec<u64>)> = targets
        .par_iter()
        .filter_map(|&(p, caller_mm, rt)| {
            let raw = repo.archive().get_by_path(p).ok()??;
            let val = decoder.decode_config_root(raw, rt).ok()?;
            let mut pids = Vec::new();
            collect_referenced_performance_ids(&val, &mut pids);
            (!pids.is_empty()).then_some((caller_mm, pids))
        })
        .collect();

    let mut callers_by_pid: HashMap<u64, BTreeSet<u64>> = HashMap::new();
    let mut callers_by_folder: HashMap<u64, BTreeSet<u64>> = HashMap::new();
    for (caller_mm, pids) in batches {
        for pid in pids {
            if pid < 100 {
                continue;
            }
            let target_folder = pid / 100;
            if target_folder != caller_mm && !main_mission_ids.contains(&target_folder) {
                callers_by_pid.entry(pid).or_default().insert(caller_mm);
                callers_by_folder
                    .entry(target_folder)
                    .or_default()
                    .insert(caller_mm);
            }
        }
    }

    let unique_pid_owner: HashMap<u64, u64> = callers_by_pid
        .into_iter()
        .filter_map(|(pid, callers)| {
            (callers.len() == 1)
                .then(|| callers.into_iter().next().map(|c| (pid, c)))
                .flatten()
        })
        .collect();
    let unique_folder_owner: HashMap<u64, u64> = callers_by_folder
        .into_iter()
        .filter_map(|(folder, callers)| {
            (callers.len() == 1)
                .then(|| callers.into_iter().next().map(|c| (folder, c)))
                .flatten()
        })
        .collect();

    (unique_pid_owner, unique_folder_owner)
}

fn collect_referenced_performance_ids(val: &Value, out: &mut Vec<u64>) {
    match val {
        Value::Obj(fields) => {
            for (k, fv) in fields {
                if k == "PerformanceID" {
                    if let Some(id) = fv.as_u64()
                        && id >= 100
                    {
                        out.push(id);
                    }
                } else if k != "$type" && k != "$type_id" {
                    collect_referenced_performance_ids(fv, out);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                collect_referenced_performance_ids(item, out);
            }
        }
        Value::Map(entries) => {
            for (_, v) in entries {
                collect_referenced_performance_ids(v, out);
            }
        }
        _ => {}
    }
}

fn build_performance_bridge(
    repo: &GameDataRepo<'_>,
    main_mission_ids: &HashSet<u64>,
    cross_pid_owner: &HashMap<u64, u64>,
    cross_folder_owner: &HashMap<u64, u64>,
) -> PerformanceBridge {
    let mut pid_to_mm: HashMap<u64, u64> = HashMap::new();
    let mut baked_path_to_pid: HashMap<String, u64> = HashMap::new();
    let mut baked_path_to_mm: HashMap<String, u64> = HashMap::new();
    let mut pids_by_mm: HashMap<u64, BTreeSet<u64>> = HashMap::new();
    let mut source_tables_by_mm: HashMap<u64, BTreeSet<String>> = HashMap::new();

    for stem in [
        "PerformanceA",
        "PerformanceC",
        "PerformanceCLD",
        "PerformanceD",
        "PerformanceDLD",
        "PerformanceDS",
        "PerformanceDSLD",
        "PerformanceE",
        "PerformanceELD",
        "PerformanceCG",
        "PerformanceVideo",
        "PerformanceVideoLD",
    ] {
        let Some(tbl) = repo.table(stem) else {
            continue;
        };
        for row in &tbl.rows {
            let Some(pid) = row.field("PerformanceID").and_then(Value::as_u64) else {
                continue;
            };
            let ppath = row
                .field("PerformancePath")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let path_folder = extract_mission_id_from_path(ppath);
            let mm_from_path = path_folder.filter(|id| main_mission_ids.contains(id));
            let mm_from_pid = (pid >= 100)
                .then_some(pid / 100)
                .filter(|id| main_mission_ids.contains(id));
            let mm_from_cross = cross_pid_owner
                .get(&pid)
                .copied()
                .or_else(|| path_folder.and_then(|f| cross_folder_owner.get(&f).copied()))
                .or_else(|| {
                    (pid >= 100)
                        .then_some(pid / 100)
                        .and_then(|f| cross_folder_owner.get(&f).copied())
                });
            let mm_id = mm_from_path.or(mm_from_pid).or(mm_from_cross);

            if let Some(mid) = mm_id {
                pid_to_mm.entry(pid).or_insert(mid);
                pids_by_mm.entry(mid).or_default().insert(pid);
                source_tables_by_mm
                    .entry(mid)
                    .or_default()
                    .insert(tbl.baked_path.clone());
            }
            if !ppath.is_empty()
                && let Some(baked) = repo.resolve_json_to_baked_path(ppath)
            {
                baked_path_to_pid.entry(baked.clone()).or_insert(pid);
                if let Some(mid) = mm_id {
                    baked_path_to_mm.entry(baked).or_insert(mid);
                }
            }
        }
    }

    PerformanceBridge {
        pid_to_mm,
        baked_path_to_pid,
        baked_path_to_mm,
        pids_by_mm,
        source_tables_by_mm,
    }
}

fn build_skip_flag_actors(repo: &GameDataRepo<'_>) -> HashMap<u64, Vec<String>> {
    let mut actors: HashMap<u64, BTreeSet<String>> = HashMap::new();
    for stem in [
        "PerformanceSkipFlagC",
        "PerformanceSkipFlagD",
        "PerformanceSkipFlagE",
    ] {
        for row in repo.rows(stem) {
            let Some(pid) = row.field("PerformanceID").and_then(Value::as_u64) else {
                continue;
            };
            if let Some(list) = row.field("ActorList").and_then(Value::as_list) {
                for item in list {
                    if let Some(s) = item.as_str()
                        && !s.is_empty()
                    {
                        actors.entry(pid).or_default().insert(s.to_owned());
                    }
                }
            }
        }
    }
    actors
        .into_iter()
        .map(|(pid, set)| (pid, set.into_iter().collect()))
        .collect()
}

fn build_performance_summaries(
    ctx: &LangContext<'_>,
    bridge: &PerformanceBridge,
    main_mission_ids: &HashSet<u64>,
    cross_pid_owner: &HashMap<u64, u64>,
    cross_folder_owner: &HashMap<u64, u64>,
    skip_actors_by_pid: &HashMap<u64, Vec<String>>,
) -> (
    BTreeMap<u64, Vec<PerfSummaryEntry>>,
    Vec<PerfSummaryEntry>,
    HashSet<u64>,
) {
    let repo = ctx.repo();
    let mut by_mm: BTreeMap<u64, Vec<PerfSummaryEntry>> = BTreeMap::new();
    let mut unjoined: Vec<PerfSummaryEntry> = Vec::new();
    let mut joined_actor_pids: HashSet<u64> = HashSet::new();

    for (stem, desc_field, is_replay) in [
        ("PerformanceSkipOverride", "Desc", false),
        ("PerformanceReplayOverride", "Desc", true),
        ("PerformanceRecallData", "Name", true),
    ] {
        let Some(tbl) = repo.table(stem) else {
            continue;
        };
        for row in &tbl.rows {
            let Some(pid) = row.field("PerformanceID").and_then(Value::as_u64) else {
                continue;
            };
            let desc_hash = row
                .field(desc_field)
                .and_then(value_to_text_hash64)
                .unwrap_or(0);

            let mut actor_keys: BTreeSet<String> = BTreeSet::new();
            if let Some(list) = row.field("OverrideCharacterList").and_then(Value::as_list) {
                for v in list {
                    if let Some(s) = v.as_str()
                        && !s.is_empty()
                    {
                        actor_keys.insert(s.to_owned());
                    }
                }
            }
            if let Some(flag_actors) = skip_actors_by_pid.get(&pid) {
                actor_keys.extend(flag_actors.iter().cloned());
                joined_actor_pids.insert(pid);
            }

            if desc_hash == 0 && actor_keys.is_empty() {
                continue;
            }

            let mm_id = bridge
                .pid_to_mm
                .get(&pid)
                .copied()
                .or_else(|| (pid >= 100).then_some(pid / 100))
                .filter(|id| main_mission_ids.contains(id))
                .or_else(|| cross_pid_owner.get(&pid).copied())
                .or_else(|| {
                    (pid >= 100)
                        .then_some(pid / 100)
                        .and_then(|f| cross_folder_owner.get(&f).copied())
                });

            let entry = PerfSummaryEntry {
                perf_id: pid,
                is_replay,
                desc_hash,
                actor_keys: actor_keys.into_iter().collect(),
                source_table: tbl.baked_path.clone(),
            };
            if let Some(mid) = mm_id {
                by_mm.entry(mid).or_default().push(entry);
            } else {
                unjoined.push(entry);
            }
        }
    }

    for list in by_mm.values_mut() {
        list.sort_by_key(|e| (e.perf_id, e.is_replay));
    }
    unjoined.sort_by_key(|e| (e.perf_id, e.is_replay));

    (by_mm, unjoined, joined_actor_pids)
}

/// Resolves a per-`PerformanceID` summary strictly to pure in-game prose (`Desc` / `Name`),
/// recording actor names into `cast_names` (for `.txt.metadata.json` + `doc_hashes`) without
/// injecting synthetic `(Characters: ...)` labels into `.txt`.
fn render_perf_summary(
    ctx: &LangContext<'_>,
    entry: &PerfSummaryEntry,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
    cast_names: &mut BTreeSet<String>,
) -> Option<String> {
    let desc = if entry.desc_hash != 0 {
        ctx.resolve_hash(entry.desc_hash, doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        String::new()
    };

    let mut had_actor = false;
    for key in &entry.actor_keys {
        if let Some(name) = ctx
            .resolve_key(key, doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            cast_names.insert(name);
            had_actor = true;
        }
    }

    if !desc.is_empty() || had_actor {
        source_files.insert(entry.source_table.clone());
    }
    if had_actor {
        for flag_tbl in [
            "PerformanceSkipFlagC",
            "PerformanceSkipFlagD",
            "PerformanceSkipFlagE",
        ] {
            if let Some(p) = ctx.repo().baked_path(flag_tbl) {
                source_files.insert(p.to_owned());
            }
        }
    }

    (!desc.is_empty()).then_some(desc)
}

#[allow(clippy::too_many_lines)]
fn scan_story_graphs(
    ctx: &LangContext<'_>,
    talk_map: &HashMap<u32, (u64, u64)>,
    main_mission_ids: &HashSet<u64>,
    bridge: &PerformanceBridge,
    cross_folder_owner: &HashMap<u64, u64>,
    extra_mission_graph_paths: &BTreeMap<String, u64>,
) -> Vec<ExtractedStoryGraph> {
    let repo = ctx.repo();
    let textmap = ctx.textmap();

    let mut target_paths: BTreeSet<String> = BTreeSet::new();
    for &prefix in STORY_CONFIG_PREFIXES {
        for p in repo.iter_paths_with_prefix(prefix) {
            target_paths.insert(p.to_owned());
        }
    }
    for baked in bridge.baked_path_to_pid.keys() {
        target_paths.insert(baked.clone());
    }
    for baked in extra_mission_graph_paths.keys() {
        target_paths.insert(baked.clone());
    }
    for p in repo.iter_paths_with_prefix(FOUR_ROTATE_VOXEL_MISSION_PREFIX) {
        target_paths.insert(p.to_owned());
    }

    let targets: Vec<(String, &'static str)> = target_paths
        .into_iter()
        .filter_map(|p| {
            let rt = infer_config_root_type(&p)?;
            if rt != "RPG.GameCore.LevelGraphConfig" && rt != "RPG.GameCore.LittleGameLevelConfig" {
                return None;
            }
            Some((p, rt))
        })
        .collect();

    let decoder = repo.decoder();
    targets
        .par_iter()
        .filter_map(|(path, rt)| {
            let raw = repo.archive().get_by_path(path).ok()??;
            let val = decoder.decode_config_root(raw, rt).ok()?;

            let mut events = Vec::new();
            let mut direct_sids = Vec::new();
            let mut anchor_sids = Vec::new();
            let mut captured_sids: HashSet<u32> = HashSet::new();
            let mut captured_hashes: HashSet<u64> = HashSet::new();
            let mut has_playable_ref = false;

            if *rt == "RPG.GameCore.LevelGraphConfig" {
                extract_story_level_graph(
                    &val,
                    talk_map,
                    textmap,
                    &mut events,
                    &mut direct_sids,
                    &mut anchor_sids,
                    &mut captured_sids,
                    &mut captured_hashes,
                    &mut has_playable_ref,
                );

                // Catch any remaining direct TalkSentenceIDs, TalkSentence_N anchors, .playable refs, or TextIDs
                collect_story_fallback(
                    &val,
                    talk_map,
                    textmap,
                    &mut events,
                    &mut direct_sids,
                    &mut anchor_sids,
                    &mut captured_sids,
                    &mut captured_hashes,
                    &mut has_playable_ref,
                );
            } else {
                // RPG.GameCore.LittleGameLevelConfig (e.g. mission-linked FourRotateVoxel):
                // extract all embedded TalkSentenceIDs in deterministic order.
                let mut lg_sids = Vec::new();
                collect_direct_sids_fast(&val, talk_map, &mut lg_sids);
                let mut unique_sids = Vec::new();
                for sid in lg_sids {
                    if captured_sids.insert(sid) {
                        direct_sids.push(sid);
                        unique_sids.push(sid);
                    }
                }
                if !unique_sids.is_empty() {
                    events.push(StoryGraphEvent::Talk(unique_sids));
                }
            }

            if events.is_empty() && anchor_sids.is_empty() {
                return None;
            }

            let mission_id = bridge
                .baked_path_to_mm
                .get(path)
                .copied()
                .or_else(|| extra_mission_graph_paths.get(path).copied())
                .or_else(|| {
                    val.field("LevelSettings")
                        .and_then(|ls| ls.field("SubMissionID"))
                        .and_then(Value::as_u64)
                        .and_then(|sm| (sm >= 100).then_some(sm / 100))
                        .filter(|id| main_mission_ids.contains(id))
                })
                .or_else(|| {
                    extract_mission_id_from_path(path).filter(|id| main_mission_ids.contains(id))
                })
                .or_else(|| {
                    extract_mission_id_from_path(path)
                        .and_then(|f| cross_folder_owner.get(&f).copied())
                });
            let performance_id = bridge.baked_path_to_pid.get(path).copied();

            Some(ExtractedStoryGraph {
                baked_path: path.clone(),
                stem: path_stem(path),
                mission_id,
                performance_id,
                events,
                direct_sids,
                anchor_sids,
                has_playable_ref,
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn extract_story_level_graph(
    val: &Value,
    talk_map: &HashMap<u32, (u64, u64)>,
    textmap: &hsr_designdata::TextMap,
    events: &mut Vec<StoryGraphEvent>,
    direct_sids: &mut Vec<u32>,
    anchor_sids: &mut Vec<u32>,
    captured_sids: &mut HashSet<u32>,
    captured_hashes: &mut HashSet<u64>,
    has_playable_ref: &mut bool,
) {
    for seq_key in ["OnInitSequece", "OnStartSequece"] {
        if let Some(seqs) = val.field(seq_key).and_then(Value::as_list) {
            for seq in seqs {
                if let Some(tasks) = seq.field("TaskList").and_then(Value::as_list) {
                    walk_story_tasks(
                        tasks,
                        talk_map,
                        textmap,
                        events,
                        direct_sids,
                        anchor_sids,
                        captured_sids,
                        captured_hashes,
                        has_playable_ref,
                        0,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn walk_story_tasks(
    tasks: &[Value],
    talk_map: &HashMap<u32, (u64, u64)>,
    textmap: &hsr_designdata::TextMap,
    events: &mut Vec<StoryGraphEvent>,
    direct_sids: &mut Vec<u32>,
    anchor_sids: &mut Vec<u32>,
    captured_sids: &mut HashSet<u32>,
    captured_hashes: &mut HashSet<u64>,
    has_playable_ref: &mut bool,
    depth: usize,
) {
    if depth > 48 {
        return;
    }
    for task in tasks {
        let cls = task
            .type_name()
            .and_then(|t| t.rsplit('.').next())
            .unwrap_or_default();

        match cls {
            "PlayTimeline" | "BattlePerformTimeline" | "DebateInitialize" => {
                for fld in ["TimelineName", "TimelinePath", "TestimonyTimelinePath"] {
                    if let Some(p) = task.field(fld).and_then(Value::as_str)
                        && is_playable_path(p)
                    {
                        *has_playable_ref = true;
                        events.push(StoryGraphEvent::PlayableRef(normalize_playable_ref(p)));
                    }
                }
            }
            "PlayAndWaitSimpleTalk"
            | "PlaySimpleTalk"
            | "PlayMissionTalk"
            | "PlayPenaconyEndmostSimpleTalk"
            | "PlayMusicRhythmTalk"
            | "SimpleTalkListConfig" => {
                let mut sids = Vec::new();
                if let Some(stl) = task.field("SimpleTalkList").and_then(Value::as_list) {
                    for it in stl {
                        for &k in &["TalkSentenceID", "TalkSentenceId", "SentenceID"] {
                            if let Some(sid) = it
                                .field(k)
                                .and_then(Value::as_u64)
                                .and_then(|v| u32::try_from(v).ok())
                                && talk_map.contains_key(&sid)
                            {
                                captured_sids.insert(sid);
                                direct_sids.push(sid);
                                sids.push(sid);
                                break;
                            }
                        }
                    }
                }
                // Handle PlayMissionTalk StartSentenceID..=EndSentenceID FixPoint range
                if let (Some(start_v), Some(end_v)) = (
                    task.field("StartSentenceID").and_then(dynamic_float_to_u32),
                    task.field("EndSentenceID").and_then(dynamic_float_to_u32),
                ) && start_v > 0
                    && start_v <= end_v
                    && (end_v - start_v) <= 500
                {
                    for sid in start_v..=end_v {
                        if talk_map.contains_key(&sid) {
                            captured_sids.insert(sid);
                            direct_sids.push(sid);
                            sids.push(sid);
                        }
                    }
                }
                if !sids.is_empty() {
                    events.push(StoryGraphEvent::Talk(sids));
                }
            }
            "PlayOptionTalk" | "ConvincePlayOptionTalk" => {
                if let Some(opts) = task.field("OptionList").and_then(Value::as_list) {
                    let mut parsed = Vec::new();
                    for o in opts {
                        let sid = o
                            .field("TalkSentenceID")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            .filter(|s| talk_map.contains_key(s));
                        if let Some(s) = sid {
                            captured_sids.insert(s);
                            direct_sids.push(s);
                        }
                        let tid = o
                            .field("OptionTextmapID")
                            .or_else(|| o.field("OptionText"))
                            .and_then(value_to_text_hash64)
                            .filter(|&h| textmap.get(h).is_some());
                        if let Some(h) = tid {
                            captured_hashes.insert(h);
                        }
                        if let Some(trig) = o.field("TriggerCustomString").and_then(Value::as_str) {
                            extract_talk_sentence_anchors(trig, talk_map, anchor_sids);
                        }
                        if sid.is_some() || tid.is_some() {
                            parsed.push(GraphOption {
                                sentence_id: sid,
                                text_hash64: tid,
                            });
                        }
                    }
                    if !parsed.is_empty() {
                        events.push(StoryGraphEvent::OptionGroup(parsed));
                    }
                }
            }
            "WaitCustomString" | "TriggerCustomString" | "TriggerCustomStringOnDialogEnd" => {
                if let Some(cs) = task.field("CustomString") {
                    let s = cs
                        .as_str()
                        .or_else(|| cs.field("Value").and_then(Value::as_str));
                    if let Some(val) = s {
                        extract_talk_sentence_anchors(val, talk_map, anchor_sids);
                    }
                }
            }
            "PerformanceTransition"
            | "PerformanceEndBlackText"
            | "PlayScreenTransfer"
            | "PlayMultiVoiceTalk"
            | "OpticalIllusionBubble" => {
                let mut sids = Vec::new();
                for &k in &["TalkSentenceID", "SentenceId", "SentenceID"] {
                    if let Some(sid) = task
                        .field(k)
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                        && talk_map.contains_key(&sid)
                    {
                        captured_sids.insert(sid);
                        direct_sids.push(sid);
                        sids.push(sid);
                    }
                }
                if let Some(list) = task.field("TalkSentenceIDList").and_then(Value::as_list) {
                    for v in list {
                        if let Some(sid) = v.as_u64().and_then(|x| u32::try_from(x).ok())
                            && talk_map.contains_key(&sid)
                        {
                            captured_sids.insert(sid);
                            direct_sids.push(sid);
                            sids.push(sid);
                        }
                    }
                }
                if !sids.is_empty() {
                    events.push(StoryGraphEvent::Talk(sids));
                }
            }
            "PlayNPCBubbleTalk" | "PlayNPCSingleBubbleTalk" => {
                let mut sids = Vec::new();
                if let Some(sid) = task
                    .field("TalkSentenceID")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    && talk_map.contains_key(&sid)
                {
                    captured_sids.insert(sid);
                    direct_sids.push(sid);
                    sids.push(sid);
                }
                if let Some(list) = task.field("BubbleTalkInfoList").and_then(Value::as_list) {
                    for item in list {
                        if let Some(sid) = item
                            .field("TalkSentenceID")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            && talk_map.contains_key(&sid)
                        {
                            captured_sids.insert(sid);
                            direct_sids.push(sid);
                            sids.push(sid);
                        }
                        if let Some(h64) = item
                            .field("ContentTextID")
                            .and_then(value_to_text_hash64)
                            .filter(|&h| textmap.get(h).is_some())
                            && captured_hashes.insert(h64)
                        {
                            events.push(StoryGraphEvent::TextHash(h64));
                        }
                    }
                }
                if !sids.is_empty() {
                    events.push(StoryGraphEvent::Talk(sids));
                }
            }
            "AddMenuItem" | "AddMissionMenuItem" => {
                if let Some(h64) = task
                    .field("MenuItemTextID")
                    .and_then(value_to_text_hash64)
                    .filter(|&h| textmap.get(h).is_some())
                    && captured_hashes.insert(h64)
                {
                    events.push(StoryGraphEvent::TextHash(h64));
                }
            }
            "TriggerConfirmDialog" => {
                for fld in ["TextMapID", "ConfirmTextMapID", "CancelTextMapID"] {
                    if let Some(h64) = task
                        .field(fld)
                        .and_then(value_to_text_hash64)
                        .filter(|&h| textmap.get(h).is_some())
                        && captured_hashes.insert(h64)
                    {
                        events.push(StoryGraphEvent::TextHash(h64));
                    }
                }
            }
            _ => {}
        }

        // Recurse into nested task containers
        if let Some(fields) = task.as_obj() {
            for (k, v) in fields {
                if matches!(
                    k.as_str(),
                    "TaskList"
                        | "SuccessTaskList"
                        | "FailedTaskList"
                        | "OnSuccess"
                        | "OnFailed"
                        | "Default"
                        | "OnPressedCallback"
                        | "OnTriggerCallback"
                        | "CallbackConfig"
                ) {
                    if let Some(sub) = v.as_list() {
                        walk_story_tasks(
                            sub,
                            talk_map,
                            textmap,
                            events,
                            direct_sids,
                            anchor_sids,
                            captured_sids,
                            captured_hashes,
                            has_playable_ref,
                            depth + 1,
                        );
                    }
                } else if k == "Cases"
                    && let Some(cases) = v.as_list()
                {
                    for case_val in cases {
                        if let Some(sub) = case_val.field("TaskList").and_then(Value::as_list) {
                            walk_story_tasks(
                                sub,
                                talk_map,
                                textmap,
                                events,
                                direct_sids,
                                anchor_sids,
                                captured_sids,
                                captured_hashes,
                                has_playable_ref,
                                depth + 1,
                            );
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn collect_story_fallback(
    val: &Value,
    talk_map: &HashMap<u32, (u64, u64)>,
    textmap: &hsr_designdata::TextMap,
    events: &mut Vec<StoryGraphEvent>,
    direct_sids: &mut Vec<u32>,
    anchor_sids: &mut Vec<u32>,
    captured_sids: &mut HashSet<u32>,
    captured_hashes: &mut HashSet<u64>,
    has_playable_ref: &mut bool,
) {
    match val {
        Value::TextId { hash64, .. } => {
            if *hash64 != 0 && textmap.get(*hash64).is_some() && captured_hashes.insert(*hash64) {
                events.push(StoryGraphEvent::TextHash(*hash64));
            }
        }
        Value::Str(s) => {
            if s.contains("TalkSentence_") {
                extract_talk_sentence_anchors(s, talk_map, anchor_sids);
            }
            if is_playable_path(s) {
                let norm = normalize_playable_ref(s);
                let already = events
                    .iter()
                    .any(|e| matches!(e, StoryGraphEvent::PlayableRef(p) if p == &norm));
                if !already {
                    *has_playable_ref = true;
                    events.push(StoryGraphEvent::PlayableRef(norm));
                }
            } else if s.len() >= 3 {
                let h64 = text_hash64(s);
                if textmap.get(h64).is_some() && captured_hashes.insert(h64) {
                    events.push(StoryGraphEvent::TextHash(h64));
                }
            }
        }
        Value::List(items) => {
            for it in items {
                collect_story_fallback(
                    it,
                    talk_map,
                    textmap,
                    events,
                    direct_sids,
                    anchor_sids,
                    captured_sids,
                    captured_hashes,
                    has_playable_ref,
                );
            }
        }
        Value::Map(entries) => {
            for (k, v) in entries {
                collect_story_fallback(
                    k,
                    talk_map,
                    textmap,
                    events,
                    direct_sids,
                    anchor_sids,
                    captured_sids,
                    captured_hashes,
                    has_playable_ref,
                );
                collect_story_fallback(
                    v,
                    talk_map,
                    textmap,
                    events,
                    direct_sids,
                    anchor_sids,
                    captured_sids,
                    captured_hashes,
                    has_playable_ref,
                );
            }
        }
        Value::Obj(fields) => {
            // Check StartSentenceID..EndSentenceID anywhere in nested tasks
            if let (Some(start_v), Some(end_v)) = (
                val.field("StartSentenceID").and_then(dynamic_float_to_u32),
                val.field("EndSentenceID").and_then(dynamic_float_to_u32),
            ) && start_v > 0
                && start_v <= end_v
                && (end_v - start_v) <= 500
            {
                let mut range_sids = Vec::new();
                for sid in start_v..=end_v {
                    if talk_map.contains_key(&sid) && captured_sids.insert(sid) {
                        direct_sids.push(sid);
                        range_sids.push(sid);
                    }
                }
                if !range_sids.is_empty() {
                    events.push(StoryGraphEvent::Talk(range_sids));
                }
            }

            for (k, v) in fields {
                if k == "$type" || k == "$type_id" {
                    continue;
                }
                if DIRECT_SID_KEYS.contains(&k.as_str())
                    && let Some(sid) = v.as_u64().and_then(|x| u32::try_from(x).ok())
                    && talk_map.contains_key(&sid)
                {
                    if captured_sids.insert(sid) {
                        direct_sids.push(sid);
                        events.push(StoryGraphEvent::Talk(vec![sid]));
                    }
                    continue;
                }
                collect_story_fallback(
                    v,
                    talk_map,
                    textmap,
                    events,
                    direct_sids,
                    anchor_sids,
                    captured_sids,
                    captured_hashes,
                    has_playable_ref,
                );
            }
        }
        Value::Null
        | Value::Bool(_)
        | Value::Int(_)
        | Value::UInt(_)
        | Value::Float(_)
        | Value::FixPoint(_) => {}
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn emit_playable_timeline_events(
    ctx: &LangContext<'_>,
    talk_map: &HashMap<u32, (u64, u64)>,
    timeline: &hsr_asb::PlayableTimeline,
    doc_hashes: &mut BTreeSet<u64>,
    speakers: &mut BTreeSet<String>,
    local_seen_sids: &mut HashSet<u32>,
    scene_items: &mut Vec<SceneItem>,
    talk_cnt: &mut usize,
    used_talk_table: &mut bool,
) -> usize {
    let mut added = 0usize;
    for ev in &timeline.events {
        if ev.muted {
            continue;
        }
        match &ev.kind {
            TimelineEventKind::TalkSentence {
                sentence_id,
                speaker_override,
                ..
            }
            | TimelineEventKind::BattleTalk {
                sentence_id,
                speaker_override,
            } => {
                if local_seen_sids.insert(*sentence_id)
                    && let Some(line) = render_talk_line(
                        ctx,
                        talk_map,
                        *sentence_id,
                        speaker_override.as_deref(),
                        doc_hashes,
                        speakers,
                    )
                {
                    scene_items.push(SceneItem::speech(Some(*sentence_id), line));
                    *used_talk_table = true;
                    *talk_cnt += 1;
                    added += 1;
                }
            }
            TimelineEventKind::ScreenTransferText { sentence_id }
            | TimelineEventKind::DebateTalk { sentence_id, .. } => {
                if local_seen_sids.insert(*sentence_id)
                    && let Some(line) =
                        render_talk_line(ctx, talk_map, *sentence_id, None, doc_hashes, speakers)
                {
                    scene_items.push(SceneItem::speech(Some(*sentence_id), line));
                    *used_talk_table = true;
                    *talk_cnt += 1;
                    added += 1;
                }
            }
            TimelineEventKind::LiveStreamText {
                name_hash64,
                title_hash64,
                ..
            } => {
                let name = name_hash64
                    .and_then(|h| ctx.resolve_hash(h, doc_hashes))
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let title = title_hash64
                    .and_then(|h| ctx.resolve_hash(h, doc_hashes))
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                match (name.is_empty(), title.is_empty()) {
                    (false, false) => {
                        speakers.insert(name.clone());
                        scene_items.push(SceneItem::speech(None, format!("{name}: {title}")));
                        added += 1;
                    }
                    (false, true) => {
                        scene_items.push(SceneItem::speech(None, name));
                        added += 1;
                    }
                    (true, false) => {
                        scene_items.push(SceneItem::speech(None, title));
                        added += 1;
                    }
                    (true, true) => {}
                }
            }
            TimelineEventKind::SdfText { sdf_text_id, .. } => {
                if talk_map.contains_key(sdf_text_id)
                    && local_seen_sids.insert(*sdf_text_id)
                    && let Some(line) =
                        render_talk_line(ctx, talk_map, *sdf_text_id, None, doc_hashes, speakers)
                {
                    scene_items.push(SceneItem::speech(Some(*sdf_text_id), line));
                    *used_talk_table = true;
                    *talk_cnt += 1;
                    added += 1;
                }
            }
            TimelineEventKind::FateCaption { caption_ids, .. } => {
                for &cid in caption_ids {
                    if talk_map.contains_key(&cid)
                        && local_seen_sids.insert(cid)
                        && let Some(line) =
                            render_talk_line(ctx, talk_map, cid, None, doc_hashes, speakers)
                    {
                        scene_items.push(SceneItem::speech(Some(cid), line));
                        *used_talk_table = true;
                        *talk_cnt += 1;
                        added += 1;
                    }
                }
            }
            TimelineEventKind::SimpleTalkMarker { sentence_id } => {
                if talk_map.contains_key(sentence_id)
                    && local_seen_sids.insert(*sentence_id)
                    && let Some(line) =
                        render_talk_line(ctx, talk_map, *sentence_id, None, doc_hashes, speakers)
                {
                    scene_items.push(SceneItem::speech(Some(*sentence_id), line));
                    *used_talk_table = true;
                    *talk_cnt += 1;
                    added += 1;
                }
            }
            TimelineEventKind::Danmu { .. } => {}
        }
    }
    added
}

/// Collects all non-muted `TalkSentenceID`s emitted by a decoded `.playable` timeline.
fn collect_playable_timeline_sids(
    timeline: &hsr_asb::PlayableTimeline,
    talk_map: &HashMap<u32, (u64, u64)>,
) -> Vec<u32> {
    let mut out = Vec::new();
    for ev in &timeline.events {
        if ev.muted {
            continue;
        }
        match &ev.kind {
            TimelineEventKind::TalkSentence { sentence_id, .. }
            | TimelineEventKind::BattleTalk { sentence_id, .. }
            | TimelineEventKind::ScreenTransferText { sentence_id }
            | TimelineEventKind::DebateTalk { sentence_id, .. }
            | TimelineEventKind::SimpleTalkMarker { sentence_id } => {
                if talk_map.contains_key(sentence_id) {
                    out.push(*sentence_id);
                }
            }
            TimelineEventKind::SdfText { sdf_text_id, .. } => {
                if talk_map.contains_key(sdf_text_id) {
                    out.push(*sdf_text_id);
                }
            }
            TimelineEventKind::FateCaption { caption_ids, .. } => {
                for &cid in caption_ids {
                    if talk_map.contains_key(&cid) {
                        out.push(cid);
                    }
                }
            }
            TimelineEventKind::LiveStreamText { .. } | TimelineEventKind::Danmu { .. } => {}
        }
    }
    out
}

/// Strict single-mission prefix ownership for full ASB mode: assigns a `TalkSentenceID / 10_000`
/// prefix only when one mission accounts for `>= 95%` of all direct/playable SIDs for that prefix
/// with at least 5 hits.
fn learn_strict_asb_prefix_ownership(
    graphs_by_mm: &BTreeMap<u64, Vec<ExtractedStoryGraph>>,
    playable_sids_by_mm: &HashMap<u64, Vec<u32>>,
) -> (HashMap<u32, u64>, HashMap<u64, BTreeSet<u32>>) {
    let mut votes: HashMap<u32, BTreeMap<u64, usize>> = HashMap::new();
    for (&mm_id, list) in graphs_by_mm {
        for g in list {
            for &sid in g.direct_sids.iter().chain(g.anchor_sids.iter()) {
                let prefix = sid / 10_000;
                *votes.entry(prefix).or_default().entry(mm_id).or_insert(0) += 1;
            }
        }
        if let Some(psids) = playable_sids_by_mm.get(&mm_id) {
            for &sid in psids {
                let prefix = sid / 10_000;
                *votes.entry(prefix).or_default().entry(mm_id).or_insert(0) += 1;
            }
        }
    }

    let mut owner: HashMap<u32, u64> = HashMap::new();
    let mut learned_by_mm: HashMap<u64, BTreeSet<u32>> = HashMap::new();
    for (prefix, mm_counts) in votes {
        let total: usize = mm_counts.values().sum();
        if let Some((&best_mm, &best_cnt)) = mm_counts
            .iter()
            .max_by(|(mm_a, cnt_a), (mm_b, cnt_b)| cnt_a.cmp(cnt_b).then_with(|| mm_b.cmp(mm_a)))
            && best_cnt >= 5
            && best_cnt.saturating_mul(100) >= total.saturating_mul(95)
        {
            owner.insert(prefix, best_mm);
            learned_by_mm.entry(best_mm).or_default().insert(prefix);
        }
    }
    (owner, learned_by_mm)
}

fn learn_no_asb_prefix_ownership(
    graphs_by_mm: &BTreeMap<u64, Vec<ExtractedStoryGraph>>,
) -> (HashMap<u32, u64>, HashMap<u64, BTreeSet<u32>>) {
    // Count (prefix -> mission_id -> hit_count) from direct SIDs and TalkSentence_N anchors
    let mut votes: HashMap<u32, BTreeMap<u64, usize>> = HashMap::new();
    let mut learned_by_mm: HashMap<u64, BTreeSet<u32>> = HashMap::new();

    for (&mm_id, list) in graphs_by_mm {
        for g in list {
            for &sid in g.direct_sids.iter().chain(g.anchor_sids.iter()) {
                let prefix = sid / 10_000;
                *votes.entry(prefix).or_default().entry(mm_id).or_insert(0) += 1;
                learned_by_mm.entry(mm_id).or_default().insert(prefix);
            }
        }
    }

    // Deterministic tie-break: highest hit count, then lowest MainMissionID
    let mut owner: HashMap<u32, u64> = HashMap::with_capacity(votes.len());
    for (prefix, mm_counts) in votes {
        if let Some((&best_mm, _)) = mm_counts
            .iter()
            .max_by(|(mm_a, cnt_a), (mm_b, cnt_b)| cnt_a.cmp(cnt_b).then_with(|| mm_b.cmp(mm_a)))
        {
            owner.insert(prefix, best_mm);
        }
    }

    (owner, learned_by_mm)
}

fn collect_non_story_talk_sentence_ids(
    repo: &GameDataRepo<'_>,
    talk_map: &HashMap<u32, (u64, u64)>,
) -> HashSet<u32> {
    let mut owned = conversations::collect_owned_talk_sentence_ids(repo);

    let mut paths: Vec<(&str, &'static str)> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for &prefix in OTHER_CATEGORY_SID_PREFIXES {
        for p in repo.iter_paths_with_prefix(prefix) {
            if seen.insert(p)
                && let Some(rt) = infer_config_root_type(p)
            {
                paths.push((p, rt));
            }
        }
    }

    let decoder = repo.decoder();
    let batches: Vec<Vec<u32>> = paths
        .par_iter()
        .filter_map(|&(p, rt)| {
            let raw = repo.archive().get_by_path(p).ok()??;
            let val = decoder.decode_config_root(raw, rt).ok()?;
            let mut sids = Vec::new();
            collect_direct_sids_fast(&val, talk_map, &mut sids);
            (!sids.is_empty()).then_some(sids)
        })
        .collect();
    for b in batches {
        owned.extend(b);
    }

    // Event Excel tables referencing TalkSentenceIDs
    for (tbl_name, field_names) in [
        ("IdleLiveChatStoryPhase", &["ChatList"][..]),
        ("CakeConfig", &["CatCaughtLines", "CatMissedLines"][..]),
        ("MazePuzzleOrigamiColony", &["TalkSentenceID"][..]),
        ("ChimeraDuelMaster", &["TalkSentenceID"][..]),
    ] {
        for row in repo.rows(tbl_name) {
            for &fld in field_names {
                if let Some(v) = row.field(fld) {
                    if let Some(sid) = v.as_u64().and_then(|x| u32::try_from(x).ok())
                        && talk_map.contains_key(&sid)
                    {
                        owned.insert(sid);
                    } else if let Some(list) = v.as_list() {
                        for item in list {
                            if let Some(sid) = item.as_u64().and_then(|x| u32::try_from(x).ok())
                                && talk_map.contains_key(&sid)
                            {
                                owned.insert(sid);
                            }
                        }
                    }
                }
            }
        }
    }

    owned
}

fn collect_direct_sids_fast(val: &Value, talk_map: &HashMap<u32, (u64, u64)>, out: &mut Vec<u32>) {
    match val {
        Value::List(items) => {
            for it in items {
                collect_direct_sids_fast(it, talk_map, out);
            }
        }
        Value::Map(entries) => {
            for (k, v) in entries {
                collect_direct_sids_fast(k, talk_map, out);
                collect_direct_sids_fast(v, talk_map, out);
            }
        }
        Value::Obj(fields) => {
            for (k, v) in fields {
                if k == "$type" || k == "$type_id" {
                    continue;
                }
                if DIRECT_SID_KEYS.contains(&k.as_str())
                    && let Some(sid) = v.as_u64().and_then(|x| u32::try_from(x).ok())
                    && talk_map.contains_key(&sid)
                {
                    out.push(sid);
                    continue;
                }
                collect_direct_sids_fast(v, talk_map, out);
            }
        }
        Value::Null
        | Value::Bool(_)
        | Value::Int(_)
        | Value::UInt(_)
        | Value::Float(_)
        | Value::Str(_)
        | Value::TextId { .. }
        | Value::FixPoint(_) => {}
    }
}

/// Filters a scene's [`SceneItem`]s against already-emitted mission/group SIDs and option lines:
/// - In high-overlap repeat-`Act`/`DS` mode (`>= 70%` of speech/non-option `TalkSentenceID`s were
///   already emitted, OR an option-only scene whose options were all already emitted):
///   - emits ONLY novel speech/narration lines and novel option lines (suppressing option lines
///     already present in `emitted_option_lines`), AND
///   - suppresses orphaned option-only blocks when no novel speech/narration lines accompany them.
/// - Collapses consecutive duplicate option lines within any contiguous option run in the scene
///   (e.g. duplicate back-to-back `PlayOptionTalk` nodes across parallel branches).
/// - Always updates `emitted_sids`, `emitted_non_sid_lines`, and `emitted_option_lines` with all
///   items seen in the scene (callers record all `doc_hashes` beforehand for 100% coverage).
fn filter_high_overlap_scene(
    scene_items: &[SceneItem],
    emitted_sids: &mut HashSet<u32>,
    emitted_non_sid_lines: &mut HashSet<String>,
    emitted_option_lines: &mut HashSet<String>,
) -> Vec<String> {
    let mut total_speech_sids = 0usize;
    let mut overlap_speech_sids = 0usize;
    let mut has_any_speech = false;
    let mut total_options = 0usize;
    let mut overlap_options = 0usize;

    for item in scene_items {
        if item.is_option {
            total_options += 1;
            if emitted_option_lines.contains(&item.line)
                || item.sid.is_some_and(|sid| emitted_sids.contains(&sid))
            {
                overlap_options += 1;
            }
        } else {
            has_any_speech = true;
            if let Some(sid) = item.sid {
                total_speech_sids += 1;
                if emitted_sids.contains(&sid) {
                    overlap_speech_sids += 1;
                }
            }
        }
    }

    let is_high_overlap = if total_speech_sids > 0 {
        overlap_speech_sids.saturating_mul(10) >= total_speech_sids.saturating_mul(7)
    } else if !has_any_speech && total_options > 0 {
        overlap_options == total_options
    } else {
        false
    };

    let mut filtered: Vec<&SceneItem> = Vec::with_capacity(scene_items.len());
    for item in scene_items {
        if is_high_overlap {
            let is_novel = if item.is_option {
                !emitted_option_lines.contains(&item.line)
                    && item.sid.is_none_or(|sid| !emitted_sids.contains(&sid))
            } else {
                match item.sid {
                    Some(sid) => !emitted_sids.contains(&sid),
                    None => !emitted_non_sid_lines.contains(&item.line),
                }
            };
            if is_novel {
                filtered.push(item);
            }
        } else {
            filtered.push(item);
        }
    }

    // In high-overlap repeat-Act/DS dedup mode, never emit an orphaned option-only block when no
    // novel speech/narration lines accompany it.
    if is_high_overlap && !filtered.iter().any(|item| !item.is_option) {
        filtered.clear();
    }

    // Collapse duplicate option lines within any contiguous option run (e.g. duplicate
    // back-to-back PlayOptionTalk nodes across parallel branches in the same Act/DS).
    let mut out = Vec::with_capacity(filtered.len());
    let mut run_seen_options: HashSet<&str> = HashSet::new();
    for item in filtered {
        if item.is_option {
            if run_seen_options.insert(item.line.as_str()) {
                out.push(item.line.clone());
            }
        } else {
            run_seen_options.clear();
            out.push(item.line.clone());
        }
    }

    for item in scene_items {
        if let Some(sid) = item.sid {
            emitted_sids.insert(sid);
        } else if !item.is_option {
            emitted_non_sid_lines.insert(item.line.clone());
        }
        if item.is_option {
            emitted_option_lines.insert(item.line.clone());
        }
    }

    out
}

#[derive(Debug, Clone, Default)]
struct UnattachedLocationInfo {
    plane_id: u64,
    floor_id: Option<u64>,
    from_npc_dialogue_or_srg: bool,
    npc_ids: BTreeSet<u64>,
}

struct UnattachedReverseIndex {
    by_pid: HashMap<u64, UnattachedLocationInfo>,
    by_group: HashMap<u64, UnattachedLocationInfo>,
    perf_e_pids: HashSet<u64>,
    perf_e_groups: HashSet<u64>,
}

/// Parses `(PlaneID, Option<FloorID>, Option<GroupID>)` from `NPCDialogue` or `SharedRuntimeGroup`
/// paths such as:
/// - `BakedConfig/Config/Level/NPCDialogue/P10304/F10304001_G124/DialogueMain_F10304001_G124_N400001_Peace.bytes`
/// - `BakedConfig/Config/LevelOutput/SharedRuntimeGroup/Groups_P10304_F10304001/LevelGroup_P10304_F10304001_G124.bytes`
fn parse_plane_floor_group_from_path(path: &str) -> Option<(u64, Option<u64>, Option<u64>)> {
    let bytes = path.as_bytes();
    let mut plane_id: Option<u64> = None;
    let mut floor_id: Option<u64> = None;
    let mut group_id: Option<u64> = None;

    for i in 0..bytes.len() {
        let prev_ok = i == 0 || bytes[i - 1] == b'/' || bytes[i - 1] == b'_';
        if !prev_ok {
            continue;
        }
        let tag = bytes[i];
        if matches!(tag, b'P' | b'F' | b'G') {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > start
                && let Ok(num) = path[start..end].parse::<u64>()
            {
                match tag {
                    b'P' if end - start >= 4 && plane_id.is_none() => plane_id = Some(num),
                    b'F' if end - start >= 7 && floor_id.is_none() => floor_id = Some(num),
                    b'G' if group_id.is_none() => group_id = Some(num),
                    _ => {}
                }
            }
        }
    }

    let pid = plane_id.or_else(|| floor_id.map(|f| f / 1000))?;
    Some((pid, floor_id, group_id))
}

fn merge_unattached_loc(
    map: &mut HashMap<u64, UnattachedLocationInfo>,
    key: u64,
    plane_id: u64,
    floor_id: Option<u64>,
    from_npc_dialogue_or_srg: bool,
    npc_ids: Option<&[u64]>,
) {
    let entry = map.entry(key).or_insert_with(|| UnattachedLocationInfo {
        plane_id,
        floor_id,
        from_npc_dialogue_or_srg,
        npc_ids: BTreeSet::new(),
    });
    if from_npc_dialogue_or_srg && !entry.from_npc_dialogue_or_srg {
        entry.plane_id = plane_id;
        entry.floor_id = floor_id;
        entry.from_npc_dialogue_or_srg = true;
    } else if from_npc_dialogue_or_srg == entry.from_npc_dialogue_or_srg {
        // Deterministic lowest (plane_id, floor_id) tie-break
        let new_key = (plane_id, floor_id.unwrap_or(u64::MAX));
        let cur_key = (entry.plane_id, entry.floor_id.unwrap_or(u64::MAX));
        if new_key < cur_key {
            entry.plane_id = plane_id;
            entry.floor_id = floor_id;
        }
    }
    if let Some(nids) = npc_ids {
        entry.npc_ids.extend(nids.iter().copied());
    }
}

/// Reverse-indexes `Config/Level/NPCDialogue/`, `Config/LevelOutput/SharedRuntimeGroup/`,
/// and `PerformanceC/D/E` (+LD) to map unattached `PerformanceID`s and numeric groups to
/// their official `(PlaneID, FloorID)` and joinable `NPCID`s.
#[allow(clippy::too_many_lines)]
fn build_unattached_reverse_index(repo: &GameDataRepo<'_>) -> UnattachedReverseIndex {
    struct ScanPath<'a> {
        path: &'a str,
        plane_id: u64,
        floor_id: Option<u64>,
        group_id: Option<u64>,
        root_type: &'static str,
    }
    struct SrgHit {
        plane_id: u64,
        floor_id: Option<u64>,
        group_id: Option<u64>,
        pids: Vec<u64>,
        npc_ids: Vec<u64>,
    }
    struct NpcDiagHit {
        plane_id: u64,
        floor_id: Option<u64>,
        group_id: Option<u64>,
        pids: Vec<u64>,
    }

    let mut perf_e_pids: HashSet<u64> = HashSet::new();
    let mut perf_e_groups: HashSet<u64> = HashSet::new();
    let mut by_pid: HashMap<u64, UnattachedLocationInfo> = HashMap::new();
    let mut by_group: HashMap<u64, UnattachedLocationInfo> = HashMap::new();

    // 1. Collect PerformanceE (+LD) IDs and PerformanceC/D/E (+LD) explicit PlaneID/FloorID
    for stem in [
        "PerformanceC",
        "PerformanceCLD",
        "PerformanceD",
        "PerformanceDLD",
        "PerformanceE",
        "PerformanceELD",
    ] {
        let is_e = stem.starts_with("PerformanceE");
        for row in repo.rows(stem) {
            let Some(pid) = row.field("PerformanceID").and_then(Value::as_u64) else {
                continue;
            };
            let folder_gid = row
                .field("PerformancePath")
                .and_then(Value::as_str)
                .and_then(extract_mission_id_from_path)
                .or_else(|| (pid >= 100).then_some(pid / 100));
            if is_e {
                perf_e_pids.insert(pid);
                if let Some(gid) = folder_gid {
                    perf_e_groups.insert(gid);
                }
            }
            if let Some(plane_id) = row
                .field("PlaneID")
                .and_then(Value::as_u64)
                .filter(|&p| p > 0)
            {
                let floor_id = row
                    .field("FloorID")
                    .and_then(Value::as_u64)
                    .filter(|&f| f > 0);
                merge_unattached_loc(&mut by_pid, pid, plane_id, floor_id, false, None);
                if let Some(gid) = folder_gid {
                    merge_unattached_loc(&mut by_group, gid, plane_id, floor_id, false, None);
                }
            }
        }
    }

    // 2. Scan SharedRuntimeGroup in parallel for both (PlaneID, FloorID, GroupID) -> NPCIDs
    //    and any direct TriggerPerformance PerformanceIDs.
    let srg_paths: Vec<ScanPath<'_>> = repo
        .iter_paths_with_prefix("Config/LevelOutput/SharedRuntimeGroup/")
        .into_iter()
        .filter_map(|p| {
            let (plane_id, floor_id, group_id) = parse_plane_floor_group_from_path(p)?;
            let root_type = infer_config_root_type(p)?;
            Some(ScanPath {
                path: p,
                plane_id,
                floor_id,
                group_id,
                root_type,
            })
        })
        .collect();

    let decoder = repo.decoder();
    let srg_hits: Vec<SrgHit> = srg_paths
        .par_iter()
        .filter_map(|sp| {
            let raw = repo.archive().get_by_path(sp.path).ok()??;
            let val = decoder.decode_config_root(raw, sp.root_type).ok()?;
            let mut pids = Vec::new();
            collect_referenced_performance_ids(&val, &mut pids);
            let mut npc_ids = Vec::new();
            if let Some(npcs) = val.field("NPCList").and_then(Value::as_list) {
                for npc in npcs {
                    if let Some(nid) = npc.field("NPCID").and_then(Value::as_u64)
                        && nid > 0
                    {
                        npc_ids.push(nid);
                    }
                }
            }
            (!pids.is_empty() || !npc_ids.is_empty()).then_some(SrgHit {
                plane_id: sp.plane_id,
                floor_id: sp.floor_id,
                group_id: sp.group_id,
                pids,
                npc_ids,
            })
        })
        .collect();

    let mut srg_npcs_by_pfg: HashMap<(u64, u64, u64), Vec<u64>> = HashMap::new();
    for hit in srg_hits {
        if let (Some(fid), Some(gid)) = (hit.floor_id, hit.group_id)
            && !hit.npc_ids.is_empty()
        {
            srg_npcs_by_pfg
                .entry((hit.plane_id, fid, gid))
                .or_default()
                .extend(hit.npc_ids.iter().copied());
        }
        let npc_slice = (!hit.npc_ids.is_empty()).then_some(hit.npc_ids.as_slice());
        for pid in hit.pids {
            merge_unattached_loc(
                &mut by_pid,
                pid,
                hit.plane_id,
                hit.floor_id,
                true,
                npc_slice,
            );
            if pid >= 100 {
                merge_unattached_loc(
                    &mut by_group,
                    pid / 100,
                    hit.plane_id,
                    hit.floor_id,
                    true,
                    npc_slice,
                );
            }
        }
    }

    // 3. Scan Config/Level/NPCDialogue/ in parallel for TriggerPerformance / AddMenuItem PerformanceIDs
    let npc_diag_paths: Vec<ScanPath<'_>> = repo
        .iter_paths_with_prefix("Config/Level/NPCDialogue/")
        .into_iter()
        .filter_map(|p| {
            let (plane_id, floor_id, group_id) = parse_plane_floor_group_from_path(p)?;
            let root_type = infer_config_root_type(p)?;
            Some(ScanPath {
                path: p,
                plane_id,
                floor_id,
                group_id,
                root_type,
            })
        })
        .collect();

    let npc_diag_hits: Vec<NpcDiagHit> = npc_diag_paths
        .par_iter()
        .filter_map(|sp| {
            let raw = repo.archive().get_by_path(sp.path).ok()??;
            let val = decoder.decode_config_root(raw, sp.root_type).ok()?;
            let mut pids = Vec::new();
            collect_referenced_performance_ids(&val, &mut pids);
            (!pids.is_empty()).then_some(NpcDiagHit {
                plane_id: sp.plane_id,
                floor_id: sp.floor_id,
                group_id: sp.group_id,
                pids,
            })
        })
        .collect();

    for hit in npc_diag_hits {
        let npc_slice = hit
            .floor_id
            .zip(hit.group_id)
            .and_then(|(fid, gid)| srg_npcs_by_pfg.get(&(hit.plane_id, fid, gid)))
            .map(Vec::as_slice);
        for pid in hit.pids {
            merge_unattached_loc(
                &mut by_pid,
                pid,
                hit.plane_id,
                hit.floor_id,
                true,
                npc_slice,
            );
            if pid >= 100 {
                merge_unattached_loc(
                    &mut by_group,
                    pid / 100,
                    hit.plane_id,
                    hit.floor_id,
                    true,
                    npc_slice,
                );
            }
        }
    }

    UnattachedReverseIndex {
        by_pid,
        by_group,
        perf_e_pids,
        perf_e_groups,
    }
}

/// Collects the localized Trailblazer speaker names dynamically from `AvatarConfig` (`8001..=8008`)
/// plus `{NICKNAME}` so Trailblazer is never chosen as the NPC title of a world NPC dialogue.
fn collect_trailblazer_speaker_names(ctx: &LangContext<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    names.insert("{NICKNAME}".to_owned());
    for row in ctx.repo().rows_with_ld("AvatarConfig") {
        if let Some(aid) = row.field("AvatarID").and_then(Value::as_u64)
            && (8_001..=8_008).contains(&aid)
            && let Some(n) = ctx.resolve_field_untracked(row, "AvatarName")
        {
            let trimmed = n.trim();
            if !trimmed.is_empty() {
                names.insert(trimmed.to_owned());
            }
        }
    }
    names
}

/// Resolves an official NPC title from dialogue speakers (preferring a single unambiguous
/// non-Trailblazer speaker, then a unique `NPCData.DefaultNPCName` from `SharedRuntimeGroup`,
/// then a clearly dominant >=70% primary NPC speaker for world NPC dialogues). Never invents
/// a fallback title.
#[allow(clippy::too_many_arguments)]
fn resolve_official_npc_title(
    ctx: &LangContext<'_>,
    speaker_counts: &BTreeMap<String, usize>,
    trailblazer_names: &HashSet<String>,
    npc_ids: &BTreeSet<u64>,
    npc_data_by_id: &HashMap<u64, &Value>,
    allow_dominant_speaker: bool,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> String {
    let non_tb: Vec<(&str, usize)> = speaker_counts
        .iter()
        .filter(|(spk, _)| !spk.is_empty() && !trailblazer_names.contains(spk.as_str()))
        .map(|(spk, &cnt)| (spk.as_str(), cnt))
        .collect();

    if non_tb.len() == 1 {
        return non_tb[0].0.to_owned();
    }

    if !npc_ids.is_empty() {
        let mut npc_names: BTreeSet<String> = BTreeSet::new();
        for &nid in npc_ids {
            if let Some(&nrow) = npc_data_by_id.get(&nid)
                && let Some(n) = ctx.resolve_field(nrow, "DefaultNPCName", doc_hashes)
            {
                let trimmed = n.trim();
                if !trimmed.is_empty() {
                    for p in ctx.repo().baked_paths_with_ld("NPCData") {
                        source_files.insert(p.to_owned());
                    }
                    npc_names.insert(trimmed.to_owned());
                }
            }
        }
        if npc_names.len() == 1
            && let Some(only) = npc_names.into_iter().next()
        {
            return only;
        }
    }

    if allow_dominant_speaker && non_tb.len() > 1 {
        let total: usize = non_tb.iter().map(|(_, c)| *c).sum();
        let mut ranked = non_tb;
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let (top_name, top_cnt) = ranked[0];
        let second_cnt = ranked[1].1;
        if total > 0
            && top_cnt.saturating_mul(10) >= total.saturating_mul(7)
            && top_cnt >= second_cnt.saturating_mul(2)
        {
            return top_name.to_owned();
        }
    }

    String::new()
}

/// Resolves an official in-game `PlaneName` for `plane_id`:
/// 1. `MazePlane.PlaneName` from `TextMap`,
/// 2. Official `TextMap` key `PlaneName_{plane_id}` (for Raid/event planes like `43103` where
///    `MazePlane.PlaneName` holds a stale hash while `PlaneName_43103` exists in `TextMap`),
/// 3. `MazeFloor.FloorName` for `floor_id` / `StartFloorID` if still empty.
///
/// Never invents a name: returns `""` when no official `TextMap` entry exists.
fn resolve_plane_name(
    ctx: &LangContext<'_>,
    plane_id: u64,
    plane_row: Option<&Value>,
    floor_id: Option<u64>,
    floors_by_id: &HashMap<u64, &Value>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> String {
    if let Some(prow) = plane_row {
        let direct = ctx.resolve_title_field(prow, "PlaneName", doc_hashes);
        if !direct.is_empty() {
            return direct;
        }
    }

    let key_hash = text_hash64(&format!("PlaneName_{plane_id}"));
    if let Some(by_key) = ctx
        .resolve_hash(key_hash, doc_hashes)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        return by_key;
    }

    let target_floor = floor_id.or_else(|| {
        plane_row
            .and_then(|r| r.field("StartFloorID"))
            .and_then(Value::as_u64)
            .filter(|&f| f > 0)
    });
    if let Some(fid) = target_floor
        && let Some(&frow) = floors_by_id.get(&fid)
    {
        let fname = ctx.resolve_title_field(frow, "FloorName", doc_hashes);
        if !fname.is_empty() {
            for p in ctx.repo().baked_paths_with_ld("MazeFloor") {
                source_files.insert(p.to_owned());
            }
            return fname;
        }
    }

    String::new()
}

/// Splits standalone story graphs cleanly by folder / performance group, routing world NPC
/// `PerformanceE` dialogues to `conversations/npcs/{group_id}.txt` and keeping remaining
/// standalone story scenes under `stories/unattached/{group_id}.txt` with official world/plane
/// and speaker metadata.
#[allow(clippy::too_many_lines)]
fn build_unattached_scene_group_docs(
    ctx: &LangContext<'_>,
    talk_map: &HashMap<u32, (u64, u64)>,
    worlds_by_id: &BTreeMap<u64, &Value>,
    standalone_graphs: &[ExtractedStoryGraph],
    unjoined_perf_summaries: &[PerfSummaryEntry],
    emitted_sids: &mut HashSet<u32>,
) -> (Vec<Document>, HashSet<usize>) {
    let repo = ctx.repo();
    let reverse_idx = build_unattached_reverse_index(repo);
    let trailblazer_names = collect_trailblazer_speaker_names(ctx);

    let mut planes_by_id: HashMap<u64, &Value> = HashMap::new();
    for row in repo.rows_with_ld("MazePlane") {
        if let Some(pid) = row.field("PlaneID").and_then(Value::as_u64) {
            planes_by_id.insert(pid, row);
        }
    }
    let mut floors_by_id: HashMap<u64, &Value> = HashMap::new();
    for row in repo.rows_with_ld("MazeFloor") {
        if let Some(fid) = row.field("FloorID").and_then(Value::as_u64) {
            floors_by_id.insert(fid, row);
        }
    }
    let mut npc_data_by_id: HashMap<u64, &Value> = HashMap::new();
    for row in repo.rows_with_ld("NPCData") {
        if let Some(nid) = row.field("ID").and_then(Value::as_u64) {
            npc_data_by_id.insert(nid, row);
        }
    }

    // Group standalone graphs by deterministic group_id
    let mut graphs_by_group: BTreeMap<String, Vec<&ExtractedStoryGraph>> = BTreeMap::new();
    for g in standalone_graphs {
        let gid = standalone_graph_group_id(g);
        graphs_by_group.entry(gid).or_default().push(g);
    }

    // Index unjoined performance summaries by both performance_id and (pid / 100) group string
    let mut perf_by_pid: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut perf_by_group: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, entry) in unjoined_perf_summaries.iter().enumerate() {
        perf_by_pid.entry(entry.perf_id).or_default().push(idx);
        if entry.perf_id >= 100 {
            perf_by_group
                .entry((entry.perf_id / 100).to_string())
                .or_default()
                .push(idx);
        }
    }

    let mut consumed_perf_idxs: HashSet<usize> = HashSet::new();
    let mut docs: Vec<Document> = Vec::with_capacity(graphs_by_group.len());

    for (group_id, graphs) in graphs_by_group {
        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        let mut speakers: BTreeSet<String> = BTreeSet::new();
        let mut speaker_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut cast_names: BTreeSet<String> = BTreeSet::new();
        let mut perf_ids: BTreeSet<u64> = BTreeSet::new();
        let mut talk_cnt = 0usize;
        let mut choice_cnt = 0usize;
        let mut used_talk_table = false;
        let mut group_blocks: Vec<String> = Vec::new();
        let mut seen_scene_sigs: HashSet<Vec<String>> = HashSet::new();
        let mut group_emitted_sids: HashSet<u32> = HashSet::new();
        let mut group_emitted_non_sid_lines: HashSet<String> = HashSet::new();
        let mut group_emitted_option_lines: HashSet<String> = HashSet::new();
        let mut local_consumed_perf: Vec<usize> = Vec::new();

        for g in graphs {
            if let Some(pid) = g.performance_id {
                perf_ids.insert(pid);
            }

            let mut scene_items: Vec<SceneItem> = Vec::new();
            let mut local_seen_sids: HashSet<u32> = HashSet::new();
            let mut local_seen_hashes: HashSet<u64> = HashSet::new();

            for ev in &g.events {
                match ev {
                    StoryGraphEvent::Talk(sids) => {
                        for &sid in sids {
                            if local_seen_sids.insert(sid)
                                && let Some(line) = render_talk_line(
                                    ctx,
                                    talk_map,
                                    sid,
                                    None,
                                    &mut doc_hashes,
                                    &mut speakers,
                                )
                            {
                                if let Some((spk, _)) = line.split_once(": ") {
                                    *speaker_counts.entry(spk.to_owned()).or_insert(0) += 1;
                                }
                                scene_items.push(SceneItem::speech(Some(sid), line));
                                used_talk_table = true;
                                talk_cnt += 1;
                            }
                        }
                    }
                    StoryGraphEvent::OptionGroup(opts) => {
                        for opt in opts {
                            let mut otxt = String::new();
                            let mut opt_sid = None;
                            if let Some(osid) = opt.sentence_id
                                && let Some(&(_, tx_h64)) = talk_map.get(&osid)
                                && let Some(s) = ctx.resolve_hash(tx_h64, &mut doc_hashes)
                            {
                                let trimmed = s.trim();
                                if !trimmed.is_empty() {
                                    trimmed.clone_into(&mut otxt);
                                    opt_sid = Some(osid);
                                    used_talk_table = true;
                                }
                            }
                            if otxt.is_empty()
                                && let Some(h64) = opt.text_hash64
                                && let Some(s) = ctx.resolve_hash(h64, &mut doc_hashes)
                            {
                                s.trim().clone_into(&mut otxt);
                            }
                            if !otxt.is_empty() {
                                scene_items.push(SceneItem::option(opt_sid, format!("- {otxt}")));
                                choice_cnt += 1;
                            }
                        }
                    }
                    StoryGraphEvent::PlayableRef(playable_path) => {
                        if let Some(playables) = repo.playables()
                            && let Some(tl) = playables.get(playable_path)
                        {
                            let start_len = scene_items.len();
                            let _ = emit_playable_timeline_events(
                                ctx,
                                talk_map,
                                tl,
                                &mut doc_hashes,
                                &mut speakers,
                                &mut local_seen_sids,
                                &mut scene_items,
                                &mut talk_cnt,
                                &mut used_talk_table,
                            );
                            for item in &scene_items[start_len..] {
                                if let Some((spk, _)) = item.line.split_once(": ") {
                                    *speaker_counts.entry(spk.to_owned()).or_insert(0) += 1;
                                }
                            }
                        }
                    }
                    StoryGraphEvent::TextHash(h64) => {
                        if local_seen_hashes.insert(*h64)
                            && let Some(s) = ctx.resolve_hash(*h64, &mut doc_hashes)
                        {
                            let trimmed = s.trim();
                            if !trimmed.is_empty() {
                                scene_items.push(SceneItem::speech(None, trimmed.to_owned()));
                            }
                        }
                    }
                }
            }

            let scene_lines = filter_high_overlap_scene(
                &scene_items,
                &mut group_emitted_sids,
                &mut group_emitted_non_sid_lines,
                &mut group_emitted_option_lines,
            );

            // Attach matching per-PerformanceID summaries directly before this scene
            let mut summary_lines = Vec::new();
            if let Some(pid) = g.performance_id
                && let Some(idxs) = perf_by_pid.get(&pid)
            {
                let mut seen_sum: HashSet<String> = HashSet::new();
                for &pidx in idxs {
                    if consumed_perf_idxs.contains(&pidx) || local_consumed_perf.contains(&pidx) {
                        continue;
                    }
                    local_consumed_perf.push(pidx);
                    if let Some(line) = render_perf_summary(
                        ctx,
                        &unjoined_perf_summaries[pidx],
                        &mut doc_hashes,
                        &mut source_files,
                        &mut cast_names,
                    ) && seen_sum.insert(line.clone())
                    {
                        summary_lines.push(line);
                    }
                }
            }

            let has_new_dialogue =
                !scene_lines.is_empty() && seen_scene_sigs.insert(scene_lines.clone());
            if has_new_dialogue || !summary_lines.is_empty() {
                source_files.insert(g.baked_path.clone());
                if !summary_lines.is_empty() {
                    group_blocks.push(summary_lines.join("\n"));
                }
                if has_new_dialogue {
                    group_blocks.push(scene_lines.join("\n"));
                }
            }
        }

        // Attach any remaining unjoined summaries whose (pid / 100) matches this group_id
        if let Some(idxs) = perf_by_group.get(&group_id) {
            let mut extra_summaries = Vec::new();
            let mut seen_sum: HashSet<String> = HashSet::new();
            for &pidx in idxs {
                if consumed_perf_idxs.contains(&pidx) || local_consumed_perf.contains(&pidx) {
                    continue;
                }
                local_consumed_perf.push(pidx);
                perf_ids.insert(unjoined_perf_summaries[pidx].perf_id);
                if let Some(line) = render_perf_summary(
                    ctx,
                    &unjoined_perf_summaries[pidx],
                    &mut doc_hashes,
                    &mut source_files,
                    &mut cast_names,
                ) && seen_sum.insert(line.clone())
                {
                    extra_summaries.push(line);
                }
            }
            if !extra_summaries.is_empty() {
                group_blocks.insert(0, extra_summaries.join("\n"));
            }
        }

        if group_blocks.is_empty() || doc_hashes.is_empty() {
            continue;
        }
        let body = group_blocks.join("\n\n");
        if body.trim().is_empty() {
            continue;
        }

        emitted_sids.extend(group_emitted_sids);
        consumed_perf_idxs.extend(local_consumed_perf);
        if used_talk_table && let Some(p) = repo.baked_path("TalkSentenceConfig") {
            source_files.insert(p.to_owned());
        }

        // Resolve location metadata from reverse index (NPCDialogue / SharedRuntimeGroup / PerformanceC/D/E)
        let numeric_gid = group_id.parse::<u64>().ok();
        let mut resolved_loc: Option<UnattachedLocationInfo> = None;
        if let Some(ngid) = numeric_gid
            && let Some(loc) = reverse_idx.by_group.get(&ngid)
        {
            resolved_loc = Some(loc.clone());
        }
        for &pid in &perf_ids {
            if let Some(loc) = reverse_idx.by_pid.get(&pid) {
                match &mut resolved_loc {
                    Some(cur) => {
                        if loc.from_npc_dialogue_or_srg && !cur.from_npc_dialogue_or_srg {
                            *cur = loc.clone();
                        } else {
                            cur.npc_ids.extend(loc.npc_ids.iter().copied());
                        }
                    }
                    None => resolved_loc = Some(loc.clone()),
                }
            }
        }

        let is_perf_e = numeric_gid.is_some_and(|ng| reverse_idx.perf_e_groups.contains(&ng))
            || perf_ids
                .iter()
                .any(|pid| reverse_idx.perf_e_pids.contains(pid));

        let mut world_id: Option<u64> = None;
        let mut world_name = String::new();
        let mut plane_id: Option<u64> = None;
        let mut plane_name = String::new();
        let mut floor_id: Option<u64> = None;
        let mut npc_ids: BTreeSet<u64> = BTreeSet::new();
        let mut from_npc_dialogue_or_srg = false;

        if let Some(loc) = resolved_loc {
            plane_id = Some(loc.plane_id);
            floor_id = loc.floor_id;
            from_npc_dialogue_or_srg = loc.from_npc_dialogue_or_srg;
            npc_ids = loc.npc_ids;

            if let Some(&prow) = planes_by_id.get(&loc.plane_id) {
                for p in repo.baked_paths_with_ld("MazePlane") {
                    source_files.insert(p.to_owned());
                }
                plane_name = resolve_plane_name(
                    ctx,
                    loc.plane_id,
                    Some(prow),
                    loc.floor_id,
                    &floors_by_id,
                    &mut doc_hashes,
                    &mut source_files,
                );
                if let Some(wid) = prow
                    .field("WorldID")
                    .and_then(Value::as_u64)
                    .filter(|&w| w > 0)
                {
                    world_id = Some(wid);
                    if let Some(&wrow) = worlds_by_id.get(&wid) {
                        if let Some(p) = repo.baked_path("WorldDataConfig") {
                            source_files.insert(p.to_owned());
                        }
                        world_name = ctx.resolve_title_field(wrow, "WorldName", &mut doc_hashes);
                    }
                }
            } else {
                plane_name = resolve_plane_name(
                    ctx,
                    loc.plane_id,
                    None,
                    loc.floor_id,
                    &floors_by_id,
                    &mut doc_hashes,
                    &mut source_files,
                );
            }
        }

        let route_to_conversations_npcs = numeric_gid.is_some()
            && plane_id.is_some()
            && !world_name.is_empty()
            && (from_npc_dialogue_or_srg || (is_perf_e && group_id.starts_with("50")));

        let title = resolve_official_npc_title(
            ctx,
            &speaker_counts,
            &trailblazer_names,
            &npc_ids,
            &npc_data_by_id,
            route_to_conversations_npcs,
            &mut doc_hashes,
            &mut source_files,
        );

        let mut details = serde_json::Map::new();
        if !route_to_conversations_npcs {
            details.insert("mission_type".to_owned(), json!("unattached"));
        }
        details.insert("group_id".to_owned(), json!(group_id));
        if let Some(wid) = world_id {
            details.insert("world_id".to_owned(), json!(wid));
            details.insert("world_name".to_owned(), json!(world_name));
        }
        if let Some(pid) = plane_id {
            details.insert("plane_id".to_owned(), json!(pid));
            details.insert("plane_name".to_owned(), json!(plane_name));
        }
        if let Some(fid) = floor_id {
            details.insert("floor_id".to_owned(), json!(fid));
        }
        if !npc_ids.is_empty() {
            details.insert(
                "npc_ids".to_owned(),
                json!(npc_ids.into_iter().collect::<Vec<_>>()),
            );
        }
        details.insert(
            "performance_ids".to_owned(),
            json!(perf_ids.into_iter().collect::<Vec<_>>()),
        );
        details.insert(
            "dialogue_mode".to_owned(),
            json!(if repo.playables().is_some() {
                "play_timeline_asb"
            } else {
                "task_graph"
            }),
        );
        details.insert(
            "speakers".to_owned(),
            json!(speakers.into_iter().collect::<Vec<_>>()),
        );
        if !cast_names.is_empty() {
            details.insert(
                "cast".to_owned(),
                json!(cast_names.into_iter().collect::<Vec<_>>()),
            );
        }
        details.insert("talk_sentence_count".to_owned(), json!(talk_cnt));
        details.insert("choice_count".to_owned(), json!(choice_cnt));

        if route_to_conversations_npcs {
            docs.push(
                Document::new(
                    format!("conversations/npcs/{group_id}"),
                    Category::Conversations,
                    "npcs",
                    title,
                    body,
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({
                    "group_id": group_id,
                    "plane_id": plane_id,
                    "floor_id": floor_id,
                }))
                .with_details(serde_json::Value::Object(details)),
            );
        } else {
            docs.push(
                Document::new(
                    format!("stories/unattached/{group_id}"),
                    Category::Stories,
                    "unattached",
                    title,
                    body,
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "group_id": group_id }))
                .with_details(serde_json::Value::Object(details)),
            );
        }
    }

    (docs, consumed_perf_idxs)
}

fn build_unattached_dialogue_docs(
    ctx: &LangContext<'_>,
    talk_map: &HashMap<u32, (u64, u64)>,
    emitted_sids: &HashSet<u32>,
    non_story_owned_sids: &HashSet<u32>,
) -> Vec<Document> {
    let mut by_block: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &sid in talk_map.keys() {
        if emitted_sids.contains(&sid) || non_story_owned_sids.contains(&sid) {
            continue;
        }
        by_block.entry(sid / 10_000).or_default().push(sid);
    }

    let talk_src = ctx.repo().baked_path("TalkSentenceConfig");
    let mut docs = Vec::with_capacity(by_block.len());

    for (prefix, mut sids) in by_block {
        sids.sort_unstable();
        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut speakers: BTreeSet<String> = BTreeSet::new();
        let mut lines: Vec<String> = Vec::with_capacity(sids.len());
        let mut talk_cnt = 0usize;

        for sid in sids {
            if let Some(line) =
                render_talk_line(ctx, talk_map, sid, None, &mut doc_hashes, &mut speakers)
            {
                lines.push(line);
                talk_cnt += 1;
            }
        }

        if lines.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let body = lines.join("\n");
        let mut doc = Document::new(
            format!("stories/unattached/dialogue_{prefix}"),
            Category::Stories,
            "unattached",
            "",
            body,
        )
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "sid_prefix": prefix }))
        .with_details(json!({
            "mission_type": "unattached",
            "sid_prefix": prefix,
            "dialogue_mode": "unattached_block",
            "speakers": speakers.into_iter().collect::<Vec<_>>(),
            "talk_sentence_count": talk_cnt,
            "choice_count": 0,
        }));
        if let Some(src) = talk_src {
            doc.add_source_file(src);
        }
        docs.push(doc);
    }

    docs
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn build_recaps_doc(
    ctx: &LangContext<'_>,
    unjoined_perf_summaries: &[&PerfSummaryEntry],
    skip_actors_by_pid: &HashMap<u64, Vec<String>>,
    joined_actor_pids: &HashSet<u64>,
    chapters_by_id: &BTreeMap<u64, &Value>,
    used_chapter_ids: &HashSet<u64>,
    conclusions_by_mm: &BTreeMap<u64, &Value>,
    used_conclusion_mms: &HashSet<u64>,
    endmost_entries: &[EndmostEntry],
    unjoined_endmost: &[usize],
    mission_type_rows: &BTreeMap<i64, &Value>,
    used_mission_types: &HashSet<i64>,
) -> Option<Document> {
    let repo = ctx.repo();
    let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
    let mut source_files: BTreeSet<String> = BTreeSet::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut cast_names: BTreeSet<String> = BTreeSet::new();

    // 1. MainStoryActView
    let mut act_rows: Vec<&Value> = repo.rows("MainStoryActView").iter().collect();
    act_rows.sort_by_key(|r| {
        (
            r.field("SortID").and_then(Value::as_u64).unwrap_or(0),
            r.field("ID").and_then(Value::as_u64).unwrap_or(0),
        )
    });
    if !act_rows.is_empty() {
        let mut lines = Vec::new();
        for row in act_rows {
            let name = ctx
                .resolve_field(row, "Name", &mut doc_hashes)
                .unwrap_or_default()
                .trim()
                .to_owned();
            let cchap = ctx
                .resolve_field(row, "ChronicleChapterName", &mut doc_hashes)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if !name.is_empty() && !cchap.is_empty() && name != cchap {
                lines.push(format!("{name} — {cchap}"));
            } else if !name.is_empty() {
                lines.push(name);
            } else if !cchap.is_empty() {
                lines.push(cchap);
            }
        }
        if !lines.is_empty() {
            if let Some(p) = repo.baked_path("MainStoryActView") {
                source_files.insert(p.to_owned());
            }
            blocks.push(lines.join("\n"));
        }
    }

    // 2. StroyLineUIData (POV titles)
    let mut sl_rows: Vec<&Value> = repo.rows("StroyLineUIData").iter().collect();
    sl_rows.sort_by_key(|r| r.field("StoryLineID").and_then(Value::as_u64).unwrap_or(0));
    if !sl_rows.is_empty() {
        let mut lines = Vec::new();
        for row in sl_rows {
            if let Some(name) = ctx
                .resolve_field(row, "Name", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                lines.push(name);
            }
        }
        if !lines.is_empty() {
            if let Some(p) = repo.baked_path("StroyLineUIData") {
                source_files.insert(p.to_owned());
            }
            blocks.push(lines.join("\n"));
        }
    }

    // 3. PerformanceCategoryData
    let mut pcat_rows: Vec<&Value> = repo.rows("PerformanceCategoryData").iter().collect();
    pcat_rows.sort_by_key(|r| r.field("CategoryID").and_then(Value::as_u64).unwrap_or(0));
    if !pcat_rows.is_empty() {
        let mut lines = Vec::new();
        for row in pcat_rows {
            if let Some(name) = ctx
                .resolve_field(row, "Category", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                lines.push(name);
            }
        }
        if !lines.is_empty() {
            if let Some(p) = repo.baked_path("PerformanceCategoryData") {
                source_files.insert(p.to_owned());
            }
            blocks.push(lines.join("\n"));
        }
    }

    // 4. Truly unjoined PerformanceSkipOverride / PerformanceReplayOverride / PerformanceRecallData
    if !unjoined_perf_summaries.is_empty() {
        let mut seen: HashSet<String> = HashSet::new();
        let mut lines = Vec::new();
        for entry in unjoined_perf_summaries {
            if let Some(txt) = render_perf_summary(
                ctx,
                entry,
                &mut doc_hashes,
                &mut source_files,
                &mut cast_names,
            ) && seen.insert(txt.clone())
            {
                lines.push(txt);
            }
        }
        if !lines.is_empty() {
            blocks.push(lines.join("\n"));
        }
    }

    // 5. Unjoined chapters, conclusions, EndmostChronicle, MainMissionType, MissionStoryEvent, MissionGotoConfig
    let mut meta_lines: Vec<String> = Vec::new();
    for (&cid, &row) in chapters_by_id {
        if used_chapter_ids.contains(&cid) {
            continue;
        }
        let cname = ctx
            .resolve_field(row, "ChapterName", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let stage = ctx
            .resolve_field(row, "StageName", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let seq = ctx
            .resolve_field(row, "ChapterSequence", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let desc = ctx
            .resolve_field(row, "ChapterDesc", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let parts: Vec<&str> = [cname.as_str(), stage.as_str(), seq.as_str(), desc.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        if !parts.is_empty() {
            for p in repo.baked_paths_with_ld("MissionChapterConfig") {
                source_files.insert(p.to_owned());
            }
            meta_lines.push(parts.join(" — "));
        }
    }
    for (&mid, &row) in conclusions_by_mm {
        if used_conclusion_mms.contains(&mid) {
            continue;
        }
        if let Some(txt) = ctx
            .resolve_field(row, "MissionConclusion", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            if let Some(p) = repo.baked_path("ChronicleConclusion") {
                source_files.insert(p.to_owned());
            }
            meta_lines.push(txt);
        }
    }
    for &eidx in unjoined_endmost {
        let entry = &endmost_entries[eidx];
        let et = entry
            .title_hash
            .and_then(|h| ctx.resolve_hash(h, &mut doc_hashes))
            .unwrap_or_default()
            .trim()
            .to_owned();
        let es = entry
            .summary_hash
            .and_then(|h| ctx.resolve_hash(h, &mut doc_hashes))
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !et.is_empty() || !es.is_empty() {
            if let Some(p) = repo.baked_path("EndmostChronicle") {
                source_files.insert(p.to_owned());
            }
            if !et.is_empty() && !es.is_empty() {
                meta_lines.push(format!("{et}\n{es}"));
            } else if !et.is_empty() {
                meta_lines.push(et);
            } else {
                meta_lines.push(es);
            }
        }
    }
    for (&tid, &row) in mission_type_rows {
        if used_mission_types.contains(&tid) {
            continue;
        }
        if let Some(name) = ctx
            .resolve_field(row, "TypeName", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            if let Some(p) = repo.baked_path("MainMissionType") {
                source_files.insert(p.to_owned());
            }
            meta_lines.push(name);
        }
    }
    for row in repo.rows("MissionStoryEvent") {
        let en = ctx
            .resolve_field(row, "EventName", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let ed = ctx
            .resolve_field(row, "EventDesc", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !en.is_empty() && !ed.is_empty() {
            if let Some(p) = repo.baked_path("MissionStoryEvent") {
                source_files.insert(p.to_owned());
            }
            meta_lines.push(format!("{en} — {ed}"));
        } else if !en.is_empty() {
            if let Some(p) = repo.baked_path("MissionStoryEvent") {
                source_files.insert(p.to_owned());
            }
            meta_lines.push(en);
        } else if !ed.is_empty() {
            if let Some(p) = repo.baked_path("MissionStoryEvent") {
                source_files.insert(p.to_owned());
            }
            meta_lines.push(ed);
        }
    }
    for row in repo.rows("MissionGotoConfig") {
        if let Some(desc) = ctx
            .resolve_field(row, "Desc", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            if let Some(p) = repo.baked_path("MissionGotoConfig") {
                source_files.insert(p.to_owned());
            }
            meta_lines.push(desc);
        }
    }
    if !meta_lines.is_empty() {
        blocks.push(meta_lines.join("\n"));
    }

    // 6. Track PerformanceSkipCharacter & truly unjoined PerformanceSkipFlagC/D/E actor names
    //    strictly in metadata (`details.cast`) + `doc_hashes` rather than dumping a raw
    //    character-name-only list into `stories/recaps.txt`.
    for row in repo.rows("PerformanceSkipCharacter") {
        if let Some(key) = row.field("TalkSentenceName").and_then(Value::as_str)
            && let Some(name) = ctx
                .resolve_key(key, &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        {
            if let Some(p) = repo.baked_path("PerformanceSkipCharacter") {
                source_files.insert(p.to_owned());
            }
            cast_names.insert(name);
        }
    }
    for (&pid, keys) in skip_actors_by_pid {
        if joined_actor_pids.contains(&pid) {
            continue;
        }
        for key in keys {
            if let Some(name) = ctx
                .resolve_key(key, &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                for flag_tbl in [
                    "PerformanceSkipFlagC",
                    "PerformanceSkipFlagD",
                    "PerformanceSkipFlagE",
                ] {
                    if let Some(p) = repo.baked_path(flag_tbl) {
                        source_files.insert(p.to_owned());
                    }
                }
                cast_names.insert(name);
            }
        }
    }

    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let mut details = serde_json::Map::new();
    details.insert("mission_type".to_owned(), json!("recaps"));
    details.insert("chapter_id".to_owned(), json!(null));
    details.insert("chapter_name".to_owned(), json!(""));
    details.insert("sub_mission_ids".to_owned(), json!([]));
    details.insert("performance_ids".to_owned(), json!([]));
    details.insert("dialogue_mode".to_owned(), json!("recaps"));
    details.insert("speakers".to_owned(), json!([]));
    if !cast_names.is_empty() {
        details.insert(
            "cast".to_owned(),
            json!(cast_names.into_iter().collect::<Vec<_>>()),
        );
    }
    details.insert("talk_sentence_count".to_owned(), json!(0));
    details.insert("choice_count".to_owned(), json!(0));

    Some(
        Document::new(
            "stories/recaps",
            Category::Stories,
            "recaps",
            "",
            blocks.join("\n\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "subsystem": "recaps" }))
        .with_details(serde_json::Value::Object(details)),
    )
}

fn render_collapsed_objectives(
    ctx: &LangContext<'_>,
    sub_ids: &[u64],
    sub_by_id: &BTreeMap<u64, &Value>,
    doc_hashes: &mut BTreeSet<u64>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen_targets: HashSet<String> = HashSet::new();
    let mut seen_descs: HashSet<String> = HashSet::new();
    let mut seen_lines: HashSet<String> = HashSet::new();

    for &sm_id in sub_ids {
        let Some(&sm) = sub_by_id.get(&sm_id) else {
            continue;
        };
        let tgt = ctx
            .resolve_field(sm, "TargetText", doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let dsc = ctx
            .resolve_field(sm, "DescrptionText", doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if tgt.is_empty() && dsc.is_empty() {
            continue;
        }
        let new_tgt = !tgt.is_empty() && seen_targets.insert(tgt.clone());
        let new_dsc = !dsc.is_empty() && dsc != tgt && seen_descs.insert(dsc.clone());
        let line = match (new_tgt, new_dsc) {
            (true, true) => format!("{tgt} — {dsc}"),
            (true, false) => tgt,
            (false, true) => dsc,
            (false, false) => continue,
        };
        if seen_lines.insert(line.clone()) {
            out.push(line);
        }
    }
    out
}

fn build_talk_sentence_index(repo: &GameDataRepo<'_>) -> HashMap<u32, (u64, u64)> {
    let rows = repo.rows("TalkSentenceConfig");
    let mut map = HashMap::with_capacity(rows.len());
    for row in rows {
        let Some(sid) = row
            .field("TalkSentenceID")
            .and_then(Value::as_u64)
            .filter(|&id| id != 0)
            .and_then(|id| u32::try_from(id).ok())
        else {
            continue;
        };
        let sp = row
            .field("TextmapTalkSentenceName")
            .and_then(value_to_text_hash64)
            .unwrap_or(0);
        let tx = row
            .field("TalkSentenceText")
            .and_then(value_to_text_hash64)
            .unwrap_or(0);
        map.insert(sid, (sp, tx));
    }
    map
}

fn render_talk_line(
    ctx: &LangContext<'_>,
    talk_map: &HashMap<u32, (u64, u64)>,
    sid: u32,
    speaker_override: Option<&str>,
    doc_hashes: &mut BTreeSet<u64>,
    speakers: &mut BTreeSet<String>,
) -> Option<String> {
    let &(sp_h64, tx_h64) = talk_map.get(&sid)?;
    let mut sp = if sp_h64 != 0 {
        ctx.resolve_hash(sp_h64, doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        String::new()
    };
    if sp.is_empty()
        && let Some(ov) = speaker_override
        && !ov.trim().is_empty()
        && let Some(resolved) = ctx.resolve_key(ov, doc_hashes)
    {
        resolved.trim().clone_into(&mut sp);
    }
    let tx = if tx_h64 != 0 {
        ctx.resolve_hash(tx_h64, doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        String::new()
    };
    if tx.is_empty() {
        return None;
    }
    if sp.is_empty() {
        Some(tx)
    } else {
        speakers.insert(sp.clone());
        Some(format!("{sp}: {tx}"))
    }
}

fn dynamic_float_to_u32(val: &Value) -> Option<u32> {
    let raw = match val {
        Value::FixPoint(fp) => *fp,
        Value::Int(i) => return u32::try_from(*i).ok(),
        Value::UInt(u) => return u32::try_from(*u).ok(),
        Value::Obj(_) => val
            .field("fixed")
            .or_else(|| val.field("Value"))
            .and_then(Value::as_fixpoint)?,
        _ => return None,
    };
    let f = fixpoint_to_f64(raw);
    if f.is_finite() && f >= 0.0 && f <= f64::from(u32::MAX) {
        Some(f.round() as u32)
    } else {
        None
    }
}

fn extract_talk_sentence_anchors(s: &str, talk_map: &HashMap<u32, (u64, u64)>, out: &mut Vec<u32>) {
    let needle = "TalkSentence_";
    let mut rest = s;
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos + needle.len()..];
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(sid) = digits.parse::<u32>()
            && talk_map.contains_key(&sid)
        {
            out.push(sid);
        }
        rest = &after[digits.len()..];
    }
}

fn extract_mission_id_from_path(path: &str) -> Option<u64> {
    let norm = path.replace('\\', "/");
    if let Some(pos) = norm.find("Mission/") {
        let after = &norm[pos + "Mission/".len()..];
        let seg = after.split('/').next().unwrap_or("");
        if !seg.is_empty()
            && seg.bytes().all(|b| b.is_ascii_digit())
            && let Ok(id) = seg.parse::<u64>()
        {
            return Some(id);
        }
    }
    None
}

fn is_conversation_owned_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    let stripped = norm.strip_prefix("BakedConfig/").unwrap_or(&norm);
    CONVERSATION_OWNED_PREFIXES
        .iter()
        .any(|pref| stripped.starts_with(pref))
}

fn is_event_owned_mission_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    let stripped = norm.strip_prefix("BakedConfig/").unwrap_or(&norm);
    EVENT_OWNED_MISSION_PREFIXES
        .iter()
        .any(|pref| stripped.starts_with(pref))
}

fn standalone_graph_group_id(g: &ExtractedStoryGraph) -> String {
    let norm = g.baked_path.replace('\\', "/");
    if let Some(pos) = norm.find("Mission/") {
        let after = &norm[pos + "Mission/".len()..];
        let seg = after.split('/').next().unwrap_or("");
        if !seg.is_empty() && !seg.contains('.') {
            let slug = sanitize_slug(seg);
            if !slug.is_empty() {
                return slug;
            }
        }
    }
    if let Some(pos) = norm.find("BattlePerformance/") {
        let after = &norm[pos + "BattlePerformance/".len()..];
        let seg = after.split('/').next().unwrap_or("");
        if !seg.is_empty() && !seg.contains('.') {
            let slug = sanitize_slug(seg);
            if !slug.is_empty() {
                return format!("battle_{slug}");
            }
        }
    }
    if let Some(pid) = g.performance_id
        && pid >= 100
    {
        return (pid / 100).to_string();
    }
    if let Some(&first_sid) = g.direct_sids.first() {
        return format!("sid_{}", first_sid / 10_000);
    }
    let stem_slug = sanitize_slug(&g.stem);
    if stem_slug.is_empty() {
        "misc".to_owned()
    } else {
        format!("scene_{stem_slug}")
    }
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_owned()
}

fn is_playable_path(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed.len() > 9 && trimmed.as_bytes()[trimmed.len() - 9..].eq_ignore_ascii_case(b".playable")
}

fn normalize_playable_ref(s: &str) -> String {
    s.trim()
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_owned()
}

fn path_stem(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or(&norm);
    match base.rfind('.') {
        Some(idx) if idx > 0 => base[..idx].to_owned(),
        _ => base.to_owned(),
    }
}

/// Decodes `ChronicleMainGraph.bytes`, `ChronicleSubGraph_*.bytes`,
/// `ChronicleMiddleMissionPack.bytes`, and `RaidConfig` story-raid anchors to build the
/// authoritative Fate's Atlas (`開拓行路`) chronological chapter and intra-chapter mission order.
#[allow(clippy::too_many_lines)]
fn build_chronicle_index_data(
    repo: &GameDataRepo<'_>,
    main_missions: &BTreeMap<u64, &Value>,
) -> ChronicleIndexData {
    let mut data = ChronicleIndexData::default();
    let mm_chapter: HashMap<u64, u64> = main_missions
        .iter()
        .map(|(&id, row)| {
            let cid = row.field("ChapterID").and_then(Value::as_u64).unwrap_or(0);
            (id, cid)
        })
        .collect();

    // 1. Decode ChronicleMiddleMissionPack.bytes (MissionID -> ordered PackMissionIDs)
    let mut middle_packs: HashMap<u64, Vec<u64>> = HashMap::new();
    if let Ok(Some(pack_cfg)) = repo.decode_config_shared(CHRONICLE_MIDDLE_PACK_PATH) {
        data.source_files
            .insert(CHRONICLE_MIDDLE_PACK_PATH.to_owned());
        if let Some(list) = pack_cfg.field("MissionPackList").and_then(Value::as_list) {
            for item in list {
                let Some(mid) = item.field("MissionID").and_then(Value::as_u64) else {
                    continue;
                };
                if let Some(plist) = item.field("PackMissionList").and_then(Value::as_list) {
                    let entry = middle_packs.entry(mid).or_default();
                    for pm in plist {
                        if let Some(pmid) = pm.field("PackMissionID").and_then(Value::as_u64)
                            && main_missions.contains_key(&pmid)
                            && !entry.contains(&pmid)
                        {
                            entry.push(pmid);
                        }
                    }
                }
            }
        }
    }

    // 1b. Index RaidConfig story-raid anchors (`MainMissionIDBefore` -> `MainMissionIDList`),
    //     ordered by ascending `RaidID`, so in-chapter raid missions (e.g. `1054501` launched
    //     from `1054500` in CH 105008) sit right after their anchor mission instead of at the end.
    let mut raid_rows: Vec<(u64, u64, Vec<u64>)> = Vec::new();
    for row in repo.rows("RaidConfig") {
        let rid = row.field("RaidID").and_then(Value::as_u64).unwrap_or(0);
        let before = row
            .field("MainMissionIDBefore")
            .and_then(Value::as_u64)
            .filter(|&id| id != 0);
        let after = row
            .field("MainMissionIDAfter")
            .and_then(Value::as_u64)
            .filter(|&id| id != 0);
        let Some(anchor) = before.or(after) else {
            continue;
        };
        let Some(list) = row.field("MainMissionIDList").and_then(Value::as_list) else {
            continue;
        };
        let mids: Vec<u64> = list
            .iter()
            .filter_map(Value::as_u64)
            .filter(|id| *id != anchor && main_missions.contains_key(id))
            .collect();
        if !mids.is_empty() {
            raid_rows.push((rid, anchor, mids));
        }
    }
    raid_rows.sort_by_key(|(rid, anchor, _)| (*rid, *anchor));

    let mut raid_missions_by_anchor: HashMap<u64, Vec<u64>> = HashMap::new();
    for (_, anchor, mids) in raid_rows {
        let anchor_ch = mm_chapter.get(&anchor).copied().unwrap_or(0);
        for rmid in mids {
            let raid_ch = mm_chapter.get(&rmid).copied().unwrap_or(0);
            if anchor_ch != 0 && raid_ch != 0 && anchor_ch != raid_ch {
                continue;
            }
            let entry = raid_missions_by_anchor.entry(anchor).or_default();
            if !entry.contains(&rmid) {
                entry.push(rmid);
            }
            data.raid_links.entry(anchor).or_default().insert(rmid);
            data.raid_links.entry(rmid).or_default().insert(anchor);
        }
    }
    if !raid_missions_by_anchor.is_empty()
        && let Some(p) = repo.baked_path("RaidConfig")
    {
        data.source_files.insert(p.to_owned());
    }

    // 2. Decode ChronicleMainGraph.bytes
    let Ok(Some(main_cfg)) = repo.decode_config_shared(CHRONICLE_MAIN_GRAPH_PATH) else {
        return data;
    };
    data.source_files
        .insert(CHRONICLE_MAIN_GRAPH_PATH.to_owned());

    let Some(raw_nodes) = main_cfg.field("NodeList").and_then(Value::as_list) else {
        return data;
    };

    let mut sorted_nodes: Vec<&Value> = raw_nodes.iter().collect();
    sorted_nodes.sort_by(|a, b| {
        let ax = a.field("PosX").and_then(Value::as_f64).unwrap_or(0.0);
        let bx = b.field("PosX").and_then(Value::as_f64).unwrap_or(0.0);
        let ay = a.field("PosY").and_then(Value::as_f64).unwrap_or(0.0);
        let by = b.field("PosY").and_then(Value::as_f64).unwrap_or(0.0);
        let aid = a.field("ID").and_then(Value::as_u64).unwrap_or(0);
        let bid = b.field("ID").and_then(Value::as_u64).unwrap_or(0);
        ax.total_cmp(&bx)
            .then_with(|| ay.total_cmp(&by))
            .then_with(|| aid.cmp(&bid))
    });

    let mut cat_counts: HashMap<u8, usize> = HashMap::new();
    for node in sorted_nodes {
        // In FCO bitmask encoding, default enum value 0 (`ChronicleNodeType::ChapterMain`) is
        // omitted on the wire, so absent `NodeType` MUST default to 0.
        let node_type = node.field("NodeType").and_then(Value::as_i64).unwrap_or(0);
        let pos_x = node.field("PosX").and_then(Value::as_f64).unwrap_or(0.0);
        let chapter_id = node
            .field("NodeNameParam")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if chapter_id == 0 {
            continue;
        }
        let category = match node_type {
            // Exclude non-narrative CH 100000 Equilibrium Trials (PosX = -748.0)
            0 if pos_x >= 0.0 && chapter_id != EQUILIBRIUM_CHAPTER_ID => {
                ChronicleCategory::Trailblaze
            }
            1 => ChronicleCategory::Continuance,
            10 => ChronicleCategory::Finality,
            2 => ChronicleCategory::Side,
            _ => continue,
        };

        let cat_key = match category {
            ChronicleCategory::Trailblaze => 0,
            ChronicleCategory::Continuance => 1,
            ChronicleCategory::Finality => 2,
            ChronicleCategory::Side => 3,
        };
        let order = {
            let c = cat_counts.entry(cat_key).or_insert(0);
            *c += 1;
            *c
        };

        let world_id = node.field("World").and_then(Value::as_u64).unwrap_or(0);
        let story_act_id = node
            .field("StoryActID")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let mut ordered_missions: Vec<u64> = Vec::new();
        let mut seen_mm: HashSet<u64> = HashSet::new();

        if let Some(sub_path) = node.field("SubGraphPath").and_then(Value::as_str)
            && !sub_path.is_empty()
            && let Some(baked_sub) = repo.resolve_json_to_baked_path(sub_path)
            && let Ok(Some(sub_cfg)) = repo.decode_config_shared(&baked_sub)
        {
            data.source_files.insert(baked_sub);
            if let Some(snodes) = sub_cfg.field("NodeList").and_then(Value::as_list) {
                let mut sorted_sub: Vec<&Value> = snodes.iter().collect();
                sorted_sub.sort_by(|a, b| {
                    let ax = a.field("PosX").and_then(Value::as_f64).unwrap_or(0.0);
                    let bx = b.field("PosX").and_then(Value::as_f64).unwrap_or(0.0);
                    let ay = a.field("PosY").and_then(Value::as_f64).unwrap_or(0.0);
                    let by = b.field("PosY").and_then(Value::as_f64).unwrap_or(0.0);
                    let aid = a.field("ID").and_then(Value::as_u64).unwrap_or(0);
                    let bid = b.field("ID").and_then(Value::as_u64).unwrap_or(0);
                    ax.total_cmp(&bx)
                        .then_with(|| ay.total_cmp(&by))
                        .then_with(|| aid.cmp(&bid))
                });
                let mut subgraph_mms: Vec<u64> = Vec::new();
                for sn in sorted_sub {
                    let snt = sn.field("NodeType").and_then(Value::as_i64).unwrap_or(-1);
                    if snt != 5 {
                        continue;
                    }
                    let param = sn.field("NodeNameParam").and_then(Value::as_u64);
                    let id = sn.field("ID").and_then(Value::as_u64);
                    let mm = param
                        .filter(|p| main_missions.contains_key(p))
                        .or_else(|| id.filter(|i| main_missions.contains_key(i)));
                    if let Some(mid) = mm {
                        subgraph_mms.push(mid);
                    }
                }
                expand_subgraph_missions(
                    &subgraph_mms,
                    chapter_id,
                    &mm_chapter,
                    &middle_packs,
                    &raid_missions_by_anchor,
                    &mut seen_mm,
                    &mut ordered_missions,
                );
            }
        }

        let idx = data.chapters.len();
        for (pos, &mid) in ordered_missions.iter().enumerate() {
            data.mission_order_by_ch_mm
                .entry((chapter_id, mid))
                .or_insert(pos + 1);
        }
        data.chapter_idx_by_id.entry(chapter_id).or_insert(idx);
        data.chapters.push(ChronicleChapterNode {
            category,
            chronicle_order: order,
            chapter_id,
            world_id,
            story_act_id,
            pos_x,
            ordered_missions,
            prev_chapter_id: None,
            next_chapter_id: None,
        });
    }

    // Link prev/next chapter pointers within each chronicle category
    for cat in [
        ChronicleCategory::Trailblaze,
        ChronicleCategory::Continuance,
        ChronicleCategory::Finality,
        ChronicleCategory::Side,
    ] {
        let idxs: Vec<usize> = data
            .chapters
            .iter()
            .enumerate()
            .filter_map(|(i, c)| (c.category == cat).then_some(i))
            .collect();
        for win in idxs.windows(2) {
            let prev_idx = win[0];
            let next_idx = win[1];
            let prev_cid = data.chapters[prev_idx].chapter_id;
            let next_cid = data.chapters[next_idx].chapter_id;
            data.chapters[prev_idx].next_chapter_id = Some(next_cid);
            data.chapters[next_idx].prev_chapter_id = Some(prev_cid);
        }
    }

    data
}

/// Resolves the official localized Fate's Atlas title (`開拓行路` / `Fate's Atlas` / `命路歧图`)
/// dynamically from `TextMap`.
fn resolve_fates_atlas_title(
    ctx: &LangContext<'_>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> String {
    if let Some(txt) = ctx
        .lookup_table_text(
            "TutorialGuideGroup",
            "GroupID",
            FATES_ATLAS_TUTORIAL_GROUP_ID,
            "MessageText",
            doc_hashes,
        )
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        if let Some(p) = ctx.repo().baked_path("TutorialGuideGroup") {
            source_files.insert(p.to_owned());
        }
        return txt;
    }
    ctx.resolve_hash(FATES_ATLAS_FALLBACK_HASH, doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// Resolves the official localized Finality Mission label (`終焉クエスト` / `Finality Mission` /
/// `终末任务`) dynamically from `TextMap`.
fn resolve_finality_mission_type_name(
    ctx: &LangContext<'_>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> String {
    if let Some(txt) = ctx
        .lookup_table_text(
            "MissionStoryEvent",
            "ID",
            FINALITY_STORY_EVENT_ID,
            "EventName",
            doc_hashes,
        )
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        if let Some(p) = ctx.repo().baked_path("MissionStoryEvent") {
            source_files.insert(p.to_owned());
        }
        return txt;
    }
    if let Some(txt) = ctx
        .lookup_table_text(
            "ActivityPanel",
            "PanelID",
            FINALITY_ACTIVITY_PANEL_ID,
            "TabName",
            doc_hashes,
        )
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        if let Some(p) = ctx.repo().baked_path("ActivityPanel") {
            source_files.insert(p.to_owned());
        }
        return txt;
    }
    ctx.resolve_hash(FINALITY_FALLBACK_HASH, doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// Expands ordered `ChronicleSubGraph` milestone missions by inserting each mission's
/// `ChronicleMiddleMissionPack` children and chapter-matched `RaidConfig` story-raid children
/// immediately after their anchor mission (without stealing any mission that already has its own
/// explicit `ChronicleSubGraph` node).
fn expand_subgraph_missions(
    subgraph_mms: &[u64],
    chapter_id: u64,
    mm_chapter: &HashMap<u64, u64>,
    middle_packs: &HashMap<u64, Vec<u64>>,
    raid_missions_by_anchor: &HashMap<u64, Vec<u64>>,
    seen_mm: &mut HashSet<u64>,
    ordered_missions: &mut Vec<u64>,
) {
    let explicit_sub_mms: HashSet<u64> = subgraph_mms.iter().copied().collect();
    for &mid in subgraph_mms {
        if seen_mm.insert(mid) {
            ordered_missions.push(mid);
        }
        let mut stack: Vec<u64> = vec![mid];
        while let Some(curr) = stack.pop() {
            let mut children: Vec<u64> = Vec::new();
            if let Some(packed) = middle_packs.get(&curr) {
                children.extend(packed.iter().copied());
            }
            if let Some(raids) = raid_missions_by_anchor.get(&curr) {
                for &rmid in raids {
                    if explicit_sub_mms.contains(&rmid) {
                        continue;
                    }
                    let rch = mm_chapter.get(&rmid).copied().unwrap_or(0);
                    if chapter_id != 0 && rch != 0 && rch != chapter_id {
                        continue;
                    }
                    children.push(rmid);
                }
            }
            let mut pushed: Vec<u64> = Vec::new();
            for child in children {
                if seen_mm.insert(child) {
                    ordered_missions.push(child);
                    pushed.push(child);
                }
            }
            for child in pushed.into_iter().rev() {
                stack.push(child);
            }
        }
    }
}

/// Folds redundant `objectives_only` missions in `stories/finality/` and `stories/main/` into
/// their dialogue-bearing (`dialogue_mode != "objectives_only"`) sibling in the exact same
/// `chapter_id` with the exact same non-empty `title`, preserving all unique summary/objective
/// lines, `sub_mission_ids`, `performance_ids`, `cast`, `source_files`, `referenced_hash64`, and
/// `merged_mission_ids`, and returns a `dropped_mm_id -> target_mm_id` map.
fn consolidate_objectives_only_siblings(
    pending: &mut Vec<PendingMissionDoc>,
    raid_links: &HashMap<u64, BTreeSet<u64>>,
) -> HashMap<u64, u64> {
    type DialogueCandidateMap = HashMap<(&'static str, u64, String), Vec<(u64, usize)>>;

    // Group dialogue-bearing candidates by `(mtype_str, chapter_id, title)`.
    let mut dialogue_candidates: DialogueCandidateMap = HashMap::new();
    for (idx, item) in pending.iter().enumerate() {
        if (item.mtype_str == "finality" || item.mtype_str == "main")
            && item.chapter_id != 0
            && !item.title.is_empty()
            && item.dialogue_mode != "objectives_only"
        {
            dialogue_candidates
                .entry((item.mtype_str, item.chapter_id, item.title.clone()))
                .or_default()
                .push((item.mm_id, idx));
        }
    }

    let mut fold_plan: Vec<(usize, usize)> = Vec::new();
    let mut dropped_indices: HashSet<usize> = HashSet::new();
    let mut folded_into: HashMap<u64, u64> = HashMap::new();

    for (src_idx, src) in pending.iter().enumerate() {
        if (src.mtype_str != "finality" && src.mtype_str != "main")
            || src.chapter_id == 0
            || src.title.is_empty()
            || src.dialogue_mode != "objectives_only"
        {
            continue;
        }
        let Some(cands) =
            dialogue_candidates.get(&(src.mtype_str, src.chapter_id, src.title.clone()))
        else {
            continue;
        };
        let links = raid_links.get(&src.mm_id);
        let best = cands.iter().copied().min_by_key(|&(cand_mm, _)| {
            let is_raid_linked = links.is_some_and(|s| s.contains(&cand_mm));
            (
                usize::from(!is_raid_linked),
                cand_mm.abs_diff(src.mm_id),
                cand_mm,
            )
        });
        if let Some((dst_mm, dst_idx)) = best {
            fold_plan.push((src_idx, dst_idx));
            dropped_indices.insert(src_idx);
            folded_into.insert(src.mm_id, dst_mm);
        }
    }

    if fold_plan.is_empty() {
        return folded_into;
    }

    for (src_idx, dst_idx) in fold_plan {
        let src = pending[src_idx].clone();
        let dst = &mut pending[dst_idx];
        for blk in src.header_blocks {
            if !dst.header_blocks.contains(&blk) {
                dst.header_blocks.push(blk);
            }
        }
        for line in src.obj_lines {
            if !dst.obj_lines.contains(&line) {
                dst.obj_lines.push(line);
            }
        }
        for line in src.remaining_summaries {
            if !dst.remaining_summaries.contains(&line) {
                dst.remaining_summaries.push(line);
            }
        }
        for blk in src.scene_blocks {
            if !dst.scene_blocks.contains(&blk) {
                dst.scene_blocks.push(blk);
            }
        }
        dst.sub_ids.extend(src.sub_ids);
        dst.perf_ids.extend(src.perf_ids);
        dst.cast_names.extend(src.cast_names);
        dst.choice_cnt += src.choice_cnt;
        dst.source_files.extend(src.source_files);
        dst.doc_hashes.extend(src.doc_hashes);
        dst.merged_mission_ids.insert(src.mm_id);
        dst.merged_mission_ids.extend(src.merged_mission_ids);
    }

    let mut keep_idx = 0usize;
    pending.retain(|_| {
        let keep = !dropped_indices.contains(&keep_idx);
        keep_idx += 1;
        keep
    });

    folded_into
}

/// Computes the canonical deduplicated intra-chapter mission order for one `ChronicleChapterNode`:
/// `ChronicleSubGraph` + `ChronicleMiddleMissionPack` + `RaidConfig` order first (inheriting a
/// folded `objectives_only` milestone's slot if its dialogue target wasn't directly listed), then
/// ascending `MainMissionID` fallback for any remaining emitted chapter missions.
fn compute_ordered_chapter_missions(
    ch_node: &ChronicleChapterNode,
    emitted_missions: &HashMap<u64, EmittedMissionSummary>,
    emitted_by_chapter: &BTreeMap<u64, Vec<u64>>,
    folded_into: &HashMap<u64, u64>,
) -> Vec<u64> {
    let direct_in_graph: HashSet<u64> = ch_node.ordered_missions.iter().copied().collect();
    let mut ordered_mm_ids: Vec<u64> = Vec::new();
    let mut seen_mm: HashSet<u64> = HashSet::new();

    for &raw_mid in &ch_node.ordered_missions {
        let mid = if let Some(&target) = folded_into.get(&raw_mid) {
            if direct_in_graph.contains(&target) {
                continue;
            }
            target
        } else {
            raw_mid
        };
        if let Some(info) = emitted_missions.get(&mid)
            && mission_matches_chronicle_category(info, ch_node.category)
            && seen_mm.insert(mid)
        {
            ordered_mm_ids.push(mid);
        }
    }
    if let Some(ch_mms) = emitted_by_chapter.get(&ch_node.chapter_id) {
        for &mid in ch_mms {
            if let Some(info) = emitted_missions.get(&mid)
                && mission_matches_chronicle_category(info, ch_node.category)
                && seen_mm.insert(mid)
            {
                ordered_mm_ids.push(mid);
            }
        }
    }
    ordered_mm_ids
}

/// Computes canonical `1..=N` intra-chapter order for every emitted mission in every
/// `ChronicleMainGraph` chapter (using `ChronicleSubGraph` + `ChronicleMiddleMissionPack` +
/// `RaidConfig` first, then ascending `MainMissionID` fallback — matching
/// `stories/chronicle_index.txt.metadata.json`) and writes it into each emitted mission
/// document's `details.order_in_chapter`.
fn apply_canonical_chapter_orders(
    chronicle: &ChronicleIndexData,
    emitted_missions: &HashMap<u64, EmittedMissionSummary>,
    doc_idx_by_mm: &HashMap<u64, usize>,
    folded_into: &HashMap<u64, u64>,
    docs: &mut [Document],
) {
    let mut emitted_by_chapter: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (&mm_id, info) in emitted_missions {
        if info.chapter_id != 0 {
            emitted_by_chapter
                .entry(info.chapter_id)
                .or_default()
                .push(mm_id);
        }
    }
    for list in emitted_by_chapter.values_mut() {
        list.sort_unstable();
    }

    for ch_node in &chronicle.chapters {
        let ordered_mm_ids = compute_ordered_chapter_missions(
            ch_node,
            emitted_missions,
            &emitted_by_chapter,
            folded_into,
        );
        for (idx, &mid) in ordered_mm_ids.iter().enumerate() {
            if let Some(&doc_idx) = doc_idx_by_mm.get(&mid)
                && let Some(obj) = docs
                    .get_mut(doc_idx)
                    .and_then(|d| d.details.as_object_mut())
            {
                obj.insert("order_in_chapter".to_owned(), json!(idx + 1));
            }
        }
    }
}

/// Emits `stories/chronicle_index.txt` (+ `.txt.metadata.json`) listing all official Fate's Atlas
/// chapters and their ordered mission files using exclusively official in-game `TextMap` strings.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn build_chronicle_index_doc(
    ctx: &LangContext<'_>,
    chronicle: &ChronicleIndexData,
    chapters_by_id: &BTreeMap<u64, &Value>,
    worlds_by_id: &BTreeMap<u64, &Value>,
    act_views_by_world: &BTreeMap<u64, &Value>,
    mission_type_rows: &BTreeMap<i64, &Value>,
    emitted_missions: &HashMap<u64, EmittedMissionSummary>,
    folded_into: &HashMap<u64, u64>,
) -> Option<Document> {
    if chronicle.chapters.is_empty() {
        return None;
    }

    let repo = ctx.repo();
    let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
    let mut source_files: BTreeSet<String> = chronicle.source_files.clone();
    for p in repo.baked_paths_with_ld("MissionChapterConfig") {
        source_files.insert(p.to_owned());
    }
    for p in repo.baked_paths_with_ld("MainMission") {
        source_files.insert(p.to_owned());
    }
    if let Some(p) = repo.baked_path("MainMissionType") {
        source_files.insert(p.to_owned());
    }
    if let Some(p) = repo.baked_path("WorldDataConfig") {
        source_files.insert(p.to_owned());
    }
    if let Some(p) = repo.baked_path("MainStoryActView") {
        source_files.insert(p.to_owned());
    }

    let index_title = resolve_fates_atlas_title(ctx, &mut doc_hashes, &mut source_files);
    let trailblaze_label = mission_type_rows
        .get(&MAIN_MISSION_TYPE_MAIN)
        .map(|&r| ctx.resolve_title_field(r, "TypeName", &mut doc_hashes))
        .unwrap_or_default();
    let continuance_label = mission_type_rows
        .get(&MAIN_MISSION_TYPE_GAP)
        .map(|&r| ctx.resolve_title_field(r, "TypeName", &mut doc_hashes))
        .unwrap_or_default();
    let finality_label =
        resolve_finality_mission_type_name(ctx, &mut doc_hashes, &mut source_files);
    let side_label = mission_type_rows
        .get(&MAIN_MISSION_TYPE_BRANCH)
        .map(|&r| ctx.resolve_title_field(r, "TypeName", &mut doc_hashes))
        .unwrap_or_default();

    // Index emitted missions by chapter_id for deterministic fallback ordering (e.g. CH 104009)
    let mut emitted_by_chapter: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (&mm_id, info) in emitted_missions {
        if info.chapter_id != 0 {
            emitted_by_chapter
                .entry(info.chapter_id)
                .or_default()
                .push(mm_id);
        }
    }
    for list in emitted_by_chapter.values_mut() {
        list.sort_unstable();
    }

    let mut sections: Vec<String> = Vec::new();
    let mut trailblaze_json = Vec::new();
    let mut continuance_json = Vec::new();
    let mut finality_json = Vec::new();
    let mut side_json = Vec::new();

    for (cat, sec_label, out_json) in [
        (
            ChronicleCategory::Trailblaze,
            &trailblaze_label,
            &mut trailblaze_json,
        ),
        (
            ChronicleCategory::Continuance,
            &continuance_label,
            &mut continuance_json,
        ),
        (
            ChronicleCategory::Finality,
            &finality_label,
            &mut finality_json,
        ),
        (ChronicleCategory::Side, &side_label, &mut side_json),
    ] {
        let mut sec_buf = String::new();
        if !sec_label.is_empty() {
            let _ = writeln!(sec_buf, "## {sec_label}");
        }

        let mut chapter_blocks: Vec<String> = Vec::new();
        for ch_node in chronicle.chapters.iter().filter(|c| c.category == cat) {
            let Some(&ch_row) = chapters_by_id.get(&ch_node.chapter_id) else {
                continue;
            };
            let cname = ctx.resolve_title_field(ch_row, "ChapterName", &mut doc_hashes);
            let sname = ctx.resolve_title_field(ch_row, "StageName", &mut doc_hashes);
            let cseq = ctx.resolve_title_field(ch_row, "ChapterSequence", &mut doc_hashes);
            let world_name = worlds_by_id
                .get(&ch_node.world_id)
                .map(|w| ctx.resolve_title_field(w, "WorldName", &mut doc_hashes))
                .unwrap_or_default();

            // Build ordered mission list: ChronicleSubGraph + MiddleMissionPack + RaidConfig
            // order first, then any remaining chapter-matched emitted missions.
            let ordered_mm_ids = compute_ordered_chapter_missions(
                ch_node,
                emitted_missions,
                &emitted_by_chapter,
                folded_into,
            );

            let mission_fallback_world = ordered_mm_ids
                .iter()
                .filter_map(|mid| emitted_missions.get(mid).map(|i| i.world_id))
                .find(|&wid| wid != 0 && act_views_by_world.contains_key(&wid));
            let act_name = (ch_node.story_act_id != 0)
                .then(|| act_views_by_world.get(&ch_node.story_act_id))
                .flatten()
                .or_else(|| act_views_by_world.get(&ch_node.world_id))
                .or_else(|| mission_fallback_world.and_then(|wid| act_views_by_world.get(&wid)))
                .map(|a| ctx.resolve_title_field(a, "Name", &mut doc_hashes))
                .unwrap_or_default();

            let mut ch_buf = String::new();
            if !cseq.is_empty() && !cname.is_empty() {
                let _ = writeln!(ch_buf, "### {cseq} — {cname}");
            } else if !cname.is_empty() {
                let _ = writeln!(ch_buf, "### {cname}");
            } else if !cseq.is_empty() {
                let _ = writeln!(ch_buf, "### {cseq}");
            }

            let mut loc_parts: Vec<&str> = Vec::new();
            if !sname.is_empty() {
                loc_parts.push(sname.as_str());
            }
            if !world_name.is_empty() && world_name != sname {
                loc_parts.push(world_name.as_str());
            }
            if !loc_parts.is_empty() {
                let _ = writeln!(ch_buf, "{}", loc_parts.join(" / "));
            }

            let mut missions_json = Vec::with_capacity(ordered_mm_ids.len());
            let mut seen_titles: HashSet<&str> = HashSet::new();
            for (idx, &mid) in ordered_mm_ids.iter().enumerate() {
                if let Some(info) = emitted_missions.get(&mid) {
                    if !info.title.is_empty() && seen_titles.insert(info.title.as_str()) {
                        let _ = writeln!(ch_buf, "- {}", info.title);
                    }
                    missions_json.push(json!({
                        "order_in_chapter": idx + 1,
                        "main_mission_id": mid,
                        "title": info.title,
                        "document_id": info.document_id,
                    }));
                }
            }

            let trimmed = ch_buf.trim();
            if !trimmed.is_empty() {
                chapter_blocks.push(trimmed.to_owned());
            }

            out_json.push(json!({
                "chronicle_order": ch_node.chronicle_order,
                "chapter_id": ch_node.chapter_id,
                "pos_x": ch_node.pos_x,
                "chapter_sequence": cseq,
                "stage_name": sname,
                "world_id": if ch_node.world_id != 0 { json!(ch_node.world_id) } else { json!(null) },
                "world_name": world_name,
                "act_name": act_name,
                "chapter_name": cname,
                "missions": missions_json,
            }));
        }

        if !chapter_blocks.is_empty() {
            if !sec_buf.is_empty() {
                sec_buf.push('\n');
            }
            sec_buf.push_str(&chapter_blocks.join("\n\n"));
            sections.push(sec_buf.trim().to_owned());
        }
    }

    let body = sections.join("\n\n");
    if body.trim().is_empty() || doc_hashes.is_empty() {
        return None;
    }

    Some(
        Document::new(
            "stories/chronicle_index",
            Category::Stories,
            "chronicle_index",
            index_title,
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "subsystem": "chronicle_index" }))
        .with_details(json!({
            "trailblaze_chapter_count": trailblaze_json.len(),
            "continuance_chapter_count": continuance_json.len(),
            "finality_chapter_count": finality_json.len(),
            "side_chapter_count": side_json.len(),
            "trailblaze_chapters": trailblaze_json,
            "continuance_chapters": continuance_json,
            "finality_chapters": finality_json,
            "side_chapters": side_json,
        })),
    )
}

const fn mission_matches_chronicle_category(
    info: &EmittedMissionSummary,
    cat: ChronicleCategory,
) -> bool {
    match cat {
        ChronicleCategory::Trailblaze => {
            info.mtype_code == MAIN_MISSION_TYPE_MAIN
                && info.msub_type_code != MAIN_MISSION_SUBTYPE_ENDMOST
        }
        ChronicleCategory::Finality => {
            info.mtype_code == MAIN_MISSION_TYPE_MAIN
                && info.msub_type_code == MAIN_MISSION_SUBTYPE_ENDMOST
        }
        ChronicleCategory::Continuance => info.mtype_code == MAIN_MISSION_TYPE_GAP,
        ChronicleCategory::Side => {
            info.mtype_code != MAIN_MISSION_TYPE_MAIN && info.mtype_code != MAIN_MISSION_TYPE_GAP
        }
    }
}

const fn mission_type_dir(code: i64, sub_type: i64) -> &'static str {
    match (code, sub_type) {
        (MAIN_MISSION_TYPE_MAIN, MAIN_MISSION_SUBTYPE_ENDMOST) => "finality",
        (MAIN_MISSION_TYPE_MAIN, _) => "main",
        (MAIN_MISSION_TYPE_BRANCH, _) => "branch",
        (3, _) => "daily",
        (6, _) => "companion",
        (MAIN_MISSION_TYPE_GAP, _) => "gap",
        _ => "other",
    }
}

#[allow(clippy::fn_params_excessive_bools)]
const fn resolve_dialogue_mode(
    used_task_graph: bool,
    used_asb_timeline: bool,
    used_anchored: bool,
    used_fallback_prefix: bool,
) -> &'static str {
    match (
        used_task_graph,
        used_asb_timeline,
        used_anchored,
        used_fallback_prefix,
    ) {
        (true, true, _, _) | (true, false, true, _) | (true, false, _, true) => "mixed",
        (false, true, _, _) => "play_timeline_asb",
        (false, false, true, _) => "play_timeline_anchored",
        (false, false, false, true) => "play_timeline_fallback",
        (true, false, false, false) => "task_graph",
        (false, false, false, false) => "objectives_only",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mission_type_mapping_matches_taxonomy() {
        assert_eq!(mission_type_dir(1, 0), "main");
        assert_eq!(mission_type_dir(1, 2), "main");
        assert_eq!(mission_type_dir(1, 6), "finality");
        assert_eq!(mission_type_dir(2, 0), "branch");
        assert_eq!(mission_type_dir(3, 0), "daily");
        assert_eq!(mission_type_dir(6, 0), "companion");
        assert_eq!(mission_type_dir(7, 0), "gap");
        assert_eq!(mission_type_dir(0, 0), "other");
        assert_eq!(mission_type_dir(99, 0), "other");
    }

    #[test]
    fn extract_mission_id_and_anchors_work() {
        assert_eq!(
            extract_mission_id_from_path(
                "BakedConfig/Story/Discussion/Mission/1030101/DS103010102.bytes"
            ),
            Some(1_030_101)
        );
        assert_eq!(
            extract_mission_id_from_path(
                "BakedConfig/Config/Level/Mission/1000201/MissionInfo_1000201.bytes"
            ),
            Some(1_000_201)
        );
        assert_eq!(
            extract_mission_id_from_path("BakedConfig/Story/BattlePerformance/BP1001.bytes"),
            None
        );

        let mut talk_map = HashMap::new();
        talk_map.insert(103_010_010, (0, 1));
        talk_map.insert(103_010_015, (0, 2));
        let mut out = Vec::new();
        extract_talk_sentence_anchors(
            "prefix_TalkSentence_103010010|TalkSentence_99999|TalkSentence_103010015",
            &talk_map,
            &mut out,
        );
        assert_eq!(out, vec![103_010_010, 103_010_015]);
    }

    #[test]
    fn standalone_graph_group_id_splits_cleanly() {
        let g1 = ExtractedStoryGraph {
            baked_path: "BakedConfig/Config/Level/Mission/5040330/Act/Act504033001.bytes"
                .to_owned(),
            stem: "Act504033001".to_owned(),
            mission_id: None,
            performance_id: Some(504_033_001),
            events: Vec::new(),
            direct_sids: Vec::new(),
            anchor_sids: Vec::new(),
            has_playable_ref: false,
        };
        assert_eq!(standalone_graph_group_id(&g1), "5040330");

        let g2 = ExtractedStoryGraph {
            baked_path: "BakedConfig/Config/Level/Mission/TrainVisitor/Act1.bytes".to_owned(),
            stem: "Act1".to_owned(),
            mission_id: None,
            performance_id: None,
            events: Vec::new(),
            direct_sids: Vec::new(),
            anchor_sids: Vec::new(),
            has_playable_ref: false,
        };
        assert_eq!(standalone_graph_group_id(&g2), "trainvisitor");

        let g3 = ExtractedStoryGraph {
            baked_path:
                "BakedConfig/Story/BattlePerformance/20242068/BattlePerform2024206801.bytes"
                    .to_owned(),
            stem: "BattlePerform2024206801".to_owned(),
            mission_id: None,
            performance_id: None,
            events: Vec::new(),
            direct_sids: Vec::new(),
            anchor_sids: Vec::new(),
            has_playable_ref: false,
        };
        assert_eq!(standalone_graph_group_id(&g3), "battle_20242068");

        assert!(is_conversation_owned_path(
            "BakedConfig/Config/Level/NPCDialogue/P10101/F10101007_G5/Act/Act_501029404.bytes"
        ));
        assert!(!is_conversation_owned_path(
            "BakedConfig/Config/Level/Mission/5040330/Act/Act504033001.bytes"
        ));
    }

    #[test]
    fn dynamic_float_decodes_both_fixpoint_modes() {
        let std_fp = hsr_text::f64_to_fixpoint_standard(100_020_105.0);
        let ext_fp = hsr_text::f64_to_fixpoint_extended(100_020_109.0);
        assert_eq!(
            dynamic_float_to_u32(&Value::Obj(vec![(
                "fixed".to_owned(),
                Value::FixPoint(std_fp)
            )])),
            Some(100_020_105)
        );
        assert_eq!(
            dynamic_float_to_u32(&Value::FixPoint(ext_fp)),
            Some(100_020_109)
        );
    }

    #[test]
    fn no_asb_prefix_learning_tiebreaks_deterministically() {
        let g1 = ExtractedStoryGraph {
            baked_path: "BakedConfig/Story/Discussion/Mission/1030101/DS1.bytes".to_owned(),
            stem: "DS1".to_owned(),
            mission_id: Some(1_030_101),
            performance_id: Some(103_010_102),
            events: Vec::new(),
            direct_sids: vec![103_010_004],
            anchor_sids: vec![103_010_010, 103_010_011],
            has_playable_ref: true,
        };
        let g2 = ExtractedStoryGraph {
            baked_path: "BakedConfig/Story/Discussion/Mission/1030102/DS2.bytes".to_owned(),
            stem: "DS2".to_owned(),
            mission_id: Some(1_030_102),
            performance_id: None,
            events: Vec::new(),
            direct_sids: vec![103_010_099],
            anchor_sids: Vec::new(),
            has_playable_ref: true,
        };
        let mut by_mm = BTreeMap::new();
        by_mm.insert(1_030_101, vec![g1]);
        by_mm.insert(1_030_102, vec![g2]);

        let (owner, learned) = learn_no_asb_prefix_ownership(&by_mm);
        assert_eq!(owner.get(&10301), Some(&1_030_101));
        assert!(learned.get(&1_030_101).is_some_and(|s| s.contains(&10301)));
    }

    #[test]
    fn dialogue_mode_resolution_covers_all_modes() {
        assert_eq!(
            resolve_dialogue_mode(false, false, false, false),
            "objectives_only"
        );
        assert_eq!(
            resolve_dialogue_mode(true, false, false, false),
            "task_graph"
        );
        assert_eq!(
            resolve_dialogue_mode(false, true, false, false),
            "play_timeline_asb"
        );
        assert_eq!(
            resolve_dialogue_mode(false, false, true, false),
            "play_timeline_anchored"
        );
        assert_eq!(
            resolve_dialogue_mode(false, false, false, true),
            "play_timeline_fallback"
        );
        assert_eq!(resolve_dialogue_mode(true, true, false, false), "mixed");
    }

    #[test]
    fn chronicle_categories_stay_strictly_disjoint() {
        let mk = |mtype_code: i64, msub_type_code: i64| EmittedMissionSummary {
            document_id: "stories/test/1".to_owned(),
            title: "Test".to_owned(),
            chapter_id: 1,
            world_id: 601,
            mtype_code,
            msub_type_code,
        };
        let main_m = mk(MAIN_MISSION_TYPE_MAIN, 0);
        let finality_m = mk(MAIN_MISSION_TYPE_MAIN, MAIN_MISSION_SUBTYPE_ENDMOST);
        let gap_m = mk(MAIN_MISSION_TYPE_GAP, 0);
        let branch_m = mk(MAIN_MISSION_TYPE_BRANCH, 0);

        assert!(mission_matches_chronicle_category(
            &main_m,
            ChronicleCategory::Trailblaze
        ));
        assert!(!mission_matches_chronicle_category(
            &gap_m,
            ChronicleCategory::Trailblaze
        ));
        assert!(!mission_matches_chronicle_category(
            &finality_m,
            ChronicleCategory::Trailblaze
        ));
        assert!(mission_matches_chronicle_category(
            &gap_m,
            ChronicleCategory::Continuance
        ));
        assert!(mission_matches_chronicle_category(
            &finality_m,
            ChronicleCategory::Finality
        ));
        assert!(mission_matches_chronicle_category(
            &branch_m,
            ChronicleCategory::Side
        ));
        assert!(!mission_matches_chronicle_category(
            &gap_m,
            ChronicleCategory::Side
        ));
    }

    #[test]
    fn event_owned_mission_paths_and_finality_chapter_orders_work() {
        assert!(is_event_owned_mission_path(
            "BakedConfig/Config/Level/Mission/8001301/Act/Act800130101.bytes"
        ));
        assert!(!is_event_owned_mission_path(
            "BakedConfig/Config/Level/Mission/1054506/Act/Act105450699.bytes"
        ));

        let chronicle = ChronicleIndexData {
            chapters: vec![ChronicleChapterNode {
                category: ChronicleCategory::Finality,
                chronicle_order: 1,
                chapter_id: 104_009,
                world_id: 401,
                story_act_id: 401,
                pos_x: 5236.0,
                ordered_missions: Vec::new(),
                prev_chapter_id: None,
                next_chapter_id: None,
            }],
            chapter_idx_by_id: HashMap::from([(104_009, 0)]),
            mission_order_by_ch_mm: HashMap::new(),
            raid_links: HashMap::new(),
            source_files: BTreeSet::new(),
        };

        let mut emitted = HashMap::new();
        let mut idx_map = HashMap::new();
        let mut docs = Vec::new();
        for (i, mm_id) in [1_033_802_u64, 1_033_800, 1_033_801]
            .into_iter()
            .enumerate()
        {
            emitted.insert(
                mm_id,
                EmittedMissionSummary {
                    document_id: format!("stories/finality/{mm_id}"),
                    title: format!("Finality {mm_id}"),
                    chapter_id: 104_009,
                    world_id: 401,
                    mtype_code: MAIN_MISSION_TYPE_MAIN,
                    msub_type_code: MAIN_MISSION_SUBTYPE_ENDMOST,
                },
            );
            idx_map.insert(mm_id, i);
            docs.push(
                Document::new(
                    format!("stories/finality/{mm_id}"),
                    Category::Stories,
                    "finality",
                    format!("Finality {mm_id}"),
                    "Body",
                )
                .with_details(json!({ "order_in_chapter": null })),
            );
        }

        let folded = HashMap::new();
        apply_canonical_chapter_orders(&chronicle, &emitted, &idx_map, &folded, &mut docs);
        assert_eq!(docs[1].details["order_in_chapter"], json!(1));
        assert_eq!(docs[2].details["order_in_chapter"], json!(2));
        assert_eq!(docs[0].details["order_in_chapter"], json!(3));
    }

    #[test]
    fn raid_missions_attach_right_after_anchor_in_subgraph_order() {
        let subgraph_mms = vec![1_054_500, 1_054_502, 1_054_503, 1_054_506];
        let mm_chapter = HashMap::from([
            (1_054_500, 105_008),
            (1_054_501, 105_008),
            (1_054_502, 105_008),
            (1_054_503, 105_008),
            (1_054_504, 105_008),
            (1_054_506, 105_008),
        ]);
        let middle_packs = HashMap::new();
        let raid_missions_by_anchor =
            HashMap::from([(1_054_500, vec![1_054_501]), (1_054_503, vec![1_054_504])]);
        let mut seen = HashSet::new();
        let mut ordered = Vec::new();

        expand_subgraph_missions(
            &subgraph_mms,
            105_008,
            &mm_chapter,
            &middle_packs,
            &raid_missions_by_anchor,
            &mut seen,
            &mut ordered,
        );

        assert_eq!(
            ordered,
            vec![
                1_054_500, 1_054_501, 1_054_502, 1_054_503, 1_054_504, 1_054_506
            ]
        );
    }

    #[test]
    fn objectives_only_siblings_fold_into_dialogue_mission() {
        let mk = |mm_id: u64,
                  title: &str,
                  dialogue_mode: &'static str,
                  header: &[&str],
                  objs: &[&str],
                  sub: u64,
                  hash: u64,
                  src: &str| PendingMissionDoc {
            mm_id,
            mtype_str: "finality",
            mtype_code: MAIN_MISSION_TYPE_MAIN,
            msub_type_code: MAIN_MISSION_SUBTYPE_ENDMOST,
            chapter_id: 104_009,
            world_id: 401,
            title: title.to_owned(),
            dialogue_mode,
            header_blocks: header.iter().map(|s| (*s).to_owned()).collect(),
            obj_lines: objs.iter().map(|s| (*s).to_owned()).collect(),
            remaining_summaries: Vec::new(),
            scene_blocks: if dialogue_mode == "objectives_only" {
                Vec::new()
            } else {
                vec![format!("Dialogue {mm_id}")]
            },
            sub_ids: BTreeSet::from([sub]),
            perf_ids: BTreeSet::new(),
            cast_names: BTreeSet::new(),
            choice_cnt: 0,
            source_files: BTreeSet::from([src.to_owned()]),
            doc_hashes: BTreeSet::from([hash]),
            details: serde_json::Map::new(),
            primary_ids: json!({ "main_mission_id": mm_id, "chapter_id": 104_009 }),
            merged_mission_ids: BTreeSet::new(),
        };

        let mut pending = vec![
            mk(
                1_033_800,
                "Omen",
                "objectives_only",
                &["ChapDesc", "EndmostExtra"],
                &["ObjA", "ObjB"],
                103_380_001,
                100,
                "EndmostChronicle.bytes",
            ),
            mk(
                1_033_806,
                "Omen",
                "mixed",
                &["ChapDesc"],
                &["ObjA"],
                103_380_601,
                200,
                "MainMission.bytes",
            ),
            mk(
                1_033_807,
                "Dawn",
                "mixed",
                &["ChapDesc"],
                &["ObjC"],
                103_380_701,
                300,
                "MainMission.bytes",
            ),
            mk(
                1_033_809,
                "Dawn",
                "objectives_only",
                &["ChapDesc"],
                &["ObjD"],
                103_380_901,
                400,
                "SubMission.bytes",
            ),
        ];

        let folded = consolidate_objectives_only_siblings(&mut pending, &HashMap::new());
        assert_eq!(folded.get(&1_033_800), Some(&1_033_806));
        assert_eq!(folded.get(&1_033_809), Some(&1_033_807));
        assert_eq!(pending.len(), 2);

        let m6 = &pending[0];
        assert_eq!(m6.mm_id, 1_033_806);
        assert_eq!(m6.header_blocks, vec!["ChapDesc", "EndmostExtra"]);
        assert_eq!(m6.obj_lines, vec!["ObjA", "ObjB"]);
        assert_eq!(m6.sub_ids, BTreeSet::from([103_380_001, 103_380_601]));
        assert_eq!(m6.doc_hashes, BTreeSet::from([100, 200]));
        assert!(m6.source_files.contains("EndmostChronicle.bytes"));
        assert_eq!(m6.merged_mission_ids, BTreeSet::from([1_033_800]));

        let m7 = &pending[1];
        assert_eq!(m7.mm_id, 1_033_807);
        assert_eq!(m7.obj_lines, vec!["ObjC", "ObjD"]);
        assert_eq!(m7.merged_mission_ids, BTreeSet::from([1_033_809]));
    }

    #[test]
    fn high_overlap_scene_emits_only_novel_lines_and_dedups_options() {
        let mut emitted_sids = HashSet::new();
        let mut emitted_non_sid = HashSet::new();
        let mut emitted_options = HashSet::new();

        let mut act1: Vec<SceneItem> = (1..=10)
            .map(|i| SceneItem::speech(Some(1000 + i), format!("Speaker: Line {i}")))
            .collect();
        act1.push(SceneItem::option(Some(1101), "- Option A".to_owned()));
        act1.push(SceneItem::option(Some(1102), "- Option B".to_owned()));
        let out1 = filter_high_overlap_scene(
            &act1,
            &mut emitted_sids,
            &mut emitted_non_sid,
            &mut emitted_options,
        );
        assert_eq!(out1.len(), 12);

        // Act 2 shares 9/10 speech SIDs (90% >= 70%), repeats the same options under different
        // SIDs, and adds 1 novel greeting line -> emits only the novel greeting line.
        let mut act2: Vec<SceneItem> = (2..=10)
            .map(|i| SceneItem::speech(Some(1000 + i), format!("Speaker: Line {i}")))
            .collect();
        act2.push(SceneItem::option(Some(2101), "- Option A".to_owned()));
        act2.push(SceneItem::option(Some(2102), "- Option B".to_owned()));
        act2.push(SceneItem::speech(
            Some(2001),
            "Speaker: Repeat greeting".to_owned(),
        ));
        let out2 = filter_high_overlap_scene(
            &act2,
            &mut emitted_sids,
            &mut emitted_non_sid,
            &mut emitted_options,
        );
        assert_eq!(out2, vec!["Speaker: Repeat greeting".to_owned()]);
        assert!(emitted_sids.contains(&2001));
        assert!(emitted_sids.contains(&2101));

        // High-overlap scene with 0 novel speech lines and only repeated/orphaned options
        // (even with fresh option SIDs, like DS103410103) -> suppressed completely.
        let repeat_orphaned = vec![
            SceneItem::speech(Some(1002), "Speaker: Line 2".to_owned()),
            SceneItem::speech(Some(1003), "Speaker: Line 3".to_owned()),
            SceneItem::option(Some(2201), "- Option A".to_owned()),
            SceneItem::option(Some(2202), "- Option B".to_owned()),
            SceneItem::option(Some(2203), "- Orphaned novel option".to_owned()),
        ];
        let orphaned_out = filter_high_overlap_scene(
            &repeat_orphaned,
            &mut emitted_sids,
            &mut emitted_non_sid,
            &mut emitted_options,
        );
        assert_eq!(orphaned_out, Vec::<String>::new());

        // Option-only duplicate scene (no speech lines, all option texts already emitted) -> empty.
        let options_only = vec![
            SceneItem::option(Some(2301), "- Option A".to_owned()),
            SceneItem::option(Some(2302), "- Option B".to_owned()),
        ];
        let options_only_out = filter_high_overlap_scene(
            &options_only,
            &mut emitted_sids,
            &mut emitted_non_sid,
            &mut emitted_options,
        );
        assert_eq!(options_only_out, Vec::<String>::new());

        // Act 3 with < 70% speech overlap (1/5 = 20%) is emitted in full, while consecutive
        // duplicate option pairs (like DS103410133) collapse cleanly without dropping later
        // choice blocks separated by dialogue.
        let act3 = vec![
            SceneItem::speech(Some(1001), "Speaker: Line 1".to_owned()),
            SceneItem::speech(Some(3001), "Speaker: Fresh 1".to_owned()),
            SceneItem::option(Some(3101), "- Got it.".to_owned()),
            SceneItem::option(Some(3102), "- What if not?".to_owned()),
            SceneItem::option(Some(3101), "- Got it.".to_owned()),
            SceneItem::option(Some(3102), "- What if not?".to_owned()),
            SceneItem::speech(Some(3002), "Speaker: Fresh 2".to_owned()),
            SceneItem::option(Some(3103), "- Got it.".to_owned()),
            SceneItem::speech(Some(3003), "Speaker: Fresh 3".to_owned()),
            SceneItem::speech(Some(3004), "Speaker: Fresh 4".to_owned()),
        ];
        let out3 = filter_high_overlap_scene(
            &act3,
            &mut emitted_sids,
            &mut emitted_non_sid,
            &mut emitted_options,
        );
        assert_eq!(
            out3,
            vec![
                "Speaker: Line 1",
                "Speaker: Fresh 1",
                "- Got it.",
                "- What if not?",
                "Speaker: Fresh 2",
                "- Got it.",
                "Speaker: Fresh 3",
                "Speaker: Fresh 4",
            ]
        );
    }

    #[test]
    fn parse_plane_floor_group_from_npc_dialogue_and_srg_paths() {
        assert_eq!(
            parse_plane_floor_group_from_path(
                "BakedConfig/Config/Level/NPCDialogue/P10304/F10304001_G124/DialogueMain_F10304001_G124_N400001_Peace.bytes"
            ),
            Some((10_304, Some(10_304_001), Some(124)))
        );
        assert_eq!(
            parse_plane_floor_group_from_path(
                "BakedConfig/Config/LevelOutput/SharedRuntimeGroup/Groups_P10304_F10304001/LevelGroup_P10304_F10304001_G129.bytes"
            ),
            Some((10_304, Some(10_304_001), Some(129)))
        );
        assert_eq!(
            parse_plane_floor_group_from_path("BakedConfig/Config/Level/Mission/1000101/Act.bytes"),
            None
        );
    }
}
