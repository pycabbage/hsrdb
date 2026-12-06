//! Core data models: 16-category taxonomy, documents, metadata schema (`02` §4.1),
//! extraction configuration, and coverage reports.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use hsr_text::{GenderMode, Language, RenderOptions};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

use crate::error::ExtractError;

/// Current `.txt.metadata.json` schema version (`02-output-format-and-taxonomy.md` §4.1).
pub const METADATA_SCHEMA_VERSION: u32 = 1;

/// Fixed `game` identifier written to every `.txt.metadata.json` (`02` §4.1).
pub const GAME_NAME: &str = "Honkai: Star Rail";

/// All 16 top-level extraction categories defined in `02-output-format-and-taxonomy.md` §2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// 1. `stories/` — Main, gap, companion, branch, daily missions, recaps, unattached dialogue.
    Stories,
    /// 2. `conversations/` — World floor NPC/prop/municipal/bubble/heart-dial dialogues & NPC directory.
    Conversations,
    /// 3. `cutscenes/` — Video/battle-college captions and rolling epilogue/credits subtitles.
    Cutscenes,
    /// 4. `books/` — Readable book series and Tarot booklet sections/sentences/mails.
    Books,
    /// 5. `messages/` — Phone message threads per contact and event chats.
    Messages,
    /// 6. `characters/` — Playable characters (standard + `*LD`), skills, traces, eidolons, servants, stories, voices.
    Characters,
    /// 7. `light_cones/` — Light Cone lore and S1–S5 superimposed skill effects.
    LightCones,
    /// 8. `relics/` — Relic & Planar Ornament sets (2pc/4pc effects + all piece lore).
    Relics,
    /// 9. `simulated_universe/` — Simulated/Divergent Universe occurrences, equations, blessings, curios, scepters.
    SimulatedUniverse,
    /// 10. `currency_wars/` — Currency Wars / `GridFight*` subsystem.
    CurrencyWars,
    /// 11. `fate_collab/` — Fate/stay night collaboration (`Fate*` subsystem).
    FateCollab,
    /// 12. `enemies/` — Enemy archives by camp, unique bosses, combat statuses/buffs, endgame challenges.
    Enemies,
    /// 13. `items/` — Consumables, materials, mission items, valuables, music records, decor, synthesis.
    Items,
    /// 14. `world/` — Worlds, planes, floors, `NavMapTab`, `MappingInfo`, landmarks, data bank terms, titans.
    World,
    /// 15. `events/` — Limited-time events and permanent minigames (+ `extra_{slug}` forward-compat fallback).
    Events,
    /// 16. `system_and_ui/` — Achievements, tutorials, loading tips, mails, UI, `extra_tables`, residual `TextMap`.
    SystemAndUi,
}

impl Category {
    /// All 16 categories in canonical extraction priority order (`1..=16`).
    pub const ALL: [Self; 16] = [
        Self::Stories,
        Self::Conversations,
        Self::Cutscenes,
        Self::Books,
        Self::Messages,
        Self::Characters,
        Self::LightCones,
        Self::Relics,
        Self::SimulatedUniverse,
        Self::CurrencyWars,
        Self::FateCollab,
        Self::Enemies,
        Self::Items,
        Self::World,
        Self::Events,
        Self::SystemAndUi,
    ];

    /// Returns the exact top-level output directory name matching `02-output-format-and-taxonomy.md` §2.
    #[must_use]
    pub const fn dir_name(self) -> &'static str {
        match self {
            Self::Stories => "stories",
            Self::Conversations => "conversations",
            Self::Cutscenes => "cutscenes",
            Self::Books => "books",
            Self::Messages => "messages",
            Self::Characters => "characters",
            Self::LightCones => "light_cones",
            Self::Relics => "relics",
            Self::SimulatedUniverse => "simulated_universe",
            Self::CurrencyWars => "currency_wars",
            Self::FateCollab => "fate_collab",
            Self::Enemies => "enemies",
            Self::Items => "items",
            Self::World => "world",
            Self::Events => "events",
            Self::SystemAndUi => "system_and_ui",
        }
    }

    /// Parses a category from its directory name (case-insensitive, `-` accepted as `_`).
    pub fn from_name(name: &str) -> Result<Self, ExtractError> {
        let normalized = name.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "stories" => Ok(Self::Stories),
            "conversations" => Ok(Self::Conversations),
            "cutscenes" => Ok(Self::Cutscenes),
            "books" => Ok(Self::Books),
            "messages" => Ok(Self::Messages),
            "characters" => Ok(Self::Characters),
            "light_cones" => Ok(Self::LightCones),
            "relics" => Ok(Self::Relics),
            "simulated_universe" => Ok(Self::SimulatedUniverse),
            "currency_wars" => Ok(Self::CurrencyWars),
            "fate_collab" => Ok(Self::FateCollab),
            "enemies" => Ok(Self::Enemies),
            "items" => Ok(Self::Items),
            "world" => Ok(Self::World),
            "events" => Ok(Self::Events),
            "system_and_ui" => Ok(Self::SystemAndUi),
            _ => Err(ExtractError::UnknownCategory(name.to_owned())),
        }
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.dir_name())
    }
}

impl FromStr for Category {
    type Err = ExtractError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_name(s)
    }
}

/// Companion `.txt.metadata.json` payload matching the exact 13 top-level keys of
/// `02-output-format-and-taxonomy.md` §4.1 and `03-extracted-examples.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentMetadata {
    /// Metadata schema version (`1`).
    pub schema_version: u32,
    /// Fixed game identifier (`"Honkai: Star Rail"`).
    pub game: String,
    /// Client game version string (e.g. `"4.7"`).
    pub game_version: String,
    /// `M_DesignV.bytes` `PatchVersion` (e.g. `17377843`).
    pub design_data_revision: u32,
    /// Lowercase output language code (e.g. `"en"`, `"jp"`, `"cn"`).
    pub language: String,
    /// Top-level category directory name (e.g. `"characters"`, `"stories"`).
    pub category: String,
    /// Subcategory label (e.g. `"main"`, `"playable"`, `"residual_textmap"`).
    pub subcategory: String,
    /// Forward-slash relative path under `output/<lang>/` without `.txt` (e.g. `"characters/1001"`).
    pub document_id: String,
    /// Localized in-game document title from `TextMap` (or `""` if none exists in game).
    ///
    /// Never an invented or synthetic fallback string, and not required to be duplicated in `.txt`.
    pub title: String,
    /// Sorted, deduplicated, forward-slash `DesignData` source file paths (`BakedConfig/...`).
    pub source_files: Vec<String>,
    /// Primary identifier map (JSON object, e.g. `{"avatar_id": 1001}`).
    pub primary_ids: JsonValue,
    /// Number of unique `TextMap` `u64 hash64` keys referenced in this document.
    pub textmap_hash64_count: usize,
    /// Category-specific structured search facets (`02` §4.2).
    pub details: JsonValue,
}

/// Extracted in-memory document ready for deterministic writing to `<path>.txt` and
/// `<path>.txt.metadata.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// Relative path under `output/<lang>/` without `.txt` extension (e.g. `"characters/1001"`).
    ///
    /// Written verbatim (forward-slash normalized) as `document_id` in [`DocumentMetadata`].
    pub relative_path: String,
    /// Top-level extraction category.
    pub category: Category,
    /// Subcategory string (e.g. `"main"`, `"world"`, `"playable"`, `"residual_textmap"`).
    pub subcategory: String,
    /// Localized in-game title from `TextMap` (or `""` if none exists in game).
    pub title: String,
    /// Rendered plain-text body (normalized to clean LF `\n` with single trailing newline on write).
    pub body: String,
    /// Sorted, deduplicated `DesignData` logical source paths (`BakedConfig/...`).
    pub source_files: BTreeSet<String>,
    /// Unique `TextMap` `u64 hash64` keys included in this document.
    pub referenced_hash64: BTreeSet<u64>,
    /// Primary ID object for [`DocumentMetadata::primary_ids`].
    pub primary_ids: JsonValue,
    /// Category-specific structured metadata for [`DocumentMetadata::details`].
    pub details: JsonValue,
}

impl Document {
    /// Creates a new [`Document`] with empty `source_files`, empty `referenced_hash64`,
    /// and empty JSON objects `{}` for `primary_ids` and `details`.
    #[must_use]
    pub fn new(
        relative_path: impl Into<String>,
        category: Category,
        subcategory: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            relative_path: normalize_slashes(&relative_path.into()),
            category,
            subcategory: subcategory.into(),
            title: title.into(),
            body: body.into(),
            source_files: BTreeSet::new(),
            referenced_hash64: BTreeSet::new(),
            primary_ids: json!({}),
            details: json!({}),
        }
    }

    /// Inserts a single `DesignData` source path (normalized to forward slashes).
    #[must_use]
    pub fn with_source_file(mut self, path: impl AsRef<str>) -> Self {
        self.add_source_file(path);
        self
    }

    /// Inserts multiple `DesignData` source paths (normalized to forward slashes).
    #[must_use]
    pub fn with_source_files<I, S>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for p in paths {
            self.add_source_file(p);
        }
        self
    }

    /// Adds a `DesignData` source path in place (normalized to forward slashes).
    pub fn add_source_file(&mut self, path: impl AsRef<str>) {
        let norm = normalize_slashes(path.as_ref());
        if !norm.is_empty() {
            self.source_files.insert(norm);
        }
    }

    /// Replaces the referenced `TextMap` `u64 hash64` set.
    #[must_use]
    pub fn with_referenced_hash64(mut self, hashes: BTreeSet<u64>) -> Self {
        self.referenced_hash64 = hashes;
        self
    }

    /// Sets [`Self::primary_ids`].
    #[must_use]
    pub fn with_primary_ids(mut self, primary_ids: JsonValue) -> Self {
        self.primary_ids = primary_ids;
        self
    }

    /// Sets [`Self::details`].
    #[must_use]
    pub fn with_details(mut self, details: JsonValue) -> Self {
        self.details = details;
        self
    }

    /// Returns `true` if this document has no renderable body text or references zero `TextMap`
    /// `hash64` keys (and must therefore be rejected by the empty/hollow document gate).
    #[must_use]
    pub fn is_empty_or_hollow(&self) -> bool {
        self.body.trim().is_empty() || self.referenced_hash64.is_empty()
    }

    /// Builds the exact 13-key [`DocumentMetadata`] payload (`02` §4.1).
    #[must_use]
    pub fn to_metadata(
        &self,
        language: Language,
        game_version: &str,
        design_data_revision: u32,
        normalized_document_id: &str,
    ) -> DocumentMetadata {
        let source_files: Vec<String> = self
            .source_files
            .iter()
            .map(|p| normalize_slashes(p))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let primary_ids = if self.primary_ids.is_object() {
            self.primary_ids.clone()
        } else {
            json!({})
        };

        let details = if self.details.is_object() {
            self.details.clone()
        } else {
            json!({})
        };

        DocumentMetadata {
            schema_version: METADATA_SCHEMA_VERSION,
            game: GAME_NAME.to_owned(),
            game_version: game_version.to_owned(),
            design_data_revision,
            language: language.as_code().to_owned(),
            category: self.category.dir_name().to_owned(),
            subcategory: self.subcategory.clone(),
            document_id: normalized_document_id.to_owned(),
            title: self.title.trim().to_owned(),
            source_files,
            primary_ids,
            textmap_hash64_count: self.referenced_hash64.len(),
            details,
        }
    }
}

/// Configuration controlling text extraction, rendering, filtering, and coverage verification.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct ExtractConfig {
    /// Client game version string (e.g. `"4.7"`).
    pub game_version: String,
    /// `M_DesignV.bytes` `PatchVersion` (e.g. `17377843`).
    pub design_data_revision: u32,
    /// Root output directory (`<output_dir>/<lang>/...`).
    pub output_dir: PathBuf,
    /// Languages to extract (CLI default: `[En, Jp, Cn]`).
    pub languages: Vec<Language>,
    /// Optional subset of categories; `None` extracts all 16 categories + residual `TextMap`.
    pub categories: Option<BTreeSet<Category>>,
    /// Optional custom Trailblazer nickname replacing `{NICKNAME}` (`None` preserves `{NICKNAME}`).
    pub nickname: Option<String>,
    /// `{F#...}{M#...}` gender branch rendering mode (default: [`GenderMode::Both`]).
    pub gender: GenderMode,
    /// Whether to preserve `{RUBY_B#top}base{RUBY_E#}` ruby readings (default: `false`).
    pub keep_ruby: bool,
    /// Whether to clean `<output_dir>/<lang>/` prior to writing (never touches `<output_dir>/cache/`).
    pub clean: bool,
    /// Whether to fail with [`ExtractError::IncompleteCoverage`] on full extraction if any
    /// `TextMap` key is uncovered (default: `true`).
    pub strict_coverage: bool,
    /// Whether `.playable` timelines from `hsr-asb` are enabled (default: `true`).
    pub use_asb: bool,
    /// Parallelism hint (`0` uses default `rayon` thread count).
    pub jobs: usize,
}

impl Default for ExtractConfig {
    fn default() -> Self {
        Self {
            game_version: String::new(),
            design_data_revision: 0,
            output_dir: PathBuf::from("output"),
            languages: vec![Language::En, Language::Jp, Language::Cn],
            categories: None,
            nickname: None,
            gender: GenderMode::Both,
            keep_ruby: false,
            clean: false,
            strict_coverage: true,
            use_asb: true,
            jobs: 0,
        }
    }
}

impl ExtractConfig {
    /// Builds [`RenderOptions`] for `language` from this extraction configuration.
    #[must_use]
    pub fn render_options(&self, language: Language) -> RenderOptions {
        let mut opts = RenderOptions::new(language)
            .with_gender(self.gender)
            .with_keep_ruby(self.keep_ruby);
        if let Some(ref nick) = self.nickname {
            opts = opts.with_nickname(nick.clone());
        }
        opts
    }

    /// Returns `true` when extracting all 16 categories (no `--categories` filter set).
    #[must_use]
    pub const fn is_full_extraction(&self) -> bool {
        self.categories.is_none()
    }

    /// Returns `true` if `category` is enabled by this configuration.
    #[must_use]
    pub fn includes_category(&self, category: Category) -> bool {
        self.categories
            .as_ref()
            .is_none_or(|set| set.contains(&category))
    }

    /// Returns the enabled categories in canonical `1..=16` order.
    #[must_use]
    pub fn selected_categories(&self) -> Vec<Category> {
        Category::ALL
            .into_iter()
            .filter(|&cat| self.includes_category(cat))
            .collect()
    }
}

/// Per-language extraction statistics and `TextMap` coverage verification summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageCoverageReport {
    /// Extracted language.
    pub language: Language,
    /// Total `u64 hash64` entries in `Textmap_{lang}.bytes`.
    pub total_textmap_keys: usize,
    /// Total unique `TextMap` keys covered across all written documents (structured + residual).
    pub covered_keys: usize,
    /// Unique `TextMap` keys covered by structured categories (`1..=16`).
    pub structured_keys: usize,
    /// Additional unique `TextMap` keys captured by `system_and_ui/residual_textmap_*`.
    pub residual_keys: usize,
    /// Uncovered `TextMap` `u64 hash64` keys sorted ascending (empty on 100.00% coverage).
    pub missing_keys: Vec<u64>,
    /// Total documents written for this language.
    pub document_count: usize,
    /// Sum of `body.chars().count()` across all written `.txt` documents.
    pub total_chars: usize,
    /// Document counts grouped by category directory name.
    pub category_counts: BTreeMap<String, usize>,
}

impl LanguageCoverageReport {
    /// Returns `true` iff every `TextMap` key was covered (`missing_keys` is empty and
    /// `covered_keys == total_textmap_keys`).
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.missing_keys.is_empty() && self.covered_keys == self.total_textmap_keys
    }

    /// Returns coverage percentage in `[0.0, 100.0]`.
    #[must_use]
    pub fn coverage_percent(&self) -> f64 {
        if self.total_textmap_keys == 0 {
            100.0
        } else {
            (self.covered_keys as f64 / self.total_textmap_keys as f64) * 100.0
        }
    }
}

/// Multi-language extraction summary returned by [`crate::extract_all`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionReport {
    /// Client game version string.
    pub game_version: String,
    /// `M_DesignV.bytes` `PatchVersion`.
    pub design_data_revision: u32,
    /// Per-language coverage reports in requested language order.
    pub languages: Vec<LanguageCoverageReport>,
}

impl ExtractionReport {
    /// Returns `true` iff every extracted language achieved 100.00% `TextMap` coverage.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.languages
            .iter()
            .all(LanguageCoverageReport::is_complete)
    }

    /// Returns the total number of documents written across all extracted languages.
    #[must_use]
    pub fn total_documents(&self) -> usize {
        self.languages.iter().map(|r| r.document_count).sum()
    }
}

/// Normalizes backslashes to forward slashes and strips leading/trailing slashes.
#[must_use]
pub(crate) fn normalize_slashes(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.contains('\\') {
        trimmed.replace('\\', "/").trim_matches('/').to_owned()
    } else {
        trimmed.trim_matches('/').to_owned()
    }
}
