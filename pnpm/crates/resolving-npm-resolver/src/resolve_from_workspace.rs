//! Resolution of `workspace:` wanted dependencies against the project
//! workspace.
//!
//! The npm-resolver intercepts every `workspace:`-shaped wanted
//! dependency *except* the path-relative forms (`workspace:./foo`,
//! `workspace:../bar`); those flow through unchanged so the
//! local-resolver in the chain takes them as `link:`-shaped
//! directory specs.

use crate::{
    calc_specifier_for_workspace_dep::{
        DeclaredSpecifiers,
        calc_specifier_for_workspace_dep,
    },
    parse_bare_specifier::parse_bare_specifier,
    pick_package_from_meta::{
        RegistryPackageSpec,
        RegistryPackageSpecType,
    },
    workspace_pref_to_npm::{
        InvalidWorkspaceSpecError,
        workspace_pref_to_npm,
    },
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use node_semver::Version;
use pnpm_lockfile::{
    DirectoryResolution,
    LockfileResolution,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_resolving_resolver_base::{
    DependencyManifest,
    PkgResolutionId,
    ResolveResult,
    SaveWorkspaceProtocol,
    WantedDependency,
    WorkspacePackage,
    WorkspacePackages,
    WorkspacePackagesByVersion,
};
use pnpm_workspace_range_resolver::resolve_workspace_range;
use std::path::{
    Path,
    PathBuf,
};

/// Options threaded into [`try_resolve_from_workspace`].
#[derive(Debug, Clone)]
pub struct ResolveFromWorkspaceOptions<'a> {
    /// Workspace-relative `<root>/pnpm-workspace.yaml` directory the
    /// `link:` entry's relative path is rendered against.
    pub project_dir: &'a Path,
    /// Lockfile root. `link:`-shaped resolutions render relative to
    /// `project_dir` regardless, but `file:`-shaped (injected)
    /// resolutions use this as the relativity anchor.
    pub lockfile_dir: &'a Path,
    /// Registry URL passed through to [`parse_bare_specifier`] so
    /// `npm:<alias>@<version>` outputs flow through the same parsing
    /// path as a plain npm spec.
    pub registry: &'a str,
    /// Default tag (`latest`) the parser falls back on when the
    /// translated spec is bare (no version after the alias).
    pub default_tag: &'a str,
    /// Workspace packages map indexed by name → version → manifest.
    /// `None` when the install caller never populated one; this
    /// surfaces as a `WORKSPACE_PACKAGES_NOT_LOADED` error.
    pub workspace_packages: Option<&'a WorkspacePackages>,
    /// `true` materialises the dependency as a `file:` (hard-linked
    /// copy) resolution instead of a `link:` symlink. Driven by the
    /// `inject-workspace-packages` config plus the per-dep `injected`
    /// toggle.
    pub inject_workspace_packages: bool,
    /// How to write the manifest specifier for this pick, when the
    /// caller wants one at all.
    pub saved_specifier: SavedSpecifierOptions,
}

/// What [`resolve_from_local_package`] needs to produce a
/// manifest-ready [`ResolveResult::normalized_bare_specifier`].
///
/// Mirrors the same-named fields of
/// [`ResolveOptions`](pnpm_resolving_resolver_base::ResolveOptions);
/// carried separately because the workspace entry point takes its own
/// options struct.
#[derive(Debug, Default, Clone, Copy)]
pub struct SavedSpecifierOptions {
    /// `false` suppresses the computation entirely; nothing below an
    /// importer's direct dependencies is written to a manifest.
    pub calc_specifier: bool,
    /// Range operator to apply when the dependency declares none.
    pub range_spec_style: Option<RangeSpecStyle>,
    /// The `saveWorkspaceProtocol` setting.
    pub save_workspace_protocol: SaveWorkspaceProtocol,
    /// `true` when updating an existing dependency rather than adding one.
    pub is_update: bool,
}

/// Error envelope for [`try_resolve_from_workspace`]. The two error
/// codes (`WORKSPACE_PKG_NOT_FOUND`, `NO_MATCHING_VERSION_INSIDE_WORKSPACE`)
/// are part of the public contract.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum ResolveFromWorkspaceError {
    /// The translated workspace spec failed to parse, practically
    /// unreachable since the caller checks the `workspace:` prefix
    /// before invoking this entry point.
    #[diagnostic(transparent)]
    InvalidWorkspaceSpec(#[error(source)] InvalidWorkspaceSpecError),

    /// `workspace_packages` was `None`.
    #[display(
        "Cannot resolve package from workspace because workspace packages were not loaded into the resolver"
    )]
    #[diagnostic(code(ERR_PNPM_RESOLVING_NPM_RESOLVER_WORKSPACE_PACKAGES_NOT_LOADED))]
    WorkspacePackagesNotLoaded,

    /// The npm parser refused the translated bare specifier.
    #[display("Invalid workspace: spec ({bare_specifier})")]
    #[diagnostic(code(ERR_PNPM_RESOLVING_NPM_RESOLVER_INVALID_WORKSPACE_TRANSLATED_SPEC))]
    UnparsableSpec {
        #[error(not(source))]
        bare_specifier: String,
    },

    /// Workspace map didn't carry the requested package name
    /// (`WORKSPACE_PKG_NOT_FOUND`).
    #[display(
        "In {project_dir}: \"{name}@{bare_specifier}\" is in the dependencies but no package named \"{name}\" is present in the workspace"
    )]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_PKG_NOT_FOUND), help("{hint}"))]
    WorkspacePkgNotFound {
        name: String,
        bare_specifier: String,
        project_dir: String,
        #[error(not(source))]
        hint: String,
    },

    /// Workspace map carried the name but no version satisfied the
    /// range (`NO_MATCHING_VERSION_INSIDE_WORKSPACE`).
    #[display(
        "In {project_dir}: No matching version found for {alias}@{bare_specifier} inside the workspace{available}"
    )]
    #[diagnostic(code(ERR_PNPM_NO_MATCHING_VERSION_INSIDE_WORKSPACE))]
    NoMatchingVersionInsideWorkspace {
        alias: String,
        bare_specifier: String,
        project_dir: String,
        #[error(not(source))]
        available: String,
    },

    /// The picked name and version belong to more than one workspace
    /// project (`AMBIGUOUS_WORKSPACE_PACKAGE`).
    #[display(
        "In {project_dir}: \"{dependency}\" matches more than one workspace project with the same name and version: {root_dirs}"
    )]
    #[diagnostic(
        code(ERR_PNPM_AMBIGUOUS_WORKSPACE_PACKAGE),
        help(
            r#"Give each of these projects a unique name or version, or reference one by its directory, such as "workspace:../dir""#
        )
    )]
    AmbiguousWorkspacePackage {
        dependency: String,
        project_dir: String,
        #[error(not(source))]
        root_dirs: String,
    },
}

/// Try to resolve a `workspace:` wanted dependency against the project
/// workspace. Returns `Ok(None)` when the wanted dep isn't
/// workspace-prefixed (so the caller can fall through to the npm
/// path); returns `Ok(Some(_))` with a `link:` / `file:` resolution
/// otherwise.
pub fn try_resolve_from_workspace(
    wanted_dependency: &WantedDependency,
    opts: &ResolveFromWorkspaceOptions<'_>,
) -> Result<Option<ResolveResult>, ResolveFromWorkspaceError> {
    let Some(bare) = wanted_dependency.bare_specifier.as_deref() else {
        return Ok(None);
    };
    if !bare.starts_with("workspace:") {
        return Ok(None);
    }
    if pnpm_workspace_spec::is_workspace_path_specifier(bare) {
        return Ok(None);
    }

    let translated =
        workspace_pref_to_npm(bare).map_err(ResolveFromWorkspaceError::InvalidWorkspaceSpec)?;
    let spec = parse_bare_specifier(
        &translated,
        wanted_dependency.alias.as_deref(),
        opts.default_tag,
        opts.registry,
    )
    .ok_or_else(|| ResolveFromWorkspaceError::UnparsableSpec {
        bare_specifier: bare.to_string(),
    })?;

    let workspace_packages =
        opts.workspace_packages.ok_or(ResolveFromWorkspaceError::WorkspacePackagesNotLoaded)?;

    let result =
        try_resolve_from_workspace_packages(workspace_packages, &spec, wanted_dependency, opts)?;
    Ok(Some(result))
}

pub(crate) fn try_resolve_from_workspace_packages(
    workspace_packages: &WorkspacePackages,
    spec: &RegistryPackageSpec,
    wanted_dependency: &WantedDependency,
    opts: &ResolveFromWorkspaceOptions<'_>,
) -> Result<ResolveResult, ResolveFromWorkspaceError> {
    let matching_name = workspace_packages
        .get(spec.name.as_str())
        .ok_or_else(|| {
            let names = workspace_packages
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            ResolveFromWorkspaceError::WorkspacePkgNotFound {
                name: spec.name.clone(),
                bare_specifier: wanted_dependency.bare_specifier.clone().unwrap_or_default(),
                project_dir: opts.project_dir.display().to_string(),
                hint: format!("Packages found in the workspace: {names}"),
            }
        })?;

    let picked = pick_matching_local_version_or_null(matching_name, spec)
        .ok_or_else(|| {
            let available = available_workspace_versions(matching_name);
            ResolveFromWorkspaceError::NoMatchingVersionInsideWorkspace {
                alias: wanted_dependency.alias.clone().unwrap_or_default(),
                bare_specifier: wanted_dependency.bare_specifier.clone().unwrap_or_default(),
                project_dir: opts.project_dir.display().to_string(),
                available,
            }
        })?;
    let local_package =
        matching_name.get(&picked).expect("picked version came from the matching set");

    resolve_from_local_package(
        local_package,
        wanted_dependency,
        opts.inject_workspace_packages || wanted_dependency.injected.unwrap_or(false),
        opts.project_dir,
        opts.lockfile_dir,
        opts.saved_specifier,
    )
}

/// Pick the local workspace version that satisfies `spec`, or `None`.
#[must_use]
pub fn pick_matching_local_version_or_null(
    versions: &WorkspacePackagesByVersion,
    spec: &RegistryPackageSpec,
) -> Option<String> {
    match spec.spec_type {
        RegistryPackageSpecType::Tag => {
            let raw: Vec<String> = versions.keys().cloned().collect();
            resolve_workspace_range("*", &raw)
        }
        RegistryPackageSpecType::Version => {
            if versions.contains_key(&spec.fetch_spec) {
                return Some(spec.fetch_spec.clone());
            }
            let raw: Vec<String> = versions.keys().cloned().collect();
            resolve_workspace_range(&spec.fetch_spec, &raw)
        }
        RegistryPackageSpecType::Range => {
            let raw: Vec<String> = versions.keys().cloned().collect();
            resolve_workspace_range(&spec.fetch_spec, &raw)
        }
    }
}

/// Build a `link:` / `file:` [`ResolveResult`] for a workspace package.
///
/// Fails with [`ResolveFromWorkspaceError::AmbiguousWorkspacePackage`] when
/// another workspace project has the same name and version.
pub(crate) fn resolve_from_local_package(
    local_package: &WorkspacePackage,
    wanted_dependency: &WantedDependency,
    hard_link_local_packages: bool,
    project_dir: &Path,
    lockfile_dir: &Path,
    saved_specifier: SavedSpecifierOptions,
) -> Result<ResolveResult, ResolveFromWorkspaceError> {
    if !local_package.duplicates.is_empty() {
        return Err(ambiguous_workspace_package(local_package, wanted_dependency, project_dir));
    }
    let local_dir = resolve_workspace_package_dir(&local_package.root_dir, &local_package.manifest);

    let (id, directory) = if hard_link_local_packages {
        let relative_to_lockfile = forward_slashes(relative_path(lockfile_dir, &local_dir));
        let id = PkgResolutionId::file_directory(&relative_to_lockfile);
        (id, relative_to_lockfile)
    } else {
        let relative_to_project = forward_slashes(relative_path(project_dir, &local_dir));
        let id = PkgResolutionId::from(format!("link:{relative_to_project}"));
        (id, relative_to_project)
    };

    Ok(ResolveResult {
        id,
        resolution: LockfileResolution::Directory(DirectoryResolution { directory }),
        resolved_via: "workspace".to_string(),
        normalized_bare_specifier: saved_specifier.calc_specifier
            .then(|| workspace_specifier(local_package, wanted_dependency, saved_specifier))
            .flatten(),
        alias: wanted_dependency.alias.clone(),
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: None,
            latest: None,
            published_at: None,
            manifest: Some(std::sync::Arc::new(local_package.manifest.clone())),
            non_deprecated_alternative: None,
        },
    })
}

fn ambiguous_workspace_package(
    local_package: &WorkspacePackage,
    wanted_dependency: &WantedDependency,
    project_dir: &Path,
) -> ResolveFromWorkspaceError {
    let mut root_dirs: Vec<String> = local_package
        .projects()
        .map(|project| project.root_dir.display())
        .map(|root_dir| root_dir.to_string())
        .collect();
    root_dirs.sort();
    ResolveFromWorkspaceError::AmbiguousWorkspacePackage {
        dependency: format!(
            "{}@{}",
            wanted_dependency.alias.as_deref().unwrap_or_default(),
            wanted_dependency.bare_specifier.as_deref().unwrap_or_default(),
        ),
        project_dir: project_dir.display().to_string(),
        root_dirs: root_dirs.join(", "),
    }
}

/// The manifest specifier for a workspace pick, or `None` when the
/// local manifest carries no name to write the protocol against.
fn workspace_specifier(
    local_package: &WorkspacePackage,
    wanted_dependency: &WantedDependency,
    saved_specifier: SavedSpecifierOptions,
) -> Option<String> {
    let manifest_field = |key| local_package.manifest.get(key).and_then(serde_json::Value::as_str);
    Some(calc_specifier_for_workspace_dep(
        DeclaredSpecifiers {
            prev: wanted_dependency.prev_specifier.as_deref(),
            bare: wanted_dependency.bare_specifier.as_deref(),
        },
        wanted_dependency.alias.as_deref(),
        manifest_field("name")?,
        manifest_field("version"),
        saved_specifier.save_workspace_protocol,
        saved_specifier.range_spec_style.unwrap_or_default(),
        saved_specifier.is_update,
    ))
}

/// The directory another project links or injects for the workspace project
/// at `root_dir` with `manifest`: its
/// [`linked_publish_directory`](pnpm_package_manifest::linked_publish_directory),
/// else `root_dir`.
#[must_use]
pub fn resolve_workspace_package_dir(root_dir: &Path, manifest: &DependencyManifest) -> PathBuf {
    match pnpm_package_manifest::linked_publish_directory(manifest) {
        Some(publish_dir) => root_dir.join(publish_dir),
        None => root_dir.to_path_buf(),
    }
}

/// The project directory and the publish directory that `recorded`, the
/// directory of an injected workspace project, is made of. The resolver
/// records [`resolve_workspace_package_dir`] with its `..` segments, so
/// `packages/a/../b` is project `packages/a`, which publishes from `../b`.
/// `None` for a directory that no `..` leaves a project through.
#[must_use]
pub fn split_outside_publish_directory(recorded: &str) -> Option<(&str, &str)> {
    recorded
        .match_indices("/..")
        .find(|(index, separator)| {
            let rest = &recorded[index + separator.len()..];
            let project_name = recorded[..*index].rsplit('/').next();
            (rest.is_empty() || rest.starts_with('/'))
                && !matches!(project_name, None | Some("" | "." | ".."))
        })
        .map(|(index, _)| (&recorded[..index], &recorded[index + 1..]))
}

fn forward_slashes(input: String) -> String {
    if input.contains('\\') { input.replace('\\', "/") } else { input }
}

/// Tiny pathdiff fallback. The npm-resolver crate doesn't pull in
/// `pathdiff` today; this helper keeps the dependency footprint
/// unchanged.
fn relative_path(base: &Path, target: &Path) -> String {
    use std::path::Component;

    let mut base_components: Vec<Component<'_>> = base.components().collect();
    let mut target_components: Vec<Component<'_>> = target.components().collect();

    let mut common = 0;
    while common < base_components.len()
        && common < target_components.len()
        && base_components[common] == target_components[common]
    {
        common += 1;
    }
    base_components.drain(..common);
    target_components.drain(..common);

    let mut out = PathBuf::new();
    for _ in base_components
        .iter()
        .filter(|component| !matches!(component, Component::CurDir))
    {
        out.push("..");
    }
    for component in target_components {
        out.push(component.as_os_str());
    }
    // `base == target` (a workspace package depending on itself) yields an
    // empty relative path, which must stay empty: the id renders as
    // `link:` (bare), not `link:.`.
    out.display().to_string()
}

/// Descending order for the "available versions" hint: semver versions
/// first, then versions that don't parse. Strings compare by UTF-16 code
/// units so the list matches the TypeScript CLI's.
fn rcompare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    match (Version::parse(left), Version::parse(right)) {
        (Ok(left_parsed), Ok(right_parsed)) => {
            right_parsed.cmp(&left_parsed).then_with(|| rcompare_utf16(left, right))
        }
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => rcompare_utf16(left, right),
    }
}

fn rcompare_utf16(left: &str, right: &str) -> std::cmp::Ordering {
    right.encode_utf16().cmp(left.encode_utf16())
}

fn available_workspace_versions(matching_name: &WorkspacePackagesByVersion) -> String {
    let mut versions: Vec<String> = matching_name.keys().cloned().collect();
    versions.sort_by(|a, b| rcompare_versions(a, b));
    if versions.is_empty() {
        String::new()
    } else {
        format!(". Available versions: {}", versions.join(", "))
    }
}

#[cfg(test)]
mod tests;
