//! `ENCR` v0 `UnityFS` bundle unpacker using pure Safe Rust (`lz4_flex` + `oozextract` + `Mr0k`).

use crate::error::AsbError;
use crate::mr0k::{Mr0kKey, Mr0kKeyPool};

/// Unpacked primary `SerializedFile` CAB payload extracted from an `ENCR` bundle slice.
#[derive(Debug, Clone)]
pub(crate) struct UnpackedCab {
    /// Raw `SerializedFile` bytes.
    pub(crate) data: Vec<u8>,
    /// True if at least one data block required `Mr0k` decryption.
    pub(crate) was_mr0k_encrypted: bool,
}

#[derive(Clone, Copy)]
struct StorageBlock {
    uncomp_size: usize,
    comp_size: usize,
    flags: u16,
}

/// Unpacks an `ENCR` v0 `UnityFS` bundle slice into its primary `SerializedFile` CAB bytes.
pub(crate) fn unpack_encr_bundle(
    buf: &[u8],
    mr0k_pool: &Mr0kKeyPool,
    extractor: &mut oozextract::Extractor,
) -> Result<UnpackedCab, AsbError> {
    if buf.len() < 25 || buf.get(0..4) != Some(b"ENCR") {
        return Err(AsbError::InvalidBundle {
            detail: format!("not an ENCR bundle (len={})", buf.len()),
        });
    }

    let comp_info_sz = read_u32_be(buf, 13)? as usize;
    let uncomp_info_sz = read_u32_be(buf, 17)? as usize;
    let flags = read_u32_be(buf, 21)?;

    let info_end = 25usize
        .checked_add(comp_info_sz)
        .ok_or_else(|| AsbError::InvalidBundle {
            detail: "BlocksInfo size overflow".to_string(),
        })?;
    let info_raw = buf
        .get(25..info_end)
        .ok_or_else(|| AsbError::InvalidBundle {
            detail: format!("BlocksInfo out of bounds: {info_end} > {}", buf.len()),
        })?;

    let info = match flags & 0x3F {
        0 => {
            if info_raw.len() != uncomp_info_sz {
                return Err(AsbError::InvalidBundle {
                    detail: format!(
                        "uncompressed BlocksInfo size mismatch: {} != {uncomp_info_sz}",
                        info_raw.len()
                    ),
                });
            }
            info_raw.to_vec()
        }
        2 | 3 => decompress_lz4_checked(info_raw, uncomp_info_sz)?,
        other => {
            return Err(AsbError::InvalidBundle {
                detail: format!("unsupported BlocksInfo compression type {other}"),
            });
        }
    };

    let (blocks, cab_off, cab_sz) = parse_blocks_info(&info)?;
    let cab_end = cab_off
        .checked_add(cab_sz)
        .ok_or_else(|| AsbError::InvalidBundle {
            detail: "CAB range overflow".to_string(),
        })?;

    let mut stream = Vec::with_capacity(cab_end);
    let mut dp = info_end;
    let mut was_mr0k_encrypted = false;

    for blk in blocks {
        let next_dp = dp
            .checked_add(blk.comp_size)
            .ok_or_else(|| AsbError::InvalidBundle {
                detail: "data block offset overflow".to_string(),
            })?;
        let raw = buf
            .get(dp..next_dp)
            .ok_or_else(|| AsbError::InvalidBundle {
                detail: format!("data block out of bounds: {next_dp} > {}", buf.len()),
            })?;
        dp = next_dp;

        if decode_data_block(raw, blk, mr0k_pool, extractor, &mut stream)? {
            was_mr0k_encrypted = true;
        }
        if stream.len() >= cab_end {
            break;
        }
    }

    let cab_slice = stream
        .get(cab_off..cab_end)
        .ok_or_else(|| AsbError::InvalidBundle {
            detail: format!(
                "decompressed stream shorter than CAB range ({} < {cab_end})",
                stream.len()
            ),
        })?;

    Ok(UnpackedCab {
        data: cab_slice.to_vec(),
        was_mr0k_encrypted,
    })
}

fn decode_data_block(
    raw: &[u8],
    blk: StorageBlock,
    mr0k_pool: &Mr0kKeyPool,
    extractor: &mut oozextract::Extractor,
    stream: &mut Vec<u8>,
) -> Result<bool, AsbError> {
    let bct = blk.flags & 0x3F;
    match bct {
        0 => {
            if raw.len() != blk.uncomp_size {
                return Err(AsbError::InvalidBundle {
                    detail: format!(
                        "uncompressed block size mismatch: {} != {}",
                        raw.len(),
                        blk.uncomp_size
                    ),
                });
            }
            stream.extend_from_slice(raw);
            Ok(false)
        }
        2 | 3 => {
            let dec = decompress_lz4_checked(raw, blk.uncomp_size)?;
            stream.extend_from_slice(&dec);
            Ok(false)
        }
        6 => {
            let mut dec = vec![0u8; blk.uncomp_size];
            extractor
                .read_from_slice(raw, &mut dec)
                .map_err(|e| AsbError::Decompression {
                    codec: "Oodle",
                    detail: format!("block type 6 failed: {e:?}"),
                })?;
            stream.extend_from_slice(&dec);
            Ok(false)
        }
        7 => {
            if blk.comp_size >= 0x114 && raw.starts_with(b"mr0k") {
                let dec = decrypt_and_decompress_mr0k(raw, blk.uncomp_size, mr0k_pool, extractor)?;
                stream.extend_from_slice(&dec);
                Ok(true)
            } else {
                let mut dec = vec![0u8; blk.uncomp_size];
                extractor
                    .read_from_slice(raw, &mut dec)
                    .map_err(|e| AsbError::Decompression {
                        codec: "Oodle",
                        detail: format!("block type 7 (unencrypted) failed: {e:?}"),
                    })?;
                stream.extend_from_slice(&dec);
                Ok(false)
            }
        }
        other => Err(AsbError::InvalidBundle {
            detail: format!("unsupported data block compression type {other}"),
        }),
    }
}

fn parse_blocks_info(info: &[u8]) -> Result<(Vec<StorageBlock>, usize, usize), AsbError> {
    let mut ip = 0usize;
    let bcnt = read_u32_be(info, ip)? as usize;
    ip += 4;

    let mut blocks = Vec::with_capacity(bcnt);
    for _ in 0..bcnt {
        let uncomp_size = read_u32_be(info, ip)? as usize;
        let comp_size = read_u32_be(info, ip + 4)? as usize;
        let flags = read_u16_be(info, ip + 8)?;
        ip += 10;
        blocks.push(StorageBlock {
            uncomp_size,
            comp_size,
            flags,
        });
    }

    let dcnt = read_u32_be(info, ip)? as usize;
    ip += 4;

    let mut cab: Option<(usize, usize)> = None;
    for _ in 0..dcnt {
        let doff = read_u64_be(info, ip)? as usize;
        let dsz = read_u64_be(info, ip + 8)? as usize;
        let dfl = read_u32_be(info, ip + 16)?;
        ip += 20;

        let tail = info.get(ip..).ok_or_else(|| AsbError::InvalidBundle {
            detail: "truncated directory entry name in BlocksInfo".to_string(),
        })?;
        let nul_pos = tail
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| AsbError::InvalidBundle {
                detail: "unterminated directory entry name in BlocksInfo".to_string(),
            })?;
        let dname = &tail[..nul_pos];
        ip += nul_pos + 1;

        if (dfl & 4) != 0 && !dname.ends_with(b".resS") && !dname.ends_with(b".resource") {
            cab = Some((doff, dsz));
        }
    }

    let (cab_off, cab_sz) = cab.ok_or_else(|| AsbError::InvalidBundle {
        detail: "no SerializedFile CAB entry found in BlocksInfo directory".to_string(),
    })?;
    Ok((blocks, cab_off, cab_sz))
}

fn decompress_lz4_checked(src: &[u8], expected_len: usize) -> Result<Vec<u8>, AsbError> {
    let out =
        lz4_flex::block::decompress(src, expected_len).map_err(|e| AsbError::Decompression {
            codec: "LZ4",
            detail: e.to_string(),
        })?;
    if out.len() != expected_len {
        return Err(AsbError::Decompression {
            codec: "LZ4",
            detail: format!(
                "length mismatch: got {}, expected {expected_len}",
                out.len()
            ),
        });
    }
    Ok(out)
}

fn decrypt_and_decompress_mr0k(
    raw: &[u8],
    uncomp_size: usize,
    mr0k_pool: &Mr0kKeyPool,
    extractor: &mut oozextract::Extractor,
) -> Result<Vec<u8>, AsbError> {
    let keys = mr0k_pool.keys()?;
    if keys.is_empty() {
        return Err(AsbError::Mr0kDecryptFailed {
            detail: "no candidate Mr0k keys available".to_string(),
        });
    }

    let preferred = mr0k_pool.preferred_index().min(keys.len() - 1);
    let mut order = Vec::with_capacity(keys.len());
    order.push(preferred);
    for idx in 0..keys.len() {
        if idx != preferred {
            order.push(idx);
        }
    }

    for idx in order {
        let Some(decrypted) = keys[idx].decrypt(raw) else {
            continue;
        };
        if !Mr0kKey::is_valid_oodle_magic(&decrypted) {
            continue;
        }
        let mut dec = vec![0u8; uncomp_size];
        if extractor.read_from_slice(&decrypted, &mut dec).is_ok() {
            if idx != preferred {
                mr0k_pool.set_preferred_index(idx);
            }
            return Ok(dec);
        }
    }

    Err(AsbError::Mr0kDecryptFailed {
        detail: format!(
            "none of {} candidate Mr0k keys produced a valid Oodle stream",
            keys.len()
        ),
    })
}

fn read_u16_be(data: &[u8], off: usize) -> Result<u16, AsbError> {
    let s = data
        .get(off..off + 2)
        .ok_or_else(|| AsbError::InvalidBundle {
            detail: format!("truncated ENCR reading u16 BE at {off}"),
        })?;
    Ok(u16::from_be_bytes([s[0], s[1]]))
}

fn read_u32_be(data: &[u8], off: usize) -> Result<u32, AsbError> {
    let s = data
        .get(off..off + 4)
        .ok_or_else(|| AsbError::InvalidBundle {
            detail: format!("truncated ENCR reading u32 BE at {off}"),
        })?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64_be(data: &[u8], off: usize) -> Result<u64, AsbError> {
    let s = data
        .get(off..off + 8)
        .ok_or_else(|| AsbError::InvalidBundle {
            detail: format!("truncated ENCR reading u64 BE at {off}"),
        })?;
    Ok(u64::from_be_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}
