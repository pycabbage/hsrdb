//! Language-independent decoded game data repository (`ExcelOutput`, `B1`/`B6` configs,
//! `PathTable`, and optional `hsr-asb` [`PlayableIndex`]), loaded once and shared across all
//! languages.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::hash::BuildHasher;
use std::sync::{Arc, RwLock};

use hsr_asb::PlayableIndex;
use hsr_designdata::{
    DesignDataArchive, DynamicDecoder, Value, infer_config_root_type, json_to_baked_path,
};
use hsr_schema::{ExcelFileSchema, PathTable, SchemaRegistry};
use hsr_text::text_hash64;
use rayon::prelude::*;
use tracing::debug;

use crate::error::ExtractError;
use crate::model::normalize_slashes;

/// Decoded `ExcelOutput` table stored inside [`GameDataRepo`].
#[derive(Debug, Clone)]
pub struct ExcelTableData {
    /// Table file stem without directory or `.bytes` suffix (e.g. `"AvatarConfig"` or `"AvatarConfigLD"`).
    pub stem: String,
    /// Forward-slash normalized `DesignV` path (e.g. `"BakedConfig/ExcelOutputGameCore/AvatarConfig.bytes"`).
    pub baked_path: String,
    /// Full C# row class name from [`SchemaRegistry`].
    pub row_class: String,
    /// Decoded rows in wire order.
    pub rows: Vec<Value>,
}

/// Language-independent decoded game data repository shared across all extracted languages.
///
/// Decodes all `ExcelOutput` tables in parallel once via `rayon`, caches on-demand decoded
/// `B1`/`B6` `GameCoreConfigLoader` binary configs in a thread-safe `RwLock`, and exposes
/// `.playable` timeline discovery and dynamic text-table scanning for v4.8+ forward compatibility.
pub struct GameDataRepo<'a> {
    archive: &'a DesignDataArchive,
    registry: &'a SchemaRegistry,
    paths: &'a PathTable,
    playables: Option<PlayableIndex>,
    tables_by_stem: HashMap<String, ExcelTableData>,
    all_tables_sorted: Vec<String>,
    config_cache: RwLock<HashMap<String, Option<Arc<Value>>>>,
}

impl fmt::Debug for GameDataRepo<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cached_configs = self.config_cache.read().map_or(0, |g| g.len());
        f.debug_struct("GameDataRepo")
            .field("tables_count", &self.tables_by_stem.len())
            .field("paths_count", &self.paths.len())
            .field("has_playables", &self.playables.is_some())
            .field("cached_configs", &cached_configs)
            .finish_non_exhaustive()
    }
}

impl<'a> GameDataRepo<'a> {
    /// Loads and decodes all `ExcelOutput` tables present in `archive` in parallel via `rayon`.
    pub fn load(
        archive: &'a DesignDataArchive,
        registry: &'a SchemaRegistry,
        paths: &'a PathTable,
        playables: Option<PlayableIndex>,
    ) -> Result<Self, ExtractError> {
        let mut schemas: Vec<&ExcelFileSchema> = registry
            .excel_files
            .values()
            .filter(|ef| archive.index().lookup(ef.hash64).is_some())
            .collect();
        schemas.sort_by(|a, b| a.path.cmp(&b.path));

        let decoder = DynamicDecoder::new(registry);
        let tables_result: Result<Vec<ExcelTableData>, ExtractError> = schemas
            .par_iter()
            .map(|ef| {
                let raw = archive
                    .get_entry(ef.hash64)?
                    .ok_or_else(|| ExtractError::MissingTable(ef.path.clone()))?;
                let rows = decoder.decode_excel_table(raw, ef)?;
                let baked_path = normalize_slashes(&ef.path);
                let stem = extract_table_stem(&baked_path);
                Ok(ExcelTableData {
                    stem,
                    baked_path,
                    row_class: ef.row_class.clone(),
                    rows,
                })
            })
            .collect();

        let loaded_tables = tables_result?;
        let mut tables_by_stem = HashMap::with_capacity(loaded_tables.len());
        let mut total_rows = 0usize;
        for table in loaded_tables {
            total_rows += table.rows.len();
            tables_by_stem.insert(table.stem.clone(), table);
        }

        let mut all_tables_sorted: Vec<String> = tables_by_stem.keys().cloned().collect();
        all_tables_sorted.sort();

        debug!(
            tables = tables_by_stem.len(),
            total_rows,
            paths = paths.len(),
            has_playables = playables.is_some(),
            "loaded GameDataRepo ExcelOutput tables"
        );

        Ok(Self {
            archive,
            registry,
            paths,
            playables,
            tables_by_stem,
            all_tables_sorted,
            config_cache: RwLock::new(HashMap::new()),
        })
    }

    /// Attaches or replaces the [`PlayableIndex`] (useful when `hsr-cli` harvests `.playable`
    /// paths via [`Self::collect_all_playable_paths`] before invoking `hsr_asb::extract_playables`).
    pub fn set_playables(&mut self, playables: PlayableIndex) {
        self.playables = Some(playables);
    }

    /// Builder-style variant of [`Self::set_playables`].
    #[must_use]
    pub fn with_playables(mut self, playables: Option<PlayableIndex>) -> Self {
        self.playables = playables;
        self
    }

    /// Returns the underlying [`DesignDataArchive`].
    #[must_use]
    pub const fn archive(&self) -> &'a DesignDataArchive {
        self.archive
    }

    /// Returns the underlying [`SchemaRegistry`].
    #[must_use]
    pub const fn registry(&self) -> &'a SchemaRegistry {
        self.registry
    }

    /// Returns the underlying `HSRP` [`PathTable`].
    #[must_use]
    pub const fn paths(&self) -> &'a PathTable {
        self.paths
    }

    /// Returns the loaded [`PlayableIndex`] if `hsr-asb` extraction was enabled and attached.
    #[must_use]
    pub const fn playables(&self) -> Option<&PlayableIndex> {
        self.playables.as_ref()
    }

    /// Returns a lightweight [`DynamicDecoder`] referencing this repository's [`SchemaRegistry`].
    #[must_use]
    pub const fn decoder(&self) -> DynamicDecoder<'a> {
        DynamicDecoder::new(self.registry)
    }

    /// Looks up a decoded `ExcelOutput` table by stem (e.g. `"AvatarConfig"`, `"AvatarConfigLD"`).
    #[must_use]
    pub fn table(&self, stem: &str) -> Option<&ExcelTableData> {
        self.tables_by_stem.get(stem)
    }

    /// Returns the decoded rows for `stem`, or an empty slice if the table is not present.
    #[must_use]
    pub fn rows(&self, stem: &str) -> &[Value] {
        self.tables_by_stem
            .get(stem)
            .map_or(&[], |t| t.rows.as_slice())
    }

    /// Returns references to all rows from `base_stem` merged with `"{base_stem}LD"` if present.
    #[must_use]
    pub fn rows_with_ld(&self, base_stem: &str) -> Vec<&Value> {
        let base_rows = self.rows(base_stem);
        let ld_stem = format!("{base_stem}LD");
        let ld_rows = self.rows(&ld_stem);
        let mut out = Vec::with_capacity(base_rows.len() + ld_rows.len());
        out.extend(base_rows.iter());
        out.extend(ld_rows.iter());
        out
    }

    /// Returns the forward-slash normalized `BakedConfig/...` path for table `stem`.
    #[must_use]
    pub fn baked_path(&self, stem: &str) -> Option<&str> {
        self.tables_by_stem.get(stem).map(|t| t.baked_path.as_str())
    }

    /// Returns all existing `BakedConfig/...` paths for `base_stem` and `"{base_stem}LD"`.
    #[must_use]
    pub fn baked_paths_with_ld(&self, base_stem: &str) -> Vec<&str> {
        let mut out = Vec::with_capacity(2);
        if let Some(p) = self.baked_path(base_stem) {
            out.push(p);
        }
        let ld_stem = format!("{base_stem}LD");
        if let Some(p) = self.baked_path(&ld_stem) {
            out.push(p);
        }
        out
    }

    /// Returns all loaded `ExcelOutput` table stems sorted lexicographically.
    #[must_use]
    pub fn all_tables_sorted(&self) -> &[String] {
        &self.all_tables_sorted
    }

    /// Returns the total number of loaded `ExcelOutput` tables.
    #[must_use]
    pub fn table_count(&self) -> usize {
        self.tables_by_stem.len()
    }

    #[cfg(test)]
    pub(crate) fn insert_table_for_test(&mut self, stem: &str, rows: Vec<Value>) {
        self.tables_by_stem.insert(
            stem.to_owned(),
            ExcelTableData {
                stem: stem.to_owned(),
                baked_path: format!("BakedConfig/ExcelOutput/{stem}.bytes"),
                row_class: format!("Test.{stem}Row"),
                rows,
            },
        );
        if !self.all_tables_sorted.iter().any(|s| s == stem) {
            self.all_tables_sorted.push(stem.to_owned());
            self.all_tables_sorted.sort();
        }
    }

    /// Decodes a `B1`/`B6` binary config by its `BakedConfig/...` path, using the shared
    /// thread-safe AST cache so multiple languages avoid re-decoding the same file.
    pub fn decode_config_shared(
        &self,
        baked_path: &str,
    ) -> Result<Option<Arc<Value>>, ExtractError> {
        let norm = normalize_baked_path(baked_path);
        if let Ok(cache) = self.config_cache.read()
            && let Some(entry) = cache.get(&norm)
        {
            return Ok(entry.clone());
        }

        let decoded = self.decode_config_uncached_norm(&norm)?;
        let shared = decoded.map(Arc::new);

        if let Ok(mut cache) = self.config_cache.write() {
            cache.insert(norm, shared.clone());
        }

        Ok(shared)
    }

    /// Decodes a `B1`/`B6` binary config by its `BakedConfig/...` path (cached under the hood).
    pub fn decode_config(&self, baked_path: &str) -> Result<Option<Value>, ExtractError> {
        Ok(self.decode_config_shared(baked_path)?.map(|v| (*v).clone()))
    }

    /// Decodes a `B1`/`B6` binary config using an explicit C# `root_type` (bypassing
    /// `infer_config_root_type` and the cache).
    pub fn decode_config_with_type(
        &self,
        baked_path: &str,
        root_type: &str,
    ) -> Result<Option<Value>, ExtractError> {
        let norm = normalize_baked_path(baked_path);
        let Some(raw) = self.archive.get_by_path(&norm)? else {
            return Ok(None);
        };
        let val = self.decoder().decode_config_root(raw, root_type)?;
        Ok(Some(val))
    }

    /// Resolves a relative `.json` / `.bytes` config reference (as stored in `ExcelOutput` or
    /// container configs) to an existing `BakedConfig/...` path in `archive`.
    #[must_use]
    pub fn resolve_json_to_baked_path(&self, rel_json_path: &str) -> Option<String> {
        let trimmed = rel_json_path.trim();
        if trimmed.is_empty() {
            return None;
        }
        let primary = json_to_baked_path(trimmed);
        if self.archive.index().lookup(text_hash64(&primary)).is_some() {
            return Some(primary);
        }

        // Secondary fallback: some Excel fields omit the leading `Config/` segment.
        if let Some(rest) = primary.strip_prefix("BakedConfig/")
            && !rest.starts_with("Config/")
        {
            let with_cfg = format!("BakedConfig/Config/{rest}");
            if self
                .archive
                .index()
                .lookup(text_hash64(&with_cfg))
                .is_some()
            {
                return Some(with_cfg);
            }
        }
        None
    }

    /// Resolves `rel_json_path` via [`Self::resolve_json_to_baked_path`] and decodes the config
    /// (cached), returning a shared [`Arc<Value>`] alongside the resolved `BakedConfig/...` path.
    pub fn decode_config_by_json_shared(
        &self,
        rel_json_path: &str,
    ) -> Result<Option<(String, Arc<Value>)>, ExtractError> {
        let Some(baked) = self.resolve_json_to_baked_path(rel_json_path) else {
            return Ok(None);
        };
        let Some(val) = self.decode_config_shared(&baked)? else {
            return Ok(None);
        };
        Ok(Some((baked, val)))
    }

    /// Resolves `rel_json_path` via `json_to_baked_path` + `infer_config_root_type` +
    /// [`DynamicDecoder::decode_config_root`] (cached).
    pub fn decode_config_by_json(
        &self,
        rel_json_path: &str,
    ) -> Result<Option<Value>, ExtractError> {
        let Some(baked) = self.resolve_json_to_baked_path(rel_json_path) else {
            return Ok(None);
        };
        self.decode_config(&baked)
    }

    /// Clears the in-memory decoded `B1`/`B6` config cache to reclaim memory.
    pub fn clear_config_cache(&self) {
        if let Ok(mut cache) = self.config_cache.write() {
            cache.clear();
        }
    }

    /// Returns all `PathTable` paths matching `prefix` in deterministic sorted order.
    ///
    /// Accepts either `"BakedConfig/..."` or relative `"Config/..."` / `"Story/..."` prefixes.
    #[must_use]
    pub fn iter_paths_with_prefix(&self, prefix: &str) -> Vec<&'a str> {
        let norm_prefix = prefix.trim().replace('\\', "/");
        let norm_prefix = norm_prefix.trim_start_matches('/');
        let mut hits: Vec<&'a str> = if norm_prefix.is_empty() {
            self.paths
                .entries
                .values()
                .map(|e| e.path.as_str())
                .collect()
        } else if norm_prefix.starts_with("BakedConfig/") {
            self.paths
                .entries
                .values()
                .filter(|e| e.path.starts_with(norm_prefix))
                .map(|e| e.path.as_str())
                .collect()
        } else {
            self.paths
                .entries
                .values()
                .filter(|e| {
                    e.path.starts_with(norm_prefix)
                        || e.path
                            .strip_prefix("BakedConfig/")
                            .is_some_and(|rest| rest.starts_with(norm_prefix))
                })
                .map(|e| e.path.as_str())
                .collect()
        };
        hits.sort_unstable();
        hits
    }

    /// Harvests all unique `.playable` asset paths referenced by `B1`/`B6` configs (e.g.
    /// `PlayTimeline`, `BattlePerformTimeline`, `DebateInitialize`) and `ExcelOutput` tables,
    /// returning a deterministic sorted `Vec<String>` ready for `hsr_asb::extract_playables`.
    #[must_use]
    pub fn collect_all_playable_paths(&self) -> Vec<String> {
        // 1. Collect candidate B1/B6 config entries whose raw uncompressed bytes contain ".playable"
        let candidates: Vec<(u64, &str)> = self
            .paths
            .entries
            .iter()
            .filter_map(|(&h, pe)| {
                if pe.bundle_idx != 1 && pe.bundle_idx != 6 {
                    return None;
                }
                infer_config_root_type(&pe.path)?;
                Some((h, pe.path.as_str()))
            })
            .collect();

        let cfg_sets: Vec<BTreeSet<String>> = candidates
            .par_iter()
            .filter_map(|&(h, path)| {
                let raw = self.archive.get_entry(h).ok()??;
                if !contains_playable_ext(raw) {
                    return None;
                }
                let val = self.decode_config_shared(path).ok()??;
                let mut found = BTreeSet::new();
                collect_playable_strings(&val, &mut found);
                (!found.is_empty()).then_some(found)
            })
            .collect();

        // 2. Also scan decoded ExcelOutput tables in parallel for any `.playable` references
        let excel_sets: Vec<BTreeSet<String>> = self
            .all_tables_sorted
            .par_iter()
            .filter_map(|stem| {
                let table = self.tables_by_stem.get(stem)?;
                let mut found = BTreeSet::new();
                for row in &table.rows {
                    collect_playable_strings(row, &mut found);
                }
                (!found.is_empty()).then_some(found)
            })
            .collect();

        let mut merged = BTreeSet::new();
        for set in cfg_sets {
            merged.extend(set);
        }
        for set in excel_sets {
            merged.extend(set);
        }
        merged.into_iter().collect()
    }

    /// Dynamically discovers every `ExcelOutput` table stem that references at least one key
    /// present in `textmap_keys_sample` (either via binary `Value::TextId` or via `Value::Str`
    /// whose `xxHash64` hits `textmap_keys_sample`).
    ///
    /// Essential for v4.8+ forward compatibility so newly added tables are never missed.
    #[must_use]
    pub fn collect_text_table_stems<S: BuildHasher + Sync>(
        &self,
        textmap_keys_sample: &HashSet<u64, S>,
    ) -> Vec<String> {
        if textmap_keys_sample.is_empty() {
            return Vec::new();
        }
        let mut stems: Vec<String> = self
            .all_tables_sorted
            .par_iter()
            .filter(|stem| {
                self.tables_by_stem.get(stem.as_str()).is_some_and(|table| {
                    table
                        .rows
                        .iter()
                        .any(|row| value_hits_textmap_keys(row, textmap_keys_sample))
                })
            })
            .cloned()
            .collect();
        stems.sort();
        stems
    }

    fn decode_config_uncached_norm(&self, norm: &str) -> Result<Option<Value>, ExtractError> {
        let Some(root_type) = infer_config_root_type(norm) else {
            return Ok(None);
        };
        let Some(raw) = self.archive.get_by_path(norm)? else {
            return Ok(None);
        };
        let val = self.decoder().decode_config_root(raw, root_type)?;
        Ok(Some(val))
    }
}

fn extract_table_stem(baked_path: &str) -> String {
    let base = baked_path.rsplit('/').next().unwrap_or(baked_path);
    base.strip_suffix(".bytes").unwrap_or(base).to_owned()
}

fn normalize_baked_path(path: &str) -> String {
    let norm = normalize_slashes(path);
    if norm.starts_with("BakedConfig/") {
        norm
    } else {
        format!("BakedConfig/{norm}")
    }
}

/// Fast ASCII case-insensitive substring check for `.playable` in raw uncompressed bytes.
fn contains_playable_ext(haystack: &[u8]) -> bool {
    const NEEDLE: &[u8; 9] = b".playable";
    if haystack.len() < NEEDLE.len() {
        return false;
    }
    haystack
        .windows(NEEDLE.len())
        .any(|w| w[0] == b'.' && w[1..].eq_ignore_ascii_case(&NEEDLE[1..]))
}

/// Recursively harvests `.playable` string values from a decoded `Value` AST, preserving original
/// case for case-sensitive `AsbV` `SRAM` lookups while normalizing path separators to `/`.
fn collect_playable_strings(val: &Value, out: &mut BTreeSet<String>) {
    match val {
        Value::Str(s) => {
            let trimmed = s.trim();
            if trimmed.len() > 9
                && trimmed.as_bytes()[trimmed.len() - 9..].eq_ignore_ascii_case(b".playable")
            {
                let norm = normalize_slashes(trimmed);
                if !norm.is_empty() {
                    out.insert(norm);
                }
            }
        }
        Value::List(items) => {
            for item in items {
                collect_playable_strings(item, out);
            }
        }
        Value::Map(entries) => {
            for (k, v) in entries {
                collect_playable_strings(k, out);
                collect_playable_strings(v, out);
            }
        }
        Value::Obj(fields) => {
            for (_, v) in fields {
                collect_playable_strings(v, out);
            }
        }
        Value::Null
        | Value::Bool(_)
        | Value::Int(_)
        | Value::UInt(_)
        | Value::Float(_)
        | Value::TextId { .. }
        | Value::FixPoint(_) => {}
    }
}

/// Returns `true` if `val` contains any `TextId` or `Str` key matching `textmap_keys`.
fn value_hits_textmap_keys<S: BuildHasher>(val: &Value, textmap_keys: &HashSet<u64, S>) -> bool {
    match val {
        Value::TextId { hash64, .. } => *hash64 != 0 && textmap_keys.contains(hash64),
        Value::Str(s) => !s.is_empty() && textmap_keys.contains(&text_hash64(s)),
        Value::List(items) => items
            .iter()
            .any(|item| value_hits_textmap_keys(item, textmap_keys)),
        Value::Map(entries) => entries.iter().any(|(k, v)| {
            value_hits_textmap_keys(k, textmap_keys) || value_hits_textmap_keys(v, textmap_keys)
        }),
        Value::Obj(fields) => fields
            .iter()
            .any(|(k, v)| k != "$type" && value_hits_textmap_keys(v, textmap_keys)),
        Value::Null
        | Value::Bool(_)
        | Value::Int(_)
        | Value::UInt(_)
        | Value::Float(_)
        | Value::FixPoint(_) => false,
    }
}
