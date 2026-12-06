use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use xxhash_rust::xxh64::xxh64;

use crate::cache::{compute_cache_fingerprint, decode_index, encode_index, load_cache, save_cache};
use crate::manifest::{ByteHash16, SramManifest, SrbmManifest, SrmiManifest, jenkins_lookup2_u64};
use crate::mr0k::Mr0kKey;
use crate::playable::{
    ClipDecodeResult, PlayableIndex, PlayableStats, PlayableTimeline, TimelineEvent,
    TimelineEventKind, TrackClipTiming, decode_clip_body, parse_track_clips,
};
use crate::{ASB_WINDOWS_REL_PATH, extract_playables};

type TestResult = Result<(), Box<dyn std::error::Error>>;

// ---------------------------------------------------------------------------
// Helpers for building synthetic binary fixtures
// ---------------------------------------------------------------------------

fn put_u16_be(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_be_bytes());
}
fn put_u16_le(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn put_i32_le(buf: &mut Vec<u8>, v: i32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn put_u32_le(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn put_i64_le(buf: &mut Vec<u8>, v: i64) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn put_u64_le(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn put_f32_le(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn put_f64_le(buf: &mut Vec<u8>, v: f64) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn put_bool4(buf: &mut Vec<u8>, v: bool) {
    buf.extend_from_slice(&[u8::from(v), 0, 0, 0]);
}
fn put_pptr(buf: &mut Vec<u8>, fid: i32, pid: i64) {
    put_i32_le(buf, fid);
    put_i64_le(buf, pid);
}
fn put_unity_str(buf: &mut Vec<u8>, s: &str) {
    put_i32_le(buf, i32::try_from(s.len()).unwrap_or(0));
    buf.extend_from_slice(s.as_bytes());
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

fn unique_temp_dir(tag: &str) -> Result<PathBuf, std::io::Error> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("hsr_asb_{tag}_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

// ---------------------------------------------------------------------------
// 1. Manifests: SRMI, SRBM, SRAM + Jenkins lookup2 BDZ MPHF
// ---------------------------------------------------------------------------

#[test]
fn byte_hash16_le_word_formatting() {
    // Real M_AsbV.bytes MD5 bytes from v4.7 -> dc1217f066d909047c6c574e46759def
    let raw: [u8; 16] = [
        0xF0, 0x17, 0x12, 0xDC, 0x04, 0x09, 0xD9, 0x66, 0x4E, 0x57, 0x6C, 0x7C, 0xEF, 0x9D, 0x75,
        0x46,
    ];
    let h = ByteHash16::from_le_bytes(raw);
    assert_eq!(h.to_hex(), "dc1217f066d909047c6c574e46759def");
    assert_eq!(
        h.to_block_filename(),
        "dc1217f066d909047c6c574e46759def.block"
    );
}

#[test]
fn srmi_v3_parse_and_validation() -> TestResult {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"SRMI");
    put_u16_be(&mut buf, 3);
    put_u16_be(&mut buf, 1);
    put_u32_le(&mut buf, 66);
    put_u16_le(&mut buf, 0);
    put_u16_le(&mut buf, 12);
    put_u32_le(&mut buf, 4); // game_major
    put_u32_le(&mut buf, 7); // game_minor
    put_u32_le(&mut buf, 17_006_872); // revision
    buf.extend_from_slice(&[
        0xF0, 0x17, 0x12, 0xDC, 0x04, 0x09, 0xD9, 0x66, 0x4E, 0x57, 0x6C, 0x7C, 0xEF, 0x9D, 0x75,
        0x46,
    ]);
    put_u64_le(&mut buf, 83_291_624);
    buf.resize(66, 0);

    let srmi = SrmiManifest::parse(&buf)?;
    assert_eq!(srmi.major_version, 3);
    assert_eq!(srmi.minor_version, 1);
    assert_eq!(srmi.game_major, 4);
    assert_eq!(srmi.game_minor, 7);
    assert_eq!(srmi.revision, 17_006_872);
    assert_eq!(srmi.target_size, 83_291_624);
    assert_eq!(
        srmi.target_filename("AsbV"),
        "AsbV_dc1217f066d909047c6c574e46759def.bytes"
    );

    // Wrong magic should fail cleanly
    let mut bad = buf;
    bad[0] = b'X';
    assert!(SrmiManifest::parse(&bad).is_err());
    Ok(())
}

#[test]
fn srbm_parse_synthetic() -> TestResult {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"SRBM");
    put_u16_be(&mut buf, 1);
    put_u16_be(&mut buf, 1);
    put_u32_le(&mut buf, 16); // header_size
    put_u16_le(&mut buf, 1); // sec_cnt
    put_u16_le(&mut buf, 12); // sec_desc_sz
    put_u32_le(&mut buf, 28); // offset
    put_u32_le(&mut buf, 1); // count
    put_u32_le(&mut buf, 24); // stride
    // Entry 0
    let md5_words = [0x1122_3344_u32, 0x5566_7788, 0x99aa_bbcc, 0xddee_ff00];
    for w in md5_words {
        put_u32_le(&mut buf, w);
    }
    put_u32_le(&mut buf, (0x000A_u32 << 16) | 0x07D3_u32);
    put_u32_le(&mut buf, 123_456);

    let srbm = SrbmManifest::parse(&buf)?;
    assert_eq!(srbm.blocks.len(), 1);
    let entry = srbm
        .blocks
        .get("112233445566778899aabbccddeeff00.block")
        .ok_or("missing expected block entry")?;
    assert_eq!(entry.subpack_id, 2003);
    assert_eq!(entry.block_flag, 10);
    assert_eq!(entry.size, 123_456);
    Ok(())
}

#[test]
fn sram_bdz_mphf_exact_case_lookup() -> TestResult {
    let target_path = "Story/Discussion/Mission/1030101/DS10301010201.playable";
    let seed1: u32 = 0x3458_1508;
    let key = xxh64(target_path.as_bytes(), 0);
    let (a, b, c) = jenkins_lookup2_u64(key, seed1);

    let c3: usize = 17;
    let c4: usize = 1;
    let mut buckets = vec![0u32; c3];
    // Any displacements summing mod 1 == 0 select slot 0; set non-zero values to exercise addition.
    buckets[(a as usize) % c3] = 3;
    buckets[(b as usize) % c3] = 5;
    buckets[(c as usize) % c3] = 7;

    let mut data = Vec::new();
    data.extend_from_slice(b"SRAM");
    put_u16_be(&mut data, 5);
    put_u16_be(&mut data, 1);
    put_u32_le(&mut data, 40); // header_size
    put_u16_le(&mut data, 6); // sec_cnt
    put_u16_le(&mut data, 16); // sec_desc_sz
    put_u32_le(&mut data, c3 as u32);
    put_u32_le(&mut data, c4 as u32);
    put_u32_le(&mut data, seed1);
    put_u32_le(&mut data, 0);
    put_u32_le(&mut data, 0);
    put_u32_le(&mut data, 0);

    // Reserve space for 6 section descriptors (6 * 16 = 96 B -> data starts at 136)
    let desc_start = data.len();
    data.resize(desc_start + 6 * 16, 0);

    // Sec 0: 1 block (24 B)
    let o0 = data.len();
    for w in [0xdead_beef_u32, 0xcafe_babe, 0x0123_4567, 0x89ab_cdef] {
        put_u32_le(&mut data, w);
    }
    put_u32_le(&mut data, 0);
    put_u32_le(&mut data, 65536);

    // Sec 1: empty
    let o1 = data.len();

    // Sec 2: 1 bundle (32 B)
    let o2 = data.len();
    put_u32_le(&mut data, 4242); // bundle_id
    put_u32_le(&mut data, 0); // block_idx
    put_u32_le(&mut data, 4096); // block_offset
    put_u32_le(&mut data, 1337); // bundle_size
    put_u32_le(&mut data, 0);
    put_u32_le(&mut data, 0);
    put_u32_le(&mut data, 0);
    put_u32_le(&mut data, 0);

    // Sec 3: buckets (c3 * 4)
    let o3 = data.len();
    for v in &buckets {
        put_u32_le(&mut data, *v);
    }

    // Sec 4: fingerprints (c4 * 8)
    let o4 = data.len();
    put_u32_le(&mut data, a);
    put_u32_le(&mut data, b);

    // Sec 5: values (c4 * 12) -> bundle_idx = 0
    let o5 = data.len();
    put_u32_le(&mut data, 0);
    put_u32_le(&mut data, 0);
    put_u32_le(&mut data, 0);

    let descs = [
        (o0, 1usize, 24usize),
        (o1, 0, 4),
        (o2, 1, 32),
        (o3, c3, 4),
        (o4, c4, 8),
        (o5, c4, 12),
    ];
    for (i, (off, cnt, stride)) in descs.into_iter().enumerate() {
        let base = desc_start + i * 16;
        data[base..base + 4].copy_from_slice(&0u32.to_le_bytes());
        data[base + 4..base + 8].copy_from_slice(&(off as u32).to_le_bytes());
        data[base + 8..base + 12].copy_from_slice(&(cnt as u32).to_le_bytes());
        data[base + 12..base + 16].copy_from_slice(&(stride as u32).to_le_bytes());
    }

    let sram = SramManifest::parse(&data)?;
    let hit = sram
        .lookup(target_path)
        .ok_or("expected SRAM hit for exact-case path")?;
    assert_eq!(hit.bundle_id, 4242);
    assert_eq!(hit.block_filename, "deadbeefcafebabe0123456789abcdef.block");
    assert_eq!(hit.block_offset, 4096);
    assert_eq!(hit.bundle_size, 1337);

    // Backslash & leading slash normalization preserves exact case
    assert_eq!(
        sram.lookup(r"\Story\Discussion\Mission\1030101\DS10301010201.playable"),
        Some(hit)
    );

    // Lowercase variant MUST miss (SRAM keys on exact case)
    assert!(sram.lookup(&target_path.to_lowercase()).is_none());
    assert!(sram.lookup("Story/Other/Missing.playable").is_none());
    Ok(())
}

// ---------------------------------------------------------------------------
// 2. Mr0k Transform & Synthetic PE Scanner
// ---------------------------------------------------------------------------

#[test]
fn mr0k_decrypt_roundtrip_and_magic_check() -> TestResult {
    let mut rk = [[0u8; 16]; 11];
    for (r, row) in rk.iter_mut().enumerate() {
        for (j, byte) in row.iter_mut().enumerate() {
            *byte = ((r * 17 + j * 31) & 0xFF) as u8;
        }
    }
    let const_key: [u8; 16] = [
        0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xa9, 0xba, 0xcb, 0xdc, 0xed, 0xfe,
        0x0f,
    ];
    let mut key_block = [0u64; 128];
    for (i, slot) in key_block.iter_mut().enumerate() {
        *slot = 0xA5A5_5A5A_0000_0001_u64.wrapping_mul((i + 1) as u64);
    }
    let key = Mr0kKey::from_parts(rk, const_key, &key_block);

    // Construct a synthetic 0x2200-byte encrypted block where we know the exact decrypted bytes.
    let sz = 0x2200usize;
    let mut enc = vec![0u8; sz];
    enc[0..4].copy_from_slice(b"mr0k");
    // Arbitrary ciphertext for k1_in (0x04..0x14) and k3_in (0x84..0x94)
    for (i, b) in enc[0x04..0x14].iter_mut().enumerate() {
        *b = (0x40 + i) as u8;
    }
    // Plaintext Oodle header right at 0x14 (not touched by XOR keystream since stream starts at 0x94)
    enc[0x14] = 0x8C;
    enc[0x15] = 0x0A; // Mermaid
    for (i, b) in enc[0x74..0x84].iter_mut().enumerate() {
        *b = (0x80 + i) as u8;
    }
    for (i, b) in enc[0x84..0x94].iter_mut().enumerate() {
        *b = (0xC0 + i) as u8;
    }

    // Compute expected k1, k2, k3_new, and seed so we can pre-XOR payload at 0x94..0x494
    let mut k1_in = [0u8; 16];
    k1_in.copy_from_slice(&enc[0x04..0x14]);
    let mut k2 = [0u8; 16];
    for i in 0..16 {
        k2[i] = enc[0x74 + i] ^ const_key[i];
    }
    let mut k3_in = [0u8; 16];
    k3_in.copy_from_slice(&enc[0x84..0x94]);
    let mut k1 = key.aes_eq_inv_dec(k1_in);
    for i in 0..16 {
        k1[i] ^= k2[i];
    }
    let mut k3_new = key.aes_eq_inv_dec(k3_in);
    for i in 0..16 {
        k3_new[i] ^= k2[i] ^ k1[i];
    }
    let k1_u64 = u64::from_le_bytes(k1[0..8].try_into()?);
    let k2_u64 = u64::from_le_bytes(k2[0..8].try_into()?);
    let k3_u64 = u64::from_le_bytes(k3_new[0..8].try_into()?);
    let seed = ((sz as u64 - 0x14).wrapping_add(k2_u64)) ^ k3_u64 ^ k1_u64;

    let expected_qword = 0x1122_3344_5566_7788_u64;
    for (i, &kb) in key_block.iter().enumerate() {
        let off = 0x94 + 8 * i;
        let plain = expected_qword.wrapping_add(i as u64);
        let cipher = plain ^ seed ^ kb;
        enc[off..off + 8].copy_from_slice(&cipher.to_le_bytes());
    }

    let dec = key
        .decrypt(&enc)
        .ok_or("expected Mr0k decrypt to succeed")?;
    assert_eq!(dec.len(), sz - 0x14);
    assert!(Mr0kKey::is_valid_oodle_magic(&dec));
    assert!(!Mr0kKey::is_valid_oodle_magic(&[0x8C, 0x05]));
    assert!(!Mr0kKey::is_valid_oodle_magic(&[0x00, 0x0A]));
    // Verify replaced k3 block at dec[0x70..0x80] (offset 0x84 - 0x14 = 0x70)
    assert_eq!(&dec[0x70..0x80], &k3_new);
    // Verify decrypted 128 qwords at dec[0x80..0x480] (offset 0x94 - 0x14 = 0x80)
    for i in 0..128 {
        let off = 0x80 + 8 * i;
        let got = u64::from_le_bytes(dec[off..off + 8].try_into()?);
        assert_eq!(got, expected_qword.wrapping_add(i as u64));
    }

    // Invalid inputs return None
    assert!(key.decrypt(b"mr0kshort").is_none());
    assert!(key.decrypt(&vec![0u8; 0x200]).is_none());
    Ok(())
}

#[test]
fn mr0k_pe_scanner_discovers_synthetic_key() -> TestResult {
    // Minimal 2-section PE (.text @ VA 0x1000 / FO 0x400, .rdata @ VA 0x3000 / FO 0x1000)
    let mut pe = vec![0u8; 0x3000];
    pe[0..2].copy_from_slice(b"MZ");
    pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x86..0x88].copy_from_slice(&2u16.to_le_bytes()); // num_sections = 2
    pe[0x94..0x96].copy_from_slice(&0xF0u16.to_le_bytes()); // optional header size
    let sec0 = 0x80 + 24 + 0xF0;
    // Section 0 (.text): VS=0x400, VA=0x1000, RS=0x400, RP=0x400
    pe[sec0 + 8..sec0 + 12].copy_from_slice(&0x400u32.to_le_bytes());
    pe[sec0 + 12..sec0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
    pe[sec0 + 16..sec0 + 20].copy_from_slice(&0x400u32.to_le_bytes());
    pe[sec0 + 20..sec0 + 24].copy_from_slice(&0x400u32.to_le_bytes());
    // Section 1 (.rdata): VS=0x2000, VA=0x3000, RS=0x2000, RP=0x1000
    let sec1 = sec0 + 40;
    pe[sec1 + 8..sec1 + 12].copy_from_slice(&0x2000u32.to_le_bytes());
    pe[sec1 + 12..sec1 + 16].copy_from_slice(&0x3000u32.to_le_bytes());
    pe[sec1 + 16..sec1 + 20].copy_from_slice(&0x2000u32.to_le_bytes());
    pe[sec1 + 20..sec1 + 24].copy_from_slice(&0x1000u32.to_le_bytes());

    // Emit pattern inside .text at FO 0x420 (VA 0x1020)
    let o = 0x420usize;
    pe[o..o + 8].copy_from_slice(&0x5851_F42D_4C95_7F2D_u64.to_le_bytes());
    // mov edx, 0x123456; call ...
    pe[o + 16] = 0xBA;
    pe[o + 17..o + 21].copy_from_slice(&0x0012_3456_u32.to_le_bytes());
    pe[o + 21] = 0xE8;
    // mov ecx, 0xB00 at o + 40
    pe[o + 40..o + 45].copy_from_slice(&[0xB9, 0x00, 0x0B, 0x00, 0x00]);
    // lea rcx, [rip + disp32] at o + 48 -> target VA 0x3100 (FO 0x1100, leaves 0x1F00 >= 0x1C00)
    let lea_fo = o + 48;
    let rip_va = 0x1000 + (lea_fo - 0x400) + 7;
    let disp = i32::try_from(0x3100_i64 - i64::try_from(rip_va)?)?;
    pe[lea_fo] = 0x48;
    pe[lea_fo + 1] = 0x8D;
    pe[lea_fo + 2] = 0x0D; // ModRM mod=00, rm=101 (RIP-relative)
    pe[lea_fo + 3..lea_fo + 7].copy_from_slice(&disp.to_le_bytes());

    let keys = Mr0kKey::discover_from_bytes(&pe)?;
    assert_eq!(keys.len(), 1);
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. TrackAsset & All 9 Clip Decoders + Strict EOF Drift
// ---------------------------------------------------------------------------

#[test]
fn track_asset_clip_parsing() -> TestResult {
    let mut body = Vec::new();
    put_i32_le(&mut body, 3); // m_Version
    put_pptr(&mut body, 0, 0); // m_AnimClip
    for i in 0..8 {
        put_bool4(&mut body, i == 7); // m_Muted = true
    }
    put_unity_str(&mut body, "RPGTools.Timeline.PlaySimpleTalkTrack");
    put_pptr(&mut body, 0, 0); // m_Curves
    put_pptr(&mut body, 0, 10); // m_Parent
    put_i32_le(&mut body, 0); // m_Children
    put_unity_str(&mut body, "Hero");
    put_unity_str(&mut body, "");
    put_i32_le(&mut body, 1); // m_Clips count = 1
    // Clip 0
    put_i32_le(&mut body, 1); // version
    put_f64_le(&mut body, 12.5); // m_Start
    put_f64_le(&mut body, 0.0); // m_ClipIn
    put_pptr(&mut body, 0, 999); // m_Asset
    put_f64_le(&mut body, 4.25); // m_Duration
    put_f64_le(&mut body, 1.0); // m_TimeScale
    put_pptr(&mut body, 0, 100); // m_ParentTrack
    body.extend_from_slice(&[0u8; 32]); // 4 × f64 ease/blend
    // m_MixInCurve: 1 keyframe (28B) + 12B
    put_i32_le(&mut body, 1);
    body.extend_from_slice(&[0u8; 28 + 12]);
    // m_MixOutCurve: 0 keyframes + 12B
    put_i32_le(&mut body, 0);
    body.extend_from_slice(&[0u8; 12]);
    body.extend_from_slice(&[0u8; 8]); // blend curve modes
    put_i32_le(&mut body, 1); // m_ExposedParameterNames
    put_unity_str(&mut body, "param0");
    put_pptr(&mut body, 0, 0); // m_AnimationCurves
    put_bool4(&mut body, false); // m_Recordable
    body.extend_from_slice(&[0u8; 8 + 16]); // extrap modes + times
    put_unity_str(&mut body, "TalkClip0");

    let parsed = parse_track_clips(&body).ok_or("expected TrackAsset parse")?;
    assert!(parsed.muted);
    assert_eq!(
        parsed.clips,
        vec![TrackClipTiming {
            start_sec: 12.5,
            duration_sec: 4.25,
            asset_path_id: 999,
        }]
    );
    Ok(())
}

#[test]
fn decode_primary_dialogue_clips_and_eof_drift() {
    // 1. PlaySimpleTalkClip
    let mut b1 = Vec::new();
    put_i32_le(&mut b1, 0);
    put_f32_le(&mut b1, 1.0);
    put_u32_le(&mut b1, 103_010_001);
    put_f32_le(&mut b1, 0.0);
    put_f32_le(&mut b1, 0.0);
    put_i32_le(&mut b1, 0);
    put_i32_le(&mut b1, 1);
    put_unity_str(&mut b1, "Himeko");
    put_bool4(&mut b1, false);
    put_i32_le(&mut b1, 0);
    put_bool4(&mut b1, false);
    put_f32_le(&mut b1, 0.0);
    put_bool4(&mut b1, true);
    put_bool4(&mut b1, false);
    put_bool4(&mut b1, false);
    put_unity_str(&mut b1, "Himeko_00_C00");
    put_bool4(&mut b1, false);
    put_bool4(&mut b1, true);
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.PlaySimpleTalkClip", &b1),
        ClipDecodeResult::Event(TimelineEventKind::TalkSentence {
            sentence_id: 103_010_001,
            speaker_override: Some("Himeko".to_string()),
            unique_name: Some("Himeko_00_C00".to_string()),
        })
    );

    // Strict EOF drift detection: extra 4 bytes MUST trigger EofDrift
    let mut drifted = b1.clone();
    put_u32_le(&mut drifted, 0xDEAD_BEEF);
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.PlaySimpleTalkClip", &drifted),
        ClipDecodeResult::EofDrift {
            pos: b1.len(),
            len: drifted.len(),
        }
    );

    // 2. ScreenTransferTextClip
    let mut b2 = Vec::new();
    put_u32_le(&mut b2, 103_329_941);
    put_bool4(&mut b2, true);
    put_bool4(&mut b2, false);
    put_bool4(&mut b2, true);
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.ScreenTransferTextClip", &b2),
        ClipDecodeResult::Event(TimelineEventKind::ScreenTransferText {
            sentence_id: 103_329_941,
        })
    );

    // 3. BPTalkClip
    let mut b3 = Vec::new();
    put_u32_le(&mut b3, 146_785_732);
    put_bool4(&mut b3, false);
    put_f32_le(&mut b3, 0.0);
    put_bool4(&mut b3, true);
    put_f32_le(&mut b3, 0.0);
    put_i32_le(&mut b3, 0);
    put_unity_str(&mut b3, "Zhenzhu");
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.BattlePerform.BPTalkClip", &b3),
        ClipDecodeResult::Event(TimelineEventKind::BattleTalk {
            sentence_id: 146_785_732,
            speaker_override: Some("Zhenzhu".to_string()),
        })
    );

    // 4. DebateClip
    let mut b4 = Vec::new();
    put_unity_str(&mut b4, "Testimony_01");
    put_f32_le(&mut b4, 1.0);
    put_u32_le(&mut b4, 202_196_402);
    put_f32_le(&mut b4, 0.0);
    put_f32_le(&mut b4, 0.0);
    put_i32_le(&mut b4, 0);
    put_unity_str(&mut b4, "W2_Male_45_C00");
    put_bool4(&mut b4, true);
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.DebateClip", &b4),
        ClipDecodeResult::Event(TimelineEventKind::DebateTalk {
            sentence_id: 202_196_402,
            testimony_name: Some("Testimony_01".to_string()),
            unique_name: Some("W2_Male_45_C00".to_string()),
        })
    );
}

#[test]
fn decode_auxiliary_text_and_caption_clips() {
    // 5. SimpleTalkMarkerClip (non-zero & zero)
    let mut b5 = Vec::new();
    put_bool4(&mut b5, false);
    put_i32_le(&mut b5, 0);
    put_bool4(&mut b5, false);
    put_i32_le(&mut b5, 0);
    put_bool4(&mut b5, false);
    put_f32_le(&mut b5, 0.0);
    put_u32_le(&mut b5, 105_003_959);
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.SimpleTalkMarkerClip", &b5),
        ClipDecodeResult::Event(TimelineEventKind::SimpleTalkMarker {
            sentence_id: 105_003_959,
        })
    );
    b5[24..28].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.SimpleTalkMarkerClip", &b5),
        ClipDecodeResult::Empty
    );

    // 6. LiveStreamSwitchClip
    let mut b6 = Vec::new();
    put_bool4(&mut b6, true);
    put_i32_le(&mut b6, 111);
    put_u64_le(&mut b6, 11_803_651_757_821_276_727);
    put_i32_le(&mut b6, 222);
    put_u64_le(&mut b6, 826_528_731_999_824_978);
    put_unity_str(&mut b6, "Icon/Live");
    put_u32_le(&mut b6, 50_000);
    put_i32_le(&mut b6, 1);
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.LiveStreamSwitchClip", &b6),
        ClipDecodeResult::Event(TimelineEventKind::LiveStreamText {
            open_live: true,
            name_hash64: Some(11_803_651_757_821_276_727),
            title_hash64: Some(826_528_731_999_824_978),
            default_audience_num: 50_000,
        })
    );

    // 7. ShowSDFTextClip
    let mut b7 = Vec::new();
    put_unity_str(&mut b7, "Prop_Sign");
    put_u32_le(&mut b7, 777_001);
    put_unity_str(&mut b7, "Show");
    b7.extend_from_slice(&[0u8; 36]);
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.ShowSDFTextClip", &b7),
        ClipDecodeResult::Event(TimelineEventKind::SdfText {
            sdf_text_id: 777_001,
            character_unique_name: Some("Prop_Sign".to_string()),
        })
    );

    // 8. ShowFateShowCaptionDialogClip
    let mut b8 = Vec::new();
    put_unity_str(&mut b8, "UI/FateCaption");
    put_unity_str(&mut b8, "105006001|105006002|105006003");
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.ShowFateShowCaptionDialogClip", &b8),
        ClipDecodeResult::Event(TimelineEventKind::FateCaption {
            ui_param: "105006001|105006002|105006003".to_string(),
            caption_ids: vec![105_006_001, 105_006_002, 105_006_003],
        })
    );

    // 9. DanmuAddSequenceClip
    let mut b9 = Vec::new();
    put_u32_le(&mut b9, 101);
    put_u32_le(&mut b9, 202);
    put_u32_le(&mut b9, 303);
    assert_eq!(
        decode_clip_body("RPGTools.Timeline.DanmuAddSequenceClip", &b9),
        ClipDecodeResult::Event(TimelineEventKind::Danmu {
            text_group_id: 101,
            image_group_id: 202,
            gift_group_id: 303,
        })
    );
}

// ---------------------------------------------------------------------------
// 4. Cache Round-Trip & Atomic Persistence
// ---------------------------------------------------------------------------

fn sample_event(
    start_sec: f64,
    duration_sec: f64,
    muted: bool,
    kind: TimelineEventKind,
) -> TimelineEvent {
    TimelineEvent {
        start_sec,
        duration_sec,
        muted,
        kind,
    }
}

fn sample_all_nine_events() -> Vec<TimelineEvent> {
    vec![
        sample_event(
            0.0,
            2.5,
            false,
            TimelineEventKind::TalkSentence {
                sentence_id: 1001,
                speaker_override: Some("March 7th".to_string()),
                unique_name: None,
            },
        ),
        sample_event(
            2.5,
            1.5,
            false,
            TimelineEventKind::ScreenTransferText { sentence_id: 1002 },
        ),
        sample_event(
            4.0,
            3.0,
            false,
            TimelineEventKind::BattleTalk {
                sentence_id: 1003,
                speaker_override: None,
            },
        ),
        sample_event(
            7.0,
            2.0,
            true,
            TimelineEventKind::DebateTalk {
                sentence_id: 1004,
                testimony_name: Some("T1".to_string()),
                unique_name: Some("NPC_1".to_string()),
            },
        ),
        sample_event(
            9.0,
            1.0,
            false,
            TimelineEventKind::SimpleTalkMarker { sentence_id: 1005 },
        ),
        sample_event(
            10.0,
            5.0,
            false,
            TimelineEventKind::LiveStreamText {
                open_live: true,
                name_hash64: Some(0x1111_2222_3333_4444),
                title_hash64: None,
                default_audience_num: 9999,
            },
        ),
        sample_event(
            15.0,
            1.0,
            false,
            TimelineEventKind::SdfText {
                sdf_text_id: 1006,
                character_unique_name: Some("Sign".to_string()),
            },
        ),
        sample_event(
            16.0,
            0.1,
            false,
            TimelineEventKind::FateCaption {
                ui_param: "10|20".to_string(),
                caption_ids: vec![10, 20],
            },
        ),
        sample_event(
            17.0,
            4.0,
            false,
            TimelineEventKind::Danmu {
                text_group_id: 1,
                image_group_id: 2,
                gift_group_id: 3,
            },
        ),
    ]
}

fn sample_full_playable_index() -> PlayableIndex {
    let mut timelines = HashMap::new();
    timelines.insert(
        "Story/Test/AllClips.playable".to_string(),
        PlayableTimeline {
            path: "Story/Test/AllClips.playable".to_string(),
            events: sample_all_nine_events(),
            eof_warnings: 0,
            track_warnings: 0,
            unlinked_clips: 0,
            was_mr0k_encrypted: true,
        },
    );

    PlayableIndex {
        timelines,
        stats: PlayableStats {
            requested_paths: 1,
            resolved_paths: 1,
            missing_paths: 0,
            block_files_read: 1,
            compressed_bytes_read: 4096,
            bundles_unpacked: 1,
            mr0k_bundles: 1,
            total_events: 9,
            total_eof_warnings: 0,
            total_track_warnings: 0,
            total_unlinked_clips: 0,
            loaded_from_cache: false,
        },
    }
}

#[test]
fn cache_zstd_roundtrip_all_variants_and_corruption_fallback() -> TestResult {
    let index = sample_full_playable_index();

    // Binary codec exact round-trip
    let encoded = encode_index(&index);
    let decoded = decode_index(&encoded)?;
    assert_eq!(decoded, index);

    // Fingerprint determinism and sensitivity
    let fp1 = compute_cache_fingerprint(
        "aaa",
        "bbb",
        1024,
        b"MZ",
        &["a.playable".to_string(), "b.playable".to_string()],
    );
    let fp2 = compute_cache_fingerprint(
        "aaa",
        "bbb",
        1024,
        b"MZ",
        &["a.playable".to_string(), "b.playable".to_string()],
    );
    let fp3 = compute_cache_fingerprint(
        "aaa_changed",
        "bbb",
        1024,
        b"MZ",
        &["a.playable".to_string(), "b.playable".to_string()],
    );
    assert_eq!(fp1, fp2);
    assert_ne!(fp1, fp3);
    assert_eq!(fp1.len(), 32);

    // Atomic save + zstd load round-trip
    let temp = unique_temp_dir("cache_rt")?;
    let saved_path = save_cache(&temp, &fp1, &index)?;
    assert!(saved_path.is_file());
    let loaded = load_cache(&temp, &fp1)?.ok_or("expected cache hit")?;
    assert!(loaded.stats.loaded_from_cache);
    assert_eq!(loaded.timelines, index.timelines);

    // Corrupted zstd file returns Ok(None) gracefully
    fs::write(&saved_path, b"not valid zstd")?;
    assert!(load_cache(&temp, &fp1)?.is_none());

    let _ = fs::remove_dir_all(&temp);
    Ok(())
}

// ---------------------------------------------------------------------------
// 5. Live Integration Tests against K:\hsrdb\vendor\StarRail_4.7
// ---------------------------------------------------------------------------

fn live_game_dir() -> Option<PathBuf> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent()?.parent()?;
    let candidate = workspace_root.join("vendor").join("StarRail_4.7");
    if candidate.join(ASB_WINDOWS_REL_PATH).is_dir() {
        Some(candidate)
    } else {
        None
    }
}

#[test]
fn live_v47_manifests_and_mr0k_discovery() -> TestResult {
    let Some(game_dir) = live_game_dir() else {
        return Ok(());
    };
    let asb_dir = game_dir.join(ASB_WINDOWS_REL_PATH);

    let m_asbv = SrmiManifest::from_file(&asb_dir.join("M_AsbV.bytes"))?;
    assert_eq!(m_asbv.major_version, 3);
    let asbv_path = asb_dir.join(m_asbv.target_filename("AsbV"));
    assert!(asbv_path.is_file());

    let m_blockv = SrmiManifest::from_file(&asb_dir.join("M_BlockV.bytes"))?;
    assert_eq!(m_blockv.major_version, 3);
    let blockv_path = asb_dir.join(m_blockv.target_filename("BlockV"));
    let srbm = SrbmManifest::from_file(&blockv_path)?;
    assert!(srbm.blocks.len() > 9_000);

    let keys = Mr0kKey::discover_from_unity_player(&game_dir.join("UnityPlayer.dll"))?;
    assert_ne!(keys.len(), 0);
    Ok(())
}

fn assert_live_v47_clip_contents(cold: &PlayableIndex) -> TestResult {
    // 1. Penacony 1030101 ordered lines
    let penacony = cold
        .get("Story/Discussion/Mission/1030101/DS10301010201.playable")
        .ok_or("missing Penacony timeline")?;
    let pen_sids: Vec<u32> = penacony
        .primary_dialogue_events()
        .filter_map(|e| e.kind.primary_sentence_id())
        .collect();
    assert!(pen_sids.starts_with(&[103_010_001, 103_010_002, 103_010_003]));

    // 2. Amphoreus 1040101
    let amph1 = cold
        .get("Story/Discussion/Mission/1040101/DS10401010301.playable")
        .ok_or("missing Amphoreus DS timeline")?;
    assert!(
        amph1
            .primary_dialogue_events()
            .any(|e| e.kind.primary_sentence_id() == Some(140_110_301))
    );
    let amph2 = cold
        .get("Story/Mission/1040101/Story10401012201.playable")
        .ok_or("missing Amphoreus Story timeline")?;
    assert!(
        amph2
            .primary_dialogue_events()
            .any(|e| e.kind.primary_sentence_id() == Some(140_112_203))
    );

    // 3. Unanchored DS10323020101 (ScreenTransferText 103329941 -> TalkSentence 103233102)
    let unanchored = cold
        .get("Story/Discussion/Mission/1032302/DS10323020101.playable")
        .ok_or("missing unanchored DS10323020101")?;
    let ua_sids: Vec<u32> = unanchored
        .primary_dialogue_events()
        .filter_map(|e| e.kind.primary_sentence_id())
        .collect();
    assert!(ua_sids.starts_with(&[103_329_941, 103_233_102]));
    assert!(matches!(
        unanchored.events[0].kind,
        TimelineEventKind::ScreenTransferText {
            sentence_id: 103_329_941
        }
    ));

    // 4. Mr0k-encrypted BattlePerform204810700301 (BPTalkClip)
    let bp = cold
        .get("Story/BattlePerformance/20481070/BattlePerform204810700301.playable")
        .ok_or("missing Mr0k BattlePerform timeline")?;
    assert!(bp.was_mr0k_encrypted);
    let bp_sids: Vec<u32> = bp
        .primary_dialogue_events()
        .filter_map(|e| e.kind.primary_sentence_id())
        .collect();
    assert!(bp_sids.starts_with(&[146_785_732, 146_785_733, 146_785_734]));

    assert_live_v47_aux_clip_contents(cold)
}

fn assert_live_v47_aux_clip_contents(cold: &PlayableIndex) -> TestResult {
    // 5. DebateClip
    let debate = cold
        .get("Story/Discussion/Mission/2021901/DS20219016401.playable")
        .ok_or("missing Debate timeline")?;
    assert!(debate.events.iter().any(|e| matches!(
        e.kind,
        TimelineEventKind::DebateTalk {
            sentence_id: 202_196_402,
            ..
        }
    )));

    // 6. SimpleTalkMarkerClip
    let marker = cold
        .get("Story/Discussion/Mission/1040537/DS10405370606.playable")
        .ok_or("missing SimpleTalkMarker timeline")?;
    assert!(marker.events.iter().any(|e| matches!(
        e.kind,
        TimelineEventKind::SimpleTalkMarker {
            sentence_id: 105_003_959
        }
    )));

    // 7. LiveStreamSwitchClip
    let live = cold
        .get("Story/Mission/1054101/Story10541011801.playable")
        .ok_or("missing LiveStreamSwitch timeline")?;
    assert!(live.events.iter().any(|e| matches!(
        e.kind,
        TimelineEventKind::LiveStreamText {
            name_hash64: Some(11_803_651_757_821_276_727),
            title_hash64: Some(826_528_731_999_824_978),
            ..
        }
    )));

    // 8. ShowSDFTextClip
    let sdf = cold
        .get("Story/Mission/1034204/Story10342040201.playable")
        .ok_or("missing ShowSDFText timeline")?;
    assert!(
        sdf.events
            .iter()
            .any(|e| matches!(e.kind, TimelineEventKind::SdfText { .. }))
    );

    // 9. ShowFateShowCaptionDialogClip
    let fate = cold
        .get("Story/Discussion/Mission/1040552/DS10405520201.playable")
        .ok_or("missing ShowFateShowCaptionDialog timeline")?;
    assert!(fate.events.iter().any(|e| matches!(
        &e.kind,
        TimelineEventKind::FateCaption { caption_ids, .. }
            if caption_ids == &[105_006_001, 105_006_002, 105_006_003, 105_006_004]
    )));

    // 10. DanmuAddSequenceClip
    let danmu = cold
        .get("Story/Mission/1054400/Story10544000002.playable")
        .ok_or("missing DanmuAddSequence timeline")?;
    assert!(
        danmu
            .events
            .iter()
            .any(|e| matches!(e.kind, TimelineEventKind::Danmu { .. }))
    );
    Ok(())
}

#[test]
fn live_v47_extract_playables_and_warm_cache() -> TestResult {
    let Some(game_dir) = live_game_dir() else {
        return Ok(());
    };

    let paths: Vec<String> = [
        "Story/Discussion/Mission/1030101/DS10301010201.playable",
        "Story/Discussion/Mission/1040101/DS10401010301.playable",
        "Story/Mission/1040101/Story10401012201.playable",
        "Story/Discussion/Mission/1032302/DS10323020101.playable",
        "Story/BattlePerformance/20481070/BattlePerform204810700301.playable",
        "Story/Discussion/Mission/2021901/DS20219016401.playable",
        "Story/Discussion/Mission/1040537/DS10405370606.playable",
        "Story/Mission/1054101/Story10541011801.playable",
        "Story/Mission/1034204/Story10342040201.playable",
        "Story/Discussion/Mission/1040552/DS10405520201.playable",
        "Story/Mission/1054400/Story10544000002.playable",
        "Story/DoesNotExist/Missing.playable",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    let cache_dir = unique_temp_dir("live_v47")?;

    let t_cold = Instant::now();
    let cold = extract_playables(&game_dir, &paths, Some(&cache_dir), false)?;
    let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;

    assert!(!cold.stats.loaded_from_cache);
    assert_eq!(cold.stats.requested_paths, 12);
    assert_eq!(cold.stats.resolved_paths, 11);
    assert_eq!(cold.stats.missing_paths, 1);
    assert_eq!(cold.stats.total_eof_warnings, 0);
    assert_eq!(cold.stats.total_track_warnings, 0);
    assert_eq!(cold.stats.total_unlinked_clips, 0);
    assert!(cold.stats.mr0k_bundles >= 1);

    assert_live_v47_clip_contents(&cold)?;

    let t_warm = Instant::now();
    let warm = extract_playables(&game_dir, &paths, Some(&cache_dir), false)?;
    let warm_ms = t_warm.elapsed().as_secs_f64() * 1000.0;

    assert!(warm.stats.loaded_from_cache);
    assert_eq!(warm.timelines, cold.timelines);

    let rebuilt = extract_playables(&game_dir, &paths, Some(&cache_dir), true)?;
    assert!(!rebuilt.stats.loaded_from_cache);
    assert_eq!(rebuilt.timelines, cold.timelines);

    eprintln!(
        "[hsr-asb live v4.7] 11/12 timelines (incl. Mr0k + all 9 clip classes): cold={cold_ms:.1} ms, warm={warm_ms:.2} ms"
    );

    let _ = fs::remove_dir_all(&cache_dir);
    Ok(())
}
