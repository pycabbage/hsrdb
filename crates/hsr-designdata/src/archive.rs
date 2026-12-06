//! Lazy, thread-safe `DesignData` directory archive reader.

use crate::error::DecodeError;
use crate::manifest::{DesignVBundle, DesignVEntry, DesignVIndex, SrmiManifest, designv_sub_id};
use crate::textmap::TextMap;
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

struct BundleSlot {
    data: OnceLock<Vec<u8>>,
    load_lock: Mutex<()>,
}

impl BundleSlot {
    const fn new() -> Self {
        Self {
            data: OnceLock::new(),
            load_lock: Mutex::new(()),
        }
    }
}

impl fmt::Debug for BundleSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BundleSlot")
            .field("loaded_bytes", &self.data.get().map(Vec::len))
            .finish_non_exhaustive()
    }
}

/// Archive view over a `DesignData` directory containing `DesignV_*.bytes` and bundle `.bytes` files.
///
/// Supports both `Windows/<md5>.bytes` (`tag == ""`) and `Windows/<tag>/<md5>.bytes` (`tag != ""`).
/// Bundles are loaded lazily on first access using lock-free [`OnceLock`] reads after load, so
/// [`DesignDataArchive`] can be safely shared across `rayon` threads without loading unneeded
/// language bundles.
#[derive(Debug)]
pub struct DesignDataArchive {
    root_dir: PathBuf,
    srmi: Option<SrmiManifest>,
    index: DesignVIndex,
    slots: Vec<BundleSlot>,
}

impl DesignDataArchive {
    /// Opens a `DesignData` directory (e.g. `output/cache/designdata/<rev>/` or
    /// `.../DesignData/Windows/`).
    ///
    /// If `M_DesignV.bytes` is present, its `SRMI` manifest selects the exact `DesignV_{md5}.bytes`
    /// index file; otherwise the directory is scanned for a `DesignV_*.bytes` file.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, DecodeError> {
        let root_dir = dir.as_ref().to_path_buf();
        let m_path = root_dir.join("M_DesignV.bytes");

        let (srmi, designv_path) = if m_path.is_file() {
            let raw = std::fs::read(&m_path).map_err(|source| DecodeError::Io {
                path: m_path.clone(),
                source,
            })?;
            let manifest = SrmiManifest::parse(&raw)?;
            let dv_path = root_dir.join(manifest.designv_filename());
            (Some(manifest), dv_path)
        } else {
            let dv_path = find_designv_file(&root_dir)?;
            (None, dv_path)
        };

        let dv_raw = std::fs::read(&designv_path).map_err(|source| DecodeError::Io {
            path: designv_path.clone(),
            source,
        })?;
        let index = DesignVIndex::parse(&dv_raw)?;
        let slots = (0..index.bundles.len())
            .map(|_| BundleSlot::new())
            .collect();

        Ok(Self {
            root_dir,
            srmi,
            index,
            slots,
        })
    }

    /// Returns the root directory of this archive.
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Returns the parsed `SRMI` manifest if `M_DesignV.bytes` was present.
    #[must_use]
    pub fn srmi(&self) -> Option<&SrmiManifest> {
        self.srmi.as_ref()
    }

    /// Returns the parsed [`DesignVIndex`].
    #[must_use]
    pub fn index(&self) -> &DesignVIndex {
        &self.index
    }

    /// Returns the filesystem path for bundle `bundle_idx` (`<root>/<md5>.bytes` for `tag == ""`,
    /// or `<root>/<tag>/<md5>.bytes` for `tag != ""`).
    #[must_use]
    pub fn bundle_path(&self, bundle: &DesignVBundle) -> PathBuf {
        if bundle.tag.is_empty() {
            self.root_dir.join(format!("{}.bytes", bundle.md5_hex))
        } else {
            self.root_dir
                .join(&bundle.tag)
                .join(format!("{}.bytes", bundle.md5_hex))
        }
    }

    /// Returns `true` if the bundle file for `bundle_idx` exists on disk.
    #[must_use]
    pub fn has_bundle_file(&self, bundle_idx: usize) -> bool {
        self.index
            .bundles
            .get(bundle_idx)
            .is_some_and(|b| self.bundle_path(b).is_file())
    }

    /// Returns the sub-entries metadata slice for `bundle_idx`.
    #[must_use]
    pub fn bundle_entries(&self, bundle_idx: usize) -> Option<&[DesignVEntry]> {
        self.index
            .bundles
            .get(bundle_idx)
            .map(|b| b.entries.as_slice())
    }

    /// Loads (if not already loaded) and returns the raw bytes of bundle `bundle_idx`.
    pub fn bundle_bytes(&self, bundle_idx: usize) -> Result<&[u8], DecodeError> {
        let slot = self
            .slots
            .get(bundle_idx)
            .ok_or(DecodeError::BundleOutOfBounds {
                index: bundle_idx,
                count: self.slots.len(),
            })?;

        if let Some(buf) = slot.data.get() {
            return Ok(buf.as_slice());
        }

        let _guard = slot
            .load_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(buf) = slot.data.get() {
            return Ok(buf.as_slice());
        }

        let bundle = &self.index.bundles[bundle_idx];
        let path = self.bundle_path(bundle);
        let data = std::fs::read(&path).map_err(|source| DecodeError::Io {
            path: path.clone(),
            source,
        })?;

        if data.len() as u64 != bundle.file_size {
            return Err(DecodeError::BundleSizeMismatch {
                bundle_idx,
                path,
                actual: data.len() as u64,
                expected: bundle.file_size,
            });
        }

        let _ = slot.data.set(data);
        slot.data.get().map(Vec::as_slice).ok_or_else(|| {
            DecodeError::InvalidDesignV(format!("failed to initialize bundle slot B{bundle_idx}"))
        })
    }

    /// Looks up a raw entry payload by `DesignV` `sub_id` (`xxHash64`) in O(1),
    /// loading the containing bundle lazily if needed.
    pub fn get_entry(&self, sub_id: u64) -> Result<Option<&[u8]>, DecodeError> {
        let Some((bundle_idx, offset, size)) = self.index.lookup(sub_id) else {
            return Ok(None);
        };
        let bundle = self.bundle_bytes(bundle_idx)?;
        let start = offset as usize;
        let end = start
            .checked_add(size as usize)
            .ok_or(DecodeError::UnexpectedEof {
                offset: start,
                needed: size as usize,
                len: bundle.len(),
            })?;
        let slice = bundle.get(start..end).ok_or(DecodeError::UnexpectedEof {
            offset: start,
            needed: size as usize,
            len: bundle.len(),
        })?;
        Ok(Some(slice))
    }

    /// Looks up a raw entry payload by its exact `DesignV` logical path
    /// (e.g. `"BakedConfig/ExcelOutput/Textmap_en.bytes"`).
    pub fn get_by_path(&self, path: &str) -> Result<Option<&[u8]>, DecodeError> {
        self.get_entry(designv_sub_id(path))
    }

    /// Returns all `sub_id` keys present in the `DesignV` index.
    #[must_use]
    pub fn all_sub_ids(&self) -> HashSet<u64> {
        self.index.all_sub_ids()
    }

    /// Convenience helper to load and parse the full `Textmap_{lang}.bytes` table for a language
    /// code (e.g. `"en"`, `"jp"`, `"cn"`).
    pub fn load_textmap(&self, lang: &str) -> Result<TextMap, DecodeError> {
        let path = format!("BakedConfig/ExcelOutput/Textmap_{lang}.bytes");
        let bytes = self
            .get_by_path(&path)?
            .ok_or(DecodeError::EntryNotFound(path))?;
        TextMap::parse(bytes)
    }

    /// Convenience helper to load and parse the starter `TextmapMain_{lang}.bytes` table.
    pub fn load_start_textmap(&self, lang: &str) -> Result<TextMap, DecodeError> {
        let path = format!("BakedConfig/ExcelOutput/TextmapMain_{lang}.bytes");
        let bytes = self
            .get_by_path(&path)?
            .ok_or(DecodeError::EntryNotFound(path))?;
        TextMap::parse(bytes)
    }
}

fn find_designv_file(dir: &Path) -> Result<PathBuf, DecodeError> {
    let entries = std::fs::read_dir(dir).map_err(|source| DecodeError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let mut matches: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| DecodeError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.is_file()
            && let Some(name) = path.file_name().and_then(|s| s.to_str())
            && name.starts_with("DesignV_")
            && std::path::Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("bytes"))
        {
            matches.push(path);
        }
    }
    matches.sort();
    matches
        .into_iter()
        .next()
        .ok_or_else(|| DecodeError::MissingDesignV(dir.to_path_buf()))
}
