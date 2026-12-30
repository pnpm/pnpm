#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
//! Rendering and config-file-editing tests for the POSIX path extender.
//! The shell-detection / home-resolution wrapper reads process-global env
//! state, so the tests exercise the pure renderers and the file editor
//! directly (with a `tempfile` config file) instead of through
//! `add_dir_to_posix_env_path`.
#[cfg(unix)]
use command_extra::CommandExtra;

use super::{
    super::{
        AddDirToEnvPathOpts,
        AddingPosition,
        ConfigFileChangeType,
        PathExtenderError,
    },
    PathGuard,
    add_dir_to_posix_env_path,
    find_section,
    fish::{
        fish_quote,
        render_fish_section,
        render_fish_settings,
        setup_fish_shell,
    },
    nu_env_file_path,
    pwsh::{
        profile_path,
        render_pwsh_settings,
        setup_pwsh_shell,
    },
    render_nu_settings,
    render_posix_section,
    render_posix_settings,
    replace_section,
    setup_nu_shell,
    sh_quote,
    update_shell_config,
    v11_quote,
    xdg_config_home,
};
use pnpm_text_section::wrap_section;
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

const HOME: &str = "/home/user/.pnpm";

fn opts(overwrite: bool) -> AddDirToEnvPathOpts<'static> {
    AddDirToEnvPathOpts {
        config_section_name: "pnpm",
        proxy_var_name: Some("PNPM_HOME"),
        proxy_var_sub_dir: None,
        overwrite,
        position: AddingPosition::Start,
    }
}

#[test]
fn bash_settings_with_proxy_variable() {
    let settings = render_posix_settings(HOME, &opts(false));
    assert_eq!(
        settings,
        r#"export PNPM_HOME='/home/user/.pnpm'
case ":$PATH:" in
  ":$PNPM_HOME:"*) ;;
  *) export PATH="$PNPM_HOME:$PATH" ;;
esac"#,
    );
}

#[test]
fn bash_settings_without_proxy_variable() {
    let mut opts = opts(false);
    opts.proxy_var_name = None;
    let settings = render_posix_settings(HOME, &opts);
    assert_eq!(
        settings,
        r#"case ":$PATH:" in
  ":"'/home/user/.pnpm'":"*) ;;
  *) export PATH='/home/user/.pnpm':$PATH ;;
esac"#,
    );
}

#[test]
fn bash_settings_with_proxy_var_sub_dir() {
    let mut opts = opts(false);
    opts.proxy_var_sub_dir = Some("bin");
    let settings = render_posix_settings(HOME, &opts);
    assert_eq!(
        settings,
        r#"export PNPM_HOME='/home/user/.pnpm'
case ":$PATH:" in
  ":$PNPM_HOME/bin:"*) ;;
  *) export PATH="$PNPM_HOME/bin:$PATH" ;;
esac"#,
    );
}

#[test]
fn bash_settings_appending_to_the_end_of_path() {
    let mut opts = opts(false);
    opts.position = AddingPosition::End;
    let settings = render_posix_settings(HOME, &opts);
    assert_eq!(
        settings,
        r#"export PNPM_HOME='/home/user/.pnpm'
case ":$PATH:" in
  *":$PNPM_HOME:") ;;
  *) export PATH="$PATH:$PNPM_HOME" ;;
esac"#,
    );
}

#[test]
fn fish_settings_with_proxy_var_sub_dir() {
    let mut opts = opts(false);
    opts.proxy_var_sub_dir = Some("bin");
    let settings = render_fish_settings(HOME, &opts);
    assert_eq!(
        settings,
        r#"set -gx PNPM_HOME '/home/user/.pnpm'
if test "$PATH[1]" != "$PNPM_HOME/bin"
  set -gx PATH "$PNPM_HOME/bin" $PATH
end"#,
    );
}

#[test]
fn xdg_config_home_wins_over_dot_config() {
    let config_home = xdg_config_home(Some("/xdg".into()), Some(PathBuf::from("/home/user")));
    assert_eq!(config_home.unwrap(), Path::new("/xdg"));
}

#[test]
fn xdg_config_home_defaults_to_dot_config_when_unset_or_empty() {
    for unusable in [None, Some("".into())] {
        let config_home = xdg_config_home(unusable, Some(PathBuf::from("/home/user")));
        assert_eq!(config_home.unwrap(), Path::new("/home/user/.config"));
    }
}

#[test]
fn setup_fish_shell_creates_the_config_file_and_then_skips_it() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir
        .path()
        .join("fish")
        .join("config.fish");
    let opts = opts(false);

    let report = setup_fish_shell(config_file.clone(), Path::new(HOME), &opts).expect("setup fish");
    let config = report.config_file.expect("a config file is reported");
    assert_eq!(
        (config.path, config.change_type),
        (config_file.clone(), ConfigFileChangeType::Created),
    );
    let written = fs::read_to_string(&config_file).expect("read config.fish");
    eprintln!("written:\n{written}");
    assert_eq!(written, format!("{}\n", wrap_section("pnpm", &render_fish_settings(HOME, &opts))));

    let report = setup_fish_shell(config_file, Path::new(HOME), &opts).expect("setup fish again");
    assert_eq!(
        report.config_file.map(|config| config.change_type),
        Some(ConfigFileChangeType::Skipped),
    );
}

#[test]
fn fish_settings_without_proxy_variable() {
    let mut opts = opts(false);
    opts.proxy_var_name = None;
    let settings = render_fish_settings(HOME, &opts);
    assert_eq!(
        settings,
        r#"if test "$PATH[1]" != '/home/user/.pnpm'
  set -gx PATH '/home/user/.pnpm' $PATH
end"#,
    );
}

/// A login shell can move an inherited `$PNPM_HOME/bin` behind the system
/// paths before the rc file runs (pnpm/pnpm#16635).
#[cfg(unix)]
#[test]
fn posix_settings_move_the_dir_to_the_start_of_path() {
    let mut opts = opts(false);
    opts.proxy_var_sub_dir = Some("bin");
    let settings = render_posix_settings(HOME, &opts);
    let script = format!("{settings}\n{settings}\nprintf %s \"$PATH\"");
    for (inherited, expected) in [
        (
            "/usr/bin:/home/user/.pnpm/bin:/bin",
            "/home/user/.pnpm/bin:/usr/bin:/home/user/.pnpm/bin:/bin",
        ),
        ("/home/user/.pnpm/bin:/usr/bin", "/home/user/.pnpm/bin:/usr/bin"),
        ("/usr/bin", "/home/user/.pnpm/bin:/usr/bin"),
    ] {
        let output = std::process::Command::new("/bin/sh")
            .with_args(["-c", &script])
            .with_env("PATH", inherited)
            .output()
            .expect("run /bin/sh");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "inherited PATH {inherited}");
    }
}

/// `setup` replaces these blocks, written by earlier versions, without `--force`.
#[test]
fn anywhere_guard_renders_the_outdated_setup_blocks() {
    let mut opts = opts(false);
    opts.proxy_var_sub_dir = Some("bin");
    assert_eq!(
        render_posix_section(HOME, &opts, PathGuard::Anywhere, sh_quote),
        r#"export PNPM_HOME='/home/user/.pnpm'
case ":$PATH:" in
  *":$PNPM_HOME/bin:"*) ;;
  *) export PATH="$PNPM_HOME/bin:$PATH" ;;
esac"#,
    );
    assert_eq!(
        render_fish_section(HOME, &opts, PathGuard::Anywhere, fish_quote),
        r#"set -gx PNPM_HOME '/home/user/.pnpm'
if not string match -q -- "$PNPM_HOME/bin" $PATH
  set -gx PATH "$PNPM_HOME/bin" $PATH
end"#,
    );
}

/// pnpm v11 wrote the proxy value in double quotes.
#[test]
fn anywhere_guard_renders_the_v11_setup_blocks() {
    let mut opts = opts(false);
    opts.proxy_var_sub_dir = Some("bin");
    assert_eq!(
        render_posix_section(HOME, &opts, PathGuard::Anywhere, v11_quote),
        r#"export PNPM_HOME="/home/user/.pnpm"
case ":$PATH:" in
  *":$PNPM_HOME/bin:"*) ;;
  *) export PATH="$PNPM_HOME/bin:$PATH" ;;
esac"#,
    );
    assert_eq!(
        render_fish_section(HOME, &opts, PathGuard::Anywhere, v11_quote),
        r#"set -gx PNPM_HOME "/home/user/.pnpm"
if not string match -q -- "$PNPM_HOME/bin" $PATH
  set -gx PATH "$PNPM_HOME/bin" $PATH
end"#,
    );
}

#[test]
fn nu_settings_with_proxy_var_sub_dir() {
    let mut opts = opts(false);
    opts.proxy_var_sub_dir = Some("bin");
    let settings = render_nu_settings(HOME, &opts);
    assert_eq!(
        settings,
        r#"$env.PNPM_HOME = "/home/user/.pnpm"
$env.PATH = ($env.PATH | split row (char esep) | prepend ($env.PNPM_HOME | path join "bin") )"#,
    );
}

#[test]
fn nu_settings_appending_to_the_end_of_path() {
    let mut opts = opts(false);
    opts.proxy_var_name = None;
    opts.position = AddingPosition::End;
    let settings = render_nu_settings(HOME, &opts);
    assert_eq!(
        settings,
        r#"$env.PATH = ($env.PATH | split row (char esep) | append "/home/user/.pnpm" )"#,
    );
}

#[test]
fn nu_env_file_is_under_an_absolute_xdg_config_home() {
    let xdg_config_home = tempfile::tempdir().expect("create temp dir");
    for os in ["macos", "linux"] {
        let env_file = nu_env_file_path(
            os,
            Some(
                xdg_config_home
                    .path()
                    .to_str()
                    .expect("UTF-8 temp dir")
                    .to_string(),
            ),
            Some(PathBuf::from("/home/user")),
        );
        assert_eq!(env_file.unwrap(), xdg_config_home.path().join("nushell/env.nu"));
    }
}

#[test]
fn nu_env_file_is_under_the_platform_config_dir_without_a_usable_xdg_config_home() {
    for xdg_config_home in [None, Some(""), Some("relative/config")] {
        for (os, expected) in [
            ("macos", "/home/user/Library/Application Support/nushell/env.nu"),
            ("linux", "/home/user/.config/nushell/env.nu"),
        ] {
            let env_file = nu_env_file_path(
                os,
                xdg_config_home.map(Into::into),
                Some(PathBuf::from("/home/user")),
            );
            assert_eq!(env_file.unwrap(), Path::new(expected));
        }
    }
}

#[test]
fn nu_env_file_needs_a_home_dir_without_xdg_config_home() {
    let err = nu_env_file_path("macos", None, None).expect_err("no home dir to put env.nu under");
    dbg!(&err);
    assert!(matches!(err, PathExtenderError::NoHomeDir));
}

#[test]
fn setup_nu_shell_creates_the_env_file_and_then_skips_it() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let env_file = dir
        .path()
        .join("Application Support")
        .join("nushell")
        .join("env.nu");
    let opts = opts(false);

    let report = setup_nu_shell(env_file.clone(), Path::new(HOME), &opts).expect("setup nu");
    let config = report.config_file.expect("a config file is reported");
    assert_eq!(
        (config.path, config.change_type),
        (env_file.clone(), ConfigFileChangeType::Created),
    );
    let written = fs::read_to_string(&env_file).expect("read env.nu");
    eprintln!("written:\n{written}");
    assert_eq!(written, format!("{}\n", wrap_section("pnpm", &render_nu_settings(HOME, &opts))));

    let report = setup_nu_shell(env_file, Path::new(HOME), &opts).expect("setup nu again");
    assert_eq!(
        report.config_file.map(|config| config.change_type),
        Some(ConfigFileChangeType::Skipped),
    );
}

#[test]
fn pwsh_settings_with_proxy_var_sub_dir() {
    let mut opts = opts(false);
    opts.proxy_var_sub_dir = Some("bin");
    let settings = render_pwsh_settings(HOME, &opts);
    assert_eq!(
        settings,
        r#"$env:PNPM_HOME = '/home/user/.pnpm'
if (($env:PATH -split ':')[0] -cne "$env:PNPM_HOME/bin") {
  $env:PATH = "$env:PNPM_HOME/bin" + ':' + $env:PATH
}"#,
    );
}

#[test]
fn pwsh_settings_appending_to_the_end_of_path() {
    let mut opts = opts(false);
    opts.proxy_var_name = None;
    opts.position = AddingPosition::End;
    let settings = render_pwsh_settings("/home/o'neil/$(Write-Error injected)", &opts);
    assert_eq!(
        settings,
        r"if (($env:PATH -split ':')[-1] -cne '/home/o''neil/$(Write-Error injected)') {
  $env:PATH = $env:PATH + ':' + '/home/o''neil/$(Write-Error injected)'
}",
    );
}

#[test]
fn pwsh_profile_is_under_xdg_config_home_when_set() {
    let profile = profile_path(Some("/xdg".into()), Some(PathBuf::from("/home/user")));
    assert_eq!(profile.unwrap(), Path::new("/xdg/powershell/profile.ps1"));
}

#[test]
fn pwsh_profile_is_under_dot_config_when_xdg_config_home_is_unset_or_empty() {
    for xdg_config_home in [None, Some("".into())] {
        let profile = profile_path(xdg_config_home, Some(PathBuf::from("/home/user")));
        assert_eq!(profile.unwrap(), Path::new("/home/user/.config/powershell/profile.ps1"));
    }
}

#[test]
fn pwsh_profile_needs_a_home_dir_without_xdg_config_home() {
    let err = profile_path(None, None).expect_err("no home dir to put the profile under");
    assert!(matches!(err, PathExtenderError::NoHomeDir));
}

#[test]
fn setup_pwsh_shell_creates_the_profile_and_then_skips_it() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let profile = dir
        .path()
        .join("powershell")
        .join("profile.ps1");
    let mut opts = opts(false);
    opts.proxy_var_sub_dir = Some("bin");

    let report = setup_pwsh_shell(profile.clone(), Path::new(HOME), &opts).expect("setup pwsh");
    assert_eq!(
        report.config_file.map(|config| config.change_type),
        Some(ConfigFileChangeType::Created),
    );
    let written = fs::read_to_string(&profile).expect("read profile");
    assert_eq!(written, format!("{}\n", wrap_section("pnpm", &render_pwsh_settings(HOME, &opts))));

    let report = setup_pwsh_shell(profile, Path::new(HOME), &opts).expect("setup pwsh again");
    assert_eq!(
        report.config_file.map(|config| config.change_type),
        Some(ConfigFileChangeType::Skipped),
    );
}

#[test]
fn proxy_value_is_single_quote_escaped_against_injection() {
    // A command-substitution payload and an embedded single quote must end
    // up inside a single-quoted literal (the `'` escaped as `'\''`), so the
    // shell never expands `$(...)` when the rc file is sourced.
    let settings = render_posix_settings("/home/u/$(touch pwned)/it's", &opts(false));
    let first_line = settings.lines().next();
    assert_eq!(first_line, Some(r"export PNPM_HOME='/home/u/$(touch pwned)/it'\''s'"));
}

#[test]
fn rejects_pnpm_home_with_a_path_separator() {
    // A `:` in PNPM_HOME would split the rendered POSIX PATH into extra
    // entries, so it is rejected before any rc file is touched.
    let err = add_dir_to_posix_env_path(Path::new("/home/pnpm:/tmp/evil"), &opts(false))
        .expect_err("a colon in PNPM_HOME must be rejected");
    assert!(matches!(err, PathExtenderError::UnsafePnpmHome { character: ':', .. }));
}

#[test]
fn create_config_file_when_it_does_not_exist() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join("sub").join(".bashrc");
    let content = wrap_section("pnpm", "export FOO=1");

    let (change_type, old_settings) =
        update_shell_config(&config_file, &content, &[], &opts(false))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Created);
    assert_eq!(old_settings, "");
    let written = fs::read_to_string(&config_file).expect("read config file");
    assert_eq!(written, "# pnpm\nexport FOO=1\n# pnpm end\n");
}

#[test]
fn append_to_an_existing_config_file() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".bashrc");
    fs::write(&config_file, "").expect("write empty config file");
    let content = wrap_section("pnpm", "export FOO=1");

    let (change_type, old_settings) =
        update_shell_config(&config_file, &content, &[], &opts(false))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Appended);
    assert_eq!(old_settings, "");
    let written = fs::read_to_string(&config_file).expect("read config file");
    assert_eq!(written, "\n# pnpm\nexport FOO=1\n# pnpm end\n");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn setup_needs_no_directory_listing_for_a_known_config_name() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join(".bashrc");
    let content = wrap_section("pnpm", "export BAR=2");
    let update = || update_shell_config(&config_file, &content, &[], &opts(false));
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o300)).unwrap();
    let created = update();
    fs::write(&config_file, "export FOO=1").unwrap();
    let appended = update();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(created.unwrap().0, ConfigFileChangeType::Created);
    assert_eq!(appended.unwrap().0, ConfigFileChangeType::Appended);
    assert_eq!(fs::read_to_string(config_file).unwrap(), format!("export FOO=1\n{content}\n"));
}

#[cfg(target_os = "macos")]
#[test]
fn setup_leaves_a_config_intact_when_the_update_would_inherit_an_acl() {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join(".bashrc");
    fs::write(&config_file, "original").unwrap();
    let status = std::process::Command::new("/bin/chmod")
        .with_args(["+a", "everyone allow read,file_inherit,only_inherit"])
        .with_arg(dir.path())
        .status()
        .unwrap();
    assert!(status.success(), "{status}");

    let content = wrap_section("pnpm", "export BAR=2");
    let error = update_shell_config(&config_file, &content, &[], &opts(false)).unwrap_err();
    let PathExtenderError::ShellConfig { path, error } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(path, config_file);
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read_to_string(config_file).unwrap(), "original");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn appending_preserves_owner_only_permissions() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join(".bashrc");
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&config_file, "export FOO=1\n").unwrap();
    fs::set_permissions(&config_file, fs::Permissions::from_mode(0o600)).unwrap();

    let content = wrap_section("pnpm", "export BAR=2");
    update_shell_config(&config_file, &content, &[], &opts(false)).unwrap();

    assert_eq!(
        fs::metadata(&config_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600,
    );
    assert_eq!(fs::read_to_string(config_file).unwrap(), format!("export FOO=1\n\n{content}\n"));
}

#[cfg(unix)]
#[test]
fn replacing_a_section_preserves_the_symlink_and_target_mode() {
    use std::os::unix::fs::{
        PermissionsExt as _,
        symlink,
    };

    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join(".zshrc");
    let target = dir.path().join("dotfiles/zshrc");
    fs::create_dir(dir.path().join("dotfiles")).unwrap();
    fs::write(&target, "before\n# pnpm\nexport FOO=old\n# pnpm end\nafter\n").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    symlink("dotfiles/zshrc", &config_file).unwrap();

    let content = wrap_section("pnpm", "export FOO=new");
    let (change, _) = update_shell_config(&config_file, &content, &[], &opts(true)).unwrap();

    assert_eq!(change, ConfigFileChangeType::Modified);
    assert_eq!(fs::read_link(&config_file).unwrap(), Path::new("dotfiles/zshrc"));
    assert_eq!(
        fs::metadata(&target)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o640,
    );
    assert_eq!(fs::read_to_string(target).unwrap(), format!("before\n{content}\nafter\n"));
}

#[cfg(unix)]
#[test]
fn setup_refuses_a_config_link_to_a_fifo_without_waiting_for_a_writer() {
    use std::os::unix::fs::FileTypeExt as _;

    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join(".bashrc");
    let target = dir.path().join("pipe");
    pnpm_ffi_fs::create_fifo(&target, pnpm_ffi_fs::FileMode::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&target, &config_file).unwrap();

    let content = wrap_section("pnpm", "export FOO=1");
    update_shell_config(&config_file, &content, &[], &opts(true)).unwrap_err();

    assert_eq!(fs::read_link(config_file).unwrap(), target);
    let file_type = target.metadata().unwrap().file_type();
    assert!(file_type.is_fifo(), "{file_type:?}");
}

#[cfg(unix)]
#[test]
fn setup_leaves_a_dangling_config_link_intact() {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join(".bashrc");
    let target = dir.path().join("missing");
    std::os::unix::fs::symlink(&target, &config_file).unwrap();

    let content = wrap_section("pnpm", "export FOO=1");
    let error = update_shell_config(&config_file, &content, &[], &opts(true)).unwrap_err();
    let PathExtenderError::ShellConfig { path, error } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(path, config_file);
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(fs::read_link(config_file).unwrap(), target);
    assert!(!target.try_exists().unwrap());
}

#[test]
fn skip_when_the_config_is_already_present() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".bashrc");
    let content = wrap_section("pnpm", "export FOO=1");
    fs::write(&config_file, format!("\n{content}\n")).expect("write config file");

    let (change_type, old_settings) =
        update_shell_config(&config_file, &content, &[], &opts(false))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Skipped);
    assert_eq!(old_settings, "export FOO=1");
}

#[test]
fn fail_when_the_section_differs_and_overwrite_is_off() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".bashrc");
    let existing = wrap_section("pnpm", "export FOO=old");
    fs::write(&config_file, format!("\n{existing}\n")).expect("write config file");
    let content = wrap_section("pnpm", "export FOO=new");

    let err = update_shell_config(&config_file, &content, &[], &opts(false))
        .expect_err("differing section without --force must error");
    assert!(matches!(err, PathExtenderError::BadShellSection { .. }));
    // The original content is left untouched.
    let written = fs::read_to_string(&config_file).expect("read config file");
    assert_eq!(written, format!("\n{existing}\n"));
}

#[test]
fn replace_when_the_section_differs_and_overwrite_is_on() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".bashrc");
    let existing = wrap_section("pnpm", "export FOO=old");
    fs::write(&config_file, format!("before\n{existing}\nafter\n")).expect("write config file");
    let content = wrap_section("pnpm", "export FOO=new");

    let (change_type, old_settings) =
        update_shell_config(&config_file, &content, &[], &opts(true)).expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Modified);
    assert_eq!(old_settings, "export FOO=old");
    let written = fs::read_to_string(&config_file).expect("read config file");
    assert_eq!(written, format!("before\n{content}\nafter\n"));
}

#[test]
fn replace_the_outdated_section_without_overwrite() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".bashrc");
    let existing = wrap_section("pnpm", "export FOO=old");
    fs::write(&config_file, format!("before\n{existing}\nafter\n")).expect("write config file");
    let content = wrap_section("pnpm", "export FOO=new");

    let (change_type, old_settings) =
        update_shell_config(&config_file, &content, std::slice::from_ref(&existing), &opts(false))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Modified);
    assert_eq!(old_settings, "export FOO=old");
    let written = fs::read_to_string(&config_file).expect("read config file");
    assert_eq!(written, format!("before\n{content}\nafter\n"));
}

#[test]
fn find_section_extracts_the_inner_settings() {
    let content = "head\n# pnpm\nbody line 1\nbody line 2\n# pnpm end\ntail";
    let (range, inner) = find_section(content, "pnpm").expect("section is present");
    assert_eq!(inner, "body line 1\nbody line 2");
    assert_eq!(&content[range], "# pnpm\nbody line 1\nbody line 2\n# pnpm end");
}

#[test]
fn find_section_absent_returns_none() {
    assert!(find_section("no markers here", "pnpm").is_none());
}

#[test]
fn replace_section_swaps_the_block() {
    let content = "a\n# pnpm\nold\n# pnpm end\nb";
    let replaced = replace_section(content, "# pnpm\nnew\n# pnpm end", "pnpm");
    assert_eq!(replaced, "a\n# pnpm\nnew\n# pnpm end\nb");
}

#[test]
fn update_shell_config_preserves_surrounding_aliases_and_nvm_lines() {
    // Regression test for pnpm/pnpm#7067:
    // A comment `# pnpm` preceding aliases or other configurations must not be
    // treated as the start of the section and cause preceding lines to be wiped.
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".zshrc");

    let initial = r#"# pnpm
# https://pnpm.io/installation#using-a-shorter-alias
alias p="pnpm"
alias px="pnpm dlx"
alias s='pnpm create svelte@latest'
alias pi='pnpm install'
alias pa='pnpm add'

export NVM_DIR="$([ -z "${XDG_CONFIG_HOME-}" ] && printf %s "${HOME}/.nvm" || printf %s "${XDG_CONFIG_HOME}/nvm")"
[ -s "$NVM_DIR/nvm.sh" ] && \. "$NVM_DIR/nvm.sh"

# pnpm
export PNPM_HOME="/home/user/.old_pnpm"
case ":$PATH:" in
  *":$PNPM_HOME:"*) ;;
  *) export PATH="$PNPM_HOME:$PATH" ;;
esac
# pnpm end
"#;
    fs::write(&config_file, initial).expect("write initial config");

    let new_section = wrap_section(
        "pnpm",
        r#"export PNPM_HOME="/home/user/.new_pnpm"
case ":$PATH:" in
  *":$PNPM_HOME:"*) ;;
  *) export PATH="$PNPM_HOME:$PATH" ;;
esac"#,
    );

    let (change_type, old_settings) =
        update_shell_config(&config_file, &new_section, &[], &opts(true))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Modified);
    assert_eq!(
        old_settings,
        r#"export PNPM_HOME="/home/user/.old_pnpm"
case ":$PATH:" in
  *":$PNPM_HOME:"*) ;;
  *) export PATH="$PNPM_HOME:$PATH" ;;
esac"#,
    );

    let written = fs::read_to_string(&config_file).expect("read updated config");
    let preamble = r#"# pnpm
# https://pnpm.io/installation#using-a-shorter-alias
alias p="pnpm"
alias px="pnpm dlx"
alias s='pnpm create svelte@latest'
alias pi='pnpm install'
alias pa='pnpm add'

export NVM_DIR="$([ -z "${XDG_CONFIG_HOME-}" ] && printf %s "${HOME}/.nvm" || printf %s "${XDG_CONFIG_HOME}/nvm")"
[ -s "$NVM_DIR/nvm.sh" ] && \. "$NVM_DIR/nvm.sh"

"#;
    let expected = format!("{preamble}{new_section}\n");
    assert_eq!(written, expected);
}

#[test]
fn update_shell_config_appends_when_only_comment_present() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".zshrc");

    let initial = "# pnpm\nalias p=\"pnpm\"\n";
    fs::write(&config_file, initial).expect("write initial config");

    let new_section = wrap_section("pnpm", "export FOO=1");
    let (change_type, old_settings) =
        update_shell_config(&config_file, &new_section, &[], &opts(false))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Appended);
    assert_eq!(old_settings, "");

    let written = fs::read_to_string(&config_file).expect("read updated config");
    assert_eq!(written, format!("{initial}\n{new_section}\n"));
}

#[test]
fn update_shell_config_selects_path_section_when_multiple_sections_exist() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".zshrc");

    let alias_block = wrap_section("pnpm", "alias p=pnpm");
    let old_env_block = wrap_section("pnpm", "export PNPM_HOME=/old\nexport PATH=$PNPM_HOME:$PATH");
    let initial = format!("{alias_block}\n\nexport OTHER=1\n\n{old_env_block}\n");
    fs::write(&config_file, &initial).expect("write initial config");

    let new_env_block = wrap_section("pnpm", "export PNPM_HOME=/new\nexport PATH=$PNPM_HOME:$PATH");
    let (change_type, old_settings) =
        update_shell_config(&config_file, &new_env_block, &[], &opts(true))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Modified);
    assert_eq!(old_settings, "export PNPM_HOME=/old\nexport PATH=$PNPM_HOME:$PATH");

    let written = fs::read_to_string(&config_file).expect("read updated config");
    assert_eq!(written, format!("{alias_block}\n\nexport OTHER=1\n\n{new_env_block}\n"));
}

#[test]
fn update_shell_config_prioritizes_path_block_over_later_block_mentioning_pnpm() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".zshrc");

    let old_env_block = wrap_section("pnpm", "export PNPM_HOME=/old\nexport PATH=$PNPM_HOME:$PATH");
    let alias_block = wrap_section("pnpm", "# PNPM aliases\nalias p=pnpm");
    let initial = format!("{old_env_block}\n\nexport OTHER=1\n\n{alias_block}\n");
    fs::write(&config_file, &initial).expect("write initial config");

    let new_env_block = wrap_section("pnpm", "export PNPM_HOME=/new\nexport PATH=$PNPM_HOME:$PATH");
    let (change_type, old_settings) =
        update_shell_config(&config_file, &new_env_block, &[], &opts(true))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Modified);
    assert_eq!(old_settings, "export PNPM_HOME=/old\nexport PATH=$PNPM_HOME:$PATH");

    let written = fs::read_to_string(&config_file).expect("read updated config");
    assert_eq!(written, format!("{new_env_block}\n\nexport OTHER=1\n\n{alias_block}\n"));
}

#[test]
fn update_shell_config_prioritizes_generated_env_block_over_later_custom_path_block() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".zshrc");

    let generated_env_block =
        wrap_section("pnpm", "export PNPM_HOME=/old\nexport PATH=$PNPM_HOME:$PATH");
    let custom_path_block = wrap_section("pnpm", "export PATH=/custom/bin:$PATH");
    let initial = format!("{generated_env_block}\n\nexport OTHER=1\n\n{custom_path_block}\n");
    fs::write(&config_file, &initial).expect("write initial config");

    let new_env_block = wrap_section("pnpm", "export PNPM_HOME=/new\nexport PATH=$PNPM_HOME:$PATH");
    let (change_type, old_settings) =
        update_shell_config(&config_file, &new_env_block, &[], &opts(true))
            .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Modified);
    assert_eq!(old_settings, "export PNPM_HOME=/old\nexport PATH=$PNPM_HOME:$PATH");

    let written = fs::read_to_string(&config_file).expect("read updated config");
    assert_eq!(written, format!("{new_env_block}\n\nexport OTHER=1\n\n{custom_path_block}\n"));
}

#[test]
fn update_shell_config_ignores_comments_mentioning_pnpm_home_and_path() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".zshrc");

    let generated_env_block =
        wrap_section("pnpm", "export PNPM_HOME=/old\nexport PATH=$PNPM_HOME:$PATH");
    let custom_block =
        wrap_section("pnpm", "# Keep PNPM_HOME and PATH customizations\nalias pn=pnpm");
    fs::write(&config_file, format!("{generated_env_block}\n\n{custom_block}\n"))
        .expect("write initial config");

    let new_env_block = wrap_section("pnpm", "export PNPM_HOME=/new\nexport PATH=$PNPM_HOME:$PATH");
    let (_, old_settings) = update_shell_config(&config_file, &new_env_block, &[], &opts(true))
        .expect("update shell config");

    assert_eq!(old_settings, "export PNPM_HOME=/old\nexport PATH=$PNPM_HOME:$PATH");
    let written = fs::read_to_string(&config_file).expect("read updated config");
    assert_eq!(written, format!("{new_env_block}\n\n{custom_block}\n"));
}

#[test]
fn update_shell_config_skips_an_equivalent_crlf_section() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_file = dir.path().join(".zshrc");

    let lf_block =
        wrap_section("pnpm", "export PNPM_HOME=/home/user/.pnpm\nexport PATH=$PNPM_HOME:$PATH");
    fs::write(&config_file, lf_block.replace('\n', "\r\n")).expect("write initial config");

    let (change_type, _) = update_shell_config(&config_file, &lf_block, &[], &opts(false))
        .expect("update shell config");

    assert_eq!(change_type, ConfigFileChangeType::Skipped);
}
