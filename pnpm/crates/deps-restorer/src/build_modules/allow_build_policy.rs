//! Deciding which packages are allowed to run build scripts.

pub use pnpm_package_name::{
    git_repo_allow_build_key_from_dep_path,
    is_git_hosted_dep_path,
    parse_dep_path_name_version,
    registry_version,
    short_package_label,
};

use super::parse_name_version_from_key;
use crate::version_policy::{
    PackageVersionPolicy,
    PolicyMatch,
    VersionPolicyError,
    create_package_version_policy,
    expand_package_version_specs,
};
use pnpm_config::{
    Config,
    version_policy::{
        lists_policy_version,
        policy_version_key,
    },
};
use pnpm_deps_path::{
    get_pkg_id_with_patch_hash,
    remove_suffix,
};
use pnpm_lockfile::{
    PackageKey,
    Prefix,
};
use pnpm_package_name::is_git_repo_dep_path;
use pnpm_text_sanitize::sanitize_inline;
use pnpm_tool_protocol::is_crate_name;
use std::collections::{
    HashMap,
    HashSet,
};

/// Build policy derived from `allowBuilds` and
/// `dangerouslyAllowAllBuilds` in `pnpm-workspace.yaml`.
#[derive(Debug)]
pub struct AllowBuildPolicy {
    rules: BuildPolicyRules,
    side_effects_cache_exclude: Option<PackageVersionPolicy>,
}

impl Default for AllowBuildPolicy {
    fn default() -> Self {
        Self {
            rules: BuildPolicyRules::Rules(Box::new(BuildPolicyRuleSet {
                allowed: BuildRules::default(),
                disallowed: BuildRules::default(),
                dangerously_allow_all: false,
            })),
            side_effects_cache_exclude: None,
        }
    }
}

#[derive(Debug)]
enum BuildPolicyRules {
    DenyAll,
    Rules(Box<BuildPolicyRuleSet>),
}

#[derive(Debug)]
struct BuildPolicyRuleSet {
    allowed: BuildRules,
    disallowed: BuildRules,
    dangerously_allow_all: bool,
}

/// The `allowBuilds` keys of one decision, sorted by their shape.
#[derive(Debug, Default)]
struct BuildRules {
    /// Name and `name@version` keys, run through
    /// [`expand_package_version_specs`], so a key like `foo@1.0.0 || 2.0.0`
    /// lands as `foo@1.0.0` and `foo@2.0.0`.
    names: HashSet<String>,
    dep_paths: HashSet<String>,
    git_repos: HashSet<String>,
    /// Names from `crate:<name>` keys, which cover every version of a crate
    /// tool.
    crates: HashSet<String>,
}

impl BuildRules {
    fn is_empty(&self) -> bool {
        self.names.is_empty()
            && self.dep_paths.is_empty()
            && self.git_repos.is_empty()
            && self.crates.is_empty()
    }

    /// Whether a key that names the artifact, not only the package name,
    /// matches: its dep path, its git repo, or its crate.
    fn names_artifact(
        &self,
        normalized_dep_path: &str,
        git_repo_key: Option<&str>,
        crate_name: Option<&str>,
    ) -> bool {
        self.dep_paths.contains(normalized_dep_path)
            || git_repo_key.is_some_and(|key| self.git_repos.contains(key))
            || crate_name.is_some_and(|name| self.crates.contains(name))
    }
}

impl AllowBuildPolicy {
    /// Build a policy from already-expanded `allowed` and
    /// `disallowed` name sets and `dangerouslyAllowAllBuilds`. Pure
    /// constructor (no IO) so the policy logic is tested
    /// directly with in-memory inputs.
    #[must_use]
    pub fn deny_all() -> Self {
        Self { rules: BuildPolicyRules::DenyAll, side_effects_cache_exclude: None }
    }

    #[must_use]
    pub fn new(
        expanded_allowed: HashSet<String>,
        expanded_disallowed: HashSet<String>,
        dangerously_allow_all: bool,
    ) -> Self {
        Self {
            rules: BuildPolicyRules::Rules(Box::new(BuildPolicyRuleSet {
                allowed: BuildRules { names: expanded_allowed, ..BuildRules::default() },
                disallowed: BuildRules { names: expanded_disallowed, ..BuildRules::default() },
                dangerously_allow_all,
            })),
            side_effects_cache_exclude: None,
        }
    }

    /// Build the policy from a resolved [`Config`]. Reads
    /// `allow_builds` and `dangerously_allow_all_builds`, which are
    /// populated by [`pnpm_config::WorkspaceSettings::apply_to`]
    /// from `pnpm-workspace.yaml`. pnpm v11 stopped reading these
    /// from `package.json#pnpm`; see pnpm/pacquet#397 item 5.
    pub fn from_config(config: &Config) -> Result<Self, VersionPolicyError> {
        let policy = if config.builds_denied() {
            Self::deny_all()
        } else {
            Self::from_approvals(&config.allow_builds, config.dangerously_allow_all_builds)?
        };
        policy.with_side_effects_cache_exclude(
            config.side_effects_cache_exclude.as_deref().unwrap_or_default(),
        )
    }

    /// Build the policy from a map of `allowBuilds`-shaped keys to
    /// decisions. The same keys decide every capability of `permissions`,
    /// so the policy for agent skills is built here from
    /// [`Config::allow_skills`].
    pub fn from_approvals(
        approvals: &HashMap<String, bool>,
        dangerously_allow_all: bool,
    ) -> Result<Self, VersionPolicyError> {
        let mut allowed = BuildKeys::default();
        let mut disallowed = BuildKeys::default();
        for (spec, &value) in approvals {
            let keys = if value { &mut allowed } else { &mut disallowed };
            keys.add(spec)?;
        }
        Ok(Self {
            rules: BuildPolicyRules::Rules(Box::new(BuildPolicyRuleSet {
                allowed: allowed.into_rules()?,
                disallowed: disallowed.into_rules()?,
                dangerously_allow_all,
            })),
            side_effects_cache_exclude: None,
        })
    }

    /// Add the `sideEffectsCache.exclude` rules [`Self::caches_build`]
    /// reads.
    pub fn with_side_effects_cache_exclude(
        mut self,
        patterns: &[String],
    ) -> Result<Self, VersionPolicyError> {
        self.side_effects_cache_exclude =
            if patterns.is_empty() { None } else { Some(create_package_version_policy(patterns)?) };
        Ok(self)
    }

    /// Whether the build of the snapshot at `snapshot_key` may be
    /// restored from, and saved to, the side-effects cache and shared
    /// through a global-virtual-store slot. `false` for a package
    /// `sideEffectsCache.exclude` names.
    ///
    /// A bare-name rule covers every resolution of the package, a git or
    /// tarball URL included. A `name@version` rule names registry
    /// versions only, from the default registry or a named one.
    #[must_use]
    pub fn caches_build(&self, snapshot_key: &PackageKey) -> bool {
        let Some(exclude) = &self.side_effects_cache_exclude else {
            return true;
        };
        match exclude.matches(&snapshot_key.name.to_string()) {
            PolicyMatch::No => true,
            PolicyMatch::AnyVersion => false,
            PolicyMatch::ExactVersions(versions) => !snapshot_key.suffix
                .version_semver()
                .or_else(|| snapshot_key.suffix.registry_qualified().map(|(_, version)| version))
                .is_some_and(|version| lists_policy_version(&versions, &version.to_string())),
        }
    }

    /// Check whether a package is allowed to run build scripts. An
    /// explicit `false` in `allowBuilds` outranks
    /// `dangerouslyAllowAllBuilds`, so the two together allow every
    /// build except the denied ones.
    #[must_use]
    pub fn check(&self, dep_path: &str) -> Option<bool> {
        let BuildPolicyRules::Rules(rules) = &self.rules else {
            return Some(false);
        };
        let BuildPolicyRuleSet {
            allowed,
            disallowed,
            dangerously_allow_all,
        } = rules.as_ref();
        if *dangerously_allow_all && disallowed.is_empty() {
            return Some(true);
        }
        let normalized_dep_path = normalize_build_dep_path(dep_path);
        let git_repo_key = git_repo_allow_build_key_from_dep_path(&normalized_dep_path);
        let git_repo_key = git_repo_key.as_deref();
        let (name, version) = parse_name_version_from_key(&normalized_dep_path);
        let crate_version = version.strip_prefix(Prefix::Crate.as_str());
        let crate_name = crate_version.map(|_| name.as_str());
        // A `name@version` denial also blocks the same version from a named
        // registry or of a crate tool. Approvals stay exact, see below.
        let denied_version = registry_version(&version).or(crate_version).unwrap_or(&version);
        let name_at_version = format!("{name}@{}", policy_version_key(denied_version));
        if disallowed.names_artifact(&normalized_dep_path, git_repo_key, crate_name)
            || disallowed.names.contains(&name)
            || disallowed.names.contains(&name_at_version)
        {
            return Some(false);
        }
        if *dangerously_allow_all {
            return Some(true);
        }
        if allowed.names_artifact(&normalized_dep_path, git_repo_key, crate_name) {
            return Some(true);
        }
        // Package-name rules require a trusted package identity. A
        // default-registry dep path (`name@semver`) is the trust signal: the
        // lockfile verification gate rejects lockfiles where such a key is
        // backed by a non-registry resolution, so by the time scripts can
        // run, the shape proves the artifact came from a registry. A
        // named-registry package (`name@<registry>:semver`) may be a
        // different artifact under the same name, so it is approved by its
        // exact key only.
        if node_semver::Version::parse(&version).is_err() {
            return None;
        }
        if allowed.names.contains(&name) || allowed.names.contains(&name_at_version) {
            return Some(true);
        }

        None
    }
}

/// Strips the peer suffix (and, matching [`PkgVerPeer::without_peer`]'s
/// lumped suffix handling, the patch hash) so config keys compare equal
/// to the `metadata_key.to_string()` form used at the runtime call sites.
///
/// [`PkgVerPeer::without_peer`]: pnpm_lockfile::PkgVerPeer::without_peer
#[must_use]
pub fn normalize_build_dep_path(dep_path: &str) -> String {
    if is_link_dep_path(dep_path) {
        return dep_path.to_string();
    }
    remove_suffix(dep_path).to_string()
}

/// The `allowBuilds` key under which an ignored build should be approved:
/// the package name for default-registry packages, the peer-suffix-free
/// depPath for
/// git/tarball artifacts (whose name alone must not approve builds).
#[must_use]
pub fn allow_build_key_from_ignored_build(dep_path: &str) -> String {
    if is_link_dep_path(dep_path) {
        return dep_path.to_string();
    }
    let pkg_id_with_patch_hash = get_pkg_id_with_patch_hash(dep_path);
    match parse_dep_path_name_version(pkg_id_with_patch_hash) {
        Some((name, version)) if node_semver::Version::parse(version).is_ok() => name.to_string(),
        _ => pkg_id_with_patch_hash.to_string(),
    }
}

fn is_link_dep_path(dep_path: &str) -> bool {
    parse_dep_path_name_version(dep_path).is_some_and(|(_, version)| version.starts_with("link:"))
}

/// The package an `--allow-build` value or an `approve-builds` argument
/// names, and whether it is allowed to build: a leading `!` denies the
/// build.
///
/// A selector that is empty or only `!` yields an empty name. Callers
/// reject that rather than persist an empty `allowBuilds` key.
#[must_use]
pub fn parse_allow_build_selector(selector: &str) -> (&str, bool) {
    match selector.strip_prefix('!') {
        Some(name) => (name, false),
        None => (selector, true),
    }
}

/// One side of `allowBuilds`, split by the shape of its keys, before its
/// name keys are expanded.
#[derive(Default)]
struct BuildKeys<'c> {
    specs: Vec<&'c str>,
    rules: BuildRules,
}

impl<'c> BuildKeys<'c> {
    fn add(&mut self, spec: &'c str) -> Result<(), VersionPolicyError> {
        if let Some(crate_name) = spec.strip_prefix(Prefix::Crate.as_str()) {
            if !is_crate_name(crate_name) {
                let pattern = sanitize_inline(spec).into_owned();
                return Err(VersionPolicyError::InvalidCrateRule { pattern });
            }
            self.rules.crates.insert(crate_name.to_owned());
        } else if is_git_repo_allow_build_key(spec) {
            self.rules.git_repos.insert(spec.to_owned());
        } else if is_dep_path_allow_build_key(spec) {
            self.rules.dep_paths.insert(normalize_build_dep_path(spec));
        } else {
            self.specs.push(spec);
        }
        Ok(())
    }

    fn into_rules(self) -> Result<BuildRules, VersionPolicyError> {
        Ok(BuildRules { names: expand_package_version_specs(self.specs)?, ..self.rules })
    }
}

pub(crate) fn is_git_repo_allow_build_key(spec: &str) -> bool {
    !spec.contains('#') && is_git_repo_dep_path(spec)
}

pub(crate) fn is_dep_path_allow_build_key(spec: &str) -> bool {
    if normalize_build_dep_path(spec) != spec {
        return true;
    }
    if spec.contains("||") {
        return false;
    }
    let Some((_, version)) = parse_dep_path_name_version(spec) else {
        return !spec.starts_with('@') && (spec.contains('/') || spec.contains(':'));
    };
    node_semver::Version::parse(version).is_err() && is_source_like_dep_path_version(version)
}

pub(crate) fn is_source_like_dep_path_version(version: &str) -> bool {
    version.contains(':') || version.contains('/') || version.contains('#')
}

#[cfg(test)]
mod tests;
