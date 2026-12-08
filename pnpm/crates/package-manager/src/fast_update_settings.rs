use crate::fast_update_compose::Drift;
use pnpm_config::Config;
use pnpm_lockfile::{
    ImporterDepVersion,
    Lockfile,
    LockfileSettings,
    ProjectSnapshot,
    ResolutionSettings,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
        HashSet,
    },
    path::PathBuf,
};

/// The `settings` block an install under `config` records, matching
/// what [`fn@crate::dependencies_graph_to_lockfile`] writes after a full
/// resolution.
pub fn lockfile_settings_from_config(config: &Config) -> LockfileSettings {
    LockfileSettings {
        auto_install_peers: config.auto_install_peers,
        dedupe_peers: None,
        exclude_links_from_lockfile: config.exclude_links_from_lockfile,
        add_missing_peer_types: config.add_missing_peer_types.then_some(true),
        inject_workspace_packages: config.inject_workspace_packages,
        peers_suffix_max_length: (config.peers_suffix_max_length
            != pnpm_config::default_peers_suffix_max_length())
        .then_some(config.peers_suffix_max_length),
        integrity_target: (config.lockfile_integrity_target
            != pnpm_lockfile::IntegrityTarget::Resource)
            .then_some(config.lockfile_integrity_target),
        resolve_platforms: resolve_platforms(config),
        gh_release_tools: crate::install_state::settings::release_tool_hashes(config),
        resolution: resolution_settings_from_config(config),
    }
}

/// The repositories whose `ghReleaseTools` entry differs between the
/// `recorded` hashes and the `current` ones.
fn differing_release_tools(
    recorded: Option<&BTreeMap<String, String>>,
    current: Option<&BTreeMap<String, String>>,
) -> BTreeSet<String> {
    let empty = BTreeMap::new();
    let (recorded, current) = (recorded.unwrap_or(&empty), current.unwrap_or(&empty));
    recorded
        .keys()
        .chain(current.keys())
        .filter(|repository| recorded.get(*repository) != current.get(*repository))
        .cloned()
        .collect()
}

/// The repositories whose `gh-release:` tools `lockfile` locked with another
/// `ghReleaseTools` entry than `config` has. Their tools keep their version
/// and get their downloads resolved again. An entry of a repository no
/// locked tool is from changes nothing.
pub(crate) fn changed_release_tools(lockfile: &Lockfile, config: &Config) -> BTreeSet<String> {
    let current = crate::install_state::settings::release_tool_hashes(config);
    locked_repositories_with_another_hash(lockfile, current.as_ref())
}

/// The repositories of the `gh-release:` tools `lockfile` locks whose
/// recorded `ghReleaseTools` hash is not the one in `current`.
fn locked_repositories_with_another_hash(
    lockfile: &Lockfile,
    current: Option<&BTreeMap<String, String>>,
) -> BTreeSet<String> {
    let recorded =
        lockfile.settings.as_ref().and_then(|settings| settings.gh_release_tools.as_ref());
    let mut changed = differing_release_tools(recorded, current);
    if !changed.is_empty() {
        let locked: HashSet<&str> = locked_release_tool_repositories(lockfile).collect();
        changed.retain(|repository| locked.contains(repository.as_str()));
    }
    changed
}

/// The `<owner>/<repo>` of each `gh-release:` tool `lockfile` locks.
fn locked_release_tool_repositories(lockfile: &Lockfile) -> impl Iterator<Item = &str> {
    lockfile.packages
        .iter()
        .flatten()
        .filter(|(key, _)| key.suffix.prefix() == pnpm_lockfile::Prefix::GhRelease)
        .filter_map(|(key, _)| Some(key.suffix.registry_tool()?.0))
}

/// Why the downloads `lockfile` records for its tools are not the ones an
/// install under `config` records.
pub(crate) fn tool_downloads_drift(
    lockfile: &Lockfile,
    config: &Config,
) -> Option<pnpm_lockfile::StalenessReason> {
    platform_drift(lockfile, config).or_else(|| release_tools_drift(lockfile, config))
}

pub(crate) fn release_tools_drift(
    lockfile: &Lockfile,
    config: &Config,
) -> Option<pnpm_lockfile::StalenessReason> {
    let repositories: Vec<String> = changed_release_tools(lockfile, config).into_iter().collect();
    (!repositories.is_empty()).then_some(pnpm_lockfile::StalenessReason::GhReleaseToolsChanged {
        repositories,
    })
}

pub(crate) fn resolve_platforms(config: &Config) -> Option<Vec<String>> {
    config.architecture_policy()?.resolve_platform_names()
}

pub(crate) fn platform_drift(
    lockfile: &Lockfile,
    config: &Config,
) -> Option<pnpm_lockfile::StalenessReason> {
    if lockfile.settings.as_ref().and_then(|settings| settings.resolve_platforms.as_ref())
        != resolve_platforms(config).as_ref()
    {
        return Some(pnpm_lockfile::StalenessReason::ResolvePlatformsChanged);
    }
    let required = config.architecture_policy()?.required.as_ref()?;
    let platforms = pnpm_package_is_installable::SupportedPlatform::expand(required);
    for (key, package) in lockfile.packages.as_ref()? {
        if key.suffix.registry_tool().is_none() {
            continue;
        }
        let pnpm_lockfile::LockfileResolution::Variations(variants) = &package.resolution else {
            continue;
        };
        for platform in &platforms {
            let selector = Config::platform_selector(platform);
            if pnpm_lockfile::select_platform_variant(&variants.variants, &selector).is_none() {
                return Some(pnpm_lockfile::StalenessReason::MissingRequiredPlatform {
                    package: key.to_string(),
                    platform: platform.to_string(),
                });
            }
        }
    }
    None
}

/// The resolution settings the lockfile records, all unset unless
/// [`Config::lockfile_records_resolution_settings`].
pub fn resolution_settings_from_config(config: &Config) -> ResolutionSettings {
    if !config.lockfile_records_resolution_settings() {
        return ResolutionSettings::default();
    }
    recorded_resolution_settings(config)
}

/// The [`ResolutionSettings`] values carried by `config`, regardless of
/// `config.lockfile_format`.
#[must_use]
pub fn recorded_resolution_settings(config: &Config) -> ResolutionSettings {
    ResolutionSettings {
        auto_dedupe: Some(config.auto_dedupe),
        dedupe_injected_deps: Some(config.dedupe_injected_deps),
        dedupe_peer_dependents: None,
        link_workspace_packages: Some(
            crate::install_state::settings::link_workspace_packages_to_json(
                config.link_workspace_packages,
            ),
        ),
    }
}

/// A lockfile setting whose recorded value no longer matches the
/// current configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangedSetting {
    AutoInstallPeers,
    DedupePeers,
    DedupePeerDependents,
    ExcludeLinksFromLockfile,
    AddMissingPeerTypes,
    PeersSuffixMaxLength,
    InjectWorkspacePackages,
    IntegrityTarget,
    ResolutionSettings,
    GhReleaseTools,
}

/// Whether the lockfile's recorded `settings` block drifted from the
/// current configuration. Whether the drift is absorbable is
/// [`apply_settings_update`]'s question: it depends on the graph, which
/// the handlers running before it may have rewritten.
pub(crate) fn detect_settings_drift(lockfile: &Lockfile, settings: &LockfileSettings) -> Drift<()> {
    if changed_settings(lockfile.settings.as_ref(), settings).is_empty() {
        Drift::Clean
    } else {
        Drift::Absorb(())
    }
}

/// Record the current configuration's `settings` block on `candidate`,
/// restricted to the drift the candidate itself proves cannot affect
/// its graph: the peer settings when nothing declares a peer
/// dependency, and the link and injection settings when no project
/// depends on a directory or on another workspace project. Checked
/// against the candidate the earlier handlers already rewrote, a peer
/// dependent they removed no longer blocks the setting. `false` leaves
/// the caller on the full-resolution path.
pub(crate) fn apply_settings_update(
    candidate: &mut Lockfile,
    settings: &LockfileSettings,
    manifests: &[(PathBuf, &PackageManifest)],
) -> bool {
    let changed = settings_the_write_changes(candidate.settings.as_ref(), settings);
    let workspace_package_names = workspace_package_names(manifests);
    if !changed
        .iter()
        .all(|setting| {
            let recording = (&*candidate, settings);
            setting_cannot_affect_lockfile(*setting, recording, manifests, &workspace_package_names)
        })
    {
        return false;
    }
    candidate.settings = Some(settings.clone());
    true
}

/// [`changed_settings`], plus `addMissingPeerTypes` whenever the written
/// value differs from the recorded one. A lockfile with no `settings` block
/// is not stale on `addMissingPeerTypes`, but its graph may still lack the
/// `@types` peers that recording `true` claims.
fn settings_the_write_changes(
    recorded: Option<&LockfileSettings>,
    settings: &LockfileSettings,
) -> Vec<ChangedSetting> {
    let mut changed = changed_settings(recorded, settings);
    if !changed.contains(&ChangedSetting::AddMissingPeerTypes)
        && pnpm_lockfile::recorded_add_missing_peer_types(recorded)
            != pnpm_lockfile::recorded_add_missing_peer_types(Some(settings))
    {
        changed.push(ChangedSetting::AddMissingPeerTypes);
    }
    changed
}

fn changed_settings(
    recorded: Option<&LockfileSettings>,
    settings: &LockfileSettings,
) -> Vec<ChangedSetting> {
    let mut changed = Vec::new();
    if pnpm_lockfile::auto_install_peers_changed(recorded, settings.auto_install_peers) {
        changed.push(ChangedSetting::AutoInstallPeers);
    }
    if pnpm_lockfile::exclude_links_from_lockfile_changed(
        recorded,
        settings.exclude_links_from_lockfile,
    ) {
        changed.push(ChangedSetting::ExcludeLinksFromLockfile);
    }
    if pnpm_lockfile::add_missing_peer_types_changed(
        recorded,
        pnpm_lockfile::recorded_add_missing_peer_types(Some(settings)),
    ) {
        changed.push(ChangedSetting::AddMissingPeerTypes);
    }
    changed.extend(changed_flags(recorded, settings));
    if pnpm_lockfile::recorded_peers_suffix_max_length(recorded)
        != pnpm_lockfile::recorded_peers_suffix_max_length(Some(settings))
    {
        changed.push(ChangedSetting::PeersSuffixMaxLength);
    }
    if integrity_target_changed(recorded, settings) {
        changed.push(ChangedSetting::IntegrityTarget);
    }
    // Unrecorded settings are dropped on write rather than compared.
    if recorded.and_then(|settings| settings.resolve_platforms.as_ref())
        != settings.resolve_platforms.as_ref()
    {
        changed.push(ChangedSetting::ResolutionSettings);
    }
    if settings.resolution != ResolutionSettings::default()
        && recorded.map(|recorded| &recorded.resolution) != Some(&settings.resolution)
    {
        changed.push(ChangedSetting::ResolutionSettings);
    }
    let recorded_tools = recorded.and_then(|recorded| recorded.gh_release_tools.as_ref());
    if recorded_tools != settings.gh_release_tools.as_ref() {
        changed.push(ChangedSetting::GhReleaseTools);
    }
    changed
}

/// The boolean settings whose recorded value, absent counting as `false`,
/// differs from `settings`.
fn changed_flags<'a>(
    recorded: Option<&'a LockfileSettings>,
    settings: &'a LockfileSettings,
) -> impl Iterator<Item = ChangedSetting> + 'a {
    type RecordedFlag = fn(Option<&LockfileSettings>) -> bool;
    let flags: [(ChangedSetting, RecordedFlag); 3] = [
        (ChangedSetting::DedupePeers, pnpm_lockfile::recorded_dedupe_peers),
        (ChangedSetting::DedupePeerDependents, pnpm_lockfile::recorded_dedupe_peer_dependents),
        (
            ChangedSetting::InjectWorkspacePackages,
            pnpm_lockfile::recorded_inject_workspace_packages,
        ),
    ];
    flags
        .into_iter()
        .filter(move |(_, recorded_flag)| recorded_flag(recorded) != recorded_flag(Some(settings)))
        .map(|(setting, _)| setting)
}

fn integrity_target_changed(
    recorded: Option<&LockfileSettings>,
    settings: &LockfileSettings,
) -> bool {
    recorded.map(LockfileSettings::integrity_target).unwrap_or_default()
        != settings.integrity_target()
}

/// Whether recording `settings` on `lockfile` in place of what it records
/// for `setting` leaves the lockfile what a resolution would write.
fn setting_cannot_affect_lockfile(
    setting: ChangedSetting,
    (lockfile, settings): (&Lockfile, &LockfileSettings),
    manifests: &[(PathBuf, &PackageManifest)],
    workspace_package_names: &HashSet<String>,
) -> bool {
    match setting {
        ChangedSetting::AutoInstallPeers
        | ChangedSetting::DedupePeers
        | ChangedSetting::DedupePeerDependents
        | ChangedSetting::AddMissingPeerTypes
        | ChangedSetting::PeersSuffixMaxLength => has_no_peer_dependencies(lockfile, manifests),
        ChangedSetting::ExcludeLinksFromLockfile => {
            has_no_linked_dependencies(lockfile, manifests, workspace_package_names)
        }
        ChangedSetting::InjectWorkspacePackages => {
            has_no_injectable_dependencies(lockfile, manifests, workspace_package_names)
        }
        // Only a resolution under the recorded values may record them, and
        // only a resolution rewrites every hash for another target.
        ChangedSetting::ResolutionSettings | ChangedSetting::IntegrityTarget => false,
        // An entry only says what the tools of its repository download.
        ChangedSetting::GhReleaseTools => {
            let current = settings.gh_release_tools.as_ref();
            locked_repositories_with_another_hash(lockfile, current).is_empty()
        }
    }
}

/// The peer settings only change how peer dependencies are
/// resolved, deduplicated, and hashed into depPath suffixes. None of
/// them has anything to act on when no package or project declares a
/// peer dependency and no depPath carries a peers suffix.
fn has_no_peer_dependencies(
    lockfile: &Lockfile,
    manifests: &[(PathBuf, &PackageManifest)],
) -> bool {
    let peerless_packages = lockfile.packages
        .iter()
        .flatten()
        .all(|(key, metadata)| {
            key.suffix.peer().is_empty()
                && metadata.peer_dependencies.as_ref().is_none_or(HashMap::is_empty)
                && metadata.peer_dependencies_meta.as_ref().is_none_or(HashMap::is_empty)
        });
    let peerless_snapshots = lockfile.snapshots
        .iter()
        .flatten()
        .all(|(key, snapshot)| {
            key.suffix.peer().is_empty()
                && snapshot.transitive_peer_dependencies.as_ref().is_none_or(Vec::is_empty)
        });
    peerless_packages
        && peerless_snapshots
        && manifests
            .iter()
            .all(|(_, manifest)| {
                manifest
                    .dependencies([DependencyGroup::Peer])
                    .next()
                    .is_none()
            })
}

/// `excludeLinksFromLockfile` decides whether a dependency that
/// resolves to a directory is recorded in the lockfile. Dependencies
/// declared with the `workspace:` protocol are recorded either way, so
/// only the other directory dependencies matter, including plain
/// ranges that `linkWorkspacePackages` turns into links to a workspace
/// project.
fn has_no_linked_dependencies(
    lockfile: &Lockfile,
    manifests: &[(PathBuf, &PackageManifest)],
    workspace_package_names: &HashSet<String>,
) -> bool {
    !lockfile.importers.values().any(has_directory_reference)
        && manifests
            .iter()
            .all(|(_, manifest)| {
                manifest
                    .dependencies(DEPENDENCY_GROUPS)
                    .all(|(alias, bare_specifier)| {
                        bare_specifier.starts_with("workspace:")
                            || !is_directory_dependency(
                                alias,
                                bare_specifier,
                                workspace_package_names,
                            )
                    })
            })
}

/// `injectWorkspacePackages` replaces the symlinks to workspace
/// projects with hard-linked copies, which the lockfile records as
/// directory dependencies of the importer. An install with no
/// dependency on any workspace project has nothing to inject.
fn has_no_injectable_dependencies(
    lockfile: &Lockfile,
    manifests: &[(PathBuf, &PackageManifest)],
    workspace_package_names: &HashSet<String>,
) -> bool {
    !lockfile.importers.values().any(has_directory_reference)
        && manifests
            .iter()
            .all(|(_, manifest)| {
                !declares_injected_dependency(manifest)
                    && manifest
                        .dependencies(DEPENDENCY_GROUPS)
                        .all(|(alias, bare_specifier)| {
                            !is_directory_dependency(alias, bare_specifier, workspace_package_names)
                        })
            })
}

/// Whether `alias` resolves to a directory rather than to a registry
/// version: the protocols that name one outright, and a plain range on
/// a workspace project's name, which `linkWorkspacePackages` turns into
/// a link.
pub(crate) fn is_directory_dependency(
    alias: &str,
    bare_specifier: &str,
    workspace_package_names: &HashSet<String>,
) -> bool {
    bare_specifier.starts_with("workspace:")
        || bare_specifier.starts_with("link:")
        || bare_specifier.starts_with("file:")
        || workspace_package_names.contains(alias)
}

fn has_directory_reference(importer: &ProjectSnapshot) -> bool {
    [&importer.dependencies, &importer.dev_dependencies, &importer.optional_dependencies]
        .into_iter()
        .flatten()
        .flatten()
        .any(|(_, dependency)| {
            matches!(dependency.version, ImporterDepVersion::Link(_) | ImporterDepVersion::File(_))
        })
}

fn declares_injected_dependency(manifest: &PackageManifest) -> bool {
    manifest
        .value()
        .get("dependenciesMeta")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|entries| {
            entries
                .values()
                .any(|meta| {
                    meta.get("injected")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false)
                })
        })
}

/// The names every workspace project publishes under, which a plain
/// range on one of them resolves to a directory through.
pub(crate) fn workspace_package_names(
    manifests: &[(PathBuf, &PackageManifest)],
) -> HashSet<String> {
    manifests
        .iter()
        .filter_map(|(_, manifest)| {
            manifest
                .value()
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(ToString::to_string)
        })
        .collect()
}

const DEPENDENCY_GROUPS: [DependencyGroup; 3] =
    [DependencyGroup::Dev, DependencyGroup::Prod, DependencyGroup::Optional];

#[cfg(test)]
mod tests;
