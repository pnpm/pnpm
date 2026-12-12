use super::{
    AuditError,
    AuditGraph,
    AuditReport,
    AuditVulnerabilityCounts,
    BTreeMap,
    Config,
    ConfigAuditLevel,
    DepKind,
    Edge,
    EnvLockfile,
    GraphImporter,
    HashMap,
    HashSet,
    Include,
    LockedPackageRegistry,
    Lockfile,
    PackageKey,
    PeerEdgeOptions,
    PeerSatisfactionEdges,
    PublishInfoLookup,
    Range,
    RawBulkAdvisory,
    State,
    bulk_response_to_audit_report,
    empty_packages,
    empty_snapshots,
    env_roots,
    fetch_publish_times,
    importer_roots,
    locked_package_registries,
    lockfile_to_audit_request,
    normalize_ghsa_id,
    sanitize_response_body,
    send_with_retry,
};
use pnpm_network::{
    normalize_registry_url,
    redact_url_credentials,
};

pub(super) async fn audit(
    lockfile: &Lockfile,
    env_lockfile: Option<&EnvLockfile>,
    include: Include,
    config: &Config,
    http_client: &pnpm_network::ThrottledClient,
) -> Result<AuditReport, AuditError> {
    let audit_request = lockfile_to_audit_request(lockfile, env_lockfile, include);
    let registry = normalize_registry_url(&config.registry).into_owned();
    let body = serde_json::to_vec(&audit_request.request)
        .expect("audit request is a map of package names to version strings");
    let authorization = config.auth_headers.for_url(&registry);
    let request_url =
        redact_url_credentials(&format!("{registry}-/npm/v1/security/advisories/bulk"));
    let (_, response) = send_with_retry(http_client, &request_url, config.retry_opts(), |client| {
        let mut request = client
            .post(&request_url)
            .header("content-type", "application/json")
            .body(body.clone());
        if let Some(value) = &authorization {
            request = request.header("authorization", value);
        }
        request
    })
    .await
    .map_err(|source| AuditError::Network { url: request_url.clone(), source })?;

    let status = response.status().as_u16();
    let raw_body = response
        .text()
        .await
        .map_err(|source| AuditError::Network { url: request_url.clone(), source })?;
    match status {
        200 => Ok(bulk_response_to_audit_report(
            parse_bulk_advisories(&raw_body, &request_url)?,
            &audit_request,
            lockfile,
            env_lockfile,
            include,
        )),
        404 => Err(AuditError::EndpointNotExists { url: request_url }),
        _ => Err(AuditError::BadStatus {
            url: request_url,
            status,
            body: sanitize_response_body(&raw_body),
        }),
    }
}

fn parse_bulk_advisories(
    raw_body: &str,
    url: &str,
) -> Result<BTreeMap<String, Vec<RawBulkAdvisory>>, AuditError> {
    let parsed: serde_json::Value = serde_json::from_str(raw_body)
        .map_err(|source| AuditError::InvalidJson {
            url: url.to_string(),
            reason: source.to_string(),
            body: sanitize_response_body(raw_body),
        })?;
    serde_json::from_value(parsed.clone())
        .map_err(|_| AuditError::UnexpectedBody {
            url: url.to_string(),
            body: sanitize_response_body(&parsed.to_string()),
        })
}

/// Corrects inferred `patched_versions` ranges against the registry: the
/// inference from `vulnerable_versions` is purely syntactic, so the inferred
/// minimum may not be a viable fix; it may never have been published, been
/// skipped, been yanked, or been deprecated. When the inferred range is
/// satisfiable, it is narrowed to the lowest non-deprecated published version
/// (e.g. `>=4.17.24` becomes `>=4.18.1` when 4.17.24 does not exist and
/// 4.18.0 is deprecated). When no published version satisfies it, the range
/// is dropped entirely. A failed packument lookup leaves the range untouched
/// (fail open). Ports pnpm's `correctInferredPatchedVersions`.
///
/// Returns the fetched publish-time maps so the fix flows can reuse them for
/// the age-gate exclusion check instead of re-fetching each packument.
pub(super) async fn correct_inferred_patched_versions(
    report: &mut AuditReport,
    lockfile: &Lockfile,
    env_lockfile: Option<&EnvLockfile>,
    include: Include,
    state: &State,
) -> HashMap<String, PublishInfoLookup> {
    let names: HashSet<&str> = report.advisories
        .values()
        .filter(|advisory| advisory.patched_versions.is_some())
        .map(|advisory| advisory.module_name.trim())
        .collect();
    if names.is_empty() {
        return HashMap::new();
    }
    let registries = state.config.registry_context();
    let package_registries =
        locked_package_registries(lockfile, env_lockfile, include, &registries, &names);
    let fetches = names
        .into_iter()
        .map(|name| {
            let registry = packument_registry_for(name, &package_registries, &registries);
            async move { (name.to_string(), lookup_publish_info(name, registry, state).await) }
        });
    let publish_infos: HashMap<String, PublishInfoLookup> =
        futures_util::future::join_all(fetches).await.into_iter().collect();
    for advisory in report.advisories.values_mut() {
        apply_publish_info(advisory, &publish_infos);
    }
    publish_infos
}

async fn lookup_publish_info(
    name: &str,
    registry: Option<String>,
    state: &State,
) -> PublishInfoLookup {
    let Some(url) = registry else {
        return PublishInfoLookup::AmbiguousOrigin;
    };
    match fetch_publish_times(name, &url, state.config, state.http_client.as_ref()).await {
        Some(info) => PublishInfoLookup::Resolved(info),
        None => PublishInfoLookup::Unavailable,
    }
}

fn packument_registry_for(
    name: &str,
    package_registries: &HashMap<String, LockedPackageRegistry>,
    registries: &pnpm_lockfile::RegistryContext,
) -> Option<String> {
    match package_registries.get(name) {
        Some(LockedPackageRegistry::Single(registry)) => Some(registry.clone()),
        Some(LockedPackageRegistry::Ambiguous) => None,
        None => Some(registries.routed_registry(name).to_string()),
    }
}

fn apply_publish_info(
    advisory: &mut super::AuditAdvisory,
    publish_infos: &HashMap<String, PublishInfoLookup>,
) {
    let Some(patched) = advisory.patched_versions.as_deref() else { return };
    let Some(PublishInfoLookup::Resolved(info)) = publish_infos.get(advisory.module_name.trim())
    else {
        return;
    };
    let Ok(range) = patched.parse::<Range>() else { return };
    match info.lowest_non_deprecated_version(&range) {
        None => {
            advisory.patched_versions = None;
            advisory.patched_versions_unpublished = Some(true);
        }
        Some((_, lowest)) => {
            advisory.patched_versions = Some(format!(">={lowest}"));
        }
    }
}

impl<'a> AuditGraph<'a> {
    pub(super) fn main(lockfile: &'a Lockfile, peer_edges: PeerEdgeOptions) -> Self {
        let empty = empty_snapshots();
        let snapshots = lockfile.snapshots.as_ref().unwrap_or(empty);
        let empty_pkgs = empty_packages();
        let packages = lockfile.packages.as_ref().unwrap_or(empty_pkgs);
        let importers = lockfile.importers
            .iter()
            .map(|(id, importer)| GraphImporter {
                path_segment: id.replace('/', "__"),
                roots: importer_roots(importer),
            })
            .collect();
        let root_dev_dependencies = lockfile
            .root_project()
            .filter(|_| peer_edges.resolve_peers_from_workspace_root)
            .map(importer_roots)
            .into_iter()
            .flatten()
            .filter(|(kind, _)| *kind == DepKind::Dev)
            .map(|(_, edge)| edge.key)
            .collect();
        Self::new(importers, root_dev_dependencies, snapshots, packages)
    }

    pub(super) fn env(env_lockfile: &'a EnvLockfile) -> Self {
        let importer = env_lockfile.importers.get(EnvLockfile::ROOT_IMPORTER_KEY);
        let mut importers = Vec::new();
        let Some(importer) = importer else {
            return Self::new(
                importers,
                HashSet::new(),
                &env_lockfile.snapshots,
                &env_lockfile.packages,
            );
        };
        let config_roots = env_roots(&importer.config_dependencies);
        if !config_roots.is_empty() {
            importers.push(GraphImporter {
                path_segment: "configDependencies".to_string(),
                roots: config_roots
                    .into_iter()
                    .map(|edge| (DepKind::Prod, edge))
                    .collect(),
            });
        }
        if let Some(package_manager_dependencies) = &importer.package_manager_dependencies {
            let package_manager_roots = env_roots(package_manager_dependencies);
            if !package_manager_roots.is_empty() {
                importers.push(GraphImporter {
                    path_segment: "packageManagerDependencies".to_string(),
                    roots: package_manager_roots
                        .into_iter()
                        .map(|edge| (DepKind::Prod, edge))
                        .collect(),
                });
            }
        }

        Self::new(importers, HashSet::new(), &env_lockfile.snapshots, &env_lockfile.packages)
    }

    /// The snapshots `key` depends on in a walk over `include`: its
    /// optional dependencies only when `include` has them, and its
    /// peer-satisfaction edges only when `include` has every group.
    pub(super) fn children(&self, key: &PackageKey, include: Include) -> Vec<Edge> {
        let Some(snapshot) = self.snapshots.get(key) else { return Vec::new() };
        let no_peer_edges = PeerSatisfactionEdges::default();
        let skipped =
            if include.excludes_a_group() { &self.peer_satisfaction_edges } else { &no_peer_edges };
        skipped
            .followed_entries(key, snapshot, include.optional_dependencies)
            .filter_map(|(name, dep_ref)| dep_ref.resolve(name))
            .map(|key| Edge { key })
            .collect()
    }
}

pub(super) fn filter_ignored_advisories(
    report: &mut AuditReport,
    config: &Config,
) -> AuditVulnerabilityCounts {
    remove_advisories_by_ghsa(report, &config.audit_config.ignore_ghsas)
}

/// Remove or narrow advisories whose vulnerable finding versions are all
/// covered by a `patchedDependencies` entry whose `fixes` list includes the
/// advisory's GHSA ID, and whose patch hash is recorded in the lockfile.
/// Returns the count of fully-patched advisories per severity.
pub(super) fn filter_patched_advisories(
    report: &mut AuditReport,
    config: &Config,
    lockfile_patched_deps: Option<&BTreeMap<String, String>>,
) -> AuditVulnerabilityCounts {
    let Some(ctx) = build_patch_fix_context(config, lockfile_patched_deps) else {
        return AuditVulnerabilityCounts::default();
    };
    let mut patched = AuditVulnerabilityCounts::default();
    report.advisories.retain(|_, advisory| retain_unpatched_findings(advisory, &ctx, &mut patched));
    patched
}

enum AppliedPatchKeys {
    Unchecked,
    Verified { keys: HashSet<String>, lock_groups: BTreeMap<String, pnpm_patching::PatchGroup> },
}

struct PatchFixContext<'a> {
    groups: BTreeMap<String, pnpm_patching::PatchGroup>,
    normalized_fixes: HashMap<&'a str, HashSet<String>>,
    applied_keys: AppliedPatchKeys,
}

fn build_patch_fix_context<'a>(
    config: &'a Config,
    lockfile_patched_deps: Option<&BTreeMap<String, String>>,
) -> Option<PatchFixContext<'a>> {
    if config.patch_fixes.is_empty() {
        return None;
    }
    let keys_source: Vec<&String> = match config.patched_dependencies.as_ref() {
        Some(patched_deps) => patched_deps.keys().collect(),
        None => config.patch_fixes.keys().collect(),
    };
    let groups = build_patch_groups(keys_source)?;
    let applied_keys = collect_applied_patch_keys(config, lockfile_patched_deps)?;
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

fn build_patch_groups<'a>(
    keys: impl IntoIterator<Item = &'a String>,
) -> Option<BTreeMap<String, pnpm_patching::PatchGroup>> {
    pnpm_patching::group_patched_dependencies(
        keys.into_iter()
            .map(|key| {
                (
                    key.clone(),
                    pnpm_patching::PatchInput { hash: String::new(), patch_file_path: None },
                )
            }),
    )
    .ok()
}

fn collect_applied_patch_keys(
    config: &Config,
    lockfile_patched_deps: Option<&BTreeMap<String, String>>,
) -> Option<AppliedPatchKeys> {
    if config.patched_dependencies.is_none() {
        return Some(AppliedPatchKeys::Unchecked);
    }
    let expected_hashes = config
        .patched_dependency_hashes()
        .ok()
        .flatten()?;
    let lock_patches = lockfile_patched_deps?;
    let keys = expected_hashes
        .into_iter()
        .filter(|(key, hash)| lock_patches.get(key) == Some(hash))
        .map(|(key, _)| key)
        .collect();
    let lock_groups = build_patch_groups(lock_patches.keys())?;
    Some(AppliedPatchKeys::Verified { keys, lock_groups })
}

fn is_patch_applied(
    applied_keys: &AppliedPatchKeys,
    module_name: &str,
    version: &str,
    selected_key: &str,
) -> bool {
    match applied_keys {
        AppliedPatchKeys::Unchecked => true,
        AppliedPatchKeys::Verified { keys, lock_groups } => {
            keys.contains(selected_key)
                && matches!(
                    pnpm_patching::get_patch_info(Some(lock_groups), module_name, version),
                    Ok(Some(lock_info)) if lock_info.key == selected_key,
                )
        }
    }
}

fn retain_unpatched_findings(
    advisory: &mut super::AuditAdvisory,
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

/// Remove the advisories whose GHSA id is in `ghsas` and count them per
/// severity. Ids match after normalization, and a blank id matches nothing.
pub(super) fn remove_advisories_by_ghsa(
    report: &mut AuditReport,
    ghsas: &[String],
) -> AuditVulnerabilityCounts {
    let ignore_set = ghsas
        .iter()
        .filter_map(|ghsa| {
            let ghsa_id = normalize_ghsa_id(ghsa);
            (!ghsa_id.is_empty()).then_some(ghsa_id)
        })
        .collect::<HashSet<_>>();
    if ignore_set.is_empty() {
        return AuditVulnerabilityCounts::default();
    }
    let mut ignored = AuditVulnerabilityCounts::default();
    report.advisories.retain(|_, advisory| {
        let ghsa_id = normalize_ghsa_id(&advisory.github_advisory_id);
        if ghsa_id.is_empty() || !ignore_set.contains(&ghsa_id) {
            return true;
        }
        ignored.increment(advisory.severity);
        false
    });
    ignored
}

pub(super) fn parse_audit_level(value: &str) -> Option<ConfigAuditLevel> {
    match value {
        "info" => Some(ConfigAuditLevel::Info),
        "low" => Some(ConfigAuditLevel::Low),
        "moderate" => Some(ConfigAuditLevel::Moderate),
        "high" => Some(ConfigAuditLevel::High),
        "critical" => Some(ConfigAuditLevel::Critical),
        _ => None,
    }
}

pub(super) fn severity_number(level: ConfigAuditLevel) -> u8 {
    match level {
        ConfigAuditLevel::Info => 0,
        ConfigAuditLevel::Low => 1,
        ConfigAuditLevel::Moderate => 2,
        ConfigAuditLevel::High => 3,
        ConfigAuditLevel::Critical => 4,
    }
}

pub(super) fn severity_name(level: ConfigAuditLevel) -> &'static str {
    match level {
        ConfigAuditLevel::Info => "info",
        ConfigAuditLevel::Low => "low",
        ConfigAuditLevel::Moderate => "moderate",
        ConfigAuditLevel::High => "high",
        ConfigAuditLevel::Critical => "critical",
    }
}
