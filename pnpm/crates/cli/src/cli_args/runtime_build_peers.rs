//! The optional `node` peer that `packageExtensions` gives an approved build
//! when the projects of a workspace run more than one Node.js. A package that
//! takes `node` as a peer gets one copy per Node.js, each built with that
//! Node.js.
//!
//! Only an installed package that ships a `binding.gyp` gets the peer: its
//! build compiles against the Node.js headers. The peer is a visible
//! `pnpm-workspace.yaml` entry the user may remove. It is written only
//! when a build is approved or a project's Node.js changes, never on install,
//! so a removed entry stays removed.

use crate::cli_args::{
    lockfile_layout::lockfile_layout,
    package_dirs::PackageDirs,
    recursive::discover_workspace_projects,
};
use miette::IntoDiagnostic;
use pnpm_config::{
    Config,
    PackageExtension,
    PeerDependencyMeta,
    YamlConfigTarget,
};
use pnpm_deps_restorer::{
    AllowBuildPolicy,
    project_host_requirements,
};
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::BINDING_GYP;
use pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency;
use pnpm_tool_protocol::strip_tool_protocol;
use pnpm_workspace_manifest_writer::{
    SettingInput,
    is_owned_by_config_dependency,
    update_nested_setting,
    update_workspace_setting,
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::{
        Path,
        PathBuf,
    },
};

const NODE: &str = "node";
const PACKAGE_EXTENSIONS: &str = "packageExtensions";
const PROJECT_SCOPED_OPTIONAL_PEERS: &str = "projectScopedOptionalPeers";

/// What [`add_node_peers_to_approved_builds`] wrote to `pnpm-workspace.yaml`.
#[derive(Debug, Default)]
#[must_use]
pub(crate) struct AddedNodePeers {
    packages: BTreeSet<String>,
    project_scoped_optional_peers: bool,
}

impl AddedNodePeers {
    pub(crate) fn save(&self, settings_dir: &Path) -> miette::Result<()> {
        // Before the peers: a run that fails in between writes the setting
        // again, which a run that finds the peers written would not.
        if self.project_scoped_optional_peers {
            update_workspace_setting(
                settings_dir,
                PROJECT_SCOPED_OPTIONAL_PEERS,
                &Value::Bool(true),
            )
            .into_diagnostic()?;
        }
        for name in &self.packages {
            // The meta first: should the second write fail, the peer is not
            // left required.
            update_nested_setting(
                settings_dir,
                YamlConfigTarget::Project,
                PACKAGE_EXTENSIONS,
                &[name, "peerDependenciesMeta", NODE, "optional"],
                SettingInput::Json(Value::Bool(true)),
            )?;
            update_nested_setting(
                settings_dir,
                YamlConfigTarget::Project,
                PACKAGE_EXTENSIONS,
                &[name, "peerDependencies", NODE],
                SettingInput::Plain("*".to_string()),
            )?;
        }
        Ok(())
    }

    pub(crate) fn apply_to(&self, config: &mut Config) {
        if self.packages.is_empty() {
            return;
        }
        let extensions = config.package_extensions.get_or_insert_default();
        for name in &self.packages {
            let extension = extensions.entry(name.clone()).or_default();
            extension.peer_dependencies
                .get_or_insert_default()
                .insert(NODE.to_string(), "*".to_string());
            extension.peer_dependencies_meta
                .get_or_insert_default()
                .insert(NODE.to_string(), PeerDependencyMeta { optional: Some(true) });
        }
        if self.project_scoped_optional_peers {
            config.project_scoped_optional_peers = true;
        }
    }

    /// Tell the user what was written.
    pub(crate) fn report(&self) {
        if self.packages.is_empty() {
            return;
        }
        let names = self.packages
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        pnpm_diagnostics::println!(
            r#"The projects of this workspace use different Node.js versions. Added an optional "node" peer dependency to {names} in packageExtensions, so each project builds them with its own Node.js. Remove an entry if that package's build does not run Node.js."#,
        );
        if self.project_scoped_optional_peers {
            pnpm_diagnostics::println!(
                "Set projectScopedOptionalPeers to true, so a project on the system Node.js keeps a separate copy.",
            );
        }
    }

    /// [`Self::report`], for a command that does not resolve afterwards.
    pub(crate) fn report_with_install_hint(&self) {
        if self.packages.is_empty() {
            return;
        }
        self.report();
        pnpm_diagnostics::println!(r#"Run "pnpm install" to apply the change."#);
    }
}

/// Give each of the `approved` build selectors an optional `node` peer in
/// the `packageExtensions` of `settings_dir`'s `pnpm-workspace.yaml`, when
/// the workspace's projects use more than one Node.js.
pub(crate) fn add_node_peers_to_approved_builds<'selector>(
    config: &Config,
    settings_dir: &Path,
    approved: impl IntoIterator<Item = &'selector str>,
) -> miette::Result<AddedNodePeers> {
    let approved: Vec<&str> = approved.into_iter().collect();
    if approved.is_empty() || config.workspace_dir.is_none() {
        return Ok(AddedNodePeers::default());
    }
    let runtimes = workspace_node_runtimes(settings_dir, config)?;
    let peers = plan_node_peers(
        config,
        settings_dir,
        &approved,
        &distinct_runtimes(runtimes, settings_dir),
    )?;
    peers.save(settings_dir)?;
    Ok(peers)
}

/// [`add_node_peers_to_approved_builds`] for every build `config` approves,
/// when the project in `project_dir` switches to the Node.js `node_range`
/// asks for.
pub(crate) fn plan_node_peers_for_project_runtime(
    config: &Config,
    settings_dir: &Path,
    project_dir: &Path,
    node_range: &str,
) -> miette::Result<AddedNodePeers> {
    if config.workspace_dir.is_none() {
        return Ok(AddedNodePeers::default());
    }
    let approved: Vec<&str> = config.allow_builds
        .iter()
        .filter(|(_, allowed)| **allowed)
        .map(|(selector, _)| selector.as_str())
        .collect();
    if approved.is_empty() {
        return Ok(AddedNodePeers::default());
    }
    let runtimes = workspace_node_runtimes(settings_dir, config)?
        .into_iter()
        .map(|(root_dir, runtime)| {
            let runtime = if is_same_dir(&root_dir, project_dir) {
                Some(node_range.to_string())
            } else {
                runtime
            };
            (root_dir, runtime)
        })
        .collect();
    plan_node_peers(config, settings_dir, &approved, &distinct_runtimes(runtimes, settings_dir))
}

/// The Node.js versions the projects in `runtimes` run. A project that
/// pins none runs the one the project in `root_dir` pins. `None` stands for
/// the Node.js of the system.
fn distinct_runtimes(
    runtimes: Vec<(PathBuf, Option<String>)>,
    root_dir: &Path,
) -> BTreeSet<Option<String>> {
    let root_runtime = runtimes
        .iter()
        .find(|(dir, _)| is_same_dir(dir, root_dir))
        .and_then(|(_, runtime)| runtime.clone());
    runtimes
        .into_iter()
        .map(|(_, runtime)| runtime.or_else(|| root_runtime.clone()))
        .collect()
}

/// The root directory of each workspace project and the version range of
/// the Node.js it pins.
fn workspace_node_runtimes(
    settings_dir: &Path,
    config: &Config,
) -> miette::Result<Vec<(PathBuf, Option<String>)>> {
    let (projects, _) = discover_workspace_projects(settings_dir, config)?;
    let on_fail = config.runtime_on_fail.map(pnpm_config::RuntimeOnFail::as_str);
    Ok(projects
        .into_iter()
        .map(|project| {
            let runtime = project_node_runtime(project.manifest.value(), on_fail);
            (project.root_dir, runtime)
        })
        .collect())
}

fn is_same_dir(left: &Path, right: &Path) -> bool {
    left == right
        || matches!(
            (dunce::canonicalize(left), dunce::canonicalize(right)),
            (Ok(left), Ok(right)) if left == right,
        )
}

/// The version range of the Node.js pnpm downloads for the project of
/// `manifest`, or `None` when the project pins none.
fn project_node_runtime(manifest: &Value, on_fail: Option<&str>) -> Option<String> {
    let requirements = project_host_requirements(manifest, on_fail)?;
    let specifier =
        requirements.dependencies_node_specifier.or(requirements.dev_dependencies_node_specifier)?;
    strip_tool_protocol(&specifier).map(str::trim).map(str::to_string)
}

fn plan_node_peers(
    config: &Config,
    settings_dir: &Path,
    approved: &[&str],
    runtimes: &BTreeSet<Option<String>>,
) -> miette::Result<AddedNodePeers> {
    if runtimes.len() < 2 {
        return Ok(AddedNodePeers::default());
    }
    if is_owned_by_config_dependency(settings_dir, PACKAGE_EXTENSIONS).into_diagnostic()? {
        return Ok(AddedNodePeers::default());
    }
    let packages = gyp_packages(config, settings_dir, approved)?;
    // Only a project on the system Node.js has no `node` of its own or of
    // the root for the peer to resolve to.
    let project_scoped_optional_peers = !packages.is_empty()
        && runtimes.contains(&None)
        && config.dedupe_peer_dependents
        && !config.project_scoped_optional_peers
        && !is_owned_by_config_dependency(settings_dir, PROJECT_SCOPED_OPTIONAL_PEERS)
            .into_diagnostic()?;
    Ok(AddedNodePeers { packages, project_scoped_optional_peers })
}

/// The packages the `approved` selectors name that `packageExtensions`
/// gives no `node` peer yet.
fn peerless_packages(config: &Config, approved: &[&str]) -> BTreeSet<String> {
    approved
        .iter()
        .filter_map(|selector| parse_wanted_dependency(selector).alias)
        .filter(|name| pnpm_package_name::is_valid_old_npm_package_name(name))
        .filter(|name| name != NODE)
        .filter(|name| !has_node_peer_extension(config, name))
        .collect()
}

/// The [`peerless_packages`] of `approved` an installed copy of which the
/// selectors approve and ships a [`BINDING_GYP`].
fn gyp_packages(
    config: &Config,
    settings_dir: &Path,
    approved: &[&str],
) -> miette::Result<BTreeSet<String>> {
    let names = peerless_packages(config, approved);
    if names.is_empty() {
        return Ok(names);
    }
    let Some(lockfile) =
        Lockfile::load_current_from_install_state_dir(&config.install_state_dir).into_diagnostic()?
    else {
        return Ok(BTreeSet::new());
    };
    let policy = approval_policy(approved)?;
    let package_dirs = installed_package_dirs(config, settings_dir, &lockfile)?;
    Ok(lockfile.snapshots
        .iter()
        .flatten()
        .map(|(key, _)| (key, key.name.to_string()))
        .filter(|(_, name)| names.contains(name))
        .filter(|(key, _)| {
            policy
                .check(&key.without_peer().to_string())
                .unwrap_or(false)
        })
        .filter(|(key, name)| {
            package_dirs
                .package_dirs(key, name, &key.suffix.version().to_string())
                .iter()
                .map(|dir| dir.join(BINDING_GYP))
                .any(|binding_gyp| binding_gyp.exists())
        })
        .map(|(_, name)| name)
        .collect())
}

/// The build policy of the `approved` selectors alone.
fn approval_policy(approved: &[&str]) -> miette::Result<AllowBuildPolicy> {
    let approvals = approved
        .iter()
        .map(|selector| ((*selector).to_string(), true))
        .collect();
    AllowBuildPolicy::from_approvals(&approvals, false).into_diagnostic()
}

/// Where the packages of `lockfile` are installed. `settings_dir` is not
/// where a relocated `lockfileDir` or a dedicated lockfile installs.
fn installed_package_dirs(
    config: &Config,
    settings_dir: &Path,
    lockfile: &Lockfile,
) -> miette::Result<PackageDirs> {
    let install_dir = config.modules_dir_anchor().unwrap_or(settings_dir);
    let lockfile_dir = config.lockfile_dir_for(install_dir);
    let layout = lockfile_layout(config, lockfile_dir, lockfile)?;
    PackageDirs::new(config, lockfile_dir, install_dir, layout)
}

/// Whether a `packageExtensions` entry of `config` already gives `name` a
/// `node` peer.
fn has_node_peer_extension(config: &Config, name: &str) -> bool {
    config.package_extensions
        .iter()
        .flatten()
        .filter(|(selector, _)| parse_wanted_dependency(selector).alias.as_deref() == Some(name))
        .any(|(_, extension): (_, &PackageExtension)| {
            extension.peer_dependencies
                .as_ref()
                .is_some_and(|peers| peers.contains_key(NODE))
        })
}

#[cfg(test)]
mod tests;
