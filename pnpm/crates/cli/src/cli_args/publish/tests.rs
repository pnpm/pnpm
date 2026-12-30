use super::{
    PublishArgs,
    PublishFlags,
    PublishTarget,
    configured_publish_branch,
    packed::with_git_head,
    run_publish_scripts,
};
use crate::{
    boolean_values::resolve_boolean_values,
    cli_args::{
        CliArgs,
        cli_command::CliCommand,
    },
};
use clap::Parser;
use pnpm_config::Config;
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_publish::{
    CommandOutput,
    Host,
    PublishNetwork,
    RunCommand,
};
use pnpm_reporter::SilentReporter;
use pnpm_testing_utils::git_repo::GitRepoFixture;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::ffi::OsString;

/// A `PublishArgs` with every flag at its default; a test overrides only the
/// field it exercises.
pub(super) fn publish_args() -> PublishArgs {
    PublishArgs { package: None, flags: publish_flags() }
}

pub(super) fn publish_args_with(flags: PublishFlags) -> PublishArgs {
    PublishArgs { package: None, flags }
}

pub(super) fn publish_flags() -> PublishFlags {
    PublishFlags {
        dry_run: false,
        ignore_scripts: false,
        force: false,
        batch: false,
        registry: crate::cli_args::publish::PublishRegistryArgs {
            tag: None,
            access: None,
            provenance: false,
            no_provenance: false,
            otp: None,
            publish_wait_timeout: None,
        },
        manifest: crate::cli_args::publish::PublishManifestArgs {
            new_version: None,
            embed_readme: false,
            no_embed_readme: false,
            skip_manifest_obfuscation: false,
            no_skip_manifest_obfuscation: false,
            notes: super::arguments::PublishNotesArgs {
                release_notes: None,
                no_release_notes: false,
                publication_name: None,
            },
        },
        git: crate::cli_args::publish::PublishGitArgs {
            publish_branch: None,
            no_git_checks: false,
        },
        output: crate::cli_args::publish::PublishOutputArgs { json: false, report_summary: false },
    }
}

#[test]
fn should_ignore_scripts_ors_the_flag_with_the_config() {
    let config_off = Config { ignore_scripts: false, ..Default::default() };
    let config_on = Config { ignore_scripts: true, ..Default::default() };
    assert!(!publish_args().should_ignore_scripts(&config_off));
    assert!(
        publish_args_with(PublishFlags { ignore_scripts: true, ..publish_flags() })
            .should_ignore_scripts(&config_off),
    );
    assert!(publish_args().should_ignore_scripts(&config_on));
}

#[test]
fn publish_branch_flag_overrides_the_workspace_setting() {
    let config = Config { publish_branch: Some("production".to_owned()), ..Config::default() };
    assert_eq!(configured_publish_branch(None, &config), Some("production"));
    assert_eq!(configured_publish_branch(Some("release"), &config), Some("release"));
}

#[test]
fn an_empty_publish_branch_leaves_the_built_in_pair() {
    let empty = Config { publish_branch: Some(String::new()), ..Config::default() };
    assert_eq!(configured_publish_branch(None, &empty), None);
    let blank = Config { publish_branch: Some("  ".to_owned()), ..Config::default() };
    assert_eq!(configured_publish_branch(None, &blank), Some("  "));
}

#[test]
fn publish_options_falls_back_to_the_configured_access_and_tag() {
    let config = Config {
        access: Some("restricted".to_owned()),
        tag: Some("next".to_owned()),
        ..Config::default()
    };
    let options = publish_args().publish_options(&config, None, PublishTarget::Registry);
    assert_eq!(options.registry.access.as_deref(), Some("restricted"));
    assert_eq!(options.registry.tag, "next");
}

#[test]
fn publish_flags_outrank_the_configured_access_and_tag() {
    let config = Config {
        access: Some("restricted".to_owned()),
        tag: Some("next".to_owned()),
        ..Config::default()
    };
    let args = publish_args_with(PublishFlags {
        registry: crate::cli_args::publish::PublishRegistryArgs {
            tag: Some("from-flag".to_owned()),
            access: Some("public".to_owned()),
            ..publish_flags().registry
        },
        ..publish_flags()
    });
    let options = args.publish_options(&config, None, PublishTarget::Registry);
    assert_eq!(options.registry.access.as_deref(), Some("public"));
    assert_eq!(options.registry.tag, "from-flag");
}

/// See [`pnpm_publish::resolve_access`] for why an unrecognized value is
/// not dropped.
#[test]
fn an_unrecognized_configured_access_is_kept_verbatim() {
    let config = Config { access: Some("everyone".to_owned()), ..Config::default() };
    assert_eq!(
        publish_args()
            .publish_options(&config, None, PublishTarget::Registry)
            .registry
            .access
            .as_deref(),
        Some("everyone"),
    );
}

#[test]
fn publish_options_defaults_the_tag_to_latest_and_carries_the_otp() {
    let options = publish_args()
        .publish_options(&Config::default(), Some("246810".to_owned()), PublishTarget::Registry);
    assert_eq!(options.registry.tag, "latest");
    assert_eq!(options.registry.otp, Some("246810".to_owned()));
    assert_eq!(options.registry.provenance, None);
    assert_eq!(options.registry.access, None);
    assert!(!options.dry_run);
    assert!(!options.stage);
}

#[test]
fn publish_options_applies_tag_access_provenance_and_dry_run() {
    let args = publish_args_with(PublishFlags {
        dry_run: true,
        registry: crate::cli_args::publish::PublishRegistryArgs {
            tag: Some("next".to_owned()),
            access: Some("restricted".to_owned()),
            provenance: true,
            ..publish_flags().registry
        },
        ..publish_flags()
    });
    let options = args.publish_options(&Config::default(), None, PublishTarget::Registry);
    assert_eq!(options.registry.tag, "next");
    assert_eq!(options.registry.access.as_deref(), Some("restricted"));
    assert_eq!(options.registry.provenance, Some(true));
    assert!(options.dry_run);
    assert_eq!(options.registry.otp, None);
}

#[test]
fn publish_options_layers_the_provenance_flags_over_the_config() {
    let with_flags = |provenance, no_provenance| {
        publish_args_with(PublishFlags {
            registry: crate::cli_args::publish::PublishRegistryArgs {
                provenance,
                no_provenance,
                ..publish_flags().registry
            },
            ..publish_flags()
        })
    };
    let resolve = |args: &PublishArgs, configured| {
        let config = Config { provenance: configured, ..Default::default() };
        args.publish_options(&config, None, PublishTarget::Registry).registry.provenance
    };
    let unset = with_flags(false, false);
    let on = with_flags(true, false);
    let off = with_flags(false, true);
    assert_eq!(resolve(&unset, None), None);
    assert_eq!(resolve(&unset, Some(false)), Some(false));
    assert_eq!(resolve(&unset, Some(true)), Some(true));
    assert_eq!(resolve(&off, None), Some(false));
    assert_eq!(resolve(&off, Some(true)), Some(false));
    assert_eq!(resolve(&on, Some(false)), Some(true));
}

#[test]
fn provenance_false_on_the_command_line_parses_as_no_provenance() {
    let parse = |parts: &[&str]| {
        let argv = parts
            .iter()
            .map(OsString::from)
            .collect();
        match CliArgs::try_parse_from(resolve_boolean_values(argv)).expect("parses").command {
            CliCommand::Publish(publish) => publish.flags.registry,
            other => panic!("expected publish, got {other:?}"),
        }
    };
    for spelling in ["--provenance=false", "--no-provenance"] {
        let flags = parse(&["pnpm", "publish", spelling]);
        assert!(!flags.provenance && flags.no_provenance, "{spelling}");
    }
    let flags = parse(&["pnpm", "publish", "--no-provenance", "--provenance"]);
    assert!(flags.provenance && !flags.no_provenance);
}

#[tokio::test]
async fn pack_for_publish_writes_a_tarball_and_returns_the_manifest() {
    let dir = tempfile::tempdir().expect("a source dir");
    std::fs::write(dir.path().join("package.json"), r#"{"name":"pkg","version":"1.0.0"}"#)
        .expect("write the manifest");
    let dest = tempfile::tempdir().expect("a destination dir");

    let args = publish_args_with(PublishFlags { ignore_scripts: true, ..publish_flags() });
    let result = args
        .pack_for_publish::<SilentReporter>(
            dir.path(),
            &Config::default(),
            dest.path(),
            &[],
            super::scope::PublishScope::Single { summary: None, bumped: None },
        )
        .await
        .expect("packing succeeds");

    assert_eq!(result.published_manifest["name"], "pkg");
    let wrote_tarball = std::fs::read_dir(dest.path())
        .expect("read the destination")
        .flatten()
        .any(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|ext| ext == "tgz")
        });
    assert!(wrote_tarball, "a .tgz should be written to the destination");
}

/// The publish-lifecycle scripts run through `sh -c` in the package
/// directory, so a `prepublishOnly` that writes a file leaves it in `dir`.
#[cfg(unix)]
#[test]
fn run_publish_scripts_runs_the_declared_lifecycle_scripts() {
    let dir = tempfile::tempdir().expect("a package dir");
    let manifest = json!({ "name": "pkg", "version": "1.0.0", "scripts": { "prepublishOnly": "echo ok > ran.txt" } });

    run_publish_scripts::<SilentReporter>(
        dir.path(),
        &Config::default(),
        &manifest,
        &["prepublishOnly"],
    )
    .expect("the script runs");

    let marker =
        std::fs::read_to_string(dir.path().join("ran.txt")).expect("the marker is written");
    assert_eq!(marker.trim(), "ok");
}

#[test]
fn run_publish_scripts_is_a_noop_when_no_script_is_declared() {
    let dir = tempfile::tempdir().expect("a package dir");
    let manifest = json!({ "name": "pkg", "version": "1.0.0" });

    run_publish_scripts::<SilentReporter>(
        dir.path(),
        &Config::default(),
        &manifest,
        &["prepublishOnly", "publish", "postpublish"],
    )
    .expect("a no-op succeeds");

    assert!(!dir.path().join("ran.txt").exists());
}

/// Publishing a directory that has no `package.json` fails with
/// `ERR_PNPM_NO_IMPORTER_MANIFEST_FOUND` before any packing or network work,
/// the only branch of `publish_directory` reachable without a live registry.
#[tokio::test]
async fn publish_directory_errors_when_no_manifest_is_present() {
    let dir = tempfile::tempdir().expect("an empty project dir");
    let config = Config::default();
    let args = publish_args();
    let opts = args.publish_options(&config, None, PublishTarget::Registry);
    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let network = PublishNetwork { client: &client, auth_headers: &auth_headers };

    let err = args
        .publish_directory::<SilentReporter>(
            dir.path(),
            &config,
            &opts,
            &network,
            &[],
            super::scope::PublishScope::Single { summary: None, bumped: None },
        )
        .await
        .expect_err("an empty directory has no package.json")
        .error;

    assert_eq!(
        err.code()
            .map(|code| code.to_string())
            .as_deref(),
        Some("ERR_PNPM_NO_IMPORTER_MANIFEST_FOUND"),
    );
}

/// `--batch` is only meaningful with `--recursive`; passing it to a single
/// publish is rejected before any git check or network work.
#[tokio::test]
async fn run_rejects_batch_without_recursive() {
    let args = publish_args_with(PublishFlags { batch: true, ..publish_flags() });
    let err = args
        .run::<SilentReporter>(std::path::Path::new("."), &Config::default(), false, Vec::new())
        .await
        .expect_err("--batch requires --recursive");
    assert_eq!(
        err.code()
            .map(|code| code.to_string())
            .as_deref(),
        Some("ERR_PNPM_BATCH_PUBLISH_REQUIRES_RECURSIVE"),
    );
}

#[test]
fn with_git_head_sets_missing_or_empty_and_keeps_existing() {
    struct NoGit;
    impl RunCommand for NoGit {
        fn run(_: &str, _: &[&str], _: Option<&std::path::Path>) -> std::io::Result<CommandOutput> {
            unreachable!("existing gitHead should not spawn git")
        }
    }
    let root = tempfile::tempdir().expect("temp dir");
    let repo = GitRepoFixture::init(root.path(), "pkg");
    repo.write_file("package.json", "{}");
    let head = repo.commit("init");
    let work_tree = root.path().join("pkg-src");
    for input in [
        json!({ "name": "pkg", "version": "1.0.0" }),
        json!({ "name": "pkg", "version": "1.0.0", "gitHead": "" }),
    ] {
        assert_eq!(with_git_head::<Host>(input, &work_tree)["gitHead"], head);
    }
    let existing = json!({ "name": "pkg", "version": "1.0.0", "gitHead": "existing-sha" });
    assert_eq!(with_git_head::<NoGit>(existing, &work_tree)["gitHead"], "existing-sha");
}
