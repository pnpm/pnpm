use crate::{
    install_state::OptimisticRepeatInstallCheck,
    optimistic_repeat_install::manifest_string_field,
};
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_fs::lexical_normalize;
use pnpm_local_spec::is_filespec;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_resolving_deps_resolver::dependency_is_injected;
use pnpm_resolving_local_resolver::{
    WantedLocalDependency,
    linked_directory,
};
use pnpm_semver_include_prerelease::IncludePrereleaseRange;
use pnpm_workspace_state::WorkspaceState;
use std::{
    borrow::Cow,
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

struct WorkspaceProjectIndex<'a> {
    workspace_dir: PathBuf,
    by_dir: HashMap<PathBuf, &'a PackageManifest>,
    by_name: HashMap<String, Vec<(PathBuf, Option<String>)>>,
    link_workspace_packages: bool,
    /// How a dependency that does not link a directory in place reaches its
    /// project ([`pnpm_config::Config::injects_workspace_copies`]).
    unlinked_reach: Reach,
    ignore_injected_markers: bool,
    catalogs: &'a Catalogs,
}

impl<'a> WorkspaceProjectIndex<'a> {
    fn from_check(check: &OptimisticRepeatInstallCheck<'a>) -> Self {
        let mut by_dir = HashMap::new();
        let mut by_name: HashMap<String, Vec<(PathBuf, Option<String>)>> = HashMap::new();
        for (dir, manifest) in check.project_manifests {
            let norm = lexical_normalize(dir);
            by_dir.insert(norm.clone(), *manifest);
            if let Some(name) = manifest_string_field(manifest, "name") {
                let version = manifest_string_field(manifest, "version");
                by_name
                    .entry(name)
                    .or_default()
                    .push((norm, version));
            }
        }
        // Where `pnpm-workspace.yaml` sits, so a local-path catalog entry is
        // re-anchored from the workspace directory even when `lockfile_dir`
        // moves `check.workspace_root` elsewhere.
        let workspace_dir = check.config.workspace_dir
            .as_deref()
            .or_else(|| {
                check.config.lockfile_dir
                    .is_some()
                    .then(|| check.project_manifests.first().map(|(dir, _)| dir.as_path()))
                    .flatten()
            })
            .unwrap_or(check.workspace_root);
        Self {
            workspace_dir: lexical_normalize(workspace_dir),
            by_dir,
            by_name,
            link_workspace_packages: check.config.link_workspace_packages.enabled_at_depth(0),
            unlinked_reach: if check.config.injects_workspace_copies() {
                Reach::Copied
            } else {
                Reach::Linked
            },
            ignore_injected_markers: check.config.ignore_injected_markers,
            catalogs: check.catalogs,
        }
    }

    #[cfg_attr(
        dylint_lib = "perfectionist",
        expect(
            perfectionist::needless_borrowed_parameters,
            reason = "the alias is copied only for a catalog: spec, and the caller borrows it"
        )
    )]
    fn dereference_catalog<'b>(
        &self,
        dir: &Path,
        alias: &str,
        spec: &'b str,
    ) -> Option<Cow<'b, str>> {
        if !spec.starts_with("catalog:") {
            return Some(Cow::Borrowed(spec));
        }
        let CatalogResolutionResult::Found(found) = resolve_from_catalog(
            self.catalogs,
            &WantedDependency { alias: alias.to_string(), bare_specifier: spec.to_string() },
            CatalogAnchor::Reanchor { workspace_dir: &self.workspace_dir, consumer_dir: Some(dir) },
        ) else {
            return None;
        };
        Some(Cow::Owned(found.resolution.specifier))
    }

    /// The workspace projects that the `groups` of `manifest`, the project at
    /// `dir`, reach, and how.
    fn manifest_targets(
        &self,
        dir: &Path,
        manifest: &PackageManifest,
        groups: impl Iterator<Item = DependencyGroup>,
    ) -> Vec<(PathBuf, Reach)> {
        manifest
            .dependencies(groups)
            .flat_map(|(alias, spec)| {
                let wanted = WantedLocalDependency {
                    bare_specifier: spec.to_string(),
                    injected: !self.ignore_injected_markers
                        && dependency_is_injected(manifest.value(), alias),
                };
                self.dep_targets(dir, alias, &wanted)
            })
            .collect()
    }

    /// The workspace projects the dependency `alias: wanted` of the project
    /// at `dir` reaches, and how.
    fn dep_targets(
        &self,
        dir: &Path,
        alias: &str,
        wanted: &WantedLocalDependency,
    ) -> Vec<(PathBuf, Reach)> {
        let Some(spec) = self.dereference_catalog(dir, alias, &wanted.bare_specifier) else {
            return Vec::new();
        };
        let wanted =
            WantedLocalDependency { bare_specifier: spec.into_owned(), injected: wanted.injected };
        let spec = wanted.bare_specifier.as_str();
        if let Some(linked) = linked_directory(&wanted, dir) {
            let target = lexical_normalize(&linked);
            return self.by_dir
                .contains_key(&target)
                .then_some((target, Reach::Linked))
                .into_iter()
                .collect();
        }
        self.unlinked_targets(dir, alias, spec)
            .into_iter()
            .map(|target| (target, self.unlinked_reach))
            .collect()
    }

    fn unlinked_targets(&self, dir: &Path, alias: &str, spec: &str) -> Vec<PathBuf> {
        if let Some(rel) = spec.strip_prefix("file:") {
            return self.resolve_dir_target(dir, rel);
        }
        if is_filespec(spec) {
            return self.resolve_dir_target(dir, spec);
        }
        let is_workspace = spec.starts_with("workspace:");
        if !is_workspace && !self.link_workspace_packages {
            return Vec::new();
        }
        if let Some(ws_spec) = spec.strip_prefix("workspace:")
            && is_relative_workspace_path(ws_spec)
        {
            return self.resolve_dir_target(dir, ws_spec);
        }
        let (target_name, range) = crate::install::spec_target_and_range(spec);
        let name = target_name.unwrap_or(alias);
        self.by_name
            .get(name)
            .into_iter()
            .flatten()
            .filter(|(_, version)| {
                workspace_version_matches_range(version.as_deref(), range, is_workspace)
            })
            .map(|(dir, _)| dir.clone())
            .collect()
    }

    fn resolve_dir_target(&self, dir: &Path, rel: &str) -> Vec<PathBuf> {
        let normalized_rel = rel.replace('\\', "/");
        let target = lexical_normalize(&dir.join(normalized_rel));
        self.by_dir
            .contains_key(&target)
            .then_some(target)
            .into_iter()
            .collect()
    }
}

fn is_relative_workspace_path(ws_spec: &str) -> bool {
    matches!(ws_spec, "." | "..")
        || ws_spec.starts_with("./")
        || ws_spec.starts_with("../")
        || ws_spec.starts_with(r".\")
        || ws_spec.starts_with(r"..\")
}

/// How a dependent reaches a workspace project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Reach {
    /// A symlink to the project's source, which needs the project installed.
    Linked,
    /// A copy inside the dependent. The project needs no install, but the
    /// copy links what the project links.
    Copied,
}

/// The dependency groups the last install materialized for a project, by how
/// the walk reached it.
struct GroupsByReach {
    linked: [Option<DependencyGroup>; 4],
    /// A copy installs its project's dependencies and optional dependencies.
    copied: [Option<DependencyGroup>; 4],
}

impl GroupsByReach {
    fn recorded(check: &OptimisticRepeatInstallCheck<'_>, state: &WorkspaceState) -> Self {
        let settings = &state.settings;
        let optional = settings.optional.unwrap_or(true).then_some(DependencyGroup::Optional);
        let peers =
            check.config.auto_install_peers && settings.auto_install_peers.unwrap_or(true);
        Self {
            linked: [
                settings.production.unwrap_or(true).then_some(DependencyGroup::Prod),
                settings.dev.unwrap_or(true).then_some(DependencyGroup::Dev),
                optional,
                peers.then_some(DependencyGroup::Peer),
            ],
            copied: [Some(DependencyGroup::Prod), None, optional, None],
        }
    }

    fn of(&self, reach: Reach) -> impl Iterator<Item = DependencyGroup> {
        match reach {
            Reach::Linked => self.linked,
            Reach::Copied => self.copied,
        }
        .into_iter()
        .flatten()
    }
}

/// The workspace projects `roots` reach through links, `roots` included.
/// The walk passes through copies.
pub(super) fn reached_workspace_project_dirs(
    check: &OptimisticRepeatInstallCheck<'_>,
    state: &WorkspaceState,
    roots: &[&Path],
) -> HashSet<PathBuf> {
    let index = WorkspaceProjectIndex::from_check(check);
    let groups = GroupsByReach::recorded(check, state);
    let mut reached = HashSet::new();
    let mut walked = HashSet::new();
    let mut stack: Vec<(PathBuf, Reach)> = roots
        .iter()
        .map(|dir| (lexical_normalize(dir), Reach::Linked))
        .collect();
    while let Some((dir, reach)) = stack.pop() {
        let Some(&manifest) = index.by_dir.get(&dir) else {
            continue;
        };
        if reach == Reach::Linked {
            reached.insert(dir.clone());
        }
        if walked.insert((dir.clone(), reach)) {
            stack.extend(index.manifest_targets(&dir, manifest, groups.of(reach)));
        }
    }
    reached
}

fn workspace_version_matches_range(version: Option<&str>, range: &str, is_workspace: bool) -> bool {
    if matches!(range, "" | "*" | "^" | "~") {
        return true;
    }
    if range.parse::<node_semver::Range>().is_err() {
        return is_workspace;
    }
    let Some(version) = version else {
        return is_workspace;
    };
    let parsed_range = IncludePrereleaseRange::parse(range);
    version == range
        || version
            .parse::<node_semver::Version>()
            .is_ok_and(|parsed| parsed_range.satisfies(&parsed))
}
