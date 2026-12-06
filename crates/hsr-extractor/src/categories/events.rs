//! Category 15: `events/` — Consolidated limited-time events & permanent minigames with
//! official localized `ActivityPanel` titles, per-article `LimaoNews` splitting, FK param
//! joins (`PixAir`, `EvoBdSCStageConfig`, `ChenLing*`), clean sharding for large events,
//! and `v4.8+` forward-compatible `events/extra/{slug}` auto-routing.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use hsr_designdata::Value;
use hsr_text::{ParamSpec, fixpoint_to_f64};
use serde_json::json;

use crate::context::{LangContext, extract_fixpoints_from_value, value_to_text_hash64};
use crate::error::ExtractError;
use crate::model::{Category, Document};

const EVENT_SHARD_SIZE: usize = 400;

/// Explicit event prefix-to-slug routing table (ordered longest/most-specific first).
const EXPLICIT_EVENT_PREFIXES: &[(&str, &str)] = &[
    ("ActivityGuessSilhouette", "guess_silhouette"),
    ("GuessSilhouette", "guess_silhouette"),
    ("ActivityHipplen", "hipplen"),
    ("Hipplen", "hipplen"),
    ("ActivityTelevision", "dreamjolt_tv"),
    ("Television", "dreamjolt_tv"),
    ("Dreamjolt", "dreamjolt_tv"),
    ("ActivitySummon", "summon_event"),
    ("SummonActivity", "summon_event"),
    ("SummonEvent", "summon_event"),
    ("ActivityParkour", "parkour"),
    ("Parkour", "parkour"),
    ("ActivityFeverTime", "fever_time"),
    ("FeverTime", "fever_time"),
    ("ActivityPhotoExhibition", "march_7th_photography"),
    ("ActivityPhoto", "march_7th_photography"),
    ("PhotoExhibition", "march_7th_photography"),
    ("TrackPhoto", "march_7th_photography"),
    ("Photo", "march_7th_photography"),
    ("ActivityStarFight", "star_fight"),
    ("StarFight", "star_fight"),
    ("FightActivity", "star_fight"),
    ("StrongChallenge", "star_fight"),
    ("ActivityRaidCollection", "raid_collection"),
    ("RaidCollection", "raid_collection"),
    ("ActivityMarble", "marble"),
    ("PetMarble", "marble"),
    ("Marble", "marble"),
    ("ActivityDice", "dice_event"),
    ("DiceCombat", "dice_event"),
    ("DiceEvent", "dice_event"),
    ("Dice", "dice_event"),
    ("ActivityElfRestaurant", "elf_restaurant"),
    ("ElfRestaurant", "elf_restaurant"),
    ("MemRestaurant", "elf_restaurant"),
    ("Restaurant", "elf_restaurant"),
    ("ActivityChimera", "chimera"),
    ("Chimera", "chimera"),
    ("ActivityClockPark", "clock_park"),
    ("ClockPark", "clock_park"),
    ("ActivityTrainParty", "train_party"),
    ("TrainParty", "train_party"),
    ("ActivityLimao", "limao_news"),
    ("LINews", "limao_news"),
    ("LimaoNews", "limao_news"),
    ("ActivityChenLing", "chenling"),
    ("ChenLing", "chenling"),
    ("ActivityIdleLive", "idle_live"),
    ("IdleLive", "idle_live"),
    ("ActivityMechCraft", "mechcraft"),
    ("MechCraft", "mechcraft"),
    ("ActivityBlindBox", "blindbox"),
    ("BlindBox", "blindbox"),
    ("ActivityComicDessert", "comic_dessert"),
    ("ComicDessert", "comic_dessert"),
    ("Dessert", "comic_dessert"),
    ("ActivityPixAir", "pix_air"),
    ("PixAir", "pix_air"),
    ("ActivityCakeRace", "cakerace"),
    ("CakeRace", "cakerace"),
    ("Cake", "cakerace"),
    ("ActivityTeamTowers", "teamtowers"),
    ("TeamTowers", "teamtowers"),
    ("ActivityPlanetFes", "planet_fes"),
    ("PlanetFes", "planet_fes"),
    ("ActivityEvolveBuild", "evolve_build"),
    ("ActivityEvoBd", "evolve_build"),
    ("EvolveBuild", "evolve_build"),
    ("Evolve", "evolve_build"),
    ("EvoBd", "evolve_build"),
    ("ActivityAetherDivide", "aether_divide"),
    ("AetherDivide", "aether_divide"),
    ("ActivityAlley", "aurum_alley"),
    ("Alley", "aurum_alley"),
    ("ActivityMuseum", "belobog_museum"),
    ("Museum", "belobog_museum"),
    ("ActivityBoxingClub", "boxing_club"),
    ("BoxingClub", "boxing_club"),
    ("ActivityDrinkMaker", "drink_maker"),
    ("DrinkMaker", "drink_maker"),
    ("ActivityHeliobus", "heliobus_ghost_hunting"),
    ("Heliobus", "heliobus_ghost_hunting"),
    ("ActivityFightFest", "luminary_wardance"),
    ("FightFest", "luminary_wardance"),
    ("Wardance", "luminary_wardance"),
    ("ActivityMonopoly", "monopoly"),
    ("Monopoly", "monopoly"),
    ("ActivityMatchThree", "origami_bird_clash"),
    ("MatchThree", "origami_bird_clash"),
    ("OrigamiBird", "origami_bird_clash"),
    ("ActivitySwordTraining", "saga_of_primaveral_blade"),
    ("SwordTraining", "saga_of_primaveral_blade"),
    ("ActivityHonorPunk", "silver_wolf_event"),
    ("ActivityPunkLord", "silver_wolf_event"),
    ("SilverWolf", "silver_wolf_event"),
    ("PunkLord", "silver_wolf_event"),
    ("ActivityMusicRhythm", "sound_hunt_ninjutsu"),
    ("MusicRhythm", "sound_hunt_ninjutsu"),
    ("SoundHunt", "sound_hunt_ninjutsu"),
    ("ActivitySpaceZoo", "space_zoo"),
    ("SpaceZoo", "space_zoo"),
    ("ActivityFantasticStory", "tales_of_the_fantastic"),
    ("FantasticStory", "tales_of_the_fantastic"),
    ("TravelBrochure", "dreamscape_pass"),
    ("Dreamscape", "dreamscape_pass"),
    ("FiveDim", "fivedim"),
    ("WolfBro", "activity_hub"),
    ("TreasureDungeon", "activity_hub"),
    ("ChessRogue", "activity_hub"),
    ("FarmElement", "activity_hub"),
    ("Search", "activity_hub"),
    ("TrashCan", "activity_hub"),
    ("Pet", "activity_hub"),
    ("HeartDial", "activity_hub"),
    ("Tarot", "activity_hub"),
];

/// Known v4.7 `Activity*` core hub prefixes grouped into `activity_hub`.
const ACTIVITY_HUB_PREFIXES: &[&str] = &[
    "ActivityBanner",
    "ActivityBonus",
    "ActivityCommon",
    "ActivityConfig",
    "ActivityConstant",
    "ActivityConstValue",
    "ActivityDouble",
    "ActivityExchange",
    "ActivityGift",
    "ActivityGuide",
    "ActivityInfo",
    "ActivityLogin",
    "ActivityMission",
    "ActivityModule",
    "ActivityPanel",
    "ActivityQuest",
    "ActivityReturn",
    "ActivityReward",
    "ActivityShop",
    "ActivitySign",
    "ActivityStage",
    "ActivitySummary",
    "ActivityTab",
    "ActivityTask",
    "ActivityTime",
    "ActivityTrial",
    "ActivityType",
    "ActivityUnlock",
];

/// Table prefixes reserved for Category 16 (`system_and_ui`) so `events` never hijacks them.
const SYSTEM_UI_RESERVED_PREFIXES: &[&str] = &[
    "Achievement",
    "Atlas",
    "BattleCollege",
    "BattlePass",
    "CityShop",
    "ConstValue",
    "DailyActive",
    "Emoji",
    "ErrorCode",
    "Expedition",
    "Filter",
    "Func",
    "Gacha",
    "Guide",
    "KeyMap",
    "Loading",
    "Mail",
    "MainMenu",
    "Menu",
    "NamelessHonor",
    "PomPom",
    "QuestData",
    "Recommend",
    "RetCode",
    "Setting",
    "Shop",
    "SysMail",
    "System",
    "TextJoin",
    "Tips",
    "Toast",
    "Tutorial",
    "UI",
    "Unlock",
];

struct EventJoinLookups<'a> {
    talk_sentences: HashMap<i64, &'a Value>,
    maze_buff_params: HashMap<i64, Vec<f64>>,
    chenling_skill_params: HashMap<i64, Vec<f64>>,
    chenling_effect_params: HashMap<i64, Vec<f64>>,
    chenling_enchant_skills: HashMap<i64, Vec<i64>>,
    chenling_building_effects: HashMap<i64, Vec<i64>>,
}

/// Extracts all structured documents for `events/`.
pub fn extract(ctx: &LangContext<'_>) -> Result<Vec<Document>, ExtractError> {
    let unclaimed_text: BTreeSet<String> = ctx.unclaimed_text_table_stems().into_iter().collect();

    let mut tables_by_slug: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for stem in &unclaimed_text {
        if ctx.is_table_claimed(stem) || is_reserved_for_system_ui(stem) {
            continue;
        }
        if let Some(slug) = route_event_table(stem) {
            ctx.claim_table(stem);
            tables_by_slug.entry(slug).or_default().push(stem.clone());
        }
    }

    let b1_by_slug = collect_b1_event_paths(ctx);
    let lookups = build_event_lookups(ctx);

    let mut all_slugs: BTreeSet<String> = BTreeSet::new();
    all_slugs.extend(tables_by_slug.keys().cloned());
    all_slugs.extend(b1_by_slug.keys().cloned());

    let mut docs = Vec::new();
    for slug in all_slugs {
        let excel_stems = tables_by_slug.get(&slug).map_or(&[][..], Vec::as_slice);
        let b1_paths = b1_by_slug.get(&slug).map_or(&[][..], Vec::as_slice);

        if slug == "limao_news" {
            docs.extend(extract_limao_news(ctx, excel_stems, b1_paths, &lookups));
        } else {
            docs.extend(build_event_docs(
                ctx,
                &slug,
                excel_stems,
                b1_paths,
                &lookups,
            ));
        }
    }

    docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(docs)
}

fn build_event_lookups<'a>(ctx: &'a LangContext<'a>) -> EventJoinLookups<'a> {
    let repo = ctx.repo();

    let mut talk_sentences = HashMap::new();
    for row in repo.rows("TalkSentenceConfig") {
        if let Some(id) = row.field("TalkSentenceID").and_then(Value::as_i64)
            && id != 0
        {
            talk_sentences.insert(id, row);
        }
    }

    // MazeBuff ID -> Lv.1 numeric params (for EvoBdSCStageConfig.TeamBonusMazeBuffID)
    let mut maze_buff_params = HashMap::new();
    for row in repo.rows("MazeBuff") {
        if let Some(id) = first_i64(row, &["ID", "BuffID", "MazeBuffID"]) {
            let params = ctx.find_sibling_numeric_params(row);
            if !params.is_empty() {
                maze_buff_params.entry(id).or_insert(params);
            }
        }
    }

    // ChenLingSkill ID -> SkillParamList
    let mut chenling_skill_params = HashMap::new();
    for row in repo.rows("ChenLingSkill") {
        if let Some(id) = first_i64(row, &["ID", "SkillID"]) {
            let params = ctx.extract_numeric_params(row, "SkillParamList");
            if !params.is_empty() {
                chenling_skill_params.insert(id, params);
            }
        }
    }

    // ChenLingEffect ID -> ParamList
    let mut chenling_effect_params = HashMap::new();
    for row in repo.rows("ChenLingEffect") {
        if let Some(id) = first_i64(row, &["ID", "EffectID"]) {
            let params = ctx.extract_numeric_params(row, "ParamList");
            if !params.is_empty() {
                chenling_effect_params.insert(id, params);
            }
        }
    }

    // ChenLingEnchantLevel: ID -> SkillID list (sorted by Level)
    let mut enchant_levels: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    for row in repo.rows("ChenLingEnchantLevel") {
        if let (Some(id), Some(sid)) = (
            first_i64(row, &["ID", "EnchantID"]),
            first_i64(row, &["SkillID"]),
        ) {
            let lv = first_i64(row, &["Level", "Lv"]).unwrap_or(1);
            enchant_levels.entry(id).or_default().push((lv, sid));
        }
    }
    let mut chenling_enchant_skills = HashMap::new();
    for (id, mut list) in enchant_levels {
        list.sort_by_key(|(lv, _)| *lv);
        chenling_enchant_skills.insert(id, list.into_iter().map(|(_, s)| s).collect());
    }

    // ChenLingBuildingLevel: BuildingID -> EffectID list (sorted by Level)
    let mut bldg_levels: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    for row in repo.rows("ChenLingBuildingLevel") {
        if let (Some(bid), Some(eid)) = (
            first_i64(row, &["BuildingID", "ID"]),
            first_i64(row, &["EffectID"]),
        ) {
            let lv = first_i64(row, &["Level", "Lv"]).unwrap_or(1);
            bldg_levels.entry(bid).or_default().push((lv, eid));
        }
    }
    let mut chenling_building_effects = HashMap::new();
    for (bid, mut list) in bldg_levels {
        list.sort_by_key(|(lv, _)| *lv);
        chenling_building_effects.insert(bid, list.into_iter().map(|(_, e)| e).collect());
    }

    EventJoinLookups {
        talk_sentences,
        maze_buff_params,
        chenling_skill_params,
        chenling_effect_params,
        chenling_enchant_skills,
        chenling_building_effects,
    }
}

fn resolve_official_event_title(
    ctx: &LangContext<'_>,
    slug: &str,
    doc_hashes: &mut BTreeSet<u64>,
    source_files: &mut BTreeSet<String>,
) -> String {
    let panel_ids: &[i64] = match slug {
        "hipplen" => &[50_063],
        "train_party" => &[50_024],
        "clock_park" => &[50_012],
        "elf_restaurant" => &[50_042],
        "chimera" => &[50_034, 50_074],
        "planet_fes" => &[50_028],
        "chenling" => &[50_092, 50_107],
        "idle_live" => &[50_080],
        "mechcraft" => &[50_132],
        "blindbox" => &[50_134],
        "comic_dessert" => &[50_142],
        "pix_air" => &[50_112],
        "parkour" => &[50_039],
        "cakerace" => &[50_068],
        "teamtowers" => &[50_114],
        "dice_event" => &[50_073, 50_101],
        "marble" => &[50_029],
        "aether_divide" => &[50_005],
        "aurum_alley" => &[50_003],
        "belobog_museum" => &[50_002],
        "heliobus_ghost_hunting" => &[50_006],
        "luminary_wardance" => &[50_018],
        "sound_hunt_ninjutsu" => &[50_022],
        "saga_of_primaveral_blade" => &[50_015],
        "drink_maker" => &[50_009, 50_057],
        "origami_bird_clash" => &[50_014, 50_041],
        "space_zoo" => &[30_008],
        "monopoly" => &[50_008],
        "dreamjolt_tv" => &[40_005, 40_006],
        "boxing_club" => &[50_000, 40_003],
        "evolve_build" => &[50_011, 50_035],
        "tales_of_the_fantastic" => &[40_002],
        "fever_time" => &[50_010],
        "march_7th_photography" => &[50_025],
        "guess_silhouette" => &[30_006],
        "summon_event" => &[50_020],
        "star_fight" => &[40_004],
        "silver_wolf_event" => &[50_001],
        _ => &[],
    };

    for &pid in panel_ids {
        if let Some(title) = ctx.lookup_activity_title(pid, doc_hashes) {
            if let Some(p) = ctx.repo().baked_path("ActivityPanel") {
                source_files.insert(p.to_owned());
            }
            return title;
        }
    }

    // Verified official TextMap titles for permanent systems without an ActivityPanel row
    let direct_hash: Option<u64> = match slug {
        "limao_news" => Some(786_299_617_621_744_926),
        "fivedim" => Some(4_836_844_974_289_728_445),
        "dreamscape_pass" => Some(120_784_801_511_222_314),
        _ => None,
    };
    if let Some(h64) = direct_hash
        && let Some(title) = ctx.resolve_hash(h64, doc_hashes)
        && !title.is_empty()
    {
        return title;
    }

    String::new()
}

fn is_reserved_for_system_ui(stem: &str) -> bool {
    if stem == "TeamTowersAchievement" {
        return true;
    }
    SYSTEM_UI_RESERVED_PREFIXES
        .iter()
        .any(|p| stem.starts_with(p))
}

fn route_event_table(stem: &str) -> Option<String> {
    if stem == "NormalMode" || stem == "SpecialMode" {
        return Some("activity_hub".to_owned());
    }

    for &(prefix, slug) in EXPLICIT_EVENT_PREFIXES {
        if stem.starts_with(prefix) {
            return Some(slug.to_owned());
        }
    }

    for &hub_prefix in ACTIVITY_HUB_PREFIXES {
        if stem.starts_with(hub_prefix) {
            return Some("activity_hub".to_owned());
        }
    }

    // Forward-compat v4.8+: unrecognized Activity* / Event* / *Fes* / *Game* -> `extra/{slug}`
    if stem.starts_with("Activity")
        || stem.starts_with("Event")
        || stem.starts_with("MiniGame")
        || stem.starts_with("LittleGame")
        || stem.contains("Fes")
        || stem.contains("Fest")
        || stem.contains("Game")
    {
        let extra = derive_extra_event_slug(stem);
        return Some(format!("extra/{extra}"));
    }

    None
}

fn derive_extra_event_slug(stem: &str) -> String {
    let trimmed = stem
        .strip_prefix("Activity")
        .or_else(|| stem.strip_prefix("Event"))
        .or_else(|| stem.strip_prefix("MiniGame"))
        .or_else(|| stem.strip_prefix("LittleGame"))
        .filter(|s| !s.is_empty())
        .unwrap_or(stem);

    let words = split_camel_words(trimmed);
    let take_n = words.len().min(2);
    let mut slug = String::new();
    for (idx, word) in words.iter().take(take_n).enumerate() {
        let lower = word.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "config" | "data" | "info" | "table" | "const" | "common" | "ld"
        ) && !slug.is_empty()
        {
            break;
        }
        if idx > 0 && !slug.is_empty() {
            slug.push('_');
        }
        slug.push_str(&lower);
    }

    let sanitized = sanitize_slug(&slug);
    if sanitized.is_empty() {
        "misc".to_owned()
    } else {
        sanitized
    }
}

fn collect_b1_event_paths(ctx: &LangContext<'_>) -> BTreeMap<String, Vec<String>> {
    let mut by_slug: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for path in ctx
        .repo()
        .iter_paths_with_prefix("Config/Level/TrainParty/")
    {
        by_slug
            .entry("train_party".to_owned())
            .or_default()
            .push(path.to_owned());
    }
    for path in ctx
        .repo()
        .iter_paths_with_prefix("Config/ConfigActivityClockPark/")
    {
        by_slug
            .entry("clock_park".to_owned())
            .or_default()
            .push(path.to_owned());
    }
    for path in ctx
        .repo()
        .iter_paths_with_prefix("Config/Gameplays/Hipplen/Incident/")
    {
        by_slug
            .entry("hipplen".to_owned())
            .or_default()
            .push(path.to_owned());
    }
    for path in ctx
        .repo()
        .iter_paths_with_prefix("Config/Level/LittleGame/")
    {
        let slug = classify_little_game_path(path);
        by_slug
            .entry(slug.to_owned())
            .or_default()
            .push(path.to_owned());
    }
    // Belobog History and Culture Museum exhibit inspection captions & dialogues (`PerformanceE`
    // 800130101..800130181 on Museum Floor 10101009, not owned by any MainMission).
    for path in ctx
        .repo()
        .iter_paths_with_prefix("Config/Level/Mission/8001301/")
    {
        by_slug
            .entry("belobog_museum".to_owned())
            .or_default()
            .push(path.to_owned());
    }

    for paths in by_slug.values_mut() {
        paths.sort();
        paths.dedup();
    }

    by_slug
}

fn classify_little_game_path(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.contains("elfrestaurant") || lower.contains("restaurant") {
        "elf_restaurant"
    } else if lower.contains("cakerace") || lower.contains("cake") {
        "cakerace"
    } else if lower.contains("origami") || lower.contains("matchthree") {
        "origami_bird_clash"
    } else if lower.contains("chimera") {
        "chimera"
    } else if lower.contains("marble") {
        "marble"
    } else if lower.contains("clockpark") {
        "clock_park"
    } else if lower.contains("trainparty") {
        "train_party"
    } else if lower.contains("drinkmaker") {
        "drink_maker"
    } else if lower.contains("heliobus") {
        "heliobus_ghost_hunting"
    } else if lower.contains("museum") {
        "belobog_museum"
    } else if lower.contains("alley") {
        "aurum_alley"
    } else if lower.contains("boxing") {
        "boxing_club"
    } else if lower.contains("monopoly") {
        "monopoly"
    } else if lower.contains("parkour") {
        "parkour"
    } else if lower.contains("spacezoo") {
        "space_zoo"
    } else if lower.contains("swordtraining") {
        "saga_of_primaveral_blade"
    } else if lower.contains("musicrhythm") {
        "sound_hunt_ninjutsu"
    } else {
        "activity_hub"
    }
}

// ---------------------------------------------------------------------------
// LimaoNews: per-article (`post_{id}`) & per-interview (`interview_{id}`) split!
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn extract_limao_news(
    ctx: &LangContext<'_>,
    excel_stems: &[String],
    b1_paths: &[String],
    lookups: &EventJoinLookups<'_>,
) -> Vec<Document> {
    // Index LimaoNewsComment by first integer ID
    let mut comments_by_id: BTreeMap<i64, &Value> = BTreeMap::new();
    for row in ctx.repo().rows("LimaoNewsComment") {
        if let Some(cid) = extract_primary_i64(row) {
            comments_by_id.insert(cid, row);
        }
    }

    let mut used_comment_ids: HashSet<i64> = HashSet::new();
    let mut handled_stems: HashSet<&str> = HashSet::new();
    let mut docs: Vec<Document> = Vec::new();

    // 1. Per-Post articles (`events/limao_news/post_{id}`)
    if ctx.repo().table("LimaoNewsPost").is_some() {
        handled_stems.insert("LimaoNewsPost");
        let post_baked = ctx.repo().baked_path("LimaoNewsPost");
        let comment_baked = ctx.repo().baked_path("LimaoNewsComment");

        let mut posts: Vec<(i64, &Value)> = ctx
            .repo()
            .rows("LimaoNewsPost")
            .iter()
            .filter_map(|r| Some((extract_primary_i64(r)?, r)))
            .collect();
        posts.sort_by_key(|(id, _)| *id);

        let mut seen_post_ids = HashSet::new();
        for (pid, prow) in posts {
            if !seen_post_ids.insert(pid) {
                continue;
            }
            let mut doc_hashes = BTreeSet::new();
            let mut source_files = BTreeSet::new();
            if let Some(p) = post_baked {
                source_files.insert(p.to_owned());
            }

            let texts = ctx.extract_all_value_texts_pure(prow, &mut doc_hashes);
            let title = texts.first().cloned().unwrap_or_default();
            let mut body_parts: Vec<String> = Vec::new();
            for t in texts.iter().skip(1) {
                if t != &title && !body_parts.contains(t) {
                    body_parts.push(t.clone());
                }
            }

            // Join comment list (structurally find any list of ints matching comment IDs!)
            let mut comment_lines: Vec<String> = Vec::new();
            if let Some(fields) = prow.as_obj() {
                for (_, val) in fields {
                    if let Some(list) = val.as_list() {
                        for item in list {
                            if let Some(cid) = item.as_i64()
                                && let Some(&crow) = comments_by_id.get(&cid)
                            {
                                used_comment_ids.insert(cid);
                                if let Some(p) = comment_baked {
                                    source_files.insert(p.to_owned());
                                }
                                for ct in ctx.extract_all_value_texts_pure(crow, &mut doc_hashes) {
                                    if !comment_lines.contains(&ct) {
                                        comment_lines.push(ct);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if !comment_lines.is_empty() {
                if !body_parts.is_empty() {
                    body_parts.push("---".to_owned());
                }
                body_parts.extend(comment_lines);
            }
            if body_parts.is_empty() && !title.is_empty() {
                body_parts.push(title.clone());
            }
            if body_parts.is_empty() || doc_hashes.is_empty() {
                continue;
            }

            docs.push(
                Document::new(
                    format!("events/limao_news/post_{pid}"),
                    Category::Events,
                    "limao_news",
                    title,
                    body_parts.join("\n\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "event_slug": "limao_news", "post_id": pid }))
                .with_details(json!({ "event_slug": "limao_news", "post_id": pid })),
            );
        }
    }

    // 2. Per-Interview articles (`events/limao_news/interview_{id}`)
    if ctx.repo().table("LimaoNewsInterview").is_some() {
        handled_stems.insert("LimaoNewsInterview");
        let iv_baked = ctx.repo().baked_path("LimaoNewsInterview");
        let comment_baked = ctx.repo().baked_path("LimaoNewsComment");

        let mut interviews: Vec<(i64, &Value)> = ctx
            .repo()
            .rows("LimaoNewsInterview")
            .iter()
            .filter_map(|r| Some((extract_primary_i64(r)?, r)))
            .collect();
        interviews.sort_by_key(|(id, _)| *id);

        let mut seen_iv_ids = HashSet::new();
        for (iid, irow) in interviews {
            if !seen_iv_ids.insert(iid) {
                continue;
            }
            let mut doc_hashes = BTreeSet::new();
            let mut source_files = BTreeSet::new();
            if let Some(p) = iv_baked {
                source_files.insert(p.to_owned());
            }

            let texts = ctx.extract_all_value_texts_pure(irow, &mut doc_hashes);
            let title = texts.first().cloned().unwrap_or_default();
            let mut body_parts: Vec<String> = Vec::new();
            for t in texts.iter().skip(1) {
                if t != &title && !body_parts.contains(t) {
                    body_parts.push(t.clone());
                }
            }

            let mut comment_lines: Vec<String> = Vec::new();
            if let Some(fields) = irow.as_obj() {
                for (_, val) in fields {
                    if let Some(list) = val.as_list() {
                        for item in list {
                            if let Some(cid) = item.as_i64()
                                && let Some(&crow) = comments_by_id.get(&cid)
                            {
                                used_comment_ids.insert(cid);
                                if let Some(p) = comment_baked {
                                    source_files.insert(p.to_owned());
                                }
                                for ct in ctx.extract_all_value_texts_pure(crow, &mut doc_hashes) {
                                    if !comment_lines.contains(&ct) {
                                        comment_lines.push(ct);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if !comment_lines.is_empty() {
                if !body_parts.is_empty() {
                    body_parts.push("---".to_owned());
                }
                body_parts.extend(comment_lines);
            }
            if body_parts.is_empty() && !title.is_empty() {
                body_parts.push(title.clone());
            }
            if body_parts.is_empty() || doc_hashes.is_empty() {
                continue;
            }

            docs.push(
                Document::new(
                    format!("events/limao_news/interview_{iid}"),
                    Category::Events,
                    "limao_news",
                    title,
                    body_parts.join("\n\n"),
                )
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "event_slug": "limao_news", "interview_id": iid }))
                .with_details(json!({ "event_slug": "limao_news", "interview_id": iid })),
            );
        }
    }

    // Mark LimaoNewsComment handled and emit any unreferenced comments + all other LimaoNews* tables sharded
    handled_stems.insert("LimaoNewsComment");
    let remaining_stems: Vec<String> = excel_stems
        .iter()
        .filter(|s| !handled_stems.contains(s.as_str()))
        .cloned()
        .collect();

    // Unreferenced comments
    let mut rem_comment_entries: Vec<EventBlockEntry> = Vec::new();
    let comment_baked = ctx.repo().baked_path("LimaoNewsComment").unwrap_or("");
    for (&cid, &crow) in &comments_by_id {
        if used_comment_ids.contains(&cid) {
            continue;
        }
        let mut h = BTreeSet::new();
        if let Some(b) = render_pure_row(ctx, crow, &mut h)
            && !h.is_empty()
        {
            rem_comment_entries.push(EventBlockEntry {
                block: b,
                hashes: h,
                source: comment_baked.to_owned(),
                table_name: Some("LimaoNewsComment".to_owned()),
                used_talk_sentence: false,
            });
        }
    }

    let mut other_entries = collect_event_entries(ctx, &remaining_stems, b1_paths, lookups);
    other_entries.extend(rem_comment_entries);
    docs.extend(shard_event_entries(
        ctx,
        "limao_news",
        "events/limao_news/extra",
        &other_entries,
    ));

    docs
}

// ---------------------------------------------------------------------------
// Standard Event Builder (with PixAir / EvoBd / ChenLing FK joins + auto-sharding)
// ---------------------------------------------------------------------------

struct EventBlockEntry {
    block: String,
    hashes: BTreeSet<u64>,
    source: String,
    table_name: Option<String>,
    used_talk_sentence: bool,
}

fn build_event_docs(
    ctx: &LangContext<'_>,
    slug: &str,
    excel_stems: &[String],
    b1_paths: &[String],
    lookups: &EventJoinLookups<'_>,
) -> Vec<Document> {
    let entries = collect_event_entries(ctx, excel_stems, b1_paths, lookups);
    shard_event_entries(ctx, slug, &format!("events/{slug}"), &entries)
}

#[allow(clippy::too_many_lines)]
fn collect_event_entries(
    ctx: &LangContext<'_>,
    excel_stems: &[String],
    b1_paths: &[String],
    lookups: &EventJoinLookups<'_>,
) -> Vec<EventBlockEntry> {
    let mut entries: Vec<EventBlockEntry> = Vec::new();
    let mut seen_blocks: HashMap<String, usize> = HashMap::new();

    for stem in excel_stems {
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
            .map(|(idx, r)| (extract_primary_i64(r), idx, r))
            .collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        for (_, _, row) in sorted {
            let mut local_hashes = BTreeSet::new();
            let block_opt = match stem.as_str() {
                "PixAirSkillConfig" => render_pixair_skill_row(ctx, row, &mut local_hashes),
                "EvoBdSCStageConfig" => {
                    render_evobd_stage_row(ctx, row, lookups, &mut local_hashes)
                }
                "ChenLingEnchant" | "ChenLingBuilding" | "ChenLingSoldier" => {
                    render_chenling_row(ctx, stem, row, lookups, &mut local_hashes)
                }
                _ => render_pure_row(ctx, row, &mut local_hashes),
            };

            let mut parts = Vec::new();
            let mut used_talk = false;
            if let Some(b) = block_opt {
                parts.push(b);
            }
            if let Some(sid) = row.field("TalkSentenceID").and_then(Value::as_i64)
                && let Some(line) =
                    resolve_talk_sentence_line(ctx, sid, &lookups.talk_sentences, &mut local_hashes)
            {
                parts.push(line);
                used_talk = true;
            }

            if parts.is_empty() || local_hashes.is_empty() {
                continue;
            }
            let block = parts.join("\n");
            if let Some(&existing) = seen_blocks.get(&block) {
                entries[existing].hashes.extend(local_hashes);
                entries[existing].used_talk_sentence |= used_talk;
            } else {
                seen_blocks.insert(block.clone(), entries.len());
                entries.push(EventBlockEntry {
                    block,
                    hashes: local_hashes,
                    source: table.baked_path.clone(),
                    table_name: Some(stem.clone()),
                    used_talk_sentence: used_talk,
                });
            }
        }
    }

    for path in b1_paths {
        let Ok(Some(val)) = ctx.repo().decode_config_shared(path) else {
            continue;
        };
        let mut local_hashes = BTreeSet::new();
        let mut lines = Vec::new();
        let used_talk = collect_b1_dialogue_and_texts(
            ctx,
            &val,
            &lookups.talk_sentences,
            &mut local_hashes,
            &mut lines,
        );
        if lines.is_empty() || local_hashes.is_empty() {
            continue;
        }
        let block = lines.join("\n");
        if let Some(&existing) = seen_blocks.get(&block) {
            entries[existing].hashes.extend(local_hashes);
            entries[existing].used_talk_sentence |= used_talk;
        } else {
            seen_blocks.insert(block.clone(), entries.len());
            entries.push(EventBlockEntry {
                block,
                hashes: local_hashes,
                source: path.clone(),
                table_name: None,
                used_talk_sentence: used_talk,
            });
        }
    }

    entries
}

fn shard_event_entries(
    ctx: &LangContext<'_>,
    slug: &str,
    base_rel_path: &str,
    entries: &[EventBlockEntry],
) -> Vec<Document> {
    if entries.is_empty() {
        return Vec::new();
    }

    let multi = entries.len() > EVENT_SHARD_SIZE;
    let mut docs = Vec::new();

    for (shard_idx, chunk) in entries.chunks(EVENT_SHARD_SIZE).enumerate() {
        let mut doc_hashes = BTreeSet::new();
        let mut source_files = BTreeSet::new();
        let mut used_tables = BTreeSet::new();
        let mut b1_count = 0usize;
        let mut used_talk_sentence = false;
        let mut blocks = Vec::with_capacity(chunk.len());

        for e in chunk {
            doc_hashes.extend(e.hashes.iter().copied());
            if !e.source.is_empty() {
                source_files.insert(e.source.clone());
            }
            if let Some(ref tbl) = e.table_name {
                used_tables.insert(tbl.clone());
            } else {
                b1_count += 1;
            }
            used_talk_sentence |= e.used_talk_sentence;
            blocks.push(e.block.as_str());
        }
        if used_talk_sentence && let Some(p) = ctx.repo().baked_path("TalkSentenceConfig") {
            source_files.insert(p.to_owned());
        }
        if doc_hashes.is_empty() {
            continue;
        }

        let title = resolve_official_event_title(ctx, slug, &mut doc_hashes, &mut source_files);
        let rel_path = if multi {
            format!("{base_rel_path}/{shard_idx:02}")
        } else {
            base_rel_path.to_owned()
        };

        docs.push(
            Document::new(rel_path, Category::Events, slug, title, blocks.join("\n\n"))
                .with_source_files(source_files)
                .with_referenced_hash64(doc_hashes)
                .with_primary_ids(json!({ "event_slug": slug, "shard_index": shard_idx }))
                .with_details(json!({
                    "event_slug": slug,
                    "excel_tables": used_tables.into_iter().collect::<Vec<_>>(),
                    "b1_config_count": b1_count,
                    "entry_count": chunk.len(),
                })),
        );
    }

    docs
}

/// Renders `PixAirSkillConfig` explicitly passing `skill_id` and `SkillParams` so all 112
/// `#{PixAir:<Field>}` macros and bare `#1` params expand cleanly.
fn render_pixair_skill_row(
    ctx: &LangContext<'_>,
    row: &Value,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let skill_id = row
        .field("ID")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())?;
    let fps = row
        .field("SkillParams")
        .map(extract_fixpoints_from_value)
        .unwrap_or_default();
    let spec = (!fps.is_empty()).then_some(ParamSpec::Single(&fps));

    let name = ctx
        .resolve_field(row, "Name", doc_hashes)
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    let desc = ctx
        .resolve_field_with_pixair_skill(row, "Desc", skill_id, spec.as_ref(), doc_hashes)
        .filter(|s| !s.is_empty())
        .unwrap_or_default();

    let mut extras = Vec::new();
    for text in ctx.extract_all_value_texts_pure(row, doc_hashes) {
        if text != name && text != desc && !extras.contains(&text) {
            extras.push(text);
        }
    }

    if name.is_empty() && desc.is_empty() && extras.is_empty() {
        return None;
    }
    let mut out = String::new();
    if !name.is_empty() && (!desc.is_empty() || !extras.is_empty()) {
        let _ = writeln!(out, "## {name}");
    } else if !name.is_empty() {
        let _ = writeln!(out, "{name}");
    }
    if !desc.is_empty() {
        let _ = writeln!(out, "{desc}");
    }
    for ex in extras {
        let _ = writeln!(out, "{ex}");
    }
    Some(out.trim_end().to_owned())
}

/// Renders `EvoBdSCStageConfig` joining `TeamBonusMazeBuffID -> MazeBuff.ParamList`.
fn render_evobd_stage_row(
    ctx: &LangContext<'_>,
    row: &Value,
    lookups: &EventJoinLookups<'_>,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let mb_params = first_i64(row, &["TeamBonusMazeBuffID"])
        .and_then(|bid| lookups.maze_buff_params.get(&bid))
        .map_or(&[][..], Vec::as_slice);

    if mb_params.is_empty() {
        return render_pure_row(ctx, row, doc_hashes);
    }

    render_row_with_external_params(ctx, row, mb_params, doc_hashes)
}

/// Renders `ChenLingEnchant`, `ChenLingBuilding`, and `ChenLingSoldier` joining their skill/effect
/// parameter tables (`ChenLingSkill.SkillParamList`, `ChenLingEffect.ParamList`).
fn render_chenling_row(
    ctx: &LangContext<'_>,
    stem: &str,
    row: &Value,
    lookups: &EventJoinLookups<'_>,
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let ext_params: &[f64] = match stem {
        "ChenLingEnchant" => first_i64(row, &["ID"])
            .and_then(|id| lookups.chenling_enchant_skills.get(&id))
            .and_then(|sids| {
                sids.iter()
                    .find_map(|s| lookups.chenling_skill_params.get(s))
            })
            .map_or(&[][..], Vec::as_slice),
        "ChenLingBuilding" => first_i64(row, &["ID", "BuildingID"])
            .and_then(|id| lookups.chenling_building_effects.get(&id))
            .and_then(|eids| {
                eids.iter()
                    .find_map(|e| lookups.chenling_effect_params.get(e))
            })
            .map_or(&[][..], Vec::as_slice),
        "ChenLingSoldier" => row
            .field("SkillIDList")
            .and_then(Value::as_list)
            .and_then(|list| {
                list.iter()
                    .filter_map(Value::as_i64)
                    .find_map(|sid| lookups.chenling_skill_params.get(&sid))
            })
            .map_or(&[][..], Vec::as_slice),
        _ => &[],
    };

    if ext_params.is_empty() {
        return render_pure_row(ctx, row, doc_hashes);
    }
    render_row_with_external_params(ctx, row, ext_params, doc_hashes)
}

fn render_row_with_external_params(
    ctx: &LangContext<'_>,
    row: &Value,
    ext_params: &[f64],
    doc_hashes: &mut BTreeSet<u64>,
) -> Option<String> {
    let fields = row.as_obj()?;
    let mut texts: Vec<(String, String)> = Vec::new();
    for (k, v) in fields {
        if k == "$type" || k == "$type_id" {
            continue;
        }
        if let Some(h64) = value_to_text_hash64(v)
            && let Some(rendered) = ctx.resolve_hash_with_f64_params(h64, ext_params, doc_hashes)
            && !rendered.is_empty()
        {
            texts.push((k.clone(), rendered));
        }
    }
    if texts.is_empty() {
        return None;
    }
    format_pure_field_texts(&texts)
}

// ---------------------------------------------------------------------------
// B1 & Dialogue Helpers (clean `<speaker>: <line>`, ZERO `[speaker]:` brackets!)
// ---------------------------------------------------------------------------

fn collect_b1_dialogue_and_texts(
    ctx: &LangContext<'_>,
    val: &Value,
    talk_sentences: &HashMap<i64, &Value>,
    doc_hashes: &mut BTreeSet<u64>,
    lines: &mut Vec<String>,
) -> bool {
    let mut sids = Vec::new();
    collect_talk_sentence_ids(val, &mut sids);
    let mut seen_lines = HashSet::new();
    let mut used_talk = false;
    for sid in sids {
        if let Some(line) = resolve_talk_sentence_line(ctx, sid, talk_sentences, doc_hashes) {
            used_talk = true;
            if seen_lines.insert(line.clone()) {
                lines.push(line);
            }
        }
    }

    for text in ctx.extract_all_value_texts_pure(val, doc_hashes) {
        if !text.is_empty() && seen_lines.insert(text.clone()) {
            lines.push(text);
        }
    }
    used_talk
}

fn collect_talk_sentence_ids(val: &Value, out: &mut Vec<i64>) {
    match val {
        Value::Obj(fields) => {
            for key in [
                "TalkSentenceID",
                "TalkSentenceId",
                "SentenceID",
                "SentenceId",
            ] {
                if let Some(sid) = val.field(key).and_then(Value::as_i64)
                    && sid > 0
                {
                    out.push(sid);
                }
            }
            if let (Some(start), Some(end)) = (
                val.field("StartSentenceID").and_then(dynamic_float_to_i64),
                val.field("EndSentenceID").and_then(dynamic_float_to_i64),
            ) && start > 0
                && end >= start
                && end - start <= 1_000
            {
                for sid in start..=end {
                    out.push(sid);
                }
            }
            for (k, v) in fields {
                if k != "$type" && k != "$type_id" {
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

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn dynamic_float_to_i64(val: &Value) -> Option<i64> {
    let raw = match val {
        Value::FixPoint(fp) => *fp,
        Value::Int(i) => return Some(*i),
        Value::UInt(u) => return i64::try_from(*u).ok(),
        Value::Obj(_) => val
            .field("fixed")
            .or_else(|| val.field("Value"))
            .and_then(Value::as_fixpoint)?,
        _ => return None,
    };
    let f = fixpoint_to_f64(raw);
    if f.is_finite() && f >= 0.0 && f <= (i64::MAX as f64) {
        Some(f.round() as i64)
    } else {
        None
    }
}

fn resolve_talk_sentence_line(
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
    format_pure_field_texts(&texts)
}

fn format_pure_field_texts(texts: &[(String, String)]) -> Option<String> {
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
        for (_, val) in texts {
            if seen.insert(val.as_str()) {
                let _ = writeln!(out, "{val}");
            }
        }
    }
    let trimmed = out.trim_end();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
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

fn split_camel_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = s.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if c.is_ascii_uppercase() && !cur.is_empty() {
            let prev_lower = chars[i - 1].is_ascii_lowercase();
            let next_lower = chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if prev_lower || next_lower {
                words.push(std::mem::take(&mut cur));
            }
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn sanitize_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_us = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !last_us {
            out.push('_');
            last_us = true;
        }
    }
    out.trim_matches('_').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_routing_consolidates_activity_prefixes_and_v48_forward_compat() {
        assert_eq!(
            route_event_table("ActivityHipplenDialogue").as_deref(),
            Some("hipplen")
        );
        assert_eq!(
            route_event_table("ActivityHipplenEnding").as_deref(),
            Some("hipplen")
        );
        assert_eq!(
            route_event_table("ActivityTelevisionStage").as_deref(),
            Some("dreamjolt_tv")
        );
        assert_eq!(
            route_event_table("ActivitySummonStage").as_deref(),
            Some("summon_event")
        );
        assert_eq!(
            route_event_table("TrainPartyCardConfig").as_deref(),
            Some("train_party")
        );
        assert_eq!(
            route_event_table("ClockParkStory").as_deref(),
            Some("clock_park")
        );
        assert_eq!(
            route_event_table("ActivityDiceReward").as_deref(),
            Some("dice_event")
        );
        assert_eq!(
            route_event_table("ActivityGuessSilhouette").as_deref(),
            Some("guess_silhouette")
        );
        assert_eq!(
            route_event_table("ActivityPanel").as_deref(),
            Some("activity_hub")
        );
        assert_eq!(
            route_event_table("RaidCollectionStage").as_deref(),
            Some("raid_collection")
        );

        assert!(is_reserved_for_system_ui("TeamTowersAchievement"));
        assert!(is_reserved_for_system_ui("AchievementData"));
        assert!(is_reserved_for_system_ui("TutorialGuideGroup"));
        assert!(is_reserved_for_system_ui("BattleCollegeStage"));

        assert_eq!(
            route_event_table("ActivityStarlightCarnivalConfig").as_deref(),
            Some("extra/starlight_carnival")
        );
        assert_eq!(
            route_event_table("CosmicFesReward").as_deref(),
            Some("extra/cosmic_fes")
        );
    }
}
