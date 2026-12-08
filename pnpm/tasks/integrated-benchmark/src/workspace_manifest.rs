//! Pacquet's prod manifest type
//! (`pnpm_config::workspace_yaml::WorkspaceSettings`) is shaped for
//! deserializing user input as an additive overlay over `Config`; it
//! is `Deserialize`-only, has no `supportedArchitectures` /
//! `allowBuilds` fields, and its semantics are "apply non-`None` fields
//! onto an existing `Config`". The benchmark needs to *emit* a complete
//! workspace manifest including those benchmark-only fields, so this
//! module defines a small `Serialize + Deserialize` shape with just
//! the keys we read and write.

use crate::fixtures::PNPM_WORKSPACE;
use serde::{
    Deserialize,
    Serialize,
};
use std::collections::BTreeMap;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the benchmark fixture pnpm-workspace.yaml format."
    )
)]
pub struct MinimalWorkspaceManifest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_dir: Option<String>,
    /// Packument-metadata cache location (`<cacheDir>/v12/metadata-full`).
    /// The benchmark forces this bench-local (`./cache-dir`) for the same
    /// reason it forces `storeDir` local: so the cold-cache scenarios can
    /// wipe it per-iteration. Left at the global default it would survive
    /// every wipe, leaving the direct client's resolution served from a
    /// warm mirror, which makes "cold cache" cold in name only and hides
    /// pnpr's resolution-offload win. Both pnpm and pacquet read it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_install_peers: Option<bool>,
    /// Pin `addMissingPeerTypes` to match `fixtures/pnpm-lock.yaml` across revisions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_missing_peer_types: Option<bool>,
    /// Pin `autoDedupe` to match `fixtures/pnpm-lock.yaml` across revisions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_dedupe: Option<bool>,
    /// Pin `dedupePeerDependents` to match `fixtures/pnpm-lock.yaml` across
    /// revisions. A revision that no longer reads it resolves as with `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedupe_peer_dependents: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_scripts: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockfile: Option<bool>,
    /// Workspace project globs. The benchmark forces this to `['.']`
    /// (workspace root only) whenever the fixture doesn't set it. The
    /// root-only default keeps the fresh-resolve install path's
    /// `find_workspace_projects` walk from recursing into the
    /// per-revision `<bench_dir>/pacquet/` clone of `pnpm/pnpm` and
    /// trip over the repo's intentionally malformed test fixtures
    /// (e.g. an `invalid-package-json` fixture). Both pnpm and pacquet
    /// default to `[".", "**"]` when the field is absent, which is why
    /// a synthesized manifest with no `packages:` field pulls the
    /// source tree into the install's project enumeration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packages: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedupe_injected_deps: Option<bool>,
    /// The `virtualStoreType` setting, `project` or `global`. Effective
    /// default is `global`, so the benchmark fixture pins this to
    /// `project` to preserve the project-local
    /// `<project>/node_modules/.pnpm` baseline layout rather than writing
    /// slots under `<storeDir>/links/<scope>/<name>/<version>/<hash>`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub virtual_store_type: Option<String>,
    /// The `enableModulesDir` setting. `false` makes an install resolve,
    /// write the lockfile and fetch into the store without creating
    /// `node_modules`; the store-only scenario measures that path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_modules_dir: Option<bool>,
    /// The `storeIndexFormat` setting: `sqlite` (the default) or `files`,
    /// the per-file index a store shared between machines uses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_index_format: Option<String>,
    /// The `trustLockfile` setting. `true` skips the supply-chain
    /// verification of the loaded lockfile, which reads every entry's
    /// packument and would otherwise hide what the resolution itself
    /// fetches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_lockfile: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo: Option<CargoSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported_architectures: Option<SupportedArchitectures>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub allow_builds: BTreeMap<String, bool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CargoSettings {
    pub enabled: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SupportedArchitectures {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub os: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cpu: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub libc: Vec<String>,
}

impl MinimalWorkspaceManifest {
    /// The default manifest the benchmark uses when no `--fixture-dir`
    /// is provided.
    ///
    /// The fixture pins `supportedArchitectures` to every OS/CPU/libc
    /// pnpm releases for, so pnpm on Linux CI doesn't skip darwin-only
    /// optionals (e.g. `fsevents`) while pacquet installs every snapshot
    /// unconditionally, the asymmetry would tilt the benchmark in
    /// pnpm's favour. It also pins `allowBuilds` to `false` for the
    /// packages whose postinstalls would otherwise trip pnpm's
    /// `ERR_PNPM_IGNORED_BUILDS` warning under `ignore-scripts=true`.
    pub fn default_for_benchmark() -> Self {
        serde_saphyr::from_str(PNPM_WORKSPACE).expect("parse default pnpm-workspace.yaml fixture")
    }
}
