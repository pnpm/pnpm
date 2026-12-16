use super::{
    BadWorkspaceManifestNameError,
    FindWorkspaceDirError,
    INVALID_WORKSPACE_MANIFEST_FILENAMES,
    find_workspace_dir,
    find_workspace_dir_from_env_with,
};
use crate::{
    WORKSPACE_MANIFEST_FILENAME,
    api::EnvVarOs,
};
use pretty_assertions::assert_eq;
use std::{
    ffi::OsString,
    fs,
};
use tempfile::TempDir;

#[test]
fn finds_workspace_dir_at_start() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join(WORKSPACE_MANIFEST_FILENAME), "packages:\n  - pkgs/*\n").unwrap();
    let found = find_workspace_dir(tmp.path()).unwrap();
    assert_eq!(found.as_deref(), Some(tmp.path()));
}

#[test]
fn finds_workspace_dir_in_ancestor() {
    let tmp = TempDir::new().unwrap();
    let nested = tmp.path().join("packages").join("a");
    fs::create_dir_all(&nested).unwrap();
    fs::write(tmp.path().join(WORKSPACE_MANIFEST_FILENAME), "packages:\n  - packages/*\n").unwrap();
    let found = find_workspace_dir(&nested).unwrap();
    assert_eq!(found.as_deref(), Some(tmp.path()));
}

#[test]
fn returns_none_when_no_manifest() {
    let tmp = TempDir::new().unwrap();
    let found = find_workspace_dir(tmp.path()).unwrap();
    assert_eq!(found, None);
}

#[test]
fn rejects_invalid_filenames() {
    for bad in INVALID_WORKSPACE_MANIFEST_FILENAMES {
        let tmp = TempDir::new().unwrap();
        let bad_path = tmp.path().join(bad);
        fs::write(&bad_path, "packages: [a]\n").unwrap();
        let err = find_workspace_dir(tmp.path()).unwrap_err();
        match err {
            FindWorkspaceDirError::BadName(BadWorkspaceManifestNameError { path }) => {
                assert_eq!(path, bad_path, "bad variant: {bad}");
            }
            other => panic!("unexpected error for {bad}: {other:?}"),
        }
    }
}

/// When both the correct file and a misnamed variant are present,
/// the correct one wins, upstream's `findUp` returns the first match
/// in pattern order at each level, but the misnamed-variant check
/// applies only after the correct file is ruled out at the current
/// level. Same reasoning preserved here.
#[test]
fn correct_filename_wins_over_misnamed_sibling() {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join(WORKSPACE_MANIFEST_FILENAME), "packages:\n  - pkgs/*\n").unwrap();
    fs::write(tmp.path().join("pnpm-workspace.yml"), "packages: [bad]\n").unwrap();
    let found = find_workspace_dir(tmp.path()).unwrap();
    assert_eq!(found.as_deref(), Some(tmp.path()));
}

/// An empty `PNPM_CONFIG_WORKSPACE_DIR` must be treated as unset so
/// the upward walk takes over. Otherwise an exported-but-empty
/// variable would short-circuit discovery and force the install into
/// `PathBuf::from("")`. Mirrors upstream's truthy `if (workspaceDir)`
/// check.
#[test]
fn empty_env_var_is_treated_as_unset() {
    struct EnvWithEmptyWorkspaceDir;
    impl EnvVarOs for EnvWithEmptyWorkspaceDir {
        fn var_os(name: &str) -> Option<OsString> {
            (name == "PNPM_CONFIG_WORKSPACE_DIR").then(OsString::new)
        }
    }
    assert_eq!(
        find_workspace_dir_from_env_with::<EnvWithEmptyWorkspaceDir>(),
        None,
        "empty env var must fall through to the upward walk",
    );
}

#[test]
fn non_empty_env_var_resolves_verbatim() {
    struct EnvWithUppercaseWorkspaceDir;
    impl EnvVarOs for EnvWithUppercaseWorkspaceDir {
        fn var_os(name: &str) -> Option<OsString> {
            (name == "PNPM_CONFIG_WORKSPACE_DIR").then(|| OsString::from("/explicit/root"))
        }
    }
    assert_eq!(
        find_workspace_dir_from_env_with::<EnvWithUppercaseWorkspaceDir>(),
        Some(std::path::PathBuf::from("/explicit/root")),
    );
}

#[test]
fn lowercase_env_var_is_honored_as_fallback() {
    struct EnvWithLowercaseWorkspaceDir;
    impl EnvVarOs for EnvWithLowercaseWorkspaceDir {
        fn var_os(name: &str) -> Option<OsString> {
            (name == "pnpm_config_workspace_dir").then(|| OsString::from("/lowercase/root"))
        }
    }
    assert_eq!(
        find_workspace_dir_from_env_with::<EnvWithLowercaseWorkspaceDir>(),
        Some(std::path::PathBuf::from("/lowercase/root")),
    );
}

#[test]
fn npm_config_env_var_is_honored_as_fallback() {
    struct EnvWithNpmConfigWorkspaceDir;
    impl EnvVarOs for EnvWithNpmConfigWorkspaceDir {
        fn var_os(name: &str) -> Option<OsString> {
            (name == "NPM_CONFIG_WORKSPACE_DIR").then(|| OsString::from("/npm/root"))
        }
    }
    assert_eq!(
        find_workspace_dir_from_env_with::<EnvWithNpmConfigWorkspaceDir>(),
        Some(std::path::PathBuf::from("/npm/root")),
    );
}

#[test]
fn pnpm_config_env_var_takes_precedence_over_npm_config() {
    struct EnvWithBothWorkspaceDirs;
    impl EnvVarOs for EnvWithBothWorkspaceDirs {
        fn var_os(name: &str) -> Option<OsString> {
            match name {
                "PNPM_CONFIG_WORKSPACE_DIR" => Some(OsString::from("/pnpm/root")),
                "NPM_CONFIG_WORKSPACE_DIR" => Some(OsString::from("/npm/root")),
                _ => None,
            }
        }
    }
    assert_eq!(
        find_workspace_dir_from_env_with::<EnvWithBothWorkspaceDirs>(),
        Some(std::path::PathBuf::from("/pnpm/root")),
    );
}

macro_rules! ordered_env {
    ($name:ident, $entries:expr) => {
        struct $name;
        impl EnvVarOs for $name {
            fn var_os(name: &str) -> Option<OsString> {
                let entries: &[(&str, &str)] = $entries;
                entries
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            }
            fn vars_os() -> Vec<(OsString, OsString)> {
                let entries: &[(&str, &str)] = $entries;
                entries
                    .iter()
                    .map(|(key, value)| (OsString::from(key), OsString::from(value)))
                    .collect()
            }
        }
    };
}

#[test]
fn later_spelling_in_the_environment_wins() {
    ordered_env!(
        UpperLast,
        &[
            ("pnpm_config_workspace_dir", "/lower/root"),
            ("PNPM_CONFIG_WORKSPACE_DIR", "/upper/root")
        ]
    );
    ordered_env!(
        LowerLast,
        &[
            ("PNPM_CONFIG_WORKSPACE_DIR", "/upper/root"),
            ("pnpm_config_workspace_dir", "/lower/root")
        ]
    );
    assert_eq!(
        find_workspace_dir_from_env_with::<UpperLast>(),
        Some(std::path::PathBuf::from("/upper/root")),
    );
    assert_eq!(
        find_workspace_dir_from_env_with::<LowerLast>(),
        Some(std::path::PathBuf::from("/lower/root")),
    );
}

#[test]
fn empty_pnpm_config_env_var_falls_back_to_npm_config() {
    struct EnvWithEmptyPnpmConfigWorkspaceDir;
    impl EnvVarOs for EnvWithEmptyPnpmConfigWorkspaceDir {
        fn var_os(name: &str) -> Option<OsString> {
            match name {
                "PNPM_CONFIG_WORKSPACE_DIR" => Some(OsString::new()),
                "NPM_CONFIG_WORKSPACE_DIR" => Some(OsString::from("/npm/root")),
                _ => None,
            }
        }
    }
    assert_eq!(
        find_workspace_dir_from_env_with::<EnvWithEmptyPnpmConfigWorkspaceDir>(),
        Some(std::path::PathBuf::from("/npm/root")),
    );
}

/// <https://github.com/pnpm/pnpm/issues/3561>
mod workspace_membership {
    use super::{
        TempDir,
        WORKSPACE_MANIFEST_FILENAME,
        find_workspace_dir,
        fs,
    };
    use pretty_assertions::assert_eq;

    fn prepare_workspace(packages: &str) -> TempDir {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join(WORKSPACE_MANIFEST_FILENAME), packages).unwrap();
        for project in [".", "packages/pkg-1", "examples/example-1", "docs"] {
            let dir = tmp.path().join(project);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("package.json"), r#"{"name": "p", "version": "0.0.1"}"#).unwrap();
        }
        fs::create_dir_all(tmp.path().join("packages/pkg-1/src")).unwrap();
        tmp
    }

    #[test]
    fn excluded_project_finds_no_workspace_dir() {
        let tmp = prepare_workspace("packages:\n  - packages/**\n  - '!examples/**'\n");
        let found = find_workspace_dir(&tmp.path().join("examples/example-1")).unwrap();
        assert_eq!(found, None);
    }

    #[test]
    fn unlisted_project_finds_no_workspace_dir() {
        let tmp = prepare_workspace("packages:\n  - packages/**\n");
        let found = find_workspace_dir(&tmp.path().join("docs")).unwrap();
        assert_eq!(found, None);
    }

    #[test]
    fn listed_project_finds_the_workspace_dir() {
        let tmp = prepare_workspace("packages:\n  - packages/**\n");
        let found = find_workspace_dir(&tmp.path().join("packages/pkg-1")).unwrap();
        assert_eq!(found.as_deref(), Some(tmp.path()));
    }

    #[test]
    fn directory_without_a_manifest_finds_the_workspace_dir() {
        let tmp = prepare_workspace("packages:\n  - packages/**\n");
        let found = find_workspace_dir(&tmp.path().join("packages/pkg-1/src")).unwrap();
        assert_eq!(found.as_deref(), Some(tmp.path()));
    }

    #[test]
    fn workspace_root_finds_itself_though_no_pattern_lists_it() {
        let tmp = prepare_workspace("packages:\n  - packages/**\n");
        let found = find_workspace_dir(tmp.path()).unwrap();
        assert_eq!(found.as_deref(), Some(tmp.path()));
    }
}
