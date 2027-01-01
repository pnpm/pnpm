use super::{
    INSTALL_LOCK_NAMESPACE,
    acquire_install_lock,
    filter_selector_args,
    install_config_args,
};
use pnpm_config::Config;
use std::{
    fs,
    path::PathBuf,
};

fn selectors(selectors: &[&str]) -> Vec<String> {
    selectors
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn filter_selector_args_forward_the_selection_with_dependencies() {
    assert!(filter_selector_args(&[], &[], &[]).is_empty());
    assert_eq!(
        filter_selector_args(&selectors(&["foo", "bar"]), &[], &[]),
        ["--filter=foo...", "--filter=bar..."],
    );
    assert_eq!(filter_selector_args(&[], &selectors(&["foo"]), &[]), ["--filter-prod=foo..."]);
    assert_eq!(
        filter_selector_args(&selectors(&["./packages/app"]), &selectors(&["."]), &[]),
        ["--filter={./packages/app}...", "--filter-prod={.}..."],
    );
}

#[test]
fn filter_selector_args_keep_exclusions_and_dependency_selectors() {
    assert_eq!(
        filter_selector_args(&selectors(&["foo...", "...bar", "baz^...", "!qux"]), &[], &[]),
        ["--filter=foo...", "--filter=...bar...", "--filter=baz^...", "--filter=!qux"],
    );
}

#[test]
fn filter_selector_args_preserve_interleaved_and_positive_first_order() {
    use pnpm_config::FilterSource::{
        Filter,
        FilterProd,
    };
    assert_eq!(
        filter_selector_args(&selectors(&["!lib-a"]), &selectors(&["app..."]), &[]),
        ["--filter-prod=app...", "--filter=!lib-a"],
    );
    assert_eq!(
        filter_selector_args(
            &selectors(&["!./packages/**"]),
            &selectors(&["app"]),
            &[Filter, FilterProd],
        ),
        ["--filter=!./packages/**", "--filter-prod=app..."],
    );
}

#[test]
fn install_config_args_forward_the_selection_patterns_the_command_line_set() {
    let mut config = Config {
        test_pattern: vec!["test/**".to_string(), "**/*.spec.ts".to_string()],
        changed_files_ignore_pattern: vec!["**/*.md".to_string()],
        ..Default::default()
    };
    assert_eq!(install_config_args(&config).count(), 0);

    config.cli_settings.insert("testPattern".to_string());
    config.cli_settings.insert("changedFilesIgnorePattern".to_string());
    assert_eq!(
        install_config_args(&config).collect::<Vec<_>>(),
        [
            "--test-pattern=test/**",
            "--test-pattern=**/*.spec.ts",
            "--changed-files-ignore-pattern=**/*.md",
        ],
    );
}

#[test]
fn install_config_args_resolves_relative_npmrc_auth_file_against_current_dir() {
    let config =
        Config { npmrc_auth_file: Some(PathBuf::from("custom-user.npmrc")), ..Default::default() };
    let expected = std::env::current_dir().expect("read current dir").join("custom-user.npmrc");
    assert_eq!(
        install_config_args(&config).collect::<Vec<_>>(),
        [format!("--npmrc-auth-file={}", expected.display())],
    );

    let abs_path = std::env::current_dir().expect("read current dir").join("abs-user.npmrc");
    let abs_config = Config { npmrc_auth_file: Some(abs_path.clone()), ..Default::default() };
    assert_eq!(
        install_config_args(&abs_config).collect::<Vec<_>>(),
        [format!("--npmrc-auth-file={}", abs_path.display())],
    );
}

#[test]
fn the_prompt_does_not_show_a_recorded_selection() {
    let recorded = super::install_args::GateInstall {
        args: vec!["--no-optional".to_string(), "--filter=.>$(touch pwned)".to_string()],
        repeats_recorded_selection: true,
    };
    let described = recorded.describe();
    assert!(!described.contains("pwned"), "{described}");
    assert!(described.contains("--no-optional"), "{described}");

    let own = super::install_args::GateInstall {
        args: vec!["--filter=app...".to_string()],
        repeats_recorded_selection: false,
    };
    assert_eq!(own.describe(), r#""pnpm install --filter=app...""#);
}

/// The process that left the directory behind may have installed the
/// dependencies since they were checked.
#[test]
fn an_install_lock_recovered_from_a_failed_release_counts_as_waited_for() {
    let root = tempfile::tempdir().unwrap();
    let resolved = pnpm_fs::realpath_missing(root.path()).unwrap();
    let leftover =
        pnpm_fs::secure_user_lock_file_path(INSTALL_LOCK_NAMESPACE, &resolved, "lock").unwrap();
    fs::create_dir_all(&leftover).unwrap();

    let (lock, waited) = acquire_install_lock(root.path()).unwrap();

    assert!(lock.is_some());
    assert!(waited);
}
