use super::{
    AddError,
    AddResolveInputs,
    registry::{
        add_pick_policy,
        explicit_registry_pick_options,
        package_registry,
    },
    specifier::{
        SaveOrigin,
        SaveSpecifier,
        declared_specifier,
    },
};
use crate::resolution_policy::pick_package_context;
use pnpm_package_manifest::PackageManifest;
use pnpm_registry::PackageVersion;
use pnpm_resolving_npm_resolver::{
    FetchMetadataError,
    PickPackageError,
    calc_version_range,
    parse_bare_specifier,
    pick_matching_local_version_or_null,
    pick_package,
};
use std::sync::Arc;

pub(super) async fn resolve_types_selector(
    package_name: &str,
    saved: &SaveSpecifier,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<Option<String>, AddError> {
    if !should_resolve_types(package_name, saved, inputs) {
        return Ok(None);
    }
    let types_alias = types_package_name(package_name);
    if types_already_requested(&types_alias, manifest, inputs) {
        return Ok(None);
    }
    let Some(specifier) = catalog_specifier(package_name, &saved.specifier, inputs) else {
        return Ok(None);
    };
    let local_target = matching_local_target(package_name, specifier, inputs);
    if prefer_local_workspace(local_target.is_some(), inputs) {
        return Ok(None);
    }
    let Some((package, registry)) =
        pick_runtime_for_types(package_name, specifier, local_target.as_ref(), manifest, inputs)
            .await?
    else {
        return Ok(None);
    };
    if package.name.starts_with("@types/") || has_bundled_types(&package) {
        return Ok(None);
    }
    let types_name = types_package_name(&package.name);
    if !can_discover_types(&registry, &types_name, inputs) {
        return Ok(None);
    }
    resolve_companion_selector(&types_alias, &types_name, inputs).await
}

pub(super) fn should_resolve_types(
    package_name: &str,
    saved: &SaveSpecifier,
    inputs: &AddResolveInputs<'_, '_>,
) -> bool {
    inputs.add.save_types
        && !inputs.add.config.offline
        && !matches!(saved.origin, SaveOrigin::Workspace)
        && !package_name.starts_with("@types/")
}

struct LocalWorkspaceTarget {
    name: String,
    version: String,
}

fn matching_local_target(
    package_name: &str,
    specifier: &str,
    inputs: &AddResolveInputs<'_, '_>,
) -> Option<LocalWorkspaceTarget> {
    if !inputs.add.config.link_workspace_packages.enabled_at_depth(0) {
        return None;
    }
    let registry = package_registry(inputs.add.config, package_name);
    let parsed = parse_bare_specifier(specifier, Some(package_name), "latest", &registry)
        .filter(|spec| spec.normalized_bare_specifier.is_none())?;
    let versions = inputs.workspace_packages?.get(&parsed.name)?;
    let version = pick_matching_local_version_or_null(versions, &parsed)?;
    Some(LocalWorkspaceTarget { name: parsed.name, version })
}

fn prefer_local_workspace(has_local_target: bool, inputs: &AddResolveInputs<'_, '_>) -> bool {
    has_local_target
        && inputs.add.config.prefer_workspace_packages
        && inputs.add.config.trust_policy != pnpm_config::TrustPolicy::NoDowngrade
}

async fn pick_runtime_for_types(
    package_name: &str,
    specifier: &str,
    local_target: Option<&LocalWorkspaceTarget>,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<Option<(Arc<PackageVersion>, String)>, AddError> {
    let preferred_versions = inputs.preferred_versions(manifest);
    let picked = match pick_types_metadata(
        package_name,
        specifier,
        inputs,
        Some(preferred_versions),
    )
    .await
    {
        Ok(Some(picked)) => picked,
        Ok(None) => return Ok(None),
        Err(AddError::ResolveSpec(_)) if local_target.is_some() => return Ok(None),
        Err(error) => return Err(error),
    };
    if local_shadows_picked(&picked.0, local_target, inputs) {
        return Ok(None);
    }
    Ok(Some(picked))
}

fn local_shadows_picked(
    picked: &PackageVersion,
    local_target: Option<&LocalWorkspaceTarget>,
    inputs: &AddResolveInputs<'_, '_>,
) -> bool {
    if !inputs.add.config.link_workspace_packages.enabled_at_depth(0) {
        return false;
    }
    let exact_match = inputs.workspace_packages
        .and_then(|packages| packages.get(picked.name.as_str()))
        .is_some_and(|versions| versions.contains_key(&picked.version.to_string()));
    let higher_or_equal = local_target
        .filter(|target| target.name == picked.name.as_str())
        .map(|target| target.version.as_str())
        .map(str::parse::<node_semver::Version>)
        .and_then(Result::ok)
        .is_some_and(|local| local >= picked.version);
    exact_match || higher_or_equal
}

fn can_discover_types(registry: &str, types_name: &str, inputs: &AddResolveInputs<'_, '_>) -> bool {
    inputs.add.config.registries_by_scope.contains_key("@types")
        || registry.trim_end_matches('/')
            == package_registry(inputs.add.config, types_name).trim_end_matches('/')
}

async fn resolve_companion_selector(
    types_alias: &str,
    types_name: &str,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<Option<String>, AddError> {
    let catalog_name = crate::per_dep_catalog_name(None, inputs.owned.save_catalog_name.as_deref());
    let catalog_entry = inputs.catalogs
        .get(catalog_name)
        .and_then(|entries| entries.get(types_alias));
    let specifier = catalog_entry.map_or("latest", String::as_str);
    let types_package = match pick_types_metadata(types_name, specifier, inputs, None).await {
        Ok(package) => package.filter(|(package, _registry)| package.deprecated.is_none()),
        Err(AddError::ResolveSpec(error)) if is_not_found(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(types_package.map(|(package, _registry)| {
        if catalog_entry.is_some() {
            return types_alias.to_string();
        }
        let range = calc_version_range(&package.version, None, None, inputs.add.range_spec_style);
        if types_alias == types_name {
            format!("{types_alias}@{range}")
        } else {
            format!("{types_alias}@npm:{types_name}@{range}")
        }
    }))
}

fn types_already_requested(
    name: &str,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> bool {
    declared_specifier(manifest, name).is_some()
        || inputs.add.package_names
            .iter()
            .any(|selector| {
                pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency(
                    selector.strip_prefix("npm:").unwrap_or(selector),
                )
                .alias
                .as_deref()
                    == Some(name)
            })
}

fn catalog_specifier<'a>(
    name: &str,
    specifier: &'a str,
    inputs: &'a AddResolveInputs<'_, '_>,
) -> Option<&'a str> {
    match pnpm_catalogs_protocol_parser::parse_catalog_protocol(specifier) {
        Some(catalog) => inputs.catalogs
            .get(catalog)?
            .get(name)
            .map(String::as_str),
        None => Some(specifier),
    }
}

async fn pick_types_metadata(
    name: &str,
    specifier: &str,
    inputs: &AddResolveInputs<'_, '_>,
    preferred_versions: Option<&pnpm_resolving_resolver_base::PreferredVersions>,
) -> Result<Option<(Arc<PackageVersion>, String)>, AddError> {
    let registry = package_registry(inputs.add.config, name);
    let Some(spec) = parse_bare_specifier(specifier, Some(name), "latest", &registry)
        .filter(|spec| spec.normalized_bare_specifier.is_none())
    else {
        return Ok(None);
    };
    let registry = package_registry(inputs.add.config, &spec.name);
    let policy = add_pick_policy(inputs, &spec.name)?;
    let context = pick_package_context(
        inputs.add.http_client,
        inputs.add.config,
        &policy,
        &inputs.resolution.meta_cache,
        &inputs.resolution.fetch_locker,
        inputs.resolution.store_view(inputs.add.config),
    );
    let options = explicit_registry_pick_options(
        inputs.add.config,
        &registry,
        &policy,
        preferred_versions.and_then(|preferred| preferred.get(&spec.name)),
    );
    pick_package(&context, &spec, &options).await
        .map(|result| result.picked_package.map(|package| (package, registry)))
        .map_err(Box::new)
        .map_err(AddError::ResolveSpec)
}

fn types_package_name(name: &str) -> String {
    match name.strip_prefix('@') {
        Some(scoped) => format!("@types/{}", scoped.replace('/', "__")),
        None => format!("@types/{name}"),
    }
}

fn has_bundled_types(package: &PackageVersion) -> bool {
    ["types", "typings"]
        .iter()
        .any(|field| {
            package.other
                .get(*field)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| !path.is_empty())
        })
        || package.other.get("exports").is_some_and(exports_types)
}

fn exports_types(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(exports) => exports
            .iter()
            .any(|(condition, target)| {
                ((condition == "types" || condition.starts_with("types@"))
                    && has_export_target(target))
                    || exports_types(target)
            }),
        serde_json::Value::Array(targets) => targets.iter().any(exports_types),
        _ => false,
    }
}

fn has_export_target(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(path) => !path.is_empty(),
        serde_json::Value::Array(targets) => targets.iter().any(has_export_target),
        serde_json::Value::Object(conditions) => conditions.values().any(has_export_target),
        _ => false,
    }
}

fn is_not_found(error: &PickPackageError) -> bool {
    match error {
        PickPackageError::Fetch(FetchMetadataError::Network { error, .. }) => error
            .status()
            .is_some_and(|status| status.as_u16() == 404),
        PickPackageError::Fetch(FetchMetadataError::Unpublished { .. }) => true,
        _ => false,
    }
}
