#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

//! Read and write pnpm's `node_modules/.pnpm-workspace-state-v1.json`.
//!
//! The file records what an install actually used (project list,
//! resolved settings, pnpmfiles, ...) so the next `pnpm run` invocation
//! can decide whether `node_modules` is still up to date without
//! re-resolving anything. Matching the on-disk shape byte-for-byte lets
//! pnpm read state written by pacquet, which is what lets
//! `verify-deps-before-run` stay enabled.

use derive_more::{
    Display,
    Error,
};
use indexmap::IndexMap;
use pnpm_diagnostics::miette::{
    self,
    Diagnostic,
};
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    fs,
    io::{
        self,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
    time::{
        SystemTime,
        UNIX_EPOCH,
    },
};

/// Basename of the workspace-state file, written inside `node_modules/`.
pub const WORKSPACE_STATE_FILENAME: &str = ".pnpm-workspace-state-v1.json";

/// `<workspace_dir>/node_modules/.pnpm-workspace-state-v1.json`.
#[must_use]
pub fn get_file_path(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join("node_modules").join(WORKSPACE_STATE_FILENAME)
}

/// Per-project entry inside [`WorkspaceState::projects`]: the optional
/// `name` and `version` of the project.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Whether a hoisted install left the project with its own modules
    /// directory. The hoisted linker creates one only for dependencies it
    /// nests under the project, so a project with dependencies may have
    /// none; this records which ones must still have it. Never set under
    /// the isolated linker, which needs a modules directory for every
    /// project with dependencies.
    #[serde(default, rename = "hasModulesDir", skip_serializing_if = "std::ops::Not::not")]
    pub has_modules_dir: bool,
}

/// A single `configDependencies` value; either a `VersionWithIntegrity`
/// string or a `{ tarball?, integrity }` object. Untagged so it
/// round-trips both shapes verbatim; pnpm compares the recorded value
/// against the live config with a deep, order-independent equality
/// check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConfigDependency {
    VersionWithIntegrity(String),
    Detailed(ConfigDependencyDetail),
}

/// The `{ tarball?, integrity }` form of a [`ConfigDependency`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigDependencyDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tarball: Option<String>,
    pub integrity: String,
}

/// Typed view of `.pnpm-workspace-state-v1.json`.
///
/// `lastValidatedTimestamp` is JS `Date.now()` (milliseconds since the
/// Unix epoch) so pnpm's freshness checks (`mtime > lastValidated`)
/// stay consistent across the two implementations.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceState {
    pub last_validated_timestamp: i64,
    pub projects: BTreeMap<String, ProjectEntry>,
    pub pnpmfiles: Vec<String>,
    pub filtered_install: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dependencies: Option<BTreeMap<String, ConfigDependency>>,
    pub settings: WorkspaceStateSettings,
    /// What the last validation proved about each project. `None` when it
    /// recorded nothing, which leaves every project to be proven from the
    /// lockfiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<Validation>,
}

/// The inputs each project was last proven installed against.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Validation {
    /// Filesystem time, in nanoseconds since the Unix epoch, by which every
    /// entry of [`Self::files`] was stat'd. A file whose mtime is this close to
    /// it may have been rewritten without its mtime moving.
    pub recorded_at_ns: i64,
    /// The content digest of each input file the projects share (the
    /// lockfile, patches, pnpmfiles), keyed by path, with the stat it was
    /// read at.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, FileSignature>,
    /// The digest of the lockfile the projects were proven against, unless
    /// [`Self::lockfiles`] names another one. `None` when there was none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile: Option<String>,
    /// The digest of the manifest each project was proven installed with,
    /// keyed by importer id. A project without an entry is not proven
    /// installed.
    pub manifests: BTreeMap<String, String>,
    /// The digest of the lockfile a project was proven against, keyed by
    /// importer id, where it is not [`Self::lockfile`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lockfiles: BTreeMap<String, Option<String>>,
    /// The digest of every workspace package's bin declarations, keyed by the
    /// importer id of each project that was proven installed with them. Only
    /// the root and the projects with dependencies link workspace bins, so
    /// only they have an entry.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workspace_bins: BTreeMap<String, String>,
    /// The local dependencies each recorded lockfile resolves, keyed by the
    /// lockfile's digest. Their contents can change with no manifest or
    /// lockfile moving. Each tarball's signature is in [`Self::files`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub local_dependencies: BTreeMap<String, LocalDependencies>,
    /// The manifest file of each project in [`Self::manifests`], keyed by
    /// importer id, as stat'd when its digest was confirmed. A project
    /// without an entry has its manifest read and hashed by the next check.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub manifest_files: BTreeMap<String, ManifestFile>,
}

/// A project manifest's stat when the validation confirmed its digest, and
/// the fields the next check reads from it. While the stat is unchanged and
/// trusted the way a [`FileSignature`] is, the fields stand for the file.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFile {
    /// The manifest's file name in the project directory, such as
    /// `package.json`.
    pub file_name: String,
    pub mtime_ns: i64,
    /// See [`FileSignature::ctime_ns`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctime_ns: Option<i64>,
    pub size: u64,
    /// The manifest's top-level fields that the repeat-install check reads,
    /// by name. A field the manifest lacks is absent. `None` in a record
    /// without them, which cannot stand in for the manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<serde_json::Map<String, serde_json::Value>>,
    /// Which list of fields `fields` holds. A record of another revision
    /// may lack a field the check reads, so it cannot stand in for the
    /// manifest. `0` in a record written before revisions were recorded.
    #[serde(default)]
    pub fields_revision: u32,
}

/// The local dependencies one lockfile resolves, as absolute paths.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDependencies {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tarballs: Vec<String>,
    /// The directories that are not workspace projects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directories: Vec<String>,
}

impl Validation {
    /// What the project with `importer_id` was proven installed with.
    #[must_use]
    pub fn project(&self, importer_id: &str) -> Option<ProjectValidation<'_>> {
        let manifest = self.manifests.get(importer_id)?;
        let lockfile = self.lockfiles.get(importer_id).unwrap_or(&self.lockfile);
        Some(ProjectValidation { manifest, lockfile: lockfile.as_deref() })
    }

    /// Record that the project with `importer_id` was proven installed with
    /// `manifest` and `lockfile`.
    pub fn insert_project(
        &mut self,
        importer_id: String,
        manifest: String,
        lockfile: Option<&str>,
    ) {
        if lockfile == self.lockfile.as_deref() {
            self.lockfiles.remove(&importer_id);
        } else {
            self.lockfiles.insert(importer_id.clone(), lockfile.map(str::to_string));
        }
        self.manifests.insert(importer_id, manifest);
    }
}

/// The content digests a project was proven installed against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectValidation<'a> {
    /// The digest of the project's manifest.
    pub manifest: &'a str,
    /// The digest of the lockfile, or `None` when there was none.
    pub lockfile: Option<&'a str>,
}

/// A file's content digest and the stat it was read at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSignature {
    pub mtime_ns: i64,
    /// The inode change time, which no tool that restores an mtime can set
    /// back. `None` where the platform does not report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ctime_ns: Option<i64>,
    pub size: u64,
    pub digest: String,
}

/// Subset of pnpm's config keys that its deps-status check compares to
/// the live config before allowing the fast-path.
///
/// Every field is `Option` so pacquet can omit settings it does not
/// track yet. pnpm iterates its full set of workspace-state setting
/// keys and reads an omitted key as `undefined`, so a key pacquet omits
/// stays compatible only while pnpm's resolved value for it is also
/// `undefined`. Match what the install actually used, if pacquet's
/// resolved value differs from pnpm's, pnpm correctly reinstalls.
/// A capability a package permission entry decides.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum PermissionCapability {
    Build,
    Skills,
}

impl PermissionCapability {
    /// The key that names the capability in `pnpm-workspace.yaml`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Skills => "skills",
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror settings recorded in pnpm-workspace-state-v1.json."
    )
)]
pub struct WorkspaceStateSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_builds: Option<BTreeMap<String, serde_json::Value>>,
    /// The `skills` decisions of `permissions`, recorded only when there
    /// are any. pnpm v11 has no such setting. A decision is a boolean, or
    /// the skills the package may link when the entry names them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_skills: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_install_peers: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_exotic_subdeps: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalogs: Option<serde_json::Value>,
    /// `dangerouslyAllowAllBuilds`. An unset value reads as `false`. Turned
    /// on, it allows builds the last install ignored, so the next install has
    /// to run them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dangerously_allow_all_builds: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny_capabilities: Option<BTreeSet<PermissionCapability>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_direct_deps: Option<bool>,
    /// The default registry, as `normalized_registry_key` spells it, recorded
    /// with [`Self::registry_prefixes`]. Its packages keep plain keys whatever
    /// prefix names it, so a state verified under another default registry,
    /// or by a pnpm that keyed them by prefix, proves nothing about the
    /// lockfile's keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_registry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_injected_deps: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_peer_dependents: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_peers: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_dedupe: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dev: Option<bool>,
    /// The `--filter` selectors that narrowed the install to some direct
    /// dependencies, as written. `None` for an install of every dependency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependency_filters: Option<Vec<String>>,
    /// `None` and `Some(false)` both mean "global virtual store off",
    /// pnpm omits the key for its `undefined` default and only writes a
    /// concrete value when `--global` (always `true`) or CI (`false`)
    /// forces one. The freshness check coerces the two off-forms before
    /// comparing (see `enable_global_virtual_store_match`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_global_virtual_store: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_virtual_store_layout_version: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_links_from_lockfile: Option<bool>,
    /// `extendNodePath`, recorded only while it is off. It decides the
    /// `NODE_PATH` the bin shims set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extend_node_path: Option<bool>,
    /// The directory a configured `globalVirtualStoreDir` resolves to,
    /// recorded only when set, for the reason given on [`Self::store_dir`].
    /// pnpm v11 has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_virtual_store_dir: Option<String>,
    /// The hash of each `ghReleaseTools` entry, by `<owner>/<repo>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gh_release_tools: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoist_pattern: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoist_workspace_packages: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_optional_dependencies: Option<Vec<String>>,
    /// `addMissingPeerTypes`, recorded only while it is on. pnpm v11 has no
    /// such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_missing_peer_types: Option<bool>,
    /// `projectScopedOptionalPeers`, recorded only while it is on. pnpm v11
    /// has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_scoped_optional_peers: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inject_workspace_packages: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_workspace_packages: Option<serde_json::Value>,
    /// The selected wanted lockfile format, recorded for a non-default format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile_format: Option<String>,
    /// Whether the lockfile records the resolution settings, which
    /// `lockfile.includeResolutionSettings` or `lockfile.format: v13` turns
    /// on. Recorded only while it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile_include_resolution_settings: Option<bool>,
    /// `lockfile.integrityTarget`, recorded only while it is not the
    /// default. pnpm v11 has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile_integrity_target: Option<String>,
    /// Minutes a published version must age before it may be installed.
    /// pnpm resolves this to a concrete `24 * 60` default, so it must be
    /// recorded for pnpm's all-key freshness check to stay on the fast
    /// path after a pacquet install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_release_age: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_release_age_exclude: Option<Vec<String>>,
    /// Whether versions whose registry metadata lacks a `time` field
    /// pass the maturity check. pnpm defaults this to `true`, so it is
    /// recorded for the same reason as [`Self::minimum_release_age`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_release_age_ignore_missing_time: Option<bool>,
    /// Registry overrides for accepting versions without a publication time.
    /// An empty map records that the install enforced the global timestamp
    /// requirement even when no registry declared an override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_ignore_missing_time: Option<BTreeMap<String, bool>>,
    /// pnpm resolves this to `true` when `minimumReleaseAge` is
    /// explicitly configured and the user didn't set it themselves, so
    /// the recorded value is that resolved form, not the raw setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_release_age_strict: Option<bool>,
    /// `referenceTime`, the fixed time lockfile verification checks
    /// at. pnpm v11 has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_download_mirrors: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_linker: Option<NodeLinker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_linker_excluded: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_extensions: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patched_dependencies: Option<IndexMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peers_suffix_max_length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefer_workspace_packages: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub production: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_hoist_pattern: Option<Vec<String>>,
    /// What decides the lockfile keys of registry packages: each prefix
    /// `registries` and `namedRegistries` declare, mapped to its URL.
    /// Recorded only when a prefix is declared, and only by an install that
    /// verified the lockfile's keys, so a state written under other
    /// registries, or by a pnpm that did not key by them, proves nothing about
    /// the lockfile's keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_prefixes: Option<BTreeMap<String, String>>,
    /// The registries the lockfile's plain `packages:` keys resolved from:
    /// each scope route (`@<scope>`) in force when an install last resolved
    /// them, mapped to its URL. A plain key names no registry, so this record
    /// is what tells a key's package came from a registry its scope no
    /// longer routes to. An install that resolves the whole lockfile records
    /// the routes it ran under; one that keeps part of the lockfile as
    /// recorded, a frozen or a filtered install, keeps the previous record
    /// while a plain key still sits under a moved route. `None` when written
    /// by a pnpm that did not record them.
    ///
    /// The default registry is not recorded: switching it is routinely a
    /// switch between mirrors of one registry, and tracking it would resolve
    /// every unscoped package again on each switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_routes: Option<BTreeMap<String, String>>,
    /// The scope routes used by the install that validated the recorded projects,
    /// when they differ from [`Self::registry_routes`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_registry_routes: Option<BTreeMap<String, String>>,
    /// The validated importers were resolved under [`Self::installed_registry_routes`].
    /// A frozen install can materialize the same routes without resolving any importer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub selected_registry_routes_resolved: bool,
    /// `runtime`, recorded only while it is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<bool>,
    /// `runtimeOnFail`, recorded only when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_on_fail: Option<RuntimeOnFail>,
    /// `skills.dirs`, recorded only when set. pnpm v11 has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills_dirs: Option<Vec<String>>,
    /// `skills.gitignore`, recorded only while it is off. pnpm v11 has no
    /// such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills_gitignore: Option<bool>,
    /// Configured `tools.<name>.mirror` / `channels` runtime mirrors, recorded
    /// only when set. pnpm v11 has no such setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_mirrors: Option<BTreeMap<String, String>>,
    /// The store directory a configured `storeDir` resolves to, recorded
    /// only when set. The modules directory is linked from the store it was
    /// installed with, so a change must reach the install that recreates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_dir: Option<String>,
    /// The `supportedArchitectures` the install ran with, as pnpm's
    /// config JSON (`{ os, cpu, libc }`). A change must invalidate the
    /// repeat-install fast path so previously skipped platform packages
    /// are re-evaluated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_architectures: Option<serde_json::Value>,
    /// `trustLockfile`, recorded only while it is on. Turned off, the lockfile
    /// that no install verified has to be verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_lockfile: Option<bool>,
    /// The lockfile-verification cache is keyed by the trust-policy
    /// settings, like the `minimumReleaseAge*` family: a policy turned
    /// on or an exclude list shrunk must make the workspace state look
    /// stale so the repeat-install fast path doesn't skip the verifier
    /// fan-out. Recorded only when the user configured the setting,
    /// matching pnpm's raw (default-`undefined`) config values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_policy: Option<TrustPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_policy_exclude: Option<Vec<String>>,
    /// Which global-virtual-store slots are project-scoped depends on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_effects_cache_exclude: Option<Vec<String>>,
    /// `sideEffectsCache.key.excludeNodeVersion`, recorded only while
    /// `true`. It changes the cache keys and slots of built packages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_effects_cache_exclude_node_version: Option<bool>,
    /// The hash of the variables `sideEffectsCache.key.env` lists,
    /// recorded only when it lists any. A changed value means the linked
    /// builds were made for another target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_effects_cache_env_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_policy_ignore_after: Option<u64>,
    /// The directory a configured `virtualStoreDir` resolves to, recorded
    /// only when set, for the reason given on [`Self::store_dir`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_store_dir: Option<String>,
    /// `virtualStoreDirMaxLength`. An unset value reads as the default. The
    /// virtual store's slot names are cut to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_store_dir_max_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_package_patterns: Option<Vec<String>>,
}

/// pnpm's `trustPolicy: 'no-downgrade' | 'off'`. Same wire format as
/// `pnpm_config::TrustPolicy`; duplicated here for the same reason
/// as [`NodeLinker`] below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrustPolicy {
    Off,
    NoDowngrade,
}

/// What to do when a runtime declared through `devEngines.runtime` or
/// `engines.runtime` does not match the current process.
///
/// The `runtimeOnFail` setting overrides the manifest-level `onFail` value.
/// `download` reifies the runtime as a dependency; the other modes leave it
/// as an engine constraint only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeOnFail {
    Download,
    Error,
    Warn,
    Ignore,
}

impl RuntimeOnFail {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Download => "download",
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Ignore => "ignore",
        }
    }
}

/// pnpm's `nodeLinker: 'hoisted' | 'isolated' | 'pnp'`. Same wire
/// format as `pnpm_modules_yaml::NodeLinker`; duplicated here rather
/// than depending on `pnpm-modules-yaml` so `workspace-state` stays
/// independent of the install pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeLinker {
    Hoisted,
    Isolated,
    Pnp,
    Loaded,
}

/// Error returned by [`update_workspace_state`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum UpdateWorkspaceStateError {
    #[display("Failed to create directory {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_STATE_CREATE_DIR))]
    CreateDir { path: PathBuf, source: io::Error },

    #[display("Failed to serialize workspace state: {_0}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_STATE_SERIALIZE_JSON))]
    SerializeJson(serde_json::Error),

    #[display("Failed to write {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_STATE_WRITE_IO))]
    WriteFile { path: PathBuf, source: io::Error },
}

/// Write `state` to `<workspace_dir>/node_modules/.pnpm-workspace-state-v1.json`.
///
/// Writes to a temporary file in the same directory, then atomically
/// renames it into place, so a concurrent reader (pnpm or pacquet)
/// never observes a half-written file
/// ([#12020](https://github.com/pnpm/pnpm/issues/12020)). Two pnpm
/// processes installing one workspace at once both write it, so the
/// rename retries the transient lock errors Windows raises for the other
/// writer's handle.
///
/// The serialized bytes are `JSON.stringify(state, undefined, 2) + '\n'`:
/// `serde_json`'s pretty printer uses the same 2-space indent and `": "`
/// separator as JS, so the on-disk bytes round-trip cleanly between the
/// two writers.
pub fn update_workspace_state(
    workspace_dir: &Path,
    state: &WorkspaceState,
) -> Result<(), UpdateWorkspaceStateError> {
    update_workspace_state_in_modules(&workspace_dir.join("node_modules"), state)
}

/// Atomically write workspace state inside the selected installation directory.
#[expect(
    clippy::missing_panics_doc,
    reason = "a file name joined onto `modules_dir` always has a parent"
)]
pub fn update_workspace_state_in_modules(
    modules_dir: &Path,
    state: &WorkspaceState,
) -> Result<(), UpdateWorkspaceStateError> {
    let file_path = modules_dir.join(WORKSPACE_STATE_FILENAME);
    let parent = file_path.parent().expect("workspace-state path always has a parent");
    pnpm_fs::create_dir_all_with_retry(parent)
        .map_err(|source| UpdateWorkspaceStateError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    let mut serialized =
        serde_json::to_string_pretty(state).map_err(UpdateWorkspaceStateError::SerializeJson)?;
    serialized.push('\n');
    let write = |source| UpdateWorkspaceStateError::WriteFile { path: file_path.clone(), source };
    let mut temp = pnpm_fs::umask_named_tempfile_in(parent).map_err(write)?;
    temp.write_all(serialized.as_bytes()).map_err(write)?;
    let temp = temp.into_temp_path();
    pnpm_fs::rename_with_retry(&temp, &file_path).map_err(write)
}

/// Read the workspace state file at `<workspace_dir>/node_modules/.pnpm-workspace-state-v1.json`.
///
/// Returns `Ok(None)` when the file does not exist.
pub fn load_workspace_state(
    workspace_dir: &Path,
) -> Result<Option<WorkspaceState>, LoadWorkspaceStateError> {
    load_workspace_state_in_modules(&workspace_dir.join("node_modules"))
}

/// Read workspace state inside the selected installation directory.
pub fn load_workspace_state_in_modules(
    modules_dir: &Path,
) -> Result<Option<WorkspaceState>, LoadWorkspaceStateError> {
    let file_path = modules_dir.join(WORKSPACE_STATE_FILENAME);
    let text = match fs::read_to_string(&file_path) {
        Ok(text) => text,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(LoadWorkspaceStateError::ReadFile { path: file_path, source });
        }
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|source| LoadWorkspaceStateError::ParseJson { path: file_path, source })
}

/// Error returned by [`load_workspace_state`].
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum LoadWorkspaceStateError {
    #[display("Failed to read {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_STATE_READ_IO))]
    ReadFile { path: PathBuf, source: io::Error },

    #[display("Failed to parse {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_STATE_PARSE_JSON))]
    ParseJson { path: PathBuf, source: serde_json::Error },
}

/// Wall-clock milliseconds since the Unix epoch, matching JS
/// `Date.now()` and the `lastValidatedTimestamp` value pnpm writes.
///
/// Saturates at `i64::MAX` because the JSON field is signed and the year
/// 2038-pre-292277026596 range is the only one that matters.
#[must_use]
pub fn now_millis() -> i64 {
    millis_since_epoch(SystemTime::now())
}

/// Milliseconds since the Unix epoch of `time`, in the same units as
/// [`now_millis`]. Lets a caller that reads the clock through a
/// dependency-injection seam produce the value the state file records.
#[must_use]
pub fn millis_since_epoch(time: SystemTime) -> i64 {
    let millis = time.duration_since(UNIX_EPOCH).map_or(0, |duration| duration.as_millis());
    i64::try_from(millis).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests;
