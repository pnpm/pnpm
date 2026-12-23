//! Bring the config dependencies of an env lockfile resolved for other
//! platforms in line with `supportedArchitectures.resolve`.

use super::{
    ResolveRequest,
    pkg_key,
    plan::ToResolve,
};
use crate::{
    ConfigDepError,
    options::ConfigDepsInstallOptions,
    resolve_optional_subdeps::resolve_optional_subdeps,
};
use pnpm_lockfile::EnvLockfile;
use pnpm_resolving_resolver_base::Resolver;
use pnpm_workspace_state::ConfigDependency;
use std::collections::BTreeMap;

/// Resolve the optional subdependencies of the config dependencies again,
/// each at the version it is locked at. `resolved` were just resolved for
/// the current platforms and are skipped. A dependency declared with an
/// integrity records no optional subdependencies, so it is skipped too.
pub(super) async fn resolve_optional_subdeps_again(
    env_lockfile: &mut EnvLockfile,
    config_deps: &BTreeMap<String, ConfigDependency>,
    resolved: &[ToResolve],
    resolver: &dyn Resolver,
    opts: &ConfigDepsInstallOptions<'_>,
) -> Result<(), ConfigDepError> {
    let locked: Vec<(String, String)> = env_lockfile
        .root_importer_mut()
        .config_dependencies
        .iter()
        .filter(|(name, _)| {
            records_optional_subdeps(config_deps.get(*name))
                && !resolved
                    .iter()
                    .any(|(resolved_name, ..)| resolved_name == *name)
        })
        .map(|(name, locked)| (name.clone(), locked.version.clone()))
        .collect();
    for (name, version) in locked {
        let request = ResolveRequest {
            name: &name,
            specifier: &version,
            pinned_integrity: None,
            updates: None,
        };
        let (result, _) = request.resolve(resolver, opts).await?;
        let optional_dependencies = match result.package.manifest.as_deref() {
            Some(manifest) => {
                resolve_optional_subdeps(&name, manifest, resolver, opts, env_lockfile).await?
            }
            None => None,
        };
        env_lockfile.snapshots
            .entry(pkg_key(&name, &version)?)
            .or_default()
            .optional_dependencies = optional_dependencies;
    }
    Ok(())
}

fn records_optional_subdeps(declaration: Option<&ConfigDependency>) -> bool {
    matches!(declaration, Some(ConfigDependency::VersionWithIntegrity(specifier)) if !specifier.contains('+'))
}
