//! Category 13: `items/` — Per-item files for lore-bearing items (`consumables/{id}`,
//! `materials/{id}`, `mission_items/{id}`, `valuables/{id}`), 7 official Phonograph album
//! files (`phonograph/{album_id}`), compact cosmetic catalogs, and synthesis recipes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use serde_json::json;

use crate::context::LangContext;
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// Extracts all structured documents for `items/`.
#[allow(clippy::too_many_lines)]
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let claimed = claim_item_tables(ctx);
    if claimed.is_empty() {
        return Ok(Vec::new());
    }

    // Index ItemComefrom by item ID
    let mut comefrom_by_item: BTreeMap<i64, Vec<(i64, &Value)>> = BTreeMap::new();
    for row in ctx.repo().rows("ItemComefrom") {
        if let Some(item_id) = first_i64(row, &["ID", "ItemID"]) {
            let cf_id = first_i64(row, &["ComefromID", "SortID"]).unwrap_or(0);
            comefrom_by_item
                .entry(item_id)
                .or_default()
                .push((cf_id, row));
        }
    }
    for list in comefrom_by_item.values_mut() {
        list.sort_by_key(|(cf_id, _)| *cf_id);
    }

    // Index ItemPurpose by ID
    let mut purposes: HashMap<i64, &Value> = HashMap::new();
    for row in ctx.repo().rows("ItemPurpose") {
        if let Some(pid) = first_i64(row, &["ID", "PurposeType"]) {
            purposes.insert(pid, row);
        }
    }

    let mut used_comefrom_items: HashSet<i64> = HashSet::new();
    let mut used_purposes: HashSet<i64> = HashSet::new();
    let mut docs: Vec<Document> = Vec::new();

    // 1. Core ItemConfig (+LD): 1 file per lore-bearing item; name-only items grouped cleanly
    let mut item_rows: Vec<(i64, &Value)> = ctx
        .repo()
        .rows_with_ld("ItemConfig")
        .into_iter()
        .filter_map(|row| Some((first_i64(row, &["ID", "ItemID"])?, row)))
        .collect();
    item_rows.sort_by_key(|(id, _)| *id);

    let mut seen_item_ids: HashSet<i64> = HashSet::new();
    let mut name_only_items: Vec<(String, BTreeSet<u64>, Vec<String>)> = Vec::new();

    for (item_id, row) in item_rows {
        if !seen_item_ids.insert(item_id) {
            continue;
        }
        let main_type = extract_item_main_type(row);
        let sub_type = first_i64(row, &["ItemSubType"]);
        let purpose_type = first_i64(row, &["PurposeType"]);
        let rarity = extract_rarity_stars(row);

        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        for p in ctx.repo().baked_paths_with_ld("ItemConfig") {
            source_files.insert(p.to_owned());
        }

        let name = resolve_first_text(ctx, row, &["ItemName", "Name"], &mut doc_hashes)
            .unwrap_or_default();
        let desc = resolve_first_text(ctx, row, &["ItemDesc", "Desc"], &mut doc_hashes)
            .unwrap_or_default();
        let bg_desc = resolve_first_text(ctx, row, &["ItemBGDesc", "BGDesc"], &mut doc_hashes)
            .unwrap_or_default();

        let mut extra_texts = Vec::new();
        for (field, text) in ctx.extract_all_value_texts(row, &mut doc_hashes) {
            if !is_title_field(&field)
                && text != name
                && text != desc
                && text != bg_desc
                && !extra_texts.contains(&text)
            {
                extra_texts.push(text);
            }
        }

        let purpose_name = purpose_type.and_then(|pid| {
            let prow = purposes.get(&pid)?;
            used_purposes.insert(pid);
            if let Some(p) = ctx.repo().baked_path("ItemPurpose") {
                source_files.insert(p.to_owned());
            }
            resolve_first_text(ctx, prow, &["PurposeText", "Name"], &mut doc_hashes)
        });

        let sources = resolve_item_sources(
            ctx,
            item_id,
            &comefrom_by_item,
            &mut used_comefrom_items,
            &mut doc_hashes,
        );
        if !sources.is_empty()
            && let Some(p) = ctx.repo().baked_path("ItemComefrom")
        {
            source_files.insert(p.to_owned());
        }

        let mut body_parts = Vec::new();
        if !desc.is_empty() {
            body_parts.push(desc);
        }
        if !bg_desc.is_empty() && !body_parts.contains(&bg_desc) {
            body_parts.push(bg_desc);
        }
        for ex in extra_texts {
            if !body_parts.contains(&ex) {
                body_parts.push(ex);
            }
        }

        // Lore-bearing items (has real desc / bg_desc / extra prose) -> 1 file per item!
        if !body_parts.is_empty() && !doc_hashes.is_empty() {
            let type_dir = item_type_dir(main_type);
            docs.push(
                Document::new(
                    format!("items/{type_dir}/{item_id}"),
                    Category::Items,
                    type_dir,
                    name,
                    body_parts.join("\n\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "item_id": item_id }))
                .with_details(json!({
                    "item_id": item_id,
                    "rarity": rarity,
                    "main_type": main_type,
                    "sub_type": sub_type,
                    "purpose_type": purpose_type,
                    "purpose_name": purpose_name,
                    "sources": sources,
                })),
            );
        } else if !name.is_empty() && !doc_hashes.is_empty() {
            // Name-only item (e.g. MainType=8 cosmetics or bare placeholder icons) -> group cleanly
            name_only_items.push((name, doc_hashes, sources));
        }
    }

    if !name_only_items.is_empty() {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        for p in ctx.repo().baked_paths_with_ld("ItemConfig") {
            source_files.insert(p.to_owned());
        }
        let mut lines = Vec::new();
        let mut seen = HashSet::new();
        let mut any_cf = false;
        for (name, h, srcs) in name_only_items {
            doc_hashes.extend(h);
            if !srcs.is_empty() {
                any_cf = true;
            }
            if seen.insert(name.clone()) {
                lines.push(name);
            }
        }
        if any_cf && let Some(p) = ctx.repo().baked_path("ItemComefrom") {
            source_files.insert(p.to_owned());
        }
        if !lines.is_empty() && !doc_hashes.is_empty() {
            docs.push(
                Document::new(
                    "items/cosmetics/display_items",
                    Category::Items,
                    "cosmetics",
                    "",
                    lines.join("\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "subsystem": "display_items" }))
                .with_details(json!({ "entry_count": lines.len() })),
            );
        }
    }

    // 2. Phonograph Albums (`items/phonograph/{album_id}` — 7 official BackGroundMusicGroup albums!)
    docs.extend(extract_phonograph_albums(
        ctx,
        &comefrom_by_item,
        &mut used_comefrom_items,
    ));

    // 3. Classify remaining claimed tables into cosmetics groups vs synthesis
    let mut icon_tables: Vec<&str> = Vec::new();
    let mut phone_tables: Vec<&str> = Vec::new();
    let mut room_tables: Vec<&str> = Vec::new();
    let mut synth_tables: Vec<&str> = Vec::new();

    for stem in &claimed {
        match stem.as_str() {
            "ItemConfig"
            | "ItemConfigLD"
            | "ItemComefrom"
            | "ItemPurpose"
            | "BackGroundMusic"
            | "BackGroundMusicGroup"
            | "ItemConfigDisk" => {}
            s if s.starts_with("PlayerIcon")
                || s.starts_with("HeadFrame")
                || s == "ItemConfigAvatarPlayerIcon"
                || s == "ItemConfigAvatarRank" =>
            {
                icon_tables.push(s);
            }
            s if s.starts_with("ChatBubble")
                || s.starts_with("PhoneTheme")
                || s.starts_with("PersonalCard")
                || s == "ItemPlayerCard" =>
            {
                phone_tables.push(s);
            }
            s if s.starts_with("ItemConfigTrainDynamic")
                || s.starts_with("ItemConfigPlayerRoomDynamic")
                || s.starts_with("PamSkin")
                || s.starts_with("AvatarSkin")
                || s.starts_with("ItemConfig") =>
            {
                room_tables.push(s);
            }
            s => synth_tables.push(s),
        }
    }

    for (slug, tables) in [
        ("icons_and_frames", icon_tables.as_slice()),
        ("chat_and_phone", phone_tables.as_slice()),
        ("decor_and_skins", room_tables.as_slice()),
    ] {
        if let Some(doc) = build_pure_group_doc(
            ctx,
            &format!("items/cosmetics/{slug}"),
            "cosmetics",
            tables,
            &comefrom_by_item,
            &mut used_comefrom_items,
        ) {
            docs.push(doc);
        }
    }

    // 4. Synthesis, recipes & remaining unlinked ItemComefrom / ItemPurpose
    if let Some(doc) = build_synthesis_doc(
        ctx,
        &synth_tables,
        &purposes,
        &used_purposes,
        &comefrom_by_item,
        &used_comefrom_items,
    ) {
        docs.push(doc);
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

fn item_type_dir(main_type: i64) -> &'static str {
    match main_type {
        5 => "consumables",
        6 => "materials",
        7 => "mission_items",
        _ => "valuables",
    }
}

fn claim_item_tables(ctx: &LangContext<'_>) -> Vec<String> {
    let mut matched = Vec::new();
    for stem in ctx.repo().all_tables_sorted() {
        if ctx.is_table_claimed(stem) {
            continue;
        }
        if is_item_owned_table(stem) {
            ctx.claim_table(stem);
            matched.push(stem.clone());
        }
    }
    matched
}

fn is_item_owned_table(stem: &str) -> bool {
    stem == "ItemConfig"
        || stem == "ItemConfigLD"
        || stem == "ItemConfigDisk"
        || stem == "ItemConfigAvatarPlayerIcon"
        || stem == "ItemConfigAvatarRank"
        || stem == "ItemConfigTrainDynamic"
        || stem == "ItemConfigPlayerRoomDynamic"
        || stem == "ItemConfigCurrency"
        || stem == "ItemPlayerCard"
        || stem == "ItemComefrom"
        || stem == "ItemPurpose"
        || stem == "BackGroundMusic"
        || stem == "BackGroundMusicGroup"
        || stem == "PlayerIcon"
        || stem == "HeadFrame"
        || stem == "ChatBubble"
        || stem == "PhoneTheme"
        || stem == "PersonalCard"
        || stem.starts_with("ItemCompose")
        || stem.starts_with("ItemUse")
        || stem.starts_with("ItemCure")
        || stem.starts_with("ItemDisplay")
        || stem.starts_with("ItemRank")
        || stem.starts_with("PamSkin")
        || stem.starts_with("AvatarSkin")
        || (stem.starts_with("ItemConfig")
            && !matches!(
                stem,
                "ItemConfigBook"
                    | "ItemConfigAvatar"
                    | "ItemConfigAvatarLD"
                    | "ItemConfigEquipment"
                    | "ItemConfigRelic"
            ))
}

// ---------------------------------------------------------------------------
// Phonograph Albums (`items/phonograph/{album_id}`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_phonograph_albums(
    ctx: &LangContext<'_>,
    comefrom_by_item: &BTreeMap<i64, Vec<(i64, &Value)>>,
    used_comefrom_items: &mut HashSet<i64>,
) -> Vec<Document> {
    let mut albums: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("BackGroundMusicGroup") {
        if let Some(gid) = first_i64(row, &["ID", "GroupID"]) {
            albums.insert(gid, row);
        }
    }

    let mut disks_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("ItemConfigDisk") {
        if let Some(did) = first_i64(row, &["ID", "ItemID"]) {
            disks_by_id.insert(did, row);
        }
    }

    let mut tracks_by_album: BTreeMap<i64, Vec<(i64, &Value)>> = BTreeMap::new();
    for row in ctx.repo().rows("BackGroundMusic") {
        let Some(mid) = first_i64(row, &["ID", "MusicID"]) else {
            continue;
        };
        let gid = first_i64(row, &["GroupID"]).unwrap_or(0);
        tracks_by_album.entry(gid).or_default().push((mid, row));
    }
    for list in tracks_by_album.values_mut() {
        list.sort_by_key(|(mid, _)| *mid);
    }

    let mut all_album_ids: BTreeSet<i64> = BTreeSet::new();
    all_album_ids.extend(albums.keys().copied());
    all_album_ids.extend(tracks_by_album.keys().copied());

    let mut used_disks: HashSet<i64> = HashSet::new();
    let mut docs = Vec::new();

    for gid in all_album_ids {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();

        let title = albums
            .get(&gid)
            .and_then(|grow| {
                if let Some(p) = ctx.repo().baked_path("BackGroundMusicGroup") {
                    source_files.insert(p.to_owned());
                }
                resolve_first_text(ctx, grow, &["GroupName", "Name", "Title"], &mut doc_hashes)
            })
            .unwrap_or_default();

        let tracks = tracks_by_album.get(&gid).map_or(&[][..], Vec::as_slice);
        let mut blocks = Vec::new();
        let mut used_music = false;
        let mut used_disk_table = false;
        let mut used_cf = false;

        for &(mid, mrow) in tracks {
            let mname =
                resolve_first_text(ctx, mrow, &["MusicName", "Name", "Title"], &mut doc_hashes)
                    .unwrap_or_default();
            let bgm_desc = resolve_first_text(
                ctx,
                mrow,
                &["BGMDesc", "MusicDesc", "Desc"],
                &mut doc_hashes,
            )
            .unwrap_or_default();
            let unlock_desc =
                resolve_first_text(ctx, mrow, &["UnlockDesc"], &mut doc_hashes).unwrap_or_default();

            let mut parts = Vec::new();
            if !bgm_desc.is_empty() {
                parts.push(bgm_desc);
            }
            if !unlock_desc.is_empty() && !parts.contains(&unlock_desc) {
                parts.push(unlock_desc);
            }
            for (field, text) in ctx.extract_all_value_texts(mrow, &mut doc_hashes) {
                if !is_title_field(&field) && text != mname && !parts.contains(&text) {
                    parts.push(text);
                }
            }

            if let Some(&drow) = disks_by_id.get(&mid) {
                used_disks.insert(mid);
                used_disk_table = true;
                for text in ctx.extract_all_value_texts_pure(drow, &mut doc_hashes) {
                    if text != mname && !parts.contains(&text) {
                        parts.push(text);
                    }
                }
                let srcs = resolve_item_sources(
                    ctx,
                    mid,
                    comefrom_by_item,
                    used_comefrom_items,
                    &mut doc_hashes,
                );
                if !srcs.is_empty() {
                    used_cf = true;
                }
            }

            if mname.is_empty() && parts.is_empty() {
                continue;
            }
            used_music = true;
            let mut block = String::new();
            if !mname.is_empty() && !parts.is_empty() {
                let _ = writeln!(block, "## {mname}");
            } else if !mname.is_empty() {
                let _ = writeln!(block, "{mname}");
            }
            for p in parts {
                let _ = writeln!(block, "{p}");
            }
            blocks.push(block.trim_end().to_owned());
        }

        if blocks.is_empty() || doc_hashes.is_empty() {
            continue;
        }
        if used_music && let Some(p) = ctx.repo().baked_path("BackGroundMusic") {
            source_files.insert(p.to_owned());
        }
        if used_disk_table && let Some(p) = ctx.repo().baked_path("ItemConfigDisk") {
            source_files.insert(p.to_owned());
        }
        if used_cf && let Some(p) = ctx.repo().baked_path("ItemComefrom") {
            source_files.insert(p.to_owned());
        }

        let slug = if gid == 0 {
            "other".to_owned()
        } else {
            gid.to_string()
        };
        docs.push(
            Document::new(
                format!("items/phonograph/{slug}"),
                Category::Items,
                "phonograph",
                title,
                blocks.join("\n\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "album_id": gid }))
            .with_details(json!({
                "album_id": gid,
                "track_count": blocks.len(),
            })),
        );
    }

    // Any remaining ItemConfigDisk rows not linked to a BackGroundMusic ID
    let mut rem_hashes = BTreeSet::new();
    let mut rem_sources = BTreeSet::new();
    let mut rem_blocks = Vec::new();
    let mut seen_rem = HashSet::new();
    let mut rem_cf = false;
    for (&did, &drow) in &disks_by_id {
        if used_disks.contains(&did) {
            continue;
        }
        let srcs = resolve_item_sources(
            ctx,
            did,
            comefrom_by_item,
            used_comefrom_items,
            &mut rem_hashes,
        );
        if !srcs.is_empty() {
            rem_cf = true;
        }
        if let Some(b) = render_pure_row(ctx, drow, &mut rem_hashes)
            && seen_rem.insert(b.clone())
        {
            if let Some(p) = ctx.repo().baked_path("ItemConfigDisk") {
                rem_sources.insert(p.to_owned());
            }
            rem_blocks.push(b);
        }
    }
    if rem_cf && let Some(p) = ctx.repo().baked_path("ItemComefrom") {
        rem_sources.insert(p.to_owned());
    }
    if !rem_blocks.is_empty() && !rem_hashes.is_empty() {
        docs.push(
            Document::new(
                "items/phonograph/unlinked_disks",
                Category::Items,
                "phonograph",
                "",
                rem_blocks.join("\n\n"),
            )
            .with_source_files(rem_sources)
            .with_referenced_hash64(rem_hashes)
            .with_primary_ids(json!({ "subsystem": "unlinked_disks" }))
            .with_details(json!({ "entry_count": rem_blocks.len() })),
        );
    }

    docs
}

// ---------------------------------------------------------------------------
// Cosmetics & Synthesis Compact Pure Documents
// ---------------------------------------------------------------------------

fn build_pure_group_doc(
    ctx: &LangContext<'_>,
    rel_path: &str,
    subcategory: &str,
    tables: &[&str],
    comefrom_by_item: &BTreeMap<i64, Vec<(i64, &Value)>>,
    used_comefrom_items: &mut HashSet<i64>,
) -> Option<Document> {
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut used_tables = BTreeSet::new();
    let mut blocks = Vec::new();
    let mut seen = HashSet::new();
    let mut used_cf = false;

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

        let mut hit = false;
        for (id_opt, _, row) in sorted {
            if (stem.starts_with("ItemConfig") || stem == "ItemPlayerCard")
                && let Some(iid) = id_opt
            {
                let srcs = resolve_item_sources(
                    ctx,
                    iid,
                    comefrom_by_item,
                    used_comefrom_items,
                    &mut doc_hashes,
                );
                if !srcs.is_empty() {
                    used_cf = true;
                }
            }
            if let Some(b) = render_pure_row(ctx, row, &mut doc_hashes) {
                hit = true;
                if seen.insert(b.clone()) {
                    blocks.push(b);
                }
            }
        }
        if hit {
            source_files.insert(table.baked_path.clone());
            used_tables.insert(stem.to_owned());
        }
    }

    if used_cf && let Some(p) = ctx.repo().baked_path("ItemComefrom") {
        source_files.insert(p.to_owned());
    }
    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    Some(
        Document::new(
            rel_path,
            Category::Items,
            subcategory,
            "",
            blocks.join("\n\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "item_group": rel_path }))
        .with_details(json!({
            "table_names": used_tables.into_iter().collect::<Vec<_>>(),
            "entry_count": blocks.len(),
        })),
    )
}

fn build_synthesis_doc(
    ctx: &LangContext<'_>,
    tables: &[&str],
    purposes: &HashMap<i64, &Value>,
    used_purposes: &HashSet<i64>,
    comefrom_by_item: &BTreeMap<i64, Vec<(i64, &Value)>>,
    used_comefrom_items: &HashSet<i64>,
) -> Option<Document> {
    let mut doc_hashes = BTreeSet::new();
    let mut source_files = BTreeSet::new();
    let mut used_tables = BTreeSet::new();
    let mut blocks = Vec::new();
    let mut seen = HashSet::new();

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

        let mut hit = false;
        for (_, _, row) in sorted {
            if let Some(b) = render_pure_row(ctx, row, &mut doc_hashes) {
                hit = true;
                if seen.insert(b.clone()) {
                    blocks.push(b);
                }
            }
        }
        if hit {
            source_files.insert(table.baked_path.clone());
            used_tables.insert(stem.to_owned());
        }
    }

    // Any unused ItemPurpose rows
    let mut rem_purposes: Vec<(i64, &Value)> = purposes
        .iter()
        .filter(|(id, _)| !used_purposes.contains(id))
        .map(|(&id, &r)| (id, r))
        .collect();
    rem_purposes.sort_by_key(|(id, _)| *id);
    for (_, prow) in rem_purposes {
        for text in ctx.extract_all_value_texts_pure(prow, &mut doc_hashes) {
            if seen.insert(text.clone()) {
                if let Some(p) = ctx.repo().baked_path("ItemPurpose") {
                    source_files.insert(p.to_owned());
                }
                used_tables.insert("ItemPurpose".to_owned());
                blocks.push(text);
            }
        }
    }

    // Any remaining ItemComefrom strings not already attached to an item's metadata
    for (&item_id, rows) in comefrom_by_item {
        if used_comefrom_items.contains(&item_id) {
            continue;
        }
        for &(_, row) in rows {
            for text in ctx.extract_all_value_texts_pure(row, &mut doc_hashes) {
                if seen.insert(text.clone()) {
                    if let Some(p) = ctx.repo().baked_path("ItemComefrom") {
                        source_files.insert(p.to_owned());
                    }
                    used_tables.insert("ItemComefrom".to_owned());
                    blocks.push(text);
                }
            }
        }
    }

    if blocks.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    Some(
        Document::new(
            "items/synthesis",
            Category::Items,
            "synthesis",
            "",
            blocks.join("\n\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "subsystem": "synthesis" }))
        .with_details(json!({
            "table_names": used_tables.into_iter().collect::<Vec<_>>(),
            "entry_count": blocks.len(),
        })),
    )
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

fn resolve_item_sources(
    ctx: &LangContext<'_>,
    item_id: i64,
    comefrom_by_item: &BTreeMap<i64, Vec<(i64, &Value)>>,
    used_comefrom_items: &mut HashSet<i64>,
    doc_hashes: &mut BTreeSet<u64>,
) -> Vec<String> {
    let Some(rows) = comefrom_by_item.get(&item_id) else {
        return Vec::new();
    };
    used_comefrom_items.insert(item_id);
    let mut out = Vec::new();
    for &(_, row) in rows {
        if let Some(desc) = resolve_first_text(ctx, row, &["Desc", "ComefromDesc"], doc_hashes)
            && !out.contains(&desc)
        {
            out.push(desc);
        }
        for text in ctx.extract_all_value_texts_pure(row, doc_hashes) {
            if !out.contains(&text) {
                out.push(text);
            }
        }
    }
    out
}

fn extract_item_main_type(row: &Value) -> i64 {
    let Some(val) = row.field("ItemMainType") else {
        return 0;
    };
    if let Some(n) = val.as_i64() {
        return n;
    }
    if let Some(s) = val.as_str() {
        return match s {
            "Virtual" => 1,
            "Usable" => 5,
            "Material" => 6,
            "Mission" => 7,
            "Display" => 8,
            "Pet" => 9,
            _ => 0,
        };
    }
    0
}

fn extract_rarity_stars(row: &Value) -> Option<i64> {
    let val = row.field("Rarity")?;
    if let Some(n) = val.as_i64() {
        (1..=5).contains(&n).then_some(n)
    } else if let Some(s) = val.as_str() {
        match s {
            "NotNormal" => Some(1),
            "Normal" => Some(2),
            "Rare" => Some(3),
            "VeryRare" => Some(4),
            "SuperRare" => Some(5),
            _ => None,
        }
    } else {
        None
    }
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
    fn item_table_ownership_and_type_parsing() {
        assert!(is_item_owned_table("ItemConfig"));
        assert!(is_item_owned_table("ItemConfigLD"));
        assert!(is_item_owned_table("ItemConfigDisk"));
        assert!(is_item_owned_table("BackGroundMusic"));
        assert!(is_item_owned_table("ItemComefrom"));
        assert!(is_item_owned_table("ItemComposeTag"));
        assert!(is_item_owned_table("PhoneTheme"));

        assert!(!is_item_owned_table("ItemConfigBook"));
        assert!(!is_item_owned_table("ItemConfigAvatar"));
        assert!(!is_item_owned_table("ItemConfigEquipment"));
        assert!(!is_item_owned_table("ItemConfigRelic"));

        let usable = Value::Obj(vec![
            ("ItemMainType".to_owned(), Value::Int(5)),
            ("Rarity".to_owned(), Value::Str("VeryRare".to_owned())),
        ]);
        assert_eq!(extract_item_main_type(&usable), 5);
        assert_eq!(extract_rarity_stars(&usable), Some(4));
        assert_eq!(item_type_dir(5), "consumables");
        assert_eq!(item_type_dir(6), "materials");
        assert_eq!(item_type_dir(7), "mission_items");
        assert_eq!(item_type_dir(9), "valuables");
    }
}
