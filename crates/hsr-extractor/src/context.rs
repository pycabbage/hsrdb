//! Per-language extraction context holding [`TextMap`], [`TextRenderer`] options,
//! `TextJoin` lookup tables, table-claim tracking, and ergonomic text/parameter resolution helpers.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::Mutex;

use hsr_designdata::{TextMap, Value};
use hsr_text::{
    DynamicMacroLookup, Language, ParamSpec, RenderOptions, TextJoinLookup, TextLookup,
    TextRenderer, f64_to_fixpoint_extended, fixpoint_to_f64, parse_xml_attr, text_hash64,
};

use crate::repo::GameDataRepo;

/// Well-known sibling field names holding numeric parameter arrays in HSR tables.
const PREFERRED_PARAM_FIELDS: &[&str] = &[
    "ParamList",
    "DescParamList",
    "ParameterList",
    "SimpleParamList",
    "ExtraDescParamList",
    "SkillParamList",
    "SkillParams",
    "EffectParamList",
    "AbilityParamList",
    "PropertyParamList",
    "TraitRemarkParamList",
    "ConsumableParamList",
    "DynamicValues",
    "DescParam",
    "Param",
    "Params",
];

/// Numbered scalar parameter groups (`ChallengeTargetConfig`, `Alley*`, `Monopoly*`, `RogueNousDiceBranch`).
const SCALAR_PARAM_GROUPS: &[&[&str]] = &[
    &["Param1", "Param2", "Param3", "Param4"],
    &[
        "ChallengeTargetParam1",
        "ChallengeTargetParam2",
        "ChallengeTargetParam3",
    ],
    &[
        "TextDisplayParam1",
        "TextDisplayParam2",
        "TextDisplayParam3",
    ],
    &["ParamValue1", "ParamValue2", "ParamValue3"],
];

/// Single scalar numeric parameter field names (`BattleTargetConfig`, `IdleLiveTechTreePoint`, etc.).
const SINGLE_SCALAR_PARAM_FIELDS: &[&str] = &["TargetParam", "PropertyParam", "ParamValue"];

/// Geometry / UI layout field-name fragments excluded from `Float[]` structural fallback.
const FLOAT_NON_PARAM_FRAGMENTS: &[&str] = &[
    "Offset", "Pos", "Position", "Rot", "Rotation", "Scale", "Color", "RGBA", "RGB", "Vector",
    "Size", "Camera", "Anchor", "Margin", "Padding", "Coord", "Bound",
];

/// Per-language extraction context passed to all 16 category extractors.
///
/// `LangContext` is `Send + Sync`, allowing category builders to parallelize internally with
/// `rayon` while tracking visited `TextMap` `u64 hash64` keys and claimed `ExcelOutput` tables.
pub struct LangContext<'a> {
    repo: &'a GameDataRepo<'a>,
    language: Language,
    textmap: &'a TextMap,
    render_options: RenderOptions,
    /// `TextJoinConfig.TextJoinID` -> all `TextJoinItem.TextJoinText.hash64` values.
    text_joins: HashMap<i64, Vec<u64>>,
    /// `TextJoinConfig.TextJoinID as u32` -> raw `DefaultItem` text for `{TEXTJOIN#N}` rendering.
    text_join_defaults: HashMap<u32, String>,
    /// `TextJoinConfig.TextJoinID as u32` -> `DefaultItem` `hash64` for coverage tracking.
    text_join_default_hashes: HashMap<u32, u64>,
    /// Pre-indexed Excel lookup tables backing `#{...}` macros and `<gridfightinfo>`/`<property>` tags.
    macro_tables: MacroTables,
    visited_hash64: Mutex<HashSet<u64>>,
    claimed_excel_tables: Mutex<HashSet<String>>,
}

impl fmt::Debug for LangContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let visited_count = self.visited_hash64.lock().map_or(0, |g| g.len());
        let claimed_count = self.claimed_excel_tables.lock().map_or(0, |g| g.len());
        f.debug_struct("LangContext")
            .field("language", &self.language)
            .field("textmap_len", &self.textmap.len())
            .field("render_options", &self.render_options)
            .field("text_joins_len", &self.text_joins.len())
            .field("visited_hash64_count", &visited_count)
            .field("claimed_excel_tables_count", &claimed_count)
            .finish_non_exhaustive()
    }
}

impl<'a> LangContext<'a> {
    /// Creates a new [`LangContext`] for `language`, pre-building `{TEXTJOIN#N}` lookups from
    /// `TextJoinConfig` and `TextJoinItem` if loaded in `repo`.
    #[must_use]
    pub fn new(
        repo: &'a GameDataRepo<'a>,
        language: Language,
        textmap: &'a TextMap,
        render_options: RenderOptions,
    ) -> Self {
        let tj = build_text_joins(repo, textmap);
        let macro_tables = MacroTables::build(repo);
        Self {
            repo,
            language,
            textmap,
            render_options,
            text_joins: tj.joins,
            text_join_defaults: tj.defaults,
            text_join_default_hashes: tj.default_hashes,
            macro_tables,
            visited_hash64: Mutex::new(HashSet::with_capacity(textmap.len())),
            claimed_excel_tables: Mutex::new(HashSet::new()),
        }
    }

    /// Returns the shared language-independent [`GameDataRepo`].
    #[must_use]
    pub const fn repo(&self) -> &'a GameDataRepo<'a> {
        self.repo
    }

    /// Returns the active [`Language`].
    #[must_use]
    pub const fn language(&self) -> Language {
        self.language
    }

    /// Returns the active [`TextMap`].
    #[must_use]
    pub const fn textmap(&self) -> &'a TextMap {
        self.textmap
    }

    /// Returns the active [`RenderOptions`].
    #[must_use]
    pub const fn render_options(&self) -> &RenderOptions {
        &self.render_options
    }

    /// Returns the `TextJoinID -> Vec<hash64>` mapping built from `TextJoinConfig`/`TextJoinItem`.
    #[must_use]
    pub const fn text_joins(&self) -> &HashMap<i64, Vec<u64>> {
        &self.text_joins
    }

    /// Returns a [`TextRenderer`] wired with this context's `RenderOptions` and `{TEXTJOIN#N}`
    /// lookup (without per-document hash recording).
    #[must_use]
    pub fn renderer(&self) -> TextRenderer<'_> {
        TextRenderer::new(self.render_options.clone())
            .with_text_join_lookup(&self.text_join_defaults)
    }

    /// Renders raw text with `{TextID#...}`, `{TEXTJOIN#N}`, dynamic `#{...}` macros, and
    /// semantic XML tag (`<gridfightinfo>`, `<property>`) expansion, recording any transitively
    /// resolved `TextMap` hashes into `doc_hashes`.
    #[must_use]
    pub fn render_raw(&self, raw: &str, doc_hashes: &mut BTreeSet<u64>) -> String {
        self.render_raw_internal(raw, None, None, doc_hashes)
    }

    /// Renders raw text with `#N[fmt]%` / bare `#N` parameter expansion and dynamic macro /
    /// semantic XML tag expansion, recording any transitively resolved `TextMap` hashes into
    /// `doc_hashes`.
    #[must_use]
    pub fn render_raw_with_params(
        &self,
        raw: &str,
        params: &ParamSpec<'_>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> String {
        self.render_raw_internal(raw, Some(params), None, doc_hashes)
    }

    /// Renders raw text with plain `f64` parameters (`ParamSpec::SingleF64`) and dynamic macro
    /// expansion, recording any transitively resolved `TextMap` hashes into `doc_hashes`.
    #[must_use]
    pub fn render_raw_with_f64_params(
        &self,
        raw: &str,
        params: &[f64],
        doc_hashes: &mut BTreeSet<u64>,
    ) -> String {
        let spec = ParamSpec::SingleF64(params);
        self.render_raw_internal(raw, Some(&spec), None, doc_hashes)
    }

    /// Renders raw text with an explicit `PixAirSkillConfig.ID` context so `#{PixAir:<Field>}`
    /// macros resolve against `PixAirEquipLevelConfig` (with optional `params`).
    #[must_use]
    pub fn render_raw_with_pixair_skill(
        &self,
        raw: &str,
        skill_id: u32,
        params: Option<&ParamSpec<'_>>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> String {
        self.render_raw_internal(raw, params, Some(skill_id), doc_hashes)
    }

    fn render_raw_internal(
        &self,
        raw: &str,
        params: Option<&ParamSpec<'_>>,
        pix_air_skill_id: Option<u32>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> String {
        let text_lookup = TrackingTextLookup::new(self.textmap);
        let join_lookup =
            TrackingTextJoinLookup::new(&self.text_join_defaults, &self.text_join_default_hashes);
        let macro_lookup = TrackingMacroLookup::new(self, pix_air_skill_id);
        let renderer = TextRenderer::new(self.render_options.clone())
            .with_text_lookup(&text_lookup)
            .with_text_join_lookup(&join_lookup)
            .with_macro_lookup(&macro_lookup);
        let output = match params {
            Some(spec) => renderer.render_with_params(raw, *spec),
            None => renderer.render(raw),
        };
        doc_hashes.extend(text_lookup.into_recorded());
        doc_hashes.extend(join_lookup.into_recorded());
        doc_hashes.extend(macro_lookup.into_recorded());
        output
    }

    /// Looks up `h64` in `textmap`, records `h64` (and any transitive `{TextID#...}` / macro keys)
    /// into `doc_hashes`, and renders it through [`TextRenderer`].
    #[must_use]
    pub fn resolve_hash(&self, h64: u64, doc_hashes: &mut BTreeSet<u64>) -> Option<String> {
        if h64 == 0 {
            return None;
        }
        let raw = self.textmap.get_text(h64)?;
        doc_hashes.insert(h64);
        let pix_skill = self.macro_tables.pix_air_skill_for_hash(h64);
        Some(self.render_raw_internal(raw, None, pix_skill, doc_hashes))
    }

    /// Looks up `h64` in `textmap` and renders it WITHOUT recording any `hash64` into a document's
    /// coverage set (for inspection, sorting, or routing without claiming coverage).
    #[must_use]
    pub fn resolve_hash_untracked(&self, h64: u64) -> Option<String> {
        let mut scratch = BTreeSet::new();
        self.resolve_hash(h64, &mut scratch)
    }

    /// Looks up a `TextMap` string key via `xxHash64(key, 0)` WITHOUT tracking into `doc_hashes`.
    #[must_use]
    pub fn resolve_key_untracked(&self, key: &str) -> Option<String> {
        if key.is_empty() {
            return None;
        }
        self.resolve_hash_untracked(text_hash64(key))
    }

    /// Resolves `Value::TextId` / `Value::Str` WITHOUT tracking into `doc_hashes`.
    #[must_use]
    pub fn resolve_text_id_untracked(&self, val: &Value) -> Option<String> {
        let h64 = value_to_text_hash64(val)?;
        self.resolve_hash_untracked(h64)
    }

    /// Resolves a named field on `row` WITHOUT tracking into `doc_hashes`.
    #[must_use]
    pub fn resolve_field_untracked(&self, row: &Value, field: &str) -> Option<String> {
        let val = row.field(field)?;
        self.resolve_text_id_untracked(val)
    }

    /// Resolves an official in-game title field from `TextMap` (recording its `hash64` into
    /// `doc_hashes` even when the title is placed ONLY in `.txt.metadata.json.title`), returning
    /// `""` if absent so invented fallback titles are never emitted.
    #[must_use]
    pub fn resolve_title_field(
        &self,
        row: &Value,
        field: &str,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> String {
        self.resolve_field(row, field, doc_hashes)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    }

    /// Looks up an official localized in-game name/section title from `table_stem` (and
    /// `"{table_stem}LD"` if present) matching `id_field == id`, resolving `text_field` and
    /// recording its `hash64` into `doc_hashes`.
    #[must_use]
    pub fn lookup_table_text(
        &self,
        table_stem: &str,
        id_field: &str,
        id: i64,
        text_field: &str,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        let row = self
            .repo
            .rows_with_ld(table_stem)
            .into_iter()
            .find(|r| r.field(id_field).and_then(Value::as_i64) == Some(id))?;
        self.resolve_field(row, text_field, doc_hashes)
    }

    /// Untracked variant of [`Self::lookup_table_text`].
    #[must_use]
    pub fn lookup_table_text_untracked(
        &self,
        table_stem: &str,
        id_field: &str,
        id: i64,
        text_field: &str,
    ) -> Option<String> {
        let mut scratch = BTreeSet::new();
        self.lookup_table_text(table_stem, id_field, id, text_field, &mut scratch)
    }

    /// Resolves the official localized event/mode title from `ActivityPanel` for `panel_id`
    /// (`TitleName`, falling back to `TabName`), recording its `hash64` into `doc_hashes`.
    #[must_use]
    pub fn lookup_activity_title(
        &self,
        panel_id: i64,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        let row = self
            .repo
            .rows_with_ld("ActivityPanel")
            .into_iter()
            .find(|r| r.field("PanelID").and_then(Value::as_i64) == Some(panel_id))?;
        self.resolve_field(row, "TitleName", doc_hashes)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                self.resolve_field(row, "TabName", doc_hashes)
                    .filter(|s| !s.trim().is_empty())
            })
    }

    /// Resolves an official Data Bank tab name from `AtlasConfig` (`ID -> Name`), recording its
    /// `hash64` into `doc_hashes`.
    #[must_use]
    pub fn lookup_atlas_name(
        &self,
        atlas_id: i64,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        self.lookup_table_text("AtlasConfig", "ID", atlas_id, "Name", doc_hashes)
            .filter(|s| !s.trim().is_empty())
    }

    /// Looks up `h64` in `textmap`, records `h64` into `doc_hashes`, and renders it with `params`.
    #[must_use]
    pub fn resolve_hash_with_params(
        &self,
        h64: u64,
        params: &ParamSpec<'_>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        if h64 == 0 {
            return None;
        }
        let raw = self.textmap.get_text(h64)?;
        doc_hashes.insert(h64);
        let pix_skill = self.macro_tables.pix_air_skill_for_hash(h64);
        Some(self.render_raw_internal(raw, Some(params), pix_skill, doc_hashes))
    }

    /// Looks up `h64` in `textmap`, records `h64` into `doc_hashes`, and renders it with plain
    /// `f64` parameters (`ParamSpec::SingleF64`).
    #[must_use]
    pub fn resolve_hash_with_f64_params(
        &self,
        h64: u64,
        params: &[f64],
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        let spec = ParamSpec::SingleF64(params);
        self.resolve_hash_with_params(h64, &spec, doc_hashes)
    }

    /// Looks up `h64` in `textmap` and renders it with an explicit `PixAirSkillConfig.ID` context
    /// (and optional `params`), recording `h64` and any transitive macro hashes into `doc_hashes`.
    #[must_use]
    pub fn resolve_hash_with_pixair_skill(
        &self,
        h64: u64,
        skill_id: u32,
        params: Option<&ParamSpec<'_>>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        if h64 == 0 {
            return None;
        }
        let raw = self.textmap.get_text(h64)?;
        doc_hashes.insert(h64);
        Some(self.render_raw_internal(raw, params, Some(skill_id), doc_hashes))
    }

    /// Resolves a `TextMap` string key via `xxHash64(key, 0)`.
    #[must_use]
    pub fn resolve_key(&self, key: &str, doc_hashes: &mut BTreeSet<u64>) -> Option<String> {
        if key.is_empty() {
            return None;
        }
        self.resolve_hash(text_hash64(key), doc_hashes)
    }

    /// Resolves a `TextMap` string key via `xxHash64(key, 0)` with `params`.
    #[must_use]
    pub fn resolve_key_with_params(
        &self,
        key: &str,
        params: &ParamSpec<'_>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        if key.is_empty() {
            return None;
        }
        self.resolve_hash_with_params(text_hash64(key), params, doc_hashes)
    }

    /// Resolves either `Value::TextId { hash64, .. }` or `Value::Str(key)` (`xxHash64(key)`).
    #[must_use]
    pub fn resolve_text_id(&self, val: &Value, doc_hashes: &mut BTreeSet<u64>) -> Option<String> {
        let h64 = value_to_text_hash64(val)?;
        self.resolve_hash(h64, doc_hashes)
    }

    /// Resolves either `Value::TextId { hash64, .. }` or `Value::Str(key)` with `params`.
    #[must_use]
    pub fn resolve_text_id_with_params(
        &self,
        val: &Value,
        params: &ParamSpec<'_>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        let h64 = value_to_text_hash64(val)?;
        self.resolve_hash_with_params(h64, params, doc_hashes)
    }

    /// Resolves a named field on a [`Value::Obj`] row via [`Self::resolve_text_id`].
    #[must_use]
    pub fn resolve_field(
        &self,
        row: &Value,
        field: &str,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        let val = row.field(field)?;
        self.resolve_text_id(val, doc_hashes)
    }

    /// Resolves a named field on a [`Value::Obj`] row with `params`.
    #[must_use]
    pub fn resolve_field_with_params(
        &self,
        row: &Value,
        field: &str,
        params: &ParamSpec<'_>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        let val = row.field(field)?;
        self.resolve_text_id_with_params(val, params, doc_hashes)
    }

    /// Resolves a named field on a [`Value::Obj`] row with plain `f64` parameters.
    #[must_use]
    pub fn resolve_field_with_f64_params(
        &self,
        row: &Value,
        field: &str,
        params: &[f64],
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        let spec = ParamSpec::SingleF64(params);
        self.resolve_field_with_params(row, field, &spec, doc_hashes)
    }

    /// Resolves a named field on a [`Value::Obj`] row with an explicit `PixAirSkillConfig.ID`
    /// context and optional `params`.
    #[must_use]
    pub fn resolve_field_with_pixair_skill(
        &self,
        row: &Value,
        field: &str,
        skill_id: u32,
        params: Option<&ParamSpec<'_>>,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        let h64 = row.field(field).and_then(value_to_text_hash64)?;
        self.resolve_hash_with_pixair_skill(h64, skill_id, params, doc_hashes)
    }

    /// Extracts a `Vec<i64>` of raw dual-mode `FixPoint` values from a named list field on `row`.
    ///
    /// Supports direct `Value::FixPoint(raw)` elements as well as wrapped objects containing
    /// `"Value"`, `"fixed"`, or struct-wrapped `FixPoint` fields.
    #[must_use]
    pub fn extract_fixpoints(&self, row: &Value, field: &str) -> Vec<i64> {
        let _ = self;
        let Some(val) = row.field(field) else {
            return Vec::new();
        };
        extract_fixpoints_from_value(val)
    }

    /// Extracts numeric `f64` parameters from a named field on `row`, supporting all 5 HSR
    /// parameter representations: `FixPoint[]`, `Float[]`, `Int[]`/`UInt[]`, scalar
    /// `FixPoint`/`Float`/`Int`/`UInt`, and struct-wrapped `FixPoint[]` (`ILBattleAvatarSkill`).
    #[must_use]
    pub fn extract_numeric_params(&self, row: &Value, field: &str) -> Vec<f64> {
        let _ = self;
        let Some(val) = row.field(field) else {
            return Vec::new();
        };
        extract_numeric_params_from_value(val)
    }

    /// Discovers sibling numeric parameters on `row` across all 5 HSR parameter representations
    /// (`FixPoint[]`, `Float[]`, `Int[]` & scalar `Int`/`Float`, struct-wrapped `FixPoint[]`, and
    /// named `ParamList_*` fields).
    #[must_use]
    pub fn find_sibling_numeric_params(&self, row: &Value) -> Vec<f64> {
        let _ = self;
        find_sibling_numeric_params(row)
    }

    /// Field-aware variant of [`Self::find_sibling_numeric_params`] that matches named
    /// `ParamList_<suffix>` / `PropertyParamList` / `AbilityParamList` / `ParamValue<N>` fields
    /// to `text_field` before falling back to generic sibling parameter discovery.
    #[must_use]
    pub fn find_sibling_numeric_params_for_field(&self, row: &Value, text_field: &str) -> Vec<f64> {
        let _ = self;
        find_sibling_numeric_params_for_field(row, text_field)
    }

    /// Returns a reference to the pre-indexed Excel macro tables.
    #[allow(dead_code)]
    #[must_use]
    pub(crate) const fn macro_tables(&self) -> &MacroTables {
        &self.macro_tables
    }

    /// Marks an `ExcelOutput` table stem as consumed by a structured category (`1..=16`).
    pub fn claim_table(&self, stem: &str) {
        let mut guard = self
            .claimed_excel_tables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.insert(stem.to_owned());
    }

    /// Marks both `base_stem` and `"{base_stem}LD"` (if present in `repo`) as claimed.
    pub fn claim_table_with_ld(&self, base_stem: &str) {
        self.claim_table(base_stem);
        let ld = format!("{base_stem}LD");
        if self.repo.table(&ld).is_some() {
            self.claim_table(&ld);
        }
    }

    /// Returns `true` if `stem` has already been claimed by a structured category.
    #[must_use]
    pub fn is_table_claimed(&self, stem: &str) -> bool {
        let guard = self
            .claimed_excel_tables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.contains(stem)
    }

    /// Returns a deterministic snapshot of all claimed `ExcelOutput` table stems.
    #[must_use]
    pub fn claimed_tables(&self) -> BTreeSet<String> {
        let guard = self
            .claimed_excel_tables
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.iter().cloned().collect()
    }

    /// Dynamically discovers all text-referencing `ExcelOutput` table stems that have NOT yet
    /// been claimed by structured categories (`v4.8+` unknown-table auto-routing helper).
    #[must_use]
    pub fn unclaimed_text_table_stems(&self) -> Vec<String> {
        let keys: HashSet<u64> = self.textmap.keys().collect();
        let claimed = self.claimed_tables();
        self.repo
            .collect_text_table_stems(&keys)
            .into_iter()
            .filter(|stem| !claimed.contains(stem))
            .collect()
    }

    /// Marks a single `TextMap` `u64 hash64` key as visited in this language context.
    pub fn mark_visited(&self, h64: u64) {
        if h64 != 0 && self.textmap.get(h64).is_some() {
            let mut guard = self
                .visited_hash64
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.insert(h64);
        }
    }

    /// Marks an iterator of `TextMap` `u64 hash64` keys as visited in this language context.
    pub fn mark_visited_all<I: IntoIterator<Item = u64>>(&self, hashes: I) {
        let mut guard = self
            .visited_hash64
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for h64 in hashes {
            if h64 != 0 && self.textmap.get(h64).is_some() {
                guard.insert(h64);
            }
        }
    }

    /// Returns `true` if `h64` has been marked visited in this language context.
    #[must_use]
    pub fn is_visited(&self, h64: u64) -> bool {
        let guard = self
            .visited_hash64
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.contains(&h64)
    }

    /// Returns a cloned snapshot of all visited `TextMap` `u64 hash64` keys.
    #[must_use]
    pub fn visited_snapshot(&self) -> HashSet<u64> {
        let guard = self
            .visited_hash64
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clone()
    }

    /// Generic schema-driven text extractor that recursively walks `val`, resolving every
    /// `Value::TextId` and every `Value::Str` whose `xxHash64` hits `textmap`.
    ///
    /// Automatically pairs sibling numeric parameters across all 5 HSR representations
    /// (`FixPoint[]`, `Float[]`, `Int[]` & scalar `Int`/`Float`, struct-wrapped `FixPoint[]`, and
    /// named `ParamList_*` fields) so `#N[fmt]%` and bare `#N` placeholders expand even when
    /// field names are obfuscated.
    #[must_use]
    pub fn extract_all_value_texts(
        &self,
        val: &Value,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Vec<(String, String)> {
        let mut out = Vec::new();
        self.walk_value_texts(val, "", &[], doc_hashes, &mut out);
        out
    }

    /// Pure-payload variant of [`Self::extract_all_value_texts`] returning only clean rendered
    /// in-game text strings WITHOUT raw Rust/C# field-name prefixes.
    #[must_use]
    pub fn extract_all_value_texts_pure(
        &self,
        val: &Value,
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Vec<String> {
        self.extract_all_value_texts(val, doc_hashes)
            .into_iter()
            .map(|(_, text)| text)
            .collect()
    }

    fn walk_value_texts(
        &self,
        val: &Value,
        prefix: &str,
        inherited_params: &[f64],
        doc_hashes: &mut BTreeSet<u64>,
        out: &mut Vec<(String, String)>,
    ) {
        match val {
            Value::TextId { hash64, .. } => {
                if let Some(rendered) =
                    self.resolve_hash_maybe_f64_params(*hash64, inherited_params, doc_hashes)
                    && !rendered.is_empty()
                {
                    out.push((prefix.to_owned(), rendered));
                }
            }
            Value::Str(s) => {
                if !s.is_empty() {
                    let h64 = text_hash64(s);
                    if let Some(rendered) =
                        self.resolve_hash_maybe_f64_params(h64, inherited_params, doc_hashes)
                        && !rendered.is_empty()
                    {
                        out.push((prefix.to_owned(), rendered));
                    }
                }
            }
            Value::List(items) => {
                for (idx, item) in items.iter().enumerate() {
                    let child_path = if prefix.is_empty() {
                        format!("[{idx}]")
                    } else {
                        format!("{prefix}[{idx}]")
                    };
                    self.walk_value_texts(item, &child_path, inherited_params, doc_hashes, out);
                }
            }
            Value::Map(entries) => {
                for (idx, (k, v)) in entries.iter().enumerate() {
                    let key_label = match k {
                        Value::Str(s) => s.clone(),
                        Value::Int(i) => i.to_string(),
                        Value::UInt(u) => u.to_string(),
                        _ => idx.to_string(),
                    };
                    let key_path = if prefix.is_empty() {
                        format!("{key_label}.key")
                    } else {
                        format!("{prefix}.{key_label}.key")
                    };
                    let val_path = if prefix.is_empty() {
                        key_label
                    } else {
                        format!("{prefix}.{key_label}")
                    };
                    self.walk_value_texts(k, &key_path, inherited_params, doc_hashes, out);
                    self.walk_value_texts(v, &val_path, inherited_params, doc_hashes, out);
                }
            }
            Value::Obj(fields) => {
                let default_sibling = find_sibling_numeric_params_in_fields(fields, None);

                for (name, field_val) in fields {
                    if name == "$type" || name == "$type_id" {
                        continue;
                    }
                    let field_specific = find_field_specific_numeric_params(fields, name);
                    let active_params: &[f64] = if !field_specific.is_empty() {
                        &field_specific
                    } else if !default_sibling.is_empty() {
                        &default_sibling
                    } else {
                        inherited_params
                    };
                    let child_path = if prefix.is_empty() {
                        name.clone()
                    } else {
                        format!("{prefix}.{name}")
                    };
                    self.walk_value_texts(field_val, &child_path, active_params, doc_hashes, out);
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

    fn resolve_hash_maybe_f64_params(
        &self,
        h64: u64,
        params: &[f64],
        doc_hashes: &mut BTreeSet<u64>,
    ) -> Option<String> {
        if h64 == 0 {
            return None;
        }
        let entry = self.textmap.get(h64)?;
        doc_hashes.insert(h64);
        let pix_skill = self.macro_tables.pix_air_skill_for_hash(h64);
        if !params.is_empty() && (entry.has_param || entry.text.contains('#')) {
            let spec = ParamSpec::SingleF64(params);
            Some(self.render_raw_internal(&entry.text, Some(&spec), pix_skill, doc_hashes))
        } else {
            Some(self.render_raw_internal(&entry.text, None, pix_skill, doc_hashes))
        }
    }
}

/// Extracts `u64 hash64` from either `Value::TextId` or non-empty `Value::Str`.
#[must_use]
pub fn value_to_text_hash64(val: &Value) -> Option<u64> {
    match val {
        Value::TextId { hash64, .. } => (*hash64 != 0).then_some(*hash64),
        Value::Str(key) => (!key.is_empty()).then(|| text_hash64(key)),
        _ => None,
    }
}

/// Extracts raw `FixPoint` `i64` values from a `Value::List`, single `Value::FixPoint`, or
/// struct-wrapped `FixPoint` (e.g. `Value`/`fixed` or `ILBattleAvatarSkill` structs).
#[must_use]
pub fn extract_fixpoints_from_value(val: &Value) -> Vec<i64> {
    match val {
        Value::FixPoint(raw) => vec![*raw],
        Value::List(items) => items.iter().filter_map(extract_single_fixpoint).collect(),
        Value::Obj(_) => extract_single_fixpoint(val).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Extracts numeric `f64` parameter values from a [`Value`], supporting:
/// - `Value::FixPoint` / `Value::List` of `FixPoint`
/// - `Value::Float` / `Value::List` of `Float`
/// - `Value::Int` / `Value::UInt` / `Value::List` of `Int`/`UInt`
/// - Struct-wrapped `FixPoint` (including `"Value"`/`"fixed"` wrappers and obfuscated structs like
///   `ILBattleAvatarSkill.ParamList` elements containing `FixPoint` fields).
#[must_use]
pub fn extract_numeric_params_from_value(val: &Value) -> Vec<f64> {
    match val {
        Value::FixPoint(raw) => vec![fixpoint_to_f64(*raw)],
        Value::Float(v) => vec![*v],
        Value::Int(v) => vec![*v as f64],
        Value::UInt(v) => vec![*v as f64],
        Value::List(items) => items
            .iter()
            .filter_map(extract_single_numeric_param)
            .collect(),
        Value::Obj(_) => extract_single_numeric_param(val).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Extracts `(min_params, max_params)` raw `FixPoint` vectors for struct-wrapped growth arrays
/// such as `ILBattleAvatarSkill.ParamList` (`[{"PEDFLGGDHDP": base, "NKAACMGNNPK": growth}]`)
/// evaluated at `level = 1` and `level = max_level` (defaults to `10` if `MaxLevel` is absent).
#[must_use]
pub fn extract_struct_fixpoint_growth_params(
    row: &Value,
    field: &str,
) -> Option<(Vec<i64>, Vec<i64>)> {
    let items = row.field(field)?.as_list()?;
    if items.is_empty() {
        return None;
    }
    let max_lv = row
        .field("MaxLevel")
        .and_then(Value::as_i64)
        .filter(|&v| v > 0)
        .unwrap_or(10);
    let growth_steps = (max_lv - 1) as f64;
    let mut mins = Vec::with_capacity(items.len());
    let mut maxs = Vec::with_capacity(items.len());
    for item in items {
        let fields = item.as_obj()?;
        let mut fps = fields.iter().filter_map(|(_, v)| v.as_fixpoint());
        let base_raw = fps.next()?;
        let base_f = fixpoint_to_f64(base_raw);
        let growth_f = fps.next().map_or(0.0, fixpoint_to_f64);
        mins.push(base_raw);
        maxs.push(f64_to_fixpoint_extended(base_f + growth_f * growth_steps));
    }
    Some((mins, maxs))
}

/// Discovers sibling numeric parameters on a `Value::Obj` row across all 5 HSR parameter
/// representations:
/// (a) `FixPoint[]`, (b) `Float[]`, (c) `Int[]` & scalar `Int`/`Float`, (d) struct-wrapped
/// `FixPoint[]`, and (e) named `ParamList_*` fields.
#[must_use]
pub fn find_sibling_numeric_params(row: &Value) -> Vec<f64> {
    let Some(fields) = row.as_obj() else {
        return Vec::new();
    };
    find_sibling_numeric_params_in_fields(fields, None)
}

/// Field-aware variant of [`find_sibling_numeric_params`] that prefers named `ParamList_<suffix>`
/// and paired parameter fields matching `text_field`.
#[must_use]
pub fn find_sibling_numeric_params_for_field(row: &Value, text_field: &str) -> Vec<f64> {
    let Some(fields) = row.as_obj() else {
        return Vec::new();
    };
    find_sibling_numeric_params_in_fields(fields, Some(text_field))
}

fn extract_single_fixpoint(val: &Value) -> Option<i64> {
    match val {
        Value::FixPoint(raw) => Some(*raw),
        Value::Obj(fields) => val
            .field("Value")
            .or_else(|| val.field("fixed"))
            .and_then(Value::as_fixpoint)
            .or_else(|| fields.iter().find_map(|(_, v)| v.as_fixpoint())),
        _ => None,
    }
}

fn extract_single_numeric_param(val: &Value) -> Option<f64> {
    match val {
        Value::FixPoint(raw) => Some(fixpoint_to_f64(*raw)),
        Value::Float(v) => Some(*v),
        Value::Int(v) => Some(*v as f64),
        Value::UInt(v) => Some(*v as f64),
        Value::Obj(fields) => {
            if let Some(wrapped) = val.field("Value").or_else(|| val.field("fixed")) {
                match wrapped {
                    Value::FixPoint(raw) => return Some(fixpoint_to_f64(*raw)),
                    Value::Float(v) => return Some(*v),
                    Value::Int(v) => return Some(*v as f64),
                    Value::UInt(v) => return Some(*v as f64),
                    _ => {}
                }
            }
            fields
                .iter()
                .find_map(|(_, v)| v.as_fixpoint().map(fixpoint_to_f64))
        }
        _ => None,
    }
}

fn find_field_specific_numeric_params(fields: &[(String, Value)], text_field: &str) -> Vec<f64> {
    // 1. Suffix-matched named `ParamList_<suffix>` / `Params_<suffix>` / `Param_<suffix>`
    if let Some((_, suffix)) = text_field.split_once('_')
        && !suffix.is_empty()
    {
        for prefix in ["ParamList_", "Params_", "Param_"] {
            let candidate = format!("{prefix}{suffix}");
            if let Some((_, val)) = fields.iter().find(|(name, _)| name == &candidate) {
                let nums = extract_numeric_params_from_value(val);
                if !nums.is_empty() {
                    return nums;
                }
            }
        }
    }

    // 2. Domain-specific paired field names
    let paired_candidates: &[&str] = if text_field.starts_with("Simple") {
        &["SimpleParamList"]
    } else if text_field.starts_with("Extra") {
        &["ExtraDescParamList"]
    } else if text_field.contains("TraitRemark") || text_field.contains("Remark") {
        &["TraitRemarkParamList"]
    } else if text_field.contains("Property") {
        &["PropertyParamList", "PropertyParam"]
    } else if text_field.contains("Ability") {
        &["AbilityParamList"]
    } else if text_field.contains("Consumable") {
        &["ConsumableParamList"]
    } else if text_field.contains("Skill") {
        &["SkillParamList", "SkillParams"]
    } else if text_field.contains("Effect") {
        &["EffectParamList", "EffectParam"]
    } else {
        &[]
    };
    for &candidate in paired_candidates {
        if let Some((_, val)) = fields.iter().find(|(name, _)| name == candidate) {
            let nums = extract_numeric_params_from_value(val);
            if !nums.is_empty() {
                return nums;
            }
        }
    }

    // 3. Numbered suffix pairing (e.g. `EffectDescParam1` -> `ParamValue1` in `RogueNousDiceBranch`)
    if let Some(last_byte) = text_field.as_bytes().last().copied()
        && last_byte.is_ascii_digit()
        && last_byte != b'0'
    {
        let digit = char::from(last_byte);
        let candidate = format!("ParamValue{digit}");
        if let Some((_, val)) = fields.iter().find(|(name, _)| name == &candidate) {
            let nums = extract_numeric_params_from_value(val);
            if !nums.is_empty() {
                return nums;
            }
        }
    }

    Vec::new()
}

fn find_sibling_numeric_params_in_fields(
    fields: &[(String, Value)],
    text_field: Option<&str>,
) -> Vec<f64> {
    // 1. Field-specific named pairing (representation e)
    if let Some(tf) = text_field {
        let specific = find_field_specific_numeric_params(fields, tf);
        if !specific.is_empty() {
            return specific;
        }
    }

    // 2. Well-known preferred list/param field names (representations a, b, c, d, e)
    for &preferred in PREFERRED_PARAM_FIELDS {
        if let Some((_, val)) = fields.iter().find(|(name, _)| name == preferred) {
            let nums = extract_numeric_params_from_value(val);
            if !nums.is_empty() {
                return nums;
            }
        }
    }
    for (name, val) in fields {
        if name.starts_with("ParamList_") {
            let nums = extract_numeric_params_from_value(val);
            if !nums.is_empty() {
                return nums;
            }
        }
    }

    // 3. Numbered & single scalar parameter fields (representation c)
    for group in SCALAR_PARAM_GROUPS {
        let mut collected = Vec::new();
        for &scalar_name in *group {
            if let Some((_, val)) = fields.iter().find(|(name, _)| name == scalar_name)
                && let Some(n) = extract_single_numeric_param(val)
            {
                collected.push(n);
            } else {
                break;
            }
        }
        if !collected.is_empty() {
            return collected;
        }
    }
    for &scalar_name in SINGLE_SCALAR_PARAM_FIELDS {
        if let Some((_, val)) = fields.iter().find(|(name, _)| name == scalar_name)
            && let Some(n) = extract_single_numeric_param(val)
        {
            return vec![n];
        }
    }

    // 4a. Structural fallback: any non-empty FixPoint[] or struct-wrapped FixPoint[] list
    for (_, val) in fields {
        if let Value::List(items) = val
            && !items.is_empty()
            && items.iter().all(|v| extract_single_fixpoint(v).is_some())
        {
            return items
                .iter()
                .filter_map(extract_single_fixpoint)
                .map(fixpoint_to_f64)
                .collect();
        }
    }

    // 4b. Structural fallback: Float[] (excluding geometry/color/UI-layout arrays like *Offset)
    for (name, val) in fields {
        if is_float_non_param_field(name) {
            continue;
        }
        if let Value::List(items) = val
            && !items.is_empty()
            && items.iter().all(|v| matches!(v, Value::Float(_)))
        {
            return items.iter().filter_map(Value::as_f64).collect();
        }
    }

    // 4c. Structural fallback: Int[]/UInt[] ONLY when named *Param* or an obfuscated MiHoYo field
    //     (all ASCII uppercase 8..=16 chars like `PBLPLDJKPEI`), avoiding ID lists like `SkillList`.
    for (name, val) in fields {
        if !(name.to_ascii_lowercase().contains("param") || is_obfuscated_ident(name)) {
            continue;
        }
        if let Value::List(items) = val
            && !items.is_empty()
            && items
                .iter()
                .all(|v| matches!(v, Value::Int(_) | Value::UInt(_)))
        {
            return items
                .iter()
                .filter_map(extract_single_numeric_param)
                .collect();
        }
    }

    Vec::new()
}

fn is_float_non_param_field(name: &str) -> bool {
    FLOAT_NON_PARAM_FRAGMENTS
        .iter()
        .any(|frag| name.contains(frag))
}

fn is_obfuscated_ident(name: &str) -> bool {
    (8..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_uppercase())
}

/// Pre-indexed `ExcelOutput` lookup tables backing dynamic `#{...}` macros and semantic XML tags
/// (`<gridfightinfo>`, `<property>`).
#[derive(Debug, Default)]
pub(crate) struct MacroTables {
    /// `AvatarSeriesSkill`: `(SkillID, Level) -> RelateAvatarIDList`.
    series_relate: HashMap<(u32, u32), Vec<u32>>,
    /// `AvatarSeriesSkill`: `(AvatarID, Level) -> SkillID`.
    series_avatar_skill: HashMap<(u32, u32), u32>,
    /// `AvatarConfig` (+ `LD`): `AvatarID -> AvatarName.hash64`.
    avatar_names: HashMap<u32, u64>,
    /// Canonical Trailblazer hero deduplication (`8010 -> 8009`, `8002 -> 8001`, etc.).
    hero_canonical: HashMap<u32, u32>,
    /// `AvatarSkillConfig` (+ `LD`): `(SkillID, Level) -> (SkillDesc.hash64, ParamList)`.
    avatar_skills: HashMap<(u32, u32), (u64, Vec<i64>)>,
    /// `RoguePersonaRoomCompType`: `id -> name.hash64`.
    room_comp_types: HashMap<u32, u64>,
    /// `RoguePersonaRoomAttribute`: `id -> name.hash64`.
    room_attributes: HashMap<u32, u64>,
    /// `RogueTournMiracle`/`RogueMiracle`/`RogueMagicMiracle` -> `*Display.MiracleName.hash64`.
    miracle_names: HashMap<u32, u64>,
    /// `RogueTournKeyword`/`RogueKeyword` -> keyword name `hash64`.
    keyword_names: HashMap<u32, u64>,
    /// `PixAirEquipLevelConfig`: `skill_id -> sorted level stat rows`.
    pix_air_by_skill: HashMap<u32, Vec<PixAirLevelStats>>,
    /// `PixAirEquipEnchantConfig`: `enchant_skill_id -> equip_id`.
    pix_air_enchant_equip: HashMap<u32, u32>,
    /// `PixAirEquipLevelConfig`: `equip_id -> sorted level stat rows` (enemy fallback `skill_id / 100`).
    pix_air_by_equip: HashMap<u32, Vec<PixAirLevelStats>>,
    /// `PixAirSkillConfig`: `Desc.hash64 -> skill_id` (automatic context detection).
    pix_air_desc_to_skill: HashMap<u64, u32>,
    /// `GridFightItems`: `ID -> ItemName.hash64`.
    gridfight_items: HashMap<u32, u64>,
    /// `ItemConfig` (+ `LD`): `ID -> ItemName.hash64` (fallback for `gridfightinfo type=item`).
    item_names: HashMap<u32, u64>,
    /// `GridFightRoleBasicInfo`: `ID -> AvatarID`.
    gridfight_role_avatar: HashMap<u32, u32>,
    /// `GridFightRolePropertyConfig`: `PropertyType -> PropertyName.hash64`.
    gridfight_property_names: HashMap<i64, u64>,
    /// `AvatarPropertyConfig`: `PropertyType -> PropertyName.hash64` (fallback).
    avatar_property_names: HashMap<i64, u64>,
}

#[derive(Debug, Clone)]
struct PixAirLevelStats {
    equip_id: u32,
    equip_level: u32,
    damage_power: Option<f64>,
    shield_power: Option<f64>,
    burn_power: Option<f64>,
    multi_power: Option<f64>,
    haste_power: Option<f64>,
    charge_power: Option<f64>,
    jam_power: Option<f64>,
    cool_down: Option<f64>,
}

impl PixAirLevelStats {
    fn from_row(row: &Value) -> Option<Self> {
        let equip_id = row
            .field("EquipID")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())?;
        let equip_level = row
            .field("EquipLevel")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1);
        let read_fp = |field: &str| row.field(field).and_then(extract_single_numeric_param);
        Some(Self {
            equip_id,
            equip_level,
            damage_power: read_fp("DamagePower"),
            shield_power: read_fp("ShieldPower"),
            burn_power: read_fp("BurnPower"),
            multi_power: read_fp("MultiPower"),
            haste_power: read_fp("HastePower"),
            charge_power: read_fp("ChargePower"),
            jam_power: read_fp("JamPower"),
            cool_down: read_fp("CoolDown"),
        })
    }

    fn field_value(&self, field: &str) -> Option<f64> {
        match field {
            "DamagePower" => self.damage_power,
            "ShieldPower" => self.shield_power,
            "BurnPower" => self.burn_power,
            "MultiPower" => self.multi_power,
            "HastePower" => self.haste_power,
            "ChargePower" => self.charge_power,
            "JamPower" => self.jam_power,
            "CoolDown" => self.cool_down,
            _ => None,
        }
    }

    fn is_known_field(field: &str) -> bool {
        matches!(
            field,
            "DamagePower"
                | "ShieldPower"
                | "BurnPower"
                | "MultiPower"
                | "HastePower"
                | "ChargePower"
                | "JamPower"
                | "CoolDown"
        )
    }
}

impl MacroTables {
    fn build(repo: &GameDataRepo<'_>) -> Self {
        let mut tables = Self::default();
        tables.build_avatar_and_series(repo);
        tables.build_rogue_room_and_miracle_tables(repo);
        tables.build_rogue_keyword_tables(repo);
        tables.build_pix_air_tables(repo);
        tables.build_gridfight_and_property_tables(repo);
        tables
    }

    fn build_avatar_and_series(&mut self, repo: &GameDataRepo<'_>) {
        // AvatarConfig (+ LD)
        for row in repo.rows_with_ld("AvatarConfig") {
            let Some(aid) = row
                .field("AvatarID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            else {
                continue;
            };
            if let Some(h64) = row.field("AvatarName").and_then(value_to_text_hash64) {
                self.avatar_names.insert(aid, h64);
            }
        }

        // Canonical Trailblazer hero deduplication (8001/8002, ..., 8009/8010, etc.)
        let mut hero_ids: HashSet<u32> = HashSet::new();
        for row in repo.rows("MultiplePathAvatarConfig") {
            if let Some(aid) = row
                .field("AvatarID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            {
                hero_ids.insert(aid);
            }
        }
        for &aid in self.avatar_names.keys() {
            if (8000..9000).contains(&aid) {
                hero_ids.insert(aid);
            }
        }
        for &aid in &hero_ids {
            if aid % 2 == 0 && aid > 0 && hero_ids.contains(&(aid - 1)) {
                self.hero_canonical.insert(aid, aid - 1);
            } else {
                self.hero_canonical.insert(aid, aid);
            }
        }

        // AvatarSeriesSkill
        for row in repo.rows_with_ld("AvatarSeriesSkill") {
            let Some(skill_id) = row
                .field("SkillID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            else {
                continue;
            };
            let level = row
                .field("Level")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(1);
            if let Some(aid) = row
                .field("AvatarID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            {
                self.series_avatar_skill.insert((aid, level), skill_id);
            }
            if let Some(list) = row.field("RelateAvatarIDList").and_then(Value::as_list) {
                let ids: Vec<u32> = list
                    .iter()
                    .filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
                    .collect();
                if !ids.is_empty() {
                    self.series_relate.insert((skill_id, level), ids);
                }
            }
        }

        // AvatarSkillConfig (+ LD)
        for row in repo.rows_with_ld("AvatarSkillConfig") {
            let Some(skill_id) = row
                .field("SkillID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            else {
                continue;
            };
            let level = row
                .field("Level")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(1);
            let Some(desc_h64) = row.field("SkillDesc").and_then(value_to_text_hash64) else {
                continue;
            };
            let params = row
                .field("ParamList")
                .map(extract_fixpoints_from_value)
                .unwrap_or_default();
            self.avatar_skills
                .insert((skill_id, level), (desc_h64, params));
        }
    }

    fn build_rogue_room_and_miracle_tables(&mut self, repo: &GameDataRepo<'_>) {
        // RoguePersonaRoomCompType (obfuscated v4.7 fields + structural fallback)
        for row in repo.rows("RoguePersonaRoomCompType") {
            let id = row
                .field("LLICIMBCNPF")
                .and_then(Value::as_u64)
                .or_else(|| first_uint_field(row))
                .and_then(|v| u32::try_from(v).ok());
            let name_h64 = row
                .field("BAAOGIMCALN")
                .and_then(value_to_text_hash64)
                .or_else(|| first_text_id_field(row));
            if let (Some(id), Some(h64)) = (id, name_h64) {
                self.room_comp_types.insert(id, h64);
            }
        }

        // RoguePersonaRoomAttribute (obfuscated v4.7 fields + structural fallback)
        for row in repo.rows("RoguePersonaRoomAttribute") {
            let id = row
                .field("HHPFKDEBMGP")
                .and_then(Value::as_u64)
                .or_else(|| first_uint_field(row))
                .and_then(|v| u32::try_from(v).ok());
            let name_h64 = row
                .field("MJOOFPBABEA")
                .and_then(value_to_text_hash64)
                .or_else(|| first_text_id_field(row));
            if let (Some(id), Some(h64)) = (id, name_h64) {
                self.room_attributes.insert(id, h64);
            }
        }

        // Miracle displays (RogueMiracleDisplay + RogueTournMiracleDisplay)
        let mut miracle_displays: HashMap<u32, u64> = HashMap::new();
        for stem in ["RogueMiracleDisplay", "RogueTournMiracleDisplay"] {
            for row in repo.rows(stem) {
                let Some(did) = row
                    .field("MiracleDisplayID")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                else {
                    continue;
                };
                if let Some(h64) = row.field("MiracleName").and_then(value_to_text_hash64) {
                    miracle_displays.insert(did, h64);
                }
            }
        }
        // Also allow direct lookup by display ID as lowest-priority fallback
        for (&did, &h64) in &miracle_displays {
            self.miracle_names.entry(did).or_insert(h64);
        }
        for stem in ["RogueMiracle", "RogueMagicMiracle", "RogueTournMiracle"] {
            for row in repo.rows(stem) {
                let Some(mid) = row
                    .field("MiracleID")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                else {
                    continue;
                };
                if let Some(did) = row
                    .field("MiracleDisplayID")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    && let Some(&h64) = miracle_displays.get(&did)
                {
                    self.miracle_names.insert(mid, h64);
                }
            }
        }
    }

    fn build_rogue_keyword_tables(&mut self, repo: &GameDataRepo<'_>) {
        // Keywords (proactive for v4.8+): RogueTournKeyword / RogueKeyword
        let mut extra_effect_names: HashMap<u32, u64> = HashMap::new();
        for row in repo.rows_with_ld("ExtraEffectConfig") {
            if let Some(eid) = row
                .field("ExtraEffectID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                && let Some(h64) = row.field("ExtraEffectName").and_then(value_to_text_hash64)
            {
                extra_effect_names.insert(eid, h64);
            }
        }
        let mut maze_buff_names: HashMap<u32, u64> = HashMap::new();
        for stem in ["MazeBuff", "RogueTournMazeBuff"] {
            for row in repo.rows(stem) {
                if let Some(bid) = row
                    .field("ID")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    && let Some(h64) = row.field("BuffName").and_then(value_to_text_hash64)
                {
                    maze_buff_names.entry(bid).or_insert(h64);
                }
            }
        }
        for stem in ["RogueKeyword", "RogueTournKeyword"] {
            for row in repo.rows(stem) {
                let Some(kid) = row
                    .field("KeywordID")
                    .and_then(Value::as_u64)
                    .or_else(|| first_uint_field(row))
                    .and_then(|v| u32::try_from(v).ok())
                else {
                    continue;
                };
                let direct = row
                    .field("KeywordName")
                    .and_then(value_to_text_hash64)
                    .or_else(|| first_text_id_field(row));
                let via_extra = row
                    .field("KeywordExtraEffect")
                    .or_else(|| row.field("ExtraEffect"))
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .and_then(|eid| extra_effect_names.get(&eid).copied());
                let via_buff = row
                    .field("MazeBuffID")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .and_then(|bid| maze_buff_names.get(&bid).copied());
                if let Some(h64) = direct.or(via_extra).or(via_buff) {
                    self.keyword_names.insert(kid, h64);
                }
            }
        }
    }

    fn build_pix_air_tables(&mut self, repo: &GameDataRepo<'_>) {
        for row in repo.rows("PixAirEquipLevelConfig") {
            let Some(stats) = PixAirLevelStats::from_row(row) else {
                continue;
            };
            self.pix_air_by_equip
                .entry(stats.equip_id)
                .or_default()
                .push(stats.clone());
            if let Some(skill_list) = row.field("SkillList").and_then(Value::as_list) {
                for sv in skill_list {
                    if let Some(sid) = sv.as_u64().and_then(|v| u32::try_from(v).ok()) {
                        self.pix_air_by_skill
                            .entry(sid)
                            .or_default()
                            .push(stats.clone());
                    }
                }
            }
        }
        for vec in self.pix_air_by_equip.values_mut() {
            vec.sort_by_key(|s| (s.equip_id, s.equip_level));
        }
        for vec in self.pix_air_by_skill.values_mut() {
            vec.sort_by_key(|s| (s.equip_id, s.equip_level));
        }
        let mut enchant_pairs: Vec<(u32, u32)> = Vec::new();
        for row in repo.rows("PixAirEquipEnchantConfig") {
            let Some(equip_id) = row
                .field("EquipID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            else {
                continue;
            };
            if let Some(skill_list) = row.field("SkillList").and_then(Value::as_list) {
                for sv in skill_list {
                    if let Some(sid) = sv.as_u64().and_then(|v| u32::try_from(v).ok()) {
                        enchant_pairs.push((equip_id, sid));
                    }
                }
            }
        }
        enchant_pairs.sort_unstable();
        for (equip_id, sid) in enchant_pairs {
            self.pix_air_enchant_equip.entry(sid).or_insert(equip_id);
        }
        for row in repo.rows("PixAirSkillConfig") {
            if let Some(sid) = row
                .field("ID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                && let Some(desc_h64) = row.field("Desc").and_then(value_to_text_hash64)
            {
                self.pix_air_desc_to_skill.entry(desc_h64).or_insert(sid);
            }
        }
    }

    fn build_gridfight_and_property_tables(&mut self, repo: &GameDataRepo<'_>) {
        for row in repo.rows("GridFightItems") {
            if let Some(id) = row
                .field("ID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                && let Some(h64) = row.field("ItemName").and_then(value_to_text_hash64)
            {
                self.gridfight_items.insert(id, h64);
            }
        }
        for row in repo.rows_with_ld("ItemConfig") {
            if let Some(id) = row
                .field("ID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                && let Some(h64) = row.field("ItemName").and_then(value_to_text_hash64)
            {
                self.item_names.entry(id).or_insert(h64);
            }
        }
        for row in repo.rows("GridFightRoleBasicInfo") {
            if let Some(id) = row
                .field("ID")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                && let Some(aid) = row
                    .field("AvatarID")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
            {
                self.gridfight_role_avatar.insert(id, aid);
            }
        }
        for row in repo.rows("GridFightRolePropertyConfig") {
            if let Some(pt) = row.field("PropertyType").and_then(Value::as_i64)
                && let Some(h64) = row.field("PropertyName").and_then(value_to_text_hash64)
            {
                self.gridfight_property_names.insert(pt, h64);
            }
        }
        for row in repo.rows("AvatarPropertyConfig") {
            if let Some(pt) = row.field("PropertyType").and_then(Value::as_i64)
                && let Some(h64) = row.field("PropertyName").and_then(value_to_text_hash64)
            {
                self.avatar_property_names.insert(pt, h64);
            }
        }
    }

    pub(crate) fn format_pix_air_field(&self, skill_id: u32, field: &str) -> Option<String> {
        let stats_slice = self
            .pix_air_by_skill
            .get(&skill_id)
            .or_else(|| {
                self.pix_air_enchant_equip
                    .get(&skill_id)
                    .and_then(|eid| self.pix_air_by_equip.get(eid))
            })
            .or_else(|| self.pix_air_by_equip.get(&(skill_id / 100)))?;
        let mut formatted = Vec::with_capacity(stats_slice.len());
        for stats in stats_slice {
            if let Some(val) = stats.field_value(field) {
                formatted.push(format_pix_air_number(val));
            }
        }
        if formatted.is_empty() {
            // In HSR's FCO bitmask encoding, zero-valued FixPoint stat fields on
            // `PixAirEquipLevelConfig` are omitted on the wire (C# default = 0).
            return PixAirLevelStats::is_known_field(field).then(|| "0".to_owned());
        }
        if formatted.iter().all(|s| s == &formatted[0]) {
            Some(formatted.swap_remove(0))
        } else {
            Some(formatted.join("/"))
        }
    }

    pub(crate) fn pix_air_skill_for_hash(&self, h64: u64) -> Option<u32> {
        self.pix_air_desc_to_skill.get(&h64).copied()
    }
}

fn format_pix_air_number(val: f64) -> String {
    let rounded = val.round();
    if (val - rounded).abs() < 1e-4 {
        let clean = if rounded == 0.0 { 0.0 } else { rounded };
        format!("{clean:.0}")
    } else {
        let s = format!("{val:.1}");
        if s == "-0.0" { "0.0".to_owned() } else { s }
    }
}

fn first_uint_field(row: &Value) -> Option<u64> {
    row.as_obj()?.iter().find_map(|(k, v)| {
        (k != "$type" && k != "$type_id")
            .then(|| v.as_u64())
            .flatten()
    })
}

fn first_text_id_field(row: &Value) -> Option<u64> {
    row.as_obj()?.iter().find_map(|(_, v)| match v {
        Value::TextId { hash64, .. } if *hash64 != 0 => Some(*hash64),
        _ => None,
    })
}

/// Maps all 20 v4.7 `RPG.GameCore.AvatarPropertyType` names observed in `<property type=...>` tags
/// (plus common base properties and numeric fallback) to their `PropertyType` enum IDs.
pub(crate) fn avatar_property_type_id(type_name: &str) -> Option<i64> {
    let trimmed = type_name.trim();
    if let Ok(n) = trimmed.parse::<i64>() {
        return Some(n);
    }
    match trimmed {
        "MaxHP" => Some(1),
        "Attack" => Some(2),
        "Defence" => Some(3),
        "Speed" => Some(4),
        "CriticalChance" => Some(5),
        "CriticalDamage" => Some(6),
        "HealRatio" => Some(7),
        "StanceBreakAddedRatio" => Some(8),
        "SPRatio" => Some(9),
        "StatusProbability" => Some(10),
        "StatusResistance" => Some(11),
        "BreakDamageAddedRatio" => Some(58),
        "ExtraHPAddedRatio1" => Some(1009),
        "ExtraHealAddedRatio" => Some(1013),
        "ExtraAllDamageTypeAddedRatio1" => Some(1014),
        "ExtraAllDamageReduce" => Some(1018),
        "ExtraShieldAddedRatio" => Some(1019),
        "ExtraSpeedAddedRatio1" => Some(1020),
        "ExtraLuckChance" => Some(1024),
        "ExtraLuckDamage" => Some(1025),
        "ExtraFrontPowerAddedRatio1" => Some(1027),
        "ExtraBackPowerAddedRatio1" => Some(1030),
        "ExtraUltraDamageAddedRatio1" => Some(1032),
        "ExtraInsertDamageAddedRatio1" => Some(1035),
        "ExtraDOTDamageAddedRatio1" => Some(1038),
        "ExtraInitSP" => Some(1045),
        "ExtraElementDamageAddedRatio1" => Some(1046),
        "ExtraQuantumResonance" => Some(1052),
        "ExtraElationDamageAddedRatio1" => Some(1062),
        "ExtraHeight" => Some(1063),
        "ExtraComboRate" => Some(1064),
        _ => None,
    }
}

struct TextJoinMaps {
    joins: HashMap<i64, Vec<u64>>,
    defaults: HashMap<u32, String>,
    default_hashes: HashMap<u32, u64>,
}

fn build_text_joins(repo: &GameDataRepo<'_>, textmap: &TextMap) -> TextJoinMaps {
    build_text_joins_from_rows(
        repo.rows("TextJoinItem"),
        repo.rows("TextJoinConfig"),
        textmap,
    )
}

fn build_text_joins_from_rows(
    item_rows: &[Value],
    config_rows: &[Value],
    textmap: &TextMap,
) -> TextJoinMaps {
    let mut item_hashes: HashMap<i64, u64> = HashMap::new();
    for row in item_rows {
        let Some(item_id) = row.field("TextJoinItemID").and_then(Value::as_i64) else {
            continue;
        };
        if let Some(h64) = row.field("TextJoinText").and_then(value_to_text_hash64) {
            item_hashes.insert(item_id, h64);
        }
    }

    let mut text_joins: HashMap<i64, Vec<u64>> = HashMap::new();
    let mut defaults: HashMap<u32, String> = HashMap::new();
    let mut default_hashes: HashMap<u32, u64> = HashMap::new();

    for row in config_rows {
        let Some(join_id) = row.field("TextJoinID").and_then(Value::as_i64) else {
            continue;
        };
        let mut hashes = Vec::new();
        if let Some(default_item) = row.field("DefaultItem").and_then(Value::as_i64)
            && default_item != 0
            && let Some(&h64) = item_hashes.get(&default_item)
        {
            hashes.push(h64);
        }
        if let Some(items) = row.field("TextJoinItemList").and_then(Value::as_list) {
            for item_val in items {
                if let Some(item_id) = item_val.as_i64()
                    && let Some(&h64) = item_hashes.get(&item_id)
                    && !hashes.contains(&h64)
                {
                    hashes.push(h64);
                }
            }
        }
        if let Ok(join_u32) = u32::try_from(join_id)
            && let Some((h64, raw_text)) = hashes
                .iter()
                .copied()
                .find_map(|h64| textmap.get_text(h64).map(|text| (h64, text)))
        {
            defaults.insert(join_u32, raw_text.to_owned());
            default_hashes.insert(join_u32, h64);
        }
        if !hashes.is_empty() {
            text_joins.insert(join_id, hashes);
        }
    }

    TextJoinMaps {
        joins: text_joins,
        defaults,
        default_hashes,
    }
}

/// [`TextLookup`] adapter over [`TextMap`] that records every transitively hit `hash64`.
struct TrackingTextLookup<'a> {
    textmap: &'a TextMap,
    recorded: RefCell<Vec<u64>>,
}

impl<'a> TrackingTextLookup<'a> {
    const fn new(textmap: &'a TextMap) -> Self {
        Self {
            textmap,
            recorded: RefCell::new(Vec::new()),
        }
    }

    fn into_recorded(self) -> Vec<u64> {
        self.recorded.into_inner()
    }
}

impl TextLookup for TrackingTextLookup<'_> {
    fn lookup_hash64(&self, hash64: u64) -> Option<Cow<'_, str>> {
        if hash64 == 0 {
            return None;
        }
        let text = self.textmap.get_text(hash64)?;
        self.recorded.borrow_mut().push(hash64);
        Some(Cow::Borrowed(text))
    }
}

/// [`TextJoinLookup`] adapter that records the resolved default `hash64` whenever `{TEXTJOIN#N}`
/// expands.
struct TrackingTextJoinLookup<'a> {
    defaults: &'a HashMap<u32, String>,
    default_hashes: &'a HashMap<u32, u64>,
    recorded: RefCell<Vec<u64>>,
}

impl<'a> TrackingTextJoinLookup<'a> {
    const fn new(
        defaults: &'a HashMap<u32, String>,
        default_hashes: &'a HashMap<u32, u64>,
    ) -> Self {
        Self {
            defaults,
            default_hashes,
            recorded: RefCell::new(Vec::new()),
        }
    }

    fn into_recorded(self) -> Vec<u64> {
        self.recorded.into_inner()
    }
}

impl TextJoinLookup for TrackingTextJoinLookup<'_> {
    fn lookup_text_join(&self, id: u32) -> Option<Cow<'_, str>> {
        let text = self.defaults.get(&id)?;
        if let Some(&h64) = self.default_hashes.get(&id) {
            self.recorded.borrow_mut().push(h64);
        }
        Some(Cow::Borrowed(text.as_str()))
    }
}

/// [`DynamicMacroLookup`] adapter backed by [`LangContext`]'s pre-indexed [`MacroTables`] and
/// [`TextMap`], recording every transitively read `hash64` into `recorded`.
struct TrackingMacroLookup<'a> {
    ctx: &'a LangContext<'a>,
    pix_air_skill_id: Option<u32>,
    recorded: RefCell<Vec<u64>>,
}

impl<'a> TrackingMacroLookup<'a> {
    const fn new(ctx: &'a LangContext<'a>, pix_air_skill_id: Option<u32>) -> Self {
        Self {
            ctx,
            pix_air_skill_id,
            recorded: RefCell::new(Vec::new()),
        }
    }

    fn into_recorded(self) -> Vec<u64> {
        self.recorded.into_inner()
    }

    fn resolve_nested_hash(&self, h64: u64, params: Option<ParamSpec<'_>>) -> Option<String> {
        if h64 == 0 {
            return None;
        }
        let raw = self.ctx.textmap.get_text(h64)?;
        self.recorded.borrow_mut().push(h64);
        Some(self.render_nested_raw(raw, params))
    }

    fn render_nested_raw(&self, raw: &str, params: Option<ParamSpec<'_>>) -> String {
        let text_lookup = TrackingTextLookup::new(self.ctx.textmap);
        let join_lookup = TrackingTextJoinLookup::new(
            &self.ctx.text_join_defaults,
            &self.ctx.text_join_default_hashes,
        );
        let renderer = TextRenderer::new(self.ctx.render_options.clone())
            .with_text_lookup(&text_lookup)
            .with_text_join_lookup(&join_lookup);
        let output = match params {
            Some(spec) => renderer.render_with_params(raw, spec),
            None => renderer.render(raw),
        };
        let mut rec = self.recorded.borrow_mut();
        rec.extend(text_lookup.into_recorded());
        rec.extend(join_lookup.into_recorded());
        output
    }

    fn resolve_series_ref_skill_desc(&self, args: &str) -> Option<String> {
        let mut parts = args.split(',');
        let fmt_key = parts.next()?.trim();
        let skill_id = parts.next()?.trim().parse::<u32>().ok()?;
        let level = parts.next()?.trim().parse::<u32>().ok()?;
        if fmt_key.is_empty() {
            return None;
        }

        let relate_ids = self
            .ctx
            .macro_tables
            .series_relate
            .get(&(skill_id, level))?;
        let fmt_h64 = text_hash64(fmt_key);
        let fmt_raw = self.ctx.textmap.get_text(fmt_h64)?;
        self.recorded.borrow_mut().push(fmt_h64);

        let mut seen_canonical: HashSet<u32> = HashSet::with_capacity(relate_ids.len());
        let mut lines: Vec<String> = Vec::with_capacity(relate_ids.len());

        for &aid in relate_ids {
            let canonical = self
                .ctx
                .macro_tables
                .hero_canonical
                .get(&aid)
                .copied()
                .unwrap_or(aid);
            if !seen_canonical.insert(canonical) {
                continue;
            }
            let Some(&target_skill_id) = self
                .ctx
                .macro_tables
                .series_avatar_skill
                .get(&(aid, level))
                .or_else(|| {
                    self.ctx
                        .macro_tables
                        .series_avatar_skill
                        .get(&(canonical, level))
                })
            else {
                continue;
            };
            let Some(&avatar_name_h64) = self
                .ctx
                .macro_tables
                .avatar_names
                .get(&aid)
                .or_else(|| self.ctx.macro_tables.avatar_names.get(&canonical))
            else {
                continue;
            };
            let Some((skill_desc_h64, skill_params)) = self
                .ctx
                .macro_tables
                .avatar_skills
                .get(&(target_skill_id, level))
            else {
                continue;
            };
            let Some(avatar_name) = self.resolve_nested_hash(avatar_name_h64, None) else {
                continue;
            };
            let skill_spec = (!skill_params.is_empty()).then_some(ParamSpec::Single(skill_params));
            let Some(skill_desc) = self.resolve_nested_hash(*skill_desc_h64, skill_spec) else {
                continue;
            };
            let strs = [avatar_name.as_str(), skill_desc.as_str()];
            let formatted = self.render_nested_raw(fmt_raw, Some(ParamSpec::SingleStrs(&strs)));
            if !formatted.is_empty() {
                lines.push(formatted);
            }
        }

        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

fn resolve_macro_u32_arg(args: &str, params: Option<&ParamSpec<'_>>) -> Option<u32> {
    let trimmed = args.trim();
    if let Some(idx_str) = trimmed.strip_prefix("excel_") {
        let k = idx_str.parse::<usize>().ok()?;
        let val = params?.get_f64(k.checked_sub(1)?)?;
        if val.is_finite() && val >= 0.0 {
            Some(val.round() as u32)
        } else {
            None
        }
    } else {
        trimmed.parse::<u32>().ok()
    }
}

impl DynamicMacroLookup for TrackingMacroLookup<'_> {
    fn resolve_hash_macro(
        &self,
        name: &str,
        args: &str,
        params: Option<&ParamSpec<'_>>,
    ) -> Option<String> {
        match name {
            "series_ref_skill_desc" => self.resolve_series_ref_skill_desc(args),
            "room_comp_type" => {
                let id = resolve_macro_u32_arg(args, params)?;
                let &h64 = self.ctx.macro_tables.room_comp_types.get(&id)?;
                self.resolve_nested_hash(h64, None)
            }
            "room_attribute" => {
                let id = resolve_macro_u32_arg(args, params)?;
                let &h64 = self.ctx.macro_tables.room_attributes.get(&id)?;
                self.resolve_nested_hash(h64, None)
            }
            "miracle" => {
                let id = resolve_macro_u32_arg(args, params)?;
                let &h64 = self.ctx.macro_tables.miracle_names.get(&id)?;
                self.resolve_nested_hash(h64, None)
            }
            "keyword" => {
                let id = resolve_macro_u32_arg(args, params)?;
                let &h64 = self.ctx.macro_tables.keyword_names.get(&id)?;
                self.resolve_nested_hash(h64, None)
            }
            "PixAir" => {
                let skill_id = self.pix_air_skill_id?;
                self.ctx
                    .macro_tables
                    .format_pix_air_field(skill_id, args.trim())
            }
            "gridfight_keep_win" => {
                let fmt_key = args.rsplit(',').next()?.trim();
                if fmt_key.is_empty() {
                    return None;
                }
                self.resolve_nested_hash(text_hash64(fmt_key), None)
            }
            "gblackboard" if args.trim() == "FruitBuffCount" => {
                let initial = params.and_then(|p| p.get_f64(0)).unwrap_or(1.0);
                Some(format!("{initial}"))
            }
            _ => None,
        }
    }

    fn resolve_xml_semantic_tag(&self, tag_name: &str, attrs: &str) -> Option<String> {
        match tag_name {
            "gridfightinfo" => {
                let kind = parse_xml_attr(attrs, "type")?;
                let id = parse_xml_attr(attrs, "id")?.trim().parse::<u32>().ok()?;
                if kind.eq_ignore_ascii_case("item") {
                    let &h64 = self
                        .ctx
                        .macro_tables
                        .gridfight_items
                        .get(&id)
                        .or_else(|| self.ctx.macro_tables.item_names.get(&id))?;
                    self.resolve_nested_hash(h64, None)
                } else if kind.eq_ignore_ascii_case("role") {
                    let avatar_id = self
                        .ctx
                        .macro_tables
                        .gridfight_role_avatar
                        .get(&id)
                        .copied()
                        .unwrap_or(id);
                    let &h64 = self.ctx.macro_tables.avatar_names.get(&avatar_id)?;
                    self.resolve_nested_hash(h64, None)
                } else {
                    None
                }
            }
            "property" => {
                let display = parse_xml_attr(attrs, "display")?;
                if display.eq_ignore_ascii_case("icon") {
                    return Some(String::new());
                }
                if display.eq_ignore_ascii_case("all") || display.eq_ignore_ascii_case("name") {
                    let prop_type = parse_xml_attr(attrs, "type")?;
                    let prop_id = avatar_property_type_id(prop_type)?;
                    let &h64 = self
                        .ctx
                        .macro_tables
                        .gridfight_property_names
                        .get(&prop_id)
                        .or_else(|| self.ctx.macro_tables.avatar_property_names.get(&prop_id))?;
                    self.resolve_nested_hash(h64, None)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsr_text::{GenderMode, stable_hash32};

    fn encode_uvarint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                out.push(b | 0x80);
            } else {
                out.push(b);
                break;
            }
        }
    }

    fn encode_svarint(v: i64, out: &mut Vec<u8>) {
        let zz = ((v << 1) ^ (v >> 63)) as u64;
        encode_uvarint(zz, out);
    }

    fn build_textmap(rows: &[(&str, &str)]) -> Result<TextMap, hsr_designdata::DecodeError> {
        let mut buf = Vec::new();
        encode_svarint(i64::try_from(rows.len()).unwrap_or(0), &mut buf);
        for &(key, text) in rows {
            encode_uvarint(0x03, &mut buf);
            encode_svarint(i64::from(stable_hash32(key)), &mut buf);
            encode_uvarint(text_hash64(key), &mut buf);
            encode_uvarint(text.len() as u64, &mut buf);
            buf.extend_from_slice(text.as_bytes());
        }
        TextMap::parse(&buf)
    }

    fn make_item_row(item_id: i64, key: &str) -> Value {
        Value::Obj(vec![
            ("TextJoinItemID".to_owned(), Value::Int(item_id)),
            (
                "TextJoinText".to_owned(),
                Value::TextId {
                    hash32: stable_hash32(key),
                    hash64: text_hash64(key),
                },
            ),
        ])
    }

    #[test]
    fn text_join_falls_back_to_first_item_when_default_missing_or_zero()
    -> Result<(), Box<dyn std::error::Error>> {
        let tm = build_textmap(&[
            ("TJ_FIRST", "Alpha"),
            ("TJ_SECOND", "Beta"),
            ("TJ_THIRD", "Gamma"),
        ])?;

        let item_rows = vec![
            make_item_row(100, "TJ_FIRST"),
            make_item_row(101, "TJ_SECOND"),
            make_item_row(102, "TJ_THIRD"),
        ];

        let config_rows = vec![
            // Explicit DefaultItem takes precedence over earlier TextJoinItemList items.
            Value::Obj(vec![
                ("TextJoinID".to_owned(), Value::Int(10)),
                ("DefaultItem".to_owned(), Value::Int(101)),
                (
                    "TextJoinItemList".to_owned(),
                    Value::List(vec![Value::Int(100), Value::Int(101)]),
                ),
            ]),
            // DefaultItem = 0 falls back to first resolved entry in TextJoinItemList.
            Value::Obj(vec![
                ("TextJoinID".to_owned(), Value::Int(46)),
                ("DefaultItem".to_owned(), Value::Int(0)),
                (
                    "TextJoinItemList".to_owned(),
                    Value::List(vec![Value::Int(100), Value::Int(102)]),
                ),
            ]),
            // Absent DefaultItem falls back to first resolved entry in TextJoinItemList.
            Value::Obj(vec![
                ("TextJoinID".to_owned(), Value::Int(71)),
                (
                    "TextJoinItemList".to_owned(),
                    Value::List(vec![Value::Int(102), Value::Int(100)]),
                ),
            ]),
            // Unknown DefaultItem (not in TextJoinItem) falls back to first resolved item.
            Value::Obj(vec![
                ("TextJoinID".to_owned(), Value::Int(74)),
                ("DefaultItem".to_owned(), Value::Int(999)),
                (
                    "TextJoinItemList".to_owned(),
                    Value::List(vec![Value::Int(998), Value::Int(101), Value::Int(100)]),
                ),
            ]),
        ];

        let maps = build_text_joins_from_rows(&item_rows, &config_rows, &tm);
        assert_eq!(maps.defaults.get(&10).map(String::as_str), Some("Beta"));
        assert_eq!(maps.defaults.get(&46).map(String::as_str), Some("Alpha"));
        assert_eq!(maps.defaults.get(&71).map(String::as_str), Some("Gamma"));
        assert_eq!(maps.defaults.get(&74).map(String::as_str), Some("Beta"));

        assert_eq!(maps.default_hashes.get(&46), Some(&text_hash64("TJ_FIRST")));
        assert_eq!(maps.default_hashes.get(&71), Some(&text_hash64("TJ_THIRD")));
        assert_eq!(
            maps.default_hashes.get(&74),
            Some(&text_hash64("TJ_SECOND"))
        );

        let text_lookup = TrackingTextLookup::new(&tm);
        let join_lookup = TrackingTextJoinLookup::new(&maps.defaults, &maps.default_hashes);
        let renderer = TextRenderer::new(RenderOptions {
            language: Language::En,
            nickname: None,
            gender: GenderMode::Both,
            keep_ruby: false,
        })
        .with_text_lookup(&text_lookup)
        .with_text_join_lookup(&join_lookup);
        let output = renderer.render("{TEXTJOIN#10}/{TEXTJOIN#46}/{TEXTJOIN#71}/{TEXTJOIN#74}");
        assert_eq!(output, "Beta/Alpha/Gamma/Beta");

        let recorded = join_lookup.into_recorded();
        assert!(recorded.contains(&text_hash64("TJ_FIRST")));
        assert!(recorded.contains(&text_hash64("TJ_SECOND")));
        assert!(recorded.contains(&text_hash64("TJ_THIRD")));
        Ok(())
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn numeric_params_all_five_representations_and_safety_guards() {
        use hsr_text::f64_to_fixpoint_standard;

        // (a) FixPoint[]
        let row_fp = Value::Obj(vec![(
            "ParamList".to_owned(),
            Value::List(vec![
                Value::FixPoint(f64_to_fixpoint_standard(0.5)),
                Value::FixPoint(f64_to_fixpoint_standard(3.0)),
            ]),
        )]);
        let p_fp = find_sibling_numeric_params(&row_fp);
        assert_eq!(p_fp.len(), 2);
        assert!((p_fp[0] - 0.5).abs() < 1e-6);
        assert!((p_fp[1] - 3.0).abs() < 1e-6);

        // (b) Float[] (named & obfuscated ALIDICNGLGL) + geometry exclusion (*Offset)
        let row_float = Value::Obj(vec![
            (
                "AvatarDropOffset".to_owned(),
                Value::List(vec![Value::Float(99.0)]),
            ),
            (
                "ALIDICNGLGL".to_owned(),
                Value::List(vec![Value::Float(3.5)]),
            ),
        ]);
        assert_eq!(find_sibling_numeric_params(&row_float), vec![3.5]);

        let row_only_offset = Value::Obj(vec![(
            "AvatarDropOffset".to_owned(),
            Value::List(vec![Value::Float(1.0), Value::Float(2.0)]),
        )]);
        assert_eq!(
            find_sibling_numeric_params(&row_only_offset),
            Vec::<f64>::new()
        );

        // (c) Int[] (named + obfuscated PBLPLDJKPEI) & scalar Int/Float + ID-list exclusion
        let row_int = Value::Obj(vec![
            (
                "SkillList".to_owned(),
                Value::List(vec![Value::Int(100_101)]),
            ),
            (
                "PBLPLDJKPEI".to_owned(),
                Value::List(vec![Value::Int(7), Value::Int(15)]),
            ),
        ]);
        assert_eq!(find_sibling_numeric_params(&row_int), vec![7.0, 15.0]);

        let row_id_list_only = Value::Obj(vec![
            (
                "RankIDList".to_owned(),
                Value::List(vec![Value::UInt(100_101)]),
            ),
            (
                "SkillList".to_owned(),
                Value::List(vec![Value::UInt(100_102)]),
            ),
        ]);
        assert_eq!(
            find_sibling_numeric_params(&row_id_list_only),
            Vec::<f64>::new()
        );

        let row_scalar_challenge =
            Value::Obj(vec![("ChallengeTargetParam1".to_owned(), Value::Int(10))]);
        assert_eq!(
            find_sibling_numeric_params(&row_scalar_challenge),
            vec![10.0]
        );

        let row_scalar_alley = Value::Obj(vec![
            ("Param1".to_owned(), Value::Int(5)),
            ("Param2".to_owned(), Value::Float(2.5)),
        ]);
        assert_eq!(
            find_sibling_numeric_params(&row_scalar_alley),
            vec![5.0, 2.5]
        );

        let row_scalar_target = Value::Obj(vec![("TargetParam".to_owned(), Value::Int(30_000))]);
        assert_eq!(
            find_sibling_numeric_params(&row_scalar_target),
            vec![30_000.0]
        );

        // (d) Struct-wrapped FixPoint[] (`ILBattleAvatarSkill`)
        let row_struct_fp = Value::Obj(vec![
            ("MaxLevel".to_owned(), Value::UInt(10)),
            (
                "ParamList".to_owned(),
                Value::List(vec![Value::Obj(vec![
                    (
                        "PEDFLGGDHDP".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(0.5)),
                    ),
                    (
                        "NKAACMGNNPK".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(0.1)),
                    ),
                ])]),
            ),
        ]);
        let p_struct = find_sibling_numeric_params(&row_struct_fp);
        assert_eq!(p_struct.len(), 1);
        assert!((p_struct[0] - 0.5).abs() < 1e-6);
        let growth = extract_struct_fixpoint_growth_params(&row_struct_fp, "ParamList");
        assert!(growth.is_some());
        if let Some((mins, maxs)) = growth {
            assert!((fixpoint_to_f64(mins[0]) - 0.5).abs() < 1e-6);
            assert!((fixpoint_to_f64(maxs[0]) - 1.4).abs() < 1e-4);
        }

        // (e) Named `ParamList_*` & domain-specific field pairing
        let row_named = Value::Obj(vec![
            (
                "ParamList_EnergyCollection".to_owned(),
                Value::List(vec![Value::FixPoint(f64_to_fixpoint_standard(12.0))]),
            ),
            (
                "ParamList_BESkill".to_owned(),
                Value::List(vec![Value::FixPoint(f64_to_fixpoint_standard(25.0))]),
            ),
            (
                "PropertyParamList".to_owned(),
                Value::List(vec![Value::Float(0.4)]),
            ),
            ("ParamValue2".to_owned(), Value::Int(88)),
        ]);
        assert_eq!(
            find_sibling_numeric_params_for_field(&row_named, "Desc_EnergyCollection"),
            vec![12.0]
        );
        assert_eq!(
            find_sibling_numeric_params_for_field(&row_named, "Desc_BESkill"),
            vec![25.0]
        );
        assert_eq!(
            find_sibling_numeric_params_for_field(&row_named, "PropertyDesc"),
            vec![0.4]
        );
        assert_eq!(
            find_sibling_numeric_params_for_field(&row_named, "EffectDescParam2"),
            vec![88.0]
        );
    }

    #[test]
    fn pix_air_number_formatting_and_property_enum_mapping() {
        assert_eq!(format_pix_air_number(30.0), "30");
        assert_eq!(format_pix_air_number(0.5), "0.5");
        assert_eq!(format_pix_air_number(1.5), "1.5");
        assert_eq!(format_pix_air_number(-0.00001), "0");

        let expected = [
            ("StanceBreakAddedRatio", 8),
            ("ExtraHPAddedRatio1", 1009),
            ("ExtraHealAddedRatio", 1013),
            ("ExtraAllDamageTypeAddedRatio1", 1014),
            ("ExtraAllDamageReduce", 1018),
            ("ExtraShieldAddedRatio", 1019),
            ("ExtraSpeedAddedRatio1", 1020),
            ("ExtraLuckChance", 1024),
            ("ExtraLuckDamage", 1025),
            ("ExtraFrontPowerAddedRatio1", 1027),
            ("ExtraBackPowerAddedRatio1", 1030),
            ("ExtraUltraDamageAddedRatio1", 1032),
            ("ExtraInsertDamageAddedRatio1", 1035),
            ("ExtraDOTDamageAddedRatio1", 1038),
            ("ExtraInitSP", 1045),
            ("ExtraElementDamageAddedRatio1", 1046),
            ("ExtraQuantumResonance", 1052),
            ("ExtraElationDamageAddedRatio1", 1062),
            ("ExtraHeight", 1063),
            ("ExtraComboRate", 1064),
        ];
        for (name, id) in expected {
            assert_eq!(avatar_property_type_id(name), Some(id));
        }

        // Enchant skill lookup (`PixAirEquipEnchantConfig`) & FCO-omitted zero fallback
        let mut mt = MacroTables::default();
        mt.pix_air_by_equip.insert(
            3610,
            vec![PixAirLevelStats {
                equip_id: 3610,
                equip_level: 3,
                damage_power: None,
                shield_power: None,
                burn_power: Some(1.0),
                multi_power: Some(5.0),
                haste_power: None,
                charge_power: None,
                jam_power: None,
                cool_down: None,
            }],
        );
        mt.pix_air_enchant_equip.insert(900_224, 3610);
        mt.pix_air_by_equip.insert(
            4005,
            vec![PixAirLevelStats {
                equip_id: 4005,
                equip_level: 3,
                damage_power: Some(40.0),
                shield_power: None,
                burn_power: None,
                multi_power: None,
                haste_power: None,
                charge_power: None,
                jam_power: None,
                cool_down: Some(4.0),
            }],
        );
        assert_eq!(
            mt.format_pix_air_field(900_224, "BurnPower").as_deref(),
            Some("1")
        );
        assert_eq!(
            mt.format_pix_air_field(900_224, "MultiPower").as_deref(),
            Some("5")
        );
        assert_eq!(
            mt.format_pix_air_field(400_502, "BurnPower").as_deref(),
            Some("0")
        );
        assert_eq!(mt.format_pix_air_field(400_502, "UnknownField"), None);
    }
}
