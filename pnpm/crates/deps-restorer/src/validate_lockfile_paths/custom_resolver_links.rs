//! Authorize importer dependencies that the pnpmfile's custom resolvers
//! resolve to a local path.
//!
//! A fresh install records a custom resolver's `link:` or local directory
//! result behind the importer's own specifier, such as `^1.0.0`. The lockfile
//! cannot tell that result apart from a tampered entry, so the resolver is
//! asked again. A dependency is authorized only when the resolver now names
//! the path the lockfile records.

use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

use pnpm_hooks::{
    CustomResolver,
    HookError,
    PnpmfileHooks,
    custom_resolver_adapter::{
        CustomResolverAdapter,
        WantedDependency,
    },
};
use pnpm_lockfile::Lockfile;
use pnpm_lockfile_verification::{
    ImporterLocalDep,
    LocalDepSource,
    LocalResolutionPolicy,
    unauthorized_importer_local_deps,
};
use serde_json::{
    Value,
    json,
};

pub(super) async fn authorize_custom_resolver_links(
    policy: LocalResolutionPolicy,
    lockfile: &Lockfile,
    hook: &dyn PnpmfileHooks,
) -> Result<LocalResolutionPolicy, HookError> {
    let Some(lockfile_dir) = policy.scope.lockfile_dir.clone() else { return Ok(policy) };
    let unauthorized = unauthorized_importer_local_deps(lockfile, &policy);
    if unauthorized.is_empty() {
        return Ok(policy);
    }
    let resolvers = hook.get_custom_resolvers().await?;
    if resolvers.is_empty() {
        return Ok(policy);
    }
    let mut authorized = Vec::new();
    for dep in unauthorized {
        let bare_specifier = policy.resolve_catalog_spec(&dep.alias, &dep.specifier);
        if resolver_names_locked_target(&resolvers, (&dep, bare_specifier), &lockfile_dir).await? {
            authorized.push(dep);
        }
    }
    Ok(policy.with_custom_resolver_importer_deps(authorized))
}

/// Whether the first resolver that claims `dep` resolves it to the path the
/// lockfile records, as the resolver chain does during a fresh install.
/// `bare_specifier` is the specifier with any `catalog:` reference resolved.
/// The input matches the install that first wrote the entry, which had no
/// previous specifier, current package, or preferred versions.
async fn resolver_names_locked_target(
    resolvers: &[Arc<dyn CustomResolver>],
    (dep, bare_specifier): (&ImporterLocalDep, &str),
    lockfile_dir: &Path,
) -> Result<bool, HookError> {
    let project_dir = pnpm_fs::lexical_normalize(&lockfile_dir.join(&dep.importer_id));
    let wanted = CustomResolverAdapter::wanted_to_value(&WantedDependency {
        alias: Some(dep.alias.clone()),
        bare_specifier: Some(bare_specifier.to_string()),
        optional: Some(dep.optional),
        injected: dep.injected.then_some(true),
        ..WantedDependency::default()
    });
    let chain = resolvers
        .iter()
        .filter(|resolver| resolver.has_can_resolve())
        .filter(|resolver| resolver.has_resolve());
    for resolver in chain {
        if !resolver.can_resolve(wanted.clone()).await? {
            continue;
        }
        let opts = json!({
            "lockfileDir": lockfile_dir.to_string_lossy(),
            "projectDir": project_dir.to_string_lossy(),
            "preferredVersions": {},
            "currentPkg": null,
        });
        let result = resolver.resolve(wanted.clone(), opts).await?;
        let target_base = match dep.source {
            LocalDepSource::Link => &project_dir,
            LocalDepSource::Directory => lockfile_dir,
        };
        let locked = pnpm_fs::lexical_normalize(&target_base.join(&dep.target));
        let resolved = resolved_local_dir(&result, dep.source, (&project_dir, lockfile_dir));
        return Ok(resolved == Some(locked));
    }
    Ok(false)
}

/// The directory a resolver result places the dependency in, when a fresh
/// install would record it as `source`: a `link:` id's path, against the
/// project, or a non-link result's `directory` resolution, against the
/// lockfile directory.
fn resolved_local_dir(
    result: &Value,
    source: LocalDepSource,
    (project_dir, lockfile_dir): (&Path, &Path),
) -> Option<PathBuf> {
    let link_target = result
        .get("id")
        .and_then(Value::as_str)?
        .strip_prefix("link:");
    let dir = match (source, link_target) {
        (LocalDepSource::Link, Some(target)) => project_dir.join(target),
        (LocalDepSource::Directory, None) => {
            let resolution = result
                .get("resolution")
                .filter(|resolution| {
                    resolution.get("type").and_then(Value::as_str) == Some("directory")
                })?;
            lockfile_dir.join(resolution.get("directory").and_then(Value::as_str)?)
        }
        _ => return None,
    };
    Some(pnpm_fs::lexical_normalize(&dir))
}

#[cfg(test)]
mod tests;
