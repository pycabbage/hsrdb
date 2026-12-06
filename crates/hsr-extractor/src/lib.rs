//! Integrated text extraction builders, foreign-key resolution, deterministic UTF-8/LF document
//! writer, and 100.00% `TextMap` coverage verification for Honkai: Star Rail.
//!
//! Pure Safe Rust (`#![forbid(unsafe_code)]`), OS-independent across Windows / Linux / macOS,
//! with zero `unwrap`/`expect` calls.

#![forbid(unsafe_code)]

pub mod categories;
pub mod context;
pub mod error;
pub mod model;
pub mod repo;
pub mod writer;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::PathBuf;

use hsr_designdata::TextMap;
use hsr_text::Language;
use rayon::prelude::*;
use tracing::{debug, info};

pub use crate::context::{
    LangContext, extract_fixpoints_from_value, extract_numeric_params_from_value,
    extract_struct_fixpoint_growth_params, find_sibling_numeric_params,
    find_sibling_numeric_params_for_field, value_to_text_hash64,
};
pub use crate::error::ExtractError;
pub use crate::model::{
    Category, Document, DocumentMetadata, ExtractConfig, ExtractionReport, GAME_NAME,
    LanguageCoverageReport, METADATA_SCHEMA_VERSION,
};
pub use crate::repo::{ExcelTableData, GameDataRepo};
pub use crate::writer::{
    clean_language_dir, document_output_paths, normalize_body, normalize_lf_trailing,
    validate_relative_path, write_document,
};

/// Runs structured category extraction (`1..=16`), optional residual `TextMap` catch-all
/// (`categories == None`), deterministic parallel document writing, and strict 100.00%
/// `TextMap` coverage verification for a single `language`.
pub fn extract_language(
    repo: &GameDataRepo<'_>,
    language: Language,
    textmap: &TextMap,
    config: &ExtractConfig,
) -> Result<LanguageCoverageReport, ExtractError> {
    if config.clean {
        clean_language_dir(&config.output_dir, language)?;
    }

    let ctx = LangContext::new(repo, language, textmap, config.render_options(language));
    let selected = config.selected_categories();

    let mut all_docs: Vec<Document> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut structured_covered: HashSet<u64> = HashSet::with_capacity(textmap.len());
    let mut filtered_empty_docs = 0usize;

    // 1. Run selected categories in canonical deterministic order (1..=16)
    for category in selected {
        let docs = categories::extract_category(category, &ctx)?;
        filtered_empty_docs += accept_documents(
            docs,
            language,
            textmap,
            &ctx,
            &mut seen_paths,
            &mut structured_covered,
            &mut all_docs,
            "structured",
        )?;
    }

    let structured_keys = structured_covered.len();
    let mut all_covered = structured_covered;

    // 2. Run residual TextMap catch-all on full extractions (`categories == None`)
    if config.is_full_extraction() {
        let residual_docs = categories::system_and_ui::extract_residual(&ctx, &all_covered)?;
        filtered_empty_docs += accept_documents(
            residual_docs,
            language,
            textmap,
            &ctx,
            &mut seen_paths,
            &mut all_covered,
            &mut all_docs,
            "residual",
        )?;
    }

    if filtered_empty_docs > 0 {
        debug!(
            language = %language,
            filtered_empty_docs,
            "filtered empty/hollow documents before writing"
        );
    }

    // 3. Sort deterministically, pre-create parent dirs, and write in parallel
    all_docs.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    let total_chars = write_documents_parallel(&all_docs, language, config)?;

    // 4. Tally category counts & verify 100.00% TextMap coverage
    let report = build_coverage_report(
        language,
        textmap,
        &all_docs,
        &all_covered,
        structured_keys,
        total_chars,
    );

    info!(
        language = %language,
        documents = report.document_count,
        covered = report.covered_keys,
        total = report.total_textmap_keys,
        structured = report.structured_keys,
        residual = report.residual_keys,
        missing = report.missing_keys.len(),
        "completed language extraction"
    );

    if config.strict_coverage && config.is_full_extraction() && !report.missing_keys.is_empty() {
        return Err(ExtractError::IncompleteCoverage {
            language,
            total_textmap_keys: report.total_textmap_keys,
            covered_keys: report.covered_keys,
            missing_count: report.missing_keys.len(),
            sample_missing: report.missing_keys.iter().copied().take(32).collect(),
        });
    }

    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn accept_documents(
    docs: Vec<Document>,
    language: Language,
    textmap: &TextMap,
    ctx: &LangContext<'_>,
    seen_paths: &mut HashSet<String>,
    covered: &mut HashSet<u64>,
    all_docs: &mut Vec<Document>,
    stage: &str,
) -> Result<usize, ExtractError> {
    let mut filtered = 0usize;
    for mut doc in docs {
        doc.body = normalize_body(&doc.body);
        if doc.is_empty_or_hollow() {
            filtered += 1;
            debug!(
                language = %language,
                stage,
                category = %doc.category,
                path = %doc.relative_path,
                hash_count = doc.referenced_hash64.len(),
                body_empty = doc.body.trim().is_empty(),
                "filtered empty/hollow document"
            );
            continue;
        }
        let norm_path = validate_relative_path(&doc.relative_path)?;
        if !seen_paths.insert(norm_path.clone()) {
            return Err(ExtractError::InvalidState(format!(
                "duplicate {stage} document path '{norm_path}' for language '{language}'"
            )));
        }
        for &h64 in &doc.referenced_hash64 {
            if textmap.get(h64).is_some() {
                covered.insert(h64);
            }
        }
        ctx.mark_visited_all(doc.referenced_hash64.iter().copied());
        all_docs.push(doc);
    }
    Ok(filtered)
}

fn write_documents_parallel(
    docs: &[Document],
    language: Language,
    config: &ExtractConfig,
) -> Result<usize, ExtractError> {
    let mut parent_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for doc in docs {
        let norm_path = validate_relative_path(&doc.relative_path)?;
        let (txt_path, _) = document_output_paths(&config.output_dir, language, &norm_path);
        if let Some(parent) = txt_path.parent() {
            parent_dirs.insert(parent.to_path_buf());
        }
    }
    for dir in &parent_dirs {
        fs::create_dir_all(dir).map_err(|e| ExtractError::io(dir, e))?;
    }

    let write_all = || -> Result<Vec<usize>, ExtractError> {
        docs.par_iter()
            .map(|doc| {
                write_document(
                    &config.output_dir,
                    language,
                    &config.game_version,
                    config.design_data_revision,
                    doc,
                )
            })
            .collect()
    };

    let char_counts = if config.jobs > 0 {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(config.jobs)
            .build()
            .map_err(|e| ExtractError::InvalidState(format!("failed to build thread pool: {e}")))?;
        pool.install(write_all)?
    } else {
        write_all()?
    };

    Ok(char_counts.into_iter().sum())
}

fn build_coverage_report(
    language: Language,
    textmap: &TextMap,
    docs: &[Document],
    all_covered: &HashSet<u64>,
    structured_keys: usize,
    total_chars: usize,
) -> LanguageCoverageReport {
    let mut category_counts: BTreeMap<String, usize> = BTreeMap::new();
    for doc in docs {
        *category_counts
            .entry(doc.category.dir_name().to_owned())
            .or_insert(0) += 1;
    }

    let total_textmap_keys = textmap.len();
    let covered_keys = all_covered.len();
    let residual_keys = covered_keys.saturating_sub(structured_keys);

    let mut missing_keys: Vec<u64> = textmap
        .keys()
        .filter(|h| !all_covered.contains(h))
        .collect();
    missing_keys.sort_unstable();

    LanguageCoverageReport {
        language,
        total_textmap_keys,
        covered_keys,
        structured_keys,
        residual_keys,
        missing_keys,
        document_count: docs.len(),
        total_chars,
        category_counts,
    }
}

/// Extracts all configured languages in `config.languages` sequentially using the shared
/// language-independent [`GameDataRepo`].
pub fn extract_all(
    repo: &GameDataRepo<'_>,
    config: &ExtractConfig,
) -> Result<ExtractionReport, ExtractError> {
    let mut reports = Vec::with_capacity(config.languages.len());
    for &language in &config.languages {
        let textmap = repo.archive().load_textmap(language.as_code())?;
        let lang_report = extract_language(repo, language, &textmap, config)?;
        reports.push(lang_report);
    }

    Ok(ExtractionReport {
        game_version: config.game_version.clone(),
        design_data_revision: config.design_data_revision,
        languages: reports,
    })
}

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests {
    use std::collections::{BTreeSet, HashMap, HashSet};
    use std::fmt::Write as _;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use hsr_designdata::{
        DESIGNV_MAGIC, DESIGNV_VERSION, DesignDataArchive, TextMap, Value, designv_sub_id,
        stable_hash32,
    };
    use hsr_schema::{
        ExcelFileSchema, FieldSchema, FieldWire, PathTable, SchemaRegistry, TypeSchema,
    };
    use hsr_text::{GenderMode, Language, ParamSpec, f64_to_fixpoint_standard, text_hash64};
    use serde_json::{Value as JsonValue, json};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn unique_temp_dir(tag: &str) -> Result<PathBuf, std::io::Error> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "hsr_extractor_{tag}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn encode_uvarint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                out.push(b | 0x80);
            } else {
                out.push(b);
                break;
            }
        }
    }

    fn encode_svarint(v: i64, out: &mut Vec<u8>) {
        let zz = ((v << 1) ^ (v >> 63)) as u64;
        encode_uvarint(zz, out);
    }

    fn encode_str(s: &str, out: &mut Vec<u8>) {
        encode_uvarint(s.len() as u64, out);
        out.extend_from_slice(s.as_bytes());
    }

    fn build_synthetic_textmap(rows: &[(&str, &str, bool)]) -> Result<TextMap, DecodeErrorAlias> {
        let mut buf = Vec::new();
        encode_svarint(i64::try_from(rows.len()).unwrap_or(0), &mut buf);
        for &(key, text, has_param) in rows {
            let h32 = stable_hash32(key);
            let h64 = text_hash64(key);
            let mask: u64 = if has_param { 0x07 } else { 0x03 };
            encode_uvarint(mask, &mut buf);
            encode_svarint(i64::from(h32), &mut buf);
            encode_uvarint(h64, &mut buf);
            encode_str(text, &mut buf);
            if has_param {
                buf.push(1);
            }
        }
        TextMap::parse(&buf)
    }

    type DecodeErrorAlias = hsr_designdata::DecodeError;

    struct BundleSpec<'s> {
        idx: u8,
        tag: &'s str,
        blob: Vec<u8>,
        entries: Vec<(u64, u32, u32)>,
    }

    /// Creates a minimal on-disk synthetic `DesignDataArchive` with 1 common bundle containing
    /// `AvatarConfig.bytes`, `AvatarConfigLD.bytes`, `TextJoinConfig.bytes`, `TextJoinItem.bytes`,
    /// a `B6` `LevelGraphConfig` referencing a `.playable`, and a `Textmap_en.bytes` bundle.
    fn build_synthetic_fixture(
        dir: &std::path::Path,
        tm_rows: &[(&str, &str, bool)],
    ) -> Result<(DesignDataArchive, SchemaRegistry, PathTable), Box<dyn std::error::Error>> {
        // Build TextJoinItem row: TextJoinItemID=101, TextJoinText=TextID("TJ_TROTTER")
        let mut join_item_bytes = Vec::new();
        join_item_bytes.push(0); // has_hash_index
        encode_svarint(1, &mut join_item_bytes);
        encode_uvarint(0b11, &mut join_item_bytes);
        encode_svarint(101, &mut join_item_bytes);
        encode_svarint(i64::from(stable_hash32("TJ_TROTTER")), &mut join_item_bytes);
        encode_uvarint(text_hash64("TJ_TROTTER"), &mut join_item_bytes);

        // Build TextJoinConfig row: TextJoinID=54, DefaultItem=101, TextJoinItemList=[101]
        let mut join_cfg_bytes = Vec::new();
        join_cfg_bytes.push(0);
        encode_svarint(1, &mut join_cfg_bytes);
        encode_uvarint(0b111, &mut join_cfg_bytes);
        encode_svarint(54, &mut join_cfg_bytes);
        encode_svarint(101, &mut join_cfg_bytes);
        encode_svarint(1, &mut join_cfg_bytes);
        encode_svarint(101, &mut join_cfg_bytes);

        // Build AvatarConfig row: AvatarID=1001, AvatarName=TextID("AV_1001"), ParamList=[0.24]
        let mut av_bytes = Vec::new();
        av_bytes.push(0);
        encode_svarint(1, &mut av_bytes);
        encode_uvarint(0b111, &mut av_bytes);
        encode_svarint(1001, &mut av_bytes);
        encode_svarint(i64::from(stable_hash32("AV_1001")), &mut av_bytes);
        encode_uvarint(text_hash64("AV_1001"), &mut av_bytes);
        encode_svarint(1, &mut av_bytes);
        encode_svarint(f64_to_fixpoint_standard(0.24), &mut av_bytes);

        // Build AvatarConfigLD row: AvatarID=1014, AvatarName=TextID("AV_1014")
        let mut av_ld_bytes = Vec::new();
        av_ld_bytes.push(0);
        encode_svarint(1, &mut av_ld_bytes);
        encode_uvarint(0b11, &mut av_ld_bytes);
        encode_svarint(1014, &mut av_ld_bytes);
        encode_svarint(i64::from(stable_hash32("AV_1014")), &mut av_ld_bytes);
        encode_uvarint(text_hash64("AV_1014"), &mut av_ld_bytes);

        // Build B6 LevelGraphConfig referencing a .playable
        let mut b6_bytes = Vec::new();
        encode_uvarint(0b1, &mut b6_bytes);
        encode_str(
            "Story/Discussion/Mission/1030101/DS10301010201.playable",
            &mut b6_bytes,
        );

        // Build Textmap_en.bytes
        let mut tm_bytes = Vec::new();
        encode_svarint(i64::try_from(tm_rows.len()).unwrap_or(0), &mut tm_bytes);
        for &(key, text, has_param) in tm_rows {
            let mask: u64 = if has_param { 0x07 } else { 0x03 };
            encode_uvarint(mask, &mut tm_bytes);
            encode_svarint(i64::from(stable_hash32(key)), &mut tm_bytes);
            encode_uvarint(text_hash64(key), &mut tm_bytes);
            encode_str(text, &mut tm_bytes);
            if has_param {
                tm_bytes.push(1);
            }
        }

        let join_item_path = "BakedConfig/ExcelOutput/TextJoinItem.bytes";
        let join_cfg_path = "BakedConfig/ExcelOutput/TextJoinConfig.bytes";
        let p_av = "BakedConfig/ExcelOutputGameCore/AvatarConfig.bytes";
        let p_av_ld = "BakedConfig/ExcelOutput/AvatarConfigLD.bytes";
        let p_b6 = "BakedConfig/Story/Discussion/Mission/1030101/DS103010102.bytes";
        let p_tm = "BakedConfig/ExcelOutput/Textmap_en.bytes";

        // Assemble bundle 2 (Excel) and bundle 6 (B6) + bundle 7 ("en")
        let mut b2_blob = Vec::new();
        let mut b2_entries = Vec::new();
        for (path, payload) in [
            (join_item_path, &join_item_bytes),
            (join_cfg_path, &join_cfg_bytes),
            (p_av, &av_bytes),
            (p_av_ld, &av_ld_bytes),
        ] {
            let off = b2_blob.len() as u32;
            b2_blob.extend_from_slice(payload);
            b2_entries.push((designv_sub_id(path), payload.len() as u32, off));
        }

        let b6_entries = vec![(designv_sub_id(p_b6), b6_bytes.len() as u32, 0u32)];
        let tm_entries = vec![(designv_sub_id(p_tm), tm_bytes.len() as u32, 0u32)];

        let b_specs = vec![
            BundleSpec {
                idx: 0,
                tag: "",
                blob: Vec::new(),
                entries: Vec::new(),
            },
            BundleSpec {
                idx: 1,
                tag: "",
                blob: Vec::new(),
                entries: Vec::new(),
            },
            BundleSpec {
                idx: 2,
                tag: "",
                blob: b2_blob,
                entries: b2_entries,
            },
            BundleSpec {
                idx: 3,
                tag: "",
                blob: Vec::new(),
                entries: Vec::new(),
            },
            BundleSpec {
                idx: 4,
                tag: "",
                blob: Vec::new(),
                entries: Vec::new(),
            },
            BundleSpec {
                idx: 5,
                tag: "",
                blob: Vec::new(),
                entries: Vec::new(),
            },
            BundleSpec {
                idx: 6,
                tag: "",
                blob: b6_bytes,
                entries: b6_entries,
            },
            BundleSpec {
                idx: 7,
                tag: "en",
                blob: tm_bytes,
                entries: tm_entries,
            },
        ];

        let mut dv = Vec::new();
        dv.extend_from_slice(&DESIGNV_MAGIC.to_be_bytes());
        dv.extend_from_slice(&DESIGNV_VERSION.to_be_bytes());
        dv.extend_from_slice(&(b_specs.len() as u32).to_be_bytes());
        let total_entries: u32 = b_specs.iter().map(|s| s.entries.len() as u32).sum();
        dv.extend_from_slice(&total_entries.to_be_bytes());

        for spec in &b_specs {
            let md5 = [spec.idx + 1; 16];
            let mut hex = String::with_capacity(32);
            for b in &md5 {
                let _ = write!(hex, "{b:02x}");
            }
            let bundle_path = if spec.tag.is_empty() {
                dir.join(format!("{hex}.bytes"))
            } else {
                let sub = dir.join(spec.tag);
                fs::create_dir_all(&sub)?;
                sub.join(format!("{hex}.bytes"))
            };
            fs::write(&bundle_path, &spec.blob)?;

            dv.extend_from_slice(&u64::from(spec.idx).to_be_bytes());
            dv.extend_from_slice(&md5);
            dv.extend_from_slice(&(spec.blob.len() as u64).to_be_bytes());
            dv.extend_from_slice(&(spec.entries.len() as u32).to_be_bytes());
            for &(sub_id, sz, off) in &spec.entries {
                dv.extend_from_slice(&sub_id.to_be_bytes());
                dv.extend_from_slice(&sz.to_be_bytes());
                dv.extend_from_slice(&off.to_be_bytes());
            }
            dv.extend_from_slice(&(spec.tag.len() as u16).to_be_bytes());
            dv.extend_from_slice(spec.tag.as_bytes());
            dv.push(0x80);
        }

        fs::write(dir.join("DesignV_synthetic.bytes"), &dv)?;
        let archive = DesignDataArchive::open(dir)?;

        // Build SchemaRegistry
        let mut types = HashMap::new();
        types.insert(
            "RPG.GameCore.TextJoinItemRow".to_owned(),
            TypeSchema {
                name: "RPG.GameCore.TextJoinItemRow".to_owned(),
                reads_bytes: true,
                is_struct: false,
                mask_words: 1,
                fields: vec![
                    FieldSchema {
                        bit: 0,
                        name: "TextJoinItemID".to_owned(),
                        type_name: "int".to_owned(),
                        wire: FieldWire::Default,
                    },
                    FieldSchema {
                        bit: 1,
                        name: "TextJoinText".to_owned(),
                        type_name: "RPG.Client.TextID".to_owned(),
                        wire: FieldWire::TextIdBin,
                    },
                ],
            },
        );
        types.insert(
            "RPG.GameCore.TextJoinConfigRow".to_owned(),
            TypeSchema {
                name: "RPG.GameCore.TextJoinConfigRow".to_owned(),
                reads_bytes: true,
                is_struct: false,
                mask_words: 1,
                fields: vec![
                    FieldSchema {
                        bit: 0,
                        name: "TextJoinID".to_owned(),
                        type_name: "int".to_owned(),
                        wire: FieldWire::Default,
                    },
                    FieldSchema {
                        bit: 1,
                        name: "DefaultItem".to_owned(),
                        type_name: "int".to_owned(),
                        wire: FieldWire::Default,
                    },
                    FieldSchema {
                        bit: 2,
                        name: "TextJoinItemList".to_owned(),
                        type_name: "int[]".to_owned(),
                        wire: FieldWire::Default,
                    },
                ],
            },
        );
        types.insert(
            "RPG.GameCore.AvatarConfigRow".to_owned(),
            TypeSchema {
                name: "RPG.GameCore.AvatarConfigRow".to_owned(),
                reads_bytes: true,
                is_struct: false,
                mask_words: 1,
                fields: vec![
                    FieldSchema {
                        bit: 0,
                        name: "AvatarID".to_owned(),
                        type_name: "int".to_owned(),
                        wire: FieldWire::Default,
                    },
                    FieldSchema {
                        bit: 1,
                        name: "AvatarName".to_owned(),
                        type_name: "RPG.Client.TextID".to_owned(),
                        wire: FieldWire::TextIdBin,
                    },
                    FieldSchema {
                        bit: 2,
                        name: "ParamList".to_owned(),
                        type_name: "RPG.GameCore.FixPoint[]".to_owned(),
                        wire: FieldWire::Default,
                    },
                ],
            },
        );
        types.insert(
            "RPG.GameCore.LevelGraphConfig".to_owned(),
            TypeSchema {
                name: "RPG.GameCore.LevelGraphConfig".to_owned(),
                reads_bytes: true,
                is_struct: false,
                mask_words: 1,
                fields: vec![FieldSchema {
                    bit: 0,
                    name: "TimelineName".to_owned(),
                    type_name: "string".to_owned(),
                    wire: FieldWire::Default,
                }],
            },
        );

        let mut excel_files = HashMap::new();
        for (path, row_class) in [
            (join_item_path, "RPG.GameCore.TextJoinItemRow"),
            (join_cfg_path, "RPG.GameCore.TextJoinConfigRow"),
            (p_av, "RPG.GameCore.AvatarConfigRow"),
            (p_av_ld, "RPG.GameCore.AvatarConfigRow"),
        ] {
            let h = designv_sub_id(path);
            excel_files.insert(
                h,
                ExcelFileSchema {
                    hash64: h,
                    path: path.to_owned(),
                    row_class: row_class.to_owned(),
                    has_hash_index: true,
                    is_indexed: false,
                },
            );
        }

        let registry = SchemaRegistry {
            game_version: "4.7".to_owned(),
            types,
            dispatchers: HashMap::new(),
            excel_files,
            enums: HashMap::new(),
            special_types: hsr_schema::SpecialTypes::default(),
        };

        let mut path_table = PathTable::new();
        path_table.insert(6, p_b6.to_owned());

        Ok((archive, registry, path_table))
    }

    #[test]
    fn category_roundtrip_and_all_16_dir_names() {
        assert_eq!(Category::ALL.len(), 16);
        let expected = [
            "stories",
            "conversations",
            "cutscenes",
            "books",
            "messages",
            "characters",
            "light_cones",
            "relics",
            "simulated_universe",
            "currency_wars",
            "fate_collab",
            "enemies",
            "items",
            "world",
            "events",
            "system_and_ui",
        ];
        for (cat, exp) in Category::ALL.iter().zip(expected.iter()) {
            assert_eq!(cat.dir_name(), *exp);
            assert_eq!(cat.to_string(), *exp);
            assert_eq!(Category::from_name(exp).ok(), Some(*cat));
            assert_eq!(
                Category::from_name(&exp.to_ascii_uppercase()).ok(),
                Some(*cat)
            );
            assert_eq!(exp.parse::<Category>().ok(), Some(*cat));
        }
        assert_eq!(
            Category::from_name("light-cones").ok(),
            Some(Category::LightCones)
        );
        assert!(matches!(
            Category::from_name("nonexistent"),
            Err(ExtractError::UnknownCategory(_))
        ));
    }

    #[test]
    fn writer_enforces_exact_13_keys_lf_and_path_safety() -> TestResult {
        // Traversal & invalid paths rejected
        for bad in [
            "",
            "   ",
            "../escape",
            "characters/../evil",
            "/absolute/path",
            "C:/win/path",
            "a//b",
            "a/./b",
        ] {
            assert!(
                matches!(
                    validate_relative_path(bad),
                    Err(ExtractError::InvalidPath(_))
                ),
                "expected InvalidPath for {bad:?}"
            );
        }

        assert_eq!(
            validate_relative_path(r"characters\1001")?,
            "characters/1001"
        );

        let tmp = unique_temp_dir("writer")?;
        let mut hashes = BTreeSet::new();
        hashes.insert(111);
        hashes.insert(222);

        let doc = Document::new(
            r"characters\1001",
            Category::Characters,
            "playable",
            "March 7th",
            "# March 7th\r\nShields allies.",
        )
        .with_source_file(r"BakedConfig\ExcelOutputGameCore\AvatarConfig.bytes")
        .with_source_file("BakedConfig/ExcelOutput/AvatarAtlas.bytes")
        .with_source_file("BakedConfig/ExcelOutput/AvatarAtlas.bytes") // duplicate
        .with_referenced_hash64(hashes)
        .with_primary_ids(json!({ "avatar_id": 1001 }))
        .with_details(json!({ "damage_type": "Ice", "path": "Knight" }));

        let chars = write_document(&tmp, Language::En, "4.7", 17_377_843, &doc)?;
        let txt_path = tmp.join("en").join("characters").join("1001.txt");
        let meta_path = tmp
            .join("en")
            .join("characters")
            .join("1001.txt.metadata.json");

        let txt = fs::read_to_string(&txt_path)?;
        assert_eq!(txt, "# March 7th\nShields allies.\n");
        assert!(!txt.contains('\r'));
        assert_eq!(chars, txt.chars().count());

        let meta_raw = fs::read_to_string(&meta_path)?;
        assert!(!meta_raw.contains('\r'));
        assert!(meta_raw.ends_with('\n'));

        let meta_val: JsonValue = serde_json::from_str(&meta_raw)?;
        let obj = meta_val.as_object().ok_or("metadata must be JSON object")?;
        assert_eq!(obj.len(), 13);
        let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        for required in [
            "schema_version",
            "game",
            "game_version",
            "design_data_revision",
            "language",
            "category",
            "subcategory",
            "document_id",
            "title",
            "source_files",
            "primary_ids",
            "textmap_hash64_count",
            "details",
        ] {
            assert!(
                keys.contains(&required),
                "missing required 02 §4.1 key: {required}"
            );
        }
        assert_eq!(obj["schema_version"], json!(1));
        assert_eq!(obj["game"], json!("Honkai: Star Rail"));
        assert_eq!(obj["game_version"], json!("4.7"));
        assert_eq!(obj["design_data_revision"], json!(17_377_843));
        assert_eq!(obj["language"], json!("en"));
        assert_eq!(obj["category"], json!("characters"));
        assert_eq!(obj["subcategory"], json!("playable"));
        assert_eq!(obj["document_id"], json!("characters/1001"));
        assert_eq!(obj["title"], json!("March 7th"));
        assert_eq!(
            obj["source_files"],
            json!([
                "BakedConfig/ExcelOutput/AvatarAtlas.bytes",
                "BakedConfig/ExcelOutputGameCore/AvatarConfig.bytes"
            ])
        );
        assert_eq!(obj["primary_ids"], json!({ "avatar_id": 1001 }));
        assert_eq!(obj["textmap_hash64_count"], json!(2));
        assert_eq!(
            obj["details"],
            json!({ "damage_type": "Ice", "path": "Knight" })
        );

        // clean_language_dir removes only `<output_dir>/<lang>/`, preserving `<output_dir>/cache/`
        let cache_marker = tmp.join("cache").join("keep.txt");
        fs::create_dir_all(tmp.join("cache"))?;
        fs::write(&cache_marker, b"ok")?;
        clean_language_dir(&tmp, Language::En)?;
        assert!(!tmp.join("en").exists());
        assert!(cache_marker.is_file());

        let _ = fs::remove_dir_all(&tmp);
        Ok(())
    }

    #[test]
    fn repo_context_and_full_extraction_100_percent_coverage() -> TestResult {
        let fixture_dir = unique_temp_dir("fixture")?;
        let out_dir = unique_temp_dir("out")?;

        let tm_rows = [
            ("TJ_TROTTER", "Warp Trotter", false),
            ("AV_1001", "March 7th (+#1[i]%, {TEXTJOIN#54})", true),
            ("AV_1014", "Saber", false),
            ("NESTED_KEY", "NestedValue", false),
            ("EXTRA_KEY", "Hello {TextID#NESTED_KEY}!", false),
        ];

        let (archive, registry, paths) = build_synthetic_fixture(&fixture_dir, &tm_rows)?;
        let repo = GameDataRepo::load(&archive, &registry, &paths, None)?;

        assert_eq!(repo.table_count(), 4);
        assert_eq!(repo.rows("AvatarConfig").len(), 1);
        assert_eq!(repo.rows_with_ld("AvatarConfig").len(), 2);
        assert_eq!(
            repo.baked_path("AvatarConfig"),
            Some("BakedConfig/ExcelOutputGameCore/AvatarConfig.bytes")
        );
        assert_eq!(
            repo.baked_paths_with_ld("AvatarConfig"),
            vec![
                "BakedConfig/ExcelOutputGameCore/AvatarConfig.bytes",
                "BakedConfig/ExcelOutput/AvatarConfigLD.bytes",
            ]
        );

        // Config decoding (direct & json_to_baked_path) + playable harvesting
        assert_eq!(
            repo.iter_paths_with_prefix("Story/Discussion/Mission/"),
            vec!["BakedConfig/Story/Discussion/Mission/1030101/DS103010102.bytes"]
        );
        let cfg = repo
            .decode_config_by_json("Story/Discussion/Mission/1030101/DS103010102.json")?
            .ok_or("expected decoded B6 config")?;
        assert_eq!(
            cfg.field("TimelineName").and_then(Value::as_str),
            Some("Story/Discussion/Mission/1030101/DS10301010201.playable")
        );
        assert_eq!(
            repo.collect_all_playable_paths(),
            vec!["Story/Discussion/Mission/1030101/DS10301010201.playable".to_owned()]
        );

        // Text-table dynamic discovery
        let tm = build_synthetic_textmap(&tm_rows)?;
        let tm_keys: HashSet<u64> = tm.keys().collect();
        let text_tables = repo.collect_text_table_stems(&tm_keys);
        assert_eq!(
            text_tables,
            vec![
                "AvatarConfig".to_owned(),
                "AvatarConfigLD".to_owned(),
                "TextJoinItem".to_owned(),
            ]
        );

        // LangContext resolution, TextJoin expansion, FixPoint sibling pairing, table claims
        let cfg_extract = ExtractConfig {
            game_version: "4.7".to_owned(),
            design_data_revision: 17_377_843,
            output_dir: out_dir.clone(),
            languages: vec![Language::En],
            categories: None,
            nickname: None,
            gender: GenderMode::Both,
            keep_ruby: false,
            clean: true,
            strict_coverage: true,
            use_asb: false,
            jobs: 2,
        };
        let ctx = LangContext::new(
            &repo,
            Language::En,
            &tm,
            cfg_extract.render_options(Language::En),
        );
        assert_eq!(ctx.text_joins().get(&54).map(Vec::len), Some(1));

        let mut doc_hashes = BTreeSet::new();
        let av_row = &repo.rows("AvatarConfig")[0];
        let fps = ctx.extract_fixpoints(av_row, "ParamList");
        assert_eq!(fps.len(), 1);
        let spec = ParamSpec::Single(&fps);
        let rendered_av =
            ctx.resolve_field_with_params(av_row, "AvatarName", &spec, &mut doc_hashes);
        assert_eq!(
            rendered_av.as_deref(),
            Some("March 7th (+24%, Warp Trotter)")
        );
        assert!(doc_hashes.contains(&text_hash64("AV_1001")));
        assert!(doc_hashes.contains(&text_hash64("TJ_TROTTER")));

        // Recursive {TextID#...} tracking
        let mut nested_hashes = BTreeSet::new();
        let extra = ctx.resolve_key("EXTRA_KEY", &mut nested_hashes);
        assert_eq!(extra.as_deref(), Some("Hello NestedValue!"));
        assert!(nested_hashes.contains(&text_hash64("EXTRA_KEY")));
        assert!(nested_hashes.contains(&text_hash64("NESTED_KEY")));

        // Generic walker with sibling FixPoint[] auto-pairing + Str key matching
        let mut walk_hashes = BTreeSet::new();
        let walked = ctx.extract_all_value_texts(av_row, &mut walk_hashes);
        assert_eq!(
            walked,
            vec![(
                "AvatarName".to_owned(),
                "March 7th (+24%, Warp Trotter)".to_owned()
            )]
        );
        let str_key_obj = Value::Obj(vec![
            ("KeyField".to_owned(), Value::Str("AV_1014".to_owned())),
            ("NonText".to_owned(), Value::Str("not_a_key".to_owned())),
        ]);
        let walked_str = ctx.extract_all_value_texts(&str_key_obj, &mut walk_hashes);
        assert_eq!(
            walked_str,
            vec![("KeyField".to_owned(), "Saber".to_owned())]
        );

        // Table claim tracking
        assert!(!ctx.is_table_claimed("AvatarConfig"));
        ctx.claim_table_with_ld("AvatarConfig");
        assert!(ctx.is_table_claimed("AvatarConfig"));
        assert!(ctx.is_table_claimed("AvatarConfigLD"));
        assert_eq!(
            ctx.unclaimed_text_table_stems(),
            vec!["TextJoinItem".to_owned()]
        );

        // End-to-end extract_all -> 100.00% coverage across structured extractors + residual catch-all
        let report = extract_all(&repo, &cfg_extract)?;
        assert!(report.is_complete());
        assert_eq!(report.languages.len(), 1);
        let en = &report.languages[0];
        assert_eq!(en.total_textmap_keys, 5);
        assert_eq!(en.covered_keys, 5);
        assert_eq!(en.structured_keys, 3);
        assert_eq!(en.residual_keys, 2);
        assert_eq!(en.missing_keys, Vec::<u64>::new());
        assert_eq!(en.category_counts.get("characters"), Some(&2));
        assert_eq!(en.category_counts.get("system_and_ui"), Some(&2));
        assert_eq!(en.document_count, 4);

        let char_1001 = fs::read_to_string(out_dir.join("en").join("characters").join("1001.txt"))?;
        assert!(char_1001.contains("March 7th"));
        assert!(char_1001.contains("Warp Trotter"));

        let char_1014 = fs::read_to_string(out_dir.join("en").join("characters").join("1014.txt"))?;
        assert!(char_1014.contains("Saber"));

        let residual_txt = fs::read_to_string(
            out_dir
                .join("en")
                .join("system_and_ui")
                .join("residual_textmap_00.txt"),
        )?;
        assert!(residual_txt.contains("Hello NestedValue!"));

        let _ = fs::remove_dir_all(&fixture_dir);
        let _ = fs::remove_dir_all(&out_dir);
        Ok(())
    }

    #[test]
    fn normalize_body_and_empty_hollow_document_gate() {
        assert_eq!(normalize_body(""), "");
        assert_eq!(normalize_body("   \n\t\r\n  "), "");
        assert_eq!(
            normalize_body("\n\n  First line  \r\n\r\n\r\n\r\n  Indented\n\n  \nSecond  \n\n\n"),
            "First line\n\n  Indented\n\nSecond\n"
        );

        let empty_body =
            Document::new("stories/branch/1", Category::Stories, "branch", "", "   \n")
                .with_referenced_hash64(BTreeSet::from([12345]));
        assert!(empty_body.is_empty_or_hollow());

        let zero_hash = Document::new(
            "stories/branch/2001003",
            Category::Stories,
            "branch",
            "",
            "Non-empty body without any TextMap hash",
        );
        assert!(zero_hash.is_empty_or_hollow());

        let valid = Document::new(
            "stories/main/1000101",
            Category::Stories,
            "main",
            "  Localized Title  ",
            "Actual prose line.",
        )
        .with_referenced_hash64(BTreeSet::from([999]));
        assert!(!valid.is_empty_or_hollow());
        let meta = valid.to_metadata(Language::En, "4.7", 1, "stories/main/1000101");
        assert_eq!(meta.title, "Localized Title");
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn excel_backed_dynamic_macros_semantic_xml_and_purity_helpers() -> TestResult {
        let fixture_dir = unique_temp_dir("macros")?;
        let text_id = |key: &str| Value::TextId {
            hash32: stable_hash32(key),
            hash64: text_hash64(key),
        };

        let tm_rows = [
            ("TJ_TROTTER", "Warp Trotter", false),
            ("AV_1001", "March 7th", false),
            ("AV_1014", "Saber", false),
            ("AV_1506", "Silver Wolf LV.999", false),
            ("AV_8009", "{NICKNAME}", false),
            ("AV_1511", "Aeon Aha", false),
            ("AV_1304", "Aventurine", false),
            ("UIText_SeriesSkillDescFormat", "• #1: #2", true),
            ("SK_150629_2", "CRIT DMG +#1[i]%", true),
            ("SK_800929_2", "Team CRIT DMG +#1[i]%", true),
            ("SK_151129_2", "Ignores #1[i]% DEF", true),
            (
                "E2_1511",
                "Enhances Elation:\\n#{series_ref_skill_desc:UIText_SeriesSkillDescFormat,151129,2}",
                false,
            ),
            ("RC_1", "<u>Boss</u>", false),
            ("RA_105", "Wild Growth", false),
            ("MIR_9062", "Rotting Fruit of the Alien Tree", false),
            ("MIR_9258", "Golden Coin of Discord", false),
            ("KW_7", "Elation", false),
            (
                "PIX_30101",
                "Deals #{PixAir:DamagePower} DMG and jams for #{PixAir:JamPower}s to #1 enemy.",
                true,
            ),
            (
                "PIX_400502",
                "Enemy blasts for #{PixAir:DamagePower} DMG.",
                false,
            ),
            (
                "UIText_GridFightS2_Season1_WinningStreak",
                "Zero-Sum Game Season Consecutive Victory: #1",
                true,
            ),
            ("GF_ITEM_350601", "Red Gem", false),
            ("ITEM_99999", "Basic Weapon Box", false),
            ("PROP_1014", "DMG Amplification", false),
            ("PROP_1009", "HP Amplification", false),
            ("ACT_71002", "Currency Wars", false),
            ("ATLAS_5", "Terms", false),
            ("FLOAT_ROW_DESC", "Bonus +#1% and #2[i]%", true),
        ];

        let (archive, registry, paths) = build_synthetic_fixture(&fixture_dir, &tm_rows)?;
        let mut repo = GameDataRepo::load(&archive, &registry, &paths, None)?;

        // Populate all macro-backing Excel tables
        repo.insert_table_for_test(
            "AvatarConfig",
            vec![
                Value::Obj(vec![
                    ("AvatarID".to_owned(), Value::UInt(1506)),
                    ("AvatarName".to_owned(), text_id("AV_1506")),
                ]),
                Value::Obj(vec![
                    ("AvatarID".to_owned(), Value::UInt(8009)),
                    ("AvatarName".to_owned(), text_id("AV_8009")),
                ]),
                Value::Obj(vec![
                    ("AvatarID".to_owned(), Value::UInt(8010)),
                    ("AvatarName".to_owned(), text_id("AV_8009")),
                ]),
                Value::Obj(vec![
                    ("AvatarID".to_owned(), Value::UInt(1511)),
                    ("AvatarName".to_owned(), text_id("AV_1511")),
                ]),
                Value::Obj(vec![
                    ("AvatarID".to_owned(), Value::UInt(1304)),
                    ("AvatarName".to_owned(), text_id("AV_1304")),
                ]),
            ],
        );
        repo.insert_table_for_test(
            "MultiplePathAvatarConfig",
            vec![
                Value::Obj(vec![("AvatarID".to_owned(), Value::UInt(8009))]),
                Value::Obj(vec![("AvatarID".to_owned(), Value::UInt(8010))]),
            ],
        );
        repo.insert_table_for_test(
            "AvatarSeriesSkill",
            vec![
                Value::Obj(vec![
                    ("SkillID".to_owned(), Value::UInt(151_129)),
                    ("Level".to_owned(), Value::UInt(2)),
                    ("AvatarID".to_owned(), Value::UInt(1511)),
                    (
                        "RelateAvatarIDList".to_owned(),
                        Value::List(vec![
                            Value::UInt(1506),
                            Value::UInt(8009),
                            Value::UInt(8010),
                            Value::UInt(1511),
                        ]),
                    ),
                ]),
                Value::Obj(vec![
                    ("SkillID".to_owned(), Value::UInt(150_629)),
                    ("Level".to_owned(), Value::UInt(2)),
                    ("AvatarID".to_owned(), Value::UInt(1506)),
                ]),
                Value::Obj(vec![
                    ("SkillID".to_owned(), Value::UInt(800_929)),
                    ("Level".to_owned(), Value::UInt(2)),
                    ("AvatarID".to_owned(), Value::UInt(8009)),
                ]),
                Value::Obj(vec![
                    ("SkillID".to_owned(), Value::UInt(801_029)),
                    ("Level".to_owned(), Value::UInt(2)),
                    ("AvatarID".to_owned(), Value::UInt(8010)),
                ]),
            ],
        );
        repo.insert_table_for_test(
            "AvatarSkillConfig",
            vec![
                Value::Obj(vec![
                    ("SkillID".to_owned(), Value::UInt(150_629)),
                    ("Level".to_owned(), Value::UInt(2)),
                    ("SkillDesc".to_owned(), text_id("SK_150629_2")),
                    (
                        "ParamList".to_owned(),
                        Value::List(vec![Value::FixPoint(f64_to_fixpoint_standard(0.40))]),
                    ),
                ]),
                Value::Obj(vec![
                    ("SkillID".to_owned(), Value::UInt(800_929)),
                    ("Level".to_owned(), Value::UInt(2)),
                    ("SkillDesc".to_owned(), text_id("SK_800929_2")),
                    (
                        "ParamList".to_owned(),
                        Value::List(vec![Value::FixPoint(f64_to_fixpoint_standard(0.30))]),
                    ),
                ]),
                Value::Obj(vec![
                    ("SkillID".to_owned(), Value::UInt(151_129)),
                    ("Level".to_owned(), Value::UInt(2)),
                    ("SkillDesc".to_owned(), text_id("SK_151129_2")),
                    (
                        "ParamList".to_owned(),
                        Value::List(vec![Value::FixPoint(f64_to_fixpoint_standard(0.60))]),
                    ),
                ]),
            ],
        );
        repo.insert_table_for_test(
            "RoguePersonaRoomCompType",
            vec![Value::Obj(vec![
                ("LLICIMBCNPF".to_owned(), Value::UInt(1)),
                ("BAAOGIMCALN".to_owned(), text_id("RC_1")),
            ])],
        );
        repo.insert_table_for_test(
            "RoguePersonaRoomAttribute",
            vec![Value::Obj(vec![
                ("HHPFKDEBMGP".to_owned(), Value::UInt(105)),
                ("MJOOFPBABEA".to_owned(), text_id("RA_105")),
            ])],
        );
        repo.insert_table_for_test(
            "RogueTournMiracleDisplay",
            vec![
                Value::Obj(vec![
                    ("MiracleDisplayID".to_owned(), Value::UInt(5001)),
                    ("MiracleName".to_owned(), text_id("MIR_9062")),
                ]),
                Value::Obj(vec![
                    ("MiracleDisplayID".to_owned(), Value::UInt(5002)),
                    ("MiracleName".to_owned(), text_id("MIR_9258")),
                ]),
            ],
        );
        repo.insert_table_for_test(
            "RogueTournMiracle",
            vec![
                Value::Obj(vec![
                    ("MiracleID".to_owned(), Value::UInt(9062)),
                    ("MiracleDisplayID".to_owned(), Value::UInt(5001)),
                ]),
                Value::Obj(vec![
                    ("MiracleID".to_owned(), Value::UInt(9258)),
                    ("MiracleDisplayID".to_owned(), Value::UInt(5002)),
                ]),
            ],
        );
        repo.insert_table_for_test(
            "ExtraEffectConfig",
            vec![Value::Obj(vec![
                ("ExtraEffectID".to_owned(), Value::UInt(70)),
                ("ExtraEffectName".to_owned(), text_id("KW_7")),
            ])],
        );
        repo.insert_table_for_test(
            "RogueTournKeyword",
            vec![Value::Obj(vec![
                ("KeywordID".to_owned(), Value::UInt(7)),
                ("KeywordExtraEffect".to_owned(), Value::UInt(70)),
            ])],
        );
        repo.insert_table_for_test(
            "PixAirEquipLevelConfig",
            vec![
                Value::Obj(vec![
                    ("EquipID".to_owned(), Value::UInt(301)),
                    ("EquipLevel".to_owned(), Value::UInt(1)),
                    (
                        "DamagePower".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(30.0)),
                    ),
                    (
                        "JamPower".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(0.5)),
                    ),
                    (
                        "SkillList".to_owned(),
                        Value::List(vec![Value::UInt(30_101)]),
                    ),
                ]),
                Value::Obj(vec![
                    ("EquipID".to_owned(), Value::UInt(301)),
                    ("EquipLevel".to_owned(), Value::UInt(2)),
                    (
                        "DamagePower".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(60.0)),
                    ),
                    (
                        "JamPower".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(1.0)),
                    ),
                    (
                        "SkillList".to_owned(),
                        Value::List(vec![Value::UInt(30_101)]),
                    ),
                ]),
                Value::Obj(vec![
                    ("EquipID".to_owned(), Value::UInt(301)),
                    ("EquipLevel".to_owned(), Value::UInt(3)),
                    (
                        "DamagePower".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(120.0)),
                    ),
                    (
                        "JamPower".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(1.5)),
                    ),
                    (
                        "SkillList".to_owned(),
                        Value::List(vec![Value::UInt(30_101)]),
                    ),
                ]),
                Value::Obj(vec![
                    ("EquipID".to_owned(), Value::UInt(4005)),
                    ("EquipLevel".to_owned(), Value::UInt(1)),
                    (
                        "DamagePower".to_owned(),
                        Value::FixPoint(f64_to_fixpoint_standard(45.0)),
                    ),
                    (
                        "SkillList".to_owned(),
                        Value::List(vec![Value::UInt(400_501)]),
                    ),
                ]),
            ],
        );
        repo.insert_table_for_test(
            "PixAirSkillConfig",
            vec![
                Value::Obj(vec![
                    ("ID".to_owned(), Value::UInt(30_101)),
                    ("Desc".to_owned(), text_id("PIX_30101")),
                    (
                        "SkillParams".to_owned(),
                        Value::List(vec![Value::FixPoint(f64_to_fixpoint_standard(2.0))]),
                    ),
                ]),
                Value::Obj(vec![
                    ("ID".to_owned(), Value::UInt(400_502)),
                    ("Desc".to_owned(), text_id("PIX_400502")),
                ]),
            ],
        );
        repo.insert_table_for_test(
            "GridFightItems",
            vec![Value::Obj(vec![
                ("ID".to_owned(), Value::UInt(350_601)),
                ("ItemName".to_owned(), text_id("GF_ITEM_350601")),
            ])],
        );
        repo.insert_table_for_test(
            "ItemConfig",
            vec![Value::Obj(vec![
                ("ID".to_owned(), Value::UInt(99_999)),
                ("ItemName".to_owned(), text_id("ITEM_99999")),
            ])],
        );
        repo.insert_table_for_test(
            "GridFightRoleBasicInfo",
            vec![Value::Obj(vec![
                ("ID".to_owned(), Value::UInt(991_304)),
                ("AvatarID".to_owned(), Value::UInt(1304)),
            ])],
        );
        repo.insert_table_for_test(
            "GridFightRolePropertyConfig",
            vec![Value::Obj(vec![
                ("PropertyType".to_owned(), Value::Int(1014)),
                ("PropertyName".to_owned(), text_id("PROP_1014")),
            ])],
        );
        repo.insert_table_for_test(
            "AvatarPropertyConfig",
            vec![Value::Obj(vec![
                ("PropertyType".to_owned(), Value::Int(1009)),
                ("PropertyName".to_owned(), text_id("PROP_1009")),
            ])],
        );
        repo.insert_table_for_test(
            "ActivityPanel",
            vec![Value::Obj(vec![
                ("PanelID".to_owned(), Value::UInt(71_002)),
                ("TitleName".to_owned(), text_id("ACT_71002")),
            ])],
        );
        repo.insert_table_for_test(
            "AtlasConfig",
            vec![Value::Obj(vec![
                ("ID".to_owned(), Value::UInt(5)),
                ("Name".to_owned(), text_id("ATLAS_5")),
            ])],
        );

        let tm = build_synthetic_textmap(&tm_rows)?;
        let ctx = LangContext::new(
            &repo,
            Language::En,
            &tm,
            hsr_text::RenderOptions::new(Language::En),
        );

        // 1. `#{series_ref_skill_desc:...}` + Trailblazer 8009/8010 deduplication + transitive hash tracking
        let mut h_series = BTreeSet::new();
        let e2 = ctx.resolve_key("E2_1511", &mut h_series);
        assert_eq!(
            e2.as_deref(),
            Some(
                "Enhances Elation:\n• Silver Wolf LV.999: CRIT DMG +40%\n• {NICKNAME}: Team CRIT DMG +30%\n• Aeon Aha: Ignores 60% DEF"
            )
        );
        for key in [
            "E2_1511",
            "UIText_SeriesSkillDescFormat",
            "AV_1506",
            "AV_8009",
            "AV_1511",
            "SK_150629_2",
            "SK_800929_2",
            "SK_151129_2",
        ] {
            assert!(
                h_series.contains(&text_hash64(key)),
                "missing transitive hash for {key}"
            );
        }

        // 2. Rogue macros (`room_comp_type`, `room_attribute`, `miracle:N`, `miracle:excel_1`, `keyword:7`, `gblackboard`)
        let mut h_rogue = BTreeSet::new();
        let rogue_params = [f64_to_fixpoint_standard(9062.0)];
        let rogue_spec = ParamSpec::Single(&rogue_params);
        let rogue_out = ctx.render_raw_with_params(
            "#{room_comp_type:1} / #{room_attribute:105} / #{miracle:excel_1} / #{miracle:9258} / #{keyword:7}",
            &rogue_spec,
            &mut h_rogue,
        );
        assert_eq!(
            rogue_out,
            "Boss / Wild Growth / Rotting Fruit of the Alien Tree / Golden Coin of Discord / Elation"
        );
        for key in ["RC_1", "RA_105", "MIR_9062", "MIR_9258", "KW_7"] {
            assert!(h_rogue.contains(&text_hash64(key)));
        }

        let mut h_gb = BTreeSet::new();
        let gb_params = [f64_to_fixpoint_standard(1.0)];
        assert_eq!(
            ctx.render_raw_with_params(
                "Obtain #{gblackboard:FruitBuffCount}[i] Blessing(s).",
                &ParamSpec::Single(&gb_params),
                &mut h_gb
            ),
            "Obtain 1 Blessing(s)."
        );

        // 3. `#{PixAir:Field}` (auto-detected via Desc hash + multi-level + bare #1 + enemy skill/100 fallback)
        let mut h_pix = BTreeSet::new();
        let pix_rows = repo.rows("PixAirSkillConfig");
        let pix_texts = ctx.extract_all_value_texts_pure(&pix_rows[0], &mut h_pix);
        assert_eq!(
            pix_texts,
            vec!["Deals 30/60/120 DMG and jams for 0.5/1/1.5s to 2 enemy.".to_owned()]
        );
        let pix_enemy = ctx.extract_all_value_texts_pure(&pix_rows[1], &mut h_pix);
        assert_eq!(pix_enemy, vec!["Enemy blasts for 45 DMG.".to_owned()]);

        // 4. `#{gridfight_keep_win:...}` + `<gridfightinfo>` + `<property>`
        let mut h_gridfight = BTreeSet::new();
        assert_eq!(
            ctx.render_raw(
                "#{gridfight_keep_win:1,10,UIText_GridFightS2_Season1_WinningStreak}",
                &mut h_gridfight
            ),
            "Zero-Sum Game Season Consecutive Victory: #1"
        );
        let gf_out = ctx.render_raw_with_f64_params(
            "<gridfightinfo type=item id=350601>, <gridfightinfo type=item id=99999>, <gridfightinfo type=role id=991304><name></gridfightinfo> | #1[i]% <property type=ExtraAllDamageTypeAddedRatio1 display=all>, #2[i]% <property type=ExtraHPAddedRatio1 display=all><property type=ExtraHPAddedRatio1 display=icon>",
            &[0.20, 0.15],
            &mut h_gridfight,
        );
        assert_eq!(
            gf_out,
            "Red Gem, Basic Weapon Box, Aventurine | 20% DMG Amplification, 15% HP Amplification"
        );
        for key in [
            "UIText_GridFightS2_Season1_WinningStreak",
            "GF_ITEM_350601",
            "ITEM_99999",
            "AV_1304",
            "PROP_1014",
            "PROP_1009",
        ] {
            assert!(h_gridfight.contains(&text_hash64(key)));
        }

        // 5. Purity & official lookup helpers + Float[] automatic expansion in `extract_all_value_texts_pure`
        assert_eq!(
            ctx.resolve_key_untracked("AV_1511").as_deref(),
            Some("Aeon Aha")
        );
        let mut h_meta = BTreeSet::new();
        assert_eq!(
            ctx.lookup_activity_title(71_002, &mut h_meta).as_deref(),
            Some("Currency Wars")
        );
        assert_eq!(
            ctx.lookup_atlas_name(5, &mut h_meta).as_deref(),
            Some("Terms")
        );
        assert!(h_meta.contains(&text_hash64("ACT_71002")));
        assert!(h_meta.contains(&text_hash64("ATLAS_5")));

        let float_row = Value::Obj(vec![
            ("Title".to_owned(), text_id("AV_1001")),
            ("Desc".to_owned(), text_id("FLOAT_ROW_DESC")),
            (
                "DescParamList".to_owned(),
                Value::List(vec![Value::Float(50.0), Value::Float(0.25)]),
            ),
        ]);
        let mut h_float = BTreeSet::new();
        assert_eq!(
            ctx.resolve_title_field(&float_row, "Title", &mut h_float),
            "March 7th"
        );
        assert_eq!(
            ctx.resolve_title_field(&float_row, "MissingField", &mut h_float),
            ""
        );
        let pure_lines = ctx.extract_all_value_texts_pure(&float_row, &mut h_float);
        assert_eq!(
            pure_lines,
            vec!["March 7th".to_owned(), "Bonus +50% and 25%".to_owned()]
        );

        let _ = fs::remove_dir_all(&fixture_dir);
        Ok(())
    }
}
