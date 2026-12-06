//! Dynamic `Mr0k` key derivation from inert `UnityPlayer.dll` PE bytes and pure-Safe-Rust
//! `Mr0k` block decryption (zero hardcoded keys, zero hardcoded RVAs, zero DLL loading).

use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use tracing::debug;

use crate::error::AsbError;

/// Standard FIPS-197 AES Inverse S-Box (public mathematical constant).
const AES_INV_SBOX: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

/// Standard FIPS-197 AES `InvShiftRows` permutation.
const INV_SHIFT_ROWS: [usize; 16] = [0, 13, 10, 7, 4, 1, 14, 11, 8, 5, 2, 15, 12, 9, 6, 3];

/// Standard 64-bit Mersenne Twister (`mt19937_64`) multiplier used to locate the key init site.
const MT19937_64_MULTIPLIER: u64 = 0x5851_F42D_4C95_7F2D;

/// `mov ecx, 0xB00` opcode sequence immediately preceding the `.rdata` key table load.
const MOV_ECX_0B00: [u8; 5] = [0xB9, 0x00, 0x0B, 0x00, 0x00];

/// Standard `mt19937_64` generator.
struct Mt19937_64 {
    mt: [u64; 312],
    idx: usize,
}

impl Mt19937_64 {
    fn new(seed: u64) -> Self {
        let mut mt = [0u64; 312];
        mt[0] = seed;
        for i in 1..312 {
            mt[i] = MT19937_64_MULTIPLIER
                .wrapping_mul(mt[i - 1] ^ (mt[i - 1] >> 62))
                .wrapping_add(i as u64);
        }
        Self { mt, idx: 312 }
    }

    fn next(&mut self) -> u64 {
        if self.idx >= 312 {
            for i in 0..312 {
                let x =
                    (self.mt[i] & 0xFFFF_FFFF_8000_0000) | (self.mt[(i + 1) % 312] & 0x7FFF_FFFF);
                let mut xa = x >> 1;
                if (x & 1) != 0 {
                    xa ^= 0xB502_6F5A_A966_19E9;
                }
                self.mt[i] = self.mt[(i + 156) % 312] ^ xa;
            }
            self.idx = 0;
        }
        let mut y = self.mt[self.idx];
        self.idx += 1;
        y ^= (y >> 29) & 0x5555_5555_5555_5555;
        y ^= (y << 17) & 0x71D6_7FFF_EDA6_0000;
        y ^= (y << 37) & 0xFFF7_EEE0_0000_0000;
        y ^= y >> 43;
        y
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1b;
        }
        b >>= 1;
    }
    p
}

#[derive(Clone, Copy)]
struct PeSection {
    va: usize,
    vs: usize,
    rp: usize,
    rs: usize,
}

fn parse_pe_sections(pe: &[u8]) -> Result<Vec<PeSection>, AsbError> {
    if pe.len() < 0x40 || &pe[0..2] != b"MZ" {
        return Err(AsbError::Mr0kKeyDiscovery {
            detail: "file is not a valid PE image (missing MZ header)".to_string(),
        });
    }
    let pe_off = read_u32_le(pe, 0x3C)? as usize;
    if pe.get(pe_off..pe_off + 4) != Some(b"PE\0\0") {
        return Err(AsbError::Mr0kKeyDiscovery {
            detail: format!("invalid PE signature at offset {pe_off:#x}"),
        });
    }
    let num_sec = usize::from(read_u16_le(pe, pe_off + 6)?);
    let opt_sz = usize::from(read_u16_le(pe, pe_off + 20)?);
    let sec_off = pe_off
        .checked_add(24)
        .and_then(|v| v.checked_add(opt_sz))
        .ok_or_else(|| AsbError::Mr0kKeyDiscovery {
            detail: "PE section table offset overflow".to_string(),
        })?;

    let mut sections = Vec::with_capacity(num_sec);
    for i in 0..num_sec {
        let s = sec_off
            .checked_add(i * 40)
            .ok_or_else(|| AsbError::Mr0kKeyDiscovery {
                detail: "PE section offset overflow".to_string(),
            })?;
        if s + 40 > pe.len() {
            return Err(AsbError::Mr0kKeyDiscovery {
                detail: "truncated PE section header table".to_string(),
            });
        }
        let vs = read_u32_le(pe, s + 8)? as usize;
        let va = read_u32_le(pe, s + 12)? as usize;
        let rs = read_u32_le(pe, s + 16)? as usize;
        let rp = read_u32_le(pe, s + 20)? as usize;
        sections.push(PeSection { va, vs, rp, rs });
    }
    Ok(sections)
}

fn fo_to_rva(sections: &[PeSection], fo: usize) -> Option<usize> {
    sections
        .iter()
        .find(|s| fo >= s.rp && fo < s.rp.saturating_add(s.rs))
        .map(|s| s.va + (fo - s.rp))
}

fn rva_to_fo(sections: &[PeSection], rva: usize) -> Option<usize> {
    sections
        .iter()
        .find(|s| rva >= s.va && rva < s.va.saturating_add(s.vs.max(s.rs)))
        .map(|s| s.rp + (rva - s.va))
}

/// Dynamically derived `Mr0k` decryption key schedule.
#[derive(Clone, PartialEq, Eq)]
pub struct Mr0kKey {
    rk: [[u8; 16]; 11],
    const_key: [u8; 16],
    key_block: [u64; 128],
}

impl fmt::Debug for Mr0kKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mr0kKey")
            .field("rk_rounds", &self.rk.len())
            .field("key_block_qwords", &self.key_block.len())
            .finish_non_exhaustive()
    }
}

impl Mr0kKey {
    /// Constructs a `Mr0kKey` from explicit key schedule components (used in tests).
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn from_parts(
        rk: [[u8; 16]; 11],
        const_key: [u8; 16],
        key_block: &[u64; 128],
    ) -> Self {
        Self {
            rk,
            const_key,
            key_block: *key_block,
        }
    }

    /// Reads `UnityPlayer.dll` as inert bytes and dynamically discovers all candidate `Mr0k` keys.
    pub fn discover_from_unity_player(pe_path: &Path) -> Result<Vec<Self>, AsbError> {
        let pe = fs::read(pe_path).map_err(|e| AsbError::io(pe_path, e))?;
        let keys = Self::discover_from_bytes(&pe)?;
        debug!(
            path = %pe_path.display(),
            candidates = keys.len(),
            "dynamically discovered Mr0k candidate key schedules"
        );
        Ok(keys)
    }

    /// Scans inert PE bytes for `mt19937_64` + `mov ecx, 0xB00` key derivation sites and derives
    /// every candidate `Mr0kKey`.
    pub fn discover_from_bytes(pe: &[u8]) -> Result<Vec<Self>, AsbError> {
        let sections = parse_pe_sections(pe)?;
        let pat = MT19937_64_MULTIPLIER.to_le_bytes();
        let mut keys = Vec::new();
        let mut pos = 0usize;

        while pos + 0x120 <= pe.len() {
            let Some(rel) = pe[pos..].windows(8).position(|w| w == pat) else {
                break;
            };
            let o = pos + rel;
            pos = o + 1;
            let Some(win) = pe.get(o..o + 0x120) else {
                break;
            };
            let Some(k) = win.windows(5).position(|w| w == MOV_ECX_0B00) else {
                continue;
            };

            let mut seed = None;
            let seed_limit = 0x50.min(win.len().saturating_sub(6));
            for j in 8..seed_limit {
                if win[j] == 0xBA && win[j + 5] == 0xE8 {
                    let s = u32::from_le_bytes([win[j + 1], win[j + 2], win[j + 3], win[j + 4]]);
                    seed = Some(u64::from(s));
                    break;
                }
            }

            let mut base_rva = None;
            let lea_end = (k + 0x40).min(win.len().saturating_sub(7));
            for j in (k + 5)..lea_end {
                if (win[j] == 0x48 || win[j] == 0x4C)
                    && win[j + 1] == 0x8D
                    && (win[j + 2] & 0xC7) == 0x05
                {
                    let disp = i32::from_le_bytes([win[j + 3], win[j + 4], win[j + 5], win[j + 6]])
                        as isize;
                    if let Some(rip) = fo_to_rva(&sections, o + j + 7)
                        && let Some(target) = rip.checked_add_signed(disp)
                    {
                        base_rva = Some(target);
                        break;
                    }
                }
            }

            if let (Some(sd), Some(brva)) = (seed, base_rva)
                && let Some(base_fo) = rva_to_fo(&sections, brva)
                && base_fo
                    .checked_add(0x1C00)
                    .is_some_and(|end| end <= pe.len())
            {
                keys.push(Self::derive(pe, base_fo, sd));
            }
        }

        if keys.is_empty() {
            return Err(AsbError::Mr0kKeyDiscovery {
                detail: "no Mr0k key derivation sites found in UnityPlayer.dll".to_string(),
            });
        }
        Ok(keys)
    }

    fn derive(pe: &[u8], base_fo: usize, seed: u64) -> Self {
        let company = b"miHoYo Co.,Ltd.";
        let mut mt1 = Mt19937_64::new(seed);
        let mut buf32 = [0u8; 32];
        for chunk in buf32.chunks_exact_mut(8) {
            chunk.copy_from_slice(&mt1.next().to_le_bytes());
        }
        let pos = (mt1.next() % (32 - company.len() as u64)) as usize;
        buf32[pos..pos + company.len()].copy_from_slice(company);
        for chunk in buf32.chunks_exact_mut(8) {
            let cur = u64::from_le_bytes([
                chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
            ]);
            chunk.copy_from_slice(&(cur ^ mt1.next()).to_le_bytes());
        }

        let seed2 = u64::from_le_bytes([
            buf32[0], buf32[1], buf32[2], buf32[3], buf32[4], buf32[5], buf32[6], buf32[7],
        ]);
        let mut mt2 = Mt19937_64::new(seed2);
        let r15 = (mt2.next() & 0x1FF) as usize;

        let mut exp_key = [0u8; 0xB00];
        for (i, slot) in exp_key.iter_mut().enumerate() {
            *slot = pe[base_fo + r15 + i] ^ pe[base_fo + 0x1000 + i] ^ buf32[8 + (i & 7)];
        }

        let mut const_key = [0u8; 16];
        for (i, slot) in const_key.iter_mut().enumerate() {
            *slot = pe[base_fo + 0x0B00 + 2 * r15 + i]
                ^ pe[base_fo + 0x1000 + 2 * r15 + i]
                ^ buf32[16 + i];
        }

        let mut key_block = [0u64; 128];
        for slot in &mut key_block {
            *slot = mt2.next();
        }

        let mut rk = [[0u8; 16]; 11];
        for (r, round_key) in rk.iter_mut().enumerate() {
            for (j, byte) in round_key.iter_mut().enumerate() {
                let mut acc = 0u8;
                for k in 0..16 {
                    acc ^= exp_key[r * 256 + j * 16 + k];
                }
                *byte = acc;
            }
        }

        Self {
            rk,
            const_key,
            key_block,
        }
    }

    /// Equivalent Inverse AES-128 block decryption (`AES-128 EqInvCipher`).
    #[must_use]
    pub(crate) fn aes_eq_inv_dec(&self, inp: [u8; 16]) -> [u8; 16] {
        let mut s = inp;
        for (byte, &rk0) in s.iter_mut().zip(&self.rk[0]) {
            *byte ^= rk0;
        }
        for round_key in &self.rk[1..10] {
            let mut t = [0u8; 16];
            for i in 0..16 {
                t[i] = AES_INV_SBOX[usize::from(s[INV_SHIFT_ROWS[i]])];
            }
            let mut m = [0u8; 16];
            for c in 0..4 {
                let b = c * 4;
                m[b] = gf_mul(0x0e, t[b])
                    ^ gf_mul(0x0b, t[b + 1])
                    ^ gf_mul(0x0d, t[b + 2])
                    ^ gf_mul(0x09, t[b + 3]);
                m[b + 1] = gf_mul(0x09, t[b])
                    ^ gf_mul(0x0e, t[b + 1])
                    ^ gf_mul(0x0b, t[b + 2])
                    ^ gf_mul(0x0d, t[b + 3]);
                m[b + 2] = gf_mul(0x0d, t[b])
                    ^ gf_mul(0x09, t[b + 1])
                    ^ gf_mul(0x0e, t[b + 2])
                    ^ gf_mul(0x0b, t[b + 3]);
                m[b + 3] = gf_mul(0x0b, t[b])
                    ^ gf_mul(0x0d, t[b + 1])
                    ^ gf_mul(0x09, t[b + 2])
                    ^ gf_mul(0x0e, t[b + 3]);
            }
            for i in 0..16 {
                s[i] = m[i] ^ round_key[i];
            }
        }
        let mut out = [0u8; 16];
        for i in 0..16 {
            out[i] = AES_INV_SBOX[usize::from(s[INV_SHIFT_ROWS[i]])] ^ self.rk[10][i];
        }
        out
    }

    /// Decrypts a `"mr0k"`-prefixed compressed block, returning the inner payload starting at
    /// offset `0x14` (which should begin with an Oodle header `0x8C {0x06, 0x0A, 0x0C}`).
    #[must_use]
    pub fn decrypt(&self, raw: &[u8]) -> Option<Vec<u8>> {
        let sz = raw.len();
        if sz < 0x114 || raw.get(0..4) != Some(b"mr0k") {
            return None;
        }
        let mut buf = raw.to_vec();
        let k1_in = slice_to_16(&buf[0x04..0x14])?;
        let mut k2 = [0u8; 16];
        for i in 0..16 {
            k2[i] = buf[0x74 + i] ^ self.const_key[i];
        }
        let k3_in = slice_to_16(&buf[0x84..0x94])?;

        let mut k1 = self.aes_eq_inv_dec(k1_in);
        for i in 0..16 {
            k1[i] ^= k2[i];
        }
        let mut k3_new = self.aes_eq_inv_dec(k3_in);
        for i in 0..16 {
            k3_new[i] ^= k2[i] ^ k1[i];
        }

        let k2_u64 = u64::from_le_bytes([k2[0], k2[1], k2[2], k2[3], k2[4], k2[5], k2[6], k2[7]]);
        let k3_u64 = u64::from_le_bytes([
            k3_new[0], k3_new[1], k3_new[2], k3_new[3], k3_new[4], k3_new[5], k3_new[6], k3_new[7],
        ]);
        let k1_u64 = u64::from_le_bytes([k1[0], k1[1], k1[2], k1[3], k1[4], k1[5], k1[6], k1[7]]);
        let seed = ((sz as u64 - 0x14).wrapping_add(k2_u64)) ^ k3_u64 ^ k1_u64;

        let rem = sz - 0x94;
        let nq = if rem >= 0x2000 {
            0x80
        } else if rem >= 0x80 {
            (rem / 128) * 2
        } else {
            0
        };
        for (i, &kb_word) in self.key_block.iter().enumerate().take(nq) {
            let off = 0x94 + 8 * i;
            let v = u64::from_le_bytes([
                buf[off],
                buf[off + 1],
                buf[off + 2],
                buf[off + 3],
                buf[off + 4],
                buf[off + 5],
                buf[off + 6],
                buf[off + 7],
            ]);
            let dec = v ^ seed ^ kb_word;
            buf[off..off + 8].copy_from_slice(&dec.to_le_bytes());
        }
        buf[0x84..0x94].copy_from_slice(&k3_new);
        Some(buf[0x14..].to_vec())
    }

    /// Checks whether a decrypted payload begins with a valid Oodle stream magic
    /// (`0x8C {0x06 Kraken, 0x0A Mermaid/Selkie, 0x0C Leviathan}`).
    #[must_use]
    pub fn is_valid_oodle_magic(payload: &[u8]) -> bool {
        payload.len() >= 2 && payload[0] == 0x8C && matches!(payload[1], 0x06 | 0x0A | 0x0C)
    }
}

/// Thread-safe lazy pool of dynamically discovered `Mr0kKey` candidates that avoids scanning
/// `UnityPlayer.dll` unless an encrypted block is encountered, and caches the winning key index
/// once self-validated against Oodle magic + decompression.
#[derive(Debug)]
pub(crate) struct Mr0kKeyPool {
    pe_path: PathBuf,
    keys: OnceLock<Result<Vec<Mr0kKey>, String>>,
    preferred_idx: AtomicUsize,
}

impl Mr0kKeyPool {
    pub(crate) fn new(pe_path: PathBuf) -> Self {
        Self {
            pe_path,
            keys: OnceLock::new(),
            preferred_idx: AtomicUsize::new(0),
        }
    }

    pub(crate) fn keys(&self) -> Result<&[Mr0kKey], AsbError> {
        let res = self.keys.get_or_init(|| {
            Mr0kKey::discover_from_unity_player(&self.pe_path).map_err(|e| e.to_string())
        });
        match res {
            Ok(k) => Ok(k.as_slice()),
            Err(msg) => Err(AsbError::Mr0kKeyDiscovery {
                detail: msg.clone(),
            }),
        }
    }

    pub(crate) fn preferred_index(&self) -> usize {
        self.preferred_idx.load(Ordering::Relaxed)
    }

    pub(crate) fn set_preferred_index(&self, idx: usize) {
        self.preferred_idx.store(idx, Ordering::Relaxed);
    }
}

/// Lightweight fingerprint input for `UnityPlayer.dll` (file size + first 4 KiB PE header) so warm
/// cache validation never reads the full ~45 MiB binary.
pub(crate) fn read_unity_player_header_fingerprint(
    pe_path: &Path,
) -> Result<(u64, Vec<u8>), AsbError> {
    if !pe_path.is_file() {
        return Ok((0, Vec::new()));
    }
    let meta = fs::metadata(pe_path).map_err(|e| AsbError::io(pe_path, e))?;
    let file_size = meta.len();
    let mut file = File::open(pe_path).map_err(|e| AsbError::io(pe_path, e))?;
    let mut header = vec![0u8; 4096.min(file_size as usize)];
    file.read_exact(&mut header)
        .map_err(|e| AsbError::io(pe_path, e))?;
    Ok((file_size, header))
}

fn read_u16_le(data: &[u8], off: usize) -> Result<u16, AsbError> {
    let s = data
        .get(off..off + 2)
        .ok_or_else(|| AsbError::Mr0kKeyDiscovery {
            detail: format!("PE truncated reading u16 at {off:#x}"),
        })?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le(data: &[u8], off: usize) -> Result<u32, AsbError> {
    let s = data
        .get(off..off + 4)
        .ok_or_else(|| AsbError::Mr0kKeyDiscovery {
            detail: format!("PE truncated reading u32 at {off:#x}"),
        })?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn slice_to_16(slice: &[u8]) -> Option<[u8; 16]> {
    if slice.len() != 16 {
        return None;
    }
    let mut out = [0u8; 16];
    out.copy_from_slice(slice);
    Some(out)
}
