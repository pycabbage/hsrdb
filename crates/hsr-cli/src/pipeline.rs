//! End-to-end execution pipelines for `hsrdb extract`, `hsrdb fetch`, and `hsrdb info`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use hsr_asb::{ASB_WINDOWS_REL_PATH, AsbError};
use hsr_designdata::{DesignDataArchive, derive_path_table};
use hsr_dispatch::{
    BinaryVersion, DownloadOptions, resolve_game_info, resolve_offline_design_data,
    sync_design_data,
};
use hsr_extractor::{ExtractConfig, GameDataRepo, extract_language};
use hsr_il2cpp::{Il2CppMetadata, compute_game_fingerprint};
use hsr_schema::{
    PATHS_CACHE_FILENAME, PathTable, SCHEMA_CACHE_FILENAME, SchemaRegistry, derive_schema_registry,
    load_cached_paths, load_cached_schema, save_cached_paths, save_cached_schema, schema_cache_dir,
};
#[cfg(test)]
use hsr_text::Language;
use serde_json::json;
use tracing::{info, warn};

use crate::cli::{ExtractArgs, FetchArgs, InfoArgs, parse_categories, parse_languages};
use crate::error::{CliError, ExitCodeKind};

/// RAII temporary directory guard used in `--no-cache` mode so downloaded `DesignData`
/// is always removed on normal return or error unwind.
#[derive(Debug)]
struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create(label: &str) -> Result<Self, CliError> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "hsrdb_{label}_{}_{}_{seq}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&path).map_err(|e| {
            CliError::new(
                ExitCodeKind::General,
                anyhow::Error::new(e).context(format!(
                    "failed to create temporary directory {}",
                    path.display()
                )),
            )
        })?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.path) {
            warn!(
                path = %self.path.display(),
                error = %err,
                "failed to clean up temporary --no-cache directory"
            );
        }
    }
}

/// Configures the global `rayon` thread pool to `jobs` threads.
///
/// If a global pool has already been initialized (e.g., within a test harness), logs a warning
/// and continues without failing.
pub fn init_rayon_pool(jobs: usize) {
    let worker_count = jobs.max(1);
    if let Err(err) = rayon::ThreadPoolBuilder::new()
        .num_threads(worker_count)
        .build_global()
    {
        tracing::debug!(
            jobs = worker_count,
            error = %err,
            "rayon global thread pool already initialized"
        );
    }
}

/// Formats the canonical client game version string for `.txt.metadata.json` (`"4.7"` when
/// `patch_version == 0`, otherwise `"4.7.1"`).
#[must_use]
pub fn format_game_version(bv: &BinaryVersion) -> String {
    if bv.patch_version == 0 {
        format!("{}.{}", bv.major_version, bv.minor_version)
    } else {
        bv.client_version_string()
    }
}

fn ensure_game_dir_exists(game_dir: &Path) -> Result<(), CliError> {
    if !game_dir.is_dir() {
        return Err(CliError::general(format!(
            "game directory does not exist or is not a directory: {}",
            game_dir.display()
        )));
    }
    Ok(())
}

/// Executes `hsrdb fetch`: resolves Dispatch/Gateway and syncs CDN `DesignData` into `--cache-dir`.
pub fn run_fetch(args: &FetchArgs) -> Result<(), CliError> {
    let started = Instant::now();
    ensure_game_dir_exists(&args.game_dir)?;

    let languages = parse_languages(&args.lang)?;
    let lang_codes: Vec<String> = languages.iter().map(|l| l.as_code().to_owned()).collect();
    let jobs = args.resolved_jobs();
    init_rayon_pool(jobs);

    info!(
        game_dir = %args.game_dir.display(),
        cache_dir = %args.cache_dir.display(),
        languages = %lang_codes.join(","),
        region = %args.region,
        jobs,
        "starting DesignData CDN sync"
    );

    let dl_opts = DownloadOptions {
        cache_dir: args.cache_dir.clone(),
        languages: lang_codes,
        region: args.region.clone(),
        jobs,
        offline: false,
        include_start_textmaps: false,
    };

    let synced = sync_design_data(&args.game_dir, &dl_opts)
        .map_err(|e| CliError::from_dispatch(e, "failed to sync CDN DesignData"))?;

    info!(
        revision = synced.revision,
        designv_md5 = %synced.designv_md5,
        downloaded = synced.downloaded_files,
        cached = synced.cached_files,
        total_mib = format_args!("{:.2}", synced.total_bytes as f64 / (1024.0 * 1024.0)),
        windows_dir = %synced.windows_dir.display(),
        elapsed_secs = format_args!("{:.2}", started.elapsed().as_secs_f64()),
        "DesignData fetch complete"
    );

    Ok(())
}

/// Executes `hsrdb extract`: full self-contained pipeline (Dispatch/CDN -> IL2CPP/Schema/Paths ->
/// `GameDataRepo` + `hsr-asb` -> per-language extraction & strict coverage verification).
#[allow(clippy::too_many_lines)]
pub fn run_extract(args: &ExtractArgs) -> Result<(), CliError> {
    let total_started = Instant::now();
    ensure_game_dir_exists(&args.game_dir)?;

    let languages = parse_languages(&args.lang)?;
    let categories = parse_categories(&args.categories)?;
    let lang_codes: Vec<String> = languages.iter().map(|l| l.as_code().to_owned()).collect();
    let jobs = args.resolved_jobs();
    init_rayon_pool(jobs);

    // Keep temp dir alive for the entire extraction when `--no-cache` is active (online mode).
    let temp_guard = if args.no_cache && !args.offline {
        let guard = TempDirGuard::create("nocache")?;
        info!(
            temp_dir = %guard.path().display(),
            "--no-cache enabled: using temporary OS directory (cleaned up at exit)"
        );
        Some(guard)
    } else {
        None
    };

    // -------------------------------------------------------------------------
    // Step 1: Parse local BinaryVersion + sync/resolve DesignData (exit code 2)
    // -------------------------------------------------------------------------
    let step1_started = Instant::now();
    let binary_version = BinaryVersion::load_from_game_dir(&args.game_dir)
        .map_err(|e| CliError::from_dispatch(e, "failed to parse local BinaryVersion.bytes"))?;
    let game_version = format_game_version(&binary_version);

    let dd_cache_dir = temp_guard
        .as_ref()
        .map_or_else(|| args.cache_dir.clone(), |g| g.path().to_path_buf());

    let synced = if args.offline {
        info!(
            cache_dir = %dd_cache_dir.display(),
            languages = %lang_codes.join(","),
            "resolving offline cached DesignData"
        );
        resolve_offline_design_data(&dd_cache_dir, &lang_codes, false).map_err(|e| {
            CliError::from_dispatch(e, "failed to resolve offline cached DesignData")
        })?
    } else {
        info!(
            game_dir = %args.game_dir.display(),
            cache_dir = %dd_cache_dir.display(),
            languages = %lang_codes.join(","),
            region = %args.region,
            jobs,
            "syncing DesignData"
        );
        let dl_opts = DownloadOptions {
            cache_dir: dd_cache_dir,
            languages: lang_codes,
            region: args.region.clone(),
            jobs,
            offline: false,
            include_start_textmaps: false,
        };
        sync_design_data(&args.game_dir, &dl_opts)
            .map_err(|e| CliError::from_dispatch(e, "failed to sync CDN DesignData"))?
    };

    info!(
        game_version = %game_version,
        revision = synced.revision,
        designv_md5 = %synced.designv_md5,
        downloaded = synced.downloaded_files,
        cached = synced.cached_files,
        elapsed_ms = step1_started.elapsed().as_millis(),
        "step 1/4 complete: DesignData ready"
    );

    // -------------------------------------------------------------------------
    // Step 2: Open DesignDataArchive + resolve or derive SchemaRegistry & PathTable (exit code 3)
    // -------------------------------------------------------------------------
    let step2_started = Instant::now();
    let archive = DesignDataArchive::open(&synced.windows_dir)
        .map_err(|e| CliError::from_decode(e, "failed to open DesignDataArchive"))?;

    let fingerprint = compute_game_fingerprint(&args.game_dir, &synced.designv_md5)
        .map_err(|e| CliError::from_il2cpp(e, "failed to compute game build fingerprint"))?;

    let (registry, paths, schema_from_cache) = load_or_derive_schema_and_paths(
        &args.game_dir,
        &args.cache_dir,
        &fingerprint,
        &game_version,
        synced.revision,
        &synced.designv_md5,
        &archive,
        args.rebuild_cache,
        args.no_cache,
    )?;

    info!(
        from_cache = schema_from_cache,
        fingerprint = &fingerprint[..fingerprint.len().min(16)],
        types = registry.types.len(),
        dispatchers = registry.dispatchers.len(),
        excel_files = registry.excel_files.len(),
        paths = paths.len(),
        elapsed_ms = step2_started.elapsed().as_millis(),
        "step 2/4 complete: schema and path table ready"
    );

    // -------------------------------------------------------------------------
    // Step 3: Load language-independent GameDataRepo ONCE + optional hsr-asb
    // -------------------------------------------------------------------------
    let step3_started = Instant::now();
    let mut repo = GameDataRepo::load(&archive, &registry, &paths, None)
        .map_err(|e| CliError::from_extract(e, "failed to load GameDataRepo"))?;

    if args.no_asb {
        info!("--no-asb enabled: skipping local .playable extraction (DesignData-only mode)");
    } else {
        attach_asb_playables(args, &mut repo)?;
    }

    info!(
        excel_tables = repo.table_count(),
        has_playables = repo.playables().is_some(),
        elapsed_ms = step3_started.elapsed().as_millis(),
        "step 3/4 complete: shared GameDataRepo loaded"
    );

    // -------------------------------------------------------------------------
    // Step 4: Per-language extraction & 100.00% TextMap coverage verification (exit code 4)
    // -------------------------------------------------------------------------
    let extract_config = ExtractConfig {
        game_version,
        design_data_revision: synced.revision,
        output_dir: args.output_dir.clone(),
        languages: languages.clone(),
        categories,
        nickname: args.nickname.clone(),
        gender: args.gender.into(),
        keep_ruby: args.keep_ruby,
        clean: args.clean,
        strict_coverage: args.is_strict_coverage(),
        use_asb: !args.no_asb && repo.playables().is_some(),
        jobs,
    };

    let mut total_docs = 0usize;
    for &language in &languages {
        let lang_started = Instant::now();
        let textmap = repo
            .archive()
            .load_textmap(language.as_code())
            .map_err(|e| {
                CliError::from_decode(e, format!("failed to load TextMap for '{language}'"))
            })?;

        let report = extract_language(&repo, language, &textmap, &extract_config).map_err(|e| {
            CliError::from_extract(e, format!("extraction failed for language '{language}'"))
        })?;

        total_docs += report.document_count;
        let cov_pct = report.coverage_percent();
        info!(
            lang = %language,
            docs = report.document_count,
            structured = report.structured_keys,
            residual = report.residual_keys,
            covered = report.covered_keys,
            total = report.total_textmap_keys,
            coverage = format_args!("{cov_pct:.2}%"),
            elapsed_secs = format_args!("{:.2}", lang_started.elapsed().as_secs_f64()),
            "language extraction summary"
        );
    }

    info!(
        languages = languages.len(),
        total_docs,
        output_dir = %args.output_dir.display(),
        elapsed_secs = format_args!("{:.2}", total_started.elapsed().as_secs_f64()),
        "step 4/4 complete: all languages extracted"
    );

    drop(temp_guard);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn load_or_derive_schema_and_paths(
    game_dir: &Path,
    cache_dir: &Path,
    fingerprint: &str,
    game_version: &str,
    design_revision: u32,
    designv_md5: &str,
    archive: &DesignDataArchive,
    rebuild_cache: bool,
    no_cache: bool,
) -> Result<(SchemaRegistry, PathTable, bool), CliError> {
    if !rebuild_cache && !no_cache {
        match (
            load_cached_schema(cache_dir, fingerprint),
            load_cached_paths(cache_dir, fingerprint),
        ) {
            (Ok(Some(reg)), Ok(Some(pt))) => {
                return Ok((reg, pt, true));
            }
            (Err(err), _) | (_, Err(err)) => {
                warn!(
                    fingerprint = &fingerprint[..fingerprint.len().min(16)],
                    error = %err,
                    "cached schema/paths could not be loaded; regenerating from --game-dir"
                );
            }
            _ => {}
        }
    }

    info!(
        game_dir = %game_dir.display(),
        "deriving IL2CPP metadata, binary schemas, and HSRP path table from --game-dir"
    );

    let t_meta = Instant::now();
    let meta = Il2CppMetadata::load(game_dir)
        .map_err(|e| CliError::from_il2cpp(e, "failed to load IL2CPP metadata"))?;
    info!(
        images = meta.images.len(),
        types = meta.types.len(),
        methods = meta.total_methods,
        elapsed_ms = t_meta.elapsed().as_millis(),
        "IL2CPP metadata decrypted"
    );

    let t_schema = Instant::now();
    let all_sub_ids = archive.all_sub_ids();
    let registry = derive_schema_registry(&meta, game_version, &all_sub_ids)
        .map_err(|e| CliError::from_schema(e, "failed to derive SchemaRegistry"))?;
    info!(
        types = registry.types.len(),
        dispatchers = registry.dispatchers.len(),
        excel_files = registry.excel_files.len(),
        enums = registry.enums.len(),
        elapsed_ms = t_schema.elapsed().as_millis(),
        "SchemaRegistry derived"
    );

    let t_paths = Instant::now();
    let paths = derive_path_table(archive, &registry, meta.string_literals_slice())
        .map_err(|e| CliError::from_decode(e, "failed to derive HSRP PathTable"))?;
    info!(
        paths = paths.len(),
        elapsed_ms = t_paths.elapsed().as_millis(),
        "HSRP PathTable derived"
    );

    // Release IL2CPP metadata immediately to keep peak RAM low before loading Excel tables.
    drop(meta);

    if !no_cache {
        save_cached_schema(cache_dir, fingerprint, &registry)
            .map_err(|e| CliError::from_schema(e, "failed to save schema.hsrs.zst cache"))?;
        save_cached_paths(cache_dir, fingerprint, &paths)
            .map_err(|e| CliError::from_schema(e, "failed to save paths.hsrp.zst cache"))?;
        write_schema_meta_best_effort(
            cache_dir,
            fingerprint,
            game_version,
            design_revision,
            designv_md5,
            &registry,
            &paths,
        );
    }

    Ok((registry, paths, false))
}

fn write_schema_meta_best_effort(
    cache_dir: &Path,
    fingerprint: &str,
    game_version: &str,
    design_revision: u32,
    designv_md5: &str,
    registry: &SchemaRegistry,
    paths: &PathTable,
) {
    let Ok(dir) = schema_cache_dir(cache_dir, fingerprint) else {
        return;
    };
    let payload = json!({
        "fingerprint": fingerprint,
        "game_version": game_version,
        "design_data_revision": design_revision,
        "designv_md5": designv_md5,
        "types_count": registry.types.len(),
        "dispatchers_count": registry.dispatchers.len(),
        "dispatcher_slots_count": registry.total_dispatcher_slots(),
        "excel_files_count": registry.excel_files.len(),
        "enums_count": registry.enums.len(),
        "paths_count": paths.len(),
    });
    if let Ok(mut serialized) = serde_json::to_string_pretty(&payload) {
        serialized.push('\n');
        let meta_path = dir.join("meta.json");
        let part_path = dir.join(format!("meta.json.{}.part", std::process::id()));
        if fs::write(&part_path, serialized.as_bytes()).is_ok()
            && fs::rename(&part_path, &meta_path).is_err()
        {
            let _ = fs::remove_file(&part_path);
        }
    }
}

fn attach_asb_playables(args: &ExtractArgs, repo: &mut GameDataRepo<'_>) -> Result<(), CliError> {
    let asb_dir = args.game_dir.join(ASB_WINDOWS_REL_PATH);
    if !asb_dir.is_dir() {
        warn!(
            asb_dir = %asb_dir.display(),
            "local Asb directory is absent; continuing with DesignData-only fallback"
        );
        return Ok(());
    }

    let t_asb = Instant::now();
    let playable_paths = repo.collect_all_playable_paths();
    let asb_cache_dir = (!args.no_cache).then_some(args.cache_dir.as_path());

    match hsr_asb::extract_playables(
        &args.game_dir,
        &playable_paths,
        asb_cache_dir,
        args.rebuild_cache,
    ) {
        Ok(index) => {
            let st = &index.stats;
            info!(
                requested = st.requested_paths,
                resolved = st.resolved_paths,
                missing = st.missing_paths,
                block_files = st.block_files_read,
                bundles = st.bundles_unpacked,
                mr0k_bundles = st.mr0k_bundles,
                events = st.total_events,
                eof_warnings = st.total_eof_warnings,
                from_cache = st.loaded_from_cache,
                elapsed_ms = t_asb.elapsed().as_millis(),
                "hsr-asb .playable timelines ready"
            );
            repo.set_playables(index);
            Ok(())
        }
        Err(AsbError::MissingPath { path }) => {
            warn!(
                missing_path = %path.display(),
                "required local Asb file is absent; continuing with DesignData-only fallback"
            );
            Ok(())
        }
        Err(err) => Err(CliError::from_asb(
            err,
            "failed to extract local .playable timelines",
        )),
    }
}

#[derive(Debug)]
struct SchemaCacheEntry {
    fingerprint: String,
    schema_bytes: Option<u64>,
    paths_bytes: Option<u64>,
}

#[derive(Debug)]
struct AsbCacheEntry {
    fingerprint: String,
    playables_bytes: Option<u64>,
}

fn scan_schema_caches(cache_dir: &Path) -> Vec<SchemaCacheEntry> {
    let root = cache_dir.join("schema");
    let Ok(read_dir) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        let schema_bytes = fs::metadata(path.join(SCHEMA_CACHE_FILENAME))
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|m| m.len());
        let paths_bytes = fs::metadata(path.join(PATHS_CACHE_FILENAME))
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|m| m.len());
        entries.push(SchemaCacheEntry {
            fingerprint: name,
            schema_bytes,
            paths_bytes,
        });
    }
    entries.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));
    entries
}

fn scan_asb_caches(cache_dir: &Path) -> Vec<AsbCacheEntry> {
    let root = cache_dir.join("asb");
    let Ok(read_dir) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        let playables_bytes = fs::metadata(path.join("playables.zst"))
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|m| m.len());
        entries.push(AsbCacheEntry {
            fingerprint: name,
            playables_bytes,
        });
    }
    entries.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));
    entries
}

/// Executes `hsrdb info`: prints local `BinaryVersion`/`ClientConfig` and cache status under
/// `--cache-dir` (optionally formatted as pretty JSON with `--json`).
pub fn run_info(args: &InfoArgs) -> Result<(), CliError> {
    ensure_game_dir_exists(&args.game_dir)?;

    let game_info = resolve_game_info(&args.game_dir, &args.cache_dir)
        .map_err(|e| CliError::from_dispatch(e, "failed to inspect local game info and cache"))?;

    let asb_dir = args.game_dir.join(ASB_WINDOWS_REL_PATH);
    let asb_available = asb_dir.is_dir() && asb_dir.join("M_AsbV.bytes").is_file();
    let schema_caches = scan_schema_caches(&args.cache_dir);
    let asb_caches = scan_asb_caches(&args.cache_dir);

    let active_schema_fingerprint = game_info
        .cached_revisions
        .first()
        .and_then(|rev| compute_game_fingerprint(&args.game_dir, &rev.designv_md5).ok());
    let schema_cache_warm = active_schema_fingerprint.as_deref().is_some_and(|fp| {
        schema_caches
            .iter()
            .any(|e| e.fingerprint == fp && e.schema_bytes.is_some() && e.paths_bytes.is_some())
    });

    if args.json {
        print_info_json(
            args,
            &game_info,
            asb_available,
            active_schema_fingerprint.as_deref(),
            schema_cache_warm,
            &schema_caches,
            &asb_caches,
        )
    } else {
        print_info_human(
            args,
            &game_info,
            asb_available,
            schema_cache_warm,
            &schema_caches,
            &asb_caches,
        );
        Ok(())
    }
}

fn print_info_json(
    args: &InfoArgs,
    game_info: &hsr_dispatch::GameInfo,
    asb_available: bool,
    active_schema_fingerprint: Option<&str>,
    schema_cache_warm: bool,
    schema_caches: &[SchemaCacheEntry],
    asb_caches: &[AsbCacheEntry],
) -> Result<(), CliError> {
    let schema_json: Vec<serde_json::Value> = schema_caches
        .iter()
        .map(|e| {
            json!({
                "fingerprint": e.fingerprint,
                "schema_hsrs_bytes": e.schema_bytes,
                "paths_hsrp_bytes": e.paths_bytes,
            })
        })
        .collect();
    let asb_json: Vec<serde_json::Value> = asb_caches
        .iter()
        .map(|e| {
            json!({
                "fingerprint": e.fingerprint,
                "playables_zst_bytes": e.playables_bytes,
            })
        })
        .collect();

    let payload = json!({
        "game_dir": args.game_dir,
        "cache_dir": args.cache_dir,
        "game_version": format_game_version(&game_info.binary_version),
        "dispatch_version": game_info.dispatch_version,
        "binary_version": game_info.binary_version,
        "client_config": game_info.client_config,
        "local_design_revision": game_info.local_design_revision,
        "local_designv_md5": game_info.local_designv_md5,
        "local_asb_available": asb_available,
        "active_schema_fingerprint": active_schema_fingerprint,
        "schema_cache_warm": schema_cache_warm,
        "cached_designdata_revisions": game_info.cached_revisions,
        "cached_schemas": schema_json,
        "cached_asb": asb_json,
    });

    let out = serde_json::to_string_pretty(&payload).map_err(|e| {
        CliError::new(
            ExitCodeKind::General,
            anyhow::Error::new(e).context("failed to serialize info JSON"),
        )
    })?;
    println!("{out}");
    Ok(())
}

fn print_info_human(
    args: &InfoArgs,
    game_info: &hsr_dispatch::GameInfo,
    asb_available: bool,
    schema_cache_warm: bool,
    schema_caches: &[SchemaCacheEntry],
    asb_caches: &[AsbCacheEntry],
) {
    let bv = &game_info.binary_version;
    let cc = &game_info.client_config;

    println!("=== Local Game Installation ===");
    println!("Game Dir:              {}", args.game_dir.display());
    println!(
        "Client Version:        {} (branch: {}, rev: {}, pak: {})",
        format_game_version(bv),
        bv.branch,
        bv.revision,
        bv.pak_type
    );
    println!("Dispatch Version:      {}", game_info.dispatch_version);
    println!("Build ID:              {}", bv.build_id);
    println!("Dispatch Seed:         {}", bv.dispatch_seed);
    println!(
        "Client Config:         {} ({}, defines: {})",
        cc.channel_name, cc.bundle_identifier, cc.script_defines
    );
    println!(
        "Dispatch URLs:         {}",
        if cc.global_dispatch_url_list.is_empty() {
            "<none>".to_owned()
        } else {
            cc.global_dispatch_url_list.join(", ")
        }
    );
    if let Some(rev) = game_info.local_design_revision {
        let md5 = game_info
            .local_designv_md5
            .as_deref()
            .unwrap_or("<unknown>");
        println!("Local DesignData:      rev {rev} (md5: {md5})");
    } else {
        println!("Local DesignData:      <not present>");
    }
    println!(
        "Local Asb (.playable): {}",
        if asb_available {
            "available"
        } else {
            "absent (DesignData-only fallback)"
        }
    );

    println!();
    println!("=== Cache Status ({}) ===", args.cache_dir.display());
    if game_info.cached_revisions.is_empty() {
        println!("DesignData Cache:      <empty>");
    } else {
        println!(
            "DesignData Cache:      {} revision(s)",
            game_info.cached_revisions.len()
        );
        for rev in &game_info.cached_revisions {
            let langs = if rev.available_cached_languages.is_empty() {
                "<none>".to_owned()
            } else {
                rev.available_cached_languages.join(",")
            };
            println!(
                "  - rev {} (md5: {}): common {}/{}, langs [{}]",
                rev.revision,
                rev.designv_md5,
                rev.present_common_bundles,
                rev.total_common_bundles,
                langs
            );
        }
    }

    if schema_caches.is_empty() {
        println!("Schema Cache (HSRS/P): <empty>");
    } else {
        println!(
            "Schema Cache (HSRS/P): {} entry(s) (active warm: {})",
            schema_caches.len(),
            schema_cache_warm
        );
        for entry in schema_caches {
            let short_fp = &entry.fingerprint[..entry.fingerprint.len().min(16)];
            println!(
                "  - {}: schema.hsrs.zst={}, paths.hsrp.zst={}",
                short_fp,
                format_opt_bytes(entry.schema_bytes),
                format_opt_bytes(entry.paths_bytes)
            );
        }
    }

    if asb_caches.is_empty() {
        println!("ASB Playables Cache:   <empty>");
    } else {
        println!("ASB Playables Cache:   {} entry(s)", asb_caches.len());
        for entry in asb_caches {
            let short_fp = &entry.fingerprint[..entry.fingerprint.len().min(16)];
            println!(
                "  - {}: playables.zst={}",
                short_fp,
                format_opt_bytes(entry.playables_bytes)
            );
        }
    }
}

fn format_opt_bytes(opt: Option<u64>) -> String {
    match opt {
        Some(n) if n >= 1024 * 1024 => format!("{:.2} MiB", n as f64 / (1024.0 * 1024.0)),
        Some(n) if n >= 1024 => format!("{:.1} KiB", n as f64 / 1024.0),
        Some(n) => format!("{n} B"),
        None => "missing".to_owned(),
    }
}

/// Convenience helper for converting supported [`Language`] codes to strings (used in tests).
#[must_use]
#[cfg(test)]
pub fn language_codes(langs: &[Language]) -> Vec<&'static str> {
    langs.iter().map(|l| l.as_code()).collect()
}
