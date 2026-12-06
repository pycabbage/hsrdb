//! Category 5: `messages/` — Phone message threads per contact (`messages/{contact_id}.txt`)
//! and per-event/contact event chats (`messages/event_chats/*.txt`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use hsr_designdata::Value;
use serde_json::json;

use crate::context::{LangContext, value_to_text_hash64};
use crate::error::ExtractError;
use crate::model::{Category, Document};

/// `ActivityPanel.PanelID` for The Chrysos Maze Grand Restaurant (`RestaurantMessageConfig`).
const PANEL_RESTAURANT: i64 = 50_042;
/// `ActivityPanel.PanelID` for Cosmic Data Roaming (`IdleLiveMessage`).
const PANEL_IDLE_LIVE: i64 = 50_080;
/// `ActivityPanel.PanelID` for Snack Dash (`CakeRaceMessage`).
const PANEL_CAKE_RACE: i64 = 50_068;
/// `ActivityPanel.PanelID` for Star Rail WORLD (`PlanetFesAssistantMessage`).
const PANEL_PLANET_FES: i64 = 50_028;

/// Extracts all structured documents for `messages/`.
///
/// Outputs:
/// - `messages/{contact_id}.txt` (only for contacts with actual chat messages)
/// - `messages/event_chats/{event_or_thread}.txt` (split per event / Idle Live contact thread)
#[allow(clippy::too_many_lines)]
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    claim_message_tables(ctx);

    let repo = ctx.repo();

    // Index MessageContactsConfig (+LD)
    let mut contacts_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows_with_ld("MessageContactsConfig") {
        if let Some(id) = row.field("ID").and_then(Value::as_u64) {
            contacts_by_id.insert(id, row);
        }
    }

    // Index MessageContactsType & MessageContactsCamp
    let mut types_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows("MessageContactsType") {
        if let Some(id) = row.field("ContactsType").and_then(Value::as_u64) {
            types_by_id.insert(id, row);
        }
    }
    let mut camps_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows("MessageContactsCamp") {
        if let Some(id) = row.field("ContactsCamp").and_then(Value::as_u64) {
            camps_by_id.insert(id, row);
        }
    }

    // Index MessageGroupConfig (+LD) by MessageContactsID
    let mut groups_by_contact: BTreeMap<u64, Vec<&Value>> = BTreeMap::new();
    for row in repo.rows_with_ld("MessageGroupConfig") {
        if let Some(cid) = row.field("MessageContactsID").and_then(Value::as_u64) {
            groups_by_contact.entry(cid).or_default().push(row);
        }
    }
    for groups in groups_by_contact.values_mut() {
        groups.sort_by_key(|g| g.field("ID").and_then(Value::as_u64).unwrap_or(0));
    }

    // Index MessageSectionConfig (+LD) by ID
    let mut sections_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows_with_ld("MessageSectionConfig") {
        if let Some(id) = row.field("ID").and_then(Value::as_u64) {
            sections_by_id.insert(id, row);
        }
    }

    // Index MessageItemConfig (+LD) by ID, SectionID, and ContactsID
    let mut items_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    let mut items_by_section: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut items_by_contact: HashMap<u64, Vec<u64>> = HashMap::new();
    for row in repo.rows_with_ld("MessageItemConfig") {
        let Some(id) = row.field("ID").and_then(Value::as_u64) else {
            continue;
        };
        items_by_id.insert(id, row);
        if let Some(sid) = row.field("SectionID").and_then(Value::as_u64)
            && sid != 0
        {
            items_by_section.entry(sid).or_default().push(id);
        }
        if let Some(cid) = row.field("ContactsID").and_then(Value::as_u64)
            && cid != 0
        {
            items_by_contact.entry(cid).or_default().push(id);
        }
    }
    for ids in items_by_section.values_mut() {
        ids.sort_unstable();
        ids.dedup();
    }
    for ids in items_by_contact.values_mut() {
        ids.sort_unstable();
        ids.dedup();
    }

    // Index MessageItemTextOverride by ItemID
    let mut overrides_by_item: BTreeMap<u64, Vec<&Value>> = BTreeMap::new();
    for row in repo.rows("MessageItemTextOverride") {
        if let Some(iid) = row.field("ItemID").and_then(Value::as_u64) {
            overrides_by_item.entry(iid).or_default().push(row);
        }
    }

    // Index MessageItemLink by ID
    let mut links_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows("MessageItemLink") {
        if let Some(id) = row.field("ID").and_then(Value::as_u64) {
            links_by_id.insert(id, row);
        }
    }

    let lookup = MessageLookup {
        contacts_by_id: &contacts_by_id,
        items_by_id: &items_by_id,
        overrides_by_item: &overrides_by_item,
        links_by_id: &links_by_id,
    };

    let mut docs: Vec<Document> = Vec::with_capacity(contacts_by_id.len() + 16);
    let mut globally_emitted_items: HashSet<u64> = HashSet::with_capacity(items_by_id.len());
    let mut globally_emitted_overrides: HashSet<u64> = HashSet::new();
    let mut globally_emitted_links: HashSet<u64> = HashSet::new();
    let mut globally_emitted_types: HashSet<u64> = HashSet::new();
    let mut globally_emitted_camps: HashSet<u64> = HashSet::new();

    for (&cid, contact_row) in &contacts_by_id {
        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        for p in repo.baked_paths_with_ld("MessageContactsConfig") {
            source_files.insert(p.to_owned());
        }

        // Official localized contact name (or "" if none exists in TextMap)
        let contact_name = ctx.resolve_title_field(contact_row, "Name", &mut doc_hashes);
        let signature = ctx
            .resolve_field(contact_row, "SignatureText", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();

        let ctype_id = contact_row.field("ContactsType").and_then(Value::as_u64);
        let ctype_name = ctype_id.and_then(|tid| {
            let row = types_by_id.get(&tid)?;
            ctx.resolve_field(row, "Name", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });

        let camp_id = contact_row.field("ContactsCamp").and_then(Value::as_u64);
        let camp_name = camp_id.and_then(|camp| {
            let row = camps_by_id.get(&camp)?;
            ctx.resolve_field(row, "Name", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });

        let groups = groups_by_contact.get(&cid).map_or(&[][..], Vec::as_slice);
        let mut section_count = 0usize;
        let mut msg_cnt = 0usize;
        let mut has_choices = false;
        let mut used_override = false;
        let mut used_link = false;

        let mut thread_blocks: Vec<String> = Vec::new();
        let mut local_emitted_items: HashSet<u64> = HashSet::new();
        let mut local_emitted_overrides: HashSet<u64> = HashSet::new();
        let mut local_emitted_links: HashSet<u64> = HashSet::new();

        for grp in groups {
            let sec_ids: Vec<u64> = grp
                .field("MessageSectionIDList")
                .and_then(Value::as_list)
                .map(|list| list.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default();

            for sec_id in sec_ids {
                let Some(&sec) = sections_by_id.get(&sec_id) else {
                    continue;
                };
                section_count += 1;
                let mut sec_lines: Vec<String> = Vec::new();
                let mut visited: HashSet<u64> = HashSet::new();
                let start_ids: Vec<u64> = sec
                    .field("StartMessageItemIDList")
                    .and_then(Value::as_list)
                    .map(|list| list.iter().filter_map(Value::as_u64).collect())
                    .unwrap_or_default();

                let mut walker_state = ThreadWalkState {
                    lines: &mut sec_lines,
                    doc_hashes: &mut doc_hashes,
                    emitted_items: &mut local_emitted_items,
                    emitted_overrides: &mut local_emitted_overrides,
                    emitted_links: &mut local_emitted_links,
                    msg_cnt: &mut msg_cnt,
                    has_choices: &mut has_choices,
                    used_override: &mut used_override,
                    used_link: &mut used_link,
                };

                for start_id in start_ids {
                    walk_message_item(
                        ctx,
                        &lookup,
                        start_id,
                        &contact_name,
                        &mut visited,
                        &mut walker_state,
                    );
                }

                // Emit any remaining items belonging to this section not reachable from StartMessageItemIDList
                if let Some(sec_items) = items_by_section.get(&sec_id) {
                    for &iid in sec_items {
                        if !visited.contains(&iid) {
                            walk_message_item(
                                ctx,
                                &lookup,
                                iid,
                                &contact_name,
                                &mut visited,
                                &mut walker_state,
                            );
                        }
                    }
                }

                if !sec_lines.is_empty() {
                    thread_blocks.push(sec_lines.join("\n"));
                }
            }
        }

        // Emit any items directly keyed to this contact that were not reached via MessageGroupConfig
        if let Some(extra_items) = items_by_contact.get(&cid) {
            let unvisited: Vec<u64> = extra_items
                .iter()
                .copied()
                .filter(|id| {
                    !globally_emitted_items.contains(id) && !local_emitted_items.contains(id)
                })
                .collect();
            if !unvisited.is_empty() {
                let mut extra_lines: Vec<String> = Vec::new();
                let mut visited: HashSet<u64> = HashSet::new();
                let mut walker_state = ThreadWalkState {
                    lines: &mut extra_lines,
                    doc_hashes: &mut doc_hashes,
                    emitted_items: &mut local_emitted_items,
                    emitted_overrides: &mut local_emitted_overrides,
                    emitted_links: &mut local_emitted_links,
                    msg_cnt: &mut msg_cnt,
                    has_choices: &mut has_choices,
                    used_override: &mut used_override,
                    used_link: &mut used_link,
                };
                for iid in unvisited {
                    if !globally_emitted_items.contains(&iid)
                        && !walker_state.emitted_items.contains(&iid)
                    {
                        walk_message_item(
                            ctx,
                            &lookup,
                            iid,
                            &contact_name,
                            &mut visited,
                            &mut walker_state,
                        );
                    }
                }
                if !extra_lines.is_empty() {
                    for p in repo.baked_paths_with_ld("MessageItemConfig") {
                        source_files.insert(p.to_owned());
                    }
                    thread_blocks.push(extra_lines.join("\n"));
                }
            }
        }

        // Drop contacts with 0 actual message chats (eliminating all 62 hollow stubs!)
        if msg_cnt == 0 || thread_blocks.is_empty() {
            continue;
        }

        let body = thread_blocks.join("\n\n");
        if body.trim().is_empty() {
            continue;
        }

        // Commit emitted sets and source files only for non-empty emitted contacts
        globally_emitted_items.extend(local_emitted_items);
        globally_emitted_overrides.extend(local_emitted_overrides);
        globally_emitted_links.extend(local_emitted_links);
        if let Some(tid) = ctype_id
            && ctype_name.is_some()
        {
            globally_emitted_types.insert(tid);
            if let Some(p) = repo.baked_path("MessageContactsType") {
                source_files.insert(p.to_owned());
            }
        }
        if let Some(camp) = camp_id
            && camp_name.is_some()
        {
            globally_emitted_camps.insert(camp);
            if let Some(p) = repo.baked_path("MessageContactsCamp") {
                source_files.insert(p.to_owned());
            }
        }
        if !groups.is_empty() {
            for p in repo.baked_paths_with_ld("MessageGroupConfig") {
                source_files.insert(p.to_owned());
            }
            for p in repo.baked_paths_with_ld("MessageSectionConfig") {
                source_files.insert(p.to_owned());
            }
            for p in repo.baked_paths_with_ld("MessageItemConfig") {
                source_files.insert(p.to_owned());
            }
        }
        if used_override && let Some(p) = repo.baked_path("MessageItemTextOverride") {
            source_files.insert(p.to_owned());
        }
        if used_link && let Some(p) = repo.baked_path("MessageItemLink") {
            source_files.insert(p.to_owned());
        }

        let doc = Document::new(
            format!("messages/{cid}"),
            Category::Messages,
            "contacts",
            contact_name.clone(),
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "contact_id": cid }))
        .with_details(json!({
            "contact_id": cid,
            "contact_name": contact_name,
            "contact_type": ctype_id,
            "contact_type_name": ctype_name,
            "camp_id": camp_id,
            "camp_name": camp_name,
            "signature": signature,
            "group_count": groups.len(),
            "section_count": section_count,
            "message_count": msg_cnt,
            "has_choices": has_choices,
        }));

        docs.push(doc);
    }

    // Build cleanly separated event chat documents per event / Idle Live contact thread
    docs.extend(build_event_chat_docs(
        ctx,
        &lookup,
        &types_by_id,
        &camps_by_id,
        &globally_emitted_items,
        &globally_emitted_overrides,
        &globally_emitted_links,
        &globally_emitted_types,
        &globally_emitted_camps,
    ));

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

fn claim_message_tables(ctx: &LangContext<'_>) {
    ctx.claim_table_with_ld("MessageContactsConfig");
    ctx.claim_table("MessageContactsType");
    ctx.claim_table("MessageContactsCamp");
    ctx.claim_table("MessageContactsCondition");
    ctx.claim_table_with_ld("MessageGroupConfig");
    ctx.claim_table_with_ld("MessageSectionConfig");
    ctx.claim_table_with_ld("MessageItemConfig");
    ctx.claim_table("MessageItemTextOverride");
    ctx.claim_table("MessageItemImage");
    ctx.claim_table("MessageItemRaidEntrance");
    ctx.claim_table("MessageItemLink");
    ctx.claim_table("MessageItemVideo");
    ctx.claim_table("MessageStateIcon");
    ctx.claim_table("MessageSpecialChange");
    ctx.claim_table("RestaurantMessageConfig");
    ctx.claim_table("IdleLiveMessage");
    ctx.claim_table("IdleLiveMessageContent");
    ctx.claim_table("IdleLiveQuestionMessage");
    ctx.claim_table("CakeRaceMessage");
    ctx.claim_table("PlanetFesAssistantMessage");
}

struct MessageLookup<'a> {
    contacts_by_id: &'a BTreeMap<u64, &'a Value>,
    items_by_id: &'a BTreeMap<u64, &'a Value>,
    overrides_by_item: &'a BTreeMap<u64, Vec<&'a Value>>,
    links_by_id: &'a BTreeMap<u64, &'a Value>,
}

struct ThreadWalkState<'a> {
    lines: &'a mut Vec<String>,
    doc_hashes: &'a mut BTreeSet<u64>,
    emitted_items: &'a mut HashSet<u64>,
    emitted_overrides: &'a mut HashSet<u64>,
    emitted_links: &'a mut HashSet<u64>,
    msg_cnt: &'a mut usize,
    has_choices: &'a mut bool,
    used_override: &'a mut bool,
    used_link: &'a mut bool,
}

#[allow(clippy::too_many_lines)]
fn walk_message_item(
    ctx: &LangContext<'_>,
    lookup: &MessageLookup<'_>,
    item_id: u64,
    thread_contact_name: &str,
    visited: &mut HashSet<u64>,
    state: &mut ThreadWalkState<'_>,
) {
    if !visited.insert(item_id) {
        return;
    }
    let Some(&item) = lookup.items_by_id.get(&item_id) else {
        return;
    };
    state.emitted_items.insert(item_id);

    let sender = item.field("Sender").and_then(Value::as_i64).unwrap_or(1);
    let item_type = item.field("ItemType").and_then(Value::as_i64).unwrap_or(1);
    let speaker = resolve_item_speaker(ctx, lookup, item, thread_contact_name, state.doc_hashes);
    let player_lbl = player_label(ctx);

    let opt = ctx
        .resolve_field(item, "OptionText", state.doc_hashes)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let txt = ctx
        .resolve_field(item, "MainText", state.doc_hashes)
        .unwrap_or_default()
        .trim()
        .to_owned();

    match sender {
        2 => {
            *state.has_choices = true;
            if !opt.is_empty() {
                state.lines.push(format!("- {opt}"));
                *state.msg_cnt += 1;
            }
            if !txt.is_empty() && txt != opt {
                state.lines.push(format!("{player_lbl}: {txt}"));
                if opt.is_empty() {
                    *state.msg_cnt += 1;
                }
            }
        }
        3 => {
            if !txt.is_empty() {
                state.lines.push(format!("{player_lbl}: {txt}"));
                *state.msg_cnt += 1;
            }
        }
        4 => {
            if !txt.is_empty() {
                state.lines.push(txt.clone());
                *state.msg_cnt += 1;
            }
        }
        _ => {
            if !txt.is_empty() {
                if speaker.is_empty() {
                    state.lines.push(txt.clone());
                } else {
                    state.lines.push(format!("{speaker}: {txt}"));
                }
                *state.msg_cnt += 1;
            }
        }
    }

    // Link attachment (`ItemType == 6` matching `MessageItemLink`)
    if item_type == 6
        && let Some(content_id) = item.field("ItemContentID").and_then(Value::as_u64)
        && let Some(&link_row) = lookup.links_by_id.get(&content_id)
    {
        state.emitted_links.insert(content_id);
        *state.used_link = true;
        if let Some(link_title) = ctx
            .resolve_field(link_row, "Title", state.doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            state.lines.push(link_title);
        }
    }

    // Alternate override text (`MessageItemTextOverride`)
    if let Some(overrides) = lookup.overrides_by_item.get(&item_id) {
        state.emitted_overrides.insert(item_id);
        *state.used_override = true;
        for ov in overrides {
            if let Some(ov_txt) = ctx
                .resolve_field(ov, "MainText", state.doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                && ov_txt != txt
            {
                state.lines.push(ov_txt);
            }
        }
    }

    let nxts: Vec<u64> = item
        .field("NextItemIDList")
        .and_then(Value::as_list)
        .map(|list| list.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();

    // Group sibling choice branches together (`Sender == 2`), then continue after merge
    if nxts.len() > 1
        && nxts.iter().all(|n| {
            lookup
                .items_by_id
                .get(n)
                .and_then(|r| r.field("Sender"))
                .and_then(Value::as_i64)
                == Some(2)
        })
    {
        *state.has_choices = true;
        let mut post_nxts: Vec<u64> = Vec::new();
        for &nid in &nxts {
            if !visited.insert(nid) {
                continue;
            }
            let Some(&nit) = lookup.items_by_id.get(&nid) else {
                continue;
            };
            state.emitted_items.insert(nid);

            let nopt_raw = ctx
                .resolve_field(nit, "OptionText", state.doc_hashes)
                .unwrap_or_default()
                .trim()
                .to_owned();
            let ntxt = ctx
                .resolve_field(nit, "MainText", state.doc_hashes)
                .unwrap_or_default()
                .trim()
                .to_owned();
            let display_opt = if nopt_raw.is_empty() {
                ntxt.clone()
            } else {
                nopt_raw
            };
            if !display_opt.is_empty() {
                state.lines.push(format!("- {display_opt}"));
                *state.msg_cnt += 1;
            }
            if !ntxt.is_empty() && ntxt != display_opt {
                state.lines.push(format!("{player_lbl}: {ntxt}"));
            }
            if let Some(overrides) = lookup.overrides_by_item.get(&nid) {
                state.emitted_overrides.insert(nid);
                *state.used_override = true;
                for ov in overrides {
                    if let Some(ov_txt) = ctx
                        .resolve_field(ov, "MainText", state.doc_hashes)
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        && ov_txt != ntxt
                    {
                        state.lines.push(ov_txt);
                    }
                }
            }
            if let Some(list) = nit.field("NextItemIDList").and_then(Value::as_list) {
                for pn in list.iter().filter_map(Value::as_u64) {
                    if !post_nxts.contains(&pn) {
                        post_nxts.push(pn);
                    }
                }
            }
        }
        for pn in post_nxts {
            walk_message_item(ctx, lookup, pn, thread_contact_name, visited, state);
        }
    } else {
        for n in nxts {
            walk_message_item(ctx, lookup, n, thread_contact_name, visited, state);
        }
    }
}

fn resolve_item_speaker(
    ctx: &LangContext<'_>,
    lookup: &MessageLookup<'_>,
    item: &Value,
    fallback: &str,
    doc_hashes: &mut BTreeSet<u64>,
) -> String {
    if let Some(item_cid) = item.field("ContactsID").and_then(Value::as_u64)
        && item_cid != 0
        && let Some(&c_row) = lookup.contacts_by_id.get(&item_cid)
        && let Some(name) = ctx
            .resolve_field(c_row, "Name", doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    {
        return name;
    }
    fallback.to_owned()
}

/// Indexes a simple `(id -> TextId hash64)` lookup table (e.g. `IdleLiveSender` or
/// `RestaurantContactsConfig`) read-only without claiming ownership of the table.
fn index_name_table(
    ctx: &LangContext<'_>,
    table_stem: &str,
    id_fields: &[&str],
    name_fields: &[&str],
) -> HashMap<u64, u64> {
    let mut map = HashMap::new();
    for row in ctx.repo().rows_with_ld(table_stem) {
        let id = id_fields
            .iter()
            .find_map(|f| row.field(f).and_then(Value::as_u64))
            .or_else(|| {
                row.as_obj().and_then(|fields| {
                    fields.iter().find_map(|(k, v)| {
                        (k.ends_with("ID") || k == "ID")
                            .then(|| v.as_u64())
                            .flatten()
                    })
                })
            });
        let Some(id) = id else {
            continue;
        };
        let hash = name_fields
            .iter()
            .find_map(|f| {
                row.field(f)
                    .and_then(value_to_text_hash64)
                    .filter(|&h| ctx.textmap().get(h).is_some())
            })
            .or_else(|| {
                row.as_obj().and_then(|fields| {
                    fields.iter().find_map(|(_, v)| {
                        value_to_text_hash64(v).filter(|&h| ctx.textmap().get(h).is_some())
                    })
                })
            });
        if let Some(h64) = hash {
            map.insert(id, h64);
        }
    }
    map
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn build_event_chat_docs(
    ctx: &LangContext<'_>,
    lookup: &MessageLookup<'_>,
    types_by_id: &BTreeMap<u64, &Value>,
    camps_by_id: &BTreeMap<u64, &Value>,
    emitted_items: &HashSet<u64>,
    emitted_overrides: &HashSet<u64>,
    emitted_links: &HashSet<u64>,
    emitted_types: &HashSet<u64>,
    emitted_camps: &HashSet<u64>,
) -> Vec<Document> {
    let mut docs: Vec<Document> = Vec::new();

    if let Some(doc) = build_restaurant_chat_doc(ctx, lookup) {
        docs.push(doc);
    }
    docs.extend(build_idle_live_chat_docs(ctx));
    if let Some(doc) = build_cake_race_chat_doc(ctx) {
        docs.push(doc);
    }
    if let Some(doc) = build_planet_fes_chat_doc(ctx) {
        docs.push(doc);
    }
    if let Some(doc) = build_unattached_message_doc(
        ctx,
        lookup,
        types_by_id,
        camps_by_id,
        emitted_items,
        emitted_overrides,
        emitted_links,
        emitted_types,
        emitted_camps,
    ) {
        docs.push(doc);
    }

    docs
}

fn build_restaurant_chat_doc(
    ctx: &LangContext<'_>,
    lookup: &MessageLookup<'_>,
) -> Option<Document> {
    let repo = ctx.repo();
    let mut rest_rows: Vec<&Value> = repo.rows("RestaurantMessageConfig").iter().collect();
    if rest_rows.is_empty() {
        return None;
    }
    rest_rows.sort_by_key(|r| r.field("ID").and_then(Value::as_u64).unwrap_or(0));

    let rest_contacts = index_name_table(
        ctx,
        "RestaurantContactsConfig",
        &["ID", "ContactsID", "ContactID"],
        &["Name", "ContactName"],
    );

    let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
    let mut source_files: BTreeSet<String> = BTreeSet::new();
    if let Some(p) = repo.baked_path("RestaurantMessageConfig") {
        source_files.insert(p.to_owned());
    }
    let title = ctx
        .lookup_activity_title(PANEL_RESTAURANT, &mut doc_hashes)
        .unwrap_or_default();

    let player_lbl = player_label(ctx);
    let mut blocks: Vec<Vec<String>> = Vec::new();
    let mut current_group: Option<u64> = None;
    let mut message_count = 0usize;

    for row in rest_rows {
        let id = row.field("ID").and_then(Value::as_u64).unwrap_or(0);
        let sender = row.field("Sender").and_then(Value::as_i64).unwrap_or(0);
        let txt = ctx
            .resolve_field(row, "MainText", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if txt.is_empty() {
            continue;
        }

        let group_id = id / 100;
        if current_group != Some(group_id) {
            blocks.push(Vec::new());
            current_group = Some(group_id);
        }

        let speaker_id = ["ContactsID", "ContactID", "SenderID"]
            .into_iter()
            .find_map(|f| row.field(f).and_then(Value::as_u64))
            .filter(|&cid| cid != 0);

        let speaker_name = speaker_id.and_then(|cid| {
            rest_contacts
                .get(&cid)
                .and_then(|&h| ctx.resolve_hash(h, &mut doc_hashes))
                .or_else(|| {
                    lookup
                        .contacts_by_id
                        .get(&cid)
                        .and_then(|&r| ctx.resolve_field(r, "Name", &mut doc_hashes))
                })
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });

        let line = if sender == 2 {
            format!("{player_lbl}: {txt}")
        } else if let Some(sp) = speaker_name {
            format!("{sp}: {txt}")
        } else {
            txt
        };
        if let Some(block) = blocks.last_mut() {
            block.push(line);
        }
        message_count += 1;
    }

    let rendered_blocks: Vec<String> = blocks
        .into_iter()
        .filter(|b| !b.is_empty())
        .map(|b| b.join("\n"))
        .collect();
    if rendered_blocks.is_empty() {
        return None;
    }

    let group_count = rendered_blocks.len();
    let body = rendered_blocks.join("\n\n");

    Some(
        Document::new(
            "messages/event_chats/restaurant",
            Category::Messages,
            "event_chats",
            title.clone(),
            body,
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "event_chat": "restaurant" }))
        .with_details(json!({
            "contact_id": null,
            "contact_name": title,
            "group_count": group_count,
            "message_count": message_count,
        })),
    )
}

#[allow(clippy::too_many_lines)]
fn build_idle_live_chat_docs(ctx: &LangContext<'_>) -> Vec<Document> {
    let repo = ctx.repo();
    let mut idle_by_id: BTreeMap<u64, &Value> = BTreeMap::new();
    for row in repo.rows("IdleLiveMessageContent") {
        if let Some(id) = row.field("ContentID").and_then(Value::as_u64) {
            idle_by_id.insert(id, row);
        }
    }
    if idle_by_id.is_empty() {
        return Vec::new();
    }

    let idle_senders = index_name_table(
        ctx,
        "IdleLiveSender",
        &["SenderID", "ID"],
        &["Name", "SenderName"],
    );

    let mut idle_msgs: Vec<&Value> = repo.rows("IdleLiveMessage").iter().collect();
    idle_msgs.sort_by_key(|r| r.field("MessageID").and_then(Value::as_u64).unwrap_or(0));

    let mut visited_idle: HashSet<u64> = HashSet::new();
    let mut docs: Vec<Document> = Vec::new();

    for msg in idle_msgs {
        let mid = msg.field("MessageID").and_then(Value::as_u64).unwrap_or(0);
        let Some(start) = msg.field("StartContentID").and_then(Value::as_u64) else {
            continue;
        };

        let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        if let Some(p) = repo.baked_path("IdleLiveMessage") {
            source_files.insert(p.to_owned());
        }
        if let Some(p) = repo.baked_path("IdleLiveMessageContent") {
            source_files.insert(p.to_owned());
        }

        let mut thread_lines: Vec<String> = Vec::new();
        let mut message_count = 0usize;
        let mut primary_sender: Option<String> = None;

        walk_idle_live(
            ctx,
            &idle_by_id,
            &idle_senders,
            start,
            &mut visited_idle,
            &mut doc_hashes,
            &mut thread_lines,
            &mut message_count,
            &mut primary_sender,
        );

        if thread_lines.is_empty() {
            continue;
        }

        let event_title = ctx
            .lookup_activity_title(PANEL_IDLE_LIVE, &mut doc_hashes)
            .unwrap_or_default();
        let title = primary_sender
            .clone()
            .unwrap_or_else(|| event_title.clone());
        let body = thread_lines.join("\n");

        docs.push(
            Document::new(
                format!("messages/event_chats/idle_live_{mid}"),
                Category::Messages,
                "event_chats",
                title.clone(),
                body,
            )
            .with_source_files(source_files)
            .with_referenced_hash64(doc_hashes)
            .with_primary_ids(json!({ "event_chat": "idle_live", "message_id": mid }))
            .with_details(json!({
                "contact_id": null,
                "contact_name": title,
                "event_title": event_title,
                "group_count": 1,
                "message_count": message_count,
            })),
        );
    }

    // Any remaining unvisited IdleLiveMessageContent rows
    let mut orphan_hashes: BTreeSet<u64> = BTreeSet::new();
    let mut orphan_lines: Vec<String> = Vec::new();
    let mut orphan_count = 0usize;
    let mut orphan_sender: Option<String> = None;
    for &cid in idle_by_id.keys() {
        if !visited_idle.contains(&cid) {
            walk_idle_live(
                ctx,
                &idle_by_id,
                &idle_senders,
                cid,
                &mut visited_idle,
                &mut orphan_hashes,
                &mut orphan_lines,
                &mut orphan_count,
                &mut orphan_sender,
            );
        }
    }
    if !orphan_lines.is_empty() {
        let mut source_files: BTreeSet<String> = BTreeSet::new();
        if let Some(p) = repo.baked_path("IdleLiveMessageContent") {
            source_files.insert(p.to_owned());
        }
        let title = ctx
            .lookup_activity_title(PANEL_IDLE_LIVE, &mut orphan_hashes)
            .unwrap_or_default();
        docs.push(
            Document::new(
                "messages/event_chats/idle_live_other",
                Category::Messages,
                "event_chats",
                title.clone(),
                orphan_lines.join("\n"),
            )
            .with_source_files(source_files)
            .with_referenced_hash64(orphan_hashes)
            .with_primary_ids(json!({ "event_chat": "idle_live_other" }))
            .with_details(json!({
                "contact_id": null,
                "contact_name": title,
                "group_count": 1,
                "message_count": orphan_count,
            })),
        );
    }

    docs
}

fn build_cake_race_chat_doc(ctx: &LangContext<'_>) -> Option<Document> {
    let repo = ctx.repo();
    let mut cake_rows: Vec<&Value> = repo.rows("CakeRaceMessage").iter().collect();
    if cake_rows.is_empty() {
        return None;
    }
    cake_rows.sort_by_key(|r| r.field("MessageID").and_then(Value::as_u64).unwrap_or(0));

    let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
    let mut source_files: BTreeSet<String> = BTreeSet::new();
    if let Some(p) = repo.baked_path("CakeRaceMessage") {
        source_files.insert(p.to_owned());
    }
    let title = ctx
        .lookup_activity_title(PANEL_CAKE_RACE, &mut doc_hashes)
        .unwrap_or_default();

    let mut lines: Vec<String> = Vec::new();
    for row in cake_rows {
        let txt = ctx
            .resolve_field(row, "MessageText", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !txt.is_empty() {
            lines.push(txt);
        }
    }
    if lines.is_empty() {
        return None;
    }

    let message_count = lines.len();
    Some(
        Document::new(
            "messages/event_chats/cake_race",
            Category::Messages,
            "event_chats",
            title.clone(),
            lines.join("\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "event_chat": "cake_race" }))
        .with_details(json!({
            "contact_id": null,
            "contact_name": title,
            "group_count": 1,
            "message_count": message_count,
        })),
    )
}

fn build_planet_fes_chat_doc(ctx: &LangContext<'_>) -> Option<Document> {
    let repo = ctx.repo();
    let mut pf_rows: Vec<&Value> = repo.rows("PlanetFesAssistantMessage").iter().collect();
    if pf_rows.is_empty() {
        return None;
    }
    pf_rows.sort_by_key(|r| r.field("ID").and_then(Value::as_u64).unwrap_or(0));

    let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
    let mut source_files: BTreeSet<String> = BTreeSet::new();
    if let Some(p) = repo.baked_path("PlanetFesAssistantMessage") {
        source_files.insert(p.to_owned());
    }
    let title = ctx
        .lookup_activity_title(PANEL_PLANET_FES, &mut doc_hashes)
        .unwrap_or_default();

    let mut seen: HashSet<String> = HashSet::new();
    let mut lines: Vec<String> = Vec::new();
    for row in pf_rows {
        let txt = ctx
            .resolve_field(row, "Description", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !txt.is_empty() && seen.insert(txt.clone()) {
            lines.push(txt);
        }
    }
    if lines.is_empty() {
        return None;
    }

    let message_count = lines.len();
    Some(
        Document::new(
            "messages/event_chats/planet_fes",
            Category::Messages,
            "event_chats",
            title.clone(),
            lines.join("\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "event_chat": "planet_fes" }))
        .with_details(json!({
            "contact_id": null,
            "contact_name": title,
            "group_count": 1,
            "message_count": message_count,
        })),
    )
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn build_unattached_message_doc(
    ctx: &LangContext<'_>,
    lookup: &MessageLookup<'_>,
    types_by_id: &BTreeMap<u64, &Value>,
    camps_by_id: &BTreeMap<u64, &Value>,
    emitted_items: &HashSet<u64>,
    emitted_overrides: &HashSet<u64>,
    emitted_links: &HashSet<u64>,
    emitted_types: &HashSet<u64>,
    emitted_camps: &HashSet<u64>,
) -> Option<Document> {
    let repo = ctx.repo();
    let mut doc_hashes: BTreeSet<u64> = BTreeSet::new();
    let mut source_files: BTreeSet<String> = BTreeSet::new();
    let mut lines: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut message_count = 0usize;

    for (&iid, &row) in lookup.items_by_id {
        if emitted_items.contains(&iid) {
            continue;
        }
        let opt = ctx
            .resolve_field(row, "OptionText", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let txt = ctx
            .resolve_field(row, "MainText", &mut doc_hashes)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !opt.is_empty() || !txt.is_empty() {
            for p in repo.baked_paths_with_ld("MessageItemConfig") {
                source_files.insert(p.to_owned());
            }
            let entry = if !opt.is_empty() && !txt.is_empty() && opt != txt {
                format!("{opt}\n{txt}")
            } else if txt.is_empty() {
                opt
            } else {
                txt
            };
            if seen.insert(entry.clone()) {
                lines.push(entry);
            }
            message_count += 1;
        }
    }
    for (&iid, rows) in lookup.overrides_by_item {
        if emitted_overrides.contains(&iid) {
            continue;
        }
        for row in rows {
            if let Some(txt) = ctx
                .resolve_field(row, "MainText", &mut doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                if let Some(p) = repo.baked_path("MessageItemTextOverride") {
                    source_files.insert(p.to_owned());
                }
                if seen.insert(txt.clone()) {
                    lines.push(txt);
                }
                message_count += 1;
            }
        }
    }
    for (&lid, &row) in lookup.links_by_id {
        if emitted_links.contains(&lid) {
            continue;
        }
        if let Some(txt) = ctx
            .resolve_field(row, "Title", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            if let Some(p) = repo.baked_path("MessageItemLink") {
                source_files.insert(p.to_owned());
            }
            if seen.insert(txt.clone()) {
                lines.push(txt);
            }
            message_count += 1;
        }
    }
    for (&tid, &row) in types_by_id {
        if emitted_types.contains(&tid) {
            continue;
        }
        if let Some(txt) = ctx
            .resolve_field(row, "Name", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            if let Some(p) = repo.baked_path("MessageContactsType") {
                source_files.insert(p.to_owned());
            }
            if seen.insert(txt.clone()) {
                lines.push(txt);
            }
        }
    }
    for (&cid, &row) in camps_by_id {
        if emitted_camps.contains(&cid) {
            continue;
        }
        if let Some(txt) = ctx
            .resolve_field(row, "Name", &mut doc_hashes)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            if let Some(p) = repo.baked_path("MessageContactsCamp") {
                source_files.insert(p.to_owned());
            }
            if seen.insert(txt.clone()) {
                lines.push(txt);
            }
        }
    }

    if lines.is_empty() || doc_hashes.is_empty() {
        return None;
    }

    Some(
        Document::new(
            "messages/event_chats/unattached",
            Category::Messages,
            "event_chats",
            "",
            lines.join("\n"),
        )
        .with_source_files(source_files)
        .with_referenced_hash64(doc_hashes)
        .with_primary_ids(json!({ "event_chat": "unattached" }))
        .with_details(json!({
            "contact_id": null,
            "contact_name": "",
            "group_count": 1,
            "message_count": message_count,
        })),
    )
}

#[allow(clippy::too_many_arguments)]
fn walk_idle_live(
    ctx: &LangContext<'_>,
    by_id: &BTreeMap<u64, &Value>,
    idle_senders: &HashMap<u64, u64>,
    cid: u64,
    visited: &mut HashSet<u64>,
    doc_hashes: &mut BTreeSet<u64>,
    lines: &mut Vec<String>,
    total_messages: &mut usize,
    primary_sender: &mut Option<String>,
) {
    if !visited.insert(cid) {
        return;
    }
    let Some(&row) = by_id.get(&cid) else {
        return;
    };
    let sender_id = row.field("SenderID").and_then(Value::as_u64).unwrap_or(0);
    let content_type = row
        .field("ContentType")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    let txt = ctx
        .resolve_field(row, "MainText", doc_hashes)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !txt.is_empty() {
        let player_lbl = player_label(ctx);
        if content_type == 3 {
            lines.push(format!("- {txt}"));
        } else if sender_id == 1 {
            lines.push(format!("{player_lbl}: {txt}"));
        } else if sender_id == 2 {
            lines.push(txt);
        } else if sender_id != 0
            && let Some(&name_h64) = idle_senders.get(&sender_id)
            && let Some(sender_name) = ctx
                .resolve_hash(name_h64, doc_hashes)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        {
            if primary_sender.is_none() {
                *primary_sender = Some(sender_name.clone());
            }
            lines.push(format!("{sender_name}: {txt}"));
        } else {
            lines.push(txt);
        }
        *total_messages += 1;
    }
    if let Some(nxts) = row.field("NextContentID").and_then(Value::as_list) {
        for nxt in nxts.iter().filter_map(Value::as_u64) {
            walk_idle_live(
                ctx,
                by_id,
                idle_senders,
                nxt,
                visited,
                doc_hashes,
                lines,
                total_messages,
                primary_sender,
            );
        }
    }
}

fn player_label<'a>(ctx: &'a LangContext<'_>) -> &'a str {
    ctx.render_options()
        .nickname
        .as_deref()
        .unwrap_or("{NICKNAME}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_panel_constants_are_distinct() {
        let panels = [
            PANEL_RESTAURANT,
            PANEL_IDLE_LIVE,
            PANEL_CAKE_RACE,
            PANEL_PLANET_FES,
        ];
        let unique: HashSet<i64> = panels.into_iter().collect();
        assert_eq!(unique.len(), 4);
        assert!(unique.iter().all(|&id| id > 0));
    }
}
