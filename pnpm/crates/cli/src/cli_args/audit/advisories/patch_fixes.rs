use super::{
    super::{
        AuditAdvisory,
        paths,
        request,
    },
    AuditGraph,
    AuditReport,
    AuditVulnerabilityCounts,
    BTreeMap,
    Config,
    EnvLockfile,
    HashMap,
    HashSet,
    Include,
    Lockfile,
    normalize_ghsa_id,
};

/// Recorded top-level `patchedDependencies` hashes and per-instance snapshot
/// patch hashes from `lockfile` (plus unpatched `env_lockfile` instances).
#[derive(Debug, Default)]
pub(in crate::cli_args::audit) struct VerifiedLockfilePatches {
    pub(in crate::cli_args::audit) top_level_hashes: BTreeMap<String, String>,
    pub(in crate::cli_args::audit) instance_hashes:
        HashMap<(String, String), HashSet<Option<String>>>,
}

/// Collect the lockfile's top-level `patchedDependencies` hashes and the
/// applied `(patch_hash=...)` for every reachable `(name, version)` instance
/// across `lockfile` and `env_lockfile` for `include`.
pub(in crate::cli_args::audit) fn verified_lockfile_patches(
    lockfile: &Lockfile,
    env_lockfile: Option<&EnvLockfile>,
    include: Include,
) -> Option<VerifiedLockfilePatches> {
    let top_level_hashes = lockfile.patched_dependencies.clone()?;
    let mut instance_hashes: HashMap<(String, String), HashSet<Option<String>>> = HashMap::new();
    let main = AuditGraph::main(lockfile, include.peer_edges);
    for key in request::collect_reachable_keys(&main, include) {
        if let Some(version) = paths::package_version(&key, Some(main.packages)) {
            instance_hashes
                .entry((key.name.to_string(), version))
                .or_default()
                .insert(snapshot_patch_hash(&key));
        }
    }
    if let Some(env_lf) = env_lockfile {
        let env = AuditGraph::env(env_lf);
        for key in request::collect_reachable_keys(&env, include) {
            if let Some(version) = paths::package_version(&key, Some(env.packages)) {
                instance_hashes
                    .entry((key.name.to_string(), version))
                    .or_default()
                    .insert(None);
            }
        }
    }
    Some(VerifiedLockfilePatches { top_level_hashes, instance_hashes })
}

fn snapshot_patch_hash(key: &pnpm_lockfile::PackageKey) -> Option<String> {
    let rest = key.suffix.peer().strip_prefix("(patch_hash=")?;
    let (hash, _) = rest.split_once(')')?;
    (!hash.is_empty()).then(|| hash.to_string())
}

/// Remove or narrow advisories whose vulnerable finding versions are all
/// covered by a `patchedDependencies` entry whose `fixes` list includes the
/// advisory's GHSA ID, and whose patch hash is recorded on every audited
/// instance of that `(package, version)`.
pub(in crate::cli_args::audit) fn filter_patched_advisories(
    report: &mut AuditReport,
    config: &Config,
    verified_patches: Option<&VerifiedLockfilePatches>,
) -> AuditVulnerabilityCounts {
    let Some(ctx) = build_patch_fix_context(config, verified_patches) else {
        return AuditVulnerabilityCounts::default();
    };
    let mut patched = AuditVulnerabilityCounts::default();
    report.advisories.retain(|_, advisory| retain_unpatched_findings(advisory, &ctx, &mut patched));
    patched
}

enum AppliedPatchKeys<'a> {
    Unchecked,
    Verified {
        expected_hashes: BTreeMap<String, String>,
        top_level_hashes: &'a BTreeMap<String, String>,
        instance_hashes: &'a HashMap<(String, String), HashSet<Option<String>>>,
    },
}

struct PatchFixContext<'a> {
    groups: BTreeMap<String, pnpm_patching::PatchGroup>,
    normalized_fixes: HashMap<&'a str, HashSet<String>>,
    applied_keys: AppliedPatchKeys<'a>,
}

fn build_patch_fix_context<'a>(
    config: &'a Config,
    verified_patches: Option<&'a VerifiedLockfilePatches>,
) -> Option<PatchFixContext<'a>> {
    if config.patch_fixes.is_empty() {
        return None;
    }
    let keys_source: Vec<&String> = match config.patched_dependencies.as_ref() {
        Some(patched_deps) => patched_deps.keys().collect(),
        None => config.patch_fixes.keys().collect(),
    };
    let groups = pnpm_patching::group_patched_dependencies(
        keys_source
            .into_iter()
            .map(|key| {
                (
                    key.clone(),
                    pnpm_patching::PatchInput { hash: String::new(), patch_file_path: None },
                )
            }),
    )
    .ok()?;
    let applied_keys = collect_applied_patch_keys(config, verified_patches)?;
    let normalized_fixes = config.patch_fixes
        .iter()
        .map(|(key, ghsas)| {
            let set = ghsas
                .iter()
                .map(|id| normalize_ghsa_id(id))
                .filter(|id| !id.is_empty())
                .collect();
            (key.as_str(), set)
        })
        .collect();
    Some(PatchFixContext { groups, normalized_fixes, applied_keys })
}

fn collect_applied_patch_keys<'a>(
    config: &Config,
    verified_patches: Option<&'a VerifiedLockfilePatches>,
) -> Option<AppliedPatchKeys<'a>> {
    let Some(raw_patches) = config.patched_dependencies.as_ref() else {
        return Some(AppliedPatchKeys::Unchecked);
    };
    let verified = verified_patches?;
    let expected_hashes =
        if let Some(overrides) = config.patched_dependency_hashes_override.as_ref() {
            overrides
                .iter()
                .map(|(key, hash)| (key.clone(), hash.clone()))
                .collect()
        } else {
            let workspace_dir = config.workspace_dir.as_deref()?;
            config.patch_fixes
                .keys()
                .filter_map(|key| {
                    let rel_or_abs = raw_patches.get(key)?;
                    let candidate = std::path::Path::new(rel_or_abs);
                    let path = if candidate.is_absolute() {
                        candidate.to_path_buf()
                    } else {
                        workspace_dir.join(candidate)
                    };
                    hash_regular_patch_file(&path).map(|hash| (key.clone(), hash))
                })
                .collect()
        };
    Some(AppliedPatchKeys::Verified {
        expected_hashes,
        top_level_hashes: &verified.top_level_hashes,
        instance_hashes: &verified.instance_hashes,
    })
}

const MAX_PATCH_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn hash_regular_patch_file(path: &std::path::Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_PATCH_FILE_BYTES {
        return None;
    }
    pnpm_patching::create_hex_hash_from_file(path).ok()
}

fn is_patch_applied(
    applied_keys: &AppliedPatchKeys<'_>,
    module_name: &str,
    version: &str,
    selected_key: &str,
) -> bool {
    match applied_keys {
        AppliedPatchKeys::Unchecked => true,
        AppliedPatchKeys::Verified {
            expected_hashes,
            top_level_hashes,
            instance_hashes,
        } => {
            let Some(expected_hash) = expected_hashes.get(selected_key) else {
                return false;
            };
            if top_level_hashes.get(selected_key) != Some(expected_hash) {
                return false;
            }
            let Some(hashes) = instance_hashes.get(&(module_name.to_string(), version.to_string()))
            else {
                return false;
            };
            hashes.len() == 1
                && hashes
                    .iter()
                    .all(|hash| hash.as_deref() == Some(expected_hash.as_str()))
        }
    }
}

fn retain_unpatched_findings(
    advisory: &mut AuditAdvisory,
    ctx: &PatchFixContext<'_>,
    patched: &mut AuditVulnerabilityCounts,
) -> bool {
    let ghsa_id = normalize_ghsa_id(&advisory.github_advisory_id);
    if ghsa_id.is_empty() || !ctx.groups.contains_key(&advisory.module_name) {
        return true;
    }
    advisory.findings.retain(|finding| {
        let Ok(Some(info)) = pnpm_patching::get_patch_info(
            Some(&ctx.groups),
            &advisory.module_name,
            &finding.version,
        ) else {
            return true;
        };
        let is_applied =
            is_patch_applied(&ctx.applied_keys, &advisory.module_name, &finding.version, &info.key);
        let is_fixed = ctx.normalized_fixes
            .get(info.key.as_str())
            .is_some_and(|set| set.contains(&ghsa_id));
        !(is_applied && is_fixed)
    });
    if advisory.findings.is_empty() {
        patched.increment(advisory.severity);
        false
    } else {
        true
    }
}
