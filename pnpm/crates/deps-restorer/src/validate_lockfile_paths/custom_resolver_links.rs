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
};
use pnpm_lockfile::Lockfile;
use pnpm_lockfile_verification::{
    ImporterLocalDep,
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
async fn resolver_names_locked_target(
    resolvers: &[Arc<dyn CustomResolver>],
    (dep, bare_specifier): (&ImporterLocalDep, &str),
    lockfile_dir: &Path,
) -> Result<bool, HookError> {
    let project_dir = pnpm_fs::lexical_normalize(&lockfile_dir.join(&dep.importer_id));
    let wanted = json!({
        "alias": dep.alias,
        "bareSpecifier": bare_specifier,
        "optional": dep.optional,
        "prevSpecifier": bare_specifier,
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
        });
        let result = resolver.resolve(wanted.clone(), opts).await?;
        let locked = pnpm_fs::lexical_normalize(&lockfile_dir.join(&dep.target));
        return Ok(named_local_dirs(&result, (&project_dir, lockfile_dir)).contains(&locked));
    }
    Ok(false)
}

/// The local directories a resolver result names: the path of a `link:` or
/// `file:` id, against the project, and a `directory` resolution, against the
/// lockfile directory.
fn named_local_dirs(result: &Value, (project_dir, lockfile_dir): (&Path, &Path)) -> Vec<PathBuf> {
    let id_path = result
        .get("id")
        .and_then(Value::as_str)
        .and_then(local_id_path)
        .map(|path| project_dir.join(path));
    let resolution = result.get("resolution");
    let directory = resolution
        .filter(|resolution| resolution.get("type").and_then(Value::as_str) == Some("directory"))
        .and_then(|resolution| resolution.get("directory"))
        .and_then(Value::as_str)
        .map(|directory| lockfile_dir.join(directory));
    id_path
        .into_iter()
        .chain(directory)
        .map(|dir| pnpm_fs::lexical_normalize(&dir))
        .collect()
}

/// The path of a `link:<path>`, `file:<path>`, or `<name>@file:<path>` id.
fn local_id_path(id: &str) -> Option<&str> {
    if let Some(path) = id
        .strip_prefix("link:")
        .or_else(|| id.strip_prefix("file:"))
    {
        return Some(path);
    }
    let (_, version) = id.get(1..)?.split_once('@')?;
    version.strip_prefix("file:")
}

#[cfg(test)]
mod tests;
