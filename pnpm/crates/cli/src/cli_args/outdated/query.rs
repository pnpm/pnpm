pub(super) use candidates::current_versions_from_importer;

use super::{
    github_actions,
    project_dir,
};
use crate::cli_args::{
    catalogs::configured_catalogs,
    ecosystem_deps::{
        EcosystemFilterKind,
        collect_ecosystem_outdated,
        ecosystem_project_name,
        patterns_for_ecosystem,
    },
    engine_deps::{
        DeclaredEngineDep,
        declared_engine_deps,
        min_version_of_spec,
    },
};
use candidates::{
    collect_importer_candidates,
    importer_outdated,
};
use node_semver::Version;
use pnpm_catalogs_protocol_parser::parse_catalog_protocol as dereference_catalog_protocol;
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency as CatalogWantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_config::{
    Config,
    TrustPolicy,
};
use pnpm_config_parse_overrides::parse_overrides_iter;
use pnpm_lockfile::Lockfile;
use pnpm_matcher::{
    Matcher,
    create_matcher,
};
use pnpm_network::ThrottledClient;
use pnpm_package_manager::{
    PickPolicy,
    VersionsOverrider,
    create_configured_registry_resolver,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_resolving_default_resolver::DefaultResolver;
use pnpm_resolving_npm_resolver::TrustEvidence;
use pnpm_resolving_resolver_base::{
    LatestQuery,
    ResolveOptions,
    WantedDependency as ResolverWantedDependency,
};
use std::{
    borrow::Cow,
    collections::{
        HashMap,
        HashSet,
    },
    sync::Arc,
};

mod candidates;
mod crate_requirement;

/// State shared by every importer inspected in one `outdated` (or
/// `update --interactive`) run: one resolver and metadata cache, so a
/// dependency several workspace projects share is fetched once, plus the
/// catalogs their `catalog:` specifiers dereference against.
pub(crate) struct OutdatedRun {
    pub(crate) config: Box<Config>,
    pub(crate) http_client: Arc<ThrottledClient>,
    pub(crate) raw_packages: Vec<String>,
    pub(crate) python_index_cache: pnpm_python_installer::PythonIndexCache,
    pub(crate) rust_releases: crate::cli_args::ecosystem_deps::NewerRustReleases,
    pub(super) resolver: DefaultResolver,
    pub(super) resolve_options: ResolveOptions,
    pub(super) catalogs: Catalogs,
}

/// The `trustPolicy` gate `pnpm update` resolves under, when `query`
/// applies it.
fn trust_gate(
    config: &Config,
    query: &OutdatedQuery<'_>,
) -> miette::Result<pnpm_resolving_resolver_base::ResolutionPolicyOptions> {
    if !query.apply_trust_policy || config.trust_policy == TrustPolicy::Off {
        return Ok(pnpm_resolving_resolver_base::ResolutionPolicyOptions::default());
    }
    Ok(pnpm_resolving_resolver_base::ResolutionPolicyOptions {
        trust_policy: Some(config.trust_policy),
        trust_policy_exclude: config.trust_policy_exclude
            .as_deref()
            .filter(|patterns| !patterns.is_empty())
            .map(pnpm_config::version_policy::create_package_version_policy)
            .transpose()
            .map_err(miette::Report::new)?,
        trust_policy_ignore_after: config.trust_policy_ignore_after.map(|minutes| {
            pnpm_resolving_resolver_base::TrustIgnoreAfter { minutes, now: config.reference_time }
        }),
        ..Default::default()
    })
}

impl OutdatedRun {
    pub(crate) fn new(
        config: &Config,
        http_client: Arc<ThrottledClient>,
        query: &OutdatedQuery<'_>,
    ) -> miette::Result<Self> {
        let mut policy = PickPolicy::from_config(config).map_err(miette::Report::new)?;
        if query.full_metadata {
            policy.force_unfiltered_full_metadata();
        }
        let resolver =
            create_configured_registry_resolver(config, Arc::clone(&http_client), &policy)
                .map_err(miette::Report::new)?;
        Ok(Self {
            config: Box::new(config.clone()),
            http_client,
            raw_packages: Vec::new(),
            python_index_cache: pnpm_python_installer::PythonIndexCache::default(),
            rust_releases: crate::cli_args::ecosystem_deps::NewerRustReleases::default(),
            resolver,
            resolve_options: ResolveOptions {
                version: pnpm_resolving_resolver_base::VersionSelectionOptions {
                    default_tag: Some("latest".to_string()),
                    ..Default::default()
                },
                policy: pnpm_resolving_resolver_base::ResolutionPolicyOptions {
                    published_by: policy.published_by,
                    published_by_exclude: policy.published_by_exclude,
                    ..trust_gate(config, query)?
                },
                ..ResolveOptions::default()
            },
            catalogs: configured_catalogs(config)?,
        })
    }

    #[must_use]
    pub(crate) fn with_raw_packages(mut self, raw_packages: Vec<String>) -> Self {
        self.raw_packages = raw_packages;
        self
    }

    /// `manifest` with the overrides `lockfile` records applied.
    fn overridden_manifest<'a>(
        &self,
        manifest: &'a PackageManifest,
        lockfile: Option<&Lockfile>,
    ) -> miette::Result<Cow<'a, PackageManifest>> {
        let overrides = if let Some(lockfile) = lockfile {
            let Some(overrides) = lockfile.overrides.as_ref() else {
                return Ok(Cow::Borrowed(manifest));
            };
            parse_overrides_iter(overrides.iter(), &self.catalogs).map_err(miette::Report::new)?
        } else {
            let Some(overrides) = self.configured_overrides(manifest)? else {
                return Ok(Cow::Borrowed(manifest));
            };
            overrides
        };
        // Only registry specifiers are compared, so the base a `link:`
        // override resolves against does not matter here.
        let project_dir = project_dir(manifest);
        let mut overridden = manifest.clone();
        VersionsOverrider::new(&overrides, project_dir)
            .with_catalogs(&self.catalogs)
            .apply(&mut overridden, Some(project_dir));
        Ok(Cow::Owned(overridden))
    }

    fn configured_overrides(
        &self,
        manifest: &PackageManifest,
    ) -> miette::Result<Option<Vec<pnpm_config_parse_overrides::VersionOverride>>> {
        let Some(overrides) = self.configured_override_map(manifest) else {
            return Ok(None);
        };
        let overrides = self.resolve_package_config_references(overrides)?;
        parse_overrides_iter(overrides.iter(), &self.catalogs)
            .map(Some)
            .map_err(miette::Report::new)
    }

    /// Config loading resolves `$name` references only in the workspace-wide
    /// `overrides`, so a `packageConfigs` entry's references are resolved here,
    /// once the final settings decide that the entry applies.
    fn resolve_package_config_references<'a>(
        &self,
        overrides: &'a indexmap::IndexMap<String, String>,
    ) -> miette::Result<Cow<'a, indexmap::IndexMap<String, String>>> {
        let Some(workspace_dir) = self.config.workspace_dir.as_deref() else {
            return Ok(Cow::Borrowed(overrides));
        };
        if !overrides
            .values()
            .any(|spec| spec.starts_with('$'))
        {
            return Ok(Cow::Borrowed(overrides));
        }
        let mut resolved = overrides.clone();
        pnpm_config::resolve_override_version_references(&mut resolved, workspace_dir)
            .map_err(miette::Report::new)?;
        Ok(Cow::Owned(resolved))
    }

    fn configured_override_map(
        &self,
        manifest: &PackageManifest,
    ) -> Option<&indexmap::IndexMap<String, String>> {
        let project_config = if self.config.applies_package_configs() {
            manifest
                .value()
                .get("name")
                .and_then(|name| name.as_str())
                .and_then(|name| self.config.package_configs.as_ref()?.get(name))
        } else {
            None
        };
        let Some(project_config) = project_config else {
            return self.config.overrides.as_ref();
        };
        match project_config.overrides.as_ref() {
            Some(overrides) => (!overrides.is_empty()).then_some(overrides),
            None => self.config.overrides.as_ref(),
        }
    }
}

/// Which registry version a dependency is compared against to decide
/// whether it is outdated.
#[derive(Debug, Clone, Copy)]
pub enum TargetVersion<'a> {
    /// The `latest` dist-tag, the absolute newest published version. An
    /// installed prerelease also follows the dist-tag of its prerelease
    /// channel when that tag is newer.
    Latest,
    /// The version behind the given dist-tag. `update --tag <tag>`'s target.
    Tag(&'a str),
    /// The highest version satisfying the manifest range. pnpm's
    /// `outdated --compatible`, and the version an in-range `update`
    /// would move to.
    WithinRange,
}

impl<'a> TargetVersion<'a> {
    /// The target `update --latest` / `update --tag <tag>` selects. clap
    /// rejects the two flags together, so at most one is set.
    pub(crate) const fn from_update_flags(latest: bool, tag: Option<&'a str>) -> Self {
        match tag {
            Some(tag) => Self::Tag(tag),
            None if latest => Self::Latest,
            None => Self::WithinRange,
        }
    }
}

/// A direct dependency with a newer (or deprecated) registry version.
///
/// `current` is the lockfile-pinned version, or the lowest version the
/// declared range allows when the lockfile does not record the dependency;
/// `target` is the resolved [`TargetVersion`]. Both are always present:
/// dependencies without a registry target, or whose specifier is not a
/// supported registry specifier, are dropped during collection because they
/// cannot be diffed.
pub struct OutdatedPackage {
    /// The `package.json` key (and `node_modules` directory name). Equals
    /// `package_name` except for aliased registry entries (`"foo": "npm:bar@^1"`).
    pub alias: String,
    /// The registry package name actually queried.
    pub package_name: String,
    pub belongs_to: DependencyGroup,
    pub current: Version,
    pub target: Version,
    pub wanted: Version,
    pub github_action: bool,
    pub metadata: OutdatedMetadata,
}

impl OutdatedPackage {
    #[must_use]
    pub fn current_str(&self) -> Cow<'_, str> {
        self.metadata.display_versions
            .as_ref()
            .map(|versions| Cow::Borrowed(versions.current.as_str()))
            .unwrap_or_else(|| Cow::Owned(self.current.to_string()))
    }

    #[must_use]
    pub fn target_str(&self) -> Cow<'_, str> {
        self.metadata.display_versions
            .as_ref()
            .map(|versions| Cow::Borrowed(versions.target.as_str()))
            .unwrap_or_else(|| Cow::Owned(self.target.to_string()))
    }

    #[must_use]
    pub fn wanted_str(&self) -> Cow<'_, str> {
        self.metadata.display_versions
            .as_ref()
            .map(|versions| Cow::Borrowed(versions.wanted.as_str()))
            .unwrap_or_else(|| Cow::Owned(self.wanted.to_string()))
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct OutdatedDisplayVersions {
    pub current: String,
    pub target: String,
    pub wanted: String,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct OutdatedMetadata {
    pub update_prefix: &'static str,
    /// Deprecation reason of the `target` version, when the registry
    /// marked it deprecated.
    pub deprecated: Option<String>,
    pub links: TargetLinks,
    /// Name of the workspace project this dependency was found in, shown
    /// in the interactive update list's `Workspace` column. `None` for a
    /// project without a `name`, and for entries that belong to no
    /// project (GitHub Actions).
    pub workspace: Option<String>,
    /// Exact version strings to display when the ecosystem's version format
    /// differs from 3-component semver (e.g. PEP 440 `"1.0"`).
    pub display_versions: Option<Box<OutdatedDisplayVersions>>,
    /// The `package.json` declaration the entry comes from. `None` for an
    /// entry that has no such declaration.
    pub declaration: Option<Declaration>,
    /// The trust evidence of `current` and `target`, set only when the
    /// query asked for it with [`OutdatedQuery::apply_trust_policy`].
    pub trust: Option<TrustChange>,
    /// When `target` was published, for registries that date their versions.
    pub published_at: Option<jiff::Timestamp>,
}

/// Where the project of the `target` version lives, as its manifest says.
#[derive(Debug, Default, Clone)]
pub(crate) struct TargetLinks {
    /// Shown in the `--long` details column when the registry serves it.
    pub homepage: Option<String>,
    pub repository: Option<String>,
}

/// A dependency as a project's `package.json` declares it, after overrides.
#[derive(Debug, Clone)]
pub(crate) struct Declaration {
    /// The specifier as declared, such as `^1.2.0` or `catalog:`.
    pub specifier: String,
    /// The registry package name the specifier resolves to, once a catalog
    /// entry or an `npm:` alias is followed.
    pub package_name: String,
}

/// The supply-chain evidence of the installed version and of the version
/// an update moves to. `None` stands for no evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TrustChange {
    pub current: Option<TrustEvidence>,
    pub target: Option<TrustEvidence>,
}

impl From<github_actions::OutdatedGitHubAction> for OutdatedPackage {
    fn from(action: github_actions::OutdatedGitHubAction) -> Self {
        Self {
            alias: action.name.clone(),
            package_name: action.name,
            belongs_to: DependencyGroup::Dev,
            current: action.current,
            target: action.latest,
            wanted: action.wanted,
            github_action: true,
            metadata: OutdatedMetadata {
                update_prefix: "",
                deprecated: None,
                links: TargetLinks { homepage: Some(action.homepage), repository: None },
                workspace: None,
                display_versions: None,
                declaration: None,
                trust: None,
                published_at: None,
            },
        }
    }
}

/// Which dependencies an outdated query includes.
#[expect(clippy::struct_excessive_bools, reason = "independent filters of an outdated query")]
pub struct OutdatedQuery<'a> {
    /// The registry version each dependency is compared against.
    pub target_version: TargetVersion<'a>,
    /// Dependency groups to inspect.
    pub include_direct: &'a [DependencyGroup],
    /// When present, restricts the walk to dependency keys the matcher
    /// accepts (pnpm's `outdated <pattern>` arguments).
    pub match_names: Option<&'a Matcher>,
    /// When present, drops the dependency keys the matcher accepts,
    /// `updateConfig.ignoreDependencies`, which takes a dependency out of
    /// both the report and the interactive update list.
    pub ignore_names: Option<&'a Matcher>,
    /// Also report a dependency whose `target` is deprecated even when it
    /// is not strictly newer than `current`. `outdated` sets this;
    /// `update` does not (a deprecated-but-current dependency has no
    /// newer version to move to).
    pub include_deprecated: bool,
    /// Fetch the full packument instead of the abbreviated install
    /// metadata. The full document is the only source of `homepage`,
    /// which the `--long` details column renders.
    pub full_metadata: bool,
    /// Pick targets under the configured `trustPolicy`, as `pnpm update`
    /// does, and record the trust evidence of each registry dependency's
    /// current and target versions for the interactive update list's
    /// `Trust` column.
    pub apply_trust_policy: bool,
    /// Compare an installed prerelease with the dist-tag of its prerelease
    /// channel too. `outdated` sets this; `update` does not, because it
    /// installs only what `latest` and the declared range resolve to.
    pub follow_prerelease_channels: bool,
}

impl OutdatedQuery<'_> {
    pub(crate) fn matches_name(&self, name: &str) -> bool {
        self.match_names.is_none_or(|matcher| matcher.matches(name))
            && !self.ignore_names.is_some_and(|matcher| matcher.matches(name))
    }
}

/// The matcher for `updateConfig.ignoreDependencies`, or [`None`] when
/// nothing is ignored.
pub(crate) fn ignored_dependencies_matcher(config: &Config) -> Option<Matcher> {
    config.update_config.ignore_dependencies
        .as_deref()
        .filter(|patterns| !patterns.is_empty())
        .map(create_matcher)
}

/// Gather the direct dependencies whose `target` version is newer than
/// the lockfile-pinned `current` version (or, per
/// [`OutdatedQuery::include_deprecated`], whose `target` is deprecated).
///
/// Registry failures abort the query with package context; dependencies whose
/// metadata has no compatible target are omitted from the result.
pub(crate) async fn collect_outdated_for_importer(
    manifest: &PackageManifest,
    lockfile: Option<&Lockfile>,
    importer_id: &str,
    config: &Config,
    http_client: &Arc<ThrottledClient>,
    query: &OutdatedQuery<'_>,
) -> miette::Result<Vec<OutdatedPackage>> {
    let run = Box::new(OutdatedRun::new(config, Arc::clone(http_client), query)?);
    Box::pin(collect_outdated_for_importer_in_run(manifest, lockfile, importer_id, query, &run))
        .await
}

pub(crate) async fn collect_outdated_for_importer_in_run(
    manifest: &PackageManifest,
    lockfile: Option<&Lockfile>,
    importer_id: &str,
    query: &OutdatedQuery<'_>,
    run: &OutdatedRun,
) -> miette::Result<Vec<OutdatedPackage>> {
    Box::pin(collect_importer_outdated_in_run(manifest, lockfile, importer_id, query, run))
        .await
        .map(|importer| importer.outdated)
}

/// An importer's outdated dependencies, and the
/// [`Declaration::package_name`] of every `package.json` dependency the query
/// checked, outdated or not.
pub(crate) struct ImporterOutdated {
    pub(crate) outdated: Vec<OutdatedPackage>,
    pub(crate) declared_package_names: HashSet<String>,
}

pub(crate) async fn collect_importer_outdated_in_run(
    manifest: &PackageManifest,
    lockfile: Option<&Lockfile>,
    importer_id: &str,
    query: &OutdatedQuery<'_>,
    run: &OutdatedRun,
) -> miette::Result<ImporterOutdated> {
    let manifest = &run.overridden_manifest(manifest, lockfile)?;
    let workspace = importer_workspace_label(manifest, importer_id, &run.config);
    let mut importer = Box::pin(collect_node_outdated_for_importer(
        manifest,
        lockfile,
        importer_id,
        &workspace,
        query,
        run,
    ))
    .await?;
    if run.config.cargo.enabled || run.config.python.enabled {
        let ecosystem_outdated = Box::pin(collect_ecosystem_outdated(
            project_dir(manifest),
            &workspace,
            query,
            &run.raw_packages,
            run,
        ))
        .await?;
        importer.outdated.extend(ecosystem_outdated);
    }
    Ok(importer)
}

async fn collect_node_outdated_for_importer(
    manifest: &PackageManifest,
    lockfile: Option<&Lockfile>,
    importer_id: &str,
    workspace: &str,
    query: &OutdatedQuery<'_>,
    run: &OutdatedRun,
) -> miette::Result<ImporterOutdated> {
    let node_patterns = patterns_for_ecosystem(&run.raw_packages, EcosystemFilterKind::Node)?;
    if !run.raw_packages.is_empty()
        && !crate::cli_args::ecosystem_deps::excludes_only(&run.raw_packages)
        && node_patterns.is_empty()
    {
        return Ok(ImporterOutdated {
            outdated: Vec::new(),
            declared_package_names: HashSet::new(),
        });
    }
    let node_matcher = (!node_patterns.is_empty()).then(|| create_matcher(&node_patterns));
    let match_names = if node_patterns.is_empty()
        && crate::cli_args::ecosystem_deps::excludes_only(&run.raw_packages)
    {
        None
    } else {
        node_matcher.as_ref().or(query.match_names)
    };
    let node_query = OutdatedQuery { match_names, ..*query };
    let current_versions =
        current_versions_from_importer(lockfile, importer_id, node_query.include_direct);
    let engine_deps = declared_engine_deps(manifest, &run.config, node_query.include_direct);
    let candidates = collect_importer_candidates(
        manifest,
        &current_versions,
        &engine_deps,
        &node_query,
        &run.catalogs,
    )?;
    importer_outdated(run, &node_query, workspace, candidates).await
}

fn importer_workspace_label(
    manifest: &PackageManifest,
    importer_id: &str,
    config: &Config,
) -> String {
    manifest
        .value()
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| ecosystem_project_name(project_dir(manifest), config))
        .unwrap_or_else(|| importer_id.to_string())
}
