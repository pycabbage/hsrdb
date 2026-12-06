//! Category 2: `conversations/` — World floor out-of-story NPC/prop/municipal/crowd-bubble/
//! heart-dial dialogues (`conversations/world/{plane_id}_{floor_id}.txt`), cleanly grouped
//! floorless dialogues (`conversations/groups/{group}.txt`), and `conversations/npc_directory.txt`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use hsr_designdata::{Value, infer_config_root_type};
use hsr_text::text_hash64;
use rayon::prelude::*;
use serde_json::json;

use crate::context::{LangContext, value_to_text_hash64};
use crate::error::ExtractError;
use crate::model::{Category, Document};
use crate::repo::GameDataRepo;

/// Direct integer field names carrying `TalkSentenceID`s in `B1`/`B6` level graphs.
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

/// Astral Express `PlaneID` for `Config/Level/NPC/Spacetrain/` configs.
const PLANE_SPACETRAIN: u64 = 10_000;

/// `B1` config path prefixes owned by `conversations/`.
const CONVERSATION_B1_PREFIXES: &[(&str, FloorSourceKind)] = &[
    ("Config/Level/NPCDialogue/", FloorSourceKind::NpcDialogue),
    ("Config/Level/PropDialogue/", FloorSourceKind::PropDialogue),
    ("Config/Level/CrowdBubble/", FloorSourceKind::CrowdBubble),
    (
        "Config/Level/MunicipalChatConfig/",
        FloorSourceKind::MunicipalChat,
    ),
    ("Config/LevelOutput/HeartDial/", FloorSourceKind::HeartDial),
    (
        "Config/LevelOutput/RuntimeFloor/",
        FloorSourceKind::LevelInteraction,
    ),
    (
        "Config/LevelOutput/SharedRuntimeGroup/",
        FloorSourceKind::LevelInteraction,
    ),
    (
        "Config/Level/GroupGraph/",
        FloorSourceKind::LevelInteraction,
    ),
    (
        "Config/Level/SubLevelGraph/",
        FloorSourceKind::LevelInteraction,
    ),
    (
        "Config/Level/LevelInstanceGraph/",
        FloorSourceKind::LevelInteraction,
    ),
    ("Config/Level/NPC/", FloorSourceKind::LevelInteraction),
    ("Config/Level/Maze/", FloorSourceKind::LevelInteraction),
    ("Config/Level/Props/", FloorSourceKind::LevelInteraction),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum FloorSourceKind {
    NpcDialogue,
    PropDialogue,
    CrowdBubble,
    MunicipalChat,
    HeartDial,
    LevelInteraction,
}

impl FloorSourceKind {
    const fn json_key(self) -> &'static str {
        match self {
            Self::NpcDialogue => "npc_dialogue",
            Self::PropDialogue => "prop_dialogue",
            Self::CrowdBubble => "crowd_bubble",
            Self::MunicipalChat => "municipal_chat",
            Self::HeartDial => "heart_dial",
            Self::LevelInteraction => "level_interaction",
        }
    }
}

#[derive(Debug, Clone)]
enum ConvEvent {
    Talk(u32),
    OptionGroup(Vec<ConvOption>),
    TextHash(u64),
}

#[derive(Debug, Clone)]
struct ConvOption {
    sentence_id: Option<u32>,
    text_hash64: Option<u64>,
}

type FloorInteractEntry = (u64, String);

#[derive(Debug, Clone)]
struct ExtractedFloorConfig {
    floor_key: Option<(u64, u64)>,
    kind: FloorSourceKind,
    baked_path: String,
    events: Vec<ConvEvent>,
}

/// Verified plane/floor routing indices built from `MazePlane` (+LD) and `MazeFloor` (+LD).
struct FloorIndex {
    valid_planes: HashSet<u64>,
    floor_to_plane: HashMap<u64, u64>,
    plane_to_start_floor: HashMap<u64, u64>,
}

impl FloorIndex {
    fn build(planes_by_id: &HashMap<u64, &Value>, floors_by_id: &HashMap<u64, &Value>) -> Self {
        let valid_planes: HashSet<u64> = planes_by_id.keys().copied().collect();
        let mut floor_to_plane: HashMap<u64, u64> = HashMap::with_capacity(floors_by_id.len());
        let mut plane_to_start_floor: HashMap<u64, u64> =
            HashMap::with_capacity(planes_by_id.len());

        let mut sorted_planes: Vec<(u64, &Value)> = planes_by_id
            .iter()
            .map(|(&pid, &prow)| (pid, prow))
            .collect();
        sorted_planes.sort_unstable_by_key(|&(pid, _)| pid);

        // Pass 1: StartFloorID (ascending plane_id; prefer plane_id == floor_id / 1000 if valid,
        // else lowest plane_id) so shared StartFloorIDs resolve identically across all runs/langs.
        for &(pid, prow) in &sorted_planes {
            if let Some(sfid) = prow
                .field("StartFloorID")
                .and_then(Value::as_u64)
                .filter(|&id| id != 0)
            {
                plane_to_start_floor.insert(pid, sfid);
                let preferred = sfid / 1000;
                let target_pid = if valid_planes.contains(&preferred) {
                    preferred
                } else {
                    pid
                };
                floor_to_plane.entry(sfid).or_insert(target_pid);
            }
        }

        // Pass 2: FloorIDList (ascending plane_id; same deterministic plane preference).
        for &(pid, prow) in &sorted_planes {
            if let Some(list) = prow.field("FloorIDList").and_then(Value::as_list) {
                for item in list {
                    if let Some(fid) = item.as_u64().filter(|&id| id != 0) {
                        let preferred = fid / 1000;
                        let target_pid = if valid_planes.contains(&preferred) {
                            preferred
                        } else {
                            pid
                        };
                        floor_to_plane.entry(fid).or_insert(target_pid);
                        plane_to_start_floor.entry(pid).or_insert(fid);
                    }
                }
            }
        }

        // Pass 3: MazeFloor fallback (ascending floor_id).
        let mut sorted_floors: Vec<(u64, &Value)> = floors_by_id
            .iter()
            .map(|(&fid, &frow)| (fid, frow))
            .collect();
        sorted_floors.sort_unstable_by_key(|&(fid, _)| fid);
        for (fid, frow) in sorted_floors {
            if let Some(pid) = frow
                .field("PlaneID")
                .and_then(Value::as_u64)
                .filter(|id| valid_planes.contains(id))
            {
                floor_to_plane.entry(fid).or_insert(pid);
                plane_to_start_floor.entry(pid).or_insert(fid);
            } else {
                let derived = fid / 1000;
                if valid_planes.contains(&derived) {
                    floor_to_plane.entry(fid).or_insert(derived);
                    plane_to_start_floor.entry(derived).or_insert(fid);
                }
            }
        }

        Self {
            valid_planes,
            floor_to_plane,
            plane_to_start_floor,
        }
    }

    fn resolve_floor_id(&self, fid: u64) -> (u64, u64) {
        let pid = self.floor_to_plane.get(&fid).copied().unwrap_or(fid / 1000);
        (pid, fid)
    }
}

/// Extracts all structured documents for `conversations/`.
///
/// Outputs:
/// - `conversations/world/{plane_id}_{floor_id}.txt`
/// - `conversations/groups/{group_slug}.txt` (cleanly sharded floorless dialogues)
/// - `conversations/npc_directory.txt`
#[allow(clippy::too_many_lines)]
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    claim_conversation_tables(ctx);

    let repo = ctx.repo();

    // Read-only lookups for plane/floor names and TalkSentenceConfig (owned by world/ & stories/)
    let planes_by_id = index_u64_table(&repo.rows_with_ld("MazePlane"), "PlaneID");
    let floors_by_id = index_u64_table(&repo.rows_with_ld("MazeFloor"), "FloorID");
    let floor_idx = FloorIndex::build(&planes_by_id, &floors_by_id);
    let talk_map = build_talk_sentence_index(repo);

    // 1. Decode all conversation B1 configs in parallel without contending on the shared AST cache
    let extracted_configs = scan_conversation_b1_configs(ctx, &talk_map, &floor_idx);

    // Partition B1 configs into real floors vs cleanly grouped floorless buckets
    let mut by_floor: BTreeMap<(u64, u64), Vec<ExtractedFloorConfig>> = BTreeMap::new();
    let mut by_group: BTreeMap<String, Vec<ExtractedFloorConfig>> = BTreeMap::new();
    for cfg in extracted_configs {
        if let Some(fk) = cfg.floor_key {
            by_floor.entry(fk).or_default().push(cfg);
        } else {
            let slug = floorless_group_slug(&cfg.baked_path, cfg.kind);
            by_group.entry(slug).or_default().push(cfg);
        }
    }
    for cfgs in by_floor.values_mut() {
        cfgs.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.baked_path.cmp(&b.baked_path))
        });
    }
    for cfgs in by_group.values_mut() {
        cfgs.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.baked_path.cmp(&b.baked_path))
        });
    }

    // 2. Group DialogueNPC / DialogueProp / DialogueGroup InteractTitle by floor (via ActPath)
    let mut interact_by_floor: BTreeMap<(u64, u64), Vec<FloorInteractEntry>> = BTreeMap::new();
    let mut unattached_interacts: Vec<FloorInteractEntry> = Vec::new();
    for stem in ["DialogueNPC", "DialogueProp", "DialogueGroup"] {
        let Some(tbl) = repo.table(stem) else {
            continue;
        };
        for row in &tbl.rows {
            let Some(h64) = row
                .field("InteractTitle")
                .and_then(value_to_text_hash64)
                .filter(|&h| ctx.textmap().get(h).is_some())
            else {
                continue;
            };
            let act_path = row
                .field("ActPath")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(fk) = extract_floor_key(act_path, &floor_idx) {
                interact_by_floor
                    .entry(fk)
                    .or_default()
                    .push((h64, tbl.baked_path.clone()));
                by_floor.entry(fk).or_default();
            } else {
                unattached_interacts.push((h64, tbl.baked_path.clone()));
            }
        }
    }

    // 3. Group HeartDialTalk by FloorIDList
    let mut heart_dial_by_floor: BTreeMap<(u64, u64), Vec<(u64, &Value)>> = BTreeMap::new();
    let mut floorless_heart_dial: Vec<(u64, &Value)> = Vec::new();
    for row in repo.rows("HeartDialTalk") {
        let id = row.field("ID").and_then(Value::as_u64).unwrap_or(0);
        let target_floors: Vec<u64> = row
            .field("FloorIDList")
            .and_then(Value::as_list)
            .map(|l| l.iter().filter_map(Value::as_u64).collect())
            .unwrap_or_default();
        if target_floors.is_empty() {
            floorless_heart_dial.push((id, row));
        } else {
            for fid in target_floors {
                let fk = floor_idx.resolve_floor_id(fid);
                heart_dial_by_floor.entry(fk).or_default().push((id, row));
                by_floor.entry(fk).or_default();
            }
        }
    }
    for rows in heart_dial_by_floor.values_mut() {
        rows.sort_by_key(|(id, _)| *id);
    }
    floorless_heart_dial.sort_by_key(|(id, _)| *id);

    // 4. Emit per-floor world documents first so we track all emitted TalkSentenceIDs
    let mut docs: Vec<Document> = Vec::with_capacity(by_floor.len() + by_group.len() + 8);
    let mut emitted_sids: HashSet<u32> = HashSet::new();

    for (&fk, cfgs) in &by_floor {
        let (plane_id, floor_id) = fk;
        let hd_rows = heart_dial_by_floor.get(&fk).map_or(&[][..], Vec::as_slice);
        let interacts = interact_by_floor.get(&fk).map_or(&[][..], Vec::as_slice);

        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        let mut speakers: BTreeSet<String> = BTreeSet::new();
        let mut source_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut talk_cnt = 0usize;
        let mut used_talk_table = false;

        let mut blocks: Vec<String> = Vec::new();

        // Render B1 configs for this floor
        render_floor_configs(
            ctx,
            cfgs,
            &talk_map,
            &mut doc_hashes,
            &mut source_files,
            &mut speakers,
            &mut source_counts,
            &mut emitted_sids,
            &mut talk_cnt,
            &mut used_talk_table,
            &mut blocks,
        );

        // Render HeartDialTalk entries for this floor
        if !hd_rows.is_empty() {
            let mut hd_lines: Vec<String> = Vec::new();
            for &(_, row) in hd_rows {
                if let Some(txt) = ctx
                    .resolve_field(row, "SDFText", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                {
                    hd_lines.push(txt);
                }
            }
            if !hd_lines.is_empty() {
                if let Some(p) = repo.baked_path("HeartDialTalk") {
                    source_files.insert(p.to_owned());
                }
                *source_counts.entry("heart_dial").or_insert(0) += hd_lines.len();
                blocks.push(hd_lines.join("\n"));
            }
        }

        // Render floor DialogueNPC / DialogueProp interact prompts
        if !interacts.is_empty() {
            let mut seen_prompts: BTreeSet<String> = BTreeSet::new();
            let mut prompt_lines: Vec<String> = Vec::new();
            for (h64, src) in interacts {
                if let Some(txt) = ctx
                    .resolve_hash(*h64, &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                {
                    source_files.insert(src.clone());
                    if seen_prompts.insert(txt.clone()) {
                        prompt_lines.push(txt);
                    }
                }
            }
            if !prompt_lines.is_empty() {
                blocks.push(prompt_lines.join("\n"));
            }
        }

        if blocks.is_empty() {
            continue;
        }
        let body = blocks.join("\n\n");
        if body.trim().is_empty() {
            continue;
        }

        // Resolve real in-game plane/floor title strictly for .txt.metadata.json
        let plane_row = planes_by_id.get(&plane_id).copied();
        let floor_row = floors_by_id.get(&floor_id).copied();
        let plane_name = plane_row
            .map(|r| ctx.resolve_title_field(r, "PlaneName", &mut doc_hashes))
            .unwrap_or_default();
        let floor_name = floor_row
            .map(|r| ctx.resolve_title_field(r, "FloorName", &mut doc_hashes))
            .unwrap_or_default();
        let world_id = plane_row.and_then(|r| r.field("WorldID").and_then(Value::as_u64));
        if plane_row.is_some() {
            for p in repo.baked_paths_with_ld("MazePlane") {
                source_files.insert(p.to_owned());
            }
        }
        if floor_row.is_some() {
            for p in repo.baked_paths_with_ld("MazeFloor") {
                source_files.insert(p.to_owned());
            }
        }
        if used_talk_table && let Some(p) = repo.baked_path("TalkSentenceConfig") {
            source_files.insert(p.to_owned());
        }

        let title = build_floor_title(&plane_name, &floor_name);

        let doc = Document::new(
            format!("conversations/world/{plane_id}_{floor_id}"),
            Category::Conversations,
            "world",
            title,
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "plane_id": plane_id, "floor_id": floor_id }))
        .with_details(json!({
            "plane_id": plane_id,
            "floor_id": floor_id,
            "plane_name": plane_name,
            "floor_name": floor_name,
            "world_id": world_id,
            "speakers": speakers.into_iter().collect::<Vec<_>>(),
            "sources": source_counts,
            "talk_sentence_count": talk_cnt,
        }));

        docs.push(doc);
    }

    // 5. Emit cleanly sharded floorless dialogue group documents (`conversations/groups/{slug}.txt`)
    for (group_slug, cfgs) in &by_group {
        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        let mut speakers: BTreeSet<String> = BTreeSet::new();
        let mut source_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut talk_cnt = 0usize;
        let mut used_talk_table = false;
        let mut blocks: Vec<String> = Vec::new();

        render_floor_configs(
            ctx,
            cfgs,
            &talk_map,
            &mut doc_hashes,
            &mut source_files,
            &mut speakers,
            &mut source_counts,
            &mut emitted_sids,
            &mut talk_cnt,
            &mut used_talk_table,
            &mut blocks,
        );

        if blocks.is_empty() || doc_hashes.is_empty() {
            continue;
        }
        let body = blocks.join("\n\n");
        if body.trim().is_empty() {
            continue;
        }
        if used_talk_table && let Some(p) = repo.baked_path("TalkSentenceConfig") {
            source_files.insert(p.to_owned());
        }

        let doc = Document::new(
            format!("conversations/groups/{group_slug}"),
            Category::Conversations,
            "groups",
            "",
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "group": group_slug }))
        .with_details(json!({
            "plane_id": null,
            "floor_id": null,
            "plane_name": "",
            "floor_name": "",
            "world_id": null,
            "group": group_slug,
            "speakers": speakers.into_iter().collect::<Vec<_>>(),
            "sources": source_counts,
            "talk_sentence_count": talk_cnt,
        }));

        docs.push(doc);
    }

    // 6. Emit dedicated small group docs for floorless HeartDial, InclinationText, VisitorBehaviorConfig
    docs.extend(build_extra_conversation_group_docs(
        ctx,
        &talk_map,
        &floorless_heart_dial,
        &mut emitted_sids,
    ));

    // 7. Build clean conversations/npc_directory.txt
    if let Some(npc_doc) = build_npc_directory(ctx, &unattached_interacts) {
        docs.push(npc_doc);
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

#[allow(clippy::too_many_arguments)]
fn render_floor_configs(
    ctx: &LangContext<'_>,
    cfgs: &[ExtractedFloorConfig],
    talk_map: &HashMap<u32, (u64, u64)>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
    speakers: &mut BTreeSet<String>,
    source_counts: &mut BTreeMap<&'static str, usize>,
    emitted_sids: &mut HashSet<u32>,
    talk_cnt: &mut usize,
    used_talk_table: &mut bool,
    blocks: &mut Vec<String>,
) {
    for cfg in cfgs {
        let mut scene_lines: Vec<String> = Vec::new();
        let mut local_seen_sids: HashSet<u32> = HashSet::new();
        let mut local_seen_hashes: HashSet<u64> = HashSet::new();

        for ev in &cfg.events {
            match ev {
                ConvEvent::Talk(sid) => {
                    if !local_seen_sids.insert(*sid) {
                        continue;
                    }
                    if let Some(line) = render_talk_line(ctx, talk_map, *sid, doc_hashes, speakers)
                    {
                        scene_lines.push(line);
                        emitted_sids.insert(*sid);
                        *used_talk_table = true;
                        *talk_cnt += 1;
                    }
                }
                ConvEvent::OptionGroup(opts) => {
                    for opt in opts {
                        let mut otxt = String::new();
                        if let Some(osid) = opt.sentence_id
                            && let Some(&(_, text_h64)) = talk_map.get(&osid)
                            && let Some(s) = ctx.resolve_hash(text_h64, doc_hashes)
                        {
                            let trimmed = s.trim();
                            if !trimmed.is_empty() {
                                trimmed.clone_into(&mut otxt);
                                emitted_sids.insert(osid);
                                *used_talk_table = true;
                            }
                        }
                        if otxt.is_empty()
                            && let Some(h64) = opt.text_hash64
                            && let Some(s) = ctx.resolve_hash(h64, doc_hashes)
                        {
                            s.trim().clone_into(&mut otxt);
                        }
                        if !otxt.is_empty() {
                            scene_lines.push(format!("- {otxt}"));
                        }
                    }
                }
                ConvEvent::TextHash(h64) => {
                    if !local_seen_hashes.insert(*h64) {
                        continue;
                    }
                    if let Some(s) = ctx.resolve_hash(*h64, doc_hashes) {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            scene_lines.push(trimmed.to_owned());
                        }
                    }
                }
            }
        }

        if !scene_lines.is_empty() {
            source_files.insert(cfg.baked_path.clone());
            *source_counts.entry(cfg.kind.json_key()).or_insert(0) += 1;
            blocks.push(scene_lines.join("\n"));
        }
    }
}

#[allow(clippy::too_many_lines)]
fn build_extra_conversation_group_docs(
    ctx: &LangContext<'_>,
    talk_map: &HashMap<u32, (u64, u64)>,
    floorless_heart_dial: &[(u64, &Value)],
    emitted_sids: &mut HashSet<u32>,
) -> Vec<Document> {
    let repo = ctx.repo();
    let mut docs: Vec<Document> = Vec::new();

    // 1. HeartDial (floorless HeartDialTalk + HeartDialDialogue ControlTalkList)
    {
        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        let mut speakers: BTreeSet<String> = BTreeSet::new();
        let mut blocks: Vec<String> = Vec::new();
        let mut talk_cnt = 0usize;
        let mut used_talk = false;

        let mut hd_lines: Vec<String> = Vec::new();
        for &(_, row) in floorless_heart_dial {
            if let Some(txt) = ctx
                .resolve_field(row, "SDFText", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                hd_lines.push(txt);
            }
        }
        if !hd_lines.is_empty() {
            if let Some(p) = repo.baked_path("HeartDialTalk") {
                source_files.insert(p.to_owned());
            }
            blocks.push(hd_lines.join("\n"));
        }

        let mut ctrl_sids: BTreeSet<u32> = BTreeSet::new();
        for row in repo.rows("HeartDialDialogue") {
            if let Some(list) = row.field("ControlTalkList").and_then(Value::as_list) {
                for sid in list.iter().filter_map(Value::as_u64) {
                    if let Ok(sid32) = u32::try_from(sid)
                        && talk_map.contains_key(&sid32)
                    {
                        ctrl_sids.insert(sid32);
                    }
                }
            }
        }
        let mut ctrl_lines: Vec<String> = Vec::new();
        for sid in ctrl_sids {
            if emitted_sids.contains(&sid) {
                continue;
            }
            if let Some(line) = render_talk_line(ctx, talk_map, sid, &mut doc_hashes, &mut speakers)
            {
                ctrl_lines.push(line);
                emitted_sids.insert(sid);
                used_talk = true;
                talk_cnt += 1;
            }
        }
        if !ctrl_lines.is_empty() {
            if let Some(p) = repo.baked_path("HeartDialDialogue") {
                source_files.insert(p.to_owned());
            }
            blocks.push(ctrl_lines.join("\n"));
        }

        if !blocks.is_empty() && !doc_hashes.is_empty() {
            if used_talk && let Some(p) = repo.baked_path("TalkSentenceConfig") {
                source_files.insert(p.to_owned());
            }
            docs.push(
                Document::new(
                    "conversations/groups/heart_dial_control",
                    Category::Conversations,
                    "groups",
                    "",
                    blocks.join("\n\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "group": "heart_dial_control" }))
                .with_details(json!({
                    "plane_id": null,
                    "floor_id": null,
                    "plane_name": "",
                    "floor_name": "",
                    "world_id": null,
                    "group": "heart_dial_control",
                    "speakers": speakers.into_iter().collect::<Vec<_>>(),
                    "sources": { "heart_dial": talk_cnt + hd_lines.len() },
                    "talk_sentence_count": talk_cnt,
                })),
            );
        }
    }

    // 2. InclinationText & VisitorBehaviorConfig
    for (slug, table_name, field_name) in [
        ("inclination_lines", "InclinationText", "TalkSentenceID"),
        (
            "visitor_bubbles",
            "VisitorBehaviorConfig",
            "NpcBubbleTalkSentenceID",
        ),
    ] {
        let mut sids: BTreeSet<u32> = BTreeSet::new();
        for row in repo.rows(table_name) {
            if let Some(sid) = row.field(field_name).and_then(Value::as_u64)
                && let Ok(sid32) = u32::try_from(sid)
                && talk_map.contains_key(&sid32)
            {
                sids.insert(sid32);
            }
        }
        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut speakers: BTreeSet<String> = BTreeSet::new();
        let mut lines: Vec<String> = Vec::new();
        for sid in sids {
            if emitted_sids.contains(&sid) {
                continue;
            }
            if let Some(line) = render_talk_line(ctx, talk_map, sid, &mut doc_hashes, &mut speakers)
            {
                lines.push(line);
                emitted_sids.insert(sid);
            }
        }
        if lines.is_empty() || doc_hashes.is_empty() {
            continue;
        }
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        if let Some(p) = repo.baked_path(table_name) {
            source_files.insert(p.to_owned());
        }
        if let Some(p) = repo.baked_path("TalkSentenceConfig") {
            source_files.insert(p.to_owned());
        }
        let talk_cnt = lines.len();
        docs.push(
            Document::new(
                format!("conversations/groups/{slug}"),
                Category::Conversations,
                "groups",
                "",
                lines.join("\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "group": slug }))
            .with_details(json!({
                "plane_id": null,
                "floor_id": null,
                "plane_name": "",
                "floor_name": "",
                "world_id": null,
                "group": slug,
                "speakers": speakers.into_iter().collect::<Vec<_>>(),
                "sources": { slug: talk_cnt },
                "talk_sentence_count": talk_cnt,
            })),
        );
    }

    docs
}

/// Collects all `TalkSentenceID`s referenced by `conversations/` `B1` configs and Excel tables
/// (`HeartDialDialogue`, `InclinationText`, `VisitorBehaviorConfig`) so `stories/` omits them from
/// `stories/unattached/`.
#[must_use]
pub(crate) fn collect_owned_talk_sentence_ids(repo: &GameDataRepo<'_>) -> HashSet<u32> {
    let valid_sids: HashSet<u32> = repo
        .rows("TalkSentenceConfig")
        .iter()
        .filter_map(|r| r.field("TalkSentenceID").and_then(Value::as_u64))
        .filter(|&id| id != 0)
        .filter_map(|id| u32::try_from(id).ok())
        .collect();

    if valid_sids.is_empty() {
        return HashSet::new();
    }

    let mut candidate_paths: Vec<(&str, &'static str)> = Vec::new();
    let mut seen_paths: HashSet<&str> = HashSet::new();
    for &(prefix, _) in CONVERSATION_B1_PREFIXES {
        for path in repo.iter_paths_with_prefix(prefix) {
            if seen_paths.insert(path)
                && let Some(rt) = infer_config_root_type(path)
            {
                candidate_paths.push((path, rt));
            }
        }
    }

    let decoder = repo.decoder();
    let per_file: Vec<Vec<u32>> = candidate_paths
        .par_iter()
        .filter_map(|&(path, rt)| {
            let raw = repo.archive().get_by_path(path).ok()??;
            let val = decoder.decode_config_root(raw, rt).ok()?;
            let mut sids = Vec::new();
            collect_direct_sids(&val, &valid_sids, &mut sids);
            (!sids.is_empty()).then_some(sids)
        })
        .collect();

    let mut out: HashSet<u32> = HashSet::new();
    for batch in per_file {
        out.extend(batch);
    }

    // Excel-referenced conversation TalkSentenceIDs
    for row in repo.rows("HeartDialDialogue") {
        if let Some(list) = row.field("ControlTalkList").and_then(Value::as_list) {
            for sid in list.iter().filter_map(Value::as_u64) {
                if let Ok(sid32) = u32::try_from(sid)
                    && valid_sids.contains(&sid32)
                {
                    out.insert(sid32);
                }
            }
        }
    }
    for row in repo.rows("InclinationText") {
        if let Some(sid) = row.field("TalkSentenceID").and_then(Value::as_u64)
            && let Ok(sid32) = u32::try_from(sid)
            && valid_sids.contains(&sid32)
        {
            out.insert(sid32);
        }
    }
    for row in repo.rows("VisitorBehaviorConfig") {
        if let Some(sid) = row.field("NpcBubbleTalkSentenceID").and_then(Value::as_u64)
            && let Ok(sid32) = u32::try_from(sid)
            && valid_sids.contains(&sid32)
        {
            out.insert(sid32);
        }
    }

    out
}

fn claim_conversation_tables(ctx: &LangContext<'_>) {
    // Do NOT claim PerformanceSkip*, StoryAtlasTextmap, MazePlane*, MazeFloor*, or TalkSentenceConfig
    for stem in [
        "DialogueNPC",
        "DialogueProp",
        "DialogueGroup",
        "DialogueEvent",
        "DialogueCondition",
        "DialogueDynamicContent",
        "DialogueIcon",
        "HeartDialTalk",
        "HeartDialEmo",
        "HeartDialDialogue",
        "HeartDialScript",
        "HeartDialScriptCondition",
        "HeartDialBillboard",
        "HeartDialCondition",
        "HeartDialTraceConsume",
        "NPCMonsterData",
        "SpecialNPCData",
        "NPCConfig",
        "NPCOverrideData",
        "InclinationText",
        "VisitorBehaviorConfig",
    ] {
        ctx.claim_table(stem);
    }
    ctx.claim_table_with_ld("NPCData");
}

fn scan_conversation_b1_configs(
    ctx: &LangContext<'_>,
    talk_map: &HashMap<u32, (u64, u64)>,
    floor_idx: &FloorIndex,
) -> Vec<ExtractedFloorConfig> {
    let repo = ctx.repo();
    let textmap = ctx.textmap();

    let mut targets: Vec<(&str, FloorSourceKind, &'static str)> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for &(prefix, kind) in CONVERSATION_B1_PREFIXES {
        for path in repo.iter_paths_with_prefix(prefix) {
            if seen.insert(path)
                && let Some(rt) = infer_config_root_type(path)
            {
                targets.push((path, kind, rt));
            }
        }
    }

    let decoder = repo.decoder();
    targets
        .par_iter()
        .filter_map(|&(path, kind, rt)| {
            let raw = repo.archive().get_by_path(path).ok()??;
            let val = decoder.decode_config_root(raw, rt).ok()?;

            let mut events = Vec::new();
            let mut captured_sids: HashSet<u32> = HashSet::new();
            let mut captured_hashes: HashSet<u64> = HashSet::new();

            if rt == "RPG.GameCore.MunicipalChatConfig" {
                extract_municipal_chat_events(&val, talk_map, &mut events, &mut captured_sids);
            } else if rt == "RPG.GameCore.LevelGraphConfig" {
                extract_level_graph_events(
                    &val,
                    talk_map,
                    textmap,
                    &mut events,
                    &mut captured_sids,
                    &mut captured_hashes,
                );
            }

            // Catch any remaining direct TalkSentenceIDs or TextID / string-key hits in the AST
            collect_fallback_events(
                &val,
                talk_map,
                textmap,
                &mut events,
                &mut captured_sids,
                &mut captured_hashes,
            );

            if events.is_empty() {
                return None;
            }

            let floor_key = extract_floor_key(path, floor_idx);
            Some(ExtractedFloorConfig {
                floor_key,
                kind,
                baked_path: path.to_owned(),
                events,
            })
        })
        .collect()
}

fn extract_municipal_chat_events(
    val: &Value,
    talk_map: &HashMap<u32, (u64, u64)>,
    events: &mut Vec<ConvEvent>,
    captured_sids: &mut HashSet<u32>,
) {
    let Some(node_list) = val.field("NodeList").and_then(Value::as_list) else {
        return;
    };
    let mut nodes: HashMap<&str, &Value> = HashMap::with_capacity(node_list.len());
    for nd in node_list {
        if let Some(name) = nd.field("MunicipalNodeName").and_then(Value::as_str) {
            nodes.insert(name, nd);
        }
    }

    let mut visited: HashSet<&str> = HashSet::new();
    let mut cur = val.field("StartNodeName").and_then(Value::as_str);
    while let Some(name) = cur {
        if !visited.insert(name) {
            break;
        }
        let Some(&nd) = nodes.get(name) else {
            break;
        };
        emit_municipal_node(nd, talk_map, events, captured_sids);
        cur = nd
            .field("TransitionList")
            .and_then(Value::as_list)
            .and_then(|tr| tr.first())
            .and_then(|t| t.field("MunicipalNodeName"))
            .and_then(Value::as_str);
    }

    // Emit any remaining nodes not reached from StartNodeName
    for nd in node_list {
        let name = nd
            .field("MunicipalNodeName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !name.is_empty() && visited.contains(name) {
            continue;
        }
        emit_municipal_node(nd, talk_map, events, captured_sids);
    }
}

fn emit_municipal_node(
    nd: &Value,
    talk_map: &HashMap<u32, (u64, u64)>,
    events: &mut Vec<ConvEvent>,
    captured_sids: &mut HashSet<u32>,
) {
    if let Some(actions) = nd.field("ActionList").and_then(Value::as_list) {
        for act in actions {
            if let Some(sid) = act
                .field("TalkSentenceID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                && talk_map.contains_key(&sid)
                && captured_sids.insert(sid)
            {
                events.push(ConvEvent::Talk(sid));
            }
        }
    }
}

fn extract_level_graph_events(
    val: &Value,
    talk_map: &HashMap<u32, (u64, u64)>,
    textmap: &hsr_designdata::TextMap,
    events: &mut Vec<ConvEvent>,
    captured_sids: &mut HashSet<u32>,
    captured_hashes: &mut HashSet<u64>,
) {
    for seq_key in ["OnInitSequece", "OnStartSequece"] {
        if let Some(seqs) = val.field(seq_key).and_then(Value::as_list) {
            for seq in seqs {
                if let Some(tasks) = seq.field("TaskList").and_then(Value::as_list) {
                    walk_conv_tasks(
                        tasks,
                        talk_map,
                        textmap,
                        events,
                        captured_sids,
                        captured_hashes,
                        0,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_lines)]
fn walk_conv_tasks(
    tasks: &[Value],
    talk_map: &HashMap<u32, (u64, u64)>,
    textmap: &hsr_designdata::TextMap,
    events: &mut Vec<ConvEvent>,
    captured_sids: &mut HashSet<u32>,
    captured_hashes: &mut HashSet<u64>,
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
            "PlayAndWaitSimpleTalk"
            | "PlaySimpleTalk"
            | "PlayMissionTalk"
            | "PlayPenaconyEndmostSimpleTalk"
            | "PlayMusicRhythmTalk"
            | "SimpleTalkListConfig" => {
                if let Some(stl) = task.field("SimpleTalkList").and_then(Value::as_list) {
                    for it in stl {
                        for &k in &["TalkSentenceID", "TalkSentenceId", "SentenceID"] {
                            if let Some(sid) = it
                                .field(k)
                                .and_then(Value::as_u64)
                                .and_then(|v| u32::try_from(v).ok())
                                && talk_map.contains_key(&sid)
                                && captured_sids.insert(sid)
                            {
                                events.push(ConvEvent::Talk(sid));
                                break;
                            }
                        }
                    }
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
                        }
                        let tid = o
                            .field("OptionTextmapID")
                            .or_else(|| o.field("OptionText"))
                            .and_then(value_to_text_hash64)
                            .filter(|&h| textmap.get(h).is_some());
                        if let Some(h) = tid {
                            captured_hashes.insert(h);
                        }
                        if sid.is_some() || tid.is_some() {
                            parsed.push(ConvOption {
                                sentence_id: sid,
                                text_hash64: tid,
                            });
                        }
                    }
                    if !parsed.is_empty() {
                        events.push(ConvEvent::OptionGroup(parsed));
                    }
                }
            }
            "PerformanceTransition"
            | "PerformanceEndBlackText"
            | "PlayScreenTransfer"
            | "PlayMultiVoiceTalk"
            | "OpticalIllusionBubble" => {
                for &k in &["TalkSentenceID", "SentenceId", "SentenceID"] {
                    if let Some(sid) = task
                        .field(k)
                        .and_then(Value::as_u64)
                        .and_then(|v| u32::try_from(v).ok())
                        && talk_map.contains_key(&sid)
                        && captured_sids.insert(sid)
                    {
                        events.push(ConvEvent::Talk(sid));
                    }
                }
                if let Some(list) = task.field("TalkSentenceIDList").and_then(Value::as_list) {
                    for v in list {
                        if let Some(sid) = v.as_u64().and_then(|x| u32::try_from(x).ok())
                            && talk_map.contains_key(&sid)
                            && captured_sids.insert(sid)
                        {
                            events.push(ConvEvent::Talk(sid));
                        }
                    }
                }
            }
            "PlayNPCBubbleTalk" | "PlayNPCSingleBubbleTalk" => {
                if let Some(sid) = task
                    .field("TalkSentenceID")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    && talk_map.contains_key(&sid)
                    && captured_sids.insert(sid)
                {
                    events.push(ConvEvent::Talk(sid));
                }
                if let Some(list) = task.field("BubbleTalkInfoList").and_then(Value::as_list) {
                    for item in list {
                        if let Some(sid) = item
                            .field("TalkSentenceID")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            && talk_map.contains_key(&sid)
                            && captured_sids.insert(sid)
                        {
                            events.push(ConvEvent::Talk(sid));
                        }
                        if let Some(h64) = item
                            .field("ContentTextID")
                            .and_then(value_to_text_hash64)
                            .filter(|&h| textmap.get(h).is_some())
                            && captured_hashes.insert(h64)
                        {
                            events.push(ConvEvent::TextHash(h64));
                        }
                    }
                }
            }
            "AddMenuItem" | "AddMissionMenuItem" => {
                if let Some(h64) = task
                    .field("MenuItemTextID")
                    .and_then(value_to_text_hash64)
                    .filter(|&h| textmap.get(h).is_some())
                    && captured_hashes.insert(h64)
                {
                    events.push(ConvEvent::TextHash(h64));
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
                        events.push(ConvEvent::TextHash(h64));
                    }
                }
            }
            _ => {}
        }

        // Recurse into nested TaskConfig lists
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
                        walk_conv_tasks(
                            sub,
                            talk_map,
                            textmap,
                            events,
                            captured_sids,
                            captured_hashes,
                            depth + 1,
                        );
                    }
                } else if k == "Cases"
                    && let Some(cases) = v.as_list()
                {
                    for case_val in cases {
                        if let Some(sub) = case_val.field("TaskList").and_then(Value::as_list) {
                            walk_conv_tasks(
                                sub,
                                talk_map,
                                textmap,
                                events,
                                captured_sids,
                                captured_hashes,
                                depth + 1,
                            );
                        }
                    }
                }
            }
        }
    }
}

fn collect_fallback_events(
    val: &Value,
    talk_map: &HashMap<u32, (u64, u64)>,
    textmap: &hsr_designdata::TextMap,
    events: &mut Vec<ConvEvent>,
    captured_sids: &mut HashSet<u32>,
    captured_hashes: &mut HashSet<u64>,
) {
    match val {
        Value::TextId { hash64, .. } => {
            if *hash64 != 0 && textmap.get(*hash64).is_some() && captured_hashes.insert(*hash64) {
                events.push(ConvEvent::TextHash(*hash64));
            }
        }
        Value::Str(s) => {
            if s.len() >= 3 {
                let h64 = text_hash64(s);
                if textmap.get(h64).is_some() && captured_hashes.insert(h64) {
                    events.push(ConvEvent::TextHash(h64));
                }
            }
        }
        Value::List(items) => {
            for it in items {
                collect_fallback_events(
                    it,
                    talk_map,
                    textmap,
                    events,
                    captured_sids,
                    captured_hashes,
                );
            }
        }
        Value::Map(entries) => {
            for (k, v) in entries {
                collect_fallback_events(
                    k,
                    talk_map,
                    textmap,
                    events,
                    captured_sids,
                    captured_hashes,
                );
                collect_fallback_events(
                    v,
                    talk_map,
                    textmap,
                    events,
                    captured_sids,
                    captured_hashes,
                );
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
                    if captured_sids.insert(sid) {
                        events.push(ConvEvent::Talk(sid));
                    }
                    continue;
                }
                collect_fallback_events(
                    v,
                    talk_map,
                    textmap,
                    events,
                    captured_sids,
                    captured_hashes,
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

fn collect_direct_sids(val: &Value, valid_sids: &HashSet<u32>, out: &mut Vec<u32>) {
    match val {
        Value::List(items) => {
            for it in items {
                collect_direct_sids(it, valid_sids, out);
            }
        }
        Value::Map(entries) => {
            for (k, v) in entries {
                collect_direct_sids(k, valid_sids, out);
                collect_direct_sids(v, valid_sids, out);
            }
        }
        Value::Obj(fields) => {
            for (k, v) in fields {
                if k == "$type" || k == "$type_id" {
                    continue;
                }
                if DIRECT_SID_KEYS.contains(&k.as_str())
                    && let Some(sid) = v.as_u64().and_then(|x| u32::try_from(x).ok())
                    && valid_sids.contains(&sid)
                {
                    out.push(sid);
                    continue;
                }
                if k == "TalkSentenceIDList"
                    && let Some(list) = v.as_list()
                {
                    for item in list {
                        if let Some(sid) = item.as_u64().and_then(|x| u32::try_from(x).ok())
                            && valid_sids.contains(&sid)
                        {
                            out.push(sid);
                        }
                    }
                    continue;
                }
                collect_direct_sids(v, valid_sids, out);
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

#[allow(clippy::too_many_lines)]
fn build_npc_directory(
    ctx: &LangContext<'_>,
    unattached_interacts: &[FloorInteractEntry],
) -> Option<Document> {
    let repo = ctx.repo();
    let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
    let mut source_files: BTreeSet<String> = BTreeSet::new();
    let mut blocks: Vec<String> = Vec::new();

    // 1. NPCData (+LD)
    let mut npcs: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows_with_ld("NPCData") {
        if let Some(id) = row.field("ID").and_then(Value::as_u64) {
            npcs.insert(id, row);
        }
    }
    let mut npc_count = 0usize;
    if !npcs.is_empty() {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut lines = Vec::new();
        for (_, row) in npcs {
            let name = ctx
                .resolve_field(row, "DefaultNPCName", &mut doc_hashes)
                .unwrap_or_default()
                .trim()
                .to_owned();
            let title_str = ctx
                .resolve_field(row, "DefaultNPCTitle", &mut doc_hashes)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if name.is_empty() && title_str.is_empty() {
                continue;
            }
            npc_count += 1;
            let entry = if !name.is_empty() && !title_str.is_empty() {
                format!("{name} ({title_str})")
            } else if !name.is_empty() {
                name
            } else {
                title_str
            };
            if seen.insert(entry.clone()) {
                lines.push(entry);
            }
        }
        if !lines.is_empty() {
            for p in repo.baked_paths_with_ld("NPCData") {
                source_files.insert(p.to_owned());
            }
            blocks.push(lines.join("\n"));
        }
    }

    // 2. NPCMonsterData
    let mut monsters: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows("NPCMonsterData") {
        if let Some(id) = row.field("ID").and_then(Value::as_u64) {
            monsters.insert(id, row);
        }
    }
    let mut monster_count = 0usize;
    if !monsters.is_empty() {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut lines = Vec::new();
        for (_, row) in monsters {
            let name = ctx
                .resolve_field(row, "NPCName", &mut doc_hashes)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if !name.is_empty() {
                monster_count += 1;
                if seen.insert(name.clone()) {
                    lines.push(name);
                }
            }
        }
        if !lines.is_empty() {
            if let Some(p) = repo.baked_path("NPCMonsterData") {
                source_files.insert(p.to_owned());
            }
            blocks.push(lines.join("\n"));
        }
    }

    // 3. HeartDialEmo
    let mut emos: Vec<(i64, &Value)> = repo
        .rows("HeartDialEmo")
        .iter()
        .map(|r| (r.field("EmoType").and_then(Value::as_i64).unwrap_or(0), r))
        .collect();
    emos.sort_by_key(|(et, _)| *et);
    if !emos.is_empty() {
        let mut lines = Vec::new();
        for (_, row) in emos {
            if let Some(name) = ctx
                .resolve_field(row, "EmoName", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                lines.push(name);
            }
        }
        if !lines.is_empty() {
            if let Some(p) = repo.baked_path("HeartDialEmo") {
                source_files.insert(p.to_owned());
            }
            blocks.push(lines.join("\n"));
        }
    }

    // 4. Unattached DialogueNPC / DialogueProp interact prompts
    if !unattached_interacts.is_empty() {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut lines = Vec::new();
        for (h64, src) in unattached_interacts {
            if let Some(txt) = ctx
                .resolve_hash(*h64, &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                source_files.insert(src.clone());
                if seen.insert(txt.clone()) {
                    lines.push(txt);
                }
            }
        }
        if !lines.is_empty() {
            blocks.push(lines.join("\n"));
        }
    }

    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    Some(
        Document::new(
            "conversations/npc_directory",
            Category::Conversations,
            "npc_directory",
            "",
            blocks.join("\n\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "subsystem": "npc_directory" }))
        .with_details(json!({
            "plane_id": null,
            "floor_id": null,
            "plane_name": null,
            "floor_name": null,
            "world_id": null,
            "speakers": [],
            "sources": {
                "npc_data": npc_count,
                "npc_monster_data": monster_count,
            },
            "talk_sentence_count": 0,
        })),
    )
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
    doc_hashes: &mut BTreeSet<u64>,
    speakers: &mut BTreeSet<String>,
) -> Option<String> {
    let &(sp_h64, tx_h64) = talk_map.get(&sid)?;
    let sp = if sp_h64 != 0 {
        ctx.resolve_hash(sp_h64, doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned()
    } else {
        String::new()
    };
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

fn index_u64_table<'a>(rows: &[&'a Value], id_field: &str) -> HashMap<u64, &'a Value> {
    let mut map = HashMap::with_capacity(rows.len());
    for &row in rows {
        if let Some(id) = row.field(id_field).and_then(Value::as_u64) {
            map.insert(id, row);
        }
    }
    map
}

/// Builds a pure localized floor title strictly from `MazePlane.PlaneName` / `MazeFloor.FloorName`
/// (returning `""` if neither exists in `TextMap`).
fn build_floor_title(plane_name: &str, floor_name: &str) -> String {
    match (plane_name.is_empty(), floor_name.is_empty()) {
        (false, false) => {
            if plane_name == floor_name {
                floor_name.to_owned()
            } else {
                format!("{plane_name} - {floor_name}")
            }
        }
        (false, true) => plane_name.to_owned(),
        (true, false) => floor_name.to_owned(),
        (true, true) => String::new(),
    }
}

/// Extracts a verified `(plane_id, floor_id)` from a `B1` config path.
///
/// Crucially validates `P<digits>` tokens against `MazePlane` (`floor_idx.valid_planes`) and
/// resolves `FloorID -> MazeFloor.PlaneID` so 6-digit Prop `ConfigID`s like `P300001` are NEVER
/// misread as `PlaneID`s. Also resolves plane-only paths (`NPCDialogue/P10202/NPCAct/...`,
/// `Maze20133/...`, `NPC/Spacetrain/...`) to their plane's `StartFloorID`.
fn extract_floor_key(path: &str, floor_idx: &FloorIndex) -> Option<(u64, u64)> {
    let norm = path.replace('\\', "/");
    let bytes = norm.as_bytes();

    // 1. HeartDial_Floor_<digits>
    if let Some(pos) = norm.find("HeartDial_Floor_") {
        let rest = &norm[pos + "HeartDial_Floor_".len()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(fid) = digits.parse::<u64>()
            && fid >= 1000
        {
            return Some(floor_idx.resolve_floor_id(fid));
        }
    }

    // 2. CrowdBubble/<7..=9 digits>/
    if let Some(pos) = norm.find("CrowdBubble/") {
        let rest = &norm[pos + "CrowdBubble/".len()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if (7..=9).contains(&digits.len())
            && let Ok(fid) = digits.parse::<u64>()
        {
            return Some(floor_idx.resolve_floor_id(fid));
        }
    }

    // 3. Scan for verified P<digits> (MUST exist in MazePlane!) and F<7..=9 digits> tokens
    let mut found_plane: Option<u64> = None;
    let mut found_floor: Option<u64> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let prev_sep = i == 0 || matches!(bytes[i - 1], b'/' | b'_' | b'-');
        if prev_sep && (bytes[i] == b'P' || bytes[i] == b'F') {
            let tag = bytes[i];
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let len = end - start;
            let next_sep = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
            if next_sep {
                if tag == b'P'
                    && found_plane.is_none()
                    && (4..=7).contains(&len)
                    && let Ok(pid) = norm[start..end].parse::<u64>()
                    && (floor_idx.valid_planes.is_empty() || floor_idx.valid_planes.contains(&pid))
                {
                    // Guard against Prop ConfigIDs (e.g. P300001) when valid_planes is empty in tests
                    if !floor_idx.valid_planes.is_empty() || len <= 5 {
                        found_plane = Some(pid);
                    }
                } else if tag == b'F'
                    && found_floor.is_none()
                    && (7..=9).contains(&len)
                    && let Ok(fid) = norm[start..end].parse::<u64>()
                {
                    found_floor = Some(fid);
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }

    if let Some(fid) = found_floor {
        let pid = floor_idx
            .floor_to_plane
            .get(&fid)
            .copied()
            .or_else(|| {
                found_plane.filter(|&p| {
                    floor_idx.valid_planes.is_empty() || floor_idx.valid_planes.contains(&p)
                })
            })
            .unwrap_or(fid / 1000);
        return Some((pid, fid));
    }

    // 4. Plane-only path (e.g. NPCDialogue/P10202/NPCAct/Act502013104.bytes) -> StartFloorID
    if let Some(pid) = found_plane
        && let Some(&sfid) = floor_idx.plane_to_start_floor.get(&pid)
    {
        return Some((pid, sfid));
    }

    // 5. Folder like /Maze20133/ matching a verified MazePlane PlaneID
    for seg in norm.split('/') {
        if let Some(rest) = seg.strip_prefix("Maze")
            && (4..=6).contains(&rest.len())
            && rest.bytes().all(|b| b.is_ascii_digit())
            && let Ok(pid) = rest.parse::<u64>()
            && floor_idx.valid_planes.contains(&pid)
            && let Some(&sfid) = floor_idx.plane_to_start_floor.get(&pid)
        {
            return Some((pid, sfid));
        }
    }

    // 6. Astral Express Spacetrain NPCs -> Plane 10000
    if norm.contains("/Spacetrain/")
        && let Some(&sfid) = floor_idx.plane_to_start_floor.get(&PLANE_SPACETRAIN)
    {
        return Some((PLANE_SPACETRAIN, sfid));
    }

    None
}

/// Computes a clean, deterministic group slug for genuinely floorless conversation configs so
/// thousands of configs are never dumped into a single mega-blob.
fn floorless_group_slug(baked_path: &str, kind: FloorSourceKind) -> String {
    let norm = baked_path.replace('\\', "/");
    let stem = path_stem(&norm);

    if let Some(pos) = norm.find("Config/Level/") {
        let after = &norm[pos + "Config/Level/".len()..];
        let mut segs = after.split('/');
        let top = segs.next().unwrap_or("");
        let sub = segs.next().unwrap_or("");
        let top_slug = sanitize_slug(top);
        let sub_slug = if sub.contains('.') {
            String::new()
        } else {
            sanitize_slug(sub)
        };

        match top {
            "PropDialogue" | "NPC" | "NPCDialogue" => {
                let prefix = if sub_slug.is_empty() {
                    top_slug
                } else {
                    format!("{top_slug}_{sub_slug}")
                };
                if let Some(num) = extract_trailing_large_number(&stem) {
                    return format!("{prefix}_{}", num / 100_000);
                }
                return prefix;
            }
            "SubLevelGraph" => {
                if let Some(rest) = stem.strip_prefix("BattlePerform_") {
                    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                    if let Ok(num) = digits.parse::<u64>()
                        && num >= 100_000
                    {
                        return format!("sublevel_battle_{}", num / 1_000_000);
                    }
                }
                if !sub_slug.is_empty() {
                    return format!("sublevel_{sub_slug}");
                }
                return "sublevel_misc".to_owned();
            }
            "Props" | "Maze" => {
                if !sub_slug.is_empty() {
                    return format!("{top_slug}_{sub_slug}");
                }
                return top_slug;
            }
            _ => {
                if !top_slug.is_empty() && !sub_slug.is_empty() {
                    return format!("{top_slug}_{sub_slug}");
                }
                if !top_slug.is_empty() {
                    return top_slug;
                }
            }
        }
    }

    kind.json_key().to_owned()
}

fn extract_trailing_large_number(stem: &str) -> Option<u64> {
    let mut best: Option<u64> = None;
    let mut digits = String::new();
    for ch in stem.chars().chain(std::iter::once('_')) {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            if digits.len() >= 7
                && let Ok(n) = digits.parse::<u64>()
            {
                best = Some(n);
            }
            digits.clear();
        }
    }
    best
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

fn path_stem(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or(&norm);
    match base.rfind('.') {
        Some(idx) if idx > 0 => base[..idx].to_owned(),
        _ => base.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_floor_index() -> FloorIndex {
        let mut valid_planes = HashSet::new();
        for p in [10000, 10101, 10202, 10401, 20133, 20312, 20332] {
            valid_planes.insert(p);
        }
        let mut floor_to_plane = HashMap::new();
        floor_to_plane.insert(10_000_000, 10000);
        floor_to_plane.insert(10_101_001, 10101);
        floor_to_plane.insert(10_101_007, 10101);
        floor_to_plane.insert(10_202_001, 10202);
        floor_to_plane.insert(10_401_001, 10401);
        floor_to_plane.insert(20_133_001, 20133);
        floor_to_plane.insert(20_312_001, 20312);
        floor_to_plane.insert(20_332_001, 20332);

        let mut plane_to_start_floor = HashMap::new();
        plane_to_start_floor.insert(10000, 10_000_000);
        plane_to_start_floor.insert(10202, 10_202_001);
        plane_to_start_floor.insert(20133, 20_133_001);

        FloorIndex {
            valid_planes,
            floor_to_plane,
            plane_to_start_floor,
        }
    }

    #[test]
    fn extract_floor_key_ignores_prop_ids_and_resolves_planes() {
        let idx = sample_floor_index();

        // Critical regression test: P300001 is a Prop ConfigID, NOT a PlaneID!
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/Level/PropDialogue/P10401/F10401001_G292/DialogueMain_F10401001_G292_P300001.bytes",
                &idx,
            ),
            Some((10401, 10_401_001))
        );
        // Even without P10401 directory prefix, F10401001 + P300001 must resolve via floor_to_plane!
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/Level/PropDialogue/DialogueMain_F10401001_G292_P300001.bytes",
                &idx,
            ),
            Some((10401, 10_401_001))
        );
        // Plane-only NPCAct path resolves via StartFloorID
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/Level/NPCDialogue/P10202/NPCAct/Act502013104.bytes",
                &idx,
            ),
            Some((10202, 10_202_001))
        );
        // Spacetrain resolves to Plane 10000
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/Level/NPC/Spacetrain/NPC_DefaultStory_501020101.bytes",
                &idx,
            ),
            Some((10000, 10_000_000))
        );
        // Standard patterns
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/Level/NPCDialogue/P10101/F10101007_G5/Act/Act_501029404.bytes",
                &idx,
            ),
            Some((10101, 10_101_007))
        );
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/Level/MunicipalChatConfig/F10101001/MunicipalChatConfig_F10101001_0001.bytes",
                &idx,
            ),
            Some((10101, 10_101_001))
        );
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/Level/CrowdBubble/10101001/Act/Act501153012.bytes",
                &idx,
            ),
            Some((10101, 10_101_001))
        );
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/LevelOutput/HeartDial/HeartDial_Floor_20312001.bytes",
                &idx,
            ),
            Some((20312, 20_312_001))
        );
        assert_eq!(
            extract_floor_key(
                "BakedConfig/Config/LevelOutput/SharedRuntimeGroup/P20332_F20332001/LevelGroup_P20332_F20332001_G9.bytes",
                &idx,
            ),
            Some((20332, 20_332_001))
        );
        assert_eq!(
            extract_floor_key("BakedConfig/Config/Level/NPC/CommonNPC.bytes", &idx),
            None
        );
    }

    #[test]
    fn floorless_group_slug_splits_cleanly() {
        assert_eq!(
            floorless_group_slug(
                "BakedConfig/Config/Level/PropDialogue/W0/Prop_DefaultStory_500010201.bytes",
                FloorSourceKind::PropDialogue,
            ),
            "propdialogue_w0_5000"
        );
        assert_eq!(
            floorless_group_slug(
                "BakedConfig/Config/Level/SubLevelGraph/BattlePerform_20222005_1.bytes",
                FloorSourceKind::LevelInteraction,
            ),
            "sublevel_battle_20"
        );
        assert_eq!(
            floorless_group_slug(
                "BakedConfig/Config/Level/Props/Chap03/InitLevelGraph_Prop_Chap03_Door.bytes",
                FloorSourceKind::LevelInteraction,
            ),
            "props_chap03"
        );
    }

    #[test]
    fn build_floor_title_never_invents_fallback() {
        assert_eq!(build_floor_title("", ""), "");
        assert_eq!(build_floor_title("Plane", "Plane"), "Plane");
        assert_eq!(build_floor_title("Plane", "Floor"), "Plane - Floor");
    }

    #[test]
    fn floor_index_build_is_deterministic_on_shared_start_floor() {
        // Case 1: planes 41221 and 42221 both claim StartFloorID 42221001 -> must pick 42221
        // (matching floor_id / 1000) even though 41221 < 42221.
        // Case 2: planes 20001, 20002, 20003 all claim StartFloorID 20001001 -> must pick 20001.
        // Case 3: planes 50005 and 50002 both claim StartFloorID 99999001 (99999 not in planes)
        // -> must pick lowest plane_id 50002.
        let p41221 = Value::Obj(vec![("StartFloorID".to_owned(), Value::UInt(42_221_001))]);
        let p42221 = Value::Obj(vec![("StartFloorID".to_owned(), Value::UInt(42_221_001))]);
        let p20001 = Value::Obj(vec![("StartFloorID".to_owned(), Value::UInt(20_001_001))]);
        let p20002 = Value::Obj(vec![("StartFloorID".to_owned(), Value::UInt(20_001_001))]);
        let p20003 = Value::Obj(vec![("StartFloorID".to_owned(), Value::UInt(20_001_001))]);
        let p50005 = Value::Obj(vec![("StartFloorID".to_owned(), Value::UInt(99_999_001))]);
        let p50002 = Value::Obj(vec![("StartFloorID".to_owned(), Value::UInt(99_999_001))]);

        let mut planes = HashMap::new();
        planes.insert(41221, &p41221);
        planes.insert(42221, &p42221);
        planes.insert(20003, &p20003);
        planes.insert(20001, &p20001);
        planes.insert(20002, &p20002);
        planes.insert(50005, &p50005);
        planes.insert(50002, &p50002);

        let floors = HashMap::new();
        let idx = FloorIndex::build(&planes, &floors);

        assert_eq!(idx.resolve_floor_id(42_221_001), (42221, 42_221_001));
        assert_eq!(idx.resolve_floor_id(20_001_001), (20001, 20_001_001));
        assert_eq!(idx.resolve_floor_id(99_999_001), (50002, 99_999_001));
    }
}
