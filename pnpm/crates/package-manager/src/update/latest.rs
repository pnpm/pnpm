use super::{
    UpdateError,
    catalogs::{
        CatalogCtx,
        effective_specifier,
    },
    seed_policy::LockedImporter,
};
use crate::{
    package_manifest_prefix,
    resolution_policy::{
        PickPolicy,
        create_configured_registry_resolver,
    },
};
use jiff::Timestamp;
use node_semver::{
    Range,
    Version,
};
use pnpm_config::{
    Config,
    version_policy::PackageVersionPolicy,
};
use pnpm_lockfile_preferred_versions::get_version_selector_type;
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::PackageManifest;
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use pnpm_resolving_default_resolver::DefaultResolver;
use pnpm_resolving_resolver_base::{
    ResolveOptions,
    ResolveResult,
    Resolver,
    UpdateBehavior,
    VersionSelectorType,
    WantedDependency,
};
use std::sync::Arc;

/// `--latest` and `--tag` reach past the declared range by design, which a
/// manifest that keeps its specifiers can't record, so the update stays
/// inside the range and says so once per project, naming the flag as the
/// user passed it (`--latest`, `--tag next`). Emits nothing when neither
/// flag is set.
pub(super) fn emit_range_flag_ignored<Reporter: self::Reporter>(
    version: super::UpdateVersionOptions<'_>,
    manifest: &PackageManifest,
) {
    let flag = match version.tag {
        _ if version.latest => "--latest".to_string(),
        Some(tag) => format!("--tag {tag}"),
        None => return,
    };
    Reporter::emit(&LogEvent::Pnpm(PnpmLog {
        level: LogLevel::Warn,
        message: format!(
            r#"Ignoring "{flag}": the manifest keeps its version ranges when updating without saving, so dependencies were updated within them instead."#,
        ),
        prefix: package_manifest_prefix(manifest),
    }));
}
/// The `--latest` inputs that are the same for every direct dependency of a
/// project, gathered so [`latest_specifier`] takes them as one argument.
pub(super) struct LatestRewriteCtx<'a, 'borrow> {
    pub(super) manifest: &'borrow PackageManifest,
    pub(super) config: &'a Config,
    pub(super) http_client_arc: &'borrow Arc<ThrottledClient>,
    pub(super) resolution_observer: Option<&'borrow Arc<dyn crate::ResolutionObserver>>,
    pub(super) range_spec_style: RangeSpecStyle,
    pub(super) lockfile_only: bool,
    pub(super) locked: LockedImporter<'borrow>,
}
/// The specifier `--latest` should write for `name`, or `None` when no
/// resolver claims the dependency and its manifest entry therefore stands.
///
/// The answer is the resolvers': the chain is asked to resolve the
/// dependency with [`UpdateBehavior::Latest`], and whichever resolver
/// claims it reports back the specifier its own protocol round-trips to,
/// the npm picker takes the higher of the declared range and the `latest`
/// tag, the `runtime:` resolvers re-resolve within the spec the manifest
/// already declares, and the local resolvers echo their spec unchanged.
/// Nothing here needs to know which protocols those are.
pub(super) async fn latest_specifier(
    ctx: &LatestRewriteCtx<'_, '_>,
    chain: &mut Option<LatestResolverChain>,
    catalog_ctx: &mut Option<CatalogCtx>,
    name: &str,
    previous: &str,
) -> Result<Option<String>, UpdateError> {
    let effective = effective_specifier(catalog_ctx, ctx.manifest, ctx.config, previous, name)?;
    // `preserveWorkspaceProtocol` is always on under `update --latest`, so a
    // `workspace:` entry keeps its text whatever version the workspace
    // package is at. Asking the chain would also hand the npm resolver a
    // spec it answers only against the install's workspace-package map,
    // which manifest preparation has not built.
    if effective.starts_with("workspace:") {
        return Ok(None);
    }
    // A dist-tag names no version of its own, so the version behind it moving
    // leaves the declaration saying exactly what was asked for. Rewriting it
    // to that version would drop the instruction to track the tag.
    if get_version_selector_type(&effective) == Some(VersionSelectorType::Tag) {
        return Ok(None);
    }
    let resolved = resolve_latest(ctx, chain, name, &effective).await?;
    // A resolver that reports back what the manifest already says has
    // nothing to rewrite. Recording it anyway would mark the manifest dirty
    // and persist it, which for a `runtime:` dependency means rewriting the
    // entry into `devEngines.runtime`, a change the user never asked for.
    Ok(resolved
        .and_then(|result| result.normalized_bare_specifier)
        .filter(|specifier| *specifier != effective))
}
/// The version dist tag `tag` names for `name`, or `None` when no resolver
/// in the chain claims the dependency.
///
/// An explicit `<name>@<tag>` selector asks for the version behind exactly
/// that tag, so (unlike [`latest_specifier`], which reaches for whichever
/// of the declared range and the `latest` tag is higher) the tag is the
/// whole specifier resolved here. The `previous` specifier only tells which
/// version the project uses when the lockfile does not.
pub(super) async fn tag_version(
    ctx: &LatestRewriteCtx<'_, '_>,
    chain: &mut Option<LatestResolverChain>,
    name: &str,
    previous: &str,
    tag: &str,
) -> Result<Option<Version>, UpdateError> {
    let chain = ensure_latest_resolver_chain(chain, ctx)?;
    let wanted = WantedDependency {
        alias: Some(name.to_string()),
        bare_specifier: Some(tag.to_string()),
        ..WantedDependency::default()
    };
    let opts = ctx.tag_resolve_options(chain, (name, previous), tag.to_string());
    let resolved = Resolver::resolve(&chain.resolver, &wanted, &opts).await
        .map_err(|error| UpdateError::ResolveTag {
            name: name.to_string(),
            tag: tag.to_string(),
            error,
        })?;
    Ok(resolved.and_then(|result| result.package.name_ver).map(|name_ver| name_ver.suffix))
}
/// The version `--latest` picks for a dependency whose resolution answers to
/// `spec`, for an update that moves an override, the override's own value:
/// the higher of that range and the `latest` tag, the same pick
/// [`latest_specifier`] makes for a declaration.
pub(super) async fn latest_version_for_spec(
    ctx: &LatestRewriteCtx<'_, '_>,
    chain: &mut Option<LatestResolverChain>,
    name: &str,
    spec: &str,
) -> Result<Option<Version>, UpdateError> {
    let resolved = resolve_latest(ctx, chain, name, spec).await?;
    Ok(resolved.and_then(|result| result.package.name_ver).map(|name_ver| name_ver.suffix))
}
/// Resolve `name` at `spec` with `--latest`'s selection, or `None` when no
/// resolver in the chain claims the dependency. The spec being resolved is
/// also the one whose operator a rewrite keeps, so it doubles as the
/// previous specifier.
async fn resolve_latest(
    ctx: &LatestRewriteCtx<'_, '_>,
    chain: &mut Option<LatestResolverChain>,
    name: &str,
    spec: &str,
) -> Result<Option<ResolveResult>, UpdateError> {
    let chain = ensure_latest_resolver_chain(chain, ctx)?;
    let wanted = WantedDependency {
        alias: Some(name.to_string()),
        bare_specifier: Some(spec.to_string()),
        prev_specifier: Some(spec.to_string()),
        ..WantedDependency::default()
    };
    let opts = ctx.resolve_options(chain, (name, spec));
    Resolver::resolve(&chain.resolver, &wanted, &opts).await
        .map_err(|error| UpdateError::ResolveLatest { name: name.to_string(), error })
}
/// The resolvers that can answer "what is the latest for this dependency",
/// built on first use so an update whose deps are all local opens no
/// client. Deliberately excludes the git, tarball and local-path
/// resolvers: they have no notion of a `latest`, and asking them would
/// clone or download during manifest preparation only to be told the
/// specifier stands.
pub(super) struct LatestResolverChain {
    resolver: DefaultResolver,
    published_by: Option<Timestamp>,
    published_by_exclude: Option<PackageVersionPolicy>,
}
pub(super) fn ensure_latest_resolver_chain<'chain>(
    chain: &'chain mut Option<LatestResolverChain>,
    ctx: &LatestRewriteCtx<'_, '_>,
) -> Result<&'chain LatestResolverChain, UpdateError> {
    if chain.is_none() {
        let extra_excludes = ctx.resolution_observer.and_then(|observer| {
            observer.minimum_release_age_exclude_override()
        });
        let policy =
            PickPolicy::from_config_with_extra_excludes(ctx.config, extra_excludes.as_deref())
                .map_err(UpdateError::MinimumReleaseAgeExclude)?;
        let resolver = create_configured_registry_resolver(
            ctx.config,
            Arc::clone(ctx.http_client_arc),
            &policy,
        )
        .map_err(UpdateError::InvalidNamedRegistry)?;
        *chain = Some(LatestResolverChain {
            resolver,
            published_by: policy.published_by,
            published_by_exclude: policy.published_by_exclude,
        });
    }
    Ok(chain.as_ref().expect("chain initialized above"))
}
/// Whether `bare_specifier` is a `workspace:` spec that points at a local
/// path (e.g. `workspace:../packages/foo/dist`) rather than a version range
/// (`workspace:*`, `workspace:^1.0.0`). Such specs are preserved verbatim on
/// `--latest` instead of being resolved against the registry, since the path
/// may target a publish directory that a normalized range would drop.
///
/// These are kept out of the registry-resolution path via
/// `preserveWorkspaceProtocol`, which is always on under `update --latest`
/// (the override that derives it from `linkWorkspacePackages` only runs under
/// `--workspace`, and `--workspace` cannot be combined with `--latest`).
pub(crate) fn is_workspace_local_path_specifier(bare_specifier: &str) -> bool {
    let Some(pref) = bare_specifier.strip_prefix("workspace:") else {
        return false;
    };
    let is_windows_drive = {
        let mut chars = pref.chars();
        chars.next().is_some_and(|first| first.is_ascii_alphabetic()) && chars.next() == Some(':')
    };
    pref.starts_with('.') || pref.starts_with('/') || pref.starts_with("~/") || is_windows_drive
}

impl LatestRewriteCtx<'_, '_> {
    fn tag_resolve_options(
        &self,
        chain: &LatestResolverChain,
        (name, previous): (&str, &str),
        tag: String,
    ) -> ResolveOptions {
        let manifest_dir = self.manifest
            .path()
            .parent()
            .expect("manifest path always has a parent dir")
            .to_path_buf();
        ResolveOptions {
            project: pnpm_resolving_resolver_base::ResolverProjectOptions {
                project_dir: manifest_dir.clone(),
                lockfile_dir: manifest_dir,
                ..Default::default()
            },
            version: pnpm_resolving_resolver_base::VersionSelectionOptions {
                default_tag: Some(tag),
                version_in_use: self.locked
                    .version_of(name, previous)
                    .or_else(|| Range::parse(previous).ok()?.min_version()),
                ..Default::default()
            },
            refresh: pnpm_resolving_resolver_base::ResolutionRefreshOptions {
                dry_run: self.lockfile_only,
                ..Default::default()
            },
            policy: pnpm_resolving_resolver_base::ResolutionPolicyOptions {
                published_by: chain.published_by,
                published_by_exclude: chain.published_by_exclude.clone(),
                ..Default::default()
            },
            ..ResolveOptions::default()
        }
    }

    fn resolve_options(
        &self,
        chain: &LatestResolverChain,
        (name, spec): (&str, &str),
    ) -> ResolveOptions {
        let manifest_dir = self.manifest
            .path()
            .parent()
            .expect("manifest path always has a parent dir")
            .to_path_buf();
        ResolveOptions {
            project: pnpm_resolving_resolver_base::ResolverProjectOptions {
                project_dir: manifest_dir.clone(),
                lockfile_dir: manifest_dir,
                ..Default::default()
            },
            version: pnpm_resolving_resolver_base::VersionSelectionOptions {
                default_tag: Some("latest".to_string()),
                version_in_use: self.locked.version_of(name, spec),
                ..Default::default()
            },
            refresh: pnpm_resolving_resolver_base::ResolutionRefreshOptions {
                update: UpdateBehavior::Latest,
                dry_run: self.lockfile_only,
                ..Default::default()
            },
            policy: pnpm_resolving_resolver_base::ResolutionPolicyOptions {
                published_by: chain.published_by,
                published_by_exclude: chain.published_by_exclude.clone(),
                ..Default::default()
            },
            locked_package_policy: pnpm_resolving_resolver_base::LockedPackagePolicy::Verify,
            requires_original_manifest: false,
            locked_manifest_stands_in: false,
            specifier: pnpm_resolving_resolver_base::ResolverSpecifierOptions {
                calc_specifier: true,
                range_spec_style: Some(self.range_spec_style),
                ..Default::default()
            },
        }
    }
}
