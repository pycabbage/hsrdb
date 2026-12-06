//! `TrackAsset` and dialogue/text `PlayableAsset` clip decoders for HSR `.playable` timelines.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::error::AsbError;
use crate::serialized::{BinCursor, parse_serialized_file};

/// Discriminated payload for all 9 verified dialogue, subtitle, caption, and text clip classes
/// inside HSR `.playable` timelines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimelineEventKind {
    /// `RPGTools.Timeline.PlaySimpleTalkClip` — primary spoken dialogue line.
    TalkSentence {
        /// `TalkSentenceConfig` ID.
        sentence_id: u32,
        /// Optional `Style.SpeakerID` override (present when non-empty).
        speaker_override: Option<String>,
        /// Optional actor `UniqueName` (present when non-empty).
        unique_name: Option<String>,
    },
    /// `RPGTools.Timeline.ScreenTransferTextClip` — black-screen narrative / location card.
    ScreenTransferText {
        /// `TalkSentenceConfig` ID.
        sentence_id: u32,
    },
    /// `RPGTools.Timeline.BattlePerform.BPTalkClip` — mid-battle cutscene dialogue line.
    BattleTalk {
        /// `TalkSentenceConfig` ID.
        sentence_id: u32,
        /// Optional `Style.SpeakerID` override (present when non-empty).
        speaker_override: Option<String>,
    },
    /// `RPGTools.Timeline.DebateClip` — testimony/debate dialogue line.
    DebateTalk {
        /// `TalkSentenceConfig` ID.
        sentence_id: u32,
        /// Optional `TestimonyName`.
        testimony_name: Option<String>,
        /// Optional actor `UniqueName`.
        unique_name: Option<String>,
    },
    /// `RPGTools.Timeline.SimpleTalkMarkerClip` — pause marker referencing a `PlayOptionTalk` ID.
    SimpleTalkMarker {
        /// `ReferenceOptionTalkID` (always non-zero when emitted).
        sentence_id: u32,
    },
    /// `RPGTools.Timeline.LiveStreamSwitchClip` — 4.x livestream channel/title `TextID` hashes.
    LiveStreamText {
        /// Whether the clip opens the livestream UI.
        open_live: bool,
        /// `Name.hash64` (`TextMap` 64-bit hash), if non-zero.
        name_hash64: Option<u64>,
        /// `Title.hash64` (`TextMap` 64-bit hash), if non-zero.
        title_hash64: Option<u64>,
        /// Default audience count.
        default_audience_num: u32,
    },
    /// `RPGTools.Timeline.ShowSDFTextClip` — 3D world floating SDF text.
    SdfText {
        /// `Config.SDFTextID` (a subset maps to `TalkSentenceConfig`).
        sdf_text_id: u32,
        /// Optional `CharacterUniqueName`.
        character_unique_name: Option<String>,
    },
    /// `RPGTools.Timeline.ShowFateShowCaptionDialogClip` — silent-film caption sequence.
    FateCaption {
        /// Raw pipe-delimited `UIParam` string (e.g., `"105006001|105006002"`).
        ui_param: String,
        /// Parsed numeric caption IDs from `UIParam`.
        caption_ids: Vec<u32>,
    },
    /// `RPGTools.Timeline.DanmuAddSequenceClip` — 4.x livestream bullet-comment sequence.
    Danmu {
        /// Text danmu group ID.
        text_group_id: u32,
        /// Image danmu group ID.
        image_group_id: u32,
        /// Gift danmu group ID.
        gift_group_id: u32,
    },
}

impl TimelineEventKind {
    /// Returns the `TalkSentenceID` for the 4 primary dialogue clip kinds (`TalkSentence`,
    /// `ScreenTransferText`, `BattleTalk`, `DebateTalk`).
    #[must_use]
    pub const fn primary_sentence_id(&self) -> Option<u32> {
        match *self {
            Self::TalkSentence { sentence_id, .. }
            | Self::ScreenTransferText { sentence_id }
            | Self::BattleTalk { sentence_id, .. }
            | Self::DebateTalk { sentence_id, .. } => Some(sentence_id),
            Self::SimpleTalkMarker { .. }
            | Self::LiveStreamText { .. }
            | Self::SdfText { .. }
            | Self::FateCaption { .. }
            | Self::Danmu { .. } => None,
        }
    }

    /// Returns the speaker override if set on this event.
    #[must_use]
    pub fn speaker_override(&self) -> Option<&str> {
        match self {
            Self::TalkSentence {
                speaker_override, ..
            }
            | Self::BattleTalk {
                speaker_override, ..
            } => speaker_override.as_deref(),
            _ => None,
        }
    }

    /// Returns any 64-bit `TextMap` hashes carried by this event (e.g., `LiveStreamText`).
    #[must_use]
    pub fn text_hash64s(&self) -> Vec<u64> {
        match *self {
            Self::LiveStreamText {
                name_hash64,
                title_hash64,
                ..
            } => {
                let mut out = Vec::with_capacity(2);
                if let Some(h) = name_hash64 {
                    out.push(h);
                }
                if let Some(h) = title_hash64 {
                    out.push(h);
                }
                out
            }
            _ => Vec::new(),
        }
    }
}

/// A single extracted clip event positioned on a `.playable` timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineEvent {
    /// Clip start timestamp (`m_Start`) in seconds (`-1.0` if unlinked from any `TrackAsset`).
    pub start_sec: f64,
    /// Clip duration (`m_Duration`) in seconds.
    pub duration_sec: f64,
    /// Whether the parent `TrackAsset` had `m_Muted == true`.
    pub muted: bool,
    /// Clip payload.
    pub kind: TimelineEventKind,
}

/// Extracted and sorted timeline events for a single `.playable` asset path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayableTimeline {
    /// Requested `.playable` asset path.
    pub path: String,
    /// Events sorted deterministically by `(start_sec, original_clip_index)`.
    pub events: Vec<TimelineEvent>,
    /// Number of clips skipped due to strict EOF validation mismatch (v4.8+ drift detector).
    pub eof_warnings: u32,
    /// Number of candidate dialogue tracks that failed to parse.
    pub track_warnings: u32,
    /// Number of primary dialogue clips not linked to a `TrackAsset` clip entry.
    pub unlinked_clips: u32,
    /// Whether the source `ENCR` bundle contained at least one `Mr0k`-encrypted block.
    pub was_mr0k_encrypted: bool,
}

impl PlayableTimeline {
    /// Iterates over non-muted primary dialogue events (`TalkSentence`, `ScreenTransferText`,
    /// `BattleTalk`, `DebateTalk`) in sorted timeline order.
    pub fn primary_dialogue_events(&self) -> impl Iterator<Item = &TimelineEvent> {
        self.events
            .iter()
            .filter(|ev| !ev.muted && ev.kind.primary_sentence_id().is_some())
    }
}

/// Aggregate statistics reported by [`crate::extract_playables`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayableStats {
    /// Number of unique `.playable` paths requested.
    pub requested_paths: usize,
    /// Number of requested paths resolved in `AsbV` and present on disk.
    pub resolved_paths: usize,
    /// Number of requested paths missing from `AsbV` or missing their `.block` on disk.
    pub missing_paths: usize,
    /// Number of distinct `.block` files seek-read.
    pub block_files_read: usize,
    /// Total compressed bytes seek-read across those `.block` files.
    pub compressed_bytes_read: u64,
    /// Number of unique `ENCR` bundles unpacked.
    pub bundles_unpacked: usize,
    /// Number of unpacked bundles that used `Mr0k` encryption.
    pub mr0k_bundles: usize,
    /// Total timeline events extracted across all timelines.
    pub total_events: usize,
    /// Total clip EOF drift warnings encountered.
    pub total_eof_warnings: usize,
    /// Total track parse warnings encountered.
    pub total_track_warnings: usize,
    /// Total primary dialogue clips unlinked from any `TrackAsset`.
    pub total_unlinked_clips: usize,
    /// True if the index was loaded directly from the zstd cache.
    pub loaded_from_cache: bool,
}

/// Extracted index of `.playable` timelines keyed by requested `.playable` path.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayableIndex {
    /// Map of `.playable` asset path -> parsed timeline.
    pub timelines: HashMap<String, PlayableTimeline>,
    /// Extraction and cache statistics.
    pub stats: PlayableStats,
}

impl PlayableIndex {
    /// Looks up a timeline by exact path, falling back to slash-normalized path.
    #[must_use]
    pub fn get(&self, path: &str) -> Option<&PlayableTimeline> {
        if let Some(tl) = self.timelines.get(path) {
            return Some(tl);
        }
        let normalized = path.trim().replace('\\', "/");
        let stripped = normalized.trim_start_matches('/');
        self.timelines.get(stripped)
    }
}

/// Timing entry extracted from a `TrackAsset`'s `m_Clips` list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TrackClipTiming {
    pub(crate) start_sec: f64,
    pub(crate) duration_sec: f64,
    pub(crate) asset_path_id: i64,
}

/// Parsed `TrackAsset` mute flag and clip timing list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ParsedTrackClips {
    pub(crate) muted: bool,
    pub(crate) clips: Vec<TrackClipTiming>,
}

/// Parses a `UnityEngine.Timeline.TrackAsset` prefix + `m_Clips` array.
#[must_use]
pub(crate) fn parse_track_clips(body: &[u8]) -> Option<ParsedTrackClips> {
    let mut c = BinCursor::new(body);
    let _ver = c.read_i32()?;
    let _anim = c.pptr()?;
    let _toggled = c.bool4()?;
    let _del_item_lock = c.bool4()?;
    let _add_item_lock = c.bool4()?;
    let _drag_lock = c.bool4()?;
    let _del_track_lock = c.bool4()?;
    let _add_track_lock = c.bool4()?;
    let _locked = c.bool4()?;
    let m_muted = c.bool4()?;
    let _custom_tp = c.unity_str()?;
    let _curves = c.pptr()?;
    let _parent = c.pptr()?;

    let child_cnt_i32 = c.read_i32()?;
    let child_cnt = usize::try_from(child_cnt_i32).ok()?;
    if child_cnt > 10_000 {
        return None;
    }
    for _ in 0..child_cnt {
        let _ = c.pptr()?;
    }

    let _char_name = c.unity_str()?;
    let _node_path = c.unity_str()?;

    let clip_cnt_i32 = c.read_i32()?;
    let clip_cnt = usize::try_from(clip_cnt_i32).ok()?;
    if clip_cnt > 10_000 {
        return None;
    }
    let mut clips = Vec::with_capacity(clip_cnt);
    for _ in 0..clip_cnt {
        let _cver = c.read_i32()?;
        let m_start = c.read_f64()?;
        let _clip_in = c.read_f64()?;
        let (_afid, apid) = c.pptr()?;
        let m_dur = c.read_f64()?;
        let _tscale = c.read_f64()?;
        let _ptrack = c.pptr()?;
        c.skip(32)?; // easeIn, easeOut, blendIn, blendOut (4 × f64)
        c.skip_anim_curve()?; // m_MixInCurve
        c.skip_anim_curve()?; // m_MixOutCurve
        c.skip(8)?; // blendInCurveMode, blendOutCurveMode
        let ep_cnt_i32 = c.read_i32()?;
        let ep_cnt = usize::try_from(ep_cnt_i32).ok()?;
        if ep_cnt > 1_000 {
            return None;
        }
        for _ in 0..ep_cnt {
            let _ = c.unity_str()?;
        }
        let _ac = c.pptr()?;
        let _rec = c.bool4()?;
        c.skip(8)?; // post/pre extrap modes
        c.skip(16)?; // post/pre extrap times
        let _disp = c.unity_str()?;
        clips.push(TrackClipTiming {
            start_sec: m_start,
            duration_sec: m_dur,
            asset_path_id: apid,
        });
    }
    Some(ParsedTrackClips {
        muted: m_muted,
        clips,
    })
}

fn is_dialogue_track_class(cls: &str) -> bool {
    matches!(
        cls,
        "RPGTools.Timeline.PlaySimpleTalkTrack"
            | "RPGTools.Timeline.BattlePerform.BPTalkTrack"
            | "RPGTools.Timeline.DebateTrack"
            | "RPGTools.Timeline.PlayScreenTransferTrack"
            | "RPGTools.Timeline.ShowDialogTrack"
            | "RPGTools.Timeline.LiveStreamSwitchTrack"
            | "RPGTools.Timeline.PropSDFTextTrack"
            | "RPGTools.Timeline.DanmuTrack"
    ) || (cls.ends_with("Track")
        && (cls.contains("Danmu")
            || cls.contains("Talk")
            || cls.contains("Text")
            || cls.contains("Caption")
            || cls.contains("Dialog")))
}

fn non_empty(s: String) -> Option<String> {
    if s.is_empty() { None } else { Some(s) }
}

/// Outcome of decoding a single clip `MonoBehaviour` body.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ClipDecodeResult {
    /// Clip decoded cleanly with exact EOF and produced an event.
    Event(TimelineEventKind),
    /// Clip decoded cleanly with exact EOF, but carried no active payload (e.g., marker ID 0).
    Empty,
    /// Clip class is not one of the 9 dialogue/text clip classes.
    Ignored,
    /// Clip failed strict EOF validation (potential schema drift in future game versions).
    EofDrift {
        /// Bytes consumed before mismatch or EOF.
        pos: usize,
        /// Total body length.
        len: usize,
    },
}

/// Decodes one of the 9 verified dialogue/text clip classes with strict EOF validation.
#[must_use]
pub(crate) fn decode_clip_body(class_name: &str, body: &[u8]) -> ClipDecodeResult {
    match class_name {
        "RPGTools.Timeline.PlaySimpleTalkClip" => decode_play_simple_talk(body),
        "RPGTools.Timeline.ScreenTransferTextClip" => decode_screen_transfer_text(body),
        "RPGTools.Timeline.BattlePerform.BPTalkClip" => decode_bp_talk(body),
        "RPGTools.Timeline.DebateClip" => decode_debate(body),
        "RPGTools.Timeline.SimpleTalkMarkerClip" => decode_simple_talk_marker(body),
        "RPGTools.Timeline.LiveStreamSwitchClip" => decode_live_stream_switch(body),
        "RPGTools.Timeline.ShowSDFTextClip" => decode_show_sdf_text(body),
        "RPGTools.Timeline.ShowFateShowCaptionDialogClip" => decode_fate_caption(body),
        "RPGTools.Timeline.DanmuAddSequenceClip" => decode_danmu(body),
        _ => ClipDecodeResult::Ignored,
    }
}

fn decode_play_simple_talk(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<TimelineEventKind> {
        let _use_text_opt = c.read_i32()?;
        let _text_speed = c.read_f32()?;
        let sentence_id = c.read_u32()?;
        let _prot = c.read_f32()?;
        let _ftn = c.read_f32()?;
        let _typer = c.read_i32()?;
        let _style_type = c.read_i32()?;
        let speaker = c.unity_str()?;
        let _bm = c.bool4()?;
        let _bmc = c.read_i32()?;
        let _nfbm = c.bool4()?;
        let _bmfd = c.read_f32()?;
        let _pbv = c.bool4()?;
        let _ftnpe = c.bool4()?;
        let _hpt = c.bool4()?;
        let uname = c.unity_str()?;
        let _u3d = c.bool4()?;
        let _udmt = c.bool4()?;
        if !c.is_eof() {
            return None;
        }
        Some(TimelineEventKind::TalkSentence {
            sentence_id,
            speaker_override: non_empty(speaker),
            unique_name: non_empty(uname),
        })
    })();
    match parsed {
        Some(kind) => ClipDecodeResult::Event(kind),
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

fn decode_screen_transfer_text(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<TimelineEventKind> {
        let sentence_id = c.read_u32()?;
        let _can_pause = c.bool4()?;
        let _not_auto = c.bool4()?;
        let _play_voice = c.bool4()?;
        if !c.is_eof() {
            return None;
        }
        Some(TimelineEventKind::ScreenTransferText { sentence_id })
    })();
    match parsed {
        Some(kind) => ClipDecodeResult::Event(kind),
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

fn decode_bp_talk(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<TimelineEventKind> {
        let sentence_id = c.read_u32()?;
        let _hpt = c.bool4()?;
        let _pt = c.read_f32()?;
        let _pbv = c.bool4()?;
        let _ftn = c.read_f32()?;
        let _style_type = c.read_i32()?;
        let speaker = c.unity_str()?;
        if !c.is_eof() {
            return None;
        }
        Some(TimelineEventKind::BattleTalk {
            sentence_id,
            speaker_override: non_empty(speaker),
        })
    })();
    match parsed {
        Some(kind) => ClipDecodeResult::Event(kind),
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

fn decode_debate(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<TimelineEventKind> {
        let testimony = c.unity_str()?;
        let _text_speed = c.read_f32()?;
        let sentence_id = c.read_u32()?;
        let _pt = c.read_f32()?;
        let _ftn = c.read_f32()?;
        let _typer = c.read_i32()?;
        let uname = c.unity_str()?;
        let _udmt = c.bool4()?;
        if !c.is_eof() {
            return None;
        }
        Some(TimelineEventKind::DebateTalk {
            sentence_id,
            testimony_name: non_empty(testimony),
            unique_name: non_empty(uname),
        })
    })();
    match parsed {
        Some(kind) => ClipDecodeResult::Event(kind),
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

fn decode_simple_talk_marker(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<Option<TimelineEventKind>> {
        let _hide_all = c.bool4()?;
        let _dont_hide = c.read_i32()?;
        let _bm = c.bool4()?;
        let _bmc = c.read_i32()?;
        let _nfbm = c.bool4()?;
        let _bmfd = c.read_f32()?;
        let ref_opt_id = c.read_u32()?;
        if !c.is_eof() {
            return None;
        }
        if ref_opt_id == 0 {
            Some(None)
        } else {
            Some(Some(TimelineEventKind::SimpleTalkMarker {
                sentence_id: ref_opt_id,
            }))
        }
    })();
    match parsed {
        Some(Some(kind)) => ClipDecodeResult::Event(kind),
        Some(None) => ClipDecodeResult::Empty,
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

fn decode_live_stream_switch(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<Option<TimelineEventKind>> {
        let open_live = c.bool4()?;
        let _name_hash32 = c.read_i32()?;
        let name_hash64 = c.read_u64()?;
        let _title_hash32 = c.read_i32()?;
        let title_hash64 = c.read_u64()?;
        let _icon_path = c.unity_str()?;
        let default_audience_num = c.read_u32()?;
        let _transition_type = c.read_i32()?;
        if !c.is_eof() {
            return None;
        }
        if name_hash64 == 0 && title_hash64 == 0 {
            Some(None)
        } else {
            Some(Some(TimelineEventKind::LiveStreamText {
                open_live,
                name_hash64: (name_hash64 != 0).then_some(name_hash64),
                title_hash64: (title_hash64 != 0).then_some(title_hash64),
                default_audience_num,
            }))
        }
    })();
    match parsed {
        Some(Some(kind)) => ClipDecodeResult::Event(kind),
        Some(None) => ClipDecodeResult::Empty,
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

fn decode_show_sdf_text(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<TimelineEventKind> {
        let uname = c.unity_str()?;
        let sdf_text_id = c.read_u32()?;
        let _anim_param = c.unity_str()?;
        c.skip(36)?;
        if !c.is_eof() {
            return None;
        }
        Some(TimelineEventKind::SdfText {
            sdf_text_id,
            character_unique_name: non_empty(uname),
        })
    })();
    match parsed {
        Some(kind) => ClipDecodeResult::Event(kind),
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

fn decode_fate_caption(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<TimelineEventKind> {
        let _lua_path = c.unity_str()?;
        let ui_param = c.unity_str()?;
        if !c.is_eof() {
            return None;
        }
        let caption_ids = ui_param
            .split('|')
            .filter_map(|part| part.trim().parse::<u32>().ok())
            .collect();
        Some(TimelineEventKind::FateCaption {
            ui_param,
            caption_ids,
        })
    })();
    match parsed {
        Some(kind) => ClipDecodeResult::Event(kind),
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

fn decode_danmu(body: &[u8]) -> ClipDecodeResult {
    let mut c = BinCursor::new(body);
    let parsed = (|| -> Option<TimelineEventKind> {
        let text_group_id = c.read_u32()?;
        let image_group_id = c.read_u32()?;
        let gift_group_id = c.read_u32()?;
        if !c.is_eof() {
            return None;
        }
        Some(TimelineEventKind::Danmu {
            text_group_id,
            image_group_id,
            gift_group_id,
        })
    })();
    match parsed {
        Some(kind) => ClipDecodeResult::Event(kind),
        None => ClipDecodeResult::EofDrift {
            pos: c.pos(),
            len: body.len(),
        },
    }
}

/// Parses an unpacked `.playable` `SerializedFile` CAB into a deterministically sorted
/// [`PlayableTimeline`].
pub(crate) fn parse_playable_cab(
    path: &str,
    cab: &[u8],
    was_mr0k_encrypted: bool,
) -> Result<PlayableTimeline, AsbError> {
    let sf = parse_serialized_file(cab)?;

    let mut timing_map: HashMap<i64, (f64, f64, bool)> = HashMap::new();
    let mut track_warnings = 0u32;

    for mb in &sf.mono_behaviours {
        let Some(cls) = sf.scripts.get(&mb.script_path_id) else {
            continue;
        };
        if !is_dialogue_track_class(cls) {
            continue;
        }
        let Some(body) = cab.get(mb.body_start..mb.body_end) else {
            track_warnings += 1;
            continue;
        };
        if let Some(parsed) = parse_track_clips(body) {
            for clip in parsed.clips {
                timing_map.insert(
                    clip.asset_path_id,
                    (clip.start_sec, clip.duration_sec, parsed.muted),
                );
            }
        } else {
            warn!(
                playable = path,
                track_class = cls.as_str(),
                body_len = body.len(),
                "failed to parse TrackAsset clips; skipping track"
            );
            track_warnings += 1;
        }
    }

    let mut indexed_events: Vec<(usize, TimelineEvent)> = Vec::new();
    let mut eof_warnings = 0u32;
    let mut unlinked_clips = 0u32;

    for (clip_idx, mb) in sf.mono_behaviours.iter().enumerate() {
        let Some(cls) = sf.scripts.get(&mb.script_path_id) else {
            continue;
        };
        let Some(body) = cab.get(mb.body_start..mb.body_end) else {
            continue;
        };
        match decode_clip_body(cls, body) {
            ClipDecodeResult::Event(kind) => {
                let (start_sec, duration_sec, muted, linked) =
                    match timing_map.get(&mb.path_id).copied() {
                        Some((st, du, mu)) => (st, du, mu, true),
                        None => (-1.0, 0.0, false, false),
                    };
                if !linked && kind.primary_sentence_id().is_some() {
                    unlinked_clips += 1;
                }
                indexed_events.push((
                    clip_idx,
                    TimelineEvent {
                        start_sec,
                        duration_sec,
                        muted,
                        kind,
                    },
                ));
            }
            ClipDecodeResult::Empty | ClipDecodeResult::Ignored => {}
            ClipDecodeResult::EofDrift { pos, len } => {
                warn!(
                    playable = path,
                    clip_class = cls.as_str(),
                    consumed = pos,
                    body_len = len,
                    "clip strict EOF check failed (possible schema drift); skipping clip"
                );
                eof_warnings += 1;
            }
        }
    }

    indexed_events.sort_by(|(idx_a, ev_a), (idx_b, ev_b)| {
        ev_a.start_sec
            .total_cmp(&ev_b.start_sec)
            .then_with(|| idx_a.cmp(idx_b))
    });

    let events = indexed_events.into_iter().map(|(_, ev)| ev).collect();

    Ok(PlayableTimeline {
        path: path.to_string(),
        events,
        eof_warnings,
        track_warnings,
        unlinked_clips,
        was_mr0k_encrypted,
    })
}
