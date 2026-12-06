//! Parallel MD5-verified `DesignData` CDN downloader, offline cache resolver,
//! and local/cache game-info inspector.

use crate::client::{DEFAULT_REGION, DispatchClient};
use crate::config::{BinaryVersion, ClientConfig, resolve_streaming_assets_dir};
use crate::error::DispatchError;
use hsr_designdata::{DesignVBundle, DesignVIndex, SrmiManifest, designv_sub_id};
use md5::{Digest, Md5};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// All 13 language tags shipped in Honkai: Star Rail `DesignData`.
pub const SUPPORTED_LANGUAGES: &[&str] = &[
    "cn", "cht", "en", "kr", "jp", "fr", "de", "es", "pt", "ru", "th", "vi", "id",
];

const STREAM_BUF_SIZE: usize = 64 * 1024;
const MAX_DOWNLOAD_ATTEMPTS: usize = 3;

/// Configuration for [`sync_design_data`] and [`CdnDownloader::sync_design_data`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadOptions {
    /// Root cache directory (e.g. `output/cache`); bundles are stored under
    /// `<cache_dir>/designdata/<revision>/Windows/`.
    pub cache_dir: PathBuf,
    /// Requested language tags (e.g. `["en", "jp", "cn"]`) or `["all"]`.
    pub languages: Vec<String>,
    /// Preferred gateway region (e.g. `"prod_official_asia"`).
    pub region: String,
    /// Maximum concurrent download workers (clamped to `1..=8`).
    pub jobs: usize,
    /// When `true`, skip all HTTP requests and resolve the highest valid cached revision.
    pub offline: bool,
    /// When `true`, also download/require untagged `StartTextMap` (`TextmapMain_*`) bundles.
    pub include_start_textmaps: bool,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        let jobs = thread::available_parallelism()
            .map_or(4, usize::from)
            .clamp(1, 8);
        Self {
            cache_dir: PathBuf::from("output").join("cache"),
            languages: vec!["en".to_owned(), "jp".to_owned(), "cn".to_owned()],
            region: DEFAULT_REGION.to_owned(),
            jobs,
            offline: false,
            include_start_textmaps: false,
        }
    }
}

/// Summary returned after syncing or resolving cached `DesignData`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedDesignData {
    /// `DesignData` patch revision (`SrmiManifest.patch_version`).
    pub revision: u32,
    /// Lowercase 32-char MD5 hex of `DesignV_{md5}.bytes`.
    pub designv_md5: String,
    /// Path to `<cache_dir>/designdata/<revision>/Windows/` ready for `DesignDataArchive::open`.
    pub windows_dir: PathBuf,
    /// Resolved `ex_resource_url` (present in online mode, `None` in offline mode).
    pub ex_resource_url: Option<String>,
    /// Number of files freshly downloaded from the CDN (index + bundles).
    pub downloaded_files: usize,
    /// Number of files satisfied from the local cache (index + bundles).
    pub cached_files: usize,
    /// Total verified bytes across the `DesignV` index and all selected bundles.
    pub total_bytes: u64,
}

/// Summary of a single cached `DesignData` revision discovered under `<cache_dir>/designdata/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedRevisionInfo {
    /// Revision number (`SrmiManifest.patch_version`).
    pub revision: u32,
    /// Lowercase 32-char MD5 hex of `DesignV_{md5}.bytes`.
    pub designv_md5: String,
    /// Directory containing `M_DesignV.bytes` and `DesignV_*.bytes`.
    pub windows_dir: PathBuf,
    /// Total bundle descriptors declared in `DesignV`.
    pub total_bundles: usize,
    /// Number of non-StartTextMap common bundles present on disk with matching sizes.
    pub present_common_bundles: usize,
    /// Total non-StartTextMap common bundles declared in `DesignV`.
    pub total_common_bundles: usize,
    /// Sorted list of language tags whose bundle files are present on disk with matching sizes.
    pub available_cached_languages: Vec<String>,
}

/// Aggregated local game metadata and cache status for `hsrdb info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameInfo {
    /// Inspected game directory.
    pub game_dir: PathBuf,
    /// Parsed `BinaryVersion.bytes`.
    pub binary_version: BinaryVersion,
    /// Parsed `ClientConfig.bytes`.
    pub client_config: ClientConfig,
    /// Derived `version` string used for `query_dispatch` / `query_gateway`.
    pub dispatch_version: String,
    /// Local `DesignData` revision from `StreamingAssets/DesignData/Windows/M_DesignV.bytes`, if present.
    pub local_design_revision: Option<u32>,
    /// Local `DesignV` MD5 from `StreamingAssets/DesignData/Windows/M_DesignV.bytes`, if present.
    pub local_designv_md5: Option<String>,
    /// Cached CDN revisions found under `<cache_dir>/designdata/`, sorted descending by revision.
    pub cached_revisions: Vec<CachedRevisionInfo>,
}

impl GameInfo {
    /// Serializes [`GameInfo`] as pretty-printed JSON.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

/// Parallel MD5-verified CDN downloader for `DesignData` bundles.
#[derive(Debug, Clone)]
pub struct CdnDownloader {
    client: DispatchClient,
}

impl CdnDownloader {
    /// Creates a new `CdnDownloader` backed by a fresh [`DispatchClient`].
    pub fn new() -> Result<Self, DispatchError> {
        Ok(Self {
            client: DispatchClient::new()?,
        })
    }

    /// Creates a `CdnDownloader` reusing an existing [`DispatchClient`].
    #[must_use]
    pub const fn with_client(client: DispatchClient) -> Self {
        Self { client }
    }

    /// Synchronizes `DesignData` bundles into `<cache_dir>/designdata/<rev>/Windows/`
    /// (or resolves the highest cached revision when `opts.offline` is `true`).
    pub fn sync_design_data(
        &self,
        game_dir: impl AsRef<Path>,
        opts: &DownloadOptions,
    ) -> Result<DownloadedDesignData, DispatchError> {
        if opts.offline {
            return resolve_offline_design_data(
                &opts.cache_dir,
                &opts.languages,
                opts.include_start_textmaps,
            );
        }

        let client_config = ClientConfig::load_from_game_dir(game_dir.as_ref())?;
        let binary_version = BinaryVersion::load_from_game_dir(game_dir.as_ref())?;
        let version = binary_version.dispatch_version(&client_config);

        let dispatch = self
            .client
            .query_dispatch(&client_config, &binary_version)?;
        let gateway = self.client.query_gateway_with_version(
            &dispatch,
            &version,
            &binary_version.dispatch_seed,
            &opts.region,
        )?;

        let ex_base = gateway.ex_resource_url.trim_end_matches('/').to_owned();
        let m_url = format!("{ex_base}/client/Windows/M_DesignV.bytes");
        let m_bytes = self.client.get_bytes(&m_url)?;
        let manifest = SrmiManifest::parse(&m_bytes)?;

        let revision = manifest.patch_version;
        let designv_md5 = manifest.content_hash.to_hex_string();
        let designv_filename = manifest.designv_filename();

        let windows_dir = opts
            .cache_dir
            .join("designdata")
            .join(revision.to_string())
            .join("Windows");
        fs::create_dir_all(&windows_dir).map_err(|source| DispatchError::Io {
            path: windows_dir.clone(),
            source,
        })?;

        let m_dest = windows_dir.join("M_DesignV.bytes");
        let existing_m_matches = fs::read(&m_dest).is_ok_and(|existing| existing == m_bytes);
        if !existing_m_matches {
            write_atomic(&m_dest, &m_bytes)?;
        }

        let designv_url = format!("{ex_base}/client/Windows/{designv_filename}");
        let designv_dest = windows_dir.join(&designv_filename);
        let designv_outcome = download_file_verified(
            &self.client,
            &designv_url,
            &designv_dest,
            &designv_filename,
            manifest.file_size,
            &designv_md5,
        )?;

        let designv_raw = fs::read(&designv_dest).map_err(|source| DispatchError::Io {
            path: designv_dest.clone(),
            source,
        })?;
        let index = DesignVIndex::parse(&designv_raw)?;

        let selected =
            select_required_bundles(&index, &opts.languages, opts.include_start_textmaps)?;
        let bundle_outcomes =
            download_bundles_parallel(&self.client, &ex_base, &windows_dir, &selected, opts.jobs)?;

        let mut downloaded_files = 0usize;
        let mut cached_files = 0usize;
        let mut total_bytes = 0u64;

        record_outcome(
            designv_outcome,
            &mut downloaded_files,
            &mut cached_files,
            &mut total_bytes,
        );
        for outcome in bundle_outcomes {
            record_outcome(
                outcome,
                &mut downloaded_files,
                &mut cached_files,
                &mut total_bytes,
            );
        }

        tracing::info!(
            revision,
            designv_md5 = %designv_md5,
            downloaded_files,
            cached_files,
            total_bytes,
            "DesignData sync complete"
        );

        Ok(DownloadedDesignData {
            revision,
            designv_md5,
            windows_dir,
            ex_resource_url: Some(ex_base),
            downloaded_files,
            cached_files,
            total_bytes,
        })
    }
}

/// Synchronizes `DesignData` bundles into `<cache_dir>/designdata/<rev>/Windows/`
/// (or resolves the highest cached revision when `opts.offline` is `true`).
pub fn sync_design_data(
    game_dir: impl AsRef<Path>,
    opts: &DownloadOptions,
) -> Result<DownloadedDesignData, DispatchError> {
    if opts.offline {
        return resolve_offline_design_data(
            &opts.cache_dir,
            &opts.languages,
            opts.include_start_textmaps,
        );
    }
    let downloader = CdnDownloader::new()?;
    downloader.sync_design_data(game_dir, opts)
}

/// Resolves the highest valid cached `DesignData` revision under `<cache_dir>/designdata/`
/// with zero network calls and verifies that all required bundles exist with exact file sizes.
pub fn resolve_offline_design_data(
    cache_dir: impl AsRef<Path>,
    languages: &[String],
    include_start_textmaps: bool,
) -> Result<DownloadedDesignData, DispatchError> {
    let cache_dir = cache_dir.as_ref();
    let candidates = discover_cached_windows_dirs(cache_dir)?;

    for windows_dir in candidates {
        let Some((manifest, index)) = load_valid_manifest_and_index(&windows_dir) else {
            continue;
        };

        let selected = select_required_bundles(&index, languages, include_start_textmaps)?;
        let mut total_bytes = manifest.file_size;
        let mut cached_files = 1usize; // DesignV index

        for bundle in selected {
            let path = bundle_dest_path(&windows_dir, bundle);
            let meta = fs::metadata(&path).map_err(|_| DispatchError::MissingCachedBundle {
                path: path.clone(),
                expected_size: bundle.file_size,
            })?;
            if !meta.is_file() || meta.len() != bundle.file_size {
                return Err(DispatchError::MissingCachedBundle {
                    path,
                    expected_size: bundle.file_size,
                });
            }
            total_bytes = total_bytes.saturating_add(bundle.file_size);
            cached_files += 1;
        }

        return Ok(DownloadedDesignData {
            revision: manifest.patch_version,
            designv_md5: manifest.content_hash.to_hex_string(),
            windows_dir,
            ex_resource_url: None,
            downloaded_files: 0,
            cached_files,
            total_bytes,
        });
    }

    Err(DispatchError::NoCachedDesignData {
        cache_dir: cache_dir.to_path_buf(),
    })
}

/// Inspects local game bootstrap configs (`BinaryVersion.bytes`, `ClientConfig.bytes`, optional
/// local `M_DesignV.bytes`) and any cached `DesignData` revisions under `cache_dir` (offline).
pub fn resolve_game_info(
    game_dir: impl AsRef<Path>,
    cache_dir: impl AsRef<Path>,
) -> Result<GameInfo, DispatchError> {
    let game_dir = game_dir.as_ref();
    let client_config = ClientConfig::load_from_game_dir(game_dir)?;
    let binary_version = BinaryVersion::load_from_game_dir(game_dir)?;
    let dispatch_version = binary_version.dispatch_version(&client_config);

    let local_m_path = resolve_streaming_assets_dir(game_dir)
        .join("DesignData")
        .join("Windows")
        .join("M_DesignV.bytes");
    let (local_design_revision, local_designv_md5) = fs::read(&local_m_path)
        .ok()
        .and_then(|raw| SrmiManifest::parse(&raw).ok())
        .map_or((None, None), |m| {
            (Some(m.patch_version), Some(m.content_hash.to_hex_string()))
        });

    let mut cached_revisions = Vec::new();
    for windows_dir in discover_cached_windows_dirs(cache_dir.as_ref())? {
        let Some((manifest, index)) = load_valid_manifest_and_index(&windows_dir) else {
            continue;
        };

        let start_tm_ids = build_start_textmap_sub_ids(&index);
        let mut present_common_bundles = 0usize;
        let mut total_common_bundles = 0usize;
        let mut available_cached_languages = Vec::new();

        for bundle in &index.bundles {
            let path = bundle_dest_path(&windows_dir, bundle);
            let present =
                fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == bundle.file_size);

            if bundle.tag.is_empty() {
                if !is_start_textmap_bundle(bundle, &start_tm_ids) {
                    total_common_bundles += 1;
                    if present {
                        present_common_bundles += 1;
                    }
                }
            } else if present && !available_cached_languages.contains(&bundle.tag) {
                available_cached_languages.push(bundle.tag.clone());
            }
        }
        available_cached_languages.sort();

        cached_revisions.push(CachedRevisionInfo {
            revision: manifest.patch_version,
            designv_md5: manifest.content_hash.to_hex_string(),
            windows_dir,
            total_bundles: index.bundles.len(),
            present_common_bundles,
            total_common_bundles,
            available_cached_languages,
        });
    }
    cached_revisions.sort_by_key(|a| std::cmp::Reverse(a.revision));

    Ok(GameInfo {
        game_dir: game_dir.to_path_buf(),
        binary_version,
        client_config,
        dispatch_version,
        local_design_revision,
        local_designv_md5,
        cached_revisions,
    })
}

/// Structurally selects all required bundles from a `DesignV` v4 index without hardcoding bundle
/// indices:
/// - All common (`tag == ""`) bundles, skipping `StartTextMap` (`TextmapMain_*`) bundles unless
///   `include_start_textmaps` is `true`.
/// - Language bundles (`tag != ""`) matching `languages` (or all language tags when `"all"` is
///   present).
pub fn select_required_bundles<'a>(
    index: &'a DesignVIndex,
    languages: &[String],
    include_start_textmaps: bool,
) -> Result<Vec<&'a DesignVBundle>, DispatchError> {
    let mut available_tags: Vec<String> = index
        .bundles
        .iter()
        .filter(|b| !b.tag.is_empty())
        .map(|b| b.tag.clone())
        .collect();
    available_tags.sort();
    available_tags.dedup();

    let select_all_langs = languages.iter().any(|l| l.eq_ignore_ascii_case("all"));
    let mut requested_langs = HashSet::new();
    if !select_all_langs {
        for raw in languages {
            let norm = raw.trim().to_ascii_lowercase();
            if norm.is_empty() {
                continue;
            }
            if !available_tags.iter().any(|t| t == &norm) {
                return Err(DispatchError::UnknownLanguage {
                    lang: norm,
                    available: available_tags,
                });
            }
            requested_langs.insert(norm);
        }
    }

    let start_tm_ids = build_start_textmap_sub_ids(index);
    let mut selected = Vec::new();
    for bundle in &index.bundles {
        if bundle.tag.is_empty() {
            if include_start_textmaps || !is_start_textmap_bundle(bundle, &start_tm_ids) {
                selected.push(bundle);
            }
        } else if select_all_langs || requested_langs.contains(&bundle.tag) {
            selected.push(bundle);
        }
    }
    Ok(selected)
}

/// Returns the full CDN download URL for a `DesignVBundle`.
#[must_use]
pub fn bundle_url(ex_resource_url: &str, bundle: &DesignVBundle) -> String {
    let base = ex_resource_url.trim_end_matches('/');
    format!("{base}/client/Windows/{}", bundle.relative_path())
}

/// Returns the local destination path under `windows_dir` for a `DesignVBundle`.
#[must_use]
pub fn bundle_dest_path(windows_dir: &Path, bundle: &DesignVBundle) -> PathBuf {
    if bundle.tag.is_empty() {
        windows_dir.join(format!("{}.bytes", bundle.md5_hex))
    } else {
        windows_dir
            .join(&bundle.tag)
            .join(format!("{}.bytes", bundle.md5_hex))
    }
}

/// Returns `true` when `bundle` is an untagged `StartTextMap` bundle whose entries all match
/// `BakedConfig/ExcelOutput/TextmapMain_<lang>.{bytes,binary_header.bytes}`.
#[must_use]
pub fn is_start_textmap_bundle<S: std::hash::BuildHasher>(
    bundle: &DesignVBundle,
    start_tm_sub_ids: &HashSet<u64, S>,
) -> bool {
    bundle.tag.is_empty()
        && !bundle.entries.is_empty()
        && bundle
            .entries
            .iter()
            .all(|entry| start_tm_sub_ids.contains(&entry.sub_id))
}

/// Builds the set of `xxHash64` `sub_id`s for `TextmapMain_<lang>` across all language tags
/// present in `index` plus [`SUPPORTED_LANGUAGES`].
#[must_use]
pub fn build_start_textmap_sub_ids(index: &DesignVIndex) -> HashSet<u64> {
    let mut langs: HashSet<&str> = SUPPORTED_LANGUAGES.iter().copied().collect();
    for bundle in &index.bundles {
        if !bundle.tag.is_empty() {
            langs.insert(bundle.tag.as_str());
        }
    }
    let mut ids = HashSet::with_capacity(langs.len() * 2);
    for lang in langs {
        ids.insert(designv_sub_id(&format!(
            "BakedConfig/ExcelOutput/TextmapMain_{lang}.bytes"
        )));
        ids.insert(designv_sub_id(&format!(
            "BakedConfig/ExcelOutput/TextmapMain_{lang}.binary_header.bytes"
        )));
    }
    ids
}

/// Computes the lowercase 32-char hexadecimal MD5 digest of an in-memory byte slice.
#[must_use]
pub fn md5_hex_bytes(data: &[u8]) -> String {
    let digest = Md5::digest(data);
    bytes_to_hex(&digest)
}

/// Streams a file from disk and returns `(byte_len, lowercase_md5_hex)`.
pub fn md5_hex_file(path: &Path) -> Result<(u64, String), DispatchError> {
    let file = File::open(path).map_err(|source| DispatchError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut reader = BufReader::with_capacity(STREAM_BUF_SIZE, file);
    let mut hasher = Md5::new();
    let mut buf = vec![0u8; STREAM_BUF_SIZE];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|source| DispatchError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    let digest = hasher.finalize();
    Ok((total, bytes_to_hex(&digest)))
}

// ---------------------------------------------------------------------------
// Internal helpers: atomic streaming download & cache discovery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub(crate) enum TransferOutcome {
    Downloaded(u64),
    Cached(u64),
}

fn download_bundles_parallel(
    client: &DispatchClient,
    ex_base: &str,
    windows_dir: &Path,
    selected: &[&DesignVBundle],
    jobs: usize,
) -> Result<Vec<TransferOutcome>, DispatchError> {
    let worker_count = jobs.clamp(1, 8);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(worker_count)
        .build()
        .map_err(|err| DispatchError::ThreadPoolBuild(err.to_string()))?;

    let outcomes: Vec<Result<TransferOutcome, DispatchError>> = pool.install(|| {
        selected
            .par_iter()
            .map(|bundle| {
                let url = bundle_url(ex_base, bundle);
                let dest = bundle_dest_path(windows_dir, bundle);
                let rel = bundle.relative_path();
                download_file_verified(client, &url, &dest, &rel, bundle.file_size, &bundle.md5_hex)
            })
            .collect()
    });
    outcomes.into_iter().collect()
}

fn record_outcome(
    outcome: TransferOutcome,
    downloaded_files: &mut usize,
    cached_files: &mut usize,
    total_bytes: &mut u64,
) {
    match outcome {
        TransferOutcome::Downloaded(bytes) => {
            *downloaded_files += 1;
            *total_bytes = total_bytes.saturating_add(bytes);
        }
        TransferOutcome::Cached(bytes) => {
            *cached_files += 1;
            *total_bytes = total_bytes.saturating_add(bytes);
        }
    }
}

pub(crate) fn download_file_verified(
    client: &DispatchClient,
    url: &str,
    dest: &Path,
    logical_name: &str,
    expected_size: u64,
    expected_md5: &str,
) -> Result<TransferOutcome, DispatchError> {
    if let Ok(meta) = fs::metadata(dest)
        && meta.is_file()
        && meta.len() == expected_size
    {
        let (actual_len, actual_md5) = md5_hex_file(dest)?;
        if actual_len == expected_size && actual_md5 == expected_md5 {
            tracing::debug!(file = logical_name, bytes = actual_len, "cache hit");
            return Ok(TransferOutcome::Cached(actual_len));
        }
        tracing::warn!(
            file = logical_name,
            actual_md5 = %actual_md5,
            expected_md5 = %expected_md5,
            "cached file MD5 mismatch; re-downloading"
        );
    }

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|source| DispatchError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let part_path = part_path_for(dest);
    let mut last_err = None;
    for attempt in 1..=MAX_DOWNLOAD_ATTEMPTS {
        match stream_to_part_and_verify(
            client,
            url,
            &part_path,
            dest,
            logical_name,
            expected_size,
            expected_md5,
        ) {
            Ok(bytes) => {
                tracing::debug!(file = logical_name, bytes, "downloaded and verified");
                return Ok(TransferOutcome::Downloaded(bytes));
            }
            Err(err) => {
                let _ = fs::remove_file(&part_path);
                let retryable = matches!(
                    err,
                    DispatchError::Http { .. }
                        | DispatchError::SizeMismatch { .. }
                        | DispatchError::Md5Mismatch { .. }
                );
                if !retryable || attempt == MAX_DOWNLOAD_ATTEMPTS {
                    return Err(err);
                }
                tracing::warn!(
                    file = logical_name,
                    attempt,
                    error = %err,
                    "download attempt failed; retrying"
                );
                last_err = Some(err);
                thread::sleep(Duration::from_millis(500 * attempt as u64));
            }
        }
    }

    Err(last_err.unwrap_or_else(|| DispatchError::SizeMismatch {
        path: logical_name.to_owned(),
        actual: 0,
        expected: expected_size,
    }))
}

fn stream_to_part_and_verify(
    client: &DispatchClient,
    url: &str,
    part_path: &Path,
    dest_path: &Path,
    logical_name: &str,
    expected_size: u64,
    expected_md5: &str,
) -> Result<u64, DispatchError> {
    let mut response = client.get_stream(url)?;
    let total = {
        let file = File::create(part_path).map_err(|source| DispatchError::Io {
            path: part_path.to_path_buf(),
            source,
        })?;
        let mut writer = BufWriter::with_capacity(STREAM_BUF_SIZE, file);
        let mut hasher = Md5::new();
        let mut buf = vec![0u8; STREAM_BUF_SIZE];
        let mut written = 0u64;

        loop {
            let n = response
                .read(&mut buf)
                .map_err(|source| DispatchError::Io {
                    path: part_path.to_path_buf(),
                    source,
                })?;
            if n == 0 {
                break;
            }
            writer
                .write_all(&buf[..n])
                .map_err(|source| DispatchError::Io {
                    path: part_path.to_path_buf(),
                    source,
                })?;
            hasher.update(&buf[..n]);
            written = written.saturating_add(n as u64);
        }

        writer.flush().map_err(|source| DispatchError::Io {
            path: part_path.to_path_buf(),
            source,
        })?;

        if written != expected_size {
            return Err(DispatchError::SizeMismatch {
                path: logical_name.to_owned(),
                actual: written,
                expected: expected_size,
            });
        }

        let actual_md5 = bytes_to_hex(&hasher.finalize());
        if actual_md5 != expected_md5 {
            return Err(DispatchError::Md5Mismatch {
                path: logical_name.to_owned(),
                actual: actual_md5,
                expected: expected_md5.to_owned(),
            });
        }
        written
    };

    fs::rename(part_path, dest_path).map_err(|source| DispatchError::Io {
        path: dest_path.to_path_buf(),
        source,
    })?;
    Ok(total)
}

/// Atomically writes `data` to `dest` via a sibling `.part` file and rename.
pub(crate) fn write_atomic(dest: &Path, data: &[u8]) -> Result<(), DispatchError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|source| DispatchError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let part = part_path_for(dest);
    let write_res = (|| -> Result<(), DispatchError> {
        let mut f = File::create(&part).map_err(|source| DispatchError::Io {
            path: part.clone(),
            source,
        })?;
        f.write_all(data).map_err(|source| DispatchError::Io {
            path: part.clone(),
            source,
        })?;
        f.flush().map_err(|source| DispatchError::Io {
            path: part.clone(),
            source,
        })?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&part);
        return Err(err);
    }
    fs::rename(&part, dest).map_err(|source| {
        let _ = fs::remove_file(&part);
        DispatchError::Io {
            path: dest.to_path_buf(),
            source,
        }
    })
}

fn part_path_for(dest: &Path) -> PathBuf {
    let mut os = OsString::from(dest.as_os_str());
    os.push(".part");
    PathBuf::from(os)
}

fn discover_cached_windows_dirs(cache_dir: &Path) -> Result<Vec<PathBuf>, DispatchError> {
    let dd_root = cache_dir.join("designdata");
    let mut numeric_revs: Vec<(u32, PathBuf)> = Vec::new();

    if dd_root.is_dir() {
        let entries = fs::read_dir(&dd_root).map_err(|source| DispatchError::Io {
            path: dd_root.clone(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| DispatchError::Io {
                path: dd_root.clone(),
                source,
            })?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Some(rev) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|s| s.parse::<u32>().ok())
            {
                let win_dir = path.join("Windows");
                if win_dir.is_dir() {
                    numeric_revs.push((rev, win_dir));
                } else if path.join("M_DesignV.bytes").is_file() {
                    numeric_revs.push((rev, path));
                }
            }
        }
        numeric_revs.sort_by_key(|a| std::cmp::Reverse(a.0));
        return Ok(numeric_revs.into_iter().map(|(_, p)| p).collect());
    }

    // Fallback when a caller passes a direct DesignData or Windows directory.
    let mut fallback = Vec::new();
    let win_sub = cache_dir.join("Windows");
    if win_sub.join("M_DesignV.bytes").is_file() {
        fallback.push(win_sub);
    } else if cache_dir.join("M_DesignV.bytes").is_file() {
        fallback.push(cache_dir.to_path_buf());
    }
    Ok(fallback)
}

fn load_valid_manifest_and_index(windows_dir: &Path) -> Option<(SrmiManifest, DesignVIndex)> {
    let m_raw = fs::read(windows_dir.join("M_DesignV.bytes")).ok()?;
    let manifest = SrmiManifest::parse(&m_raw).ok()?;
    let dv_path = windows_dir.join(manifest.designv_filename());
    let dv_meta = fs::metadata(&dv_path).ok()?;
    if !dv_meta.is_file() || dv_meta.len() != manifest.file_size {
        return None;
    }
    let dv_raw = fs::read(&dv_path).ok()?;
    let index = DesignVIndex::parse(&dv_raw).ok()?;
    Some((manifest, index))
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0F)]));
    }
    out
}
