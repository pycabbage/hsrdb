//! Pure Safe Rust (`#![forbid(unsafe_code)]`) `AsbV` (`SRAM`) / `BlockV` (`SRBM`) / `ENCR`
//! `UnityFS` / dynamic `Mr0k` / Oodle bundle unpacker and `.playable` timeline dialogue extractor.

#![forbid(unsafe_code)]

mod cache;
mod error;
pub mod manifest;
pub mod mr0k;
pub mod playable;
mod serialized;
#[cfg(test)]
mod tests;
mod unityfs;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use tracing::{debug, info};

pub use error::AsbError;
pub use manifest::{
    ASB_WINDOWS_REL_PATH, AsbManifests, BundleSlice, ByteHash16, ResolvedManifestPaths,
    SramBlockEntry, SramBundleEntry, SramManifest, SrbmBlockEntry, SrbmManifest, SrmiManifest,
};
pub use mr0k::Mr0kKey;
pub use playable::{
    PlayableIndex, PlayableStats, PlayableTimeline, TimelineEvent, TimelineEventKind,
};

use mr0k::{Mr0kKeyPool, read_unity_player_header_fingerprint};

/// Extracts dialogue, subtitle, caption, and text events from the requested `.playable` timelines
/// in `game_dir`, seek-reading only the exact `.block` byte slices required.
///
/// When `cache_dir` is provided and `rebuild_cache` is `false`, a zstd-compressed index under
/// `<cache_dir>/asb/<fingerprint>/playables.zst` is reused if the `AsbV` MD5, `BlockV` MD5,
/// `UnityPlayer.dll` PE header/size, and requested path set match.
pub fn extract_playables(
    game_dir: &Path,
    playable_paths: &[String],
    cache_dir: Option<&Path>,
    rebuild_cache: bool,
) -> Result<PlayableIndex, AsbError> {
    extract_playables_with_cdn(game_dir, None, playable_paths, cache_dir, rebuild_cache)
}

/// Same as [`extract_playables`], optionally preferring CDN-cached `AsbV`/`BlockV` manifests (and
/// any downloaded CDN `.block` files) in `cdn_asb_dir`, falling back seamlessly to local `AsbV`
/// when a CDN `.block` is not present on disk.
pub fn extract_playables_with_cdn(
    game_dir: &Path,
    cdn_asb_dir: Option<&Path>,
    playable_paths: &[String],
    cache_dir: Option<&Path>,
    rebuild_cache: bool,
) -> Result<PlayableIndex, AsbError> {
    let unique_paths: Vec<String> = playable_paths
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    if unique_paths.is_empty() {
        return Ok(PlayableIndex::default());
    }

    let resolved = ResolvedManifestPaths::discover(game_dir, cdn_asb_dir)?;
    let unity_player_path = game_dir.join("UnityPlayer.dll");

    let fingerprint = if cache_dir.is_some() {
        let (up_size, up_hdr) = read_unity_player_header_fingerprint(&unity_player_path)?;
        Some(cache::compute_cache_fingerprint(
            &resolved.asbv_md5,
            &resolved.blockv_md5,
            up_size,
            &up_hdr,
            &unique_paths,
        ))
    } else {
        None
    };

    if let (Some(cdir), Some(fp)) = (cache_dir, fingerprint.as_deref())
        && !rebuild_cache
        && let Some(cached) = cache::load_cache(cdir, fp)?
    {
        return Ok(cached);
    }

    let manifests = AsbManifests::load(resolved)?;
    let plan = plan_block_jobs(&manifests, &unique_paths, cdn_asb_dir);

    debug!(
        requested = unique_paths.len(),
        resolved = plan.resolved_paths,
        missing = plan.missing_paths,
        block_files = plan.jobs.len(),
        bundles = plan.bundles_unpacked,
        compressed_bytes = plan.compressed_bytes_read,
        "starting parallel .playable seek-read & extraction"
    );

    let mr0k_pool = Mr0kKeyPool::new(unity_player_path);
    let block_files_read = plan.jobs.len();

    let per_block_results: Result<Vec<BlockExtractBatch>, AsbError> = plan
        .jobs
        .into_par_iter()
        .map(|job| extract_block_slices(&job.block_path, &job.slices, &mr0k_pool))
        .collect();
    let batches = per_block_results?;

    let index = assemble_index(
        batches,
        unique_paths.len(),
        plan.resolved_paths,
        plan.missing_paths,
        block_files_read,
        plan.compressed_bytes_read,
        plan.bundles_unpacked,
    );

    info!(
        resolved = index.stats.resolved_paths,
        bundles = index.stats.bundles_unpacked,
        mr0k_bundles = index.stats.mr0k_bundles,
        events = index.stats.total_events,
        eof_warnings = index.stats.total_eof_warnings,
        "extracted .playable timelines"
    );

    if let (Some(cdir), Some(fp)) = (cache_dir, fingerprint.as_deref()) {
        cache::save_cache(cdir, fp, &index)?;
    }

    Ok(index)
}

struct SliceJob {
    offset: u64,
    size: usize,
    paths: Vec<String>,
}

struct BlockJob {
    block_path: PathBuf,
    slices: Vec<SliceJob>,
}

struct BlockPlan {
    jobs: Vec<BlockJob>,
    resolved_paths: usize,
    missing_paths: usize,
    compressed_bytes_read: u64,
    bundles_unpacked: usize,
}

fn plan_block_jobs(
    manifests: &AsbManifests,
    unique_paths: &[String],
    cdn_asb_dir: Option<&Path>,
) -> BlockPlan {
    let mut by_block: BTreeMap<PathBuf, BTreeMap<(u64, usize), Vec<String>>> = BTreeMap::new();
    let mut resolved_paths = 0usize;
    let mut missing_paths = 0usize;

    for req_path in unique_paths {
        if let Some((block_path, slice)) = manifests.lookup_on_disk(req_path, cdn_asb_dir) {
            resolved_paths += 1;
            by_block
                .entry(block_path)
                .or_default()
                .entry((slice.block_offset, slice.bundle_size))
                .or_default()
                .push(req_path.clone());
        } else {
            missing_paths += 1;
        }
    }

    let mut compressed_bytes_read = 0u64;
    let mut bundles_unpacked = 0usize;
    let jobs = by_block
        .into_iter()
        .map(|(block_path, slices_map)| {
            let slices: Vec<SliceJob> = slices_map
                .into_iter()
                .map(|((offset, size), paths)| {
                    compressed_bytes_read += size as u64;
                    bundles_unpacked += 1;
                    SliceJob {
                        offset,
                        size,
                        paths,
                    }
                })
                .collect();
            BlockJob { block_path, slices }
        })
        .collect();

    BlockPlan {
        jobs,
        resolved_paths,
        missing_paths,
        compressed_bytes_read,
        bundles_unpacked,
    }
}

fn assemble_index(
    batches: Vec<BlockExtractBatch>,
    requested_paths: usize,
    resolved_paths: usize,
    missing_paths: usize,
    block_files_read: usize,
    compressed_bytes_read: u64,
    bundles_unpacked: usize,
) -> PlayableIndex {
    let mut timelines = HashMap::with_capacity(resolved_paths);
    let mut mr0k_bundles = 0usize;
    let mut total_events = 0usize;
    let mut total_eof_warnings = 0usize;
    let mut total_track_warnings = 0usize;
    let mut total_unlinked_clips = 0usize;

    for batch in batches {
        mr0k_bundles += batch.mr0k_bundles;
        for tl in batch.timelines {
            total_events += tl.events.len();
            total_eof_warnings += tl.eof_warnings as usize;
            total_track_warnings += tl.track_warnings as usize;
            total_unlinked_clips += tl.unlinked_clips as usize;
            timelines.insert(tl.path.clone(), tl);
        }
    }

    PlayableIndex {
        timelines,
        stats: PlayableStats {
            requested_paths,
            resolved_paths,
            missing_paths,
            block_files_read,
            compressed_bytes_read,
            bundles_unpacked,
            mr0k_bundles,
            total_events,
            total_eof_warnings,
            total_track_warnings,
            total_unlinked_clips,
            loaded_from_cache: false,
        },
    }
}

struct BlockExtractBatch {
    timelines: Vec<PlayableTimeline>,
    mr0k_bundles: usize,
}

fn extract_block_slices(
    block_path: &Path,
    jobs: &[SliceJob],
    mr0k_pool: &Mr0kKeyPool,
) -> Result<BlockExtractBatch, AsbError> {
    let mut file = File::open(block_path).map_err(|e| AsbError::io(block_path, e))?;
    let mut extractor = oozextract::Extractor::new();
    let mut slice_buf = Vec::new();
    let mut timelines = Vec::with_capacity(jobs.len());
    let mut mr0k_bundles = 0usize;

    for job in jobs {
        file.seek(SeekFrom::Start(job.offset))
            .map_err(|e| AsbError::io(block_path, e))?;
        slice_buf.resize(job.size, 0);
        file.read_exact(&mut slice_buf)
            .map_err(|e| AsbError::io(block_path, e))?;

        let cab = unityfs::unpack_encr_bundle(&slice_buf, mr0k_pool, &mut extractor)?;
        if cab.was_mr0k_encrypted {
            mr0k_bundles += 1;
        }

        if let Some((first_path, rest_paths)) = job.paths.split_first() {
            let base = playable::parse_playable_cab(first_path, &cab.data, cab.was_mr0k_encrypted)?;
            for alias_path in rest_paths {
                let mut cloned = base.clone();
                cloned.path.clone_from(alias_path);
                timelines.push(cloned);
            }
            timelines.push(base);
        }
    }

    Ok(BlockExtractBatch {
        timelines,
        mr0k_bundles,
    })
}
