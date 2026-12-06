//! Deterministic, OS-independent UTF-8 (no BOM) / LF (`\n`) document and metadata writer.

use std::fs;
use std::path::{Path, PathBuf};

use hsr_text::Language;

use crate::error::ExtractError;
use crate::model::Document;

/// Validates and normalizes a document relative path (without `.txt`), enforcing forward slashes
/// and rejecting empty paths, absolute paths, drive letters, NUL bytes, or `..` traversal.
pub fn validate_relative_path(relative_path: &str) -> Result<String, ExtractError> {
    let trimmed = relative_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(ExtractError::InvalidPath(relative_path.to_owned()));
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(ExtractError::InvalidPath(relative_path.to_owned()));
    }

    let replaced = trimmed.replace('\\', "/");
    let stripped = replaced.strip_suffix(".txt").unwrap_or(&replaced);
    if stripped.is_empty() {
        return Err(ExtractError::InvalidPath(relative_path.to_owned()));
    }

    let mut segments = Vec::new();
    for seg in stripped.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') {
            return Err(ExtractError::InvalidPath(relative_path.to_owned()));
        }
        segments.push(seg);
    }

    Ok(segments.join("/"))
}

/// Normalizes line endings to LF (`\n`) and guarantees a single trailing newline for non-empty text.
#[must_use]
pub fn normalize_lf_trailing(text: &str) -> String {
    let mut out = if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_owned()
    };
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Normalizes a document `.txt` body for deterministic, clean output:
/// - Converts CRLF/CR line endings to LF (`\n`).
/// - Trims trailing horizontal ASCII whitespace (`' '`, `'\t'`) on each line.
/// - Collapses 3 or more consecutive newlines (`>= 2` blank lines) to a single blank line (`\n\n`).
/// - Trims leading and trailing blank lines and outer ASCII whitespace.
/// - Appends a single trailing `\n` when non-empty (returns `""` when empty/whitespace-only).
#[must_use]
pub fn normalize_body(text: &str) -> String {
    let lf = if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_owned()
    };

    let mut out = String::with_capacity(lf.len().saturating_add(1));
    let mut blank_run = 0usize;
    let mut started = false;

    for raw_line in lf.split('\n') {
        let trimmed_end = raw_line.trim_end_matches([' ', '\t']);
        if trimmed_end.is_empty() {
            if started {
                blank_run += 1;
            }
            continue;
        }
        if started {
            if blank_run >= 1 {
                out.push('\n');
            }
            out.push('\n');
            out.push_str(trimmed_end);
            blank_run = 0;
        } else {
            let first = trimmed_end.trim_start_matches([' ', '\t']);
            out.push_str(first);
            started = true;
            blank_run = 0;
        }
    }

    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Computes the filesystem `.txt` and `.txt.metadata.json` paths for a validated forward-slash
/// `normalized_rel_path` under `<output_dir>/<lang>/`.
#[must_use]
pub fn document_output_paths(
    output_dir: &Path,
    lang: Language,
    normalized_rel_path: &str,
) -> (PathBuf, PathBuf) {
    let mut base = output_dir.join(lang.as_code());
    let parts: Vec<&str> = normalized_rel_path.split('/').collect();
    if let Some((last, dirs)) = parts.split_last() {
        for dir in dirs {
            base.push(dir);
        }
        let txt_path = base.join(format!("{last}.txt"));
        let meta_path = base.join(format!("{last}.txt.metadata.json"));
        (txt_path, meta_path)
    } else {
        (
            base.join(format!("{normalized_rel_path}.txt")),
            base.join(format!("{normalized_rel_path}.txt.metadata.json")),
        )
    }
}

/// Writes `<output_dir>/<lang>/<relative_path>.txt` (UTF-8 no BOM, LF `\n`, trailing newline)
/// and `<output_dir>/<lang>/<relative_path>.txt.metadata.json` (pretty 2-space deterministic JSON,
/// LF `\n`, trailing newline, exact 13 top-level keys from `02` §4.1).
///
/// Returns `body.chars().count()` of the normalized `.txt` payload.
pub fn write_document(
    output_dir: &Path,
    lang: Language,
    game_version: &str,
    revision: u32,
    doc: &Document,
) -> Result<usize, ExtractError> {
    let normalized_id = validate_relative_path(&doc.relative_path)?;
    let (txt_path, meta_path) = document_output_paths(output_dir, lang, &normalized_id);

    if let Some(parent) = txt_path.parent() {
        fs::create_dir_all(parent).map_err(|e| ExtractError::io(parent, e))?;
    }

    let body_lf = normalize_body(&doc.body);
    let char_count = body_lf.chars().count();

    let metadata = doc.to_metadata(lang, game_version, revision, &normalized_id);
    let mut meta_json = serde_json::to_string_pretty(&metadata)?;
    if meta_json.contains('\r') {
        meta_json = meta_json.replace("\r\n", "\n").replace('\r', "\n");
    }
    if !meta_json.ends_with('\n') {
        meta_json.push('\n');
    }

    fs::write(&txt_path, body_lf.as_bytes()).map_err(|e| ExtractError::io(&txt_path, e))?;
    fs::write(&meta_path, meta_json.as_bytes()).map_err(|e| ExtractError::io(&meta_path, e))?;

    Ok(char_count)
}

/// Removes `<output_dir>/<lang>/` when `--clean` is enabled, without touching `<output_dir>/cache/`.
pub fn clean_language_dir(output_dir: &Path, lang: Language) -> Result<(), ExtractError> {
    let lang_dir = output_dir.join(lang.as_code());
    if lang_dir.exists() {
        fs::remove_dir_all(&lang_dir).map_err(|e| ExtractError::io(&lang_dir, e))?;
    }
    Ok(())
}
