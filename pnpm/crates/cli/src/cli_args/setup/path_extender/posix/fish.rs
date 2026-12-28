//! fish: the block `setup` writes to its config file.

use super::{
    super::{
        AddDirToEnvPathOpts,
        AddingPosition,
        ConfigReport,
        PathExtenderError,
        PathExtenderReport,
    },
    PathGuard,
    update_shell_config,
    v11_quote,
};
use pnpm_text_section::wrap_section;
use std::path::{
    Path,
    PathBuf,
};

pub(super) fn setup_fish_shell(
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

pub(super) fn render_fish_settings(dir: &str, opts: &AddDirToEnvPathOpts) -> String {
    render_fish_section(dir, opts, PathGuard::Positioned, fish_quote)
}

/// `quote_value` quotes the proxy variable's value.
pub(super) fn render_fish_section(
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
pub(in super::super) fn fish_quote(value: &str) -> String {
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
