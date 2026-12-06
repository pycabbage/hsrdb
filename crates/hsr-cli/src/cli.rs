//! Command-line argument definitions (`clap` derive) and input list parsers for `hsrdb`.

use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::path::PathBuf;

use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};
use hsr_dispatch::DEFAULT_REGION;
use hsr_extractor::Category;
use hsr_text::{GenderMode, Language};

use crate::error::CliError;

/// Default game data directory (`01-overview-and-architecture.md` §5.2).
pub const DEFAULT_GAME_DIR: &str = "vendor/StarRail_4.7";
/// Default text output root directory (`01` §5.2).
pub const DEFAULT_OUTPUT_DIR: &str = "output";
/// Default intermediate cache directory (`01` §5.2).
pub const DEFAULT_CACHE_DIR: &str = "output/cache";
/// Default extraction language list (`01` §5.2).
pub const DEFAULT_LANG_LIST: &str = "en,jp,cn";
/// Default category filter (`01` §5.2).
pub const DEFAULT_CATEGORIES: &str = "all";

/// Honkai: Star Rail self-contained full-text database extractor (`hsrdb`).
#[derive(Debug, Parser)]
#[command(
    name = "hsrdb",
    version,
    about = "Self-contained Honkai: Star Rail full-text extractor",
    long_about = "Extracts 100.00% of user-facing Honkai: Star Rail text into structured .txt and .txt.metadata.json pairs with runtime IL2CPP schema derivation and optional local .playable timeline parsing."
)]
pub struct Cli {
    /// Increase diagnostic logging verbosity (`-v` for debug, `-vv` for trace).
    #[arg(short, long, action = ArgAction::Count, global = true)]
    pub verbose: u8,

    /// Subcommand to execute.
    #[command(subcommand)]
    pub command: Command,
}

/// Top-level `hsrdb` subcommands (`01` §5.1).
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Sync `DesignData`, derive schemas (cached), and extract all text with coverage verification.
    Extract(ExtractArgs),
    /// Resolve Dispatch/Gateway and sync CDN `DesignData` into `--cache-dir` only.
    Fetch(FetchArgs),
    /// Inspect local `BinaryVersion` / `ClientConfig` and cache status under `--cache-dir`.
    Info(InfoArgs),
}

/// Gender branch rendering mode (`--gender`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum GenderArg {
    /// Emit `A` if identical, otherwise `female/male` (default).
    #[default]
    Both,
    /// Emit only the `{F#...}` female branch.
    Female,
    /// Emit only the `{M#...}` male branch.
    Male,
}

impl From<GenderArg> for GenderMode {
    fn from(arg: GenderArg) -> Self {
        match arg {
            GenderArg::Both => Self::Both,
            GenderArg::Female => Self::Female,
            GenderArg::Male => Self::Male,
        }
    }
}

/// Arguments for `hsrdb extract`.
#[derive(Debug, Clone, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct ExtractArgs {
    /// Local game data directory (read-only; e.g. `vendor/StarRail_4.7`).
    #[arg(long, value_name = "PATH", default_value = DEFAULT_GAME_DIR)]
    pub game_dir: PathBuf,

    /// Output root directory (`<output-dir>/<lang>/...`).
    #[arg(long, value_name = "PATH", default_value = DEFAULT_OUTPUT_DIR)]
    pub output_dir: PathBuf,

    /// Cache directory for `DesignData`, derived HSRS/HSRP schemas, and ASB playable index.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CACHE_DIR)]
    pub cache_dir: PathBuf,

    /// Comma-separated language codes or `all` (13 languages: cn,cht,en,kr,jp,fr,de,es,pt,ru,th,vi,id).
    #[arg(long, value_name = "LIST", default_value = DEFAULT_LANG_LIST)]
    pub lang: String,

    /// Skip all network requests and use existing `DesignData` cached under `--cache-dir`.
    #[arg(long, default_value_t = false)]
    pub offline: bool,

    /// Ignore existing schema/path/ASB caches and regenerate them from `--game-dir`.
    #[arg(long, default_value_t = false)]
    pub rebuild_cache: bool,

    /// Do not read or write `--cache-dir`; use a temporary OS directory cleaned up on exit.
    #[arg(long, default_value_t = false)]
    pub no_cache: bool,

    /// Skip `hsr-asb` local `.playable` timeline extraction and use DesignData-only fallback.
    #[arg(long, default_value_t = false)]
    pub no_asb: bool,

    /// Preferred gateway region (e.g. `prod_official_asia`; fails over automatically).
    #[arg(long, value_name = "NAME", default_value = DEFAULT_REGION)]
    pub region: String,

    /// Optional replacement text for `{NICKNAME}` (omitted preserves `{NICKNAME}` verbatim).
    #[arg(long, value_name = "TEXT")]
    pub nickname: Option<String>,

    /// `{F#...}{M#...}` gender branch expansion mode.
    #[arg(long, value_enum, value_name = "MODE", default_value_t = GenderArg::Both)]
    pub gender: GenderArg,

    /// Preserve `{RUBY_B#top}base{RUBY_E#}` ruby readings instead of stripping them.
    #[arg(long, default_value_t = false)]
    pub keep_ruby: bool,

    /// Comma-separated subset of the 16 categories, or `all`.
    #[arg(long, value_name = "LIST", default_value = DEFAULT_CATEGORIES)]
    pub categories: String,

    /// Remove `<output-dir>/<lang>/` before writing (preserves `--cache-dir`).
    #[arg(long, default_value_t = false)]
    pub clean: bool,

    /// Enforce 100.00% `TextMap` coverage on full extractions (exit code 4 on missing keys).
    #[arg(
        long,
        default_value_t = true,
        default_missing_value = "true",
        num_args = 0..=1,
        action = ArgAction::Set,
        overrides_with = "no_strict_coverage",
    )]
    pub strict_coverage: bool,

    /// Disable strict 100.00% `TextMap` coverage failure.
    #[arg(
        long = "no-strict-coverage",
        action = ArgAction::SetTrue,
        overrides_with = "strict_coverage",
    )]
    pub no_strict_coverage: bool,

    /// Worker thread count for parallel downloads, schema derivation, and extraction.
    #[arg(long, value_name = "N")]
    pub jobs: Option<NonZeroUsize>,
}

impl ExtractArgs {
    /// Returns the effective strict-coverage setting combining `--strict-coverage` and
    /// `--no-strict-coverage`.
    #[must_use]
    pub const fn is_strict_coverage(&self) -> bool {
        self.strict_coverage && !self.no_strict_coverage
    }

    /// Resolves the effective worker thread count (`--jobs` or CPU parallelism).
    #[must_use]
    pub fn resolved_jobs(&self) -> usize {
        self.jobs.map_or_else(default_jobs, NonZeroUsize::get)
    }
}

/// Arguments for `hsrdb fetch`.
#[derive(Debug, Clone, Args)]
pub struct FetchArgs {
    /// Local game data directory (read-only; e.g. `vendor/StarRail_4.7`).
    #[arg(long, value_name = "PATH", default_value = DEFAULT_GAME_DIR)]
    pub game_dir: PathBuf,

    /// Cache directory where `DesignData` bundles are stored (`<cache-dir>/designdata/<rev>/Windows/`).
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CACHE_DIR)]
    pub cache_dir: PathBuf,

    /// Comma-separated language codes or `all` (13 languages).
    #[arg(long, value_name = "LIST", default_value = DEFAULT_LANG_LIST)]
    pub lang: String,

    /// Preferred gateway region (e.g. `prod_official_asia`).
    #[arg(long, value_name = "NAME", default_value = DEFAULT_REGION)]
    pub region: String,

    /// Worker thread count for parallel CDN downloads.
    #[arg(long, value_name = "N")]
    pub jobs: Option<NonZeroUsize>,
}

impl FetchArgs {
    /// Resolves the effective worker thread count (`--jobs` or CPU parallelism).
    #[must_use]
    pub fn resolved_jobs(&self) -> usize {
        self.jobs.map_or_else(default_jobs, NonZeroUsize::get)
    }
}

/// Arguments for `hsrdb info`.
#[derive(Debug, Clone, Args)]
pub struct InfoArgs {
    /// Local game data directory (read-only; e.g. `vendor/StarRail_4.7`).
    #[arg(long, value_name = "PATH", default_value = DEFAULT_GAME_DIR)]
    pub game_dir: PathBuf,

    /// Cache directory to inspect for cached `DesignData`, schema, and ASB entries.
    #[arg(long, value_name = "PATH", default_value = DEFAULT_CACHE_DIR)]
    pub cache_dir: PathBuf,

    /// Emit structured JSON instead of human-readable text.
    #[arg(long, default_value_t = false)]
    pub json: bool,
}

/// Returns the default parallelism count (`std::thread::available_parallelism()`, falling back to `4`).
#[must_use]
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from)
}

/// Parses a `--lang` list (`"all"` or comma-separated subset of the 13 supported language codes),
/// preserving requested order and deduplicating repeated entries.
pub fn parse_languages(spec: &str) -> Result<Vec<Language>, CliError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(CliError::general(
            "empty --lang list; expected 'all' or comma-separated language codes (e.g. en,jp,cn)",
        ));
    }

    let mut out = Vec::new();
    for raw_item in trimmed.split(',') {
        let item = raw_item.trim();
        if item.is_empty() {
            return Err(CliError::general(format!(
                "invalid empty entry in --lang '{spec}'"
            )));
        }
        if item.eq_ignore_ascii_case("all") {
            return Ok(Language::ALL.to_vec());
        }
        let lang = Language::from_code(item).map_err(|_| {
            let valid: Vec<&str> = Language::ALL.iter().map(|l| l.as_code()).collect();
            CliError::general(format!(
                "unknown language code '{item}' (expected 'all' or one of: {})",
                valid.join(", ")
            ))
        })?;
        if !out.contains(&lang) {
            out.push(lang);
        }
    }

    if out.is_empty() {
        return Err(CliError::general("no languages selected via --lang"));
    }
    Ok(out)
}

/// Parses a `--categories` list (`"all"` -> `None`, or a comma-separated subset of the 16
/// extraction category directory names -> `Some(BTreeSet<Category>)`).
pub fn parse_categories(spec: &str) -> Result<Option<BTreeSet<Category>>, CliError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(CliError::general(
            "empty --categories list; expected 'all' or comma-separated category names",
        ));
    }
    if trimmed.eq_ignore_ascii_case("all") {
        return Ok(None);
    }

    let mut selected = BTreeSet::new();
    for raw_item in trimmed.split(',') {
        let item = raw_item.trim();
        if item.is_empty() {
            return Err(CliError::general(format!(
                "invalid empty entry in --categories '{spec}'"
            )));
        }
        if item.eq_ignore_ascii_case("all") {
            return Ok(None);
        }
        let cat = Category::from_name(item).map_err(|_| {
            let valid: Vec<&str> = Category::ALL.iter().map(|c| c.dir_name()).collect();
            CliError::general(format!(
                "unknown category '{item}' (expected 'all' or one of: {})",
                valid.join(", ")
            ))
        })?;
        selected.insert(cat);
    }

    if selected.is_empty() {
        return Ok(None);
    }
    Ok(Some(selected))
}
