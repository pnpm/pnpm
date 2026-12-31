pub use pnpm_resolving_resolver_base::{
    PackageExtension,
    PeerDependencyMeta,
    ReleaseToolEntry,
};
pub use remote::{
    RemoteCacheSettings,
    RemoteSideEffectsCacheSettings,
};

use super::{
    UnusedEntrySetting,
    overlay_some,
};
use crate::AuditLevel;
use indexmap::IndexMap;
use pnpm_workspace::map_settings::UnusedEntryPolicy;
use serde::{
    Deserialize,
    Deserializer,
};
use std::collections::{
    BTreeMap,
    HashMap,
};

mod remote;

/// The value of an `allowBuilds` entry.
///
/// pnpm scaffolds an entry per ignored build with the placeholder string
/// `set this to true or false` for the user to edit, so the file it wrote
/// itself must stay loadable. Only [`AllowBuild::Decided`] entries reach
/// [`Config::allow_builds`](crate::settings::Config::allow_builds); an undecided one leaves the package under the
/// default-deny policy, exactly as pnpm's `createAllowBuildFunction`
/// (which matches on `true`/`false` and ignores anything else) does.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(untagged)]
pub enum AllowBuild {
    Decided(bool),
    Undecided(String),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(untagged)]
pub enum PnpmfileSetting {
    Single(String),
    Multiple(Vec<String>),
}

impl AllowBuild {
    /// The policy this entry resolves to, or `None` while it is still an
    /// unedited placeholder.
    #[must_use]
    pub fn decided(&self) -> Option<bool> {
        match self {
            AllowBuild::Decided(allowed) => Some(*allowed),
            AllowBuild::Undecided(_) => None,
        }
    }
}

/// The value of a `permissions.<pkg>.skills` entry: whether pnpm links
/// every skill the package ships, or only the chosen ones.
///
/// Unlike [`AllowBuild`], there is no undecided placeholder: pnpm only
/// writes skills decisions it has read, and a value that names neither a
/// boolean nor a list is a settings error, not a scaffold to fill.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(untagged)]
pub enum SkillsPermission {
    /// Link every skill the package ships, wherever discovery finds one.
    All(bool),
    /// Link exactly the named skill directories. A skill the list does not
    /// name is left unlinked and is never offered for approval again: the
    /// list is the decision.
    Chosen(Vec<String>),
}

impl SkillsPermission {
    /// Whether this entry links a skill named `skill`. Always decidable:
    /// skills decisions have no placeholder form.
    #[must_use]
    pub fn links_skill(&self, skill: &str) -> bool {
        match self {
            SkillsPermission::All(true) => true,
            SkillsPermission::All(false) => false,
            SkillsPermission::Chosen(chosen) => chosen.iter().any(|name| name == skill),
        }
    }

    /// The all-or-nothing decision for the package, or `None` when the
    /// entry names a chosen list and decisions must be per skill.
    #[must_use]
    pub fn as_all(&self) -> Option<bool> {
        match self {
            SkillsPermission::All(allowed) => Some(*allowed),
            SkillsPermission::Chosen(_) => None,
        }
    }

    /// Whether this entry links at least one skill, however many the
    /// package ships. A call site that reads nothing but this cannot decide
    /// a chosen entry's per-skill questions.
    #[must_use]
    pub fn links_any(&self) -> bool {
        match self {
            SkillsPermission::All(true) => true,
            SkillsPermission::All(false) => false,
            SkillsPermission::Chosen(chosen) => !chosen.is_empty(),
        }
    }
}

/// Reduce a parsed `allowBuilds` map to the entries that drive the build
/// policy, dropping the ones still awaiting a decision.
#[must_use]
pub fn decided_allow_builds(allow_builds: HashMap<String, AllowBuild>) -> HashMap<String, bool> {
    allow_builds
        .into_iter()
        .filter_map(|(pkg, value)| Some((pkg, value.decided()?)))
        .collect()
}

/// A program pnpm downloads through a base URL, which is what a mirror
/// can replace, or [`Self::GitHub`], the source of `gh-release:` and
/// `aqua:` tools.
///
/// Deno and Yarn are absent on purpose: both read the GitHub API for
/// their release metadata and take asset URLs out of the response, so a
/// base URL cannot stand in for either. Naming one would promise
/// something pnpm cannot do, and a closed set says so where the
/// configuration is written rather than after it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tool {
    Node,
    Bun,
    Python,
    Rust,
    /// A mirror of GitHub's releases: see `pnpm_github_releases::GithubMirror`.
    #[serde(rename = "github")]
    GitHub,
}

/// What pnpm is told about one tool it downloads, keyed by the tool
/// under `tools`.
///
/// A tool here is a program pnpm fetches to run something with: a
/// JavaScript runtime, a Python interpreter, a Rust toolchain, another
/// package manager.
/// Where the packages of an ecosystem come from is a separate question,
/// answered by `registry` and the `registries` entries that name an
/// ecosystem.
///
/// Read from the global `config.yaml` and `PNPM_CONFIG_TOOLS` only. A
/// `pnpm-workspace.yaml` that names one is ignored, because naming a
/// mirror chooses which program runs on the machine of everyone who
/// clones the repository.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ToolSettings {
    /// Where this tool's builds are downloaded from, in place of the
    /// project that publishes them, as the base URL its own layout hangs
    /// off. A tool that publishes several lines of builds has the line
    /// below this base, the way its own tree lays them out.
    pub mirror: Option<String>,
    /// Where one line of this tool's builds comes from, for a tool that
    /// publishes more than one and a line that does not come from the
    /// same place as the rest. An entry here answers for the channel it
    /// names; every other channel is left to [`Self::mirror`].
    ///
    /// Only Node.js publishes channels of the tools pnpm downloads, so
    /// naming them for another is refused rather than left to do
    /// nothing. [`Tool::has_channels`] is what decides.
    pub channels: Option<BTreeMap<String, String>>,
}

impl Tool {
    /// Whether this tool publishes more than one line of builds.
    #[must_use]
    pub fn has_channels(self) -> bool {
        match self {
            Self::Node => true,
            Self::Bun | Self::Python | Self::Rust | Self::GitHub => false,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct CargoSettings {
    pub enabled: bool,
}

/// The sparse index `cargo` itself resolves from, which pnpm resolves from
/// when `registries` declares no Cargo index.
///
/// Spelled without the trailing slash a declared index is normalized to,
/// because `pnpm_cargo_resolver::is_crates_io` compares against this exact
/// string to recognize crates.io.
pub const DEFAULT_CARGO_INDEX_URL: &str = "https://index.crates.io";

/// The Simple API `pip` itself resolves from, which pnpm resolves from when
/// `registries` declares no `PyPI` index.
pub const DEFAULT_PYPI_INDEX_URL: &str = "https://pypi.org/simple/";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PythonSettings {
    pub enabled: bool,
    /// The interpreter to install every Python project with. `None` lets
    /// pnpm choose one the project accepts.
    pub executable: Option<String>,
    pub overrides: Vec<String>,
    pub constraints: Vec<String>,
    pub extras: Vec<String>,
    pub groups: Vec<String>,
    /// The Python versions `pylock.toml` is resolved for, each a minor
    /// version such as `3.12` or a full one such as `3.12.7`. Empty locks
    /// for the version of the interpreter the install runs on.
    pub versions: Vec<String>,
}

impl Default for PythonSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            executable: None,
            overrides: Vec::new(),
            constraints: Vec::new(),
            extras: Vec::new(),
            groups: vec!["dev".to_string()],
            versions: Vec::new(),
        }
    }
}

/// The releases of [python-build-standalone], the interpreter builds uv,
/// rye, hatch and mise install too.
///
/// [python-build-standalone]: https://github.com/astral-sh/python-build-standalone
pub const DEFAULT_PYTHON_DOWNLOAD_URL: &str =
    "https://github.com/astral-sh/python-build-standalone/releases";

/// The server Rust releases are published on, which rustup reads as
/// `RUSTUP_DIST_SERVER`. Every release lives under its `dist` directory.
pub const DEFAULT_RUST_DIST_SERVER: &str = "https://static.rust-lang.org";

/// `lockfile` as written: either a bare boolean, or the section that turns
/// the lockfile on and configures what it records.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
#[serde(untagged)]
pub enum LockfileSetting {
    Enabled(bool),
    Settings(LockfileSettings),
}

/// What the lockfile records beyond the resolved dependency graph, and where
/// and how pnpm writes it.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct LockfileSettings {
    pub include_resolution_settings: Option<bool>,
    pub integrity_target: Option<pnpm_lockfile::IntegrityTarget>,
    pub format: Option<pnpm_lockfile::LockfileFormat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_tarball_url: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_links: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<GitBranchSetting>,
}

/// `lockfile.gitBranch` as written: either a boolean that enables branch
/// lockfiles, or the section carrying all its parts.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
#[serde(untagged)]
pub enum GitBranchSetting {
    Enabled(bool),
    Section(GitBranchSettings),
}

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct GitBranchSettings {
    pub enabled: Option<bool>,
    pub merge: Option<bool>,
    pub merge_branch_pattern: Option<Vec<String>>,
}

impl From<GitBranchSetting> for GitBranchSettings {
    fn from(setting: GitBranchSetting) -> Self {
        match setting {
            GitBranchSetting::Enabled(enabled) => {
                Self { enabled: Some(enabled), ..Self::default() }
            }
            GitBranchSetting::Section(section) => section,
        }
    }
}

/// `sideEffectsCache` as written: either a bare boolean, or the declaration
/// carrying all its parts.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(untagged)]
pub enum SideEffectsCacheSetting {
    Enabled(bool),
    /// Boxed because the shorthand is one byte and this is not, and an
    /// `Option<SideEffectsCacheSetting>` sits in a struct built for every
    /// workspace file read.
    Settings(Box<SideEffectsCacheSettings>),
}

/// Written by hand so that an error inside the object form, such as the
/// per-package form of a `key` field, reaches the user instead of an
/// untagged enum's "did not match any variant".
impl<'de> Deserialize<'de> for SideEffectsCacheSetting {
    fn deserialize<Source: Deserializer<'de>>(deserializer: Source) -> Result<Self, Source::Error> {
        struct SettingVisitor;
        impl<'de> serde::de::Visitor<'de> for SettingVisitor {
            type Value = SideEffectsCacheSetting;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a boolean or a sideEffectsCache object")
            }

            fn visit_bool<Failure: serde::de::Error>(
                self,
                enabled: bool,
            ) -> Result<Self::Value, Failure> {
                Ok(SideEffectsCacheSetting::Enabled(enabled))
            }

            fn visit_map<Entries: serde::de::MapAccess<'de>>(
                self,
                map: Entries,
            ) -> Result<Self::Value, Entries::Error> {
                SideEffectsCacheSettings::deserialize(serde::de::value::MapAccessDeserializer::new(
                    map,
                ))
                .map(Box::new)
                .map(SideEffectsCacheSetting::Settings)
            }
        }
        deserializer.deserialize_any(SettingVisitor)
    }
}

/// Where a dependency's build output may be reused from: this machine, and,
/// through [`Self::remote`], other machines in the same organization.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SideEffectsCacheSettings {
    /// Restore a package's build from the cache when one is present.
    pub read: Option<bool>,
    /// Save a package's build output to the cache.
    pub write: Option<bool>,
    pub remote: Option<RemoteSideEffectsCacheSettings>,
    /// See [`Config::side_effects_cache_exclude`](crate::settings::Config::side_effects_cache_exclude).
    pub exclude: Option<Vec<String>>,
    /// See [`Config::side_effects_cache_key`](crate::settings::Config::side_effects_cache_key).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<SideEffectsCacheKeySettings>,
    /// Set for a declaration from the environment or an `updateConfig`
    /// hook, where an omitted `read` or `write` keeps the value it had.
    /// In a configuration file an omitted gate is `true`.
    #[serde(skip)]
    pub(crate) keeps_omitted_gates: bool,
}

/// `sideEffectsCache.key`: what a project adds to, or leaves out of, the
/// side-effects cache key of its dependency builds. A source that sets one
/// field leaves the other as it was.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SideEffectsCacheKeySettings {
    /// Names of environment variables whose values are hashed into the key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<ForEveryPackage<Vec<String>>>,
    /// Leave the Node.js major out of the key's host part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude_node_version: Option<ForEveryPackage<bool>>,
}

impl SideEffectsCacheKeySettings {
    pub(crate) fn overlay(&mut self, other: Self) {
        overlay_some(&mut self.env, other.env);
        overlay_some(&mut self.exclude_node_version, other.exclude_node_version);
    }
}

/// A value of a `sideEffectsCache.key` field that applies to every package.
///
/// The field can later also take a map of package patterns. Until then a
/// map fails to parse with an error that says so, so that a configuration
/// written for the map form is not read as something else.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct ForEveryPackage<Value>(pub Value);

impl<'de, Value: serde::de::DeserializeOwned> Deserialize<'de> for ForEveryPackage<Value> {
    fn deserialize<Source: Deserializer<'de>>(deserializer: Source) -> Result<Self, Source::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        if raw.is_object() {
            return Err(serde::de::Error::custom(
                "a map of package patterns is not supported yet in sideEffectsCache.key",
            ));
        }
        serde_json::from_value(raw).map(ForEveryPackage).map_err(serde::de::Error::custom)
    }
}

/// `audit` entry: settings that tune `pnpm audit`. Supersedes the
/// deprecated top-level `auditLevel` and the `auditConfig` entry.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AuditSettings {
    /// Minimum vulnerability severity `pnpm audit` reports on.
    /// Supersedes the deprecated top-level `auditLevel`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<AuditLevel>,

    /// GHSA IDs `pnpm audit` ignores. Supersedes the deprecated
    /// [`AuditConfig::ignore_ghsas`](crate::setting_types::AuditConfig::ignore_ghsas).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore: Option<Vec<String>>,

    /// How to handle ignored advisories absent from the report.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unused: Option<UnusedEntryPolicy>,

    /// Deprecated boolean spelling of [`Self::unused`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_prune: Option<bool>,
}

impl AuditSettings {
    pub(super) fn cleanup(&self) -> Option<UnusedEntrySetting> {
        self.unused
            .map(UnusedEntrySetting::Policy)
            .or_else(|| self.ignore_prune.map(UnusedEntrySetting::Prune))
    }
}

/// `update` entry: settings that tune `pnpm update` (and `pnpm
/// outdated`, which previews it). Supersedes the deprecated
/// `updateConfig`.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateSettings {
    /// `ignoreDeps`: dependency-name patterns `pnpm update` and `pnpm
    /// outdated` skip. Glob/negation patterns. Equivalent to the
    /// deprecated [`UpdateConfig::ignore_dependencies`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_deps: Option<Vec<String>>,

    /// `changeset`: generate a changeset for the updated production
    /// dependencies by default, as if `pnpm update` were run with
    /// `--changeset`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changeset: Option<bool>,

    /// Whether `pnpm outdated` and `pnpm update` should also look at
    /// the GitHub Actions referenced by the workflow files. Opt-in:
    /// neither command reads them unless this is set to `true` or
    /// `--include-github-actions` is passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_actions: Option<bool>,

    /// `githubActionsServer`: the base URL of the GitHub server that
    /// hosts the repositories of the GitHub Actions referenced by the
    /// workflow files (for example, a GitHub Enterprise Server). When
    /// not set, the `GITHUB_SERVER_URL` environment variable is used,
    /// falling back to <https://github.com>.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_actions_server: Option<String>,
}

/// One task's entry in the `tasks` section. A task name is a script name:
/// `pnpm -r run <name>` runs the task named `<name>` in every selected
/// project.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase", default)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror a pnpm-workspace.yaml configuration section."
    )
)]
pub struct TaskSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<i64>,

    #[serde(skip)]
    pub(super) invalid_concurrency: Option<serde_json::Value>,

    /// The concurrency group the task counts against: at most
    /// `concurrencyGroups.<group>` tasks of the group run at once on the
    /// machine, across every pnpm process. See
    /// [`Config::concurrency_groups`](crate::settings::Config::concurrency_groups).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency_group: Option<String>,

    /// When this task and others of its concurrency group are waiting for
    /// a slot, a higher value starts before waiters that arrived earlier.
    /// Omitted and `0` are the same; a negative value starts after `0`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,

    #[serde(skip)]
    pub(super) invalid_priority: Option<serde_json::Value>,

    /// The tasks that must complete before this one may start. A `^name`
    /// entry names the task in each of the project's workspace
    /// dependencies; a bare `name` entry names the task in the same
    /// project.
    ///
    /// A task with no declaration behaves as `dependsOn: ['^<its own
    /// name>']`. An entry with `dependsOn` omitted declares an empty
    /// dependency list, the task depends on nothing and may start
    /// immediately.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,

    /// The globs, relative to the project directory, naming the files the
    /// task produces. Declaring `outputs` (even as `[]`, the positive
    /// assertion that the task produces no files) is what makes a task
    /// cacheable by `pnpm pipeline`; a task without the key runs normally.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Vec<String>>,

    /// The globs, relative to the project directory, narrowing the task's
    /// cache-key inputs. Absent, the inputs are every tracked (and
    /// untracked, unignored) file of the project; a `+`-prefixed entry adds
    /// to that default instead of replacing it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<String>>,

    /// Environment variable names whose values participate in the task's
    /// cache key. Values are hashed into the key, never recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<Vec<String>>,

    /// `false` opts a task with declared `outputs` out of the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<bool>,

    /// Opt into local Cargo state snapshots for this project-relative target
    /// directory. Pipeline always executes the task and sets Cargo's target
    /// and build directories to this path. Overrides output-cache restoration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo_target_dir: Option<String>,

    /// Fields this version of pnpm does not read, kept only until
    /// [`WorkspaceSettings::collect_key_issues`](super::WorkspaceSettings::collect_key_issues)
    /// has named them in its report and cleared them.
    #[serde(flatten, skip_serializing_if = "IndexMap::is_empty")]
    pub unknown: IndexMap<String, serde_json::Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror a pnpm-workspace.yaml configuration section."
    )
)]
struct RawTaskSettings {
    concurrency: Option<serde_json::Value>,
    concurrency_group: Option<String>,
    priority: Option<serde_json::Value>,
    depends_on: Option<Vec<String>>,
    outputs: Option<Vec<String>>,
    inputs: Option<Vec<String>>,
    env: Option<Vec<String>>,
    cache: Option<bool>,
    cargo_target_dir: Option<String>,
    #[serde(flatten)]
    unknown: IndexMap<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for TaskSettings {
    fn deserialize<De: Deserializer<'de>>(deserializer: De) -> Result<Self, De::Error> {
        use serde::de::Error as _;
        let raw = Option::<RawTaskSettings>::deserialize(deserializer)?
            .ok_or_else(|| De::Error::custom(EMPTY_TASK_ENTRY_ERROR))?;
        let concurrency = raw.concurrency.as_ref().and_then(serde_json::Value::as_i64);
        let invalid_concurrency = raw.concurrency.filter(|value| value.as_i64().is_none());
        let priority = raw.priority.as_ref().and_then(json_i32);
        let invalid_priority = raw.priority.filter(|value| json_i32(value).is_none());
        Ok(Self {
            concurrency,
            invalid_concurrency,
            concurrency_group: raw.concurrency_group,
            priority,
            invalid_priority,
            depends_on: raw.depends_on,
            outputs: raw.outputs,
            inputs: raw.inputs,
            env: raw.env,
            cache: raw.cache,
            cargo_target_dir: raw.cargo_target_dir,
            unknown: raw.unknown,
        })
    }
}

const EMPTY_TASK_ENTRY_ERROR: &str = "a `tasks` entry must be a mapping. \
    Write `{}` for a task with no settings, or remove the entry to keep the default \
    `dependsOn: ['^<task>']`";

fn json_i32(value: &serde_json::Value) -> Option<i32> {
    value
        .as_i64()
        .map(i32::try_from)
        .and_then(Result::ok)
}

/// `updateConfig` entry: settings that tune `pnpm update`.
///
/// Deprecated in favor of [`UpdateSettings`], kept for backward
/// compatibility until the next major version.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateConfig {
    /// Generate changesets for production dependency changes by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changeset: Option<bool>,

    /// Dependency-name patterns `pnpm update` skips. Glob/negation
    /// patterns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_dependencies: Option<Vec<String>>,

    /// Whether `pnpm outdated` and `pnpm update` should also look at
    /// the GitHub Actions referenced by the workflow files. Opt-in:
    /// neither command reads them unless this is set to `true` or
    /// `--include-github-actions` is passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_actions: Option<bool>,

    /// The base URL of the GitHub server that hosts the repositories of
    /// the GitHub Actions referenced by the workflow files (for example,
    /// a GitHub Enterprise Server). When not set, the
    /// `GITHUB_SERVER_URL` environment variable is used, falling back to
    /// <https://github.com>.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_actions_server: Option<String>,
}

/// `peerDependencyRules` entry: customizations applied when reporting
/// peer-dependency issues.
///
/// - `ignoreMissing` / `allowAny` are glob/negation pattern lists
///   (matched against the peer package name).
/// - `allowedVersions` maps a peer selector (`name`, or the override
///   form `parent>name` / `parent@range>name`) to an extra semver range
///   that should be accepted.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PeerDependencyRules {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore_missing: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_any: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_versions: Option<BTreeMap<String, String>>,
}

/// Refuse `channels` for a tool that publishes one line of builds, where
/// it would otherwise sit in the configuration doing nothing.
///
/// Checked as the value is read so that every source is covered: the
/// workspace file, the global `config.yaml` and `PNPM_CONFIG_TOOLS` all
/// arrive through serde.
pub(crate) fn deserialize_tools<'de, Deser: Deserializer<'de>>(
    deserializer: Deser,
) -> Result<Option<BTreeMap<Tool, ToolSettings>>, Deser::Error> {
    use serde::de::Error as _;
    let tools = Option::<BTreeMap<Tool, ToolSettings>>::deserialize(deserializer)?;
    for (tool, settings) in tools.iter().flatten() {
        if settings.channels.is_some() && !tool.has_channels() {
            return Err(Deser::Error::custom(format!(
                "{tool:?} publishes one line of builds, so it has no channels to name",
            )));
        }
    }
    Ok(tools)
}
