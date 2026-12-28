//! Extend the `PATH` (and a proxy variable like `PNPM_HOME`) by editing the
//! current POSIX shell's rc file.
//!
//! The shell is inferred from the environment, the settings block for that
//! shell is rendered, and a `# <section>` ... `# <section> end` block is
//! created in / appended to / replaced in the rc file.

use super::{
    AddDirToEnvPathOpts,
    AddingPosition,
    ConfigFileChangeType,
    ConfigReport,
    PathExtenderError,
    PathExtenderReport,
};
use pnpm_text_section::{
    find_sections,
    wrap_section,
};
use std::{
    ffi::OsString,
    fs,
    path::{
        Path,
        PathBuf,
    },
};

pub(super) fn add_dir_to_posix_env_path(
    dir: &Path,
    opts: &AddDirToEnvPathOpts,
) -> Result<PathExtenderReport, PathExtenderError> {
    // Defense in depth: `handler` validates before any side effect, but
    // re-check here so the renderers never see a `:` that single-quote
    // escaping cannot neutralize (it would still split the colon-delimited
    // `PATH` once `$PNPM_HOME/bin` expands).
    super::validate_posix_pnpm_home(dir)?;
    let current_shell = detect_current_shell();
    update_shell(current_shell.as_deref(), dir, opts)
}

/// The block `setup` writes to the config file of `shell`, or `None` for a shell
/// it does not write to.
pub(in crate::cli_args::setup) fn render_shell_settings(
    shell: &str,
    dir: &Path,
    opts: &AddDirToEnvPathOpts,
) -> Option<String> {
    let dir = dir.to_string_lossy();
    match shell {
        "bash" | "zsh" | "ksh" | "dash" | "sh" => Some(render_posix_settings(&dir, opts)),
        "fish" => Some(render_fish_settings(&dir, opts)),
        "nu" => Some(render_nu_settings(&dir, opts)),
        "pwsh" => Some(pwsh::render_pwsh_settings(&dir, opts)),
        _ => None,
    }
}

/// A shell-specific version variable or a fish that started this process wins,
/// then the basename of `$SHELL`.
pub(in crate::cli_args::setup) fn detect_current_shell() -> Option<String> {
    if std::env::var_os("ZSH_VERSION").is_some() {
        return Some("zsh".to_string());
    }
    if std::env::var_os("BASH_VERSION").is_some() {
        return Some("bash".to_string());
    }
    // Ahead of `NU_VERSION`, which a fish started from Nushell inherits.
    if std::env::var_os("FISH_VERSION").is_some() || is_launched_from_fish() {
        return Some("fish".to_string());
    }
    if std::env::var_os("NU_VERSION").is_some() {
        return Some("nu".to_string());
    }
    let shell = std::env::var("SHELL").ok()?;
    Path::new(&shell)
        .file_name()
        .map(std::ffi::OsStr::to_string_lossy)
        .map(std::borrow::Cow::into_owned)
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
fn is_launched_from_fish() -> bool {
    launching_shell::is_fish_or_launched_from_it(std::os::unix::process::parent_id())
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
fn is_launched_from_fish() -> bool {
    false
}

fn update_shell(
    current_shell: Option<&str>,
    pnpm_home_dir: &Path,
    opts: &AddDirToEnvPathOpts,
) -> Result<PathExtenderReport, PathExtenderError> {
    match current_shell {
        Some(shell @ ("bash" | "zsh" | "ksh" | "dash" | "sh")) => {
            setup_shell(shell, pnpm_home_dir, opts)
        }
        Some("fish") => {
            let config_home =
                xdg_config_home(std::env::var_os("XDG_CONFIG_HOME"), pnpm_config::home_dir())?;
            setup_fish_shell(config_home.join("fish/config.fish"), pnpm_home_dir, opts)
        }
        Some("nu") => {
            let env_file = nu_env_file_path(
                std::env::consts::OS,
                std::env::var("XDG_CONFIG_HOME").ok(),
                pnpm_config::home_dir(),
            )?;
            setup_nu_shell(env_file, pnpm_home_dir, opts)
        }
        Some("pwsh") => {
            let profile =
                pwsh::profile_path(std::env::var_os("XDG_CONFIG_HOME"), pnpm_config::home_dir())?;
            pwsh::setup_pwsh_shell(profile, pnpm_home_dir, opts)
        }
        Some(other) => Err(PathExtenderError::UnsupportedShell { shell: other.to_string() }),
        None => Err(PathExtenderError::UnknownShell),
    }
}

fn setup_shell(
    shell: &str,
    dir: &Path,
    opts: &AddDirToEnvPathOpts,
) -> Result<PathExtenderReport, PathExtenderError> {
    let config_file = get_config_file_path(shell)?;
    let dir = dir.to_string_lossy();
    let new_settings = render_posix_settings(&dir, opts);
    let content = wrap_section(opts.config_section_name, &new_settings);
    let outdated = [sh_quote, v11_quote].map(|quote_value| {
        let settings = render_posix_section(&dir, opts, PathGuard::Anywhere, quote_value);
        wrap_section(opts.config_section_name, &settings)
    });
    let (change_type, old_settings) = update_shell_config(&config_file, &content, &outdated, opts)?;
    Ok(PathExtenderReport {
        config_file: Some(ConfigReport { path: config_file, change_type }),
        old_settings,
        new_settings,
    })
}

/// Which existing `PATH` entry makes the rendered block skip adding `dir`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathGuard {
    /// `dir` is already at the adding position. A login shell can reorder an
    /// inherited `PATH` before the rc file runs (macOS `path_helper`), so
    /// `dir` being present elsewhere is not enough for [`AddingPosition::Start`].
    Positioned,
    /// `dir` is anywhere in `PATH`. Earlier pnpm versions rendered this guard;
    /// `setup` replaces a block rendered with it without `--force`.
    Anywhere,
}

/// The `# <section>` body for a POSIX `sh`-family shell. Pure so the
/// rendering can be unit-tested without touching the filesystem.
///
/// `dir` is single-quote escaped before it is interpolated into the shell
/// code. This hardens beyond pnpm's `@pnpm/os.env.path-extender`, which
/// interpolates the directory into double quotes, where a value containing
/// `$(...)` / backticks would execute when the rc file is sourced.
fn render_posix_settings(dir: &str, opts: &AddDirToEnvPathOpts) -> String {
    render_posix_section(dir, opts, PathGuard::Positioned, sh_quote)
}

/// `quote_value` quotes the proxy variable's value.
fn render_posix_section(
    dir: &str,
    opts: &AddDirToEnvPathOpts,
    guard: PathGuard,
    quote_value: fn(&str) -> String,
) -> String {
    if let Some(proxy) = opts.proxy_var_name {
        let path_ref = match opts.proxy_var_sub_dir {
            Some(sub_dir) => format!("${proxy}/{sub_dir}"),
            None => format!("${proxy}"),
        };
        format!(
            "export {proxy}={value}\ncase \":$PATH:\" in\n  {pattern}) ;;\n  *) export PATH=\"{path_value}\" ;;\nesac",
            value = quote_value(dir),
            pattern = create_case_pattern(opts.position, guard, &format!(r#"":{path_ref}:""#)),
            path_value = create_path_value(opts.position, &path_ref),
        )
    } else {
        let quoted = sh_quote(dir);
        format!(
            "case \":$PATH:\" in\n  {pattern}) ;;\n  *) export PATH={path_value} ;;\nesac",
            pattern = create_case_pattern(opts.position, guard, &format!(r#"":"{quoted}":""#)),
            path_value = create_path_value(opts.position, &quoted),
        )
    }
}

/// The `case ":$PATH:"` pattern that matches when `entry` (the quoted
/// `":<dir>:"`) needs no adding.
fn create_case_pattern(position: AddingPosition, guard: PathGuard, entry: &str) -> String {
    match (guard, position) {
        (PathGuard::Positioned, AddingPosition::Start) => format!("{entry}*"),
        (PathGuard::Positioned, AddingPosition::End) => format!("*{entry}"),
        (PathGuard::Anywhere, _) => format!("*{entry}*"),
    }
}

/// Wrap `value` in double quotes without escaping, as pnpm v11 writes the
/// proxy value. Only used to recognize a block pnpm v11 wrote.
fn v11_quote(value: &str) -> String {
    format!(r#""{value}""#)
}

/// Wrap `value` in single quotes, escaping any embedded single quote as
/// `'\''`, so the POSIX shell treats it as a literal with no expansion.
pub(in crate::cli_args::setup) fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

fn create_path_value(position: AddingPosition, dir: &str) -> String {
    match position {
        AddingPosition::Start => format!("{dir}:$PATH"),
        AddingPosition::End => format!("$PATH:{dir}"),
    }
}

fn get_config_file_path(shell: &str) -> Result<PathBuf, PathExtenderError> {
    match shell {
        "zsh" => Ok(zdotdir_or_home()?.join(".zshrc")),
        "dash" | "sh" => match std::env::var("ENV")
            .ok()
            .filter(|env| !env.is_empty())
        {
            Some(env) => Ok(PathBuf::from(env)),
            None => Err(PathExtenderError::NoShellConfig { shell: shell.to_string() }),
        },
        _ => Ok(home_dir()?.join(format!(".{shell}rc"))),
    }
}

/// The directory fish and pwsh look for their own config directory in:
/// `$XDG_CONFIG_HOME`, or `~/.config` when that is unset or empty.
fn xdg_config_home(
    xdg_config_home: Option<OsString>,
    home_dir: Option<PathBuf>,
) -> Result<PathBuf, PathExtenderError> {
    match xdg_config_home.filter(|dir| !dir.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(home_dir.ok_or(PathExtenderError::NoHomeDir)?.join(".config")),
    }
}

fn setup_fish_shell(
    config_file: PathBuf,
    dir: &Path,
    opts: &AddDirToEnvPathOpts,
) -> Result<PathExtenderReport, PathExtenderError> {
    let dir = dir.to_string_lossy();
    let new_settings = render_fish_settings(&dir, opts);
    let content = wrap_section(opts.config_section_name, &new_settings);
    let outdated = [fish_quote, v11_quote].map(|quote_value| {
        let settings = render_fish_section(&dir, opts, PathGuard::Anywhere, quote_value);
        wrap_section(opts.config_section_name, &settings)
    });
    let (change_type, old_settings) = update_shell_config(&config_file, &content, &outdated, opts)?;
    Ok(PathExtenderReport {
        config_file: Some(ConfigReport { path: config_file, change_type }),
        old_settings,
        new_settings,
    })
}

fn render_fish_settings(dir: &str, opts: &AddDirToEnvPathOpts) -> String {
    render_fish_section(dir, opts, PathGuard::Positioned, fish_quote)
}

/// `quote_value` quotes the proxy variable's value.
fn render_fish_section(
    dir: &str,
    opts: &AddDirToEnvPathOpts,
    guard: PathGuard,
    quote_value: fn(&str) -> String,
) -> String {
    if let Some(proxy) = opts.proxy_var_name {
        let path_ref = match opts.proxy_var_sub_dir {
            Some(sub_dir) => format!("${proxy}/{sub_dir}"),
            None => format!("${proxy}"),
        };
        let quoted_ref = format!(r#""{path_ref}""#);
        // The `Anywhere` block left a bare `$PROXY` unquoted.
        let entry = match (guard, opts.proxy_var_sub_dir) {
            (PathGuard::Anywhere, None) => &path_ref,
            _ => &quoted_ref,
        };
        let condition = create_fish_condition(opts.position, guard, entry);
        format!(
            "set -gx {proxy} {value}\nif {condition}\n  set -gx PATH {path_value}\nend",
            value = quote_value(dir),
            path_value = create_fish_path_value(opts.position, &quoted_ref),
        )
    } else {
        let quoted = fish_quote(dir);
        format!(
            "if {condition}\n  set -gx PATH {path_value}\nend",
            condition = create_fish_condition(opts.position, guard, &quoted),
            path_value = create_fish_path_value(opts.position, &quoted),
        )
    }
}

/// The fish condition that holds when `entry` (a quoted directory) still
/// needs adding.
fn create_fish_condition(position: AddingPosition, guard: PathGuard, entry: &str) -> String {
    match (guard, position) {
        (PathGuard::Positioned, AddingPosition::Start) => format!(r#"test "$PATH[1]" != {entry}"#),
        (PathGuard::Positioned, AddingPosition::End) => format!(r#"test "$PATH[-1]" != {entry}"#),
        (PathGuard::Anywhere, _) => format!("not string match -q -- {entry} $PATH"),
    }
}

/// Wrap `value` in fish single quotes, escaping `\` and `'` (the only two
/// characters fish recognizes inside single quotes), so fish treats it as a
/// literal with no expansion.
pub(super) fn fish_quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', r"\\").replace('\'', r"\'"))
}

/// Build the fish `PATH` list value from a pre-quoted `entry` (a
/// double-quoted variable reference for the proxy case, or a single-quoted
/// literal directory for the no-proxy case).
fn create_fish_path_value(position: AddingPosition, entry: &str) -> String {
    match position {
        AddingPosition::Start => format!("{entry} $PATH"),
        AddingPosition::End => format!("$PATH {entry}"),
    }
}

/// The `env.nu` Nushell loads by default on `os`, a [`std::env::consts::OS`]
/// string. Nushell ignores an `XDG_CONFIG_HOME` that is not an absolute path.
fn nu_env_file_path(
    os: &str,
    xdg_config_home: Option<String>,
    home_dir: Option<PathBuf>,
) -> Result<PathBuf, PathExtenderError> {
    let xdg_config_home = xdg_config_home.map(PathBuf::from).filter(|dir| dir.is_absolute());
    let config_home = match xdg_config_home {
        Some(dir) => dir,
        None => home_dir
            .ok_or(PathExtenderError::NoHomeDir)?
            .join(if os == "macos" { "Library/Application Support" } else { ".config" }),
    };
    Ok(config_home.join("nushell/env.nu"))
}

fn setup_nu_shell(
    config_file: PathBuf,
    dir: &Path,
    opts: &AddDirToEnvPathOpts,
) -> Result<PathExtenderReport, PathExtenderError> {
    let new_settings = render_nu_settings(&dir.to_string_lossy(), opts);
    let content = wrap_section(opts.config_section_name, &new_settings);
    let (change_type, old_settings) = update_shell_config(&config_file, &content, &[], opts)?;
    Ok(PathExtenderReport {
        config_file: Some(ConfigReport { path: config_file, change_type }),
        old_settings,
        new_settings,
    })
}

fn render_nu_settings(dir: &str, opts: &AddDirToEnvPathOpts) -> String {
    let adding_command = match opts.position {
        AddingPosition::Start => "prepend",
        AddingPosition::End => "append",
    };
    let (prefix, path_ref) = match opts.proxy_var_name {
        Some(proxy) => {
            let path_ref = match opts.proxy_var_sub_dir {
                Some(sub_dir) => format!(r#"($env.{proxy} | path join "{sub_dir}")"#),
                None => format!("$env.{proxy}"),
            };
            (format!("$env.{proxy} = {value}\n", value = nu_quote(dir)), path_ref)
        }
        None => (String::new(), nu_quote(dir)),
    };
    // Built piecewise rather than with one long `format!`: the PATH line
    // exceeds the line-width limit, which would force a multi-line macro
    // invocation that conflicts with the no-trailing-comma rule for
    // argument-less `format!`s.
    let mut settings = prefix;
    settings.push_str("$env.PATH = ($env.PATH | split row (char esep) | ");
    settings.push_str(adding_command);
    settings.push(' ');
    settings.push_str(&path_ref);
    settings.push_str(" )");
    settings
}

/// Wrap `value` in nushell double quotes, escaping `\` and `"`. nushell does
/// not perform command substitution or variable interpolation inside a plain
/// double-quoted string (only `$"..."` interpolates), so the result is a
/// literal with no expansion.
pub(super) fn nu_quote(value: &str) -> String {
    format!(r#""{}""#, value.replace('\\', r"\\").replace('"', r#"\""#))
}

/// Write `new_content` into the `# <section>` block of `config_file`. An
/// existing block that differs is replaced only with `opts.overwrite` or when
/// it equals one of `outdated`, the blocks earlier pnpm versions rendered.
fn update_shell_config(
    config_file: &Path,
    new_content: &str,
    outdated: &[String],
    opts: &AddDirToEnvPathOpts,
) -> Result<(ConfigFileChangeType, String), PathExtenderError> {
    if !config_file.exists() {
        if let Some(parent) = config_file.parent() {
            fs::create_dir_all(parent)?;
        }
        write_config(config_file, &format!("{new_content}\n"))?;
        return Ok((ConfigFileChangeType::Created, String::new()));
    }
    let config_content = fs::read_to_string(config_file)?;
    let Some((matched_range, old_settings)) =
        find_section(&config_content, opts.config_section_name)
    else {
        write_config(config_file, &format!("{config_content}\n{new_content}\n"))?;
        return Ok((ConfigFileChangeType::Appended, String::new()));
    };
    let current = config_content[matched_range].replace("\r\n", "\n");
    if current != new_content {
        if !opts.overwrite && !outdated.contains(&current) {
            return Err(PathExtenderError::BadShellSection {
                config_file: config_file.to_path_buf(),
                config_section_name: opts.config_section_name.to_string(),
            });
        }
        let new_config_content =
            replace_section(&config_content, new_content, opts.config_section_name);
        write_config(config_file, &new_config_content)?;
        return Ok((ConfigFileChangeType::Modified, old_settings));
    }
    Ok((ConfigFileChangeType::Skipped, old_settings))
}

/// Overwrite the rc file crash-safely via [`pnpm_fs::ensure_file`], the
/// repo's hardened atomic writer: it writes through a unique sibling temp
/// file opened with `O_CREAT|O_EXCL` (so it never follows a pre-seeded
/// symlink or truncates an attacker-planted path) and renames it over the
/// target.
fn write_config(path: &Path, content: &str) -> Result<(), PathExtenderError> {
    pnpm_fs::ensure_file(path, content.as_bytes(), None)?;
    Ok(())
}

fn select_section(
    mut sections: Vec<(std::ops::Range<usize>, String)>,
    section: &str,
) -> Option<(std::ops::Range<usize>, String)> {
    if sections.len() <= 1 {
        return sections.pop();
    }
    let home_var = format!("{}_HOME", section.to_uppercase());
    let settings: Vec<String> = sections
        .iter()
        .map(|(_, inner)| strip_comments(inner))
        .collect();
    let predicates: [&dyn Fn(&str) -> bool; 3] = [
        &|text| text.contains("PATH") && text.contains(&home_var),
        &|text| text.contains(&home_var),
        &|text| text.contains("PATH"),
    ];
    for predicate in predicates {
        if let Some(idx) = settings.iter().rposition(|text| predicate(text)) {
            return Some(sections.swap_remove(idx));
        }
    }
    sections.pop()
}

fn strip_comments(settings: &str) -> String {
    settings
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Find a `# <section>` ... `# <section> end` section and return its full byte range
/// along with the inner configuration text.
///
/// A valid section is bounded by an opening `# <section>` line and a closing
/// `# <section> end` line with no intermediate `# <section>` or `# <section> end`
/// markers. If several valid sections exist, the last one whose non-comment
/// lines reference both `PATH` and `<SECTION>_HOME` wins, then the last one
/// referencing `<SECTION>_HOME`, then the last one referencing `PATH`, then
/// the last section.
fn find_section(content: &str, section: &str) -> Option<(std::ops::Range<usize>, String)> {
    if content.is_empty() {
        return None;
    }
    let sections = find_sections(content, section)
        .into_iter()
        .map(|found| (found.range, found.body))
        .collect();
    select_section(sections, section)
}

/// Replace the `# <section>` ... `# <section> end` block with `new_section`.
fn replace_section(content: &str, new_section: &str, section: &str) -> String {
    if let Some((range, _)) = find_section(content, section) {
        format!("{}{}{}", &content[..range.start], new_section, &content[range.end..])
    } else {
        content.to_string()
    }
}

fn home_dir() -> Result<PathBuf, PathExtenderError> {
    pnpm_config::home_dir().ok_or(PathExtenderError::NoHomeDir)
}

fn zdotdir_or_home() -> Result<PathBuf, PathExtenderError> {
    match std::env::var("ZDOTDIR")
        .ok()
        .filter(|dir| !dir.is_empty())
    {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => home_dir(),
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
mod launching_shell;
mod pwsh;

#[cfg(test)]
mod tests;
