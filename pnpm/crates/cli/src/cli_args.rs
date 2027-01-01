pub mod access;
pub mod add;
pub mod approve_builds;
pub mod audit;
pub mod bin;
pub mod bugs;
pub mod cache;
pub mod cat_file;
pub mod cat_index;
pub mod catalog;
pub(crate) mod catalogs;
pub mod change;
pub mod changelog;
pub mod ci;
pub mod clean;
pub(crate) mod cli_command;
pub mod completion;
pub(crate) mod concurrency_group;
pub mod config;
pub(crate) mod config_warnings;
pub mod create;
pub mod dedupe;
pub(crate) mod dependency_selector;
pub mod deploy;
pub mod deprecate;
pub(crate) mod deps_tree_finders;
pub mod dist_tag;
pub mod dlx;
pub mod docs;
pub mod doctor;
pub(crate) mod ecosystem_deps;
pub mod edit;
pub(crate) mod engine_deps;
pub mod env;
pub mod exec;
pub mod fetch;
pub mod find_hash;
pub mod fund;
pub mod global;
pub(crate) mod global_bin_lock;
pub mod ignored_builds;
pub mod import;
pub mod init;
pub mod install;
pub mod install_options;
pub mod install_test;
pub mod lane;
pub(crate) mod legacy_pnpm_field;
pub(crate) mod license_file;
pub mod licenses;
pub mod link;
pub mod list;
pub(crate) mod listed_projects;
pub mod lockfile_dir;
pub(crate) mod lockfile_layout;
pub mod login;
pub mod logout;
pub mod outdated;
pub(crate) mod override_version_references;
pub mod owner;
pub mod pack;
pub mod pack_app;
pub(crate) mod package_dirs;
pub(crate) mod package_manager;
pub mod package_spec;
pub mod patch;
pub mod patch_commit;
pub mod patch_remove;
pub(crate) mod patch_state;
pub mod peers;
pub mod permissions;
pub mod ping;
pub mod pipeline;
pub(crate) mod pipelines;
pub mod pkg;
pub(crate) mod pre_command;
pub mod prefix;
pub mod profile;
pub mod prune;
pub mod publish;
pub mod rebuild;
pub mod recursive;
pub mod registry_client;
pub(crate) mod release_notes;
pub mod remove;
pub mod repo;
pub(crate) mod reporter;
pub mod restart;
pub mod root;
pub mod run;
pub mod runtime;
pub(crate) mod runtime_build_peers;
pub mod sanitize;
pub mod sbom;
pub(crate) mod script_override;
pub mod script_shortcut;
pub mod search;
pub mod self_update;
pub mod set_script;
pub mod setup;
pub(crate) mod shadowing_pnpm;
pub mod shim;
pub mod stage;
pub mod star;
pub mod stars;
pub mod store;
pub mod sudo_guard;
pub mod supported_architectures;
pub mod tasks;
pub mod team;
pub mod token;
pub mod undeprecate;
pub mod unlink;
pub mod unpublish;
pub mod unstar;
pub mod update;
pub mod update_interactive;
pub(crate) mod update_notifier;
pub mod version;
pub mod view;
pub mod whoami;
pub mod why;
pub mod with;
pub(crate) mod workspace_packages;
pub(crate) mod yarn_workspaces_field;

pub(crate) use cli_command::CliArgs;
pub(crate) use pnpm_deps_inspection as deps_tree;

mod dispatch;
mod dispatch_install;
mod dispatch_query;
mod dispatch_script;
mod task_run_state;
mod update_changeset;
mod verify_deps;
mod workspace_option;

/// The CLI grammar, built once per process. Constructing it walks every
/// subcommand, and the passes that run before the parse each need the same
/// view of it, argument arity, aliases, and which positionals name a
/// subcommand.
pub(crate) fn grammar() -> &'static clap::Command {
    static GRAMMAR: std::sync::OnceLock<clap::Command> = std::sync::OnceLock::new();
    GRAMMAR.get_or_init(<CliArgs as clap::CommandFactory>::command)
}

pub(crate) fn accepts_run_options(command: &str) -> bool {
    matches!(command, "run" | "exec") || crate::parse_boundary::SCRIPT_SHORTCUTS.contains(&command)
}

pub(crate) fn visible_possible_values(argument: &clap::Arg) -> Vec<String> {
    if argument.is_hide_possible_values_set() {
        return Vec::new();
    }
    argument
        .get_possible_values()
        .into_iter()
        .filter(|value| !value.is_hide_set())
        .map(|value| value.get_name().to_string())
        .collect()
}

/// Parses a `--depth` value: a non-negative integer, or `Infinity` for no
/// limit.
pub(crate) fn parse_depth_limit(text: &str) -> Result<usize, String> {
    if text.eq_ignore_ascii_case("Infinity") {
        return Ok(usize::MAX);
    }
    text.parse()
        .map_err(|_| format!("expected a non-negative integer or Infinity, got `{text}`"))
}

#[cfg(test)]
mod tests;

mod labels;
mod stored_package;
