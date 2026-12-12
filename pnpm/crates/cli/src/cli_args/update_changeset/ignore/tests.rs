use super::{
    IgnoredProjects,
    read_config_ignore_patterns,
};

#[test]
fn ignored_projects_matches_names_globs_and_normalized_dirs() {
    let ignored = IgnoredProjects::new(
        &["@scope/legacy-*".to_string()],
        &[
            "ignored-by-name".to_string(),
            "./packages/ignored-posix/".to_string(),
            r"./packages\ignored-windows\".to_string(),
        ],
    );

    assert!(ignored.matches("@scope/legacy-pkg", "packages/legacy"));
    assert!(ignored.matches("ignored-by-name", "packages/any"));
    assert!(ignored.matches("pkg-a", "packages/ignored-posix"));
    assert!(ignored.matches("pkg-b", "packages/ignored-windows"));
    assert!(!ignored.matches("pkg-c", "packages/kept"));
}

#[test]
fn read_config_ignore_patterns_rejects_a_config_that_is_not_a_regular_file() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_path = dir.path().join("config.json");
    std::fs::create_dir(&config_path).expect("create a directory at the config path");

    let error = read_config_ignore_patterns(&config_path).expect_err("a directory is not a config");

    assert!(error.to_string().contains("not a regular file"), "unexpected error: {error}");
}

#[test]
fn read_config_ignore_patterns_returns_none_for_a_missing_config() {
    let dir = tempfile::tempdir().expect("create temp dir");

    let patterns = read_config_ignore_patterns(&dir.path().join("config.json"))
        .expect("a missing config is not an error");

    assert_eq!(patterns, None);
}
