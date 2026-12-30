#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
//! Unit tests for the pure summary rendering.
//! The full `setup` flow installs the CLI globally and edits the user's
//! shell config, so it is exercised on a real host rather than here.

use super::{
    LEGACY_HOME_DIR_SHIM_NAMES,
    ManualSetupShell,
    path_extender::{
        ConfigFileChangeType,
        ConfigReport,
        PathExtenderError,
        PathExtenderReport,
    },
    remove_legacy_homedir_shims,
    render_env_path_outcome,
    render_setup_output,
    render_unmodified_path_output,
    standalone_manifest,
};
use pnpm_config::PNPM_VERSION;
use pretty_assertions::assert_eq;
use std::path::{
    Path,
    PathBuf,
};

fn report(change_type: ConfigFileChangeType, old: &str, new: &str) -> PathExtenderReport {
    PathExtenderReport {
        config_file: Some(ConfigReport { path: PathBuf::from("/home/user/.bashrc"), change_type }),
        old_settings: old.to_string(),
        new_settings: new.to_string(),
    }
}

#[test]
fn no_changes_when_settings_are_unchanged() {
    let report = report(ConfigFileChangeType::Skipped, "same", "same");
    assert_eq!(
        render_setup_output(&report),
        "Configuration already up to date in /home/user/.bashrc\n\nNo changes to the environment were made. Everything is already up to date.",
    );
}

#[test]
fn no_changes_without_config_file() {
    let report = PathExtenderReport {
        config_file: None,
        old_settings: "same".to_string(),
        new_settings: "same".to_string(),
    };
    assert_eq!(
        render_setup_output(&report),
        "No changes to the environment were made. Everything is already up to date.",
    );
}

#[test]
fn created_config_reports_the_source_hint() {
    let report = report(ConfigFileChangeType::Created, "", "export PNPM_HOME=...");
    assert_eq!(
        render_setup_output(&report),
        "Created /home/user/.bashrc\n\nThe following configuration changes were made:\nexport PNPM_HOME=...\n\nTo start using pnpm, run:\nsource /home/user/.bashrc\n",
    );
}

#[test]
fn created_powershell_profile_reports_the_dot_source_hint() {
    let report = PathExtenderReport {
        config_file: Some(ConfigReport {
            path: PathBuf::from("/home/o'neil/.config/powershell/profile.ps1"),
            change_type: ConfigFileChangeType::Created,
        }),
        old_settings: String::new(),
        new_settings: "$env:PNPM_HOME = ...".to_string(),
    };
    assert_eq!(
        render_setup_output(&report),
        "Created /home/o'neil/.config/powershell/profile.ps1\n\nThe following configuration changes were made:\n$env:PNPM_HOME = ...\n\nTo start using pnpm, run:\n. '/home/o''neil/.config/powershell/profile.ps1'\n",
    );
}

#[test]
fn created_nushell_env_file_reports_a_quoted_source_hint() {
    let config_file = ConfigReport {
        path: PathBuf::from("/Users/me/Library/Application Support/nushell/env.nu"),
        change_type: ConfigFileChangeType::Created,
    };
    assert_eq!(
        config_file.reload_command(),
        r#"source "/Users/me/Library/Application Support/nushell/env.nu""#,
    );
}

#[test]
fn created_fish_config_reports_a_quoted_source_hint() {
    let config_file = ConfigReport {
        path: PathBuf::from("/home/me/my config/fish/config.fish"),
        change_type: ConfigFileChangeType::Created,
    };
    assert_eq!(config_file.reload_command(), "source '/home/me/my config/fish/config.fish'");
}

#[test]
fn windows_report_omits_the_source_hint() {
    let report = PathExtenderReport {
        config_file: None,
        old_settings: String::new(),
        new_settings: r"PNPM_HOME=C:\pnpm".to_string(),
    };
    assert_eq!(
        render_setup_output(&report),
        "The following configuration changes were made:\nPNPM_HOME=C:\\pnpm\n\nSetup complete. Open a new terminal to start using pnpm.",
    );
}

#[test]
fn unknown_shell_prints_the_lines_to_add_by_hand() {
    let output =
        render_env_path_outcome(Err(PathExtenderError::UnknownShell), Path::new("/root/.pnpm"))
            .expect("an unknown shell leaves the install in place");
    assert_eq!(
        output,
        "Could not infer shell type. No shell config file was changed.\n\nTo start using pnpm, add these lines to your shell config file:\nexport PNPM_HOME='/root/.pnpm'\nexport PATH=\"$PNPM_HOME/bin:$PATH\"",
    );
}

#[test]
fn manual_setup_lines_quote_pnpm_home_as_a_literal() {
    let output = render_env_path_outcome(
        Err(PathExtenderError::UnknownShell),
        Path::new("/home/o'neil/$(touch pwned)"),
    )
    .expect("an unknown shell leaves the install in place");
    assert!(output.contains("\nexport PNPM_HOME='/home/o'\\''neil/$(touch pwned)'\n"), "{output}");
}

fn unmodified_path_settings(shell: &ManualSetupShell) -> String {
    let output = render_unmodified_path_output(Path::new("/root/.pnpm"), shell);
    let prefix = "pnpm is installed. No shell config file was changed.\n\nTo start using pnpm, add these lines to your shell config file:\n";
    output
        .strip_prefix(prefix)
        .unwrap_or_else(|| panic!("unexpected output: {output}"))
        .to_string()
}

#[test]
fn no_modify_path_prints_the_block_setup_writes_for_bash() {
    let settings = unmodified_path_settings(&ManualSetupShell::Posix(Some("bash".to_string())));
    assert!(
        settings.starts_with("export PNPM_HOME='/root/.pnpm'\ncase \":$PATH:\" in"),
        "{settings}",
    );
}

#[test]
fn no_modify_path_prints_fish_syntax_for_fish() {
    let settings = unmodified_path_settings(&ManualSetupShell::Posix(Some("fish".to_string())));
    assert!(settings.starts_with("set -gx PNPM_HOME '/root/.pnpm'\n"), "{settings}");
}

#[test]
fn no_modify_path_prints_nushell_syntax_for_nu() {
    let settings = unmodified_path_settings(&ManualSetupShell::Posix(Some("nu".to_string())));
    assert!(settings.starts_with("$env.PNPM_HOME = "), "{settings}");
}

#[test]
fn no_modify_path_prints_powershell_syntax_for_pwsh() {
    let settings = unmodified_path_settings(&ManualSetupShell::Posix(Some("pwsh".to_string())));
    assert!(settings.starts_with("$env:PNPM_HOME = '/root/.pnpm'\n"), "{settings}");
}

#[test]
fn no_modify_path_prints_export_lines_for_an_unknown_shell() {
    for shell in [None, Some("tcsh".to_string())] {
        assert_eq!(
            unmodified_path_settings(&ManualSetupShell::Posix(shell)),
            "export PNPM_HOME='/root/.pnpm'\nexport PATH=\"$PNPM_HOME/bin:$PATH\"",
        );
    }
}

#[test]
fn no_modify_path_prints_powershell_instructions_on_windows() {
    assert_eq!(
        render_unmodified_path_output(
            Path::new(r"C:\Users\o'neil\pnpm"),
            &ManualSetupShell::PowerShell
        ),
        "pnpm is installed. The environment was left unchanged.\nTo start using pnpm in this PowerShell session, run:\n$env:PNPM_HOME = 'C:\\Users\\o''neil\\pnpm'\n$env:Path = \"$env:PNPM_HOME\\bin;$env:Path\"\n\nAdd these lines to your PowerShell profile to use pnpm in future sessions.",
    );
}

#[test]
fn sh_without_env_prints_the_lines_to_add_by_hand() {
    let output = render_env_path_outcome(
        Err(PathExtenderError::NoShellConfig { shell: "sh".to_string() }),
        Path::new("/root/.pnpm"),
    )
    .expect("a shell with no config file leaves the install in place");
    assert!(
        output.starts_with(
            "Cannot find a config file for sh. The ENV environment variable is not set. No shell config file was changed.\n\n",
        ),
        "{output}",
    );
}

#[test]
fn registry_read_failure_prints_powershell_instructions() {
    let output = render_env_path_outcome(
        Err(PathExtenderError::RegRead),
        Path::new(r"C:\Users\developer\pnpm"),
    )
    .expect("registry access is not required to finish installation");
    eprintln!("{output}");
    assert_eq!(
        output,
        "win32 registry environment values could not be retrieved\n\npnpm is installed, but its environment could not be saved in the registry.\nTo start using pnpm in this PowerShell session, run:\n$env:PNPM_HOME = 'C:\\Users\\developer\\pnpm'\n$env:Path = \"$env:PNPM_HOME\\bin;$env:Path\"\n\nAdd these lines to your PowerShell profile to use pnpm in future sessions.",
    );
}

#[test]
fn registry_write_failure_prints_powershell_instructions() {
    let output = render_env_path_outcome(
        Err(PathExtenderError::FailedSetEnv {
            env_name: "Path".to_string(),
            value: r"%PNPM_HOME%\bin;C:\Windows".to_string(),
            stderr: "Access is denied.".to_string(),
        }),
        Path::new(r"C:\Users\developer\pnpm"),
    )
    .expect("registry write failure leaves the install in place");
    assert!(output.contains("Access is denied."), "{output}");
    assert!(output.contains(r"$env:PNPM_HOME = 'C:\Users\developer\pnpm'"), "{output}");
}

#[test]
fn powershell_instructions_quote_pnpm_home_as_a_literal() {
    for quote in ['\'', '‘', '’', '‚', '‛'] {
        let output = render_env_path_outcome(
            Err(PathExtenderError::RegRead),
            Path::new(&format!(r"C:\Users\o{quote}neil\$(Write-Error injected)")),
        )
        .unwrap();
        assert!(
            output.contains(&format!(
                "\n$env:PNPM_HOME = 'C:\\Users\\o{quote}{quote}neil\\$(Write-Error injected)'\n"
            )),
            "{output}",
        );
    }
}

#[test]
fn other_env_path_errors_fail_the_setup() {
    let error = render_env_path_outcome(
        Err(PathExtenderError::UnsupportedShell { shell: "tcsh".to_string() }),
        Path::new("/root/.pnpm"),
    )
    .expect_err("an unsupported shell still fails");
    assert_eq!(
        error
            .code()
            .map(|code| code.to_string())
            .as_deref(),
        Some("ERR_PNPM_UNSUPPORTED_SHELL"),
    );
}

#[test]
fn standalone_manifest_declares_package_files() {
    assert_eq!(
        standalone_manifest("pnpm.exe"),
        serde_json::json!({
            "name": "pnpm",
            "version": PNPM_VERSION,
            "type": "module",
            "bin": { "pnpm": "pnpm.exe", "pn": "pnpm.exe", "pnpx": "pnpm.exe", "pnx": "pnpm.exe" },
            "files": ["pnpm.exe", "dist/"],
        }),
    );
}

#[cfg(unix)]
#[test]
fn resolve_executable_follows_a_bin_symlink_into_the_package() {
    let root = tempfile::tempdir().unwrap();
    let engine = root.path().join("lib/node_modules/pnpm/pnpm");
    std::fs::create_dir_all(engine.parent().unwrap()).unwrap();
    std::fs::write(&engine, b"engine").unwrap();
    let launcher = root.path().join("bin/pn");
    std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("../lib/node_modules/pnpm/pnpm", &launcher).unwrap();

    assert_eq!(
        super::resolve_executable(&launcher).unwrap(),
        dunce::canonicalize(&engine).unwrap(),
    );
}

#[test]
fn remove_legacy_homedir_shims_unlinks_all_v10_names() {
    // pnpm/pnpm#12496: setup must clean up the v10-layout shims at the top
    // of pnpm_home_dir, otherwise self-update keeps warning about a v10
    // layout forever.
    let dir = tempfile::tempdir().expect("create temp dir");
    for name in LEGACY_HOME_DIR_SHIM_NAMES {
        std::fs::write(dir.path().join(name), "stale shim\n").expect("write stale shim");
    }

    remove_legacy_homedir_shims(dir.path());

    for name in LEGACY_HOME_DIR_SHIM_NAMES {
        assert!(!dir.path().join(name).exists(), "{name} should have been removed");
    }
}

#[test]
fn remove_legacy_homedir_shims_tolerates_missing_files() {
    // On a fresh v11 install there is nothing to clean up; the helper must
    // not treat absent files as an error.
    let dir = tempfile::tempdir().expect("create temp dir");
    remove_legacy_homedir_shims(dir.path());
}
