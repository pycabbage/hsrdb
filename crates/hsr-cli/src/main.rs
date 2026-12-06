//! CLI entry point for `hsrdb` — Honkai: Star Rail full-text extractor.
//!
//! 100% Pure Safe Rust (`#![forbid(unsafe_code)]`), OS-independent across Windows, Linux, and
//! macOS, with zero `unwrap`/`expect` calls and deterministic exit codes (`0/1/2/3/4`).

#![forbid(unsafe_code)]

mod cli;
mod error;
mod pipeline;

use std::process::ExitCode;

use clap::Parser;
use clap::error::ErrorKind;
use tracing::error;
use tracing_subscriber::EnvFilter;

use crate::cli::{Cli, Command};
use crate::error::{CliError, ExitCodeKind};

fn init_tracing(verbosity: u8) {
    let default_directive = match verbosity {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_directive));

    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(verbosity > 0)
        .compact()
        .try_init();
}

fn dispatch(cli: &Cli) -> Result<(), CliError> {
    match &cli.command {
        Command::Extract(args) => pipeline::run_extract(args),
        Command::Fetch(args) => pipeline::run_fetch(args),
        Command::Info(args) => pipeline::run_info(args),
    }
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(parsed) => parsed,
        Err(err) => {
            let is_help_or_version = matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            );
            let _ = err.print();
            return if is_help_or_version {
                ExitCodeKind::Success.to_exit_code()
            } else {
                // Map CLI usage/argument errors to exit code 1 (01 §5.3), distinct from
                // exit code 2 (Dispatch/CDN/MD5 errors).
                ExitCodeKind::General.to_exit_code()
            };
        }
    };

    init_tracing(cli.verbose);

    match dispatch(&cli) {
        Ok(()) => ExitCodeKind::Success.to_exit_code(),
        Err(err) => {
            error!(exit_code = err.exit_code.code(), "{err}");
            err.exit_code.to_exit_code()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::Parser;
    use hsr_asb::AsbError;
    use hsr_designdata::DecodeError;
    use hsr_dispatch::{BinaryVersion, DispatchError};
    use hsr_extractor::{Category, ExtractError};
    use hsr_il2cpp::Il2CppError;
    use hsr_schema::SchemaError;
    use hsr_text::{GenderMode, Language};

    use crate::cli::{
        Cli, Command, DEFAULT_CACHE_DIR, DEFAULT_GAME_DIR, DEFAULT_OUTPUT_DIR, GenderArg,
        parse_categories, parse_languages,
    };
    use crate::error::{CliError, ExitCodeKind, classify_extract_error};
    use crate::pipeline::{format_game_version, language_codes};

    #[test]
    fn extract_defaults_match_design_spec() {
        let parsed = Cli::try_parse_from(["hsrdb", "extract"]);
        assert!(parsed.is_ok(), "parse failed: {parsed:?}");
        let Ok(cli) = parsed else {
            return;
        };
        assert_eq!(cli.verbose, 0);

        let Command::Extract(args) = cli.command else {
            panic!("expected Extract subcommand");
        };

        assert_eq!(args.game_dir, PathBuf::from(DEFAULT_GAME_DIR));
        assert_eq!(args.output_dir, PathBuf::from(DEFAULT_OUTPUT_DIR));
        assert_eq!(args.cache_dir, PathBuf::from(DEFAULT_CACHE_DIR));
        assert_eq!(args.cache_dir, PathBuf::from("output/cache"));
        assert_eq!(args.lang, "en,jp,cn");
        assert!(!args.offline);
        assert!(!args.rebuild_cache);
        assert!(!args.no_cache);
        assert!(!args.no_asb);
        assert_eq!(args.region, "prod_official_asia");
        assert_eq!(args.nickname, None);
        assert_eq!(args.gender, GenderArg::Both);
        assert_eq!(GenderMode::from(args.gender), GenderMode::Both);
        assert!(!args.keep_ruby);
        assert_eq!(args.categories, "all");
        assert!(!args.clean);
        assert!(args.is_strict_coverage());
        assert_eq!(args.jobs, None);
        assert!(args.resolved_jobs() >= 1);
    }

    #[test]
    fn extract_all_explicit_flags_parse() {
        let parsed = Cli::try_parse_from([
            "hsrdb",
            "-vv",
            "extract",
            "--game-dir",
            "custom/game",
            "--output-dir",
            "custom/out",
            "--cache-dir",
            "custom/cache",
            "--lang",
            "all",
            "--offline",
            "--rebuild-cache",
            "--no-cache",
            "--no-asb",
            "--region",
            "prod_official_usa",
            "--nickname",
            "Stelle",
            "--gender",
            "female",
            "--keep-ruby",
            "--categories",
            "stories,characters",
            "--clean",
            "--no-strict-coverage",
            "--jobs",
            "4",
        ]);
        assert!(parsed.is_ok(), "parse failed: {parsed:?}");
        let Ok(cli) = parsed else {
            return;
        };
        assert_eq!(cli.verbose, 2);
        let Command::Extract(args) = cli.command else {
            panic!("expected Extract subcommand");
        };
        assert_eq!(args.game_dir, PathBuf::from("custom/game"));
        assert_eq!(args.output_dir, PathBuf::from("custom/out"));
        assert_eq!(args.cache_dir, PathBuf::from("custom/cache"));
        assert_eq!(args.lang, "all");
        assert!(args.offline);
        assert!(args.rebuild_cache);
        assert!(args.no_cache);
        assert!(args.no_asb);
        assert_eq!(args.region, "prod_official_usa");
        assert_eq!(args.nickname.as_deref(), Some("Stelle"));
        assert_eq!(args.gender, GenderArg::Female);
        assert_eq!(GenderMode::from(args.gender), GenderMode::Female);
        assert!(args.keep_ruby);
        assert_eq!(args.categories, "stories,characters");
        assert!(args.clean);
        assert!(!args.is_strict_coverage());
        assert_eq!(args.jobs.map(std::num::NonZeroUsize::get), Some(4));
    }

    #[test]
    fn extract_strict_coverage_and_jobs_validation() {
        // Bare `--strict-coverage` flag (as in 04 §9.3)
        let bare = Cli::try_parse_from([
            "hsrdb",
            "extract",
            "--lang",
            "en,jp,cn",
            "--strict-coverage",
        ]);
        assert!(bare.is_ok(), "bare --strict-coverage failed: {bare:?}");
        if let Ok(Cli {
            command: Command::Extract(a),
            ..
        }) = bare
        {
            assert!(a.is_strict_coverage());
        }

        // `--strict-coverage=false`
        let eq_false = Cli::try_parse_from(["hsrdb", "extract", "--strict-coverage=false"]);
        assert!(
            eq_false.is_ok(),
            "--strict-coverage=false failed: {eq_false:?}"
        );
        if let Ok(Cli {
            command: Command::Extract(a),
            ..
        }) = eq_false
        {
            assert!(!a.is_strict_coverage());
        }

        // `--no-strict-coverage` followed by `--strict-coverage` overrides back to true
        let override_back = Cli::try_parse_from([
            "hsrdb",
            "extract",
            "--no-strict-coverage",
            "--strict-coverage",
        ]);
        assert!(
            override_back.is_ok(),
            "override back failed: {override_back:?}"
        );
        if let Ok(Cli {
            command: Command::Extract(a),
            ..
        }) = override_back
        {
            assert!(a.is_strict_coverage());
        }

        // `--jobs 0` is rejected
        let zero_jobs = Cli::try_parse_from(["hsrdb", "extract", "--jobs", "0"]);
        assert!(zero_jobs.is_err(), "--jobs 0 must be rejected");
    }

    #[test]
    fn fetch_and_info_subcommands_parse_correctly() {
        let fetch = Cli::try_parse_from([
            "hsrdb",
            "fetch",
            "--lang",
            "en,jp",
            "--cache-dir",
            "tmp/cache",
            "--jobs",
            "6",
            "-v",
        ]);
        assert!(fetch.is_ok(), "fetch parse failed: {fetch:?}");
        if let Ok(cli) = fetch {
            assert_eq!(cli.verbose, 1);
            let Command::Fetch(args) = cli.command else {
                panic!("expected Fetch subcommand");
            };
            assert_eq!(args.game_dir, PathBuf::from(DEFAULT_GAME_DIR));
            assert_eq!(args.cache_dir, PathBuf::from("tmp/cache"));
            assert_eq!(args.lang, "en,jp");
            assert_eq!(args.region, "prod_official_asia");
            assert_eq!(args.jobs.map(std::num::NonZeroUsize::get), Some(6));
        }

        let info = Cli::try_parse_from(["hsrdb", "info", "--json"]);
        assert!(info.is_ok(), "info parse failed: {info:?}");
        if let Ok(cli) = info {
            let Command::Info(args) = cli.command else {
                panic!("expected Info subcommand");
            };
            assert_eq!(args.game_dir, PathBuf::from(DEFAULT_GAME_DIR));
            assert_eq!(args.cache_dir, PathBuf::from(DEFAULT_CACHE_DIR));
            assert!(args.json);
        }

        let info_default = Cli::try_parse_from(["hsrdb", "info"]);
        assert!(info_default.is_ok());
        if let Ok(Cli {
            command: Command::Info(args),
            ..
        }) = info_default
        {
            assert!(!args.json);
        }
    }

    #[test]
    fn parse_languages_handles_defaults_all_dedup_and_errors() {
        let default_langs = parse_languages("en,jp,cn");
        assert!(default_langs.is_ok());
        if let Ok(langs) = default_langs {
            assert_eq!(langs, vec![Language::En, Language::Jp, Language::Cn]);
        }

        let all_langs = parse_languages("all");
        assert!(all_langs.is_ok());
        if let Ok(langs) = all_langs {
            assert_eq!(langs.len(), 13);
            assert_eq!(
                language_codes(&langs),
                vec![
                    "cn", "cht", "en", "kr", "jp", "fr", "de", "es", "pt", "ru", "th", "vi", "id"
                ]
            );
        }

        // Case-insensitive + deduplication preserving first occurrence
        let dedup = parse_languages("EN, jp, en, CN");
        assert!(dedup.is_ok());
        if let Ok(langs) = dedup {
            assert_eq!(langs, vec![Language::En, Language::Jp, Language::Cn]);
        }

        // Invalid & empty inputs return exit code 1
        for bad in ["", "   ", "xx", "en,,jp", "en,unknown"] {
            let res = parse_languages(bad);
            assert!(res.is_err(), "expected error for --lang {bad:?}");
            if let Err(err) = res {
                assert_eq!(err.exit_code, ExitCodeKind::General);
            }
        }
    }

    #[test]
    fn parse_categories_handles_all_subset_and_errors() {
        assert_eq!(parse_categories("all").ok(), Some(None));
        assert_eq!(parse_categories("ALL").ok(), Some(None));

        let subset = parse_categories("stories, light_cones, characters");
        assert!(subset.is_ok());
        if let Ok(Some(set)) = subset {
            assert_eq!(set.len(), 3);
            assert!(set.contains(&Category::Stories));
            assert!(set.contains(&Category::LightCones));
            assert!(set.contains(&Category::Characters));
        }

        let bad = parse_categories("stories,not_a_category");
        assert!(bad.is_err());
        if let Err(err) = bad {
            assert_eq!(err.exit_code, ExitCodeKind::General);
        }
    }

    #[test]
    fn exit_code_classification_matches_contract() {
        assert_eq!(ExitCodeKind::Success.code(), 0);
        assert_eq!(ExitCodeKind::General.code(), 1);
        assert_eq!(ExitCodeKind::Dispatch.code(), 2);
        assert_eq!(ExitCodeKind::SchemaOrDecode.code(), 3);
        assert_eq!(ExitCodeKind::IncompleteCoverage.code(), 4);

        let general = CliError::general("bad arg");
        assert_eq!(general.exit_code, ExitCodeKind::General);

        let dispatch = CliError::from_dispatch(
            DispatchError::Md5Mismatch {
                path: "test.bytes".to_owned(),
                actual: "aaa".to_owned(),
                expected: "bbb".to_owned(),
            },
            "md5 failed",
        );
        assert_eq!(dispatch.exit_code, ExitCodeKind::Dispatch);

        let il2cpp = CliError::from_il2cpp(
            Il2CppError::MissingFile(PathBuf::from("GameAssembly.dll")),
            "il2cpp",
        );
        assert_eq!(il2cpp.exit_code, ExitCodeKind::SchemaOrDecode);

        let schema = CliError::from_schema(SchemaError::InvalidCache("corrupt".to_owned()), "sch");
        assert_eq!(schema.exit_code, ExitCodeKind::SchemaOrDecode);

        let decode = CliError::from_decode(DecodeError::InvalidSrmi("bad".to_owned()), "dec");
        assert_eq!(decode.exit_code, ExitCodeKind::SchemaOrDecode);

        let asb = CliError::from_asb(
            AsbError::InvalidBundle {
                detail: "bad".to_owned(),
            },
            "asb",
        );
        assert_eq!(asb.exit_code, ExitCodeKind::SchemaOrDecode);

        let cov_err = ExtractError::IncompleteCoverage {
            language: Language::En,
            total_textmap_keys: 100,
            covered_keys: 99,
            missing_count: 1,
            sample_missing: vec![42],
        };
        assert_eq!(
            classify_extract_error(&cov_err),
            ExitCodeKind::IncompleteCoverage
        );
        assert_eq!(
            CliError::from_extract(cov_err, "cov").exit_code,
            ExitCodeKind::IncompleteCoverage
        );

        assert_eq!(
            classify_extract_error(&ExtractError::Decode(DecodeError::InvalidSrmi(
                "x".to_owned()
            ))),
            ExitCodeKind::SchemaOrDecode
        );
        assert_eq!(
            classify_extract_error(&ExtractError::InvalidPath("../x".to_owned())),
            ExitCodeKind::General
        );
    }

    #[test]
    fn format_game_version_omits_zero_patch() {
        let mut bv = BinaryVersion {
            branch: "V4.7Live".to_owned(),
            revision: 17_006_872,
            major_version: 4,
            minor_version: 7,
            patch_version: 0,
            asset_version: [0; 15],
            time: String::new(),
            pak_type: "PROD".to_owned(),
            pak_type_detail: String::new(),
            start_asset: String::new(),
            start_design: String::new(),
            dispatch_seed: String::new(),
            build_id: String::new(),
            asset_res_md5: String::new(),
            game_core_version: 0,
            is_enable_exclude_asset: true,
            sdk_ps_client_id: String::new(),
        };
        assert_eq!(format_game_version(&bv), "4.7");
        bv.patch_version = 2;
        assert_eq!(format_game_version(&bv), "4.7.2");
    }

    #[test]
    fn gender_arg_converts_all_modes() {
        assert_eq!(GenderMode::from(GenderArg::Both), GenderMode::Both);
        assert_eq!(GenderMode::from(GenderArg::Female), GenderMode::Female);
        assert_eq!(GenderMode::from(GenderArg::Male), GenderMode::Male);
    }

    #[test]
    fn info_on_missing_game_dir_returns_general_exit_code() {
        let missing =
            std::env::temp_dir().join(format!("hsr_cli_missing_game_dir_{}", std::process::id()));
        let args = crate::cli::InfoArgs {
            game_dir: missing,
            cache_dir: PathBuf::from(DEFAULT_CACHE_DIR),
            json: true,
        };
        let res = crate::pipeline::run_info(&args);
        assert!(res.is_err());
        if let Err(err) = res {
            assert_eq!(err.exit_code, ExitCodeKind::General);
        }
    }

    #[test]
    fn info_runs_cleanly_on_local_star_rail_4_7_if_present() {
        let game_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("vendor")
            .join("StarRail_4.7");
        if !game_dir.is_dir() {
            return;
        }
        let cache_dir =
            std::env::temp_dir().join(format!("hsr_cli_empty_info_cache_{}", std::process::id()));
        let args_json = crate::cli::InfoArgs {
            game_dir: game_dir.clone(),
            cache_dir: cache_dir.clone(),
            json: true,
        };
        assert!(crate::pipeline::run_info(&args_json).is_ok());

        let args_human = crate::cli::InfoArgs {
            game_dir,
            cache_dir,
            json: false,
        };
        assert!(crate::pipeline::run_info(&args_human).is_ok());
    }
}
