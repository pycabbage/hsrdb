//! Category 4: `books/` — Readable book series (`books/series/{book_series_id}.txt`) and
//! *As I've Written* / 『紡がれた物語』 / 《如我所书》 (`books/as_ive_written/...`, clean
//! row-level documents covering all 5 official screen-top-right tabs in true in-game spread
//! reading order, including all 15 `UIText_TarotBook_CharacterDesc_*` Flame-Chaser's Path
//! profiles).
//!
//! Strict metadata vs payload separation:
//! - Zero invented terms anywhere (never `"タロットブック"`, `"## Volume 1:"`, `"Summary:"`,
//!   `"From: | To:"`, raw table names, or `[id]` prefixes).
//! - Official in-game booklet title (`紡がれた物語` / `As I've Written` / `如我所书`), updated
//!   title (`神話の外側` / `Exomyth` / `神话之外`), and all 5 official tab titles are resolved
//!   dynamically from `TextMap`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::{Value, json_to_baked_path};
use hsr_text::ParamSpec;
use serde_json::json;

use crate::context::LangContext;
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Official `TextMap` key for *As I've Written* (`紡がれた物語` / `As I've Written` / `如我所书`).
const UITEXT_TAROT_BOOK_TITLE: &str = "UIText_TarotBook_Title";
/// Official `TextMap` key for the updated `δ-me13` mode title (`神話の外側` / `Exomyth` / `神话之外`).
const UITEXT_TAROT_BOOK_TITLE_UPDATED: &str = "UIText_TarotBook_Title_Updated";
/// Official `TextMap` hash for tab 1 (`オンパロス英雄記` / `Amphoreus' Saga of Heroes` / `翁法罗斯英雄纪`).
const TAB_SAGA_OF_HEROES_HASH: u64 = 0x5ca3_36b8_7714_d4dc;
/// Alternate `TextMap` hash for tab 1 (`オンパロス英雄記`).
const TAB_SAGA_OF_HEROES_ALT_HASH: u64 = 0x24d5_f908_4eb1_83d1;
/// Official `TextMap` hash for tab 1 `.exe` mode (`オンパロス英雄記.exe`).
const TAB_SAGA_OF_HEROES_EXE_HASH: u64 = 0x7db3_00c0_5fea_04bc;
/// Official `TextMap` hash for tab 2 (`火を追う者の運命` / `Flame-Chaser's Path` / `逐火者的命路`).
const TAB_FLAME_CHASER_PATH_HASH: u64 = 0xcf1a_614a_2da6_1ec8;
/// Alternate `TextMap` hash for tab 2 (`火を追う者の運命`).
const TAB_FLAME_CHASER_PATH_ALT_HASH: u64 = 0xb597_dc2c_61fd_77a0;
/// Official `TextMap` hash for tab 2 `.exe` mode (`火を追う者の運命.exe`).
const TAB_FLAME_CHASER_PATH_EXE_HASH: u64 = 0xab2c_1cb3_1ecb_8f92;
/// Official `TextMap` hash for tab 3 `.exe` mode (`δ-me13.exe`).
const TAB_DELTA_ME13_EXE_HASH: u64 = 0x76a6_2129_0aba_e231;
/// Official `TextMap` hash for tab 4 (`メール.exe` / `Mailbox.exe` / `邮箱.exe`).
const TAB_MAILBOX_EXE_HASH: u64 = 0x6266_a74b_9263_55bb;
/// Official `TextMap` hash for tab 5 (`ミュリオン.exe` / `Mem.exe` / `迷迷.exe`).
const TAB_MEM_EXE_HASH: u64 = 0xd354_c9c9_de95_f4ee;
/// Runtime-formatted `TextMap` keys for Trailblazer in *Flame-Chaser's Path*.
const TRAILBLAZER_NAME_KEYS: [&str; 2] = [
    "UIText_TarotBook_CharacterName_Male",
    "UIText_TarotBook_CharacterName_Female",
];
const TRAILBLAZER_HINT_KEYS: [&str; 2] = [
    "UIText_TarotBook_CharacterHint_Male",
    "UIText_TarotBook_CharacterHint_Female",
];
const TRAILBLAZER_DESC_KEYS: [&str; 2] = [
    "UIText_TarotBook_CharacterDesc_Male",
    "UIText_TarotBook_CharacterDesc_Female",
];
/// Additional runtime `UIText_TarotBook_*` progression hint keys.
const TAROT_BOOK_EXTRA_HINT_KEYS: [&str; 3] = [
    "UIText_TarotBook_MainPage_Hint",
    "UIText_TarotBook_RememberClose_Empty_Hint",
    "UIText_TarotBook_RememberClose_VersionEnd_Hint",
];
/// Fallback `TutorialGuideGroup.GroupID` holding the official localized name of *As I've Written*.
const AS_IVE_WRITTEN_TUTORIAL_GROUP_ID: i64 = 3221;
/// Fallback `MainMission.MainMissionID` holding `『紡がれた物語』` / `As I've Written`.
const AS_IVE_WRITTEN_MISSION_ID: i64 = 2_043_701;
/// `TarotWikiSubdata.ID` holding the official localized name `セプターδ-me13` / `Scepter δ-me13`.
const SCEPTER_SUBDATA_ID: i64 = 10_101;
/// `TarotBookConfig.bytes` chapter ID for the empty Table-of-Contents UI shell.
const TOC_CHAPTER_ID: i64 = 990_000_000;

/// Extracts all structured documents for `books/`.
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let claimed = claim_book_tables(ctx);
    let mut docs = Vec::new();

    docs.extend(extract_book_series(ctx));
    docs.extend(extract_as_ive_written(ctx, &claimed)?);

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

/// Claims all `Book*`, `Localbook*`, `ItemConfigBook*`, and `Tarot*` `ExcelOutput` tables.
fn claim_book_tables(ctx: &LangContext<'_>) -> Vec<String> {
    let mut claimed = Vec::new();
    for stem in ctx.repo().all_tables_sorted() {
        if is_book_table(stem) {
            ctx.claim_table(stem);
            claimed.push(stem.clone());
        }
    }
    for core in [
        "BookSeriesConfig",
        "BookSeriesWorld",
        "BookDisplayType",
        "LocalbookConfig",
        "ItemConfigBook",
        "TarotBookCharacter",
        "TarotBookRevealedCharacter",
        "TarotBookCharacterLevel",
        "TarotBookStory",
        "TarotBookClue",
        "TarotBookSentence",
        "TarotBookCardPack",
        "TarotBookEnergy",
        "TarotBookDeleteInfo",
        "TarotBookInteraction",
        "TarotFiles",
        "TarotMailbox",
        "TarotMailboxGroup",
        "TarotMails",
        "TarotWikiTimeline",
        "TarotWikiData",
        "TarotWikiSubdata",
        "TarotWikiChangeinfo",
        "TarotWikiUnlockConditions",
    ] {
        ctx.claim_table(core);
    }
    claimed
}

fn is_book_table(stem: &str) -> bool {
    stem.starts_with("Book")
        || stem.starts_with("Localbook")
        || stem.starts_with("ItemConfigBook")
        || stem.starts_with("Tarot")
}

/// Resolves the official localized booklet title (`紡がれた物語` / `As I've Written` / `如我所书`)
/// dynamically from `TextMap` (`UIText_TarotBook_Title`, falling back to `TutorialGuideGroup`
/// `3221` and `MainMission` `2043701`).
fn resolve_official_booklet_title(ctx: &LangContext<'_>, doc_hashes: &mut BTreeSet<u64>) -> String {
    ctx.resolve_key(UITEXT_TAROT_BOOK_TITLE, doc_hashes)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            ctx.lookup_table_text(
                "TutorialGuideGroup",
                "GroupID",
                AS_IVE_WRITTEN_TUTORIAL_GROUP_ID,
                "MessageText",
                doc_hashes,
            )
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            ctx.lookup_table_text(
                "MainMission",
                "MainMissionID",
                AS_IVE_WRITTEN_MISSION_ID,
                "Name",
                doc_hashes,
            )
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        })
        .unwrap_or_default()
}

/// Resolves the official localized updated (`δ-me13` mode) title (`神話の外側` / `Exomyth` /
/// `神话之外`) dynamically from `TextMap`.
fn resolve_official_updated_title(ctx: &LangContext<'_>, doc_hashes: &mut BTreeSet<u64>) -> String {
    ctx.resolve_key(UITEXT_TAROT_BOOK_TITLE_UPDATED, doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// Resolves an official screen-top-right tab title from `TextMap` (with optional fallback hash).
fn resolve_tab_title(
    ctx: &LangContext<'_>,
    primary_hash: u64,
    fallback_hash: Option<u64>,
    doc_hashes: &mut BTreeSet<u64>,
) -> String {
    ctx.resolve_hash(primary_hash, doc_hashes)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            fallback_hash
                .and_then(|h| ctx.resolve_hash(h, doc_hashes))
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default()
}

/// Extracts `books/series/{book_series_id}.txt` by joining `BookSeriesConfig`,
/// `BookSeriesWorld`, `LocalbookConfig`, and `ItemConfigBook`.
///
/// Pure in-game text only: opening summary paragraph (if any, no `Summary:` prefix), followed
/// by each non-empty volume's authentic `BookInsideName` (or `ItemName`) heading and `BookContent`.
#[allow(clippy::too_many_lines)]
fn extract_book_series(ctx: &LangContext<'_>) -> Vec<Document> {
    let repo = ctx.repo();

    let mut world_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in repo.rows("BookSeriesWorld") {
        if let Some(wid) = row.field("BookSeriesWorld").and_then(Value::as_i64) {
            world_by_id.insert(wid, row);
        }
    }

    let mut item_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in repo.rows("ItemConfigBook") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            item_by_id.insert(id, row);
        }
    }

    let mut vols_by_series: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for row in repo.rows("LocalbookConfig") {
        let series_id = row
            .field("BookSeriesID")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        vols_by_series.entry(series_id).or_default().push(row);
    }
    for vols in vols_by_series.values_mut() {
        vols.sort_by_key(|v| {
            (
                v.field("BookSeriesInsideID")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
                v.field("BookID").and_then(Value::as_i64).unwrap_or(0),
            )
        });
    }

    let mut series_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in repo.rows("BookSeriesConfig") {
        if let Some(bsid) = row.field("BookSeriesID").and_then(Value::as_i64) {
            series_by_id.insert(bsid, row);
        }
    }

    let mut all_series_ids: BTreeSet<i64> = series_by_id.keys().copied().collect();
    for &bsid in vols_by_series.keys() {
        if bsid > 0 {
            all_series_ids.insert(bsid);
        }
    }

    let mut docs = Vec::with_capacity(all_series_ids.len() + 1);
    let mut consumed_items: HashSet<i64> = HashSet::new();

    for bsid in all_series_ids {
        let series_row = series_by_id.get(&bsid).copied();
        let vols = vols_by_series.get(&bsid).map_or(&[][..], Vec::as_slice);

        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();

        if let Some(p) = repo.baked_path("BookSeriesConfig")
            && series_row.is_some()
        {
            source_files.insert(p.to_owned());
        }

        let title = series_row
            .and_then(|r| ctx.resolve_field(r, "BookSeries", &mut doc_hashes))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                vols.first()
                    .and_then(|v| ctx.resolve_field(v, "BookInsideName", &mut doc_hashes))
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();

        let world_id = series_row
            .and_then(|r| r.field("BookSeriesWorld"))
            .and_then(Value::as_i64);
        let world_name = world_id
            .and_then(|wid| world_by_id.get(&wid).copied())
            .and_then(|wrow| {
                if let Some(p) = repo.baked_path("BookSeriesWorld") {
                    source_files.insert(p.to_owned());
                }
                ctx.resolve_field(wrow, "BookSeriesWorldTextmapID", &mut doc_hashes)
            })
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let comments = series_row
            .and_then(|r| ctx.resolve_field(r, "BookSeriesComments", &mut doc_hashes))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let mut blocks: Vec<String> = Vec::new();
        let mut seen_paras: HashSet<String> = HashSet::new();
        if !comments.is_empty() && seen_paras.insert(comments.clone()) {
            blocks.push(comments.clone());
        }

        let mut book_ids: Vec<i64> = Vec::with_capacity(vols.len());
        if !vols.is_empty()
            && let Some(p) = repo.baked_path("LocalbookConfig")
        {
            source_files.insert(p.to_owned());
        }

        for vol in vols {
            let book_id = vol.field("BookID").and_then(Value::as_i64);
            if let Some(bid) = book_id {
                book_ids.push(bid);
            }

            let vol_title = ctx
                .resolve_field(vol, "BookInsideName", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let vol_content = ctx
                .resolve_field(vol, "BookContent", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();

            let mut item_name = String::new();
            let mut item_desc = String::new();
            let mut item_bg = String::new();
            if let Some(bid) = book_id
                && let Some(item) = item_by_id.get(&bid).copied()
            {
                consumed_items.insert(bid);
                if let Some(p) = repo.baked_path("ItemConfigBook") {
                    source_files.insert(p.to_owned());
                }
                item_name = ctx
                    .resolve_field(item, "ItemName", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                item_desc = ctx
                    .resolve_field(item, "ItemDesc", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                item_bg = ctx
                    .resolve_field(item, "ItemBGDesc", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
            }

            let heading = if vol_title.is_empty() {
                item_name.clone()
            } else {
                vol_title.clone()
            };

            let clean_content = strip_leading_duplicate_heading(&vol_content, &heading);

            let mut item_extras: Vec<String> = Vec::new();
            for candidate in [item_desc, item_bg] {
                if candidate.is_empty()
                    || candidate == heading
                    || candidate == vol_title
                    || candidate == item_name
                    || candidate == title
                    || candidate == vol_content
                    || candidate == clean_content
                {
                    continue;
                }
                if seen_paras.insert(candidate.clone()) {
                    item_extras.push(candidate);
                }
            }

            // Skip empty volumes (fixes image-only albums like books/series/173!).
            if clean_content.is_empty() && item_extras.is_empty() {
                continue;
            }

            let mut vol_block = String::new();
            if !heading.is_empty() {
                let _ = writeln!(vol_block, "## {heading}");
            }
            for extra in item_extras {
                let _ = writeln!(vol_block, "{extra}");
                if !clean_content.is_empty() {
                    vol_block.push('\n');
                }
            }
            if !clean_content.is_empty() {
                let _ = writeln!(vol_block, "{clean_content}");
            }
            let trimmed = vol_block.trim();
            if !trimmed.is_empty() {
                blocks.push(trimmed.to_owned());
            }
        }

        let body = blocks.join("\n\n");
        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let rel_path = format!("books/series/{bsid}");
        let doc = Document::new(rel_path, Category::Books, "series", title, body)
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "book_series_id": bsid }))
            .with_details(json!({
                "book_series_id": bsid,
                "world_id": world_id,
                "world_name": world_name,
                "volume_count": vols.len(),
                "book_ids": book_ids,
            }));
        docs.push(doc);
    }

    // Forward-compat catch-all for any unattached LocalbookConfig (BookSeriesID == 0) or
    // unattached ItemConfigBook items.
    let unattached_vols = vols_by_series.get(&0).map_or(&[][..], Vec::as_slice);
    let mut unattached_items: Vec<(i64, &Value)> = item_by_id
        .iter()
        .filter(|(id, _)| !consumed_items.contains(id))
        .map(|(&id, &row)| (id, row))
        .collect();
    unattached_items.sort_by_key(|(id, _)| *id);

    if !unattached_vols.is_empty() || !unattached_items.is_empty() {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut blocks: Vec<String> = Vec::new();
        let mut book_ids = Vec::new();

        for vol in unattached_vols {
            let bid = vol.field("BookID").and_then(Value::as_i64).unwrap_or(0);
            let vt = ctx
                .resolve_field(vol, "BookInsideName", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let vc = ctx
                .resolve_field(vol, "BookContent", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            if vc.is_empty() && vt.is_empty() {
                continue;
            }
            if let Some(p) = repo.baked_path("LocalbookConfig") {
                source_files.insert(p.to_owned());
            }
            book_ids.push(bid);
            let clean_vc = strip_leading_duplicate_heading(&vc, &vt);
            if !vt.is_empty() && !clean_vc.is_empty() {
                blocks.push(format!("## {vt}\n{clean_vc}"));
            } else if !clean_vc.is_empty() {
                blocks.push(clean_vc);
            } else {
                blocks.push(format!("## {vt}"));
            }
        }

        for (bid, item) in &unattached_items {
            let mut item_hashes = BTreeSet::new();
            let iname = ctx
                .resolve_field(item, "ItemName", &mut item_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let idesc = ctx
                .resolve_field(item, "ItemDesc", &mut item_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let ibg = ctx
                .resolve_field(item, "ItemBGDesc", &mut item_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            if item_hashes.is_empty() || (iname.is_empty() && idesc.is_empty() && ibg.is_empty()) {
                continue;
            }
            doc_hashes.extend(item_hashes);
            if let Some(p) = repo.baked_path("ItemConfigBook") {
                source_files.insert(p.to_owned());
            }
            book_ids.push(*bid);
            let mut paras = Vec::new();
            if !idesc.is_empty() && idesc != iname {
                paras.push(idesc);
            }
            if !ibg.is_empty() && ibg != iname && !paras.iter().any(|p| p == &ibg) {
                paras.push(ibg);
            }
            if !iname.is_empty() && !paras.is_empty() {
                blocks.push(format!("## {iname}\n{}", paras.join("\n\n")));
            } else if !paras.is_empty() {
                blocks.push(paras.join("\n\n"));
            } else {
                blocks.push(iname);
            }
        }

        let body = blocks.join("\n\n");
        if !body.trim().is_empty() && !doc_hashes.is_empty() {
            let doc = Document::new(
                "books/series/unaffiliated",
                Category::Books,
                "series",
                "",
                body,
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "book_series_id": null }))
            .with_details(json!({
                "book_series_id": null,
                "world_id": null,
                "world_name": null,
                "volume_count": book_ids.len(),
                "book_ids": book_ids,
            }));
            docs.push(doc);
        }
    }

    docs
}

/// Extracts all clean row-level documents for *As I've Written* / 『紡がれた物語』 across all 5
/// official screen-top-right tabs:
/// - `books/as_ive_written/stories/{chapter_id}_{story_id}.txt` (65 stories in true spread order,
///   tab: 「オンパロス英雄記」 / *Amphoreus' Saga of Heroes*)
/// - `books/as_ive_written/fate/{character_id}.txt` + `fate/trailblazer.txt` (14 character
///   profiles joining `TarotBookCharacter` + `TarotBookRevealedCharacter` + all 15
///   `UIText_TarotBook_CharacterDesc_*`, tab: 「火を追う者の運命」 / *Flame-Chaser's Path*)
/// - `books/as_ive_written/timeline/{timeline_id}.txt` (9 timeline phases, tab: 「神話の外側」 /
///   `δ-me13.exe`)
/// - `books/as_ive_written/mails/{mail_id}.txt` (10 letters, tab: 「メール.exe」 / `Mailbox.exe`)
/// - `books/as_ive_written/interactions/{interaction_id}.txt` (24 interaction dialogue scripts,
///   tab: 「ミュリオン.exe」 / `Mem.exe`)
/// - `books/as_ive_written/logs/{experiment_files,deletion_log,progress_notes}.txt` (3 logs)
#[allow(clippy::too_many_lines)]
fn extract_as_ive_written(
    ctx: &LangContext<'_>,
    claimed_tables: &[String],
) -> Result<Vec<Document>, ExtractError> {
    let repo = ctx.repo();
    let mut docs = Vec::new();

    // Pre-index lookup tables for joins.
    let mut sentences_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in repo.rows("TarotBookSentence") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            sentences_by_id.insert(id, row);
        }
    }

    let mut char_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in repo.rows("TarotBookCharacter") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            char_by_id.insert(id, row);
        }
    }

    let mut revealed_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in repo.rows("TarotBookRevealedCharacter") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            revealed_by_id.insert(id, row);
        }
    }

    let mut story_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in repo.rows("TarotBookStory") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            story_by_id.insert(id, row);
        }
    }

    let mut clue_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in repo.rows("TarotBookClue") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            clue_by_id.insert(id, row);
        }
    }

    let mut talk_by_id: HashMap<i64, &Value> = HashMap::new();
    for row in repo.rows("TalkSentenceConfig") {
        if let Some(sid) = row.field("TalkSentenceID").and_then(Value::as_i64)
            && sid != 0
        {
            talk_by_id.insert(sid, row);
        }
    }

    let mut consumed_sentences: HashSet<i64> = HashSet::new();
    let mut consumed_clues: HashSet<i64> = HashSet::new();
    let mut consumed_section_paths: HashSet<String> = HashSet::new();
    let mut toc_title_hashes: BTreeSet<u64> = BTreeSet::new();

    // -------------------------------------------------------------------------
    // 1. 65 Stories: `books/as_ive_written/stories/{chapter_id}_{story_id}.txt`
    //    Walk TarotBookConfig.bytes -> Section_<uuid>.bytes -> SpreadConfig[] ->
    //    LeftPage.ElementList[] -> RightPage.ElementList[] in exact reading order!
    // -------------------------------------------------------------------------
    let config_path = "BakedConfig/Config/ConfigBooklet/TarotBook/TarotBookConfig.bytes";
    if let Some(root_cfg) = repo.decode_config_shared(config_path)?
        && let Some(chapters) = root_cfg.field("ChapterConfigList").and_then(Value::as_list)
    {
        for ch in chapters {
            let raw_ch_id = ch.field("ID").and_then(Value::as_i64).unwrap_or(0);
            if raw_ch_id == TOC_CHAPTER_ID {
                // Record Table-of-Contents title hash without creating an empty file.
                let _ = ctx.resolve_field(ch, "Title", &mut toc_title_hashes);
                if let Some(syns) = ch.field("SectionSynopsisList").and_then(Value::as_list) {
                    for syn in syns {
                        let _ = ctx.resolve_field(syn, "Title", &mut toc_title_hashes);
                        if let Some(cp) = syn.field("ConfigPath").and_then(Value::as_str) {
                            consumed_section_paths.insert(json_to_baked_path(cp));
                        }
                    }
                }
                continue;
            }

            let chapter_id = raw_ch_id / 10_000_000;
            let Some(syns) = ch.field("SectionSynopsisList").and_then(Value::as_list) else {
                continue;
            };

            for syn in syns {
                let section_id = syn.field("ID").and_then(Value::as_i64).unwrap_or(0);
                let Some(rel_json_path) = syn.field("ConfigPath").and_then(Value::as_str) else {
                    continue;
                };
                let sec_baked_path = json_to_baked_path(rel_json_path);
                consumed_section_paths.insert(sec_baked_path.clone());

                let Some(sec_cfg) = repo.decode_config_shared(&sec_baked_path)? else {
                    continue;
                };

                let mut doc_hashes = BTreeSet::new();
                let mut source_files = BTreeSet::new();
                source_files.insert(config_path.to_owned());
                source_files.insert(sec_baked_path.clone());

                let mut story_blocks: Vec<String> = Vec::new();
                let mut seen_local_sids: HashSet<i64> = HashSet::new();
                let mut sentence_count = 0usize;

                // Walk spreads in visual reading order: LeftPage -> RightPage -> AbovePage
                if let Some(spreads) = sec_cfg.field("SpreadConfig").and_then(Value::as_list) {
                    for spread in spreads {
                        for side in ["LeftPage", "RightPage", "AbovePage"] {
                            let Some(page) = spread.field(side) else {
                                continue;
                            };
                            let Some(elems) = page.field("ElementList").and_then(Value::as_list)
                            else {
                                continue;
                            };
                            for elem in elems {
                                // Page marker / inline text (e.g. "1-1", "1-2")
                                if let Some(content_val) = elem.field("Content")
                                    && let Some(marker) =
                                        ctx.resolve_text_id(content_val, &mut doc_hashes)
                                {
                                    let trimmed = marker.trim();
                                    if !trimmed.is_empty() {
                                        story_blocks.push(format!("## {trimmed}"));
                                    }
                                }
                                // SentenceElementConfig.SentenceID -> TarotBookSentence
                                if let Some(sid) = elem.field("SentenceID").and_then(Value::as_i64)
                                    && sid > 0
                                    && seen_local_sids.insert(sid)
                                {
                                    consumed_sentences.insert(sid);
                                    if let Some(srow) = sentences_by_id.get(&sid).copied()
                                        && let Some(stxt) =
                                            ctx.resolve_field(srow, "Sentence", &mut doc_hashes)
                                    {
                                        let trimmed = stxt.trim();
                                        if !trimmed.is_empty() {
                                            if let Some(p) = repo.baked_path("TarotBookSentence") {
                                                source_files.insert(p.to_owned());
                                            }
                                            story_blocks.push(trimmed.to_owned());
                                            sentence_count += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Fallback scan for any additional SentenceIDs inside SpreadStepConfig not on pages
                let mut extra_sids = Vec::new();
                collect_tarot_sentence_ids(&sec_cfg, &mut extra_sids);
                for sid in extra_sids {
                    if seen_local_sids.insert(sid) {
                        consumed_sentences.insert(sid);
                        if let Some(srow) = sentences_by_id.get(&sid).copied()
                            && let Some(stxt) = ctx.resolve_field(srow, "Sentence", &mut doc_hashes)
                        {
                            let trimmed = stxt.trim();
                            if !trimmed.is_empty() {
                                if let Some(p) = repo.baked_path("TarotBookSentence") {
                                    source_files.insert(p.to_owned());
                                }
                                story_blocks.push(trimmed.to_owned());
                                sentence_count += 1;
                            }
                        }
                    }
                }

                // Skip empty catalog cover shells (0 sentences & 0 body content)
                if sentence_count == 0 && story_blocks.is_empty() {
                    continue;
                }

                // Record chapter / story / character / revealed / clue metadata cleanly
                let book_title = resolve_official_booklet_title(ctx, &mut doc_hashes);
                let tab_title = resolve_tab_title(
                    ctx,
                    TAB_SAGA_OF_HEROES_HASH,
                    Some(TAB_SAGA_OF_HEROES_ALT_HASH),
                    &mut doc_hashes,
                );
                let tab_exe_title =
                    resolve_tab_title(ctx, TAB_SAGA_OF_HEROES_EXE_HASH, None, &mut doc_hashes);
                let _ = ctx.resolve_field(ch, "Title", &mut doc_hashes);
                let mut title = ctx.resolve_title_field(syn, "Title", &mut doc_hashes);
                let story_id = section_id / 100_000;

                let mut chapter_label = String::new();
                let mut chapter_title = String::new();
                let mut character_name = String::new();
                let mut star_unlock_toast = String::new();
                if let Some(&crow) = char_by_id.get(&chapter_id) {
                    if let Some(p) = repo.baked_path("TarotBookCharacter") {
                        source_files.insert(p.to_owned());
                    }
                    chapter_label = ctx
                        .resolve_field(crow, "SubCatalogTitle", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                    chapter_title = ctx
                        .resolve_field(crow, "MainCatalogTitle", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                    character_name = ctx
                        .resolve_field(crow, "Name", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                    star_unlock_toast = ctx
                        .resolve_field(crow, "StarUnlockToast", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                }
                if title.is_empty() && !character_name.is_empty() {
                    title.clone_from(&character_name);
                }

                let mut revealed_character_name = String::new();
                let mut revealed_chapter_title = String::new();
                if let Some(&rrow) = revealed_by_id.get(&chapter_id) {
                    if let Some(p) = repo.baked_path("TarotBookRevealedCharacter") {
                        source_files.insert(p.to_owned());
                    }
                    revealed_character_name = ctx
                        .resolve_field(rrow, "Name", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                    revealed_chapter_title = ctx
                        .resolve_field(rrow, "MainCatalogTitle", &mut doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                }

                let mut clues: Vec<String> = Vec::new();
                if let Some(&st_row) = story_by_id.get(&story_id) {
                    if let Some(p) = repo.baked_path("TarotBookStory") {
                        source_files.insert(p.to_owned());
                    }
                    if let Some(clue_list) = st_row.field("ClueList").and_then(Value::as_list) {
                        for cv in clue_list {
                            if let Some(cid) = cv.as_i64()
                                && let Some(&cl_row) = clue_by_id.get(&cid)
                            {
                                consumed_clues.insert(cid);
                                if let Some(p) = repo.baked_path("TarotBookClue") {
                                    source_files.insert(p.to_owned());
                                }
                                if let Some(cname) =
                                    ctx.resolve_field(cl_row, "Name", &mut doc_hashes)
                                {
                                    let trimmed = cname.trim();
                                    if !trimmed.is_empty() {
                                        clues.push(trimmed.to_owned());
                                    }
                                }
                            }
                        }
                    }
                }

                let body = story_blocks.join("\n\n");
                if body.trim().is_empty() || doc_hashes.is_empty() {
                    continue;
                }

                let rel_path = format!("books/as_ive_written/stories/{chapter_id}_{story_id}");
                docs.push(
                    Document::new(
                        rel_path,
                        Category::Books,
                        "as_ive_written_stories",
                        title,
                        body,
                    )
                    .with_source_files(source_files)
                    .with_referenced_hash64(doc_hashes)
                    .with_primary_ids(json!({
                        "chapter_id": chapter_id,
                        "story_id": story_id,
                        "section_id": section_id,
                    }))
                    .with_details(json!({
                        "book_title": book_title,
                        "tab_title": tab_title,
                        "tab_exe_title": tab_exe_title,
                        "chapter_label": chapter_label,
                        "chapter_title": chapter_title,
                        "character_name": character_name,
                        "revealed_character_name": revealed_character_name,
                        "revealed_chapter_title": revealed_chapter_title,
                        "star_unlock_toast": star_unlock_toast,
                        "clues": clues,
                        "sentence_count": sentence_count,
                    })),
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // 1b. 14 Flame-Chaser's Path Profiles: `books/as_ive_written/fate/{character_id}.txt`
    //     + `books/as_ive_written/fate/trailblazer.txt`
    //     Joins TarotBookCharacter + TarotBookRevealedCharacter + TarotBookStarPanel +
    //     deduplicated TarotBookCharacterLevel.HintID + all 15 dynamic
    //     `UIText_TarotBook_CharacterDesc_{1..13, Male, Female}` profiles!
    // -------------------------------------------------------------------------
    {
        let mut sorted_chars: Vec<&Value> = repo.rows("TarotBookCharacter").iter().collect();
        sorted_chars.sort_by_key(|r| {
            (
                r.field("Position").and_then(Value::as_i64).unwrap_or(0),
                r.field("ID").and_then(Value::as_i64).unwrap_or(0),
            )
        });

        let star_panel_positions: HashSet<i64> = repo
            .rows("TarotBookStarPanel")
            .iter()
            .filter_map(|r| r.field("Position").and_then(Value::as_i64))
            .collect();

        // Deduplicate TarotBookCharacterLevel.HintID per character (91 rows share 1 HintID).
        let mut level_hint_hashes_by_char: HashMap<i64, BTreeSet<u64>> = HashMap::new();
        for lrow in repo.rows("TarotBookCharacterLevel") {
            let cid = lrow
                .field("CharacterID")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if let Some(h64) = lrow
                .field("HintID")
                .and_then(crate::context::value_to_text_hash64)
            {
                level_hint_hashes_by_char
                    .entry(cid)
                    .or_default()
                    .insert(h64);
            }
        }

        for crow in sorted_chars {
            let Some(char_id) = crow.field("ID").and_then(Value::as_i64) else {
                continue;
            };
            let position = crow.field("Position").and_then(Value::as_i64).unwrap_or(0);
            let mut doc_hashes = BTreeSet::new();
            let mut source_files = BTreeSet::new();
            if let Some(p) = repo.baked_path("TarotBookCharacter") {
                source_files.insert(p.to_owned());
            }
            if star_panel_positions.contains(&position)
                && let Some(p) = repo.baked_path("TarotBookStarPanel")
            {
                source_files.insert(p.to_owned());
            }

            let book_title = resolve_official_booklet_title(ctx, &mut doc_hashes);
            let tab_title = resolve_tab_title(
                ctx,
                TAB_FLAME_CHASER_PATH_HASH,
                Some(TAB_FLAME_CHASER_PATH_ALT_HASH),
                &mut doc_hashes,
            );
            let tab_exe_title =
                resolve_tab_title(ctx, TAB_FLAME_CHASER_PATH_EXE_HASH, None, &mut doc_hashes);

            let character_name = ctx.resolve_title_field(crow, "Name", &mut doc_hashes);
            let chapter_label = ctx
                .resolve_field(crow, "SubCatalogTitle", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let chapter_title = ctx
                .resolve_field(crow, "MainCatalogTitle", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let star_unlock_toast = ctx
                .resolve_field(crow, "StarUnlockToast", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();

            let mut revealed_character_name = String::new();
            let mut revealed_chapter_title = String::new();
            if let Some(&rrow) = revealed_by_id.get(&char_id) {
                if let Some(p) = repo.baked_path("TarotBookRevealedCharacter") {
                    source_files.insert(p.to_owned());
                }
                revealed_character_name = ctx
                    .resolve_field(rrow, "Name", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                revealed_chapter_title = ctx
                    .resolve_field(rrow, "MainCatalogTitle", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
            }

            let mut level_hints: Vec<String> = Vec::new();
            if let Some(hint_hashes) = level_hint_hashes_by_char.get(&char_id) {
                let mut seen_hints: HashSet<String> = HashSet::new();
                for &hh in hint_hashes {
                    if let Some(htxt) = ctx.resolve_hash(hh, &mut doc_hashes) {
                        let trimmed = htxt.trim();
                        if !trimmed.is_empty() && seen_hints.insert(trimmed.to_owned()) {
                            level_hints.push(trimmed.to_owned());
                        }
                    }
                }
                if !level_hints.is_empty()
                    && let Some(p) = repo.baked_path("TarotBookCharacterLevel")
                {
                    source_files.insert(p.to_owned());
                }
            }

            let story_ids: Vec<i64> = crow
                .field("StoryList")
                .and_then(Value::as_list)
                .map(|list| list.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();

            let desc_key = format!("UIText_TarotBook_CharacterDesc_{char_id}");
            let desc = ctx
                .resolve_key(&desc_key, &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();

            let mut blocks: Vec<String> = Vec::new();
            if !character_name.is_empty() {
                let mut heading_lines = vec![format!("## {character_name}")];
                if !revealed_character_name.is_empty() && revealed_character_name != character_name
                {
                    heading_lines.push(revealed_character_name.clone());
                }
                blocks.push(heading_lines.join("\n"));
            } else if !revealed_character_name.is_empty() {
                blocks.push(format!("## {revealed_character_name}"));
            }
            if !desc.is_empty() {
                blocks.push(desc);
            }
            if !star_unlock_toast.is_empty() {
                blocks.push(star_unlock_toast.clone());
            }

            let body = blocks.join("\n\n");
            if body.trim().is_empty() || doc_hashes.is_empty() {
                continue;
            }

            let rel_path = format!("books/as_ive_written/fate/{char_id}");
            docs.push(
                Document::new(
                    rel_path,
                    Category::Books,
                    "as_ive_written_fate",
                    character_name.clone(),
                    body,
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "character_id": char_id }))
                .with_details(json!({
                    "book_title": book_title,
                    "tab_title": tab_title,
                    "tab_exe_title": tab_exe_title,
                    "character_id": char_id,
                    "position": position,
                    "character_name": character_name,
                    "revealed_character_name": revealed_character_name,
                    "chapter_label": chapter_label,
                    "chapter_title": chapter_title,
                    "revealed_chapter_title": revealed_chapter_title,
                    "star_unlock_toast": star_unlock_toast,
                    "level_hints": level_hints,
                    "story_ids": story_ids,
                })),
            );
        }

        // Trailblazer entry (`UIText_TarotBook_Character{Name,Hint,Desc}_{Male,Female}`)
        let mut tb_hashes = BTreeSet::new();
        let mut tb_sources = BTreeSet::new();
        if let Some(p) = repo.baked_path("TarotBookCharacter") {
            tb_sources.insert(p.to_owned());
        }
        let book_title = resolve_official_booklet_title(ctx, &mut tb_hashes);
        let tab_title = resolve_tab_title(
            ctx,
            TAB_FLAME_CHASER_PATH_HASH,
            Some(TAB_FLAME_CHASER_PATH_ALT_HASH),
            &mut tb_hashes,
        );
        let tab_exe_title =
            resolve_tab_title(ctx, TAB_FLAME_CHASER_PATH_EXE_HASH, None, &mut tb_hashes);

        let mut tb_names: Vec<String> = Vec::new();
        for key in TRAILBLAZER_NAME_KEYS {
            if let Some(s) = ctx.resolve_key(key, &mut tb_hashes) {
                let trimmed = s.trim();
                if !trimmed.is_empty() && !tb_names.iter().any(|x| x == trimmed) {
                    tb_names.push(trimmed.to_owned());
                }
            }
        }
        let mut tb_hints: Vec<String> = Vec::new();
        for key in TRAILBLAZER_HINT_KEYS {
            if let Some(s) = ctx.resolve_key(key, &mut tb_hashes) {
                let trimmed = s.trim();
                if !trimmed.is_empty() && !tb_hints.iter().any(|x| x == trimmed) {
                    tb_hints.push(trimmed.to_owned());
                }
            }
        }
        let mut tb_descs: Vec<String> = Vec::new();
        for key in TRAILBLAZER_DESC_KEYS {
            if let Some(s) = ctx.resolve_key(key, &mut tb_hashes) {
                let trimmed = s.trim();
                if !trimmed.is_empty() && !tb_descs.iter().any(|x| x == trimmed) {
                    tb_descs.push(trimmed.to_owned());
                }
            }
        }

        let trailblazer_name = tb_names.first().cloned().unwrap_or_default();
        let trailblazer_hint = tb_hints.first().cloned().unwrap_or_default();
        let mut tb_blocks: Vec<String> = Vec::new();
        if !tb_names.is_empty() {
            tb_blocks.push(format!("## {}", tb_names.join(" / ")));
        }
        for desc in &tb_descs {
            tb_blocks.push(desc.clone());
        }
        for hint in &tb_hints {
            tb_blocks.push(hint.clone());
        }

        let tb_body = tb_blocks.join("\n\n");
        if !tb_body.trim().is_empty() && !tb_hashes.is_empty() {
            docs.push(
                Document::new(
                    "books/as_ive_written/fate/trailblazer",
                    Category::Books,
                    "as_ive_written_fate",
                    trailblazer_name.clone(),
                    tb_body,
                )
                .with_source_files(tb_sources)
                .with_referenced_hash64(tb_hashes)
                .with_primary_ids(json!({ "character_id": "trailblazer" }))
                .with_details(json!({
                    "book_title": book_title,
                    "tab_title": tab_title,
                    "tab_exe_title": tab_exe_title,
                    "character_id": "trailblazer",
                    "character_name": trailblazer_name,
                    "character_hint": trailblazer_hint,
                })),
            );
        }
    }

    // -------------------------------------------------------------------------
    // 2. 10 Mails: `books/as_ive_written/mails/{mail_id}.txt`
    //    TarotMailboxGroup -> TarotMailbox -> TarotMails
    // -------------------------------------------------------------------------
    let mut mail_group_by_id: HashMap<i64, i64> = HashMap::new();
    for grp in repo.rows("TarotMailboxGroup") {
        let gid = grp.field("ID").and_then(Value::as_i64).unwrap_or(0);
        if let Some(mids) = grp.field("MailboxIDList").and_then(Value::as_list) {
            for mv in mids {
                if let Some(mid) = mv.as_i64() {
                    mail_group_by_id.insert(mid, gid);
                }
            }
        }
    }

    let mut mail_sentences: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in repo.rows("TarotMails") {
        if let Some(id) = row.field("ID").and_then(Value::as_i64) {
            mail_sentences.insert(id, row);
        }
    }

    let mut consumed_mail_sids: HashSet<i64> = HashSet::new();
    let mut mailboxes: Vec<&Value> = repo.rows("TarotMailbox").iter().collect();
    mailboxes.sort_by_key(|r| r.field("ID").and_then(Value::as_i64).unwrap_or(0));

    for mb in mailboxes {
        let mail_id = mb.field("ID").and_then(Value::as_i64).unwrap_or(0);
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = repo.baked_path("TarotMailbox") {
            source_files.insert(p.to_owned());
        }
        if let Some(p) = repo.baked_path("TarotMailboxGroup")
            && mail_group_by_id.contains_key(&mail_id)
        {
            source_files.insert(p.to_owned());
        }

        let book_title = resolve_official_booklet_title(ctx, &mut doc_hashes);
        let tab_title = resolve_tab_title(ctx, TAB_MAILBOX_EXE_HASH, None, &mut doc_hashes);
        let title = ctx.resolve_title_field(mb, "Title", &mut doc_hashes);
        let sender = ctx
            .resolve_field(mb, "From", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let recipient = ctx
            .resolve_field(mb, "To", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let mut paras: Vec<String> = Vec::new();
        if let Some(sid_list) = mb.field("MailSentenceIDList").and_then(Value::as_list) {
            for sv in sid_list {
                if let Some(sid) = sv.as_i64() {
                    consumed_mail_sids.insert(sid);
                    if let Some(mrow) = mail_sentences.get(&sid).copied()
                        && let Some(stxt) = ctx.resolve_field(mrow, "Sentence", &mut doc_hashes)
                    {
                        if let Some(p) = repo.baked_path("TarotMails") {
                            source_files.insert(p.to_owned());
                        }
                        let trimmed = stxt.trim();
                        if !trimmed.is_empty() {
                            paras.push(trimmed.to_owned());
                        }
                    }
                }
            }
        }

        let body = paras.join("\n\n");
        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let rel_path = format!("books/as_ive_written/mails/{mail_id}");
        docs.push(
            Document::new(
                rel_path,
                Category::Books,
                "as_ive_written_mails",
                title,
                body,
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "mail_id": mail_id }))
            .with_details(json!({
                "book_title": book_title,
                "tab_title": tab_title,
                "tab_exe_title": tab_title,
                "mail_id": mail_id,
                "group_id": mail_group_by_id.get(&mail_id).copied(),
                "sender": sender,
                "recipient": recipient,
                "paragraph_count": paras.len(),
            })),
        );
    }

    // -------------------------------------------------------------------------
    // 3. 9 Timeline Phases: `books/as_ive_written/timeline/{id}.txt`
    //    TarotWikiTimeline -> TarotWikiData -> TarotWikiSubdata + TarotWikiChangeinfo
    // -------------------------------------------------------------------------
    let wiki_data_by_id: HashMap<i64, &Value> = repo
        .rows("TarotWikiData")
        .iter()
        .filter_map(|r| Some((r.field("ID")?.as_i64()?, r)))
        .collect();
    let wiki_sub_by_id: HashMap<i64, &Value> = repo
        .rows("TarotWikiSubdata")
        .iter()
        .filter_map(|r| Some((r.field("ID")?.as_i64()?, r)))
        .collect();
    let wiki_change_by_id: HashMap<i64, &Value> = repo
        .rows("TarotWikiChangeinfo")
        .iter()
        .filter_map(|r| Some((r.field("ChangeID")?.as_i64()?, r)))
        .collect();
    let wiki_unlock_by_id: HashMap<i64, &Value> = repo
        .rows("TarotWikiUnlockConditions")
        .iter()
        .filter_map(|r| Some((r.field("UnlockID")?.as_i64()?, r)))
        .collect();
    let main_missions_by_id: HashMap<i64, &Value> = repo
        .rows_with_ld("MainMission")
        .into_iter()
        .filter_map(|r| Some((r.field("MainMissionID")?.as_i64()?, r)))
        .collect();

    let mut consumed_wiki_data: HashSet<i64> = HashSet::new();
    let mut consumed_wiki_sub: HashSet<i64> = HashSet::new();
    let mut consumed_wiki_change: HashSet<i64> = HashSet::new();

    let mut timelines: Vec<&Value> = repo.rows("TarotWikiTimeline").iter().collect();
    timelines.sort_by_key(|r| r.field("ID").and_then(Value::as_i64).unwrap_or(0));

    for tl in timelines {
        let tl_id = tl.field("ID").and_then(Value::as_i64).unwrap_or(0);
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = repo.baked_path("TarotWikiTimeline") {
            source_files.insert(p.to_owned());
        }

        let book_title = resolve_official_booklet_title(ctx, &mut doc_hashes);
        let updated_book_title = resolve_official_updated_title(ctx, &mut doc_hashes);
        let tab_exe_title = resolve_tab_title(ctx, TAB_DELTA_ME13_EXE_HASH, None, &mut doc_hashes);
        let title = ctx.resolve_title_field(tl, "Title", &mut doc_hashes);
        let progress = tl.field("Progress").and_then(Value::as_f64);

        let mut phase_sections: Vec<String> = Vec::new();
        let mut revisions_meta: Vec<serde_json::Value> = Vec::new();

        if let Some(data_ids) = tl.field("DataList").and_then(Value::as_list) {
            for dv in data_ids {
                let Some(did) = dv.as_i64() else {
                    continue;
                };
                let Some(&drow) = wiki_data_by_id.get(&did) else {
                    continue;
                };
                consumed_wiki_data.insert(did);
                if let Some(p) = repo.baked_path("TarotWikiData") {
                    source_files.insert(p.to_owned());
                }

                let mut section_blocks: Vec<String> = Vec::new();
                let dtitle = ctx
                    .resolve_field(drow, "Title", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                let ddetails = ctx
                    .resolve_field(drow, "Details", &mut doc_hashes)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
                if !dtitle.is_empty() && !ddetails.is_empty() {
                    section_blocks.push(format!("## {dtitle}\n{ddetails}"));
                } else if !ddetails.is_empty() {
                    section_blocks.push(ddetails.clone());
                } else if !dtitle.is_empty() {
                    section_blocks.push(format!("## {dtitle}"));
                }

                append_wiki_changes(
                    ctx,
                    drow,
                    &dtitle,
                    &ddetails,
                    "##",
                    &wiki_change_by_id,
                    &wiki_unlock_by_id,
                    &main_missions_by_id,
                    &mut consumed_wiki_change,
                    &mut doc_hashes,
                    &mut source_files,
                    &mut section_blocks,
                    &mut revisions_meta,
                );

                if let Some(sub_ids) = drow.field("SubdataList").and_then(Value::as_list) {
                    for sv in sub_ids {
                        let Some(sid) = sv.as_i64() else {
                            continue;
                        };
                        let Some(&srow) = wiki_sub_by_id.get(&sid) else {
                            continue;
                        };
                        consumed_wiki_sub.insert(sid);
                        if let Some(p) = repo.baked_path("TarotWikiSubdata") {
                            source_files.insert(p.to_owned());
                        }
                        let stitle = ctx
                            .resolve_field(srow, "Title", &mut doc_hashes)
                            .map(|s| s.trim().to_owned())
                            .unwrap_or_default();
                        let sdetails = ctx
                            .resolve_field(srow, "Details", &mut doc_hashes)
                            .map(|s| s.trim().to_owned())
                            .unwrap_or_default();
                        if !stitle.is_empty() && !sdetails.is_empty() {
                            section_blocks.push(format!("### {stitle}\n{sdetails}"));
                        } else if !sdetails.is_empty() {
                            section_blocks.push(sdetails.clone());
                        } else if !stitle.is_empty() {
                            section_blocks.push(format!("### {stitle}"));
                        }

                        append_wiki_changes(
                            ctx,
                            srow,
                            &stitle,
                            &sdetails,
                            "###",
                            &wiki_change_by_id,
                            &wiki_unlock_by_id,
                            &main_missions_by_id,
                            &mut consumed_wiki_change,
                            &mut doc_hashes,
                            &mut source_files,
                            &mut section_blocks,
                            &mut revisions_meta,
                        );
                    }
                }

                if !section_blocks.is_empty() {
                    phase_sections.push(section_blocks.join("\n\n"));
                }
            }
        }

        let body = phase_sections.join("\n\n---\n\n");
        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let rel_path = format!("books/as_ive_written/timeline/{tl_id}");
        docs.push(
            Document::new(
                rel_path,
                Category::Books,
                "as_ive_written_timeline",
                title,
                body,
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "timeline_id": tl_id }))
            .with_details(json!({
                "book_title": book_title,
                "updated_book_title": updated_book_title,
                "tab_title": updated_book_title,
                "tab_exe_title": tab_exe_title,
                "timeline_id": tl_id,
                "progress": progress,
                "section_count": phase_sections.len(),
                "revisions": revisions_meta,
            })),
        );
    }

    // -------------------------------------------------------------------------
    // 4. 24 Interactions: `books/as_ive_written/interactions/{id}.txt`
    //    TarotBookInteraction + B1 Config/Level/TarotBook/TarotBookInteraction/
    // -------------------------------------------------------------------------
    let mut consumed_interaction_paths: HashSet<String> = HashSet::new();
    let mut interactions: Vec<&Value> = repo.rows("TarotBookInteraction").iter().collect();
    interactions.sort_by_key(|r| r.field("ID").and_then(Value::as_i64).unwrap_or(0));

    for row in interactions {
        let inter_id = row.field("ID").and_then(Value::as_i64).unwrap_or(0);
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        if let Some(p) = repo.baked_path("TarotBookInteraction") {
            source_files.insert(p.to_owned());
        }

        let book_title = resolve_official_booklet_title(ctx, &mut doc_hashes);
        let tab_title = resolve_tab_title(ctx, TAB_MEM_EXE_HASH, None, &mut doc_hashes);
        let title = ctx.resolve_title_field(row, "Title", &mut doc_hashes);

        let mut lines: Vec<String> = Vec::new();
        if let Some(jpath) = row.field("JsonPath").and_then(Value::as_str)
            && !jpath.is_empty()
        {
            let bpath = json_to_baked_path(jpath);
            consumed_interaction_paths.insert(bpath.clone());
            if let Some(cfg) = repo.decode_config_shared(&bpath)? {
                source_files.insert(bpath);
                render_interaction_script(
                    ctx,
                    &cfg,
                    &talk_by_id,
                    &mut doc_hashes,
                    &mut source_files,
                    &mut lines,
                );
            }
        }

        let body = lines.join("\n");
        if body.trim().is_empty() || doc_hashes.is_empty() {
            continue;
        }

        let rel_path = format!("books/as_ive_written/interactions/{inter_id}");
        docs.push(
            Document::new(
                rel_path,
                Category::Books,
                "as_ive_written_interactions",
                title,
                body,
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "interaction_id": inter_id }))
            .with_details(json!({
                "book_title": book_title,
                "tab_title": tab_title,
                "tab_exe_title": tab_title,
                "interaction_id": inter_id,
                "line_count": lines.len(),
            })),
        );
    }

    // -------------------------------------------------------------------------
    // 5. 3 Logs: `books/as_ive_written/logs/{experiment_files,deletion_log,progress_notes}.txt`
    // -------------------------------------------------------------------------

    // 5a. Experiment Files (`TarotFiles`, 12 voice log entries)
    {
        let mut rows: Vec<&Value> = repo.rows("TarotFiles").iter().collect();
        rows.sort_by_key(|r| r.field("ID").and_then(Value::as_i64).unwrap_or(0));
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut paras: Vec<String> = Vec::new();
        for row in rows {
            if let Some(txt) = ctx.resolve_field(row, "Sentence", &mut doc_hashes) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() {
                    if let Some(p) = repo.baked_path("TarotFiles") {
                        source_files.insert(p.to_owned());
                    }
                    paras.push(trimmed.to_owned());
                }
            }
        }
        let body = paras.join("\n\n");
        if !body.trim().is_empty() && !doc_hashes.is_empty() {
            let book_title = resolve_official_booklet_title(ctx, &mut doc_hashes);
            let updated_book_title = resolve_official_updated_title(ctx, &mut doc_hashes);
            let tab_exe_title =
                resolve_tab_title(ctx, TAB_DELTA_ME13_EXE_HASH, None, &mut doc_hashes);
            let title = ctx
                .lookup_table_text(
                    "TarotWikiSubdata",
                    "ID",
                    SCEPTER_SUBDATA_ID,
                    "Title",
                    &mut doc_hashes,
                )
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            docs.push(
                Document::new(
                    "books/as_ive_written/logs/experiment_files",
                    Category::Books,
                    "as_ive_written_logs",
                    title,
                    body,
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "log_id": "experiment_files" }))
                .with_details(json!({
                    "book_title": book_title,
                    "updated_book_title": updated_book_title,
                    "tab_title": updated_book_title,
                    "tab_exe_title": tab_exe_title,
                    "entry_count": paras.len(),
                })),
            );
        }
    }

    // 5b. Core Deletion Sequence (`TarotBookDeleteInfo`, 26 entries; expands `#1` with SentenceName!)
    {
        let mut rows: Vec<&Value> = repo.rows("TarotBookDeleteInfo").iter().collect();
        rows.sort_by_key(|r| r.field("ID").and_then(Value::as_i64).unwrap_or(0));
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut blocks: Vec<String> = Vec::new();
        let mut progress_descs: Vec<String> = Vec::new();

        for row in rows {
            let sname = ctx
                .resolve_field(row, "SentenceName", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            let param_slice: [&str; 1] = [sname.as_str()];
            let stext = if sname.is_empty() {
                ctx.resolve_field(row, "SentenceTextmapID", &mut doc_hashes)
            } else {
                ctx.resolve_field_with_params(
                    row,
                    "SentenceTextmapID",
                    &ParamSpec::SingleStrs(&param_slice),
                    &mut doc_hashes,
                )
            }
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
            if let Some(pdesc) = ctx.resolve_field(row, "ProgressDesc", &mut doc_hashes) {
                let trimmed = pdesc.trim();
                if !trimmed.is_empty() && !progress_descs.iter().any(|x| x == trimmed) {
                    progress_descs.push(trimmed.to_owned());
                }
            }
            if sname.is_empty() && stext.is_empty() {
                continue;
            }
            if let Some(p) = repo.baked_path("TarotBookDeleteInfo") {
                source_files.insert(p.to_owned());
            }
            if !sname.is_empty() && !stext.is_empty() {
                blocks.push(format!("## {sname}\n{stext}"));
            } else if !stext.is_empty() {
                blocks.push(stext);
            } else {
                blocks.push(format!("## {sname}"));
            }
        }

        let body = blocks.join("\n\n---\n\n");
        if !body.trim().is_empty() && !doc_hashes.is_empty() {
            let book_title = resolve_official_booklet_title(ctx, &mut doc_hashes);
            let updated_book_title = resolve_official_updated_title(ctx, &mut doc_hashes);
            let tab_exe_title =
                resolve_tab_title(ctx, TAB_DELTA_ME13_EXE_HASH, None, &mut doc_hashes);
            let title = progress_descs.first().cloned().unwrap_or_default();
            docs.push(
                Document::new(
                    "books/as_ive_written/logs/deletion_log",
                    Category::Books,
                    "as_ive_written_logs",
                    title,
                    body,
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "log_id": "deletion_log" }))
                .with_details(json!({
                    "book_title": book_title,
                    "updated_book_title": updated_book_title,
                    "tab_title": updated_book_title,
                    "tab_exe_title": tab_exe_title,
                    "entry_count": blocks.len(),
                })),
            );
        }
    }

    // 5c. Progression Notes & Safety Catch-All (`TarotBookCardPack`, `TarotBookEnergy`,
    //     deduplicated `TarotBookCharacterLevel.HintID`, plus any unreferenced/future rows)
    {
        let mut doc_hashes = toc_title_hashes;
        let mut source_files = BTreeSet::new();
        let mut notes: Vec<String> = Vec::new();
        let mut seen_notes: HashSet<String> = HashSet::new();

        for (stem, field) in [
            ("TarotBookCardPack", "Hint"),
            ("TarotBookEnergy", "Toast"),
            ("TarotBookCharacterLevel", "HintID"),
        ] {
            let mut table_used = false;
            for row in repo.rows(stem) {
                if let Some(txt) = ctx.resolve_field(row, field, &mut doc_hashes) {
                    let trimmed = txt.trim();
                    if !trimmed.is_empty() {
                        table_used = true;
                        if seen_notes.insert(trimmed.to_owned()) {
                            notes.push(trimmed.to_owned());
                        }
                    }
                }
            }
            if table_used && let Some(p) = repo.baked_path(stem) {
                source_files.insert(p.to_owned());
            }
        }

        // Safety net for any unreferenced TarotBookSentence / TarotMails / TarotBookClue /
        // TarotWiki* / unconsumed B1 configs / newly added Tarot* tables in future versions.
        for (&sid, &row) in &sentences_by_id {
            if consumed_sentences.contains(&sid) {
                continue;
            }
            if let Some(txt) = ctx.resolve_field(row, "Sentence", &mut doc_hashes) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() && seen_notes.insert(trimmed.to_owned()) {
                    if let Some(p) = repo.baked_path("TarotBookSentence") {
                        source_files.insert(p.to_owned());
                    }
                    notes.push(trimmed.to_owned());
                }
            }
        }
        for (&sid, &row) in &mail_sentences {
            if consumed_mail_sids.contains(&sid) {
                continue;
            }
            if let Some(txt) = ctx.resolve_field(row, "Sentence", &mut doc_hashes) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() && seen_notes.insert(trimmed.to_owned()) {
                    if let Some(p) = repo.baked_path("TarotMails") {
                        source_files.insert(p.to_owned());
                    }
                    notes.push(trimmed.to_owned());
                }
            }
        }
        for (&cid, &row) in &clue_by_id {
            if consumed_clues.contains(&cid) {
                continue;
            }
            if let Some(txt) = ctx.resolve_field(row, "Name", &mut doc_hashes) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() && seen_notes.insert(trimmed.to_owned()) {
                    if let Some(p) = repo.baked_path("TarotBookClue") {
                        source_files.insert(p.to_owned());
                    }
                    notes.push(trimmed.to_owned());
                }
            }
        }
        for (&id, &row) in &wiki_data_by_id {
            if consumed_wiki_data.contains(&id) {
                continue;
            }
            for txt in ctx.extract_all_value_texts_pure(row, &mut doc_hashes) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() && seen_notes.insert(trimmed.to_owned()) {
                    if let Some(p) = repo.baked_path("TarotWikiData") {
                        source_files.insert(p.to_owned());
                    }
                    notes.push(trimmed.to_owned());
                }
            }
        }
        for (&id, &row) in &wiki_sub_by_id {
            if consumed_wiki_sub.contains(&id) {
                continue;
            }
            for txt in ctx.extract_all_value_texts_pure(row, &mut doc_hashes) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() && seen_notes.insert(trimmed.to_owned()) {
                    if let Some(p) = repo.baked_path("TarotWikiSubdata") {
                        source_files.insert(p.to_owned());
                    }
                    notes.push(trimmed.to_owned());
                }
            }
        }
        for (&id, &row) in &wiki_change_by_id {
            if consumed_wiki_change.contains(&id) {
                continue;
            }
            for txt in ctx.extract_all_value_texts_pure(row, &mut doc_hashes) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() && seen_notes.insert(trimmed.to_owned()) {
                    if let Some(p) = repo.baked_path("TarotWikiChangeinfo") {
                        source_files.insert(p.to_owned());
                    }
                    notes.push(trimmed.to_owned());
                }
            }
        }

        // Any B1 Config/ConfigBooklet/TarotBook/ or Config/Level/TarotBook/ not already referenced
        for bpath in repo.iter_paths_with_prefix("Config/ConfigBooklet/TarotBook/") {
            if bpath == config_path || consumed_section_paths.contains(bpath) {
                continue;
            }
            if let Some(cfg) = repo.decode_config_shared(bpath)? {
                let mut local_hashes = BTreeSet::new();
                for txt in ctx.extract_all_value_texts_pure(&cfg, &mut local_hashes) {
                    let trimmed = txt.trim();
                    if !trimmed.is_empty() && seen_notes.insert(trimmed.to_owned()) {
                        notes.push(trimmed.to_owned());
                    }
                }
                if !local_hashes.is_empty() {
                    source_files.insert(bpath.to_owned());
                    doc_hashes.extend(local_hashes);
                }
            }
        }
        for bpath in repo.iter_paths_with_prefix("Config/Level/TarotBook/") {
            if consumed_interaction_paths.contains(bpath) {
                continue;
            }
            if let Some(cfg) = repo.decode_config_shared(bpath)? {
                let mut local_lines = Vec::new();
                let mut local_hashes = BTreeSet::new();
                render_interaction_script(
                    ctx,
                    &cfg,
                    &talk_by_id,
                    &mut local_hashes,
                    &mut source_files,
                    &mut local_lines,
                );
                if !local_lines.is_empty() {
                    source_files.insert(bpath.to_owned());
                    doc_hashes.extend(local_hashes);
                    for line in local_lines {
                        if seen_notes.insert(line.clone()) {
                            notes.push(line);
                        }
                    }
                }
            }
        }

        // Any newly added unknown Tarot* / Book* text tables in v4.8+
        let handled: HashSet<&str> = [
            "BookSeriesConfig",
            "BookSeriesWorld",
            "BookDisplayType",
            "LocalbookConfig",
            "ItemConfigBook",
            "TarotBookCharacter",
            "TarotBookRevealedCharacter",
            "TarotBookCharacterLevel",
            "TarotBookStory",
            "TarotBookClue",
            "TarotBookSentence",
            "TarotBookCardPack",
            "TarotBookEnergy",
            "TarotBookDeleteInfo",
            "TarotBookInteraction",
            "TarotFiles",
            "TarotMailbox",
            "TarotMailboxGroup",
            "TarotMails",
            "TarotWikiTimeline",
            "TarotWikiData",
            "TarotWikiSubdata",
            "TarotWikiChangeinfo",
            "TarotWikiUnlockConditions",
        ]
        .into_iter()
        .collect();

        for stem in claimed_tables {
            if handled.contains(stem.as_str()) {
                continue;
            }
            let mut table_used = false;
            for row in repo.rows(stem) {
                let vals = ctx.extract_all_value_texts_pure(row, &mut doc_hashes);
                for txt in vals {
                    let trimmed = txt.trim();
                    if !trimmed.is_empty() {
                        table_used = true;
                        if seen_notes.insert(trimmed.to_owned()) {
                            notes.push(trimmed.to_owned());
                        }
                    }
                }
            }
            if table_used && let Some(p) = repo.baked_path(stem) {
                source_files.insert(p.to_owned());
            }
        }

        for key in TAROT_BOOK_EXTRA_HINT_KEYS {
            if let Some(txt) = ctx.resolve_key(key, &mut doc_hashes) {
                let trimmed = txt.trim();
                if !trimmed.is_empty() && seen_notes.insert(trimmed.to_owned()) {
                    notes.push(trimmed.to_owned());
                }
            }
        }
        // Claim alternate tab title hashes cleanly so they never leak to residual_textmap.
        let _ = ctx.resolve_hash(TAB_SAGA_OF_HEROES_ALT_HASH, &mut doc_hashes);
        let _ = ctx.resolve_hash(TAB_FLAME_CHASER_PATH_ALT_HASH, &mut doc_hashes);

        let body = notes.join("\n\n");
        if !body.trim().is_empty() && !doc_hashes.is_empty() {
            let book_title = resolve_official_booklet_title(ctx, &mut doc_hashes);
            docs.push(
                Document::new(
                    "books/as_ive_written/logs/progress_notes",
                    Category::Books,
                    "as_ive_written_logs",
                    book_title.clone(),
                    body,
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "log_id": "progress_notes" }))
                .with_details(json!({
                    "book_title": book_title,
                    "tab_title": book_title,
                    "entry_count": notes.len(),
                })),
            );
        }
    }

    Ok(docs)
}

/// Strips a redundant leading line from `content` when it equals `heading` (after trimming)
/// and further non-empty content lines follow.
fn strip_leading_duplicate_heading(content: &str, heading: &str) -> String {
    let trimmed_heading = heading.trim();
    if trimmed_heading.is_empty() {
        return content.trim().to_owned();
    }
    let trimmed = content.trim();
    let mut lines = trimmed.lines();
    let Some(first_line) = lines.next() else {
        return String::new();
    };
    if first_line.trim() != trimmed_heading {
        return trimmed.to_owned();
    }
    let rest: Vec<&str> = lines.collect();
    if rest.iter().any(|l| !l.trim().is_empty()) {
        rest.join("\n").trim().to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Filters a full-snapshot revision string down to only novel lines not already present in
/// `seen_lines`, preserving paragraph breaks and adding newly emitted lines to `seen_lines`
/// after scanning the revision.
fn filter_novel_revision_text(rev_text: &str, seen_lines: &mut HashSet<String>) -> String {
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

/// Resolves the `MainMissionID` referenced by a `TarotWikiUnlockConditions` row (`Type == 1`
/// holds `MainMissionID`; `Type == 7` holds `SubMissionID`, where `SubMissionID / 100` is the
/// owning `MainMissionID`).
fn resolve_wiki_unlock_mission_id(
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

#[allow(clippy::too_many_arguments)]
fn append_wiki_changes(
    ctx: &LangContext<'_>,
    row: &Value,
    base_title: &str,
    base_details: &str,
    heading_prefix: &str,
    wiki_change_by_id: &HashMap<i64, &Value>,
    wiki_unlock_by_id: &HashMap<i64, &Value>,
    main_missions_by_id: &HashMap<i64, &Value>,
    consumed_wiki_change: &mut HashSet<i64>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
    out_blocks: &mut Vec<String>,
    revisions_meta: &mut Vec<serde_json::Value>,
) {
    let Some(cids) = row.field("ChangeID").and_then(Value::as_list) else {
        return;
    };

    let mut seen_lines: HashSet<String> = base_details
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    let mut current_title = base_title.to_owned();

    for cv in cids {
        let Some(cid) = cv.as_i64() else {
            continue;
        };
        let Some(&crow) = wiki_change_by_id.get(&cid) else {
            continue;
        };
        consumed_wiki_change.insert(cid);
        if let Some(p) = ctx.repo().baked_path("TarotWikiChangeinfo") {
            source_files.insert(p.to_owned());
        }
        let ntitle = ctx
            .resolve_field(crow, "NewTitle", doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let ndetails = ctx
            .resolve_field(crow, "NewDetails", doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();

        let unlock_id = crow.field("UnlockID").and_then(Value::as_i64);
        let mut mission_id: Option<i64> = None;
        let mut mission_name = String::new();
        if let Some(uid) = unlock_id
            && let Some(&urow) = wiki_unlock_by_id.get(&uid)
        {
            if let Some(p) = ctx.repo().baked_path("TarotWikiUnlockConditions") {
                source_files.insert(p.to_owned());
            }
            if let Some(mm_id) = resolve_wiki_unlock_mission_id(urow, main_missions_by_id) {
                mission_id = Some(mm_id);
                if let Some(&mm_row) = main_missions_by_id.get(&mm_id) {
                    for p in ctx.repo().baked_paths_with_ld("MainMission") {
                        source_files.insert(p.to_owned());
                    }
                    mission_name = ctx
                        .resolve_field(mm_row, "Name", doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .unwrap_or_default();
                }
            }
        }

        revisions_meta.push(json!({
            "change_id": cid,
            "unlock_id": unlock_id,
            "mission_id": mission_id,
            "mission_name": mission_name,
        }));

        let title_changed = !ntitle.is_empty() && ntitle != current_title;
        let novel_details = filter_novel_revision_text(&ndetails, &mut seen_lines);
        if !title_changed && novel_details.is_empty() {
            continue;
        }
        if title_changed {
            current_title.clone_from(&ntitle);
        }

        let mut parts: Vec<String> = Vec::new();
        if title_changed {
            parts.push(format!("{heading_prefix} {ntitle}"));
        }
        if !mission_name.is_empty() {
            parts.push(format!("#### {mission_name}"));
        }
        if !novel_details.is_empty() {
            parts.push(novel_details);
        }
        if !parts.is_empty() {
            out_blocks.push(parts.join("\n"));
        }
    }
}

/// Renders a B1 `Config/Level/TarotBook/TarotBookInteraction/TBInteractionAct_*.bytes` script
/// into clean dialogue lines (`Speaker: Line` / `> Choice`) without any synthetic tags.
fn render_interaction_script(
    ctx: &LangContext<'_>,
    cfg: &Value,
    talk_by_id: &HashMap<i64, &Value>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
    out_lines: &mut Vec<String>,
) {
    let mut seen_sids: HashSet<i64> = HashSet::new();

    for seq_key in ["OnInitSequece", "OnStartSequece"] {
        let Some(seqs) = cfg.field(seq_key).and_then(Value::as_list) else {
            continue;
        };
        for seq in seqs {
            let Some(tasks) = seq.field("TaskList").and_then(Value::as_list) else {
                continue;
            };
            for task in tasks {
                if let Some(talk_list) = task.field("TalkInfoList").and_then(Value::as_list) {
                    for ti in talk_list {
                        if let Some(sid) = ti.field("TalkSentenceID").and_then(Value::as_i64)
                            && sid > 0
                            && seen_sids.insert(sid)
                        {
                            emit_talk_line(
                                ctx,
                                sid,
                                false,
                                talk_by_id,
                                doc_hashes,
                                source_files,
                                out_lines,
                            );
                        }
                    }
                }
                if let Some(opt_list) = task.field("OptionList").and_then(Value::as_list) {
                    for opt in opt_list {
                        if let Some(sid) = opt.field("TalkSentenceID").and_then(Value::as_i64)
                            && sid > 0
                            && seen_sids.insert(sid)
                        {
                            emit_talk_line(
                                ctx,
                                sid,
                                true,
                                talk_by_id,
                                doc_hashes,
                                source_files,
                                out_lines,
                            );
                        }
                    }
                }
            }
        }
    }

    // Fallback scan for any nested TalkSentenceIDs or inline text not inside TalkInfoList/OptionList
    let mut fallback_sids = Vec::new();
    collect_talk_sentence_ids(cfg, &mut fallback_sids);
    for sid in fallback_sids {
        if seen_sids.insert(sid) {
            emit_talk_line(
                ctx,
                sid,
                false,
                talk_by_id,
                doc_hashes,
                source_files,
                out_lines,
            );
        }
    }

    for txt in ctx.extract_all_value_texts_pure(cfg, doc_hashes) {
        let trimmed = txt.trim();
        if !trimmed.is_empty() && !out_lines.iter().any(|l| l == trimmed) {
            out_lines.push(trimmed.to_owned());
        }
    }
}

fn emit_talk_line(
    ctx: &LangContext<'_>,
    sid: i64,
    is_option: bool,
    talk_by_id: &HashMap<i64, &Value>,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
    out_lines: &mut Vec<String>,
) {
    let Some(trow) = talk_by_id.get(&sid).copied() else {
        return;
    };
    let speaker = ctx
        .resolve_field(trow, "TextmapTalkSentenceName", doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let text = ctx
        .resolve_field(trow, "TalkSentenceText", doc_hashes)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    if text.is_empty() {
        return;
    }
    if let Some(p) = ctx.repo().baked_path("TalkSentenceConfig") {
        source_files.insert(p.to_owned());
    }
    if is_option {
        out_lines.push(format!("> {text}"));
    } else if speaker.is_empty() {
        out_lines.push(text);
    } else {
        out_lines.push(format!("{speaker}: {text}"));
    }
}

/// Recursively collects `SentenceID` / `SentenceIDList` integers from a decoded B1 booklet config.
fn collect_tarot_sentence_ids(val: &Value, out: &mut Vec<i64>) {
    match val {
        Value::Obj(fields) => {
            for (k, v) in fields {
                if k == "SentenceID" {
                    if let Some(id) = v.as_i64()
                        && id > 0
                    {
                        out.push(id);
                    }
                } else if k == "SentenceIDList" {
                    if let Some(items) = v.as_list() {
                        for item in items {
                            if let Some(id) = item.as_i64()
                                && id > 0
                            {
                                out.push(id);
                            }
                        }
                    }
                } else {
                    collect_tarot_sentence_ids(v, out);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                collect_tarot_sentence_ids(item, out);
            }
        }
        Value::Map(entries) => {
            for (_, v) in entries {
                collect_tarot_sentence_ids(v, out);
            }
        }
        _ => {}
    }
}

/// Recursively collects `TalkSentenceID` integers from a decoded B1 `Config/Level/TarotBook/` graph.
fn collect_talk_sentence_ids(val: &Value, out: &mut Vec<i64>) {
    match val {
        Value::Obj(fields) => {
            for (k, v) in fields {
                if k == "TalkSentenceID" {
                    if let Some(id) = v.as_i64()
                        && id > 0
                    {
                        out.push(id);
                    }
                } else {
                    collect_talk_sentence_ids(v, out);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                collect_talk_sentence_ids(item, out);
            }
        }
        Value::Map(entries) => {
            for (_, v) in entries {
                collect_talk_sentence_ids(v, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_table_classifier_and_collectors() {
        assert!(is_book_table("BookSeriesConfig"));
        assert!(is_book_table("LocalbookConfig"));
        assert!(is_book_table("ItemConfigBook"));
        assert!(is_book_table("TarotBookSentence"));
        assert!(is_book_table("TarotMails"));
        assert!(!is_book_table("AvatarConfig"));

        let cfg = Value::Obj(vec![
            (
                "SentenceIDList".to_owned(),
                Value::List(vec![Value::Int(4_010_101), Value::Int(4_010_102)]),
            ),
            ("SentenceID".to_owned(), Value::Int(4_010_103)),
            ("TalkSentenceID".to_owned(), Value::Int(401_310_101)),
        ]);
        let mut sids = Vec::new();
        collect_tarot_sentence_ids(&cfg, &mut sids);
        assert_eq!(sids, vec![4_010_101, 4_010_102, 4_010_103]);

        let mut tsids = Vec::new();
        collect_talk_sentence_ids(&cfg, &mut tsids);
        assert_eq!(tsids, vec![401_310_101]);
    }

    #[test]
    fn strip_leading_duplicate_heading_only_when_body_follows() {
        assert_eq!(
            strip_leading_duplicate_heading(
                "Letter to All\n\nGreetings everyone.\nBody line.",
                "Letter to All"
            ),
            "Greetings everyone.\nBody line."
        );
        // If content is ONLY the heading, keep it intact.
        assert_eq!(
            strip_leading_duplicate_heading("Letter to All", "Letter to All"),
            "Letter to All"
        );
        // If line 1 differs from heading, leave untouched.
        assert_eq!(
            strip_leading_duplicate_heading("First paragraph\nSecond.", "Different Heading"),
            "First paragraph\nSecond."
        );
    }

    #[test]
    fn filter_novel_revision_text_deduplicates_base_and_prior_revisions() {
        let mut seen: HashSet<String> = ["Line A".to_owned(), "Line B".to_owned()]
            .into_iter()
            .collect();
        let rev1 = "Line A\nLine B\n\nUpdate 1";
        assert_eq!(filter_novel_revision_text(rev1, &mut seen), "Update 1");
        let rev2 = "Line A\nLine B\nUpdate 1\nUpdate 2";
        assert_eq!(filter_novel_revision_text(rev2, &mut seen), "Update 2");
        // Identical snapshot yields empty
        assert_eq!(filter_novel_revision_text(rev2, &mut seen), "");
    }

    #[test]
    fn resolve_wiki_unlock_mission_id_handles_type_1_and_type_7() {
        let dummy = Value::Null;
        let mut missions = HashMap::new();
        missions.insert(1_040_612, &dummy);
        missions.insert(1_043_710, &dummy);

        let u_type7 = Value::Obj(vec![(
            "Conditions".to_owned(),
            Value::List(vec![Value::Obj(vec![
                ("Type".to_owned(), Value::Int(7)),
                ("Param".to_owned(), Value::Str("104061221".to_owned())),
            ])]),
        )]);
        assert_eq!(
            resolve_wiki_unlock_mission_id(&u_type7, &missions),
            Some(1_040_612)
        );

        let u_type1 = Value::Obj(vec![(
            "Conditions".to_owned(),
            Value::List(vec![Value::Obj(vec![
                ("Type".to_owned(), Value::Int(1)),
                ("Param".to_owned(), Value::Str("1043710".to_owned())),
            ])]),
        )]);
        assert_eq!(
            resolve_wiki_unlock_mission_id(&u_type1, &missions),
            Some(1_043_710)
        );
    }
}
