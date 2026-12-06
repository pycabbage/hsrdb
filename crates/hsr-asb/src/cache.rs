//! Versioned zstd-compressed cache (`<cache_dir>/asb/<fingerprint>/playables.zst`) with atomic
//! `.part` write + rename and strict binary round-trip encoding.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tracing::{debug, warn};

use crate::error::AsbError;
use crate::playable::{
    PlayableIndex, PlayableStats, PlayableTimeline, TimelineEvent, TimelineEventKind,
};

const CACHE_MAGIC: &[u8; 4] = b"HASB";
const CACHE_VERSION: u32 = 1;
const CACHE_SCHEMA_TAG: &[u8] = b"hsr-asb-playables-cache-v1";
const ZSTD_LEVEL: i32 = 3;

/// Computes the deterministic 32-hex-char SHA-256 fingerprint keying `<cache_dir>/asb/<fp>/`.
#[must_use]
pub(crate) fn compute_cache_fingerprint(
    asbv_md5: &str,
    blockv_md5: &str,
    unity_player_size: u64,
    unity_player_header: &[u8],
    sorted_unique_paths: &[String],
) -> String {
    let mut hasher = Sha256::new();
    feed_bytes(&mut hasher, CACHE_SCHEMA_TAG);
    feed_bytes(&mut hasher, asbv_md5.as_bytes());
    feed_bytes(&mut hasher, blockv_md5.as_bytes());
    hasher.update(unity_player_size.to_le_bytes());
    feed_bytes(&mut hasher, unity_player_header);
    hasher.update((sorted_unique_paths.len() as u64).to_le_bytes());
    for path in sorted_unique_paths {
        feed_bytes(&mut hasher, path.as_bytes());
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn feed_bytes(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// Returns the cache file path `<cache_dir>/asb/<fingerprint>/playables.zst`.
#[must_use]
pub(crate) fn cache_file_path(cache_dir: &Path, fingerprint: &str) -> PathBuf {
    cache_dir
        .join("asb")
        .join(fingerprint)
        .join("playables.zst")
}

/// Attempts to load a cached [`PlayableIndex`]. Returns `Ok(None)` if absent or corrupted/stale.
pub(crate) fn load_cache(
    cache_dir: &Path,
    fingerprint: &str,
) -> Result<Option<PlayableIndex>, AsbError> {
    let path = cache_file_path(cache_dir, fingerprint);
    if !path.is_file() {
        return Ok(None);
    }
    let compressed = fs::read(&path).map_err(|e| AsbError::io(&path, e))?;
    let raw = match zstd::stream::decode_all(compressed.as_slice()) {
        Ok(bytes) => bytes,
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "cached playables.zst failed zstd decode; rebuilding"
            );
            return Ok(None);
        }
    };
    match decode_index(&raw) {
        Ok(mut idx) => {
            idx.stats.loaded_from_cache = true;
            debug!(
                path = %path.display(),
                timelines = idx.timelines.len(),
                "loaded PlayableIndex from cache"
            );
            Ok(Some(idx))
        }
        Err(err) => {
            warn!(
                path = %path.display(),
                error = %err,
                "cached playables.zst invalid or schema-mismatched; rebuilding"
            );
            Ok(None)
        }
    }
}

/// Persists a [`PlayableIndex`] to `<cache_dir>/asb/<fingerprint>/playables.zst` atomically via
/// a sibling `.part` file + rename.
pub(crate) fn save_cache(
    cache_dir: &Path,
    fingerprint: &str,
    index: &PlayableIndex,
) -> Result<PathBuf, AsbError> {
    let final_path = cache_file_path(cache_dir, fingerprint);
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent).map_err(|e| AsbError::io(parent, e))?;
    }

    let raw = encode_index(index);
    let compressed = zstd::stream::encode_all(raw.as_slice(), ZSTD_LEVEL).map_err(|e| {
        AsbError::Decompression {
            codec: "Zstd",
            detail: format!("cache compression failed: {e}"),
        }
    })?;

    let part_path = final_path.with_extension(format!("zst.{}.part", std::process::id()));
    let write_res = (|| -> Result<(), AsbError> {
        let mut file = File::create(&part_path).map_err(|e| AsbError::io(&part_path, e))?;
        file.write_all(&compressed)
            .map_err(|e| AsbError::io(&part_path, e))?;
        file.flush().map_err(|e| AsbError::io(&part_path, e))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&part_path, &final_path) {
        let _ = fs::remove_file(&part_path);
        return Err(AsbError::io(&final_path, err));
    }

    debug!(
        path = %final_path.display(),
        compressed_bytes = compressed.len(),
        raw_bytes = raw.len(),
        "saved PlayableIndex cache"
    );
    Ok(final_path)
}

pub(crate) fn encode_index(index: &PlayableIndex) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + index.timelines.len() * 64);
    out.extend_from_slice(CACHE_MAGIC);
    put_u32(&mut out, CACHE_VERSION);

    let st = &index.stats;
    put_u64(&mut out, st.requested_paths as u64);
    put_u64(&mut out, st.resolved_paths as u64);
    put_u64(&mut out, st.missing_paths as u64);
    put_u64(&mut out, st.block_files_read as u64);
    put_u64(&mut out, st.compressed_bytes_read);
    put_u64(&mut out, st.bundles_unpacked as u64);
    put_u64(&mut out, st.mr0k_bundles as u64);
    put_u64(&mut out, st.total_events as u64);
    put_u64(&mut out, st.total_eof_warnings as u64);
    put_u64(&mut out, st.total_track_warnings as u64);
    put_u64(&mut out, st.total_unlinked_clips as u64);

    let mut entries: Vec<(&String, &PlayableTimeline)> = index.timelines.iter().collect();
    entries.sort_by_key(|(ka, _)| *ka);

    put_u32(&mut out, entries.len() as u32);
    for (key, tl) in entries {
        put_str(&mut out, key);
        put_str(&mut out, &tl.path);
        put_u32(&mut out, tl.eof_warnings);
        put_u32(&mut out, tl.track_warnings);
        put_u32(&mut out, tl.unlinked_clips);
        out.push(u8::from(tl.was_mr0k_encrypted));
        put_u32(&mut out, tl.events.len() as u32);
        for ev in &tl.events {
            put_u64(&mut out, ev.start_sec.to_bits());
            put_u64(&mut out, ev.duration_sec.to_bits());
            out.push(u8::from(ev.muted));
            encode_event_kind(&mut out, &ev.kind);
        }
    }
    out
}

fn encode_event_kind(out: &mut Vec<u8>, kind: &TimelineEventKind) {
    match kind {
        TimelineEventKind::TalkSentence {
            sentence_id,
            speaker_override,
            unique_name,
        } => {
            out.push(1);
            put_u32(out, *sentence_id);
            put_opt_str(out, speaker_override.as_deref());
            put_opt_str(out, unique_name.as_deref());
        }
        TimelineEventKind::ScreenTransferText { sentence_id } => {
            out.push(2);
            put_u32(out, *sentence_id);
        }
        TimelineEventKind::BattleTalk {
            sentence_id,
            speaker_override,
        } => {
            out.push(3);
            put_u32(out, *sentence_id);
            put_opt_str(out, speaker_override.as_deref());
        }
        TimelineEventKind::DebateTalk {
            sentence_id,
            testimony_name,
            unique_name,
        } => {
            out.push(4);
            put_u32(out, *sentence_id);
            put_opt_str(out, testimony_name.as_deref());
            put_opt_str(out, unique_name.as_deref());
        }
        TimelineEventKind::SimpleTalkMarker { sentence_id } => {
            out.push(5);
            put_u32(out, *sentence_id);
        }
        TimelineEventKind::LiveStreamText {
            open_live,
            name_hash64,
            title_hash64,
            default_audience_num,
        } => {
            out.push(6);
            out.push(u8::from(*open_live));
            put_opt_u64(out, *name_hash64);
            put_opt_u64(out, *title_hash64);
            put_u32(out, *default_audience_num);
        }
        TimelineEventKind::SdfText {
            sdf_text_id,
            character_unique_name,
        } => {
            out.push(7);
            put_u32(out, *sdf_text_id);
            put_opt_str(out, character_unique_name.as_deref());
        }
        TimelineEventKind::FateCaption {
            ui_param,
            caption_ids,
        } => {
            out.push(8);
            put_str(out, ui_param);
            put_u32(out, caption_ids.len() as u32);
            for &id in caption_ids {
                put_u32(out, id);
            }
        }
        TimelineEventKind::Danmu {
            text_group_id,
            image_group_id,
            gift_group_id,
        } => {
            out.push(9);
            put_u32(out, *text_group_id);
            put_u32(out, *image_group_id);
            put_u32(out, *gift_group_id);
        }
    }
}

pub(crate) fn decode_index(raw: &[u8]) -> Result<PlayableIndex, AsbError> {
    let mut r = Reader { buf: raw, pos: 0 };
    let magic = r.take(4)?;
    if magic != CACHE_MAGIC {
        return Err(AsbError::Cache {
            detail: format!("invalid cache magic {magic:?}"),
        });
    }
    let version = r.get_u32()?;
    if version != CACHE_VERSION {
        return Err(AsbError::Cache {
            detail: format!("unsupported cache version {version} (expected {CACHE_VERSION})"),
        });
    }

    let stats = PlayableStats {
        requested_paths: r.get_u64()? as usize,
        resolved_paths: r.get_u64()? as usize,
        missing_paths: r.get_u64()? as usize,
        block_files_read: r.get_u64()? as usize,
        compressed_bytes_read: r.get_u64()?,
        bundles_unpacked: r.get_u64()? as usize,
        mr0k_bundles: r.get_u64()? as usize,
        total_events: r.get_u64()? as usize,
        total_eof_warnings: r.get_u64()? as usize,
        total_track_warnings: r.get_u64()? as usize,
        total_unlinked_clips: r.get_u64()? as usize,
        loaded_from_cache: false,
    };

    let count = r.get_u32()? as usize;
    let mut timelines = HashMap::with_capacity(count);
    for _ in 0..count {
        let key = r.get_str()?;
        let path = r.get_str()?;
        let eof_warnings = r.get_u32()?;
        let track_warnings = r.get_u32()?;
        let unlinked_clips = r.get_u32()?;
        let was_mr0k_encrypted = r.get_bool()?;
        let ev_count = r.get_u32()? as usize;
        let mut events = Vec::with_capacity(ev_count);
        for _ in 0..ev_count {
            let start_sec = f64::from_bits(r.get_u64()?);
            let duration_sec = f64::from_bits(r.get_u64()?);
            let muted = r.get_bool()?;
            let kind = decode_event_kind(&mut r)?;
            events.push(TimelineEvent {
                start_sec,
                duration_sec,
                muted,
                kind,
            });
        }
        timelines.insert(
            key,
            PlayableTimeline {
                path,
                events,
                eof_warnings,
                track_warnings,
                unlinked_clips,
                was_mr0k_encrypted,
            },
        );
    }

    if r.pos != r.buf.len() {
        return Err(AsbError::Cache {
            detail: format!(
                "trailing cache bytes: consumed {} of {}",
                r.pos,
                r.buf.len()
            ),
        });
    }

    Ok(PlayableIndex { timelines, stats })
}

fn decode_event_kind(r: &mut Reader<'_>) -> Result<TimelineEventKind, AsbError> {
    match r.get_u8()? {
        1 => Ok(TimelineEventKind::TalkSentence {
            sentence_id: r.get_u32()?,
            speaker_override: r.get_opt_str()?,
            unique_name: r.get_opt_str()?,
        }),
        2 => Ok(TimelineEventKind::ScreenTransferText {
            sentence_id: r.get_u32()?,
        }),
        3 => Ok(TimelineEventKind::BattleTalk {
            sentence_id: r.get_u32()?,
            speaker_override: r.get_opt_str()?,
        }),
        4 => Ok(TimelineEventKind::DebateTalk {
            sentence_id: r.get_u32()?,
            testimony_name: r.get_opt_str()?,
            unique_name: r.get_opt_str()?,
        }),
        5 => Ok(TimelineEventKind::SimpleTalkMarker {
            sentence_id: r.get_u32()?,
        }),
        6 => Ok(TimelineEventKind::LiveStreamText {
            open_live: r.get_bool()?,
            name_hash64: r.get_opt_u64()?,
            title_hash64: r.get_opt_u64()?,
            default_audience_num: r.get_u32()?,
        }),
        7 => Ok(TimelineEventKind::SdfText {
            sdf_text_id: r.get_u32()?,
            character_unique_name: r.get_opt_str()?,
        }),
        8 => {
            let ui_param = r.get_str()?;
            let cnt = r.get_u32()? as usize;
            let mut caption_ids = Vec::with_capacity(cnt);
            for _ in 0..cnt {
                caption_ids.push(r.get_u32()?);
            }
            Ok(TimelineEventKind::FateCaption {
                ui_param,
                caption_ids,
            })
        }
        9 => Ok(TimelineEventKind::Danmu {
            text_group_id: r.get_u32()?,
            image_group_id: r.get_u32()?,
            gift_group_id: r.get_u32()?,
        }),
        other => Err(AsbError::Cache {
            detail: format!("unknown TimelineEventKind tag {other}"),
        }),
    }
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_u32(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

fn put_opt_str(out: &mut Vec<u8>, s: Option<&str>) {
    match s {
        Some(val) => {
            out.push(1);
            put_str(out, val);
        }
        None => out.push(0),
    }
}

fn put_opt_u64(out: &mut Vec<u8>, v: Option<u64>) {
    match v {
        Some(val) => {
            out.push(1);
            put_u64(out, val);
        }
        None => out.push(0),
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], AsbError> {
        let next = self.pos.checked_add(n).ok_or_else(|| AsbError::Cache {
            detail: "cache reader offset overflow".to_string(),
        })?;
        let slice = self
            .buf
            .get(self.pos..next)
            .ok_or_else(|| AsbError::Cache {
                detail: format!("unexpected cache EOF at {} (need {n} bytes)", self.pos),
            })?;
        self.pos = next;
        Ok(slice)
    }

    fn get_u8(&mut self) -> Result<u8, AsbError> {
        Ok(self.take(1)?[0])
    }

    fn get_bool(&mut self) -> Result<bool, AsbError> {
        Ok(self.get_u8()? != 0)
    }

    fn get_u32(&mut self) -> Result<u32, AsbError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn get_u64(&mut self) -> Result<u64, AsbError> {
        let s = self.take(8)?;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn get_str(&mut self) -> Result<String, AsbError> {
        let len = self.get_u32()? as usize;
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|e| AsbError::Cache {
            detail: format!("invalid UTF-8 in cache string: {e}"),
        })
    }

    fn get_opt_str(&mut self) -> Result<Option<String>, AsbError> {
        if self.get_bool()? {
            Ok(Some(self.get_str()?))
        } else {
            Ok(None)
        }
    }

    fn get_opt_u64(&mut self) -> Result<Option<u64>, AsbError> {
        if self.get_bool()? {
            Ok(Some(self.get_u64()?))
        } else {
            Ok(None)
        }
    }
}
