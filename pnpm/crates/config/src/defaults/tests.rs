use super::{
    PNPM_VERSION,
    default_cache_dir,
    default_child_concurrency,
    default_config_dir,
    default_fetch_timeout,
    default_install_state_dir,
    default_pnpm_home_dir,
    default_store_dir,
    default_unsafe_perm,
    default_user_agent,
    default_workspace_concurrency,
    default_workspace_concurrency_with_parallelism,
    install_command_for,
    is_unsafe_perm_posix,
    resolve_child_concurrency,
    resolve_child_concurrency_with_parallelism,
    resolve_configured_state_dir,
    store_dir_for_os,
};
use crate::api::{
    EnvVar,
    GetCurrentDir,
    GetHomeDir,
};
use pnpm_store_dir::{
    STORE_VERSION,
    StoreDir,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    io,
    path::PathBuf,
};

#[cfg(windows)]
use super::{
    default_store_dir_windows,
    get_drive_letter,
};
#[cfg(windows)]
use std::path::Path;

fn display_store_dir(store_dir: &StoreDir) -> String {
    store_dir
        .display()
        .to_string()
        .replace('\\', "/")
}

#[test]
fn configured_relative_state_dir_stays_inside_machine_state_root() {
    let root = tempfile::tempdir().unwrap();
    let state_root = root.path().join("pnpm-state-root");
    let default_state_dir = state_root.join("pnpm");
    let expected_state_dir =
        dunce::canonicalize(root.path()).unwrap().join("pnpm-state-root/configured");

    assert_eq!(
        resolve_configured_state_dir(&default_state_dir, "nested/../configured"),
        expected_state_dir,
    );
    assert_eq!(
        resolve_configured_state_dir(&default_state_dir, "nested/../../outside"),
        PathBuf::new(),
    );
    assert!(resolve_configured_state_dir(&default_state_dir, "../outside").as_os_str().is_empty());
}

#[test]
fn configured_relative_state_dir_rejects_a_symlink_escape() {
    let root = tempfile::tempdir().unwrap();
    let state_root = root.path().join("state");
    let outside = root.path().join("project");
    fs::create_dir_all(&state_root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    pnpm_fs::symlink_dir(&outside, &state_root.join("project-link")).unwrap();

    assert!(
        resolve_configured_state_dir(&state_root.join("pnpm"), "project-link")
            .as_os_str()
            .is_empty(),
    );
}

/// The `home_dir` and `current_dir` capability impls call
/// `unreachable!` because the early `PNPM_HOME` return short-circuits
/// before either is consumed.
#[test]
fn test_default_store_dir_with_pnpm_home_env() {
    struct EnvWithPnpmHome;
    impl EnvVar for EnvWithPnpmHome {
        fn var(name: &str) -> Option<String> {
            (name == "PNPM_HOME").then(|| "/tmp/pnpm-home".to_owned())
        }
    }
    impl GetHomeDir for EnvWithPnpmHome {
        fn home_dir() -> Option<PathBuf> {
            unreachable!("home_dir must not be called when PNPM_HOME is set");
        }
    }
    impl GetCurrentDir for EnvWithPnpmHome {
        fn current_dir() -> io::Result<PathBuf> {
            unreachable!("current_dir must not be called when PNPM_HOME is set");
        }
    }
    let store_dir = default_store_dir::<EnvWithPnpmHome>();
    assert_eq!(display_store_dir(&store_dir), format!("/tmp/pnpm-home/store/{STORE_VERSION}"));
}

#[cfg(not(windows))]
#[test]
fn test_default_pnpm_home_dir_keeps_percent_refs_off_windows() {
    struct EnvWithPercentHome;
    impl EnvVar for EnvWithPercentHome {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_HOME" => Some("%SOME_ENV%/pnpm".to_owned()),
                "SOME_ENV" => Some("/opt/tools".to_owned()),
                _ => None,
            }
        }
    }
    impl GetHomeDir for EnvWithPercentHome {
        fn home_dir() -> Option<PathBuf> {
            unreachable!("home_dir must not be called when PNPM_HOME is set");
        }
    }
    assert_eq!(
        default_pnpm_home_dir::<EnvWithPercentHome>(),
        Some(PathBuf::from("%SOME_ENV%/pnpm")),
    );
}

#[cfg(windows)]
#[test]
fn test_default_pnpm_home_dir_expands_nested_percent_refs() {
    struct EnvWithNestedHome;
    impl EnvVar for EnvWithNestedHome {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_HOME" => Some("%SOME_ENV%/pnpm".to_owned()),
                "SOME_ENV" => Some(r"C:\tools".to_owned()),
                _ => None,
            }
        }
    }
    impl GetHomeDir for EnvWithNestedHome {
        fn home_dir() -> Option<PathBuf> {
            unreachable!("home_dir must not be called when PNPM_HOME is set");
        }
    }
    assert_eq!(default_pnpm_home_dir::<EnvWithNestedHome>(), Some(PathBuf::from(r"C:\tools/pnpm")));
}

/// The fake `Sys` here returns a value for `XDG_DATA_HOME` and `None`
/// for `PNPM_HOME` so the lookup is deterministic, no need to
/// snapshot-and-restore real process env state to neutralise a
/// developer's shell that has `PNPM_HOME` set.
#[test]
fn test_default_store_dir_with_xdg_env() {
    struct EnvWithXdgDataHome;
    impl EnvVar for EnvWithXdgDataHome {
        fn var(name: &str) -> Option<String> {
            (name == "XDG_DATA_HOME").then(|| "/tmp/xdg_data_home".to_owned())
        }
    }
    impl GetHomeDir for EnvWithXdgDataHome {
        fn home_dir() -> Option<PathBuf> {
            unreachable!("home_dir must not be called when XDG_DATA_HOME is set");
        }
    }
    impl GetCurrentDir for EnvWithXdgDataHome {
        fn current_dir() -> io::Result<PathBuf> {
            unreachable!("current_dir must not be called when XDG_DATA_HOME is set");
        }
    }
    let store_dir = default_store_dir::<EnvWithXdgDataHome>();
    assert_eq!(
        display_store_dir(&store_dir),
        format!("/tmp/xdg_data_home/pnpm/store/{STORE_VERSION}"),
    );
}

/// Drive the home-dir capability with a fixed path so the assertion
/// is deterministic on any host. The `current_dir` impl stays
/// `unreachable!` because the non-Windows fall-through never consults
/// it.
#[cfg(not(windows))]
#[test]
fn test_default_store_dir_falls_back_to_home_dir() {
    struct NoEnvWithHome;
    impl EnvVar for NoEnvWithHome {
        fn var(_: &str) -> Option<String> {
            None
        }
    }
    impl GetHomeDir for NoEnvWithHome {
        fn home_dir() -> Option<PathBuf> {
            Some(PathBuf::from("/home/test-user"))
        }
    }
    impl GetCurrentDir for NoEnvWithHome {
        fn current_dir() -> io::Result<PathBuf> {
            unreachable!("current_dir must not be called on non-Windows fall-through");
        }
    }
    let store_dir = default_store_dir::<NoEnvWithHome>();
    let expected = match std::env::consts::OS {
        "macos" => format!("/home/test-user/Library/pnpm/store/{STORE_VERSION}"),
        _ => format!("/home/test-user/.local/share/pnpm/store/{STORE_VERSION}"),
    };
    assert_eq!(display_store_dir(&store_dir), expected);
}

/// Calls [`store_dir_for_os`] rather than [`default_store_dir`] so the
/// Unix fallback is pinned for OS strings no CI runner builds on.
#[test]
fn test_store_dir_for_os_unix_fallback_covers_freebsd() {
    let home = PathBuf::from("/home/test-user");
    let unix = home.join(".local/share/pnpm/store");
    assert_eq!(store_dir_for_os(&home, "freebsd"), unix);
    assert_eq!(store_dir_for_os(&home, "netbsd"), unix);
    assert_eq!(store_dir_for_os(&home, "linux"), unix);
}

#[test]
fn test_store_dir_for_os_macos_keeps_library_layout() {
    let home = PathBuf::from("/home/test-user");
    assert_eq!(store_dir_for_os(&home, "macos"), home.join("Library/pnpm/store"));
}

/// The [`GetHomeDir`] impl is `unreachable!` because the
/// `XDG_CACHE_HOME` branch short-circuits before it is consumed.
#[test]
fn test_default_cache_dir_with_xdg_cache_home_env() {
    struct EnvWithXdgCacheHome;
    impl EnvVar for EnvWithXdgCacheHome {
        fn var(name: &str) -> Option<String> {
            (name == "XDG_CACHE_HOME").then(|| "/tmp/xdg-cache-home".to_owned())
        }
    }
    impl GetHomeDir for EnvWithXdgCacheHome {
        fn home_dir() -> Option<PathBuf> {
            unreachable!("home_dir must not be called when XDG_CACHE_HOME is set");
        }
    }
    let cache_dir = default_cache_dir::<EnvWithXdgCacheHome>();
    let display = cache_dir
        .display()
        .to_string()
        .replace('\\', "/");
    assert_eq!(display, "/tmp/xdg-cache-home/pnpm");
}

/// The Windows branch needs `LOCALAPPDATA` handling that's not
/// portable here and is left to manual / CI-based verification.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn test_default_cache_dir_falls_back_to_platform_default() {
    struct NoEnvWithHome;
    impl EnvVar for NoEnvWithHome {
        fn var(_: &str) -> Option<String> {
            None
        }
    }
    impl GetHomeDir for NoEnvWithHome {
        fn home_dir() -> Option<PathBuf> {
            Some(PathBuf::from("/home/test-user"))
        }
    }
    let cache_dir = default_cache_dir::<NoEnvWithHome>();
    let expected = if cfg!(target_os = "macos") {
        PathBuf::from("/home/test-user/Library/Caches/pnpm")
    } else {
        PathBuf::from("/home/test-user/.cache/pnpm")
    };
    assert_eq!(cache_dir, expected);
}

/// The `home_dir` impl uses `unreachable!` to document that the
/// `XDG_CONFIG_HOME` branch short-circuits home-dir resolution.
#[test]
fn test_default_config_dir_with_xdg_config_home_env() {
    struct EnvWithXdgConfigHome;
    impl EnvVar for EnvWithXdgConfigHome {
        fn var(name: &str) -> Option<String> {
            (name == "XDG_CONFIG_HOME").then(|| "/tmp/xdg-config-home".to_owned())
        }
    }
    impl GetHomeDir for EnvWithXdgConfigHome {
        fn home_dir() -> Option<PathBuf> {
            unreachable!("home_dir must not be called when XDG_CONFIG_HOME is set");
        }
    }
    let config_dir =
        default_config_dir::<EnvWithXdgConfigHome>().expect("XDG_CONFIG_HOME bypasses home_dir");
    let display = config_dir
        .display()
        .to_string()
        .replace('\\', "/");
    assert_eq!(display, "/tmp/xdg-config-home/pnpm");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn test_default_config_dir_falls_back_to_platform_default() {
    struct NoEnvWithHome;
    impl EnvVar for NoEnvWithHome {
        fn var(_: &str) -> Option<String> {
            None
        }
    }
    impl GetHomeDir for NoEnvWithHome {
        fn home_dir() -> Option<PathBuf> {
            Some(PathBuf::from("/home/test-user"))
        }
    }
    let config_dir = default_config_dir::<NoEnvWithHome>().expect("home dir supplied");
    let expected = if cfg!(target_os = "macos") {
        PathBuf::from("/home/test-user/Library/Preferences/pnpm")
    } else {
        PathBuf::from("/home/test-user/.config/pnpm")
    };
    assert_eq!(config_dir, expected);
}

/// `default_config_dir` returns `None` on missing home, whereas
/// `default_store_dir` / `default_cache_dir` panic, because the
/// global `config.yaml` is strictly optional whereas a store path
/// must always exist.
#[test]
fn test_default_config_dir_without_home_returns_none() {
    struct NoEnvNoHome;
    impl EnvVar for NoEnvNoHome {
        fn var(_: &str) -> Option<String> {
            None
        }
    }
    impl GetHomeDir for NoEnvNoHome {
        fn home_dir() -> Option<PathBuf> {
            None
        }
    }
    assert_eq!(default_config_dir::<NoEnvNoHome>(), None);
}

/// Default workspace concurrency when the CPU count is below 4.
#[test]
fn default_workspace_concurrency_with_parallelism_below_four() {
    assert_eq!(default_workspace_concurrency_with_parallelism(1), 1);
}

/// Default workspace concurrency when the CPU count is above 4.
#[test]
fn default_workspace_concurrency_with_parallelism_above_four() {
    assert_eq!(default_workspace_concurrency_with_parallelism(5), 4);
}

/// Default workspace concurrency when the CPU count is exactly 4.
#[test]
fn default_workspace_concurrency_with_parallelism_at_four() {
    assert_eq!(default_workspace_concurrency_with_parallelism(4), 4);
}

/// pnpm's install and build entry points default `childConcurrency` to
/// `5` on every host, so pacquet must too. `workspaceConcurrency` is the
/// setting that scales with the core count, capped at 4.
#[test]
fn default_child_concurrency_is_five() {
    assert_eq!(default_child_concurrency(), 5);
    assert_eq!(default_workspace_concurrency_with_parallelism(2), 2);
    assert_eq!(default_workspace_concurrency_with_parallelism(4), 4);
    assert_eq!(default_workspace_concurrency_with_parallelism(8), 4);
    assert!(default_workspace_concurrency() <= 4, "the workspace default is capped at 4");
}

/// Default workspace concurrency resolves to 4 when at least 4 cores
/// are available. Pin a `>=4` parallelism so the expectation is
/// deterministic.
#[test]
fn resolve_child_concurrency_default_with_four_or_more_cores() {
    assert_eq!(resolve_child_concurrency_with_parallelism(None, 4), 4);
    assert_eq!(resolve_child_concurrency_with_parallelism(None, 8), 4);
}

/// A `0` value resolves to the full host core count.
#[test]
fn resolve_child_concurrency_zero_returns_full_parallelism() {
    assert_eq!(resolve_child_concurrency_with_parallelism(Some(0), 8), 8);
    assert_eq!(resolve_child_concurrency_with_parallelism(Some(0), 1), 1);
}

/// A negative value resolves to the host core count minus that offset.
#[test]
fn resolve_child_concurrency_negative_offset_matches_upstream_formula() {
    assert_eq!(resolve_child_concurrency_with_parallelism(Some(-1), 8), 7);
    assert_eq!(resolve_child_concurrency_with_parallelism(Some(-1), 1), 1);
    assert_eq!(resolve_child_concurrency_with_parallelism(Some(-9999), 8), 1);
    assert_eq!(resolve_child_concurrency_with_parallelism(Some(-9999), 1), 1);
}

#[test]
fn resolve_child_concurrency_positive_amount() {
    assert_eq!(resolve_child_concurrency(Some(5)), 5);
    assert_eq!(resolve_child_concurrency_with_parallelism(Some(5), 1), 5);
    assert_eq!(resolve_child_concurrency_with_parallelism(Some(5), 100), 5);
}

/// `resolve_child_concurrency(Some(i32::MIN))` must not panic.
/// `i32::MIN.unsigned_abs()`
/// is `2_147_483_648`, well above any plausible host
/// parallelism, so `saturating_sub` produces `0` and `.max(1)`
/// lifts to exactly `1`, assert that precise value so a wrong
/// result like `2` would still fail the test.
#[test]
fn resolve_child_concurrency_handles_i32_min() {
    let result = resolve_child_concurrency(Some(i32::MIN));
    assert_eq!(result, 1);
}

#[test]
fn is_unsafe_perm_posix_truth_table() {
    assert!(!is_unsafe_perm_posix(0), "running as root → drop perms");
    assert!(is_unsafe_perm_posix(1), "non-root uid 1 → no drop");
    assert!(is_unsafe_perm_posix(501), "non-root uid 501 → no drop");
    assert!(is_unsafe_perm_posix(65534), "non-root uid 65534 → no drop");
}

#[cfg(windows)]
#[test]
fn default_unsafe_perm_on_windows_is_always_true() {
    assert!(default_unsafe_perm(), "Windows default must always be true");
}

/// Test environments don't usually run as root, so the per-uid
/// logic is pinned without needing root privileges by the
/// [`is_unsafe_perm_posix_truth_table`] test above. Cygwin is excluded
/// because [`default_unsafe_perm`] short-circuits to `true` on Cygwin
/// regardless of uid.
#[cfg(all(unix, not(target_os = "cygwin")))]
#[test]
fn default_unsafe_perm_on_posix_matches_runtime_uid() {
    let uid = pnpm_ffi_process::real_user_id();
    assert_eq!(default_unsafe_perm(), is_unsafe_perm_posix(uid));
}

#[cfg(target_os = "cygwin")]
#[test]
fn default_unsafe_perm_on_cygwin_is_always_true() {
    assert!(default_unsafe_perm(), "Cygwin default must always be true (matches upstream)");
}

#[cfg(windows)]
#[test]
fn test_should_get_the_correct_drive_letter() {
    let current_dir = Path::new(r"C:\Users\user\project");
    let drive_letter = get_drive_letter(current_dir);
    assert_eq!(drive_letter, Some('C'));
}

#[cfg(windows)]
#[test]
fn test_default_store_dir_with_windows_diff_drive() {
    let current_dir = Path::new(r"D:\Users\user\project");
    let home_dir = Path::new(r"C:\Users\user");

    let store_dir = default_store_dir_windows(home_dir, current_dir);
    assert_eq!(store_dir, Path::new(r"D:\.pnpm-store"));
}

#[cfg(windows)]
#[test]
fn test_default_store_dir_with_unc_current_dir_does_not_panic() {
    let current_dir = Path::new(r"\\server\share\project");
    let home_dir = Path::new(r"C:\Users\user");

    assert_eq!(
        default_store_dir_windows(home_dir, current_dir),
        Path::new(r"\\server\share\.pnpm-store"),
    );
}

/// Compares the rendered string rather than the `Path`. On Windows
/// `Path` equality is separator-insensitive; it compares components,
/// so a value built by joining an `"a/b/c"` literal still satisfies an
/// `assert_eq!` against the backslash form, while the forward slashes
/// survive into `.modules.yaml` and `pnpm store path`.
#[cfg(windows)]
#[test]
fn test_dynamic_default_store_dir_with_windows_same_drive() {
    let current_dir = Path::new(r"C:\Users\user\project");
    let home_dir = Path::new(r"C:\Users\user");

    let store_dir = default_store_dir_windows(home_dir, current_dir);
    assert_eq!(store_dir.to_str().unwrap(), r"C:\Users\user\AppData\Local\pnpm\store");
}

/// `default_install_state_dir` joins onto the current directory, so the
/// separator it appends is what lands in the `virtualStoreDir` recorded
/// in `.modules.yaml`. Compares the rendered string for the reason given
/// in the Windows store-directory test above, through
/// `display` so a working directory that is not valid Unicode renders
/// lossily instead of panicking before the assertion.
#[test]
#[cfg_attr(not(windows), ignore = "only one path separator style is tested")]
fn test_default_install_state_dir_uses_native_separators() {
    let install_state_dir = default_install_state_dir();
    let rendered = install_state_dir.display().to_string();
    assert!(
        rendered.ends_with(r"\node_modules\.pnpm"),
        "install state dir {rendered:?} must end with a backslash-separated suffix",
    );
}

#[test]
fn fetch_timeout_default_matches_pnpm() {
    assert_eq!(default_fetch_timeout(), 60_000);
}

/// The exact platform / arch depend on where the test runs, so assert
/// the `pnpm/<version> npm/? node/? ` prefix and the two trailing
/// space-separated tokens rather than the full string.
#[test]
fn user_agent_default_matches_pnpm_format() {
    let ua = default_user_agent();
    let prefix = format!("pnpm/{PNPM_VERSION} npm/? node/? ");
    assert!(ua.starts_with(&prefix), "user-agent {ua:?} must start with {prefix:?}");
    let tail: Vec<&str> = ua[prefix.len()..].split(' ').collect();
    assert_eq!(tail.len(), 2, "expected `<platform> <arch>` tail, got {ua:?}");
    assert!(
        tail.iter()
            .all(|token| !token.is_empty()),
        "platform/arch must be non-empty: {ua:?}",
    );
}

/// Both forms are asserted here rather than through
/// `standalone_install_command`, whose branch a single-platform test run
/// cannot cover.
#[test]
fn the_install_command_matches_the_host_shell() {
    assert_eq!(
        install_command_for(true),
        "Invoke-WebRequest https://get.pnpm.io/install.ps1 -UseBasicParsing | Invoke-Expression",
    );
    assert_eq!(install_command_for(false), "curl -fsSL https://get.pnpm.io/install.sh | sh -");
}

#[test]
fn pnpm_config_home_overrides_platform_config_directories() {
    struct CustomConfigHome;
    impl EnvVar for CustomConfigHome {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_CONFIG_HOME" => Some("/custom/config".to_owned()),
                "XDG_CONFIG_HOME" | "LOCALAPPDATA" => Some("/other/config".to_owned()),
                _ => None,
            }
        }
    }
    impl GetHomeDir for CustomConfigHome {
        fn home_dir() -> Option<PathBuf> {
            unreachable!("PNPM_CONFIG_HOME bypasses home directory lookup")
        }
    }
    assert_eq!(default_config_dir::<CustomConfigHome>(), Some(PathBuf::from("/custom/config")));
}

#[test]
fn empty_pnpm_config_home_falls_back_to_xdg() {
    struct EmptyConfigHome;
    impl EnvVar for EmptyConfigHome {
        fn var(name: &str) -> Option<String> {
            match name {
                "PNPM_CONFIG_HOME" => Some(String::new()),
                "XDG_CONFIG_HOME" => Some("/other/config".to_owned()),
                _ => None,
            }
        }
    }
    impl GetHomeDir for EmptyConfigHome {
        fn home_dir() -> Option<PathBuf> {
            unreachable!("XDG_CONFIG_HOME bypasses home directory lookup")
        }
    }
    assert_eq!(
        default_config_dir::<EmptyConfigHome>(),
        Some(PathBuf::from("/other/config").join("pnpm")),
    );
}

#[test]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux")),
    ignore = "asserts the macOS and Linux default directories"
)]
fn empty_dir_env_vars_fall_back_to_platform_defaults() {
    struct EmptyDirEnvs;
    impl EnvVar for EmptyDirEnvs {
        fn var(name: &str) -> Option<String> {
            matches!(name, "XDG_CONFIG_HOME" | "XDG_CACHE_HOME" | "XDG_DATA_HOME" | "PNPM_HOME")
                .then(String::new)
        }
    }
    impl GetHomeDir for EmptyDirEnvs {
        fn home_dir() -> Option<PathBuf> {
            Some(PathBuf::from("/home/test-user"))
        }
    }
    let home = PathBuf::from("/home/test-user");
    let (config_dir, cache_dir, pnpm_home_dir) = if cfg!(target_os = "macos") {
        (
            home.join("Library/Preferences/pnpm"),
            home.join("Library/Caches/pnpm"),
            home.join("Library/pnpm"),
        )
    } else {
        (home.join(".config/pnpm"), home.join(".cache/pnpm"), home.join(".local/share/pnpm"))
    };
    assert_eq!(default_config_dir::<EmptyDirEnvs>(), Some(config_dir));
    assert_eq!(default_cache_dir::<EmptyDirEnvs>(), cache_dir);
    assert_eq!(default_pnpm_home_dir::<EmptyDirEnvs>(), Some(pnpm_home_dir));
}
