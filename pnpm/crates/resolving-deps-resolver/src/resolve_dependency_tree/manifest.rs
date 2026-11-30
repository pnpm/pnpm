//! What the walk reads off a resolved package: its
//! `pkgIdWithPatchHash`, its child specs, its peer dependencies, its
//! leaf classification, and whether it is deprecated.

use pnpm_catalogs_types::Catalogs;
use pnpm_package_manifest::{
    DependencyGroup,
    engines_runtime_dependencies,
    is_truthy,
};
use pnpm_patching::get_patch_info;
use pnpm_tool_protocol::RegistryToolRequest;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::resolved_tree::PeerSet;

use super::{
    DependencySpec,
    Deprecation,
    ResolveDependencyTreeError,
    catalogs::{
        catalog_anchor,
        resolve_catalog_specifier,
    },
    dependency_is_injected,
    lock_recoverable,
    tree_ctx::TreeCtx,
};

/// Compute the `pkgIdWithPatchHash` for a freshly-resolved package:
///
/// 1. Prefix the resolver's `id` with `<name>@` when it doesn't already
///    start that way. The npm-registry resolver always returns
///    `name@version`; git / tarball / local resolvers return URL-shaped
///    ids and need the prefix so the snapshot key starts with the
///    package name.
/// 2. Look the `(name, version)` pair up in `ctx.patched_dependencies`
///    via [`get_patch_info`] (exact → unique range → wildcard).
/// 3. On a match, append `(patch_hash=<hash>)` and record the matched
///    key on `ctx.applied_patches` so the post-walk
///    `ERR_PNPM_UNUSED_PATCH` check sees the hit.
///
/// Packages whose resolver didn't supply [`pnpm_resolving_resolver_base::ResolvedPackageInfo::name_ver`]
/// use the manifest's `name` and `version`. A local directory is matched by
/// the `file:` locator its key records instead, as a frozen install reads it
/// back, so only a wildcard patch reaches it. A `link:` dependency is never
/// patched. The lookup is skipped when no version is known or no patches are
/// configured.
pub(super) async fn build_pkg_id_with_patch_hash(
    ctx: &TreeCtx,
    wanted: &pnpm_resolving_resolver_base::WantedDependency,
    result: &pnpm_resolving_resolver_base::ResolveResult,
) -> Result<String, ResolveDependencyTreeError> {
    let raw_id = result.id.as_str();
    if let Some(target) = raw_id.strip_prefix("link:") {
        // A link into the declaring package is resolved where that package
        // is placed, so it has no lockfile-relative form.
        if pnpm_lockfile::package_root_link_target(target).is_some() {
            return Ok(raw_id.to_string());
        }
        return Ok(link_pkg_id(ctx, target));
    }
    let Some((name, mut version)) = pkg_name_and_version(wanted, result)? else {
        return Ok(raw_id.to_string());
    };
    let name_prefix = format!("{name}@");
    let prefixed = if raw_id.starts_with(&name_prefix) {
        raw_id.to_string()
    } else {
        format!("{name_prefix}{raw_id}")
    };
    if matches!(result.resolution, pnpm_lockfile::LockfileResolution::Directory(_)) {
        version = prefixed[name_prefix.len()..].to_string();
    }
    // `patched_dependencies` keys carry a `name@version` shape. Bail
    // out when the resolver and manifest both omitted the version so
    // the patch lookup doesn't run a `name@""` query.
    if version.is_empty() {
        return Ok(prefixed);
    }
    let Some(groups) = ctx.patched_dependencies.as_deref() else {
        return Ok(prefixed);
    };
    let Some(patch) = get_patch_info(Some(groups), &name, &version)? else {
        return Ok(prefixed);
    };
    lock_recoverable(&ctx.workspace.policy.applied_patches).insert(patch.key.clone());
    Ok(format!("{prefixed}(patch_hash={})", patch.hash))
}

/// The name and version a package id is built from, or `None` when the
/// resolver returned neither a name nor a manifest. A manifest without a
/// `name` fails with `ERR_PNPM_MISSING_PACKAGE_NAME`.
///
/// Resolvers that learn the name from the fetched manifest (git, tarball,
/// directory) leave `name_ver` unset. The `name` is read from the manifest
/// itself and the id is prefixed regardless, so a `file:project-1` id becomes
/// `project-1@file:project-1`. Skipping the prefix would leave `(` as the
/// first paren-bearing character in the downstream depPath, which
/// `PkgNameVerPeer`'s `@`-split parser can't recover from (it finds the `@`
/// inside the peer suffix first).
fn pkg_name_and_version(
    wanted: &pnpm_resolving_resolver_base::WantedDependency,
    result: &pnpm_resolving_resolver_base::ResolveResult,
) -> Result<Option<(String, String)>, ResolveDependencyTreeError> {
    if let Some(name_ver) = result.package.name_ver.as_ref() {
        return Ok(Some((name_ver.name.to_string(), name_ver.suffix.to_string())));
    }
    let Some(manifest) = result.package.manifest.as_deref() else {
        return Ok(None);
    };
    let manifest_field = |field: &str| manifest.get(field).and_then(serde_json::Value::as_str);
    let Some(name) = manifest_field("name").filter(|name| !name.is_empty()) else {
        let specifier = wanted.bare_specifier.as_deref().unwrap_or(result.id.as_str());
        return Err(ResolveDependencyTreeError::MissingPackageName {
            specifier: display_specifier(specifier),
        });
    };
    if !is_valid_fetched_manifest_name(name) {
        return Err(ResolveDependencyTreeError::InvalidManifestName {
            id: display_pkg_id(result.id.as_str()),
            name: pnpm_network::redact_and_sanitize(name),
        });
    }
    Ok(Some((name.to_string(), manifest_field("version").unwrap_or_default().to_string())))
}

/// A `link:` id re-anchored on the lockfile directory, so the same external
/// target renders the same way from every importer.
fn link_pkg_id(ctx: &TreeCtx, target: &str) -> String {
    let relative_target = ctx.importer.link_anchor
        .target_relative_to_lockfile_root(target)
        .unwrap_or_else(|| lockfile_relative_target(ctx, target));
    let relative_target = if relative_target.is_empty() { "." } else { &relative_target };
    format!("link:{relative_target}")
}

/// The fallback for a target the anchor cannot express: normalize it against
/// the project directory and diff it against the lockfile directory.
fn lockfile_relative_target(ctx: &TreeCtx, target: &str) -> String {
    let target = std::path::Path::new(target);
    let absolute_target = if target.is_absolute() {
        pnpm_fs::lexical_normalize(target)
    } else {
        pnpm_fs::lexical_normalize(&ctx.options.base.project.project_dir.join(target))
    };
    pathdiff::diff_paths(&absolute_target, &ctx.importer.lockfile_dir)
        .unwrap_or(absolute_target)
        .display()
        .to_string()
        .replace('\\', "/")
}

/// [`manifest_child_specs`] of `result`'s own manifest.
pub(super) fn extract_children(
    result: &pnpm_resolving_resolver_base::ResolveResult,
) -> Result<Vec<DependencySpec>, ResolveDependencyTreeError> {
    let Some(manifest) = result.package.manifest.as_ref() else { return Ok(Vec::new()) };
    manifest_child_specs(manifest, &render_parent(result))
}

/// The child dependency specs the resolver walks for a package whose
/// manifest is `manifest`: its `dependencies` + `optionalDependencies`.
///
/// Peer dependencies are **not** walked as regular edges here, they're
/// hoisted to the importer level by the
/// [`fn@crate::resolve_importer`] orchestrator (which calls [`extend_tree`]
/// with the hoist-picker's output) so a peer ends up shared across
/// every consumer, not nested under each one.
///
/// Peers are still recorded on [`ResolvedPackage::peer_set`]
/// so the peer-resolution stage
/// can compute the correct depPath suffix once everything is walked.
///
/// Each entry carries `optional` and `injected` flags from the manifest.
/// The walker propagates `optional` through `current_is_optional` so
/// [`ResolvedPackage::optional`] reflects whether every path to the node
/// went through an optional edge. `injected` selects the hard-linked
/// `file:` resolution for a workspace dependency.
///
/// npm merges `optionalDependencies` into `dependencies` at publish
/// time, so registry manifests routinely list the same name in both.
///
/// Bundled names are dropped: npm ships them inside the package's own
/// tarball, so resolving them again would install a second copy the
/// package never loads.
///
/// `parent` names the package in an invalid-alias error.
///
/// [`extend_tree`]: crate::extend_tree
/// [`ResolvedPackage::peer_set`]: crate::ResolvedPackage::peer_set
/// [`ResolvedPackage::optional`]: crate::ResolvedPackage::optional
pub fn manifest_child_specs(
    manifest: &Value,
    parent: &str,
) -> Result<Vec<DependencySpec>, ResolveDependencyTreeError> {
    let bundled = bundled_dependency_names(manifest);
    let mut out = Vec::new();
    collect_deps(manifest, DependencyGroup::Prod, parent, &bundled, &mut out)?;
    let mut optional = Vec::new();
    collect_deps(manifest, DependencyGroup::Optional, parent, &bundled, &mut optional)?;
    if !optional.is_empty() {
        let dependency_positions: HashMap<String, usize> = out
            .iter()
            .enumerate()
            .map(|(index, spec)| (spec.alias.clone(), index))
            .collect();
        for spec in optional {
            match dependency_positions.get(&spec.alias) {
                Some(&index) => out[index].optional = true,
                None => out.push(spec),
            }
        }
    }
    for (name, specifier) in engines_runtime_dependencies(manifest, "engines", "dependencies") {
        out.push(DependencySpec {
            alias: name.to_string(),
            bare_specifier: specifier,
            optional: false,
            injected: false,
        });
    }
    out.sort_unstable();
    Ok(out)
}

pub fn declared_specifiers(
    manifest: &Value,
    parent: &str,
) -> Result<pnpm_lockfile::DeclaredSpecifiers, ResolveDependencyTreeError> {
    let children = manifest_child_specs(manifest, parent)?;
    let group = |group: DependencyGroup| {
        let specifiers: std::collections::HashMap<String, String> = children
            .iter()
            .filter(|child| child.optional == matches!(group, DependencyGroup::Optional))
            .map(|child| (child.alias.clone(), child.bare_specifier.clone()))
            .collect();
        (!specifiers.is_empty()).then_some(specifiers)
    };
    let injected: std::collections::BTreeSet<String> = children
        .iter()
        .filter(|child| child.injected)
        .map(|child| child.alias.clone())
        .collect();
    Ok(pnpm_lockfile::DeclaredSpecifiers {
        dependencies: group(DependencyGroup::Prod),
        optional_dependencies: group(DependencyGroup::Optional),
        injected: (!injected.is_empty()).then_some(injected),
    })
}

/// The dependency names a manifest declares as bundled, read from
/// `bundledDependencies` with `bundleDependencies` as the fallback
/// spelling. `true` stands for "every entry in `dependencies`".
fn bundled_dependency_names(manifest: &Value) -> HashSet<&str> {
    let bundled = ["bundledDependencies", "bundleDependencies"]
        .into_iter()
        .find_map(|key| {
            manifest
                .get(key)
                .filter(|value| !value.is_null())
        });
    match bundled {
        Some(Value::Bool(true)) => manifest
            .get("dependencies")
            .and_then(Value::as_object)
            .map(|map| map.keys().map(String::as_str).collect())
            .unwrap_or_default(),
        Some(Value::Array(names)) => names
            .iter()
            .filter_map(Value::as_str)
            .collect(),
        _ => HashSet::default(),
    }
}

/// Dependency names are validated before the bundled filter runs, so a
/// manifest with an unusable alias is rejected whether or not the
/// package bundles that alias.
fn collect_deps(
    manifest: &Value,
    group: DependencyGroup,
    parent: &str,
    bundled: &HashSet<&str>,
    out: &mut Vec<DependencySpec>,
) -> Result<(), ResolveDependencyTreeError> {
    let Some(map) = manifest.get::<&str>(group.into()).and_then(Value::as_object) else {
        return Ok(());
    };
    let optional = match group {
        DependencyGroup::Optional => true,
        DependencyGroup::Prod | DependencyGroup::Dev | DependencyGroup::Peer => false,
    };
    for (name, range) in map {
        let Some(range_str) = range.as_str() else {
            continue;
        };
        if !crate::is_valid_dependency_alias(name) {
            return Err(ResolveDependencyTreeError::InvalidDependencyName {
                parent: parent.to_string(),
                alias: name.clone(),
            });
        }
        if bundled.contains(name.as_str()) {
            continue;
        }
        if RegistryToolRequest::of_dependency(name, range_str).is_some() {
            return Err(ResolveDependencyTreeError::RegistryToolInDependency {
                parent: parent.to_string(),
                alias: name.clone(),
                specifier: range_str.to_string(),
            });
        }
        out.push(DependencySpec {
            alias: name.clone(),
            bare_specifier: range_str.to_string(),
            optional,
            injected: dependency_is_injected(manifest, name),
        });
    }
    Ok(())
}

fn render_parent(result: &pnpm_resolving_resolver_base::ResolveResult) -> String {
    if let Some(name_ver) = result.package.name_ver.as_ref() {
        format!(r#"Package "{}@{}""#, name_ver.name, name_ver.suffix)
    } else {
        format!(r#"Package "{}""#, result.id)
    }
}

/// Classify the manifest through [`PeerSet::from_manifest`] and resolve any
/// catalog ranges of its taken peers. Declared ranges stay as written.
pub(super) fn extract_peer_dependencies(
    result: &pnpm_resolving_resolver_base::ResolveResult,
    peer_shadowed: &HashSet<String>,
    catalogs: Option<&Catalogs>,
    catalogs_dir: Option<&std::path::Path>,
    lockfile_dir: &std::path::Path,
) -> Result<PeerSet, ResolveDependencyTreeError> {
    let Some(manifest) = result.package.manifest.as_ref() else { return Ok(PeerSet::default()) };
    let mut peer_set = PeerSet::from_manifest(manifest, |name| peer_shadowed.contains(name));
    if let Some(catalogs) = catalogs {
        let declaring_dir = super::declaring_manifest_dir(lockfile_dir, result);
        let anchor = catalog_anchor(catalogs_dir, declaring_dir.as_deref());
        peer_set = peer_set.try_map_taken_ranges(|name, range| {
            resolve_catalog_specifier(name.to_string(), range, catalogs, anchor)
                .map(|(_, range)| range)
        })?;
    }
    // A peer the package's own dependency shadows is never installed, and
    // that dependency is checked with the package's other children.
    let peers = peer_set
        .taken()
        .iter()
        .map(|(name, peer)| (name.as_str(), peer.version.as_str()));
    reject_registry_tools(result, peers)?;
    Ok(peer_set)
}

/// Reject a registry tool among what the package `result` resolved asks
/// for. An auto-installed peer would otherwise put one in the project that
/// depends on the package.
pub(super) fn reject_registry_tools<'a>(
    result: &pnpm_resolving_resolver_base::ResolveResult,
    wanted: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<(), ResolveDependencyTreeError> {
    let tool = wanted
        .into_iter()
        .find(|(alias, specifier)| RegistryToolRequest::of_dependency(alias, specifier).is_some());
    match tool {
        Some((alias, specifier)) => Err(ResolveDependencyTreeError::RegistryToolInDependency {
            parent: render_parent(result),
            alias: alias.to_string(),
            specifier: specifier.to_string(),
        }),
        None => Ok(()),
    }
}

/// `true` when the package has no `dependencies`, `optionalDependencies`,
/// `peerDependencies`, or `peerDependenciesMeta`.
///
/// Conservatively returns `false` when the manifest is missing,
/// collapsing onto a leaf `NodeId` would claim knowledge of children
/// there is none of. Resolutions reaching here always carry one, real
/// or synthesized by `walk::fallback_manifest`.
pub(super) fn pkg_is_leaf(result: &pnpm_resolving_resolver_base::ResolveResult) -> bool {
    let Some(manifest) = result.package.manifest.as_ref() else { return false };
    is_empty_or_absent(manifest.get("dependencies"))
        && is_empty_or_absent(manifest.get("optionalDependencies"))
        && is_empty_or_absent(manifest.get("peerDependencies"))
        && is_empty_or_absent(manifest.get("peerDependenciesMeta"))
}

fn is_empty_or_absent(value: Option<&Value>) -> bool {
    value.and_then(Value::as_object).is_none_or(serde_json::Map::is_empty)
}

/// Report a package the walk just added to the graph: tell
/// [`crate::WorkspaceResolveHooks::resolved_package`] and emit its
/// deprecation, if any.
pub(super) fn report_created_package(
    ctx: &TreeCtx,
    result: &pnpm_resolving_resolver_base::ResolveResult,
    id: &str,
    depth: i32,
) {
    if let Some(resolved_package) = ctx.workspace.hooks.resolved_package.as_ref() {
        resolved_package(id);
    }
    emit_deprecation_if_needed(ctx, result, id, depth);
}

/// Emits a [`Deprecation`] when a newly-resolved package's manifest is marked
/// deprecated and the version is not covered by `allowedDeprecatedVersions`.
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "`id` is copied only for a deprecated package that no policy allows, after the early returns, and callers reuse it, so an owned parameter would allocate on every call."
    )
)]
fn emit_deprecation_if_needed(
    ctx: &TreeCtx,
    result: &pnpm_resolving_resolver_base::ResolveResult,
    id: &str,
    depth: i32,
) {
    if !is_deprecated_in_manifest(result.package.manifest.as_deref()) {
        return;
    }
    let Some((pkg_name, pkg_version)) = deprecated_pkg_name_ver(result) else {
        return;
    };
    if is_deprecation_allowed(
        &pkg_name,
        &pkg_version,
        &ctx.workspace.policy.allowed_deprecated_versions,
    ) {
        return;
    }
    let Some(log) = ctx.workspace.hooks.deprecation_log.as_ref() else {
        return;
    };
    log(Deprecation {
        pkg_name,
        pkg_version,
        pkg_id: id.to_string(),
        prefix: ctx.options.base.project.project_dir.display().to_string(),
        depth,
        non_deprecated_alternative: result.package.non_deprecated_alternative.clone(),
    });
}

/// A registry manifest spells the deprecation as the notice itself and a
/// manifest synthesized from the lockfile as the flag pnpm records there, so
/// the field is read for truthiness. A missing manifest, an absent field, and
/// an empty notice all count as not deprecated.
fn is_deprecated_in_manifest(manifest: Option<&Value>) -> bool {
    manifest
        .and_then(|manifest| manifest.get("deprecated"))
        .is_some_and(is_truthy)
}

/// The name/version a `pnpm:deprecation` payload reports:
/// [`pnpm_resolving_resolver_base::ResolvedPackageInfo::name_ver`] when the resolver filled it, otherwise
/// the manifest's `name`/`version`, the canonical source for non-npm
/// resolutions (see the `name_ver` field doc). `None`, suppressing the
/// warning, when neither carries both fields.
///
/// [`pnpm_resolving_resolver_base::ResolvedPackageInfo::name_ver`]: pnpm_resolving_resolver_base::ResolvedPackageInfo::name_ver
fn deprecated_pkg_name_ver(
    result: &pnpm_resolving_resolver_base::ResolveResult,
) -> Option<(String, String)> {
    if let Some(nv) = result.package.name_ver.as_ref() {
        return Some((nv.name.to_string(), nv.suffix.to_string()));
    }
    let manifest = result.package.manifest.as_deref()?;
    let name = manifest.get("name")?.as_str()?;
    let version = manifest.get("version")?.as_str()?;
    Some((name.to_string(), version.to_string()))
}

/// Whether `pkg_name@pkg_version` satisfies its entry in the
/// `pnpm.allowedDeprecatedVersions` map, matching the TS check at
/// [`pnpm11/installing/deps-resolver/src/addResolvedPackageToGraph.ts:125`](https://github.com/pnpm/pnpm/blob/664d81d95b84d7fca2f91f737c5ab56e3784a81e/pnpm11/installing/deps-resolver/src/addResolvedPackageToGraph.ts#L125).
fn is_deprecation_allowed(
    pkg_name: &str,
    pkg_version: &str,
    allowed_deprecated_versions: &BTreeMap<String, String>,
) -> bool {
    let Some(range_str) = allowed_deprecated_versions.get(pkg_name) else {
        return false;
    };
    let Ok(range) = range_str.parse::<node_semver::Range>() else {
        return false;
    };
    let Ok(version) = pkg_version.parse::<node_semver::Version>() else {
        return false;
    };
    range.satisfies(&version)
}

/// Provenance tags that count as non-exotic for `blockExoticSubdeps`.
const NON_EXOTIC_RESOLVED_VIA: &[&str] = &[
    "custom-resolver",
    "github.com/denoland/deno",
    "github.com/oven-sh/bun",
    "jsr-registry",
    "local-filesystem",
    "named-registry",
    "nodejs.org",
    "npm-registry",
    "workspace",
];

pub(super) fn is_exotic_resolved_via(resolved_via: &str) -> bool {
    !NON_EXOTIC_RESOLVED_VIA.contains(&resolved_via)
}

/// A specifier for an error message. An HTTP URL also loses its fragment,
/// which a git specifier needs to name its commit.
fn display_specifier(specifier: &str) -> String {
    if pnpm_network::has_http_scheme(specifier) {
        pnpm_network::redact_url_for_display(specifier)
    } else {
        display_pkg_id(specifier)
    }
}

/// A resolver id for an error message. A URL id of any scheme, such as
/// `git+https:`, loses its credentials and its query, which can carry a token.
fn display_pkg_id(id: &str) -> String {
    let redacted = pnpm_network::redact_and_sanitize(id);
    match redacted.split_once('?') {
        Some((before_query, _)) if redacted.contains("://") => before_query.to_string(),
        _ => redacted,
    }
}

/// Whether a fetched manifest's `name` may prefix a package id. The name
/// comes from the package itself, so it must not carry an `@` that reads as
/// a version separator or a parenthesis that reads as a peer suffix.
fn is_valid_fetched_manifest_name(name: &str) -> bool {
    pnpm_package_name::is_valid_old_npm_package_name(name) && !name.contains(['(', ')'])
}

#[cfg(test)]
mod tests;
