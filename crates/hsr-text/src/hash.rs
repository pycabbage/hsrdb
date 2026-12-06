//! Hashing functions matching HSR's `RPG.Client.TextID` and `DesignV` short-name hashing.

/// Computes HSR's 2-lane DJB2 `StableHash32` over UTF-16LE code units.
///
/// Matches `RPG.Client.TextID`'s 32-bit hash:
/// - `h1 = 5381u32`, `h2 = 5381u32`
/// - Even UTF-16 code units update `h1`, odd UTF-16 code units update `h2` via
///   `h = ((h << 5).wrapping_add(h)) ^ (c as u32)`
/// - Final value: `h1.wrapping_add(h2.wrapping_mul(1_566_083_941)) as i32`
#[must_use]
pub fn stable_hash32(s: &str) -> i32 {
    let mut h1: u32 = 5381;
    let mut h2: u32 = 5381;

    for (idx, code_unit) in s.encode_utf16().enumerate() {
        let c = u32::from(code_unit);
        if idx % 2 == 0 {
            h1 = ((h1 << 5).wrapping_add(h1)) ^ c;
        } else {
            h2 = ((h2 << 5).wrapping_add(h2)) ^ c;
        }
    }

    let combined = h1.wrapping_add(h2.wrapping_mul(1_566_083_941));
    i32::from_ne_bytes(combined.to_ne_bytes())
}

/// Computes standard `xxHash64` with seed `0`.
#[inline]
#[must_use]
pub fn xxhash64(bytes: &[u8]) -> u64 {
    xxhash_rust::xxh64::xxh64(bytes, 0)
}

/// Computes the 64-bit `TextMap` lookup key (`xxHash64` of the UTF-8 key bytes with seed `0`).
#[inline]
#[must_use]
pub fn text_hash64(key: &str) -> u64 {
    xxhash64(key.as_bytes())
}
