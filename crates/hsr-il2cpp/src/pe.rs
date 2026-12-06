//! Pure-Rust PE64/COFF reader and fast game-build fingerprinting.
//!
//! Never loads or executes `GameAssembly.dll` as a dynamic library and never loads the
//! ~340 MiB `il2cpp` section into memory during metadata bootstrap. Works identically on
//! Windows, Linux, and macOS with `#![forbid(unsafe_code)]`.

use crate::error::Il2CppError;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Current cache fingerprint format version. Bump whenever `hsr-il2cpp` or `hsr-schema`
/// derivation semantics change in a way that invalidates cached `HSRS`/`HSRP` artifacts.
pub const FINGERPRINT_FORMAT_VERSION: u32 = 1;

/// Metadata for a single PE section header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeSection {
    /// Section name (trailing NUL bytes stripped), e.g. `.text`, `.rdata`, `.upx0`, `il2cpp`.
    pub name: String,
    /// Virtual size in memory (`Misc.VirtualSize`).
    pub virtual_size: u32,
    /// Relative virtual address (`VirtualAddress`).
    pub virtual_address: u32,
    /// Size of raw data on disk (`SizeOfRawData`).
    pub raw_size: u32,
    /// File offset of raw data on disk (`PointerToRawData`).
    pub raw_offset: u32,
    /// Section characteristics flags (`Characteristics`).
    pub characteristics: u32,
}

impl PeSection {
    /// Returns the mapped virtual end RVA (`virtual_address + max(virtual_size, raw_size)`).
    #[must_use]
    pub fn virtual_end(&self) -> u64 {
        u64::from(self.virtual_address) + u64::from(self.virtual_size.max(self.raw_size))
    }

    /// Returns the file-backed virtual end RVA (`virtual_address + raw_size`).
    #[must_use]
    pub fn raw_virtual_end(&self) -> u64 {
        u64::from(self.virtual_address) + u64::from(self.raw_size)
    }

    /// Returns `true` if the section has `IMAGE_SCN_MEM_EXECUTE` (`0x2000_0000`).
    #[must_use]
    pub fn is_executable(&self) -> bool {
        (self.characteristics & 0x2000_0000) != 0
    }
}

/// Lightweight Pure-Rust PE64/COFF handle.
///
/// Stores only parsed header metadata and the file path; section bytes and code slices
/// are read on demand via `File::seek`, keeping resident RAM minimal.
#[derive(Debug, Clone)]
pub struct PeImage {
    path: PathBuf,
    file_size: u64,
    time_date_stamp: u32,
    image_base: u64,
    size_of_image: u32,
    pe_header_offset: u32,
    pe_headers_raw: Vec<u8>,
    sections: Vec<PeSection>,
}

impl PeImage {
    /// Parses PE64 DOS/COFF/Optional headers and section table from `path`.
    ///
    /// Reads only the first header pages (typically <= 4 KiB) from disk.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Il2CppError> {
        let path = path.as_ref().to_path_buf();
        let mut file = File::open(&path).map_err(|source| Il2CppError::Io {
            path: path.clone(),
            source,
        })?;
        let file_size = file
            .metadata()
            .map_err(|source| Il2CppError::Io {
                path: path.clone(),
                source,
            })?
            .len();

        let mut dos = [0u8; 64];
        file.read_exact(&mut dos)
            .map_err(|_| Il2CppError::InvalidPe("file smaller than 64-byte DOS header".into()))?;
        if &dos[0..2] != b"MZ" {
            return Err(Il2CppError::InvalidPe("missing MZ signature".into()));
        }
        let pe_off = read_u32_le(&dos, 0x3C)?;

        file.seek(SeekFrom::Start(u64::from(pe_off)))
            .map_err(|source| Il2CppError::Io {
                path: path.clone(),
                source,
            })?;
        let mut coff = [0u8; 24];
        file.read_exact(&mut coff)
            .map_err(|_| Il2CppError::InvalidPe("truncated PE/COFF header".into()))?;
        if &coff[0..4] != b"PE\0\0" {
            return Err(Il2CppError::InvalidPe("missing PE\\0\\0 signature".into()));
        }
        let machine = read_u16_le(&coff, 4)?;
        if machine != 0x8664 {
            return Err(Il2CppError::InvalidPe(format!(
                "unsupported COFF machine 0x{machine:04x} (expected 0x8664 AMD64)"
            )));
        }
        let num_sections = usize::from(read_u16_le(&coff, 6)?);
        let time_date_stamp = read_u32_le(&coff, 8)?;
        let opt_size = usize::from(read_u16_le(&coff, 20)?);
        if opt_size < 112 {
            return Err(Il2CppError::InvalidPe(format!(
                "optional header too small for PE32+ ({opt_size} bytes)"
            )));
        }

        let sec_table_len = num_sections
            .checked_mul(40)
            .ok_or_else(|| Il2CppError::InvalidPe("section count overflow".into()))?;
        let total_hdr_len = 24usize
            .checked_add(opt_size)
            .and_then(|v| v.checked_add(sec_table_len))
            .ok_or_else(|| Il2CppError::InvalidPe("PE header size overflow".into()))?;

        file.seek(SeekFrom::Start(u64::from(pe_off)))
            .map_err(|source| Il2CppError::Io {
                path: path.clone(),
                source,
            })?;
        let mut pe_headers_raw = vec![0u8; total_hdr_len];
        file.read_exact(&mut pe_headers_raw)
            .map_err(|_| Il2CppError::InvalidPe("truncated PE optional/section headers".into()))?;

        let opt = &pe_headers_raw[24..24 + opt_size];
        let opt_magic = read_u16_le(opt, 0)?;
        if opt_magic != 0x020B {
            return Err(Il2CppError::InvalidPe(format!(
                "unsupported optional header magic 0x{opt_magic:04x} (expected 0x020b PE32+)"
            )));
        }
        let image_base = read_u64_le(opt, 24)?;
        let size_of_image = read_u32_le(opt, 56)?;

        let mut sections = Vec::with_capacity(num_sections);
        let sec_base = 24 + opt_size;
        for i in 0..num_sections {
            let sh = &pe_headers_raw[sec_base + i * 40..sec_base + (i + 1) * 40];
            let name_bytes = &sh[0..8];
            let name_end = name_bytes.iter().position(|&b| b == 0).unwrap_or(8);
            let name = String::from_utf8_lossy(&name_bytes[..name_end]).into_owned();
            sections.push(PeSection {
                name,
                virtual_size: read_u32_le(sh, 8)?,
                virtual_address: read_u32_le(sh, 12)?,
                raw_size: read_u32_le(sh, 16)?,
                raw_offset: read_u32_le(sh, 20)?,
                characteristics: read_u32_le(sh, 36)?,
            });
        }

        Ok(Self {
            path,
            file_size,
            time_date_stamp,
            image_base,
            size_of_image,
            pe_header_offset: pe_off,
            pe_headers_raw,
            sections,
        })
    }

    /// Path to the PE file on disk.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Total PE file size on disk in bytes.
    #[must_use]
    pub fn file_size(&self) -> u64 {
        self.file_size
    }

    /// COFF `TimeDateStamp` field.
    #[must_use]
    pub fn time_date_stamp(&self) -> u32 {
        self.time_date_stamp
    }

    /// Preferred 64-bit `ImageBase` (e.g. `0x1_8000_0000`).
    #[must_use]
    pub fn image_base(&self) -> u64 {
        self.image_base
    }

    /// `SizeOfImage` from the PE32+ optional header.
    #[must_use]
    pub fn size_of_image(&self) -> u32 {
        self.size_of_image
    }

    /// Byte offset of the `PE\0\0` signature within the file.
    #[must_use]
    pub fn pe_header_offset(&self) -> u32 {
        self.pe_header_offset
    }

    /// Raw bytes of the COFF header + optional header + section table (for fingerprinting).
    #[must_use]
    pub fn pe_headers_raw(&self) -> &[u8] {
        &self.pe_headers_raw
    }

    /// Slice of all parsed PE sections.
    #[must_use]
    pub fn sections(&self) -> &[PeSection] {
        &self.sections
    }

    /// Looks up a section by exact name (e.g. `.text`, `.rdata`, `.upx0`, `il2cpp`).
    #[must_use]
    pub fn section_by_name(&self, name: &str) -> Option<&PeSection> {
        self.sections.iter().find(|s| s.name == name)
    }

    /// Finds the section covering `rva` (using virtual extent).
    #[must_use]
    pub fn section_of_rva(&self, rva: u64) -> Option<&PeSection> {
        self.sections
            .iter()
            .find(|s| rva >= u64::from(s.virtual_address) && rva < s.virtual_end())
    }

    /// Converts an RVA to its file offset if mapped to file-backed raw data.
    #[must_use]
    pub fn rva_to_file_offset(&self, rva: u64) -> Option<u64> {
        for s in &self.sections {
            let start = u64::from(s.virtual_address);
            let end = s.raw_virtual_end();
            if rva >= start && rva < end {
                return Some(u64::from(s.raw_offset) + (rva - start));
            }
        }
        None
    }

    /// Converts a file offset back to its RVA.
    #[must_use]
    pub fn file_offset_to_rva(&self, offset: u64) -> Option<u64> {
        for s in &self.sections {
            let start = u64::from(s.raw_offset);
            let end = start + u64::from(s.raw_size);
            if offset >= start && offset < end {
                return Some(u64::from(s.virtual_address) + (offset - start));
            }
        }
        None
    }

    /// Converts a 64-bit preferred virtual address (VA) into an RVA if within the image.
    #[must_use]
    pub fn va_to_rva(&self, va: u64) -> Option<u64> {
        let rva = va.checked_sub(self.image_base)?;
        if rva < u64::from(self.size_of_image) {
            Some(rva)
        } else {
            None
        }
    }

    /// Reads an entire named section's raw bytes from disk via `File::seek`.
    pub fn read_section(&self, name: &str) -> Result<Vec<u8>, Il2CppError> {
        let sec = self
            .section_by_name(name)
            .ok_or_else(|| Il2CppError::InvalidPe(format!("missing PE section '{name}'")))?;
        self.read_file_slice(u64::from(sec.raw_offset), sec.raw_size as usize)
    }

    /// Reads `len` bytes starting at `rva` via `File::seek`.
    pub fn read_rva_slice(&self, rva: u64, len: usize) -> Result<Vec<u8>, Il2CppError> {
        let sec = self
            .sections
            .iter()
            .find(|s| rva >= u64::from(s.virtual_address) && rva < s.raw_virtual_end())
            .ok_or(Il2CppError::UnmappedRva(rva))?;
        let offset_in_sec = (rva - u64::from(sec.virtual_address)) as usize;
        let avail = (sec.raw_size as usize).saturating_sub(offset_in_sec);
        if len > avail {
            return Err(Il2CppError::OutOfBounds {
                offset: offset_in_sec,
                len,
                limit: sec.raw_size as usize,
            });
        }
        let file_off = u64::from(sec.raw_offset) + offset_in_sec as u64;
        self.read_file_slice(file_off, len)
    }

    /// Reads up to `max_len` bytes starting at `rva`, clamped cleanly to the end of its section.
    pub fn read_rva_slice_clamped(&self, rva: u64, max_len: usize) -> Result<Vec<u8>, Il2CppError> {
        let sec = self
            .sections
            .iter()
            .find(|s| rva >= u64::from(s.virtual_address) && rva < s.raw_virtual_end())
            .ok_or(Il2CppError::UnmappedRva(rva))?;
        let offset_in_sec = (rva - u64::from(sec.virtual_address)) as usize;
        let avail = (sec.raw_size as usize).saturating_sub(offset_in_sec);
        let len = max_len.min(avail);
        let file_off = u64::from(sec.raw_offset) + offset_in_sec as u64;
        self.read_file_slice(file_off, len)
    }

    /// Reads an exact raw file slice via `File::seek`.
    pub fn read_file_slice(&self, file_offset: u64, len: usize) -> Result<Vec<u8>, Il2CppError> {
        if file_offset.saturating_add(len as u64) > self.file_size {
            return Err(Il2CppError::OutOfBounds {
                offset: file_offset as usize,
                len,
                limit: self.file_size as usize,
            });
        }
        let mut file = File::open(&self.path).map_err(|source| Il2CppError::Io {
            path: self.path.clone(),
            source,
        })?;
        file.seek(SeekFrom::Start(file_offset))
            .map_err(|source| Il2CppError::Io {
                path: self.path.clone(),
                source,
            })?;
        let mut buf = vec![0u8; len];
        file.read_exact(&mut buf)
            .map_err(|source| Il2CppError::Io {
                path: self.path.clone(),
                source,
            })?;
        Ok(buf)
    }

    /// Opens an independent read-only handle to the PE file for batched `read_rva_into` calls
    /// (avoids re-opening the OS file handle thousands of times in `hsr-schema`).
    pub fn open_reader(&self) -> Result<PeSliceReader<'_>, Il2CppError> {
        let file = File::open(&self.path).map_err(|source| Il2CppError::Io {
            path: self.path.clone(),
            source,
        })?;
        Ok(PeSliceReader { pe: self, file })
    }

    /// Given a sorted slice of method RVAs (e.g. from `Il2CppMetadata::sorted_method_rvas()`),
    /// computes the maximum byte span of a method starting at `rva`, bounded by the next method RVA
    /// and the enclosing section end, capped at `max_cap`.
    #[must_use]
    pub fn method_span_bound(&self, rva: u64, sorted_method_rvas: &[u64], max_cap: usize) -> usize {
        let Some(sec) = self.section_of_rva(rva) else {
            return 0;
        };
        let sec_rem = sec.raw_virtual_end().saturating_sub(rva);
        let idx = sorted_method_rvas.partition_point(|&m| m <= rva);
        let next_rem = sorted_method_rvas
            .get(idx)
            .map_or(sec_rem, |&next| next.saturating_sub(rva));
        let bound = sec_rem.min(next_rem).min(max_cap as u64);
        bound as usize
    }
}

/// Reusable `File`-backed slice reader for high-throughput RVA reads (e.g., `hsr-schema` reading
/// thousands of method bodies from `il2cpp` without loading the 340 MiB section).
#[derive(Debug)]
pub struct PeSliceReader<'a> {
    pe: &'a PeImage,
    file: File,
}

impl PeSliceReader<'_> {
    /// Reads up to `max_len` bytes starting at `rva`, clamped to the enclosing section's raw end.
    pub fn read_rva_clamped(&mut self, rva: u64, max_len: usize) -> Result<Vec<u8>, Il2CppError> {
        let sec = self
            .pe
            .sections
            .iter()
            .find(|s| rva >= u64::from(s.virtual_address) && rva < s.raw_virtual_end())
            .ok_or(Il2CppError::UnmappedRva(rva))?;
        let offset_in_sec = (rva - u64::from(sec.virtual_address)) as usize;
        let avail = (sec.raw_size as usize).saturating_sub(offset_in_sec);
        let len = max_len.min(avail);
        let file_off = u64::from(sec.raw_offset) + offset_in_sec as u64;
        self.file
            .seek(SeekFrom::Start(file_off))
            .map_err(|source| Il2CppError::Io {
                path: self.pe.path.clone(),
                source,
            })?;
        let mut buf = vec![0u8; len];
        self.file
            .read_exact(&mut buf)
            .map_err(|source| Il2CppError::Io {
                path: self.pe.path.clone(),
                source,
            })?;
        Ok(buf)
    }
}

/// Resolved file paths for `GameAssembly.dll`, `global-metadata.dat`, and `startup-metadata.dat`.
#[derive(Debug, Clone)]
pub struct GameFiles {
    /// `<game_dir>/GameAssembly.dll`
    pub game_assembly: PathBuf,
    /// `<game_dir>/StarRail_Data/il2cpp_data/Metadata/global-metadata.dat`
    pub global_metadata: PathBuf,
    /// `<game_dir>/StarRail_Data/il2cpp_data/Metadata/startup-metadata.dat`
    pub startup_metadata: PathBuf,
}

/// Resolves and verifies the existence of the three required IL2CPP files under `game_dir`.
pub fn locate_game_files(game_dir: &Path) -> Result<GameFiles, Il2CppError> {
    let game_assembly = game_dir.join("GameAssembly.dll");
    let meta_dir = game_dir
        .join("StarRail_Data")
        .join("il2cpp_data")
        .join("Metadata");
    let global_metadata = meta_dir.join("global-metadata.dat");
    let startup_metadata = meta_dir.join("startup-metadata.dat");

    for p in [&game_assembly, &global_metadata, &startup_metadata] {
        if !p.is_file() {
            return Err(Il2CppError::MissingFile(p.clone()));
        }
    }
    Ok(GameFiles {
        game_assembly,
        global_metadata,
        startup_metadata,
    })
}

/// Computes a fast, collision-resistant SHA-256 build fingerprint (hex string) identifying
/// the exact game binary, IL2CPP metadata files, and `DesignV` index.
///
/// Designed for warm-cache lookup in `< 50 ms` without reading all ~538 MiB of `GameAssembly.dll`:
/// hashes `FINGERPRINT_FORMAT_VERSION`, `GameAssembly.dll` file size + COFF `TimeDateStamp` +
/// raw PE headers/section table, `global-metadata.dat` file size + head/tail/sampled SHA-256,
/// full `startup-metadata.dat` SHA-256 (`~4 MiB`), and `designv_md5`.
pub fn compute_game_fingerprint(game_dir: &Path, designv_md5: &str) -> Result<String, Il2CppError> {
    let files = locate_game_files(game_dir)?;
    let pe = PeImage::open(&files.game_assembly)?;

    let mut hasher = Sha256::new();
    hasher.update(b"hsrdb-fp-v");
    hasher.update(FINGERPRINT_FORMAT_VERSION.to_le_bytes());

    // GameAssembly.dll header + COFF timestamp + section table + exact file size
    hasher.update(pe.file_size().to_le_bytes());
    hasher.update(pe.time_date_stamp().to_le_bytes());
    hasher.update(pe.image_base().to_le_bytes());
    hasher.update(pe.size_of_image().to_le_bytes());
    hasher.update((pe.pe_headers_raw().len() as u64).to_le_bytes());
    hasher.update(pe.pe_headers_raw());

    // global-metadata.dat: exact size + head 64 KiB + middle 64 KiB + tail 64 KiB
    hash_file_head_mid_tail(&files.global_metadata, &mut hasher)?;

    // startup-metadata.dat (~4 MiB): full streaming SHA-256
    hash_file_full(&files.startup_metadata, &mut hasher)?;

    // DesignV MD5 (normalized lowercase)
    let md5_lower = designv_md5.trim().to_ascii_lowercase();
    hasher.update((md5_lower.len() as u64).to_le_bytes());
    hasher.update(md5_lower.as_bytes());

    let digest = hasher.finalize();
    Ok(hex_encode(&digest))
}

fn hash_file_head_mid_tail(path: &Path, hasher: &mut Sha256) -> Result<(), Il2CppError> {
    const CHUNK: usize = 64 * 1024;
    let mut file = File::open(path).map_err(|source| Il2CppError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let size = file
        .metadata()
        .map_err(|source| Il2CppError::Io {
            path: path.to_path_buf(),
            source,
        })?
        .len();
    hasher.update(size.to_le_bytes());

    if size <= (CHUNK as u64) * 3 {
        let mut buf = Vec::with_capacity(size as usize);
        file.read_to_end(&mut buf)
            .map_err(|source| Il2CppError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        hasher.update(&buf);
        return Ok(());
    }

    let mut buf = vec![0u8; CHUNK];
    let offsets = [0u64, size / 2 - (CHUNK as u64 / 2), size - CHUNK as u64];
    for off in offsets {
        file.seek(SeekFrom::Start(off))
            .map_err(|source| Il2CppError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        file.read_exact(&mut buf)
            .map_err(|source| Il2CppError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        hasher.update(&buf);
    }
    Ok(())
}

fn hash_file_full(path: &Path, hasher: &mut Sha256) -> Result<(), Il2CppError> {
    let mut file = File::open(path).map_err(|source| Il2CppError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let size = file
        .metadata()
        .map_err(|source| Il2CppError::Io {
            path: path.to_path_buf(),
            source,
        })?
        .len();
    hasher.update(size.to_le_bytes());
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|source| Il2CppError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0f)]));
    }
    out
}

#[inline]
pub(crate) fn read_u16_le(buf: &[u8], off: usize) -> Result<u16, Il2CppError> {
    let slice = buf.get(off..off + 2).ok_or(Il2CppError::OutOfBounds {
        offset: off,
        len: 2,
        limit: buf.len(),
    })?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
pub(crate) fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, Il2CppError> {
    let slice = buf.get(off..off + 4).ok_or(Il2CppError::OutOfBounds {
        offset: off,
        len: 4,
        limit: buf.len(),
    })?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
pub(crate) fn read_i32_le(buf: &[u8], off: usize) -> Result<i32, Il2CppError> {
    let slice = buf.get(off..off + 4).ok_or(Il2CppError::OutOfBounds {
        offset: off,
        len: 4,
        limit: buf.len(),
    })?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
pub(crate) fn read_u64_le(buf: &[u8], off: usize) -> Result<u64, Il2CppError> {
    let slice = buf.get(off..off + 8).ok_or(Il2CppError::OutOfBounds {
        offset: off,
        len: 8,
        limit: buf.len(),
    })?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}
