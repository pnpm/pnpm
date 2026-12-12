use super::{
    super::{
        Config,
        DependencyGroup,
        Lockfile,
        PackageManifest,
        Path,
        StalenessReason,
        satisfies_package_manifest,
    },
    FreshnessCheckError,
};

/// Per-importer slice of the freshness gate: the manifest of the
/// project at `importer_id` must still be satisfied by the lockfile's
/// importer snapshot.
///
/// `lockfile_dir` is the directory the lockfile was written from. A
/// relative `link:` / `file:` override target names a path from there,
/// so anchoring the overrider anywhere else rewrites the manifest to
/// specifiers the lockfile never recorded.
pub(crate) struct ImporterSatisfactionCheck<'a> {
    pub(crate) lockfile: &'a Lockfile,
    pub(crate) lockfile_dir: &'a Path,
    pub(crate) manifest: &'a PackageManifest,
    pub(crate) importer_id: &'a str,
    pub(crate) config: &'a Config,
    pub(crate) workspace: WorkspaceProjects<'a>,
    pub(crate) optional_exclusions: OptionalDependencyExclusions<'a>,
    pub(crate) overrider: Option<&'a crate::VersionsOverrider>,
}

/// The workspace projects an importer's dependencies may point at.
#[derive(Clone, Copy)]
pub(crate) struct WorkspaceProjects<'a> {
    pub(crate) peer_children: &'a super::directory_deps::RecordedPeerChildren,
    /// Linkable projects by name and version, when links are left out of
    /// the lockfile and have to be resolved against them.
    pub(crate) packages: Option<&'a pnpm_resolving_resolver_base::WorkspacePackages>,
    /// The project manifests as the install sees them, which an embedder may
    /// hold only in memory. An injected project is read from here before its
    /// directory on disk.
    pub(crate) manifests_by_dir: &'a super::ProjectManifestsByDir<'a>,
    /// The directory packages no project describes, as the resolver read
    /// them. A package missing here is read from its directory.
    pub(crate) directory_manifests: &'a super::DirectoryManifests,
    pub(crate) catalogs: &'a pnpm_catalogs_types::Catalogs,
    /// Shared by every importer of one check, which link the same targets.
    pub(crate) canonical_paths: &'a pnpm_fs::CanonicalPaths,
    /// How a locked child's registry is decided, shared the same way.
    pub(crate) registries: &'a pnpm_lockfile::RegistryContext,
}

/// Which of the project's `optionalDependencies` the comparison leaves out.
#[derive(Clone, Copy)]
pub(crate) struct OptionalDependencyExclusions<'a> {
    /// The configured `ignoredOptionalDependencies` patterns.
    pub(crate) ignored: &'a pnpm_matcher::Matcher,
    /// See [`super::FreshnessScope::frozen_lockfile`].
    pub(crate) frozen_lockfile: bool,
}

pub(crate) fn check_importer_satisfies(
    check: &ImporterSatisfactionCheck<'_>,
) -> Result<(), FreshnessCheckError> {
    let importer = check.lockfile.importers
        .get(check.importer_id)
        .ok_or_else(|| FreshnessCheckError::NoImporter {
            importer_id: check.importer_id.to_string(),
        })?;

    // Apply `pnpm.overrides` to a *cloned* manifest before the
    // per-importer specifier check so the lockfile's specifiers
    // (written with overrides already applied) match the on-disk
    // manifest's deps. The caller's manifest stays pristine since the
    // override pass conceptually returns a new manifest
    // from the perspective of every consumer downstream of the
    // resolver.
    let normalized_manifest = normalized_freshness_manifest(check, importer);
    let manifest_for_freshness =
        without_platform_skipped_meta_optional(check, normalized_manifest, importer);
    let manifest_for_freshness = manifest_for_freshness.as_ref();

    // Build the `ignoredOptionalDependencies` filter set: iterate
    // `manifest.optionalDependencies` and delete matches from BOTH the
    // `optional` and `dependencies` maps. A name only present in
    // `dependencies` that happens to match the
    // pattern is NOT removed, set-based ("name was in
    // optionalDependencies AND matched") rather than pure pattern
    // matching. `devDependencies` is untouched on purpose; the group
    // gate inside `satisfies_package_manifest` enforces that.
    let ignored_set = excluded_optional_dependency_names(check, manifest_for_freshness, importer);
    let is_ignored_optional: &dyn Fn(&str) -> bool = &|name: &str| ignored_set.contains(name);

    satisfies_package_manifest(
        importer,
        manifest_for_freshness,
        check.config.auto_install_peers,
        is_ignored_optional,
    )
    .map_err(|reason| {
        // Stamp the importer onto a specifier diff so the workspace-wide
        // freshness report names the drifted project, not only the dep.
        let reason = match reason {
            StalenessReason::SpecifiersDiffer(mut diff) => {
                diff.importer_id = Some(check.importer_id.to_string());
                diff.added_optional = declared_optional_names(check.manifest)
                    .filter(|name| diff.added.contains_key(*name))
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                StalenessReason::SpecifiersDiffer(diff)
            }
            other => other,
        };
        FreshnessCheckError::Stale(reason)
    })?;

    super::directory_deps::check_directory_dependencies_freshness(check, importer)
}

impl ImporterSatisfactionCheck<'_> {
    /// Whether the lockfile may lack an optional dependency the project
    /// declares. A lockfile written for `supportedArchitectures.resolve`
    /// leaves out the ones no listed platform supports and does not record
    /// which, so the frozen install, which never resolves, keeps them out.
    pub(super) fn lockfile_may_omit_optional_dependencies(&self) -> bool {
        self.optional_exclusions.frozen_lockfile
            && self.lockfile.settings
                .as_ref()
                .is_some_and(|settings| settings.resolve_platforms.is_some())
    }
}

/// The dependencies `manifest` declares optional, in `optionalDependencies`
/// or through `dependenciesMeta`.
fn declared_optional_names(manifest: &PackageManifest) -> impl Iterator<Item = &str> {
    manifest
        .dependencies([DependencyGroup::Optional])
        .map(|(name, _)| name)
        .chain(pnpm_package_manifest::meta_optional_dependencies(
            manifest.value().get("dependenciesMeta"),
        ))
}

/// The optional dependencies the comparison leaves out: the configured
/// `ignoredOptionalDependencies`, plus the ones the lockfile lacks when
/// [`ImporterSatisfactionCheck::lockfile_may_omit_optional_dependencies`].
fn excluded_optional_dependency_names(
    check: &ImporterSatisfactionCheck<'_>,
    manifest: &PackageManifest,
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> std::collections::HashSet<String> {
    let ignored = check.optional_exclusions.ignored;
    let mut names = ignored_optional_dependency_names(manifest, ignored);
    if check.lockfile_may_omit_optional_dependencies() {
        names.extend(
            unlocked_optional_dependencies_of(manifest, importer, ignored).map(str::to_owned),
        );
    }
    names
}

/// `manifest` without the `dependencies`, `devDependencies`, and
/// `peerDependencies` entries of the dependencies that `dependenciesMeta`
/// marks `optional` and the importer lacks, when
/// [`ImporterSatisfactionCheck::lockfile_may_omit_optional_dependencies`].
fn without_platform_skipped_meta_optional<'a>(
    check: &ImporterSatisfactionCheck<'_>,
    manifest: std::borrow::Cow<'a, PackageManifest>,
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> std::borrow::Cow<'a, PackageManifest> {
    if !check.lockfile_may_omit_optional_dependencies() {
        return manifest;
    }
    // The declared `dependenciesMeta`: a v13 lockfile's normalized manifest
    // keeps the entries of recorded dependencies only.
    let declared_meta = check.manifest.value().get("dependenciesMeta");
    let unlocked = unlocked_meta_optional_dependencies_of(&manifest, declared_meta, importer);
    if unlocked.is_empty() {
        return manifest;
    }
    let mut owned = manifest.into_owned();
    for group in [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Peer] {
        let field: &str = group.into();
        if let Some(entries) = owned
            .value_mut()
            .get_mut(field)
            .and_then(|deps| deps.as_object_mut())
        {
            for name in &unlocked {
                entries.remove(name);
            }
        }
    }
    std::borrow::Cow::Owned(owned)
}

/// The names in `dependencies` and `devDependencies` of `manifest` that
/// `dependencies_meta` marks `optional` and `importer` lacks. An
/// `optionalDependencies` entry is left to
/// [`unlocked_optional_dependencies_of`].
fn unlocked_meta_optional_dependencies_of(
    manifest: &PackageManifest,
    dependencies_meta: Option<&serde_json::Value>,
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> std::collections::BTreeSet<String> {
    let meta_optional: std::collections::HashSet<&str> =
        pnpm_package_manifest::meta_optional_dependencies(dependencies_meta).collect();
    if meta_optional.is_empty() {
        return std::collections::BTreeSet::new();
    }
    let declared_optional: std::collections::HashSet<&str> = manifest
        .dependencies([DependencyGroup::Optional])
        .map(|(name, _)| name)
        .collect();
    manifest
        .dependencies([DependencyGroup::Dev, DependencyGroup::Prod])
        .map(|(name, _)| name)
        .filter(|name| {
            meta_optional.contains(name)
                && !declared_optional.contains(name)
                && !crate::snapshot_has_alias(importer, name)
        })
        .map(str::to_owned)
        .collect()
}

fn unlocked_optional_dependencies_of<'m>(
    manifest: &'m PackageManifest,
    importer: &'m pnpm_lockfile::ProjectSnapshot,
    ignored_optional_matcher: &'m pnpm_matcher::Matcher,
) -> impl Iterator<Item = &'m str> + 'm {
    manifest
        .dependencies([DependencyGroup::Optional])
        .map(|(name, _)| name)
        .filter(move |name| {
            !ignored_optional_matcher.matches(name) && !crate::snapshot_has_alias(importer, name)
        })
}

pub(in super::super) fn ignored_optional_dependency_names(
    manifest: &PackageManifest,
    matcher: &pnpm_matcher::Matcher,
) -> std::collections::HashSet<String> {
    manifest
        .dependencies([pnpm_package_manifest::DependencyGroup::Optional])
        .filter(|(name, _)| matcher.matches(name))
        .map(|(name, _)| name.to_string())
        .collect()
}
pub(in super::super) fn manifest_has_effective_dependencies(
    manifest: &PackageManifest,
    ignored_optional_matcher: &pnpm_matcher::Matcher,
) -> bool {
    if manifest
        .dependencies([pnpm_package_manifest::DependencyGroup::Dev])
        .next()
        .is_some()
    {
        return true;
    }
    let ignored = ignored_optional_dependency_names(manifest, ignored_optional_matcher);
    manifest
        .dependencies([
            pnpm_package_manifest::DependencyGroup::Prod,
            pnpm_package_manifest::DependencyGroup::Optional,
        ])
        .any(|(name, _)| !ignored.contains(name))
}
pub(in super::super) fn exclude_linked_dependencies(
    manifest: &mut PackageManifest,
    workspace_links: Option<crate::WorkspaceLinks<'_>>,
    importer: Option<&pnpm_lockfile::ProjectSnapshot>,
) {
    let Some(manifest) = manifest.value_mut().as_object_mut() else {
        return;
    };
    for group in [DependencyGroup::Dev, DependencyGroup::Prod, DependencyGroup::Optional] {
        let group: &str = group.into();
        let Some(dependencies) = manifest.get_mut(group).and_then(serde_json::Value::as_object_mut)
        else {
            continue;
        };
        dependencies.retain(|alias, specifier| {
            retain_in_freshness_manifest(workspace_links, importer, alias, specifier)
        });
    }
}
fn retain_in_freshness_manifest(
    workspace_links: Option<crate::WorkspaceLinks<'_>>,
    importer: Option<&pnpm_lockfile::ProjectSnapshot>,
    alias: &str,
    specifier: &serde_json::Value,
) -> bool {
    let Some(specifier) = specifier.as_str() else {
        return true;
    };
    let Some(workspace_links) = workspace_links else {
        return !specifier.starts_with("link:");
    };
    let Some(specifier) = workspace_links.resolve_specifier(
        alias,
        specifier,
        pnpm_catalogs_resolver::CatalogAnchor::AsWritten,
    ) else {
        return true;
    };
    if specifier.starts_with("link:") {
        return false;
    }
    specifier.starts_with("workspace:")
        || importer.is_some_and(|snapshot| crate::snapshot_has_alias(snapshot, alias))
        || workspace_links.packages
            .and_then(|packages| crate::workspace_link_target(packages, alias, &specifier))
            .is_none()
}
// Only overrides and excluded links require a clone; all other freshness checks borrow the manifest.
pub(super) fn normalized_freshness_manifest<'a>(
    check: &'a ImporterSatisfactionCheck<'a>,
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> std::borrow::Cow<'a, PackageManifest> {
    let recorded_meta = recorded_dependencies_meta(check, importer);
    if check.overrider.is_none()
        && !check.config.exclude_links_from_lockfile
        && recorded_meta.is_none()
    {
        return std::borrow::Cow::Borrowed(check.manifest);
    }
    let project_dir = check.manifest
        .path()
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let mut cloned = check.manifest.clone();
    if let (Some(meta), Some(manifest)) = (recorded_meta, cloned.value_mut().as_object_mut()) {
        match meta {
            Some(meta) => manifest.insert("dependenciesMeta".to_string(), meta),
            None => manifest.remove("dependenciesMeta"),
        };
    }
    if let Some(overrider) = check.overrider {
        overrider.apply(&mut cloned, Some(project_dir));
    }
    if check.config.exclude_links_from_lockfile {
        let workspace_links = Some(crate::WorkspaceLinks {
            packages: check.workspace.packages,
            workspace_dir: check.config.workspace_dir.as_deref().unwrap_or(check.lockfile_dir),
            catalogs: check.workspace.catalogs,
        });
        exclude_linked_dependencies(&mut cloned, workspace_links, Some(importer));
    }
    std::borrow::Cow::Owned(cloned)
}

/// The manifest's `dependenciesMeta` as a next-format lockfile records it
/// (see [`pnpm_lockfile::ProjectSnapshot::recorded_dependencies_meta`]), when
/// that differs from the manifest's.
#[expect(
    clippy::option_option,
    reason = "outer `None` keeps the manifest's `dependenciesMeta`, inner `None` removes it"
)]
fn recorded_dependencies_meta(
    check: &ImporterSatisfactionCheck<'_>,
    importer: &pnpm_lockfile::ProjectSnapshot,
) -> Option<Option<serde_json::Value>> {
    if !check.lockfile.is_next_format() {
        return None;
    }
    let declared = check.manifest.value().get("dependenciesMeta");
    let recorded = importer.recorded_dependencies_meta(declared);
    (recorded.as_ref() != declared).then_some(recorded)
}
