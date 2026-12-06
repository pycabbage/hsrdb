//! Category 9: `simulated_universe/` — Per-occurrence dialogues (with fixed `RogueNPC` /
//! `UnlockNPCProgressIDList` joins), per-equation files, per-curio files, per-Path blessings,
//! per-scepter files (joining `RogueMagicMazeBuff`), narrative stories, and mode-grouped
//! catalogs using official localized `RogueCommonModeTitle` titles.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use hsr_text::ParamSpec;
use serde_json::json;

use crate::context::{LangContext, extract_fixpoints_from_value, value_to_text_hash64};
use crate::error::ExtractError;
use crate::model::{Category, Document};

const UNATTACHED_OCCURRENCE_SHARD: usize = 40;
const MODE_CATALOG_SHARD: usize = 500;

#[derive(Debug, Clone)]
struct NpcDialogueLink {
    npc_baked: String,
    dialogue_json: String,
    option_json: Option<String>,
}

struct RogueLookups<'a> {
    talk_sentences: HashMap<i64, &'a Value>,
    talk_sentence_baked: Option<&'a str>,
    talk_names: HashMap<i64, &'a Value>,
    option_displays: HashMap<i64, &'a Value>,
    option_display_baked: Option<&'a str>,
    maze_buffs: BTreeMap<i64, Vec<&'a Value>>,
    maze_buff_baked: Option<&'a str>,
    magic_maze_buffs: BTreeMap<i64, Vec<&'a Value>>,
    magic_maze_buffs_by_lv: HashMap<(i64, i64), &'a Value>,
    magic_maze_buff_baked: Option<&'a str>,
    common_maze_buffs: BTreeMap<i64, Vec<&'a Value>>,
    common_maze_buff_baked: Option<&'a str>,
    event_types: HashMap<i64, &'a Value>,
    event_type_baked: Option<&'a str>,
    formula_displays: HashMap<i64, &'a Value>,
    formula_display_baked: Option<&'a str>,
    mode_titles: HashMap<i64, &'a Value>,
    mode_title_baked: Option<&'a str>,
}

struct NpcDialogueIndex {
    npc_progress: BTreeMap<i64, Vec<NpcDialogueLink>>,
    progress: BTreeMap<i64, Vec<NpcDialogueLink>>,
    npc_id: BTreeMap<i64, Vec<NpcDialogueLink>>,
}

struct DialogueWalkState {
    lines: Vec<String>,
    speakers: BTreeSet<String>,
    choice_count: usize,
    used_talk_sentence: bool,
    used_option_display: bool,
}

impl DialogueWalkState {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            speakers: BTreeSet::new(),
            choice_count: 0,
            used_talk_sentence: false,
            used_option_display: false,
        }
    }
}

/// Extracts all structured documents for `simulated_universe/`.
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let rogue_tables: Vec<String> = ctx
        .repo()
        .all_tables_sorted()
        .iter()
        .filter(|stem| stem.starts_with("Rogue") && !ctx.is_table_claimed(stem))
        .cloned()
        .collect();

    for stem in &rogue_tables {
        ctx.claim_table(stem);
    }

    let lookups = build_lookups(ctx);
    let npc_index = build_npc_dialogue_index(ctx);
    let mut used_b1_paths: BTreeSet<String> = BTreeSet::new();
    let mut used_option_displays: HashSet<i64> = HashSet::new();
    let mut handled_tables: HashSet<String> = HashSet::new();
    let mut docs: Vec<Document> = Vec::new();

    // 1. Occurrences (`simulated_universe/occurrences/{event_id}` & `du_{event_id}`)
    let occurrence_docs = extract_occurrences(
        ctx,
        &lookups,
        &npc_index,
        &mut used_b1_paths,
        &mut used_option_displays,
        &mut handled_tables,
    );
    docs.extend(occurrence_docs);

    // 2. Equations (`simulated_universe/equations/{formula_id}`) — ALL RogueTournFormula + displays
    let equation_docs = extract_equations(ctx, &lookups, &mut used_b1_paths, &mut handled_tables);
    docs.extend(equation_docs);

    // 3. Curios (`simulated_universe/curios/{id}`) — 1 file per curio across SU/DU/Magic
    let curio_docs = extract_curios(ctx, &mut handled_tables);
    docs.extend(curio_docs);

    // 4. Blessings (`simulated_universe/blessings/{path_id}`) — grouped by official Path
    let blessing_docs = extract_blessings(ctx, &lookups, &mut handled_tables);
    docs.extend(blessing_docs);

    // 5. Scepters & Components (`simulated_universe/scepters/{id}`, `components`)
    let scepter_docs = extract_scepters_and_components(ctx, &lookups, &mut handled_tables);
    docs.extend(scepter_docs);

    // 6. Narrative Stories (`simulated_universe/stories/{mode}_{id}`)
    let story_docs = extract_stories(
        ctx,
        &lookups,
        &mut used_b1_paths,
        &mut used_option_displays,
        &mut handled_tables,
    );
    docs.extend(story_docs);

    // 7. Remaining unattached B1 Rogue dialogues -> clean sharded files (no 17k-line blob)
    let unattached_docs =
        extract_unattached_dialogues(ctx, &lookups, &used_b1_paths, &mut used_option_displays);
    docs.extend(unattached_docs);

    // 8. Remaining RogueDialogueOptionDisplay rows not already referenced in any Act*/Opt*
    handled_tables.insert("RogueDialogueOptionDisplay".to_owned());
    if let Some(doc) = extract_unreferenced_option_displays(ctx, &lookups, &used_option_displays) {
        docs.push(doc);
    }

    // 9. Divergent Universe Weekly (`RogueTournWeeklyDisplay` with `DescParams` hyper-param join!)
    if let Some(doc) = extract_tourn_weekly(ctx, &lookups, &mut handled_tables) {
        docs.push(doc);
    }

    // 10. Remaining mode-specific tables grouped by official `RogueCommonModeTitle`
    let mode_docs = extract_remaining_by_mode(ctx, &rogue_tables, &lookups, &handled_tables);
    docs.extend(mode_docs);

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

// ---------------------------------------------------------------------------
// Index builders
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn build_lookups<'a>(ctx: &'a LangContext<'a>) -> RogueLookups<'a> {
    let repo = ctx.repo();

    let mut talk_sentences = HashMap::new();
    for row in repo.rows("TalkSentenceConfig") {
        if let Some(id) = first_i64(row, &["TalkSentenceID", "ID"])
            && id != 0
        {
            talk_sentences.insert(id, row);
        }
    }

    let mut talk_names = HashMap::new();
    for row in repo.rows("RogueTalkNameConfig") {
        if let Some(id) = first_i64(row, &["TalkNameID", "ID"]) {
            talk_names.insert(id, row);
        }
    }

    let mut option_displays = HashMap::new();
    for row in repo.rows("RogueDialogueOptionDisplay") {
        if let Some(id) = first_i64(row, &["OptionDisplayID", "DisplayID", "ID"]) {
            option_displays.insert(id, row);
        }
    }

    let mut maze_buffs: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in repo.rows("RogueMazeBuff") {
        if let Some(id) = first_i64(row, &["ID", "BuffID", "MazeBuffID"]) {
            maze_buffs.entry(id).or_default().push(row);
        }
    }
    for rows in maze_buffs.values_mut() {
        rows.sort_by_key(|r| first_i64(r, &["Lv", "Level"]).unwrap_or(0));
    }

    let mut magic_maze_buffs: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    let mut magic_maze_buffs_by_lv: HashMap<(i64, i64), &Value> = HashMap::new();
    for row in repo.rows("RogueMagicMazeBuff") {
        if let Some(id) = first_i64(row, &["ID", "BuffID", "MazeBuffID"]) {
            let lv = first_i64(row, &["Lv", "Level"]).unwrap_or(1);
            magic_maze_buffs.entry(id).or_default().push(row);
            magic_maze_buffs_by_lv.insert((id, lv), row);
        }
    }
    for rows in magic_maze_buffs.values_mut() {
        rows.sort_by_key(|r| first_i64(r, &["Lv", "Level"]).unwrap_or(0));
    }

    let mut common_maze_buffs: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in repo.rows("MazeBuff") {
        if let Some(id) = first_i64(row, &["ID", "BuffID", "MazeBuffID"]) {
            common_maze_buffs.entry(id).or_default().push(row);
        }
    }
    for rows in common_maze_buffs.values_mut() {
        rows.sort_by_key(|r| first_i64(r, &["Lv", "Level"]).unwrap_or(0));
    }

    let mut event_types = HashMap::new();
    for row in repo.rows("RogueHandBookEventType") {
        if let Some(id) = first_i64(row, &["RogueEventType", "EventType", "Type", "ID"]) {
            event_types.insert(id, row);
        }
    }

    let mut formula_displays = HashMap::new();
    for row in repo.rows("RogueTournFormulaDisplay") {
        if let Some(id) = first_i64(row, &["FormulaDisplayID", "FormulaID", "ID"]) {
            formula_displays.insert(id, row);
        }
    }

    let mut mode_titles = HashMap::new();
    for row in repo.rows("RogueCommonModeTitle") {
        if let Some(sub) = first_i64(row, &["SubMode", "ID"]) {
            mode_titles.insert(sub, row);
        }
    }

    RogueLookups {
        talk_sentences,
        talk_sentence_baked: repo.baked_path("TalkSentenceConfig"),
        talk_names,
        option_displays,
        option_display_baked: repo.baked_path("RogueDialogueOptionDisplay"),
        maze_buffs,
        maze_buff_baked: repo.baked_path("RogueMazeBuff"),
        magic_maze_buffs,
        magic_maze_buffs_by_lv,
        magic_maze_buff_baked: repo.baked_path("RogueMagicMazeBuff"),
        common_maze_buffs,
        common_maze_buff_baked: repo.baked_path("MazeBuff"),
        event_types,
        event_type_baked: repo.baked_path("RogueHandBookEventType"),
        formula_displays,
        formula_display_baked: repo.baked_path("RogueTournFormulaDisplay"),
        mode_titles,
        mode_title_baked: repo.baked_path("RogueCommonModeTitle"),
    }
}

fn resolve_mode_title(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    sub_mode: i64,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> String {
    let Some(row) = lookups.mode_titles.get(&sub_mode) else {
        return String::new();
    };
    if let Some(p) = lookups.mode_title_baked {
        source_files.insert(p.to_owned());
    }
    resolve_first_text(ctx, row, &["TitleTextmapID", "Title", "Name"], doc_hashes)
        .unwrap_or_default()
}

fn build_npc_dialogue_index(ctx: &LangContext<'_>) -> NpcDialogueIndex {
    let mut index = NpcDialogueIndex {
        npc_progress: BTreeMap::new(),
        progress: BTreeMap::new(),
        npc_id: BTreeMap::new(),
    };

    // Map baked path -> explicit RogueNPCID from Excel tables (`NPCJsonPath`!)
    let mut npc_paths: BTreeMap<String, Option<i64>> = BTreeMap::new();
    for p in ctx
        .repo()
        .iter_paths_with_prefix("Config/Level/Rogue/RogueNPC/")
    {
        npc_paths.entry(p.to_owned()).or_insert(None);
    }

    for table_name in ["RogueNPC", "RogueTournNPC", "RogueMagicNPC"] {
        for row in ctx.repo().rows(table_name) {
            let explicit_id = first_i64(row, &["RogueNPCID", "NPCID", "ID"]);
            if let Some(json_path) =
                first_str(row, &["NPCJsonPath", "NPCJson", "JsonPath", "ConfigPath"])
                && let Some(baked) = ctx.repo().resolve_json_to_baked_path(json_path)
            {
                npc_paths.insert(baked, explicit_id);
            }
        }
    }

    for (baked_path, explicit_npc_id) in npc_paths {
        let Ok(Some(cfg)) = ctx.repo().decode_config_shared(&baked_path) else {
            continue;
        };
        let npc_id = explicit_npc_id
            .or_else(|| first_i64(&cfg, &["RogueNPCID", "NPCID", "ID"]))
            .or_else(|| extract_trailing_number(&baked_path));

        let mut extracted_links: Vec<(Option<i64>, NpcDialogueLink)> = Vec::new();
        collect_npc_dialogue_links(&cfg, &baked_path, &mut extracted_links);

        for (progress, link) in extracted_links {
            if let Some(p) = progress {
                index.progress.entry(p).or_default().push(link.clone());
                if let Some(nid) = npc_id {
                    index
                        .npc_progress
                        .entry(nid.saturating_mul(100).saturating_add(p))
                        .or_default()
                        .push(link.clone());
                }
            }
            if let Some(nid) = npc_id {
                index.npc_id.entry(nid).or_default().push(link);
            }
        }
    }

    index
}

fn collect_npc_dialogue_links(
    val: &Value,
    npc_baked: &str,
    out: &mut Vec<(Option<i64>, NpcDialogueLink)>,
) {
    match val {
        Value::Obj(fields) => {
            let mut dialogue_path = first_str(val, &["DialoguePath", "ActPath", "LevelGraphPath"])
                .filter(|s| !s.is_empty());
            let mut option_path =
                first_str(val, &["OptionPath", "DialogueOptionPath"]).filter(|s| !s.is_empty());

            // Structural fallback for any RogueDialogue Act/Opt json string fields
            if dialogue_path.is_none() {
                for (_, fv) in fields {
                    if let Some(s) = fv.as_str()
                        && std::path::Path::new(s)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                        && s.contains("RogueDialogue")
                        && s.contains("Act")
                    {
                        dialogue_path = Some(s);
                        break;
                    }
                }
            }
            if option_path.is_none() {
                for (_, fv) in fields {
                    if let Some(s) = fv.as_str()
                        && std::path::Path::new(s)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                        && s.contains("RogueDialogue")
                        && s.contains("Opt")
                    {
                        option_path = Some(s);
                        break;
                    }
                }
            }

            if let Some(dp) = dialogue_path {
                let progress = first_i64(
                    val,
                    &[
                        "DialogueProgress",
                        "Progress",
                        "ProgressID",
                        "NPCProgressID",
                        "DialogueEventID",
                        "EventID",
                    ],
                );
                out.push((
                    progress,
                    NpcDialogueLink {
                        npc_baked: npc_baked.to_owned(),
                        dialogue_json: dp.to_owned(),
                        option_json: option_path.map(str::to_owned),
                    },
                ));
            }

            for (k, v) in fields {
                if k != "$type" && k != "$type_id" {
                    collect_npc_dialogue_links(v, npc_baked, out);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                collect_npc_dialogue_links(item, npc_baked, out);
            }
        }
        Value::Map(entries) => {
            for (_, v) in entries {
                collect_npc_dialogue_links(v, npc_baked, out);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 1. Occurrences (RogueHandBookEvent + RogueTournHandBookEvent -> RogueNPC -> Act*/Opt*)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_occurrences(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    npc_index: &NpcDialogueIndex,
    used_b1_paths: &mut BTreeSet<String>,
    used_option_displays: &mut HashSet<i64>,
    handled_tables: &mut HashSet<String>,
) -> Vec<Document> {
    let mut docs = Vec::new();
    let mut emitted_paths = HashSet::new();

    for (table_stem, path_prefix) in [
        ("RogueHandBookEvent", ""),
        ("RogueTournHandBookEvent", "du_"),
    ] {
        if ctx.repo().table(table_stem).is_some() {
            handled_tables.insert(table_stem.to_owned());
        }
        let mut rows: Vec<(i64, &Value)> = ctx
            .repo()
            .rows(table_stem)
            .iter()
            .filter_map(|row| {
                let id = first_i64(row, &["EventHandbookID", "EventID", "ID"])?;
                Some((id, row))
            })
            .collect();
        rows.sort_by_key(|(id, _)| *id);

        let table_baked = ctx.repo().baked_path(table_stem);
        let mut seen_ids = HashSet::new();

        for (event_id, row) in rows {
            if !seen_ids.insert(event_id) {
                continue;
            }
            let rel_path = format!("simulated_universe/occurrences/{path_prefix}{event_id}");
            if !emitted_paths.insert(rel_path.clone()) {
                continue;
            }

            let mut doc_hashes = BTreeSet::new();
            let mut source_files = BTreeSet::new();
            if let Some(p) = table_baked {
                source_files.insert(p.to_owned());
            }

            let title =
                resolve_first_text(ctx, row, &["EventTitle", "Title", "Name"], &mut doc_hashes)
                    .unwrap_or_default();

            let type_id = first_i64(row, &["EventType", "RogueEventType"]).or_else(|| {
                row.field("EventTypeList")
                    .and_then(Value::as_list)
                    .and_then(|l| l.first())
                    .and_then(Value::as_i64)
            });
            let type_name = type_id
                .and_then(|tid| {
                    let trow = lookups.event_types.get(&tid)?;
                    if let Some(p) = lookups.event_type_baked {
                        source_files.insert(p.to_owned());
                    }
                    resolve_first_text(
                        ctx,
                        trow,
                        &["RogueEventTypeTitle", "EventTypeTitle", "TypeTitle", "Name"],
                        &mut doc_hashes,
                    )
                })
                .or_else(|| {
                    ctx.resolve_field(row, "EventType", &mut doc_hashes)
                        .filter(|s| !s.is_empty())
                });

            let unlock_hint = ctx
                .resolve_field(row, "UnlockHintDesc", &mut doc_hashes)
                .filter(|s| !s.is_empty());

            // Also track any other text fields directly on the handbook row
            let mut row_notes = Vec::new();
            for (field, text) in ctx.extract_all_value_texts(row, &mut doc_hashes) {
                let leaf = field.rsplit('.').next().unwrap_or(&field);
                if !is_title_field(&field)
                    && leaf != "EventType"
                    && leaf != "UnlockHintDesc"
                    && text != title
                    && type_name.as_deref() != Some(text.as_str())
                    && unlock_hint.as_deref() != Some(text.as_str())
                    && !row_notes.contains(&text)
                {
                    row_notes.push(text);
                }
            }

            // Resolve linked B1 RogueNPC -> Act* + Opt* dialogue graphs
            let links = find_links_for_event(row, npc_index);
            let mut state = DialogueWalkState::new();
            let mut seen_act_paths = HashSet::new();

            for link in links {
                let Some(act_baked) = ctx.repo().resolve_json_to_baked_path(&link.dialogue_json)
                else {
                    continue;
                };
                if !seen_act_paths.insert(act_baked.clone()) {
                    continue;
                }
                if !link.npc_baked.is_empty() {
                    source_files.insert(link.npc_baked.clone());
                    used_b1_paths.insert(link.npc_baked.clone());
                }
                source_files.insert(act_baked.clone());
                used_b1_paths.insert(act_baked.clone());

                let opt_map = if let Some(ref opt_rel) = link.option_json
                    && let Some(opt_baked) = ctx.repo().resolve_json_to_baked_path(opt_rel)
                {
                    source_files.insert(opt_baked.clone());
                    used_b1_paths.insert(opt_baked.clone());
                    load_option_map(ctx, &opt_baked)
                } else {
                    BTreeMap::new()
                };

                if let Ok(Some(act_val)) = ctx.repo().decode_config_shared(&act_baked) {
                    if !state.lines.is_empty() {
                        state.lines.push("---".to_owned());
                    }
                    walk_dialogue_graph(
                        ctx,
                        &act_val,
                        &opt_map,
                        lookups,
                        &mut state,
                        &mut doc_hashes,
                        used_option_displays,
                    );
                }
            }

            if state.used_talk_sentence
                && let Some(p) = lookups.talk_sentence_baked
            {
                source_files.insert(p.to_owned());
            }
            if state.used_option_display
                && let Some(p) = lookups.option_display_baked
            {
                source_files.insert(p.to_owned());
            }

            // Never emit a hollow stub containing only locked-entry boilerplate!
            if state.lines.is_empty() && row_notes.is_empty() {
                continue;
            }

            let mut body = String::new();
            for note in &row_notes {
                let _ = writeln!(body, "{note}");
            }
            if !state.lines.is_empty() {
                if !body.is_empty() {
                    let _ = writeln!(body);
                }
                for line in &state.lines {
                    let _ = writeln!(body, "{line}");
                }
            }

            if body.trim().is_empty() || doc_hashes.is_empty() {
                continue;
            }

            let speakers: Vec<String> = state.speakers.into_iter().collect();
            let doc = Document::new(
                rel_path,
                Category::SimulatedUniverse,
                "occurrences",
                title,
                body,
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "event_handbook_id": event_id }))
            .with_details(json!({
                "source_table": table_stem,
                "event_id": event_id,
                "event_type": type_name,
                "unlock_hint": unlock_hint,
                "speakers": speakers,
                "choice_count": state.choice_count,
            }));
            docs.push(doc);
        }
    }

    docs
}

fn extract_progress_id_from_item(item: &Value) -> Option<i64> {
    if let Some(id) = item.as_i64() {
        return (id > 0).then_some(id);
    }
    let fields = item.as_obj()?;
    for (k, v) in fields {
        if k != "$type"
            && k != "$type_id"
            && let Some(id) = v.as_i64()
            && id > 0
        {
            return Some(id);
        }
    }
    None
}

fn find_links_for_event(row: &Value, npc_index: &NpcDialogueIndex) -> Vec<NpcDialogueLink> {
    let mut links = Vec::new();
    let mut seen_diag = HashSet::new();

    if let Some(diag) = first_str(row, &["DialoguePath", "ActPath"])
        && !diag.is_empty()
        && seen_diag.insert(diag.to_owned())
    {
        links.push(NpcDialogueLink {
            npc_baked: String::new(),
            dialogue_json: diag.to_owned(),
            option_json: first_str(row, &["OptionPath", "DialogueOptionPath"])
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        });
    }

    let mut progress_candidates = Vec::new();
    for field in [
        "UnlockNPCProgressIDList",
        "RogueNPCProgressIDList",
        "NPCProgressIDList",
        "ProgressIDList",
        "UnlockDialogueEventIDList",
    ] {
        if let Some(items) = row.field(field).and_then(Value::as_list) {
            for item in items {
                if let Some(id) = extract_progress_id_from_item(item) {
                    progress_candidates.push(id);
                }
            }
        }
    }
    for field in [
        "UnlockNPCProgressID",
        "NPCProgressID",
        "DialogueProgress",
        "DialogueEventID",
    ] {
        if let Some(id) = row.field(field).and_then(Value::as_i64)
            && id > 0
        {
            progress_candidates.push(id);
        }
    }

    for cand in progress_candidates {
        // Direct RogueNPCID match (the primary v4.7 join: UnlockNPCProgressIDList[].FDOELDMEBPE == RogueNPCID!)
        if let Some(found) = npc_index.npc_id.get(&cand) {
            for l in found {
                if seen_diag.insert(l.dialogue_json.clone()) {
                    links.push(l.clone());
                }
            }
        }
        if let Some(found) = npc_index.npc_progress.get(&cand) {
            for l in found {
                if seen_diag.insert(l.dialogue_json.clone()) {
                    links.push(l.clone());
                }
            }
        }
        if let Some(found) = npc_index.progress.get(&cand) {
            for l in found {
                if seen_diag.insert(l.dialogue_json.clone()) {
                    links.push(l.clone());
                }
            }
        }
        let npc_part = cand / 100;
        if let Some(found) = npc_index.npc_id.get(&npc_part)
            && links.is_empty()
        {
            for l in found {
                if seen_diag.insert(l.dialogue_json.clone()) {
                    links.push(l.clone());
                }
            }
        }
    }

    for field in ["RogueNPCID", "EventNPCID", "NPCID"] {
        if let Some(nid) = row.field(field).and_then(Value::as_i64)
            && let Some(found) = npc_index.npc_id.get(&nid)
        {
            for l in found {
                if seen_diag.insert(l.dialogue_json.clone()) {
                    links.push(l.clone());
                }
            }
        }
    }

    links
}

// ---------------------------------------------------------------------------
// 2. Equations (1 file per equation: RogueTournFormula + Display + Buff + Story)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_equations(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    used_b1_paths: &mut BTreeSet<String>,
    handled_tables: &mut HashSet<String>,
) -> Vec<Document> {
    if ctx.repo().table("RogueTournFormula").is_some() {
        handled_tables.insert("RogueTournFormula".to_owned());
    }
    if ctx.repo().table("RogueTournFormulaDisplay").is_some() {
        handled_tables.insert("RogueTournFormulaDisplay".to_owned());
    }

    let mut rows: Vec<(i64, &Value)> = ctx
        .repo()
        .rows("RogueTournFormula")
        .iter()
        .filter_map(|row| Some((first_i64(row, &["FormulaID", "ID"])?, row)))
        .collect();
    rows.sort_by_key(|(id, _)| *id);

    let formula_table_baked = ctx.repo().baked_path("RogueTournFormula");
    let mut docs = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut used_display_ids = HashSet::new();

    for (formula_id, row) in rows {
        if !seen_ids.insert(formula_id) {
            continue;
        }

        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = formula_table_baked {
            source_files.insert(p.to_owned());
        }

        let display_id = first_i64(row, &["FormulaDisplayID", "DisplayID"]).unwrap_or(formula_id);
        let display_row = lookups
            .formula_displays
            .get(&display_id)
            .or_else(|| lookups.formula_displays.get(&formula_id))
            .copied();
        if display_row.is_some() {
            used_display_ids.insert(display_id);
            used_display_ids.insert(formula_id);
        }

        let maze_buff_id = first_i64(row, &["MazeBuffID", "BuffID"]);
        let buff_rows = maze_buff_id
            .and_then(|bid| lookups.maze_buffs.get(&bid))
            .map(Vec::as_slice);

        let mut title = display_row.and_then(|drow| {
            if let Some(p) = lookups.formula_display_baked {
                source_files.insert(p.to_owned());
            }
            resolve_first_text(
                ctx,
                drow,
                &["FormulaName", "Name", "Title"],
                &mut doc_hashes,
            )
        });
        if title.is_none()
            && let Some(brows) = buff_rows
            && let Some(first_buff) = brows.first()
        {
            if let Some(p) = lookups.maze_buff_baked {
                source_files.insert(p.to_owned());
            }
            title = resolve_first_text(
                ctx,
                first_buff,
                &["BuffName", "Name", "Title"],
                &mut doc_hashes,
            );
        }
        let title = title.unwrap_or_default();

        let mut effect_lines = Vec::new();
        if let Some(brows) = buff_rows {
            if let Some(p) = lookups.maze_buff_baked {
                source_files.insert(p.to_owned());
            }
            if let Some(rendered) = render_maze_buff_desc(ctx, brows, &mut doc_hashes) {
                effect_lines.push(rendered);
            }
        }
        if let Some(drow) = display_row {
            if let Some(p) = lookups.formula_display_baked {
                source_files.insert(p.to_owned());
            }
            for (field, text) in ctx.extract_all_value_texts(drow, &mut doc_hashes) {
                if !is_title_field(&field) && text != title && !effect_lines.contains(&text) {
                    effect_lines.push(text);
                }
            }
        }
        for (field, text) in ctx.extract_all_value_texts(row, &mut doc_hashes) {
            if !is_title_field(&field) && text != title && !effect_lines.contains(&text) {
                effect_lines.push(text);
            }
        }

        // Optional Formula Story from B1 LevelGraphConfig
        let mut state = DialogueWalkState::new();
        if let Some(story_json) =
            first_str(row, &["FormulaStoryJson", "StoryJson", "FormulaStoryPath"])
                .filter(|s| !s.is_empty())
            && let Some(story_baked) = ctx.repo().resolve_json_to_baked_path(story_json)
        {
            used_b1_paths.insert(story_baked.clone());
            source_files.insert(story_baked.clone());
            let empty_opts = BTreeMap::new();
            let mut dummy_opt_used = HashSet::new();
            if let Ok(Some(story_val)) = ctx.repo().decode_config_shared(&story_baked) {
                walk_dialogue_graph(
                    ctx,
                    &story_val,
                    &empty_opts,
                    lookups,
                    &mut state,
                    &mut doc_hashes,
                    &mut dummy_opt_used,
                );
            }
        }
        if state.used_talk_sentence
            && let Some(p) = lookups.talk_sentence_baked
        {
            source_files.insert(p.to_owned());
        }
        if state.used_option_display
            && let Some(p) = lookups.option_display_baked
        {
            source_files.insert(p.to_owned());
        }

        let mut body = String::new();
        for (idx, line) in effect_lines.iter().enumerate() {
            if idx > 0 {
                let _ = writeln!(body);
            }
            let _ = writeln!(body, "{line}");
        }
        if !state.lines.is_empty() {
            if !body.is_empty() {
                let _ = writeln!(body);
                let _ = writeln!(body, "---");
                let _ = writeln!(body);
            }
            for line in &state.lines {
                let _ = writeln!(body, "{line}");
            }
        }

        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let speakers: Vec<String> = state.speakers.into_iter().collect();
        docs.push(
            Document::new(
                format!("simulated_universe/equations/{formula_id}"),
                Category::SimulatedUniverse,
                "equations",
                title,
                body,
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "formula_id": formula_id }))
            .with_details(json!({
                "formula_id": formula_id,
                "maze_buff_id": maze_buff_id,
                "speakers": speakers,
                "choice_count": state.choice_count,
            })),
        );
    }

    // Any remaining unreferenced RogueTournFormulaDisplay rows
    let mut rem_displays: Vec<(i64, &Value)> = lookups
        .formula_displays
        .iter()
        .filter(|(id, _)| !used_display_ids.contains(id))
        .map(|(&id, &r)| (id, r))
        .collect();
    rem_displays.sort_by_key(|(id, _)| *id);
    for (did, drow) in rem_displays {
        let mut doc_hashes = BTreeSet::new();
        let title = resolve_first_text(
            ctx,
            drow,
            &["FormulaName", "Name", "Title"],
            &mut doc_hashes,
        )
        .unwrap_or_default();
        let mut lines = Vec::new();
        for (field, text) in ctx.extract_all_value_texts(drow, &mut doc_hashes) {
            if !is_title_field(&field) && text != title && !lines.contains(&text) {
                lines.push(text);
            }
        }
        if lines.is_empty() && !title.is_empty() {
            lines.push(title.clone());
        }
        if lines.is_empty() || doc_hashes.is_empty() {
            continue;
        }
        let mut doc = Document::new(
            format!("simulated_universe/equations/display_{did}"),
            Category::SimulatedUniverse,
            "equations",
            title,
            lines.join("\n\n"),
        )
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "formula_display_id": did }))
        .with_details(json!({ "formula_display_id": did }));
        if let Some(p) = lookups.formula_display_baked {
            doc.add_source_file(p);
        }
        docs.push(doc);
    }

    docs
}

// ---------------------------------------------------------------------------
// 3. Curios (1 file per curio across RogueMiracle / RogueTournMiracle / RogueMagicMiracle)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_curios(ctx: &LangContext<'_>, handled_tables: &mut HashSet<String>) -> Vec<Document> {
    for stem in [
        "RogueMiracle",
        "RogueTournMiracle",
        "RogueMagicMiracle",
        "RogueMiracleDisplay",
        "RogueTournMiracleDisplay",
        "RogueMiracleEffectDisplay",
        "RogueMiracleEffect",
    ] {
        if ctx.repo().table(stem).is_some() {
            handled_tables.insert(stem.to_owned());
        }
    }

    let mut displays: BTreeMap<i64, (&str, &Value)> = BTreeMap::new();
    for stem in ["RogueMiracleDisplay", "RogueTournMiracleDisplay"] {
        for row in ctx.repo().rows(stem) {
            if let Some(id) = first_i64(row, &["MiracleDisplayID", "ID"]) {
                displays.entry(id).or_insert((stem, row));
            }
        }
    }
    let mut effect_displays: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("RogueMiracleEffectDisplay") {
        if let Some(id) = first_i64(row, &["MiracleEffectDisplayID", "ID"]) {
            effect_displays.insert(id, row);
        }
    }
    let mut effects: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("RogueMiracleEffect") {
        if let Some(id) = first_i64(row, &["MiracleEffectID", "ID"]) {
            effects.insert(id, row);
        }
    }

    // Group miracle rows by MiracleDisplayID so each distinct Curio becomes 1 clean file
    let mut by_display: BTreeMap<i64, Vec<(&str, i64, &Value)>> = BTreeMap::new();
    let mut used_eff_disp: HashSet<i64> = HashSet::new();
    let mut used_eff: HashSet<i64> = HashSet::new();

    for stem in ["RogueMiracle", "RogueTournMiracle", "RogueMagicMiracle"] {
        for row in ctx.repo().rows(stem) {
            let Some(mid) = first_i64(row, &["MiracleID", "ID"]) else {
                continue;
            };
            let did = first_i64(row, &["MiracleDisplayID"]).unwrap_or(mid);
            by_display.entry(did).or_default().push((stem, mid, row));
        }
    }

    // Ensure every display row gets visited even if no miracle row references it
    let mut all_display_ids: BTreeSet<i64> = BTreeSet::new();
    all_display_ids.extend(displays.keys().copied());
    all_display_ids.extend(by_display.keys().copied());

    let mut docs = Vec::new();
    for did in all_display_ids {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut title = String::new();
        let mut effect_lines: Vec<String> = Vec::new();
        let mut lore_lines: Vec<String> = Vec::new();
        let mut miracle_ids: Vec<i64> = Vec::new();

        if let Some(&(disp_stem, drow)) = displays.get(&did) {
            if let Some(p) = ctx.repo().baked_path(disp_stem) {
                source_files.insert(p.to_owned());
            }
            if let Some(n) = resolve_first_text(
                ctx,
                drow,
                &["MiracleName", "Name", "Title"],
                &mut doc_hashes,
            ) {
                title = n;
            }
            if let Some(d) =
                resolve_text_with_row_params(ctx, drow, &["MiracleDesc", "Desc"], &mut doc_hashes)
                && !effect_lines.contains(&d)
            {
                effect_lines.push(d);
            }
            if let Some(bg) = resolve_first_text(
                ctx,
                drow,
                &["MiracleBGDesc", "BGDesc", "Lore"],
                &mut doc_hashes,
            ) && !lore_lines.contains(&bg)
            {
                lore_lines.push(bg);
            }
            for (field, text) in ctx.extract_all_value_texts(drow, &mut doc_hashes) {
                if !is_title_field(&field)
                    && text != title
                    && !effect_lines.contains(&text)
                    && !lore_lines.contains(&text)
                {
                    lore_lines.push(text);
                }
            }
        }

        if let Some(mrows) = by_display.get(&did) {
            for &(mstem, mid, mrow) in mrows {
                miracle_ids.push(mid);
                if let Some(p) = ctx.repo().baked_path(mstem) {
                    source_files.insert(p.to_owned());
                }
                if let Some(edid) = first_i64(mrow, &["MiracleEffectDisplayID"])
                    && let Some(erow) = effect_displays.get(&edid)
                {
                    used_eff_disp.insert(edid);
                    if let Some(p) = ctx.repo().baked_path("RogueMiracleEffectDisplay") {
                        source_files.insert(p.to_owned());
                    }
                    for text in ctx.extract_all_value_texts_pure(erow, &mut doc_hashes) {
                        if text != title
                            && !effect_lines.contains(&text)
                            && !lore_lines.contains(&text)
                        {
                            effect_lines.push(text);
                        }
                    }
                }
                if let Some(eid) = first_i64(mrow, &["MiracleEffectID"])
                    && let Some(erow) = effects.get(&eid)
                {
                    used_eff.insert(eid);
                    if let Some(p) = ctx.repo().baked_path("RogueMiracleEffect") {
                        source_files.insert(p.to_owned());
                    }
                    for text in ctx.extract_all_value_texts_pure(erow, &mut doc_hashes) {
                        if text != title
                            && !effect_lines.contains(&text)
                            && !lore_lines.contains(&text)
                        {
                            effect_lines.push(text);
                        }
                    }
                }
                for text in ctx.extract_all_value_texts_pure(mrow, &mut doc_hashes) {
                    if text != title && !effect_lines.contains(&text) && !lore_lines.contains(&text)
                    {
                        effect_lines.push(text);
                    }
                }
            }
        }

        let mut body_parts = Vec::new();
        body_parts.extend(effect_lines);
        if !lore_lines.is_empty() {
            if !body_parts.is_empty() {
                body_parts.push("---".to_owned());
            }
            body_parts.extend(lore_lines);
        }
        if body_parts.is_empty() && !title.is_empty() {
            body_parts.push(title.clone());
        }
        if body_parts.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        miracle_ids.sort_unstable();
        miracle_ids.dedup();
        docs.push(
            Document::new(
                format!("simulated_universe/curios/{did}"),
                Category::SimulatedUniverse,
                "curios",
                title,
                body_parts.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "miracle_display_id": did }))
            .with_details(json!({
                "miracle_display_id": did,
                "miracle_ids": miracle_ids,
            })),
        );
    }

    // Any remaining unreferenced RogueMiracleEffect / RogueMiracleEffectDisplay rows
    let mut rem_hashes = BTreeSet::new();
    let mut rem_sources = BTreeSet::new();
    let mut rem_blocks = Vec::new();
    let mut seen_rem = HashSet::new();
    for (&edid, &erow) in &effect_displays {
        if used_eff_disp.contains(&edid) {
            continue;
        }
        if let Some(block) = render_pure_row(ctx, erow, &mut rem_hashes)
            && seen_rem.insert(block.clone())
        {
            if let Some(p) = ctx.repo().baked_path("RogueMiracleEffectDisplay") {
                rem_sources.insert(p.to_owned());
            }
            rem_blocks.push(block);
        }
    }
    for (&eid, &erow) in &effects {
        if used_eff.contains(&eid) {
            continue;
        }
        if let Some(block) = render_pure_row(ctx, erow, &mut rem_hashes)
            && seen_rem.insert(block.clone())
        {
            if let Some(p) = ctx.repo().baked_path("RogueMiracleEffect") {
                rem_sources.insert(p.to_owned());
            }
            rem_blocks.push(block);
        }
    }
    if !rem_blocks.is_empty() && !rem_hashes.is_empty() {
        docs.push(
            Document::new(
                "simulated_universe/curios/other_effects",
                Category::SimulatedUniverse,
                "curios",
                "",
                rem_blocks.join("\n\n"),
            )
            .with_source_files(rem_sources)
            .with_referenced_hash64(rem_hashes)
            .with_primary_ids(json!({ "subsystem": "curio_effects" }))
            .with_details(json!({ "entry_count": rem_blocks.len() })),
        );
    }

    docs
}

// ---------------------------------------------------------------------------
// 4. Blessings (1 file per official RogueBuffType Path + RogueEndlessMegaBuffDesc join!)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_blessings(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    handled_tables: &mut HashSet<String>,
) -> Vec<Document> {
    for stem in [
        "RogueBuff",
        "RogueTournBuff",
        "RogueMazeBuff",
        "RogueBuffType",
        "RogueTournBuffType",
        "RogueEndlessMegaBuffDesc",
    ] {
        if ctx.repo().table(stem).is_some() {
            handled_tables.insert(stem.to_owned());
        }
    }

    // Index Path titles from RogueBuffType and RogueTournBuffType
    let mut path_rows: BTreeMap<i64, (&str, &Value)> = BTreeMap::new();
    for stem in ["RogueBuffType", "RogueTournBuffType"] {
        for row in ctx.repo().rows(stem) {
            if let Some(pid) = first_i64(row, &["RogueBuffType", "ID"]) {
                path_rows.entry(pid).or_insert((stem, row));
            }
        }
    }

    // Map MazeBuffID -> path_id from RogueBuff and RogueTournBuff
    let mut buff_to_path: HashMap<i64, i64> = HashMap::new();
    let mut extra_unlock_by_path: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for stem in ["RogueBuff", "RogueTournBuff"] {
        for row in ctx.repo().rows(stem) {
            let pid = first_i64(row, &["RogueBuffType"]).unwrap_or(0);
            if let Some(bid) = first_i64(row, &["MazeBuffID", "BuffID"]) {
                buff_to_path.entry(bid).or_insert(pid);
            }
            extra_unlock_by_path.entry(pid).or_default().push(row);
        }
    }

    // Group RogueMazeBuff by path_id
    let mut buffs_by_path: BTreeMap<i64, Vec<(i64, &[&Value])>> = BTreeMap::new();
    for (&bid, rows) in &lookups.maze_buffs {
        let pid = buff_to_path.get(&bid).copied().unwrap_or(0);
        buffs_by_path
            .entry(pid)
            .or_default()
            .push((bid, rows.as_slice()));
    }

    let mut all_paths: BTreeSet<i64> = BTreeSet::new();
    all_paths.extend(path_rows.keys().copied());
    all_paths.extend(buffs_by_path.keys().copied());

    let mut docs = Vec::new();
    for pid in all_paths {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut title = String::new();
        let mut blocks: Vec<String> = Vec::new();
        let mut seen = HashSet::new();

        if let Some(&(ptable, prow)) = path_rows.get(&pid) {
            if let Some(p) = ctx.repo().baked_path(ptable) {
                source_files.insert(p.to_owned());
            }
            title = resolve_first_text(
                ctx,
                prow,
                &[
                    "RogueBuffTypeTitle",
                    "RogueBuffTypeName",
                    "RogueBuffTypeTextmapID",
                ],
                &mut doc_hashes,
            )
            .unwrap_or_default();
            for text in ctx.extract_all_value_texts_pure(prow, &mut doc_hashes) {
                if text != title && seen.insert(text.clone()) {
                    blocks.push(text);
                }
            }
        }

        if let Some(bentries) = buffs_by_path.get(&pid) {
            if let Some(p) = lookups.maze_buff_baked {
                source_files.insert(p.to_owned());
            }
            for &(_, rows) in bentries {
                let name = rows
                    .first()
                    .and_then(|r| {
                        resolve_first_text(ctx, r, &["BuffName", "Name", "Title"], &mut doc_hashes)
                    })
                    .unwrap_or_default();
                let desc = render_maze_buff_desc(ctx, rows, &mut doc_hashes).unwrap_or_default();
                let mut extras = Vec::new();
                for row in rows {
                    for (field, text) in ctx.extract_all_value_texts(row, &mut doc_hashes) {
                        if !is_title_field(&field)
                            && !is_buff_desc_field(&field)
                            && text != name
                            && text != desc
                            && !extras.contains(&text)
                        {
                            extras.push(text);
                        }
                    }
                }
                if name.is_empty() && desc.is_empty() && extras.is_empty() {
                    continue;
                }
                let mut entry = String::new();
                if !name.is_empty() && (!desc.is_empty() || !extras.is_empty()) {
                    let _ = writeln!(entry, "## {name}");
                } else if !name.is_empty() {
                    let _ = writeln!(entry, "{name}");
                }
                if !desc.is_empty() {
                    let _ = writeln!(entry, "{desc}");
                }
                for ex in extras {
                    let _ = writeln!(entry, "{ex}");
                }
                let trimmed = entry.trim_end().to_owned();
                if !trimmed.is_empty() && seen.insert(trimmed.clone()) {
                    blocks.push(trimmed);
                }
            }
        }

        if let Some(urows) = extra_unlock_by_path.get(&pid) {
            for &urow in urows {
                for text in ctx.extract_all_value_texts_pure(urow, &mut doc_hashes) {
                    if text != title && seen.insert(text.clone()) {
                        blocks.push(text);
                    }
                }
            }
        }

        if blocks.is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let slug = if pid == 0 {
            "other".to_owned()
        } else {
            pid.to_string()
        };
        docs.push(
            Document::new(
                format!("simulated_universe/blessings/{slug}"),
                Category::SimulatedUniverse,
                "blessings",
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "path_id": pid }))
            .with_details(json!({
                "path_id": pid,
                "entry_count": blocks.len(),
            })),
        );
    }

    // RogueEndlessMegaBuffDesc -> MazeBuff Lv.1 (#1..#4) + Max-Lv (#11..#14, offset +10) join!
    let mut endless_hashes = BTreeSet::new();
    let mut endless_sources = BTreeSet::new();
    let mut endless_blocks = Vec::new();
    for row in ctx.repo().rows("RogueEndlessMegaBuffDesc") {
        let Some(mb_id) = first_i64(row, &["MazeBuffID", "ID"]) else {
            continue;
        };
        let params = build_endless_mega_buff_params(mb_id, lookups);
        let mut parts = Vec::new();
        for field in ["BuffDesc", "BuffPreshowDesc"] {
            let rendered = if params.is_empty() {
                ctx.resolve_field(row, field, &mut endless_hashes)
            } else {
                ctx.resolve_field_with_f64_params(row, field, &params, &mut endless_hashes)
            };
            if let Some(s) = rendered
                && !s.is_empty()
                && !parts.contains(&s)
            {
                parts.push(s);
            }
        }
        if !parts.is_empty() {
            endless_blocks.push(parts.join("\n"));
        }
    }
    if !endless_blocks.is_empty() && !endless_hashes.is_empty() {
        if let Some(p) = ctx.repo().baked_path("RogueEndlessMegaBuffDesc") {
            endless_sources.insert(p.to_owned());
        }
        if let Some(p) = lookups.common_maze_buff_baked {
            endless_sources.insert(p.to_owned());
        }
        docs.push(
            Document::new(
                "simulated_universe/blessings/endless_mega_buffs",
                Category::SimulatedUniverse,
                "blessings",
                "",
                endless_blocks.join("\n\n"),
            )
            .with_source_files(endless_sources)
            .with_referenced_hash64(endless_hashes)
            .with_primary_ids(json!({ "subsystem": "endless_mega_buffs" }))
            .with_details(json!({ "entry_count": endless_blocks.len() })),
        );
    }

    docs
}

fn build_endless_mega_buff_params(maze_buff_id: i64, lookups: &RogueLookups<'_>) -> Vec<f64> {
    let Some(rows) = lookups.common_maze_buffs.get(&maze_buff_id) else {
        return Vec::new();
    };
    let Some(first) = rows.first() else {
        return Vec::new();
    };
    let lv1 = crate::context::find_sibling_numeric_params(first);
    let lv_max = rows
        .last()
        .map(|r| crate::context::find_sibling_numeric_params(r))
        .unwrap_or_default();

    let mut out = lv1;
    if !lv_max.is_empty() {
        if out.len() < 10 {
            out.resize(10, 0.0);
        }
        out.extend(lv_max);
    }
    out
}

// ---------------------------------------------------------------------------
// 5. Scepters & Components (RogueMagicUnit / RogueMagicScepterDisplay -> RogueMagicMazeBuff!)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_scepters_and_components(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    handled_tables: &mut HashSet<String>,
) -> Vec<Document> {
    for stem in [
        "RogueMagicScepter",
        "RogueMagicScepterDisplay",
        "RogueMagicUnit",
        "RogueMagicUnitDisplay",
        "RogueMagicMazeBuff",
    ] {
        if ctx.repo().table(stem).is_some() {
            handled_tables.insert(stem.to_owned());
        }
    }

    // ScepterID -> StaffMazeBuffID
    let mut scepter_staff_buff: HashMap<i64, i64> = HashMap::new();
    for row in ctx.repo().rows("RogueMagicScepter") {
        if let Some(sid) = first_i64(row, &["ScepterID", "ID"])
            && let Some(bid) = first_i64(row, &["StaffMazeBuffID"])
        {
            scepter_staff_buff.entry(sid).or_insert(bid);
        }
    }

    let mut used_magic_buff_ids: HashSet<i64> = HashSet::new();
    let mut docs = Vec::new();

    // 5a. 1 file per Scepter (`simulated_universe/scepters/{scepter_id}`)
    let mut scepter_displays: Vec<(i64, &Value)> = ctx
        .repo()
        .rows("RogueMagicScepterDisplay")
        .iter()
        .filter_map(|r| Some((first_i64(r, &["ScepterID", "ID"])?, r)))
        .collect();
    scepter_displays.sort_by_key(|(id, _)| *id);

    for (sid, drow) in scepter_displays {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = ctx.repo().baked_path("RogueMagicScepterDisplay") {
            source_files.insert(p.to_owned());
        }

        let title = resolve_first_text(
            ctx,
            drow,
            &["ScepterName", "Name", "Title"],
            &mut doc_hashes,
        )
        .unwrap_or_default();

        let buff_rows = scepter_staff_buff
            .get(&sid)
            .and_then(|bid| {
                used_magic_buff_ids.insert(*bid);
                lookups.magic_maze_buffs.get(bid)
            })
            .map(Vec::as_slice);
        if buff_rows.is_some() {
            if let Some(p) = ctx.repo().baked_path("RogueMagicScepter") {
                source_files.insert(p.to_owned());
            }
            if let Some(p) = lookups.magic_maze_buff_baked {
                source_files.insert(p.to_owned());
            }
        }

        let mut parts: Vec<String> = Vec::new();
        // Expand ScepterTriggerDesc with RogueMagicMazeBuff multi-level ParamList!
        if let Some(trig_val) = drow.field("ScepterTriggerDesc")
            && let Some(trig_h64) = value_to_text_hash64(trig_val)
            && let Some(rendered) =
                resolve_hash_with_buff_rows(ctx, trig_h64, buff_rows, &mut doc_hashes)
            && !rendered.is_empty()
        {
            parts.push(rendered);
        }
        if let Some(brows) = buff_rows
            && let Some(bdesc) = render_maze_buff_desc(ctx, brows, &mut doc_hashes)
            && !parts.contains(&bdesc)
        {
            parts.push(bdesc);
        }
        if let Some(bg) =
            resolve_first_text(ctx, drow, &["ScepterBGDesc", "BGDesc"], &mut doc_hashes)
            && !parts.contains(&bg)
        {
            parts.push(bg);
        }
        for (field, text) in ctx.extract_all_value_texts(drow, &mut doc_hashes) {
            let leaf = field.rsplit('.').next().unwrap_or(&field);
            if !is_title_field(&field)
                && leaf != "ScepterTriggerDesc"
                && text != title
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
                format!("simulated_universe/scepters/{sid}"),
                Category::SimulatedUniverse,
                "scepters",
                title,
                parts.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "scepter_id": sid }))
            .with_details(json!({
                "scepter_id": sid,
                "staff_maze_buff_id": scepter_staff_buff.get(&sid).copied(),
            })),
        );
    }

    // 5b. Components (`RogueMagicUnit` joined to `RogueMagicMazeBuff[(MagicUnitMazeBuffID, MagicUnitLevel)]`)
    let mut units_by_id: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in ctx.repo().rows("RogueMagicUnit") {
        if let Some(uid) = first_i64(row, &["MagicUnitID", "ID"]) {
            units_by_id.entry(uid).or_default().push(row);
        }
    }

    let mut comp_hashes = BTreeSet::new();
    let mut comp_sources = BTreeSet::new();
    let mut comp_blocks: Vec<String> = Vec::new();
    let mut seen_comp = HashSet::new();

    for mut rows in units_by_id.into_values() {
        rows.sort_by_key(|r| first_i64(r, &["MagicUnitLevel", "Lv", "Level"]).unwrap_or(1));
        let Some(first) = rows.first().copied() else {
            continue;
        };

        let mut buff_rows_for_unit: Vec<&Value> = Vec::new();
        let mut unit_name = String::new();
        for &urow in &rows {
            if let Some(bid) = first_i64(urow, &["MagicUnitMazeBuffID"]) {
                used_magic_buff_ids.insert(bid);
                let lv = first_i64(urow, &["MagicUnitLevel", "Lv", "Level"]).unwrap_or(1);
                if let Some(&brow) = lookups.magic_maze_buffs_by_lv.get(&(bid, lv)) {
                    if unit_name.is_empty()
                        && let Some(n) =
                            resolve_first_text(ctx, brow, &["BuffName", "Name"], &mut comp_hashes)
                    {
                        unit_name = n;
                    }
                    buff_rows_for_unit.push(brow);
                } else if let Some(bvec) = lookups.magic_maze_buffs.get(&bid) {
                    if unit_name.is_empty()
                        && let Some(first_b) = bvec.first()
                        && let Some(n) = resolve_first_text(
                            ctx,
                            first_b,
                            &["BuffName", "Name"],
                            &mut comp_hashes,
                        )
                    {
                        unit_name = n;
                    }
                    buff_rows_for_unit.extend(bvec.iter().copied());
                }
            }
        }

        let desc_opt = first
            .field("MagicUnitDesc")
            .and_then(value_to_text_hash64)
            .and_then(|h| {
                resolve_hash_with_buff_rows(
                    ctx,
                    h,
                    (!buff_rows_for_unit.is_empty()).then_some(buff_rows_for_unit.as_slice()),
                    &mut comp_hashes,
                )
            });

        // Also track MagicUnitSimpleDesc hash without duplicating identical text
        let simple_opt = first
            .field("MagicUnitSimpleDesc")
            .and_then(value_to_text_hash64)
            .and_then(|h| {
                resolve_hash_with_buff_rows(
                    ctx,
                    h,
                    (!buff_rows_for_unit.is_empty()).then_some(buff_rows_for_unit.as_slice()),
                    &mut comp_hashes,
                )
            });

        // Track hashes from any level-specific MagicUnitDesc/SimpleDesc rows
        for &urow in rows.iter().skip(1) {
            let lv = first_i64(urow, &["MagicUnitLevel", "Lv", "Level"]).unwrap_or(1);
            let single_brow = first_i64(urow, &["MagicUnitMazeBuffID"])
                .and_then(|bid| lookups.magic_maze_buffs_by_lv.get(&(bid, lv)).copied());
            let slice_opt = single_brow.as_ref().map(std::slice::from_ref);
            for df in ["MagicUnitDesc", "MagicUnitSimpleDesc"] {
                if let Some(h) = urow.field(df).and_then(value_to_text_hash64) {
                    let _ = resolve_hash_with_buff_rows(ctx, h, slice_opt, &mut comp_hashes);
                }
            }
        }

        let mut block = String::new();
        if !unit_name.is_empty() {
            let _ = writeln!(block, "## {unit_name}");
        }
        if let Some(ref d) = desc_opt
            && !d.is_empty()
        {
            let _ = writeln!(block, "{d}");
        } else if let Some(ref sd) = simple_opt
            && !sd.is_empty()
        {
            let _ = writeln!(block, "{sd}");
        }
        let trimmed = block.trim_end().to_owned();
        if !trimmed.is_empty() && seen_comp.insert(trimmed.clone()) {
            comp_blocks.push(trimmed);
        }
    }

    // Also include any unreferenced RogueMagicMazeBuff entries
    for (&bid, brows) in &lookups.magic_maze_buffs {
        if used_magic_buff_ids.contains(&bid) {
            continue;
        }
        let name = brows
            .first()
            .and_then(|r| resolve_first_text(ctx, r, &["BuffName", "Name"], &mut comp_hashes))
            .unwrap_or_default();
        let desc = render_maze_buff_desc(ctx, brows, &mut comp_hashes).unwrap_or_default();
        if name.is_empty() && desc.is_empty() {
            continue;
        }
        let mut block = String::new();
        if !name.is_empty() && !desc.is_empty() {
            let _ = writeln!(block, "## {name}");
            let _ = writeln!(block, "{desc}");
        } else if !name.is_empty() {
            let _ = writeln!(block, "{name}");
        } else {
            let _ = writeln!(block, "{desc}");
        }
        let trimmed = block.trim_end().to_owned();
        if seen_comp.insert(trimmed.clone()) {
            comp_blocks.push(trimmed);
        }
    }

    if !comp_blocks.is_empty() && !comp_hashes.is_empty() {
        if let Some(p) = ctx.repo().baked_path("RogueMagicUnit") {
            comp_sources.insert(p.to_owned());
        }
        if let Some(p) = lookups.magic_maze_buff_baked {
            comp_sources.insert(p.to_owned());
        }
        let mode_title = resolve_mode_title(ctx, lookups, 501, &mut comp_hashes, &mut comp_sources);
        docs.push(
            Document::new(
                "simulated_universe/scepters/components",
                Category::SimulatedUniverse,
                "scepters",
                mode_title,
                comp_blocks.join("\n\n"),
            )
            .with_source_files(comp_sources)
            .with_referenced_hash64(comp_hashes)
            .with_primary_ids(json!({ "subsystem": "magic_components" }))
            .with_details(json!({ "entry_count": comp_blocks.len() })),
        );
    }

    docs
}

fn resolve_hash_with_buff_rows(
    ctx: &LangContext<'_>,
    h64: u64,
    buff_rows: Option<&[&Value]>,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let Some(rows) = buff_rows else {
        return ctx.resolve_hash(h64, doc_hashes);
    };
    let param_vecs: Vec<Vec<i64>> = rows
        .iter()
        .map(|r| extract_row_params(r))
        .filter(|v| !v.is_empty())
        .collect();
    if param_vecs.len() > 1 {
        let slices: Vec<&[i64]> = param_vecs.iter().map(Vec::as_slice).collect();
        ctx.resolve_hash_with_params(h64, &ParamSpec::Multi(&slices), doc_hashes)
    } else if let Some(single) = param_vecs.first() {
        ctx.resolve_hash_with_params(h64, &ParamSpec::Single(single), doc_hashes)
    } else {
        ctx.resolve_hash(h64, doc_hashes)
    }
}

// ---------------------------------------------------------------------------
// 6. Stories (Aeon / DLC / Nous / Magic — 1 file per narrative story!)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_stories(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    used_b1_paths: &mut BTreeSet<String>,
    used_option_displays: &mut HashSet<i64>,
    handled_tables: &mut HashSet<String>,
) -> Vec<Document> {
    let story_specs: &[(&str, &str, &[&str], &[&str])] = &[
        (
            "RogueAeonStoryConfig",
            "aeon",
            &["AeonStoryID", "ID"],
            &["AeonStory_Name", "Title", "Name"],
        ),
        (
            "RogueDLCMainStory",
            "dlc_main",
            &["MainStoryID", "ID"],
            &["MainStoryName", "Title", "Name"],
        ),
        (
            "RogueDLCSubStory",
            "dlc_sub",
            &["RogueDLCSubStoryID", "ID"],
            &["SubStoryName", "Title", "Name"],
        ),
        (
            "RogueNousMainStory",
            "nous_main",
            &["StoryID", "ID"],
            &["MainStoryName", "Title", "Name"],
        ),
        (
            "RogueNousSubStory",
            "nous_sub",
            &["StoryID", "ID"],
            &["SubStoryName", "StoryName", "Title", "Name"],
        ),
        (
            "RogueMagicStory",
            "magic",
            &["StoryID", "ID"],
            &["StoryName", "Title", "Name"],
        ),
    ];

    let mut docs = Vec::new();
    for &(stem, prefix, id_fields, title_fields) in story_specs {
        if ctx.repo().table(stem).is_some() {
            handled_tables.insert(stem.to_owned());
        }
        let table_baked = ctx.repo().baked_path(stem);
        let mut rows: Vec<(i64, &Value)> = ctx
            .repo()
            .rows(stem)
            .iter()
            .filter_map(|r| Some((first_i64(r, id_fields)?, r)))
            .collect();
        rows.sort_by_key(|(id, _)| *id);

        let mut seen_ids = HashSet::new();
        for (sid, row) in rows {
            if !seen_ids.insert(sid) {
                continue;
            }
            let mut doc_hashes = BTreeSet::new();
            let mut source_files = BTreeSet::new();
            if let Some(p) = table_baked {
                source_files.insert(p.to_owned());
            }

            let title =
                resolve_first_text(ctx, row, title_fields, &mut doc_hashes).unwrap_or_default();

            let mut prose: Vec<String> = Vec::new();
            for (field, text) in ctx.extract_all_value_texts(row, &mut doc_hashes) {
                if !is_title_field(&field) && text != title && !prose.contains(&text) {
                    prose.push(text);
                }
            }

            let mut state = DialogueWalkState::new();
            if let Some(lg_path) = first_str(row, &["LevelGraphPath", "DialoguePath", "ActPath"])
                .filter(|s| !s.is_empty())
                && let Some(act_baked) = ctx.repo().resolve_json_to_baked_path(lg_path)
            {
                used_b1_paths.insert(act_baked.clone());
                source_files.insert(act_baked.clone());

                let opt_map = if let Some(opt_rel) =
                    first_str(row, &["OptionPath", "DialogueOptionPath"]).filter(|s| !s.is_empty())
                    && let Some(opt_baked) = ctx.repo().resolve_json_to_baked_path(opt_rel)
                {
                    used_b1_paths.insert(opt_baked.clone());
                    source_files.insert(opt_baked.clone());
                    load_option_map(ctx, &opt_baked)
                } else {
                    BTreeMap::new()
                };

                if let Ok(Some(val)) = ctx.repo().decode_config_shared(&act_baked) {
                    walk_dialogue_graph(
                        ctx,
                        &val,
                        &opt_map,
                        lookups,
                        &mut state,
                        &mut doc_hashes,
                        used_option_displays,
                    );
                }
            }
            if state.used_talk_sentence
                && let Some(p) = lookups.talk_sentence_baked
            {
                source_files.insert(p.to_owned());
            }
            if state.used_option_display
                && let Some(p) = lookups.option_display_baked
            {
                source_files.insert(p.to_owned());
            }

            let mut body_parts = Vec::new();
            body_parts.extend(prose);
            if !state.lines.is_empty() {
                if !body_parts.is_empty() {
                    body_parts.push("---".to_owned());
                }
                body_parts.push(state.lines.join("\n"));
            }
            if body_parts.is_empty() && !title.is_empty() {
                body_parts.push(title.clone());
            }
            if body_parts.is_empty() || doc_hashes.is_empty() {
                continue;
            }

            docs.push(
                Document::new(
                    format!("simulated_universe/stories/{prefix}_{sid}"),
                    Category::SimulatedUniverse,
                    "stories",
                    title,
                    body_parts.join("\n\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "story_group": prefix, "story_id": sid }))
                .with_details(json!({
                    "source_table": stem,
                    "story_id": sid,
                    "speakers": state.speakers.into_iter().collect::<Vec<_>>(),
                    "choice_count": state.choice_count,
                })),
            );
        }
    }

    docs
}

// ---------------------------------------------------------------------------
// 7. Unattached B1 Rogue Dialogues (partitioned cleanly by mode: magic/tourn/nous/swarm/classic)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_unattached_dialogues(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    used_b1_paths: &BTreeSet<String>,
    used_option_displays: &mut HashSet<i64>,
) -> Vec<Document> {
    struct ScriptChunk {
        text: String,
        hashes: BTreeSet<u64>,
        sources: BTreeSet<String>,
    }

    let mut unattached_paths: BTreeSet<String> = BTreeSet::new();
    for prefix in ["Config/Level/RogueDialogue/", "Config/Level/Rogue/"] {
        for p in ctx.repo().iter_paths_with_prefix(prefix) {
            if !used_b1_paths.contains(p) {
                unattached_paths.insert(p.to_owned());
            }
        }
    }

    let mut dir_opts: BTreeMap<String, (BTreeMap<i64, i64>, Vec<String>)> = BTreeMap::new();
    for path in &unattached_paths {
        let base = path.rsplit('/').next().unwrap_or(path);
        if base.starts_with("Opt") || path.contains("/Opt/") {
            let dir = parent_dir(path);
            let map = load_option_map(ctx, path);
            if !map.is_empty() {
                let entry = dir_opts.entry(dir.to_owned()).or_default();
                entry.0.extend(map);
                entry.1.push(path.clone());
            }
        }
    }

    let mut scripts_by_mode: BTreeMap<(&'static str, i64), Vec<ScriptChunk>> = BTreeMap::new();
    for path in &unattached_paths {
        let base = path.rsplit('/').next().unwrap_or(path);
        if base.starts_with("Opt")
            || path.contains("/Opt/")
            || base.starts_with("RogueNPC")
            || path.contains("/RogueNPC/")
        {
            continue;
        }
        let Ok(Some(val)) = ctx.repo().decode_config_shared(path) else {
            continue;
        };
        let dir = parent_dir(path);
        let empty = BTreeMap::new();
        let (opt_map, opt_sources) = dir_opts
            .get(dir)
            .map_or((&empty, &[][..]), |(m, s)| (m, s.as_slice()));

        let mut local_hashes = BTreeSet::new();
        let mut state = DialogueWalkState::new();
        walk_dialogue_graph(
            ctx,
            &val,
            opt_map,
            lookups,
            &mut state,
            &mut local_hashes,
            used_option_displays,
        );
        if state.lines.is_empty() || local_hashes.is_empty() {
            continue;
        }
        let mut sources = BTreeSet::new();
        sources.insert(path.clone());
        for os in opt_sources {
            sources.insert(os.clone());
        }
        if state.used_talk_sentence
            && let Some(p) = lookups.talk_sentence_baked
        {
            sources.insert(p.to_owned());
        }
        if state.used_option_display
            && let Some(p) = lookups.option_display_baked
        {
            sources.insert(p.to_owned());
        }
        let mode_key = classify_unattached_dialogue_mode(path);
        scripts_by_mode
            .entry(mode_key)
            .or_default()
            .push(ScriptChunk {
                text: state.lines.join("\n"),
                hashes: local_hashes,
                sources,
            });
    }

    if scripts_by_mode.is_empty() {
        return Vec::new();
    }

    let mut docs = Vec::new();
    for ((mode_slug, sub_mode), scripts) in scripts_by_mode {
        for (shard_idx, chunk) in scripts.chunks(UNATTACHED_OCCURRENCE_SHARD).enumerate() {
            let mut doc_hashes = BTreeSet::new();
            let mut source_files = BTreeSet::new();
            let mut parts = Vec::with_capacity(chunk.len());
            for s in chunk {
                doc_hashes.extend(s.hashes.iter().copied());
                source_files.extend(s.sources.iter().cloned());
                parts.push(s.text.as_str());
            }
            if doc_hashes.is_empty() {
                continue;
            }
            let mode_title =
                resolve_mode_title(ctx, lookups, sub_mode, &mut doc_hashes, &mut source_files);
            docs.push(
                Document::new(
                    format!("simulated_universe/occurrences/{mode_slug}_{shard_idx:02}"),
                    Category::SimulatedUniverse,
                    "occurrences",
                    mode_title.clone(),
                    parts.join("\n\n---\n\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "mode": mode_slug, "shard_index": shard_idx }))
                .with_details(json!({
                    "mode": mode_slug,
                    "mode_name": mode_title,
                    "sub_mode_id": sub_mode,
                    "shard_index": shard_idx,
                    "dialogue_count": chunk.len(),
                })),
            );
        }
    }
    docs
}

/// Classifies an unjoined `B1` `RogueDialogue` / `Rogue` graph path into one of the five
/// official Simulated Universe modes `(slug, RogueCommonModeTitle.SubMode)`.
fn classify_unattached_dialogue_mode(path: &str) -> (&'static str, i64) {
    let lower = path.to_ascii_lowercase();
    let num = extract_trailing_number(path);

    // 1. Unknowable Domain (`不可知域`, SubMode 501):
    //    `RogueEventMagic/Event05*` and `RogueNpcDialogEvent/Act/Act403057000..=403059999`
    //    (including the Polka Kakam / Screwllum Soliton Algorithm climax `Act403059150..403059420`).
    if lower.contains("rogueeventmagic")
        || lower.contains("roguemagic")
        || lower.contains("/event05")
        || (lower.contains("roguenpcdialogevent")
            && num.is_some_and(|n| (403_057_000..=403_059_999).contains(&n)))
    {
        return ("magic", 501);
    }

    // 2. Divergent Universe (`階差宇宙`, SubMode 301):
    //    `RogueEventTourn*`, `Event04*`/`Event06*`/`Event07*`, and
    //    `RogueNpcDialogEvent/Act/Act403817000..=403899999`.
    if lower.contains("rogueeventtourn")
        || lower.contains("roguetourn")
        || lower.contains("roguepersona")
        || lower.contains("/event04")
        || lower.contains("/event06")
        || lower.contains("/event07")
        || (lower.contains("roguenpcdialogevent")
            && num.is_some_and(|n| (403_817_000..=403_899_999).contains(&n)))
    {
        return ("tourn", 301);
    }

    // 3. Gold and Gears (`黄金と機械`, SubMode 202):
    //    `RogueNous*`, `Rogue140/*`, `Event02*`/`Event03*`, and
    //    `RogueNpcDialogEvent/Act/Act403056000..=403056999`.
    if lower.contains("roguenous")
        || lower.contains("/rogue140/")
        || lower.contains("/event02")
        || lower.contains("/event03")
        || (lower.contains("roguenpcdialogevent")
            && num.is_some_and(|n| (403_056_000..=403_056_999).contains(&n)))
    {
        return ("nous", 202);
    }

    // 4. Swarm Disaster (`宇宙の蝗害`, SubMode 201):
    //    `RogueDLC*`, `Rogue130/*`, `Event01*`, and
    //    `RogueNpcDialogEvent/Act/Act403050000..=403055999`.
    if lower.contains("roguedlc")
        || lower.contains("/rogue130/")
        || lower.contains("/event01")
        || (lower.contains("roguenpcdialogevent")
            && num.is_some_and(|n| (403_050_000..=403_055_999).contains(&n)))
    {
        return ("swarm", 201);
    }

    // 5. Base Simulated Universe (`模擬宇宙`, SubMode 101).
    ("classic", 101)
}

fn extract_unreferenced_option_displays(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    used_option_displays: &HashSet<i64>,
) -> Option<Document> {
    let mut rem: Vec<i64> = lookups
        .option_displays
        .keys()
        .copied()
        .filter(|id| !used_option_displays.contains(id))
        .collect();
    rem.sort_unstable();

    let mut doc_hashes = BTreeSet::new();
    let mut lines = Vec::new();
    let mut seen = HashSet::new();
    let mut dummy = HashSet::new();
    for did in rem {
        if let Some(rendered) =
            render_option_display(ctx, did, lookups, &mut doc_hashes, &mut dummy)
            && seen.insert(rendered.clone())
        {
            lines.push(rendered);
        }
    }
    if lines.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let mut source_files = BTreeSet::new();
    if let Some(p) = lookups.option_display_baked {
        source_files.insert(p.to_owned());
    }
    Some(
        Document::new(
            "simulated_universe/occurrences/dialogue_options",
            Category::SimulatedUniverse,
            "occurrences",
            "",
            lines.join("\n\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "subsystem": "dialogue_options" }))
        .with_details(json!({ "entry_count": lines.len() })),
    )
}

// ---------------------------------------------------------------------------
// 9. Divergent Universe Weekly (`RogueTournWeeklyDisplay.DescParams` -> `RogueHyperParamType`!)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_tourn_weekly(
    ctx: &LangContext<'_>,
    lookups: &RogueLookups<'_>,
    handled_tables: &mut HashSet<String>,
) -> Option<Document> {
    ctx.repo().table("RogueTournWeeklyDisplay")?;
    handled_tables.insert("RogueTournWeeklyDisplay".to_owned());

    let hyper_index = build_hyper_param_index(ctx, lookups);
    let mut rows: Vec<(i64, &Value)> = ctx
        .repo()
        .rows("RogueTournWeeklyDisplay")
        .iter()
        .filter_map(|r| Some((first_i64(r, &["WeeklyDisplayID", "ID"])?, r)))
        .collect();
    rows.sort_by_key(|(id, _)| *id);

    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    if let Some(p) = ctx.repo().baked_path("RogueTournWeeklyDisplay") {
        source_files.insert(p.to_owned());
    }

    let mut blocks = Vec::new();
    let mut seen = HashSet::new();
    for (_, row) in rows {
        let Some(raw_text) = ctx.resolve_field(row, "WeeklyDisplayContent", &mut doc_hashes) else {
            continue;
        };
        if raw_text.is_empty() {
            continue;
        }
        let mut rendered = raw_text;
        if let Some(params_list) = row.field("DescParams").and_then(Value::as_list) {
            let mut resolved_params: Vec<String> = Vec::with_capacity(params_list.len());
            for item in params_list {
                let p_val = resolve_hyper_param(ctx, item, &hyper_index, &mut doc_hashes);
                resolved_params.push(p_val);
            }
            rendered = substitute_bare_string_params(&rendered, &resolved_params);
        }
        if seen.insert(rendered.clone()) {
            blocks.push(rendered);
        }
    }

    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    let mode_title = resolve_mode_title(ctx, lookups, 301, &mut doc_hashes, &mut source_files);
    Some(
        Document::new(
            "simulated_universe/modes/divergent_universe_weekly",
            Category::SimulatedUniverse,
            "modes",
            mode_title,
            blocks.join("\n\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "subsystem": "divergent_universe_weekly" }))
        .with_details(json!({ "entry_count": blocks.len() })),
    )
}

#[derive(Default)]
#[allow(clippy::struct_field_names)]
struct HyperParamIndex {
    buff_names: HashMap<i64, u64>,
    miracle_names: HashMap<i64, u64>,
    formula_names: HashMap<i64, u64>,
    magic_unit_names: HashMap<i64, u64>,
    scepter_names: HashMap<i64, u64>,
    titan_bless_names: HashMap<i64, u64>,
    hex_names: HashMap<i64, u64>,
    keyword_names: HashMap<i64, u64>,
    room_comp_names: HashMap<i64, u64>,
    room_attr_names: HashMap<i64, u64>,
    persona_style_names: HashMap<i64, u64>,
    magic_area_names: HashMap<i64, u64>,
}

#[allow(clippy::too_many_lines)]
fn build_hyper_param_index(ctx: &LangContext<'_>, lookups: &RogueLookups<'_>) -> HyperParamIndex {
    let repo = ctx.repo();
    let mut idx = HyperParamIndex::default();

    for (&bid, rows) in &lookups.maze_buffs {
        if let Some(h) = rows
            .first()
            .and_then(|r| r.field("BuffName").and_then(value_to_text_hash64))
        {
            idx.buff_names.insert(bid, h);
        }
    }
    for (&bid, rows) in &lookups.common_maze_buffs {
        if let Some(h) = rows
            .first()
            .and_then(|r| r.field("BuffName").and_then(value_to_text_hash64))
        {
            idx.buff_names.entry(bid).or_insert(h);
        }
    }

    // Miracles
    let mut disp_names: HashMap<i64, u64> = HashMap::new();
    for stem in ["RogueMiracleDisplay", "RogueTournMiracleDisplay"] {
        for r in repo.rows(stem) {
            if let Some(did) = first_i64(r, &["MiracleDisplayID", "ID"])
                && let Some(h) = r.field("MiracleName").and_then(value_to_text_hash64)
            {
                disp_names.insert(did, h);
                idx.miracle_names.entry(did).or_insert(h);
            }
        }
    }
    for stem in ["RogueMiracle", "RogueMagicMiracle", "RogueTournMiracle"] {
        for r in repo.rows(stem) {
            if let Some(mid) = first_i64(r, &["MiracleID", "ID"])
                && let Some(did) = first_i64(r, &["MiracleDisplayID"])
                && let Some(&h) = disp_names.get(&did)
            {
                idx.miracle_names.insert(mid, h);
            }
        }
    }

    // Formulas
    for (&did, &drow) in &lookups.formula_displays {
        if let Some(h) = drow.field("FormulaName").and_then(value_to_text_hash64) {
            idx.formula_names.insert(did, h);
        }
    }
    for r in repo.rows("RogueTournFormula") {
        if let Some(fid) = first_i64(r, &["FormulaID", "ID"]) {
            let did = first_i64(r, &["FormulaDisplayID", "DisplayID"]).unwrap_or(fid);
            if let Some(&h) = idx.formula_names.get(&did) {
                idx.formula_names.insert(fid, h);
            } else if let Some(bid) = first_i64(r, &["MazeBuffID"])
                && let Some(&h) = idx.buff_names.get(&bid)
            {
                idx.formula_names.insert(fid, h);
            }
        }
    }

    // Magic units & scepters
    for r in repo.rows("RogueMagicUnit") {
        if let Some(uid) = first_i64(r, &["MagicUnitID", "ID"])
            && let Some(bid) = first_i64(r, &["MagicUnitMazeBuffID"])
            && let Some(brows) = lookups.magic_maze_buffs.get(&bid)
            && let Some(h) = brows
                .first()
                .and_then(|b| b.field("BuffName").and_then(value_to_text_hash64))
        {
            idx.magic_unit_names.entry(uid).or_insert(h);
        }
    }
    for r in repo.rows("RogueMagicScepterDisplay") {
        if let Some(sid) = first_i64(r, &["ScepterID", "ID"])
            && let Some(h) = r.field("ScepterName").and_then(value_to_text_hash64)
        {
            idx.scepter_names.insert(sid, h);
        }
    }

    // TitanBless, Hex, Keyword, RoomComp, RoomAttr, PersonaStyle, MagicArea
    for r in repo.rows("RogueTournTitanBless") {
        if let Some(id) = first_i64(r, &["TitanBlessID", "ID"])
            && let Some(h) = first_text_id_on_row(r).or_else(|| {
                first_i64(r, &["MazeBuffID"]).and_then(|b| idx.buff_names.get(&b).copied())
            })
        {
            idx.titan_bless_names.entry(id).or_insert(h);
        }
    }
    for stem in ["RogueTournHex", "RogueHex"] {
        for r in repo.rows(stem) {
            if let Some(id) = extract_row_id_i64(r)
                && let Some(h) = first_text_id_on_row(r)
            {
                idx.hex_names.entry(id).or_insert(h);
            }
        }
    }
    let mut extra_eff_names: HashMap<i64, u64> = HashMap::new();
    for r in repo.rows_with_ld("ExtraEffectConfig") {
        if let Some(eid) = first_i64(r, &["ExtraEffectID", "ID"])
            && let Some(h) = r.field("ExtraEffectName").and_then(value_to_text_hash64)
        {
            extra_eff_names.insert(eid, h);
        }
    }
    for stem in ["RogueKeyword", "RogueTournKeyword"] {
        for r in repo.rows(stem) {
            if let Some(kid) = first_i64(r, &["KeywordID", "ID"]).or_else(|| extract_row_id_i64(r))
                && let Some(h) = r
                    .field("KeywordName")
                    .and_then(value_to_text_hash64)
                    .or_else(|| first_text_id_on_row(r))
                    .or_else(|| {
                        first_i64(r, &["KeywordExtraEffect", "ExtraEffect"])
                            .and_then(|eid| extra_eff_names.get(&eid).copied())
                    })
            {
                idx.keyword_names.insert(kid, h);
            }
        }
    }
    for r in repo.rows("RoguePersonaRoomCompType") {
        if let Some(id) = extract_row_id_i64(r)
            && let Some(h) = first_text_id_on_row(r)
        {
            idx.room_comp_names.insert(id, h);
        }
    }
    for r in repo.rows("RoguePersonaRoomAttribute") {
        if let Some(id) = extract_row_id_i64(r)
            && let Some(h) = first_text_id_on_row(r)
        {
            idx.room_attr_names.insert(id, h);
        }
    }
    for stem in ["RoguePersonaStyle", "RoguePersonaStyleDisplay"] {
        for r in repo.rows(stem) {
            if let Some(id) = extract_row_id_i64(r)
                && let Some(h) = first_text_id_on_row(r)
            {
                idx.persona_style_names.entry(id).or_insert(h);
            }
        }
    }
    for r in repo.rows("RogueMagicArea") {
        if let Some(id) = extract_row_id_i64(r)
            && let Some(h) = first_text_id_on_row(r)
        {
            idx.magic_area_names.entry(id).or_insert(h);
        }
    }

    idx
}

fn resolve_hyper_param(
    ctx: &LangContext<'_>,
    item: &Value,
    idx: &HyperParamIndex,
    doc_hashes: &mut BTreeSet<u64>,
) -> String {
    let Some(fields) = item.as_obj() else {
        return String::new();
    };
    let mut param_type: Option<i64> = None;
    let mut val_str: Option<&str> = None;
    for (k, v) in fields {
        if k == "$type" || k == "$type_id" {
            continue;
        }
        if param_type.is_none()
            && let Some(n) = v.as_i64()
        {
            param_type = Some(n);
        } else if val_str.is_none()
            && let Some(s) = v.as_str()
        {
            val_str = Some(s);
        }
    }
    let raw = val_str.unwrap_or("");
    let Some(pt) = param_type else {
        return raw.to_owned();
    };
    if pt == 1 {
        return raw.to_owned();
    }
    let Ok(id) = raw.trim().parse::<i64>() else {
        return raw.to_owned();
    };
    let hash_opt = match pt {
        100 => idx.buff_names.get(&id).copied(),
        101 => idx.miracle_names.get(&id).copied(),
        102 => idx.formula_names.get(&id).copied(),
        103 => idx.magic_unit_names.get(&id).copied(),
        104 => idx.scepter_names.get(&id).copied(),
        105 => idx.titan_bless_names.get(&id).copied(),
        106 => idx.hex_names.get(&id).copied(),
        107 => idx.keyword_names.get(&id).copied(),
        108 => idx.room_comp_names.get(&id).copied(),
        109 => idx.room_attr_names.get(&id).copied(),
        110 => idx.persona_style_names.get(&id).copied(),
        200 => idx.magic_area_names.get(&id).copied(),
        _ => None,
    };
    hash_opt
        .and_then(|h| ctx.resolve_hash(h, doc_hashes))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| raw.to_owned())
}

fn substitute_bare_string_params(input: &str, params: &[String]) -> String {
    if params.is_empty() || !input.contains('#') {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len() + 32);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#'
            && (i == 0
                || !matches!(bytes[i - 1], b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'&'))
        {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1
                && (j >= bytes.len()
                    || !matches!(bytes[j], b'[' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b':'))
                && let Ok(one_based) = input[i + 1..j].parse::<usize>()
                && one_based >= 1
                && let Some(rep) = params.get(one_based - 1)
                && !rep.is_empty()
            {
                out.push_str(rep);
                i = j;
                continue;
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

// ---------------------------------------------------------------------------
// 10. Remaining Mode-Specific Tables (grouped by official RogueCommonModeTitle)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_remaining_by_mode(
    ctx: &LangContext<'_>,
    rogue_tables: &[String],
    lookups: &RogueLookups<'_>,
    handled_tables: &HashSet<String>,
) -> Vec<Document> {
    let mut grouped: BTreeMap<(&'static str, i64), Vec<&str>> = BTreeMap::new();
    for stem in rogue_tables {
        if handled_tables.contains(stem) {
            continue;
        }
        let key = classify_mode_bucket(stem);
        grouped.entry(key).or_default().push(stem.as_str());
    }

    let mut docs = Vec::new();
    for ((slug, sub_mode), tables) in grouped {
        struct ModeEntry {
            block: String,
            hashes: BTreeSet<u64>,
            baked_path: String,
            stem: String,
        }

        let mut entries: Vec<ModeEntry> = Vec::new();
        let mut seen_blocks: HashMap<String, usize> = HashMap::new();

        for &stem in &tables {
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
                .map(|(i, r)| (extract_row_id_i64(r), i, r))
                .collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

            for (_, _, row) in sorted {
                let mut local_hashes = BTreeSet::new();
                let block_opt = if stem == "RogueNousDiceBranch" {
                    render_nous_dice_branch(ctx, row, &mut local_hashes)
                } else {
                    render_pure_row(ctx, row, &mut local_hashes)
                };
                let Some(block) = block_opt else {
                    continue;
                };
                if local_hashes.is_empty() {
                    continue;
                }
                if let Some(&idx) = seen_blocks.get(&block) {
                    entries[idx].hashes.extend(local_hashes);
                } else {
                    seen_blocks.insert(block.clone(), entries.len());
                    entries.push(ModeEntry {
                        block,
                        hashes: local_hashes,
                        baked_path: table.baked_path.clone(),
                        stem: stem.to_owned(),
                    });
                }
            }
        }

        if entries.is_empty() {
            continue;
        }

        if entries.len() <= MODE_CATALOG_SHARD {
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
            let title =
                resolve_mode_title(ctx, lookups, sub_mode, &mut doc_hashes, &mut source_files);
            docs.push(
                Document::new(
                    format!("simulated_universe/modes/{slug}"),
                    Category::SimulatedUniverse,
                    "modes",
                    title,
                    blocks.join("\n\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "mode": slug }))
                .with_details(json!({
                    "mode": slug,
                    "sub_mode_id": sub_mode,
                    "table_names": used_tables.into_iter().collect::<Vec<_>>(),
                    "entry_count": blocks.len(),
                })),
            );
        } else {
            for (shard_idx, chunk) in entries.chunks(MODE_CATALOG_SHARD).enumerate() {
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
                let title =
                    resolve_mode_title(ctx, lookups, sub_mode, &mut doc_hashes, &mut source_files);
                docs.push(
                    Document::new(
                        format!("simulated_universe/modes/{slug}_{shard_idx:02}"),
                        Category::SimulatedUniverse,
                        "modes",
                        title,
                        blocks.join("\n\n"),
                    )
                    .with_source_files(source_files)
                    .with_referenced_hash64(doc_hashes)
                    .with_primary_ids(json!({ "mode": slug, "shard_index": shard_idx }))
                    .with_details(json!({
                        "mode": slug,
                        "sub_mode_id": sub_mode,
                        "shard_index": shard_idx,
                        "table_names": used_tables.into_iter().collect::<Vec<_>>(),
                        "entry_count": chunk.len(),
                    })),
                );
            }
        }
    }

    docs
}

fn classify_mode_bucket(stem: &str) -> (&'static str, i64) {
    let lower = stem.to_ascii_lowercase();
    if lower.starts_with("roguedlc") {
        ("swarm_disaster", 201)
    } else if lower.starts_with("roguenous") {
        ("gold_and_gears", 202)
    } else if lower.starts_with("roguemagic") {
        ("unknowable_domain", 501)
    } else if lower.starts_with("roguetourn") || lower.starts_with("roguepersona") {
        ("divergent_universe", 301)
    } else {
        ("simulated_universe", 101)
    }
}

/// Resolves `RogueNousDiceBranch`: pairs `EffectDescParam1..3` with `ParamValue1..3` and
/// substitutes those 3 strings into `EffectDesc`'s `#1`, `#2`, `#3` placeholders.
fn render_nous_dice_branch(
    ctx: &LangContext<'_>,
    row: &Value,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let name = resolve_first_text(ctx, row, &["BranchName", "Name", "Title"], doc_hashes)
        .unwrap_or_default();
    let intro =
        resolve_first_text(ctx, row, &["BranchIntroduction"], doc_hashes).unwrap_or_default();

    let mut sub_params = Vec::with_capacity(3);
    for idx in 1..=3 {
        let df = format!("EffectDescParam{idx}");
        let pf = format!("ParamValue{idx}");
        let nums = ctx.extract_numeric_params(row, &pf);
        let rendered = if nums.is_empty() {
            ctx.resolve_field(row, &df, doc_hashes).unwrap_or_default()
        } else {
            ctx.resolve_field_with_f64_params(row, &df, &nums, doc_hashes)
                .unwrap_or_default()
        };
        sub_params.push(rendered);
    }

    let effect_desc = ctx
        .resolve_field(row, "EffectDesc", doc_hashes)
        .map(|s| substitute_bare_string_params(&s, &sub_params))
        .unwrap_or_default();
    let passive =
        resolve_first_text(ctx, row, &["PassiveEffectDesc"], doc_hashes).unwrap_or_default();
    let toast =
        resolve_first_text(ctx, row, &["StartingEffectDescToast"], doc_hashes).unwrap_or_default();

    let mut parts = Vec::new();
    if !intro.is_empty() {
        parts.push(intro);
    }
    if !effect_desc.is_empty() && !parts.contains(&effect_desc) {
        parts.push(effect_desc);
    }
    if !passive.is_empty() && !parts.contains(&passive) {
        parts.push(passive);
    }
    if !toast.is_empty() && !parts.contains(&toast) {
        parts.push(toast);
    }

    if name.is_empty() && parts.is_empty() {
        return None;
    }
    let mut out = String::new();
    if !name.is_empty() && !parts.is_empty() {
        let _ = writeln!(out, "## {name}");
    } else if !name.is_empty() {
        let _ = writeln!(out, "{name}");
    }
    for p in parts {
        let _ = writeln!(out, "{p}");
    }
    Some(out.trim_end().to_owned())
}

// ---------------------------------------------------------------------------
// Dialogue graph walker (clean pure output: `<speaker>: <line>` and `> <choice>`)
// ---------------------------------------------------------------------------

fn load_option_map(ctx: &LangContext<'_>, opt_baked_path: &str) -> BTreeMap<i64, i64> {
    let mut map = BTreeMap::new();
    let Ok(Some(val)) = ctx.repo().decode_config_shared(opt_baked_path) else {
        return map;
    };
    collect_option_display_mappings(&val, &mut map);
    map
}

fn collect_option_display_mappings(val: &Value, out: &mut BTreeMap<i64, i64>) {
    match val {
        Value::Obj(fields) => {
            if let Some(opt_id) = first_i64(val, &["OptionID", "RogueOptionID"])
                && let Some(disp_id) = first_i64(val, &["DisplayID", "OptionDisplayID"])
            {
                out.insert(opt_id, disp_id);
            }
            for (k, v) in fields {
                if k != "$type" {
                    collect_option_display_mappings(v, out);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                collect_option_display_mappings(item, out);
            }
        }
        Value::Map(entries) => {
            for (_, v) in entries {
                collect_option_display_mappings(v, out);
            }
        }
        _ => {}
    }
}

fn walk_dialogue_graph(
    ctx: &LangContext<'_>,
    val: &Value,
    opt_map: &BTreeMap<i64, i64>,
    lookups: &RogueLookups<'_>,
    state: &mut DialogueWalkState,
    doc_hashes: &mut BTreeSet<u64>,
    used_option_displays: &mut HashSet<i64>,
) {
    let mut seen_option_ids = HashSet::new();
    walk_graph_node(
        ctx,
        val,
        opt_map,
        lookups,
        state,
        doc_hashes,
        used_option_displays,
        &mut seen_option_ids,
    );

    // Emit any remaining options present in Opt* not explicitly referenced in Act*
    for (&opt_id, &disp_id) in opt_map {
        if seen_option_ids.contains(&opt_id) {
            continue;
        }
        if let Some(rendered) =
            render_option_display(ctx, disp_id, lookups, doc_hashes, used_option_displays)
        {
            state.used_option_display = true;
            state.choice_count += 1;
            state.lines.push(format!("> {rendered}"));
        }
    }

    // Safety net: capture any direct TextID fields embedded in the B1 graph
    let mut direct_hashes = BTreeSet::new();
    for text in ctx.extract_all_value_texts_pure(val, &mut direct_hashes) {
        if !text.is_empty() && !state.lines.iter().any(|l| l.contains(&text)) {
            state.lines.push(text);
        }
    }
    doc_hashes.extend(direct_hashes);
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn walk_graph_node(
    ctx: &LangContext<'_>,
    val: &Value,
    opt_map: &BTreeMap<i64, i64>,
    lookups: &RogueLookups<'_>,
    state: &mut DialogueWalkState,
    doc_hashes: &mut BTreeSet<u64>,
    used_option_displays: &mut HashSet<i64>,
    seen_option_ids: &mut HashSet<i64>,
) {
    match val {
        Value::Obj(fields) => {
            let type_name = val.type_name().unwrap_or("");
            if type_name.contains("SimpleTalk")
                && let Some(list) = val.field("SimpleTalkList").and_then(Value::as_list)
            {
                for item in list {
                    if let Some(sid) = first_i64(item, &["TalkSentenceID"]) {
                        emit_talk_sentence(ctx, sid, lookups, state, doc_hashes);
                    }
                }
                return;
            }
            if type_name.contains("PlayMissionTalk")
                && let (Some(start), Some(end)) = (
                    val.field("StartSentenceID").and_then(Value::as_i64),
                    val.field("EndSentenceID").and_then(Value::as_i64),
                )
                && start > 0
                && end >= start
                && end - start <= 1_000
            {
                for sid in start..=end {
                    emit_talk_sentence(ctx, sid, lookups, state, doc_hashes);
                }
                return;
            }
            if type_name.contains("OptionTalk")
                && let Some(list) = val.field("OptionList").and_then(Value::as_list)
            {
                for opt in list {
                    let mut emitted = false;
                    if let Some(rogue_opt_id) = first_i64(opt, &["RogueOptionID", "OptionID"]) {
                        seen_option_ids.insert(rogue_opt_id);
                        let disp_id = opt_map
                            .get(&rogue_opt_id)
                            .copied()
                            .or_else(|| first_i64(opt, &["DisplayID", "OptionDisplayID"]));
                        if let Some(did) = disp_id
                            && let Some(rendered) = render_option_display(
                                ctx,
                                did,
                                lookups,
                                doc_hashes,
                                used_option_displays,
                            )
                        {
                            state.choice_count += 1;
                            state.used_option_display = true;
                            state.lines.push(format!("> {rendered}"));
                            emitted = true;
                        }
                    }
                    if !emitted
                        && let Some(sid) = first_i64(opt, &["TalkSentenceID"])
                        && let Some((_, text)) =
                            resolve_talk_sentence(ctx, sid, lookups, doc_hashes)
                    {
                        state.choice_count += 1;
                        state.used_talk_sentence = true;
                        state.lines.push(format!("> {text}"));
                    }
                }
                // Descend into nested branch tasks, skipping the option's own TalkSentenceID
                for opt in list {
                    if let Some(opt_fields) = opt.as_obj() {
                        for (k, v) in opt_fields {
                            if k == "$type" || k == "$type_id" || k == "TalkSentenceID" {
                                continue;
                            }
                            walk_graph_node(
                                ctx,
                                v,
                                opt_map,
                                lookups,
                                state,
                                doc_hashes,
                                used_option_displays,
                                seen_option_ids,
                            );
                        }
                    }
                }
                return;
            }

            if let Some(sid) = val.field("TalkSentenceID").and_then(Value::as_i64)
                && sid > 0
            {
                emit_talk_sentence(ctx, sid, lookups, state, doc_hashes);
            }

            for (k, v) in fields {
                if k == "$type" || k == "$type_id" || k == "TalkSentenceID" {
                    continue;
                }
                walk_graph_node(
                    ctx,
                    v,
                    opt_map,
                    lookups,
                    state,
                    doc_hashes,
                    used_option_displays,
                    seen_option_ids,
                );
            }
        }
        Value::List(items) => {
            for item in items {
                walk_graph_node(
                    ctx,
                    item,
                    opt_map,
                    lookups,
                    state,
                    doc_hashes,
                    used_option_displays,
                    seen_option_ids,
                );
            }
        }
        Value::Map(entries) => {
            for (_, v) in entries {
                walk_graph_node(
                    ctx,
                    v,
                    opt_map,
                    lookups,
                    state,
                    doc_hashes,
                    used_option_displays,
                    seen_option_ids,
                );
            }
        }
        _ => {}
    }
}

fn emit_talk_sentence(
    ctx: &LangContext<'_>,
    sid: i64,
    lookups: &RogueLookups<'_>,
    state: &mut DialogueWalkState,
    doc_hashes: &mut BTreeSet<u64>,
) {
    let Some((speaker, text)) = resolve_talk_sentence(ctx, sid, lookups, doc_hashes) else {
        return;
    };
    state.used_talk_sentence = true;
    if let Some(spk) = speaker {
        state.speakers.insert(spk.clone());
        state.lines.push(format!("{spk}: {text}"));
    } else {
        state.lines.push(text);
    }
}

fn resolve_talk_sentence(
    ctx: &LangContext<'_>,
    sid: i64,
    lookups: &RogueLookups<'_>,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<(Option<String>, String)> {
    let row = lookups.talk_sentences.get(&sid)?;
    let text = resolve_first_text(ctx, row, &["TalkSentenceText", "Text"], doc_hashes)?;
    if text.is_empty() {
        return None;
    }
    let mut speaker = resolve_first_text(
        ctx,
        row,
        &["TextmapTalkSentenceName", "TalkSentenceName"],
        doc_hashes,
    )
    .filter(|s| !s.is_empty());

    if speaker.is_none()
        && let Some(tn_id) = first_i64(row, &["TalkNameID"])
        && let Some(tn_row) = lookups.talk_names.get(&tn_id)
    {
        speaker = resolve_first_text(ctx, tn_row, &["Name", "TalkName"], doc_hashes)
            .filter(|s| !s.is_empty());
    }

    Some((speaker, text))
}

fn render_option_display(
    ctx: &LangContext<'_>,
    disp_id: i64,
    lookups: &RogueLookups<'_>,
    doc_hashes: &mut BTreeSet<u64>,
    used_option_displays: &mut HashSet<i64>,
) -> Option<String> {
    let row = lookups.option_displays.get(&disp_id)?;
    used_option_displays.insert(disp_id);

    let title =
        resolve_text_with_row_params(ctx, row, &["OptionTitle", "Title", "Name"], doc_hashes)
            .unwrap_or_default();
    let desc = resolve_text_with_row_params(
        ctx,
        row,
        &["OptionDesc", "Desc", "OptionContent"],
        doc_hashes,
    )
    .unwrap_or_default();

    let mut extras = Vec::new();
    for text in ctx.extract_all_value_texts_pure(row, doc_hashes) {
        if text != title && text != desc && !extras.contains(&text) {
            extras.push(text);
        }
    }

    let mut combined = match (title.is_empty(), desc.is_empty()) {
        (false, false) => format!("{title} — {desc}"),
        (false, true) => title,
        (true, false) => desc,
        (true, true) => String::new(),
    };
    for ex in extras {
        if combined.is_empty() {
            combined = ex;
        } else {
            combined.push_str(" — ");
            combined.push_str(&ex);
        }
    }
    (!combined.is_empty()).then_some(combined)
}

fn render_maze_buff_desc(
    ctx: &LangContext<'_>,
    rows: &[&Value],
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let first = rows.first()?;
    let desc_field = ["BuffDesc", "BuffSimpleDesc", "BuffDescBattle", "Desc"]
        .into_iter()
        .find(|&f| {
            first
                .field(f)
                .and_then(value_to_text_hash64)
                .is_some_and(|h| ctx.textmap().get(h).is_some())
        })?;

    let h64 = first.field(desc_field).and_then(value_to_text_hash64)?;
    let param_vecs: Vec<Vec<i64>> = rows
        .iter()
        .map(|r| extract_row_params(r))
        .filter(|v| !v.is_empty())
        .collect();

    if param_vecs.len() > 1 {
        let slices: Vec<&[i64]> = param_vecs.iter().map(Vec::as_slice).collect();
        ctx.resolve_hash_with_params(h64, &ParamSpec::Multi(&slices), doc_hashes)
    } else if let Some(single) = param_vecs.first() {
        ctx.resolve_hash_with_params(h64, &ParamSpec::Single(single), doc_hashes)
    } else {
        ctx.resolve_hash(h64, doc_hashes)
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

fn extract_row_params(row: &Value) -> Vec<i64> {
    for field in [
        "ParamList",
        "SimpleParamList",
        "DescParamList",
        "ExtraDescParamList",
        "Param",
    ] {
        if let Some(val) = row.field(field) {
            let fps = extract_fixpoints_from_value(val);
            if !fps.is_empty() {
                return fps;
            }
        }
    }
    Vec::new()
}

fn resolve_text_with_row_params(
    ctx: &LangContext<'_>,
    row: &Value,
    fields: &[&str],
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let params = ctx.find_sibling_numeric_params(row);
    for &field in fields {
        let rendered = if params.is_empty() {
            ctx.resolve_field(row, field, doc_hashes)
        } else {
            ctx.resolve_field_with_f64_params(row, field, &params, doc_hashes)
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

fn first_text_id_on_row(row: &Value) -> Option<u64> {
    row.as_obj()?.iter().find_map(|(_, v)| match v {
        Value::TextId { hash64, .. } if *hash64 != 0 => Some(*hash64),
        _ => None,
    })
}

fn extract_row_id_i64(row: &Value) -> Option<i64> {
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

fn extract_trailing_number(path: &str) -> Option<i64> {
    let base = path.rsplit('/').next().unwrap_or(path);
    let stem = base.strip_suffix(".bytes").unwrap_or(base);
    let digits_start = stem
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |idx| idx + 1);
    let digits = &stem[digits_start..];
    (!digits.is_empty()).then(|| digits.parse::<i64>().ok())?
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn is_title_field(field: &str) -> bool {
    let leaf = field.rsplit('.').next().unwrap_or(field);
    let lower = leaf.to_ascii_lowercase();
    lower.ends_with("name") || lower.ends_with("title")
}

fn is_buff_desc_field(field: &str) -> bool {
    matches!(
        field.rsplit('.').next().unwrap_or(field),
        "BuffDesc" | "BuffSimpleDesc" | "BuffDescBattle"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rogue_mode_classification_and_struct_progress_id_extraction() {
        assert_eq!(
            classify_mode_bucket("RogueDLCChessBoardEvent"),
            ("swarm_disaster", 201)
        );
        assert_eq!(
            classify_mode_bucket("RogueNousDiceSurface"),
            ("gold_and_gears", 202)
        );
        assert_eq!(
            classify_mode_bucket("RogueMagicArea"),
            ("unknowable_domain", 501)
        );
        assert_eq!(
            classify_mode_bucket("RoguePersonaStyleGift"),
            ("divergent_universe", 301)
        );
        assert_eq!(
            classify_mode_bucket("RogueBonus"),
            ("simulated_universe", 101)
        );

        let struct_item = Value::Obj(vec![("FDOELDMEBPE".to_owned(), Value::Int(40_398))]);
        assert_eq!(extract_progress_id_from_item(&struct_item), Some(40_398));
        assert_eq!(
            extract_progress_id_from_item(&Value::Int(410_301)),
            Some(410_301)
        );

        assert_eq!(
            substitute_bare_string_params(
                "Start with #1 and #2.",
                &["A".to_owned(), "B".to_owned()]
            ),
            "Start with A and B."
        );
    }

    #[test]
    fn trailing_number_extraction_for_rogue_npc_paths() {
        assert_eq!(
            extract_trailing_number("BakedConfig/Config/Level/Rogue/RogueNPC/RogueNPC10101.bytes"),
            Some(10_101)
        );
        assert_eq!(extract_trailing_number("NoDigits.bytes"), None);
    }

    #[test]
    fn unattached_dialogue_mode_partitioning_isolates_all_five_modes() {
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/Rogue/RogueDialogue/RogueEventMagic/Event0510001/Act0510001.bytes"
            ),
            ("magic", 501)
        );
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/RogueDialogue/RogueNpcDialogEvent/Act/Act403059340.bytes"
            ),
            ("magic", 501)
        );
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/Rogue/RogueDialogue/RogueEventTourn2/Event0613503/Act0613503.bytes"
            ),
            ("tourn", 301)
        );
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/RogueDialogue/RogueNpcDialogEvent/Act/Act403817450.bytes"
            ),
            ("tourn", 301)
        );
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/RogueDialogue/RogueNpcDialogEvent/Act/Act403056840.bytes"
            ),
            ("nous", 202)
        );
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/RogueDialogue/RogueNpcDialogEvent/Act/Act403050140.bytes"
            ),
            ("swarm", 201)
        );
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/RogueDialogue/RogueDialogueEvent/Act/Rogue130/Act0110004.bytes"
            ),
            ("swarm", 201)
        );
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/RogueDialogue/RogueDialogueEvent/Act/Act403810000.bytes"
            ),
            ("classic", 101)
        );
        assert_eq!(
            classify_unattached_dialogue_mode(
                "BakedConfig/Config/Level/RogueDialogue/RandomEvent/Curse/811010001.bytes"
            ),
            ("classic", 101)
        );
    }
}
