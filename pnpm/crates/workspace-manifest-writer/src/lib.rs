#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

//! Format-preserving writer for `pnpm-workspace.yaml`'s catalog blocks.
//!
//! Given a set of updated catalogs, merge them into the `catalog:` /
//! `catalogs:` blocks of an existing `pnpm-workspace.yaml` (or create the
//! file) while preserving the comments, blank lines, key order, and quote
//! styles of everything it does not touch.

pub use build_settings::{
    LEGACY_BUILD_SETTINGS,
    PermissionValue,
    UNDECIDED_ALLOW_BUILD,
    scaffold_allow_builds,
    set_allow_builds,
    set_allow_builds_clearing_legacy,
    set_global_packages_permissions,
    set_global_packages_skills_dirs,
    set_global_skills_dirs,
    set_permissions,
};
pub use catalog_references::CatalogReferenceSources;
pub use edit::{
    PatchFixClaimMode,
    allow_build_key_package_name,
};
pub use field_updates::{
    EditManifestFieldError,
    ManifestEdit,
    edit_manifest_field,
    is_owned_by_config_dependency,
    update_manifest_field,
    update_private_manifest_field,
    update_workspace_setting,
};
pub use nested_setting::{
    SettingInput,
    update_nested_setting,
};
pub use pnpm_config::version_policy::ResolvedPackageVersions;
pub use version_policies::{
    commit_patched_dependency,
    removable_patched_dependencies,
    remove_overrides,
    remove_patched_dependencies,
    set_audit_ignore_ghsas,
    set_config_dependencies,
    set_minimum_release_age_excludes,
    set_overrides,
    set_patched_dependencies,
    upsert_patched_dependency,
};

use std::{
    fs,
    io,
    path::Path,
};

use derive_more::{
    Display,
    Error,
};
use indexmap::IndexMap;
use miette::Diagnostic;
use pnpm_catalogs_types::Catalogs;

mod edit;
mod flow;
mod model;
mod nested_setting;
mod render;

#[cfg(test)]
mod tests;

use model::Manifest;
use routing::{
    ManifestTarget,
    WorkspaceManifests,
};

/// Base name of pnpm's workspace manifest.
pub const WORKSPACE_MANIFEST_FILENAME: &str = "pnpm-workspace.yaml";

/// Error raised while reading, editing, or writing `pnpm-workspace.yaml`.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum UpdateWorkspaceManifestError {
    #[display("Failed to read {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_READ))]
    Read {
        path: std::path::PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to parse {path:?} as YAML: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_PARSE))]
    Parse {
        path: std::path::PathBuf,
        #[error(source)]
        source: Box<serde_saphyr::Error>,
    },

    #[display("Failed to apply a YAML edit to {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_EDIT))]
    Edit {
        path: std::path::PathBuf,
        #[error(source)]
        source: Box<yamlpatch::Error>,
    },

    #[display("Failed to write {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_WRITE))]
    Write {
        path: std::path::PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to remove {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_REMOVE))]
    Remove {
        path: std::path::PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to lock {path:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_LOCK))]
    Lock {
        path: std::path::PathBuf,
        #[error(source)]
        source: io::Error,
    },

    #[display(
        "Cannot write the override for {key:?} in {path:?}: it already has a non-string value (a parent-scoped object). Resolve it manually."
    )]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_OVERRIDE_CONFLICT))]
    OverrideConflict { path: std::path::PathBuf, key: String },

    #[display(
        "Cannot edit {key:?} in {path:?}: it uses an inline YAML value that cannot be edited in place (a multi-line flow collection, an alias, or a scalar). Reformat it to block style and try again."
    )]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_UNSUPPORTED_INLINE_BLOCK))]
    UnsupportedInlineBlock { path: std::path::PathBuf, key: String },

    #[display("The setting {key} has no effect in {path:?}. Edit {nested} instead.")]
    #[diagnostic(code(ERR_PNPM_SHADOWED_SETTING))]
    ShadowedSetting { path: std::path::PathBuf, key: String, nested: String },

    #[display(
        "Cannot write {value:?} to {path:?}: it contains a control character that would corrupt the YAML."
    )]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_INVALID_CONTROL_CHARACTER))]
    InvalidControlCharacter { path: std::path::PathBuf, value: String },

    #[diagnostic(transparent)]
    VersionPolicy(#[error(source)] pnpm_config::version_policy::VersionPolicyError),

    #[diagnostic(transparent)]
    Include(#[error(source)] pnpm_workspace::IncludeError),

    #[display(r#""include" cannot be changed by this command. Edit pnpm-workspace.yaml directly."#)]
    #[diagnostic(code(ERR_PNPM_INCLUDE_NOT_WRITABLE))]
    IncludeNotWritable,

    #[display(r#"The catalogs are owned by more than one file, so "catalogs" cannot be written as a whole. Edit the files that own the catalogs."#)]
    #[diagnostic(code(ERR_PNPM_CATALOGS_SPLIT_ACROSS_FILES))]
    CatalogsSplitAcrossFiles,

    #[display(r#""{setting}" is delegated to {name}. Change it in that package and update the config dependency."#)]
    #[diagnostic(code(ERR_PNPM_SETTING_OWNED_BY_CONFIG_DEPENDENCY))]
    OwnedByConfigDependency { setting: String, name: String },
}

/// Whether `value` holds a character YAML treats as a line break: a
/// control character (newline, carriage return, ...) or one of the Unicode
/// line/paragraph separators, which are not in the control category.
///
/// The block-style writers splice `value` into a single `key: value` /
/// `- item` line. A control character forces a multi-line scalar and
/// corrupts the document outright; a separator is subtler, the emitter
/// folds the scalar and the parser reads back the folding indentation as
/// part of the value, so the write silently succeeds with a mangled
/// value. The values these writers handle (GHSA ids, version-policy
/// specs, override selectors/specifiers, catalog names) never
/// legitimately contain either.
fn has_control_char(value: &str) -> bool {
    value
        .chars()
        .any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}'))
}

/// The first of `paths` whose value is written as an inline shape none of
/// the writers can edit, named for the error message. A single-line flow
/// collection is editable and never reported here; a multi-line one, an
/// alias, or a scalar standing where a collection belongs is.
fn unsupported_inline_key(text: &str, paths: &[&[&str]]) -> Option<String> {
    edit::first_unsupported_inline_key(text, paths)
}

/// Inputs of [`update_workspace_manifest`].
#[derive(Default, Clone, Copy)]
pub struct UpdateWorkspaceManifestOptions<'a> {
    /// Catalog entries to merge into the `catalog:` / `catalogs:` blocks.
    pub updated_catalogs: Option<&'a Catalogs>,
    /// Run the `catalog.unused: prune` pass after the merge: drop catalog
    /// entries nothing in [`Self::catalog_references`] references.
    pub catalog_prune: bool,
    pub catalog_references: CatalogReferenceSources<'a>,
    /// Supply each prune pass with the versions covering all its projects.
    /// Omit a pass when its lockfiles are incomplete.
    pub prune_minimum_release_age_excludes: Option<&'a ResolvedPackageVersions>,
    /// Resolved packages before adding workspace names retained for other policies.
    pub prune_trust_policy_excludes: Option<&'a ResolvedPackageVersions>,
    /// The `permissions.unused: prune` pass: drop the `permissions` and
    /// `allowBuilds` entries whose package the lockfile no longer
    /// records, decided entries and undecided placeholders alike.
    pub prune_unused_permissions: Option<&'a ResolvedPackageVersions>,
    /// Entries to merge into the project-local `minimumReleaseAgeExclude`
    /// list after its cleanup pass.
    pub added_minimum_release_age_excludes: &'a [String],
}

/// A policy list changed by workspace manifest pruning.
pub struct PrunedList {
    pub before: Vec<String>,
    pub after: Option<Vec<String>>,
}

/// The decided `allowBuilds` entries around a prune, name → decision.
/// Undecided placeholders are not part of it: the recorded install state
/// holds decisions only, so a placeholder-only prune changes nothing it
/// compares.
pub struct PrunedAllowBuilds {
    pub before: std::collections::BTreeMap<String, bool>,
    /// The surviving decisions; `None` when none do.
    pub after: Option<std::collections::BTreeMap<String, bool>>,
}

/// The decided capabilities of the `permissions` entries a prune removed,
/// so the recorded install state can drop them: the `build` decisions
/// feed the recorded `allowBuilds`, the `skills` ones the recorded
/// `allowSkills`.
pub struct PrunedPermissions {
    pub build: std::collections::BTreeMap<String, bool>,
    pub skills: std::collections::BTreeMap<String, pnpm_config::SkillsPermission>,
}

impl PrunedPermissions {
    pub(crate) fn of(
        rules: &IndexMap<String, pnpm_config::PackagePermissions>,
        prunable: &std::collections::HashSet<String>,
    ) -> Self {
        let mut build = std::collections::BTreeMap::new();
        let mut skills = std::collections::BTreeMap::new();
        for (key, entry) in rules {
            if !prunable.contains(key) {
                continue;
            }
            if let Some(allowed) = entry.build.as_ref().and_then(pnpm_config::AllowBuild::decided) {
                build.insert(key.clone(), allowed);
            }
            if let Some(decision) = &entry.skills {
                skills.insert(key.clone(), decision.clone());
            }
        }
        Self { build, skills }
    }
}

/// The policy changes committed to the workspace manifest and its includes.
#[derive(Default)]
pub struct PrunedExclusions {
    pub added_to_age_policy: bool,
    pub allow_builds: Option<PrunedAllowBuilds>,
    pub minimum_release_age: Option<PrunedList>,
    pub permissions: Option<PrunedPermissions>,
    pub trust_policy: Option<PrunedList>,
}

/// Apply the requested merges and cleanup passes to `dir`'s
/// `pnpm-workspace.yaml` and the files it includes, writing each file back
/// only when something actually changed (and removing the root manifest when
/// the edits empty it).
pub fn update_workspace_manifest(
    dir: &Path,
    opts: &UpdateWorkspaceManifestOptions<'_>,
) -> Result<(), UpdateWorkspaceManifestError> {
    update_workspace_manifest_with_pruned_exclusions(dir, opts).map(drop)
}

/// [`update_workspace_manifest`] with the exclusion lists the write pruned.
pub fn update_workspace_manifest_with_pruned_exclusions(
    dir: &Path,
    opts: &UpdateWorkspaceManifestOptions<'_>,
) -> Result<PrunedExclusions, UpdateWorkspaceManifestError> {
    let _lock = lock_workspace_manifest(dir)?;
    let manifests = WorkspaceManifests::read(dir)?;
    let mut pruned = PrunedExclusions::default();
    if manifests.has_includes() {
        routing::update_included_manifests(&manifests, opts, &mut pruned)?;
    } else {
        let target = manifests.root_target();
        if let Some(manifest) = edit_manifest_file(&target, opts, None, &mut pruned)? {
            write_or_remove_manifest(&target, manifest)?;
        }
    }
    Ok(pruned)
}

/// Take the exclusive lock for the workspace manifest of `dir` until the
/// returned handle drops. The lock is keyed by the root manifest path, so
/// concurrent updates of one workspace take turns and the read-modify-write
/// does not lose an entry another writer added.
fn lock_workspace_manifest(dir: &Path) -> Result<std::fs::File, UpdateWorkspaceManifestError> {
    let manifest_path = dir.join(WORKSPACE_MANIFEST_FILENAME);
    let resolved = pnpm_fs::realpath_missing(&pnpm_fs::lexical_normalize(&manifest_path))
        .map_err(|source| UpdateWorkspaceManifestError::Lock {
            path: manifest_path.clone(),
            source,
        })?;
    let lock_path =
        pnpm_fs::secure_user_lock_file_path("pnpm-workspace-manifests", &resolved, "lock")
            .map_err(|source| UpdateWorkspaceManifestError::Lock {
                path: manifest_path.clone(),
                source,
            })?;
    let lock = pnpm_fs::open_secure_lock_file(&lock_path)
        .map_err(|source| UpdateWorkspaceManifestError::Lock {
            path: manifest_path.clone(),
            source,
        })?;
    pnpm_fs::lock_file(&lock, pnpm_fs::LockMode::Exclusive)
        .map_err(|source| UpdateWorkspaceManifestError::Lock { path: manifest_path, source })?;
    Ok(lock)
}

/// The edits of [`update_workspace_manifest`] applied to one file, or `None`
/// when they change nothing. `merged` is the whole workspace's settings when
/// they span several files, for the passes that read settings the file may
/// not hold.
fn edit_manifest_file(
    target: &ManifestTarget,
    opts: &UpdateWorkspaceManifestOptions<'_>,
    merged: Option<&Manifest>,
    pruned: &mut PrunedExclusions,
) -> Result<Option<Manifest>, UpdateWorkspaceManifestError> {
    let path = &target.path;
    let mut manifest = read_manifest_at(path)?;

    if let Some(key) = unsupported_edit_target(&manifest, opts) {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock {
            path: path.clone(),
            key,
        });
    }

    let mut changed = add_updated_catalogs(&mut manifest, opts, path)?;
    if opts.catalog_prune && !opts.catalog_references.all_projects.is_empty() {
        let references = opts.catalog_references.collect(merged.unwrap_or(&manifest));
        changed |= edit::remove_unused_catalogs(&mut manifest, &references);
    }
    changed |= prune_version_policies(&mut manifest, opts, pruned)
        .map_err(|source| UpdateWorkspaceManifestError::Edit { path: path.clone(), source })?;
    if !opts.added_minimum_release_age_excludes.is_empty() {
        pruned.added_to_age_policy = manifest.exceptions.nested_age;
        changed |= add_minimum_release_age_excludes(&mut manifest, opts, path)?;
    }
    Ok(changed.then_some(manifest))
}

/// The text of `path`, or `None` when there is no file.
fn read_if_present(path: &Path) -> Result<Option<String>, UpdateWorkspaceManifestError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(UpdateWorkspaceManifestError::Read { path: path.to_path_buf(), source }),
    }
}

/// `path` parsed, or an empty document when there is no file.
fn read_manifest_at(path: &Path) -> Result<Manifest, UpdateWorkspaceManifestError> {
    let original = read_if_present(path)?;
    Manifest::parse(original.as_deref())
        .map_err(|source| UpdateWorkspaceManifestError::Parse { path: path.to_path_buf(), source })
}

/// The first key an edit would have to rewrite that is written in a flow
/// (inline) style this writer cannot edit in place.
fn unsupported_edit_target(
    manifest: &Manifest,
    opts: &UpdateWorkspaceManifestOptions<'_>,
) -> Option<String> {
    if let Some(updated_catalogs) = opts.updated_catalogs.filter(|catalogs| {
        catalogs
            .values()
            .any(|entries| !entries.is_empty())
    }) {
        let named: Vec<Vec<&str>> = updated_catalogs
            .keys()
            .map(|name| vec!["catalogs", name.as_str()])
            .collect();
        let mut paths: Vec<&[&str]> =
            vec![&["catalog"], manifest.document.sections.catalog(), &["catalogs"]];
        paths.extend(named.iter().map(Vec::as_slice));
        if let Some(key) = unsupported_inline_key(manifest.document.text(), &paths) {
            return Some(key);
        }
    }
    version_policies::unsupported_age_prune(manifest, opts)
}

fn add_updated_catalogs(
    manifest: &mut Manifest,
    opts: &UpdateWorkspaceManifestOptions<'_>,
    path: &Path,
) -> Result<bool, UpdateWorkspaceManifestError> {
    let Some(updated_catalogs) = opts.updated_catalogs else {
        return Ok(false);
    };
    if let Some(bad) = first_control_char_value(updated_catalogs) {
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path: path.to_path_buf(),
            value: bad.to_string(),
        });
    }
    edit::add_catalogs(manifest, updated_catalogs)
        .map_err(|source| UpdateWorkspaceManifestError::Edit { path: path.to_path_buf(), source })
}

/// Drop the version-policy entries whose package the workspace no longer
/// resolves.
fn prune_version_policies(
    manifest: &mut Manifest,
    opts: &UpdateWorkspaceManifestOptions<'_>,
    pruned: &mut PrunedExclusions,
) -> Result<bool, Box<yamlpatch::Error>> {
    let mut changed = false;
    if let Some(resolved) = opts.prune_minimum_release_age_excludes
        && let Some(change) = edit::prune_minimum_release_age_excludes(manifest, resolved)
    {
        pruned.minimum_release_age = Some(change);
        changed = true;
    }
    if let Some(resolved) = opts.prune_trust_policy_excludes
        && let Some(change) = edit::prune_trust_policy_excludes(manifest, resolved)?
    {
        pruned.trust_policy = Some(change);
        changed = true;
    }
    if let Some(resolved) = opts.prune_unused_permissions {
        changed |= prune_unused_permissions(manifest, resolved, pruned);
    }
    Ok(changed)
}

/// The `permissions.unused: prune` pass over both permission blocks.
fn prune_unused_permissions(
    manifest: &mut Manifest,
    resolved: &ResolvedPackageVersions,
    pruned: &mut PrunedExclusions,
) -> bool {
    let mut changed = false;
    if let Some(change) =
        prune_keeping_yaml_valid(manifest, |manifest| edit::prune_allow_builds(manifest, resolved))
    {
        pruned.allow_builds = Some(change);
        changed = true;
    }
    if let Some(change) =
        prune_keeping_yaml_valid(manifest, |manifest| edit::prune_permissions(manifest, resolved))
    {
        pruned.permissions = Some(change);
        changed = true;
        // The recorded install state merges both blocks' decisions, so a
        // permissions prune must report the `allowBuilds` block even when
        // it survives untouched: the patch keeps the block's own decision
        // for a package its pruned permission shadowed.
        if pruned.allow_builds.is_none() {
            pruned.allow_builds = Some(edit::current_allow_builds(manifest));
        }
    }
    changed
}

/// Runs a permission prune `edit` on `manifest`, undoing it when the
/// edited text no longer parses. Removing an entry can remove a collection
/// anchor that a surviving entry's alias still uses.
fn prune_keeping_yaml_valid<Change>(
    manifest: &mut Manifest,
    edit: impl FnOnce(&mut Manifest) -> Option<Change>,
) -> Option<Change> {
    let text = manifest.document.text().to_string();
    let keys = manifest.document.keys.clone();
    let allow_builds = manifest.allow_builds.clone();
    let permissions_rules = manifest.permissions_rules.clone();
    let change = edit(manifest)?;
    if serde_saphyr::from_str::<serde::de::IgnoredAny>(manifest.document.text()).is_ok() {
        return Some(change);
    }
    manifest.document.set_text(text);
    manifest.document.keys = keys;
    manifest.allow_builds = allow_builds;
    manifest.permissions_rules = permissions_rules;
    None
}

fn add_minimum_release_age_excludes(
    manifest: &mut Manifest,
    opts: &UpdateWorkspaceManifestOptions<'_>,
    path: &Path,
) -> Result<bool, UpdateWorkspaceManifestError> {
    let merged = pnpm_config::version_policy::merge_package_version_specs(
        manifest.exceptions.release_age
            .iter()
            .flatten()
            .chain(opts.added_minimum_release_age_excludes),
    )
    .map_err(UpdateWorkspaceManifestError::VersionPolicy)?;
    version_policies::replace_age_excludes(manifest, &merged, path)
}

/// The first catalog name, dependency name, or specifier in `catalogs` that
/// holds a control character, if any. `saveCatalogName` reaches this writer
/// from `pnpm-workspace.yaml`, `PNPM_CONFIG_SAVE_CATALOG_NAME`, and
/// `--save-catalog-name`, none of which constrain the value.
fn first_control_char_value(catalogs: &Catalogs) -> Option<&str> {
    catalogs
        .iter()
        .flat_map(|(catalog_name, entries)| {
            std::iter::once(catalog_name).chain(entries.keys()).chain(entries.values())
        })
        .find(|value| has_control_char(value))
        .map(String::as_str)
}

fn remove_manifest(path: &Path) -> Result<(), UpdateWorkspaceManifestError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => {
            Err(UpdateWorkspaceManifestError::Remove { path: path.to_path_buf(), source })
        }
    }
}

/// Write `manifest` back to `target`. A root manifest the edits emptied is
/// removed; an included file is kept, since the root manifest still names it.
fn write_or_remove_manifest(
    target: &ManifestTarget,
    manifest: Manifest,
) -> Result<(), UpdateWorkspaceManifestError> {
    write_or_remove_manifest_with(target, manifest, pnpm_fs::write_atomic)
}

/// [`write_or_remove_manifest`], writing the file with `write`.
fn write_or_remove_manifest_with(
    target: &ManifestTarget,
    manifest: Manifest,
    write: fn(&Path, &[u8]) -> io::Result<()>,
) -> Result<(), UpdateWorkspaceManifestError> {
    let path = &target.path;
    if manifest.document.keys.is_empty() && !target.included {
        return remove_manifest(path);
    }
    let text = manifest.document
        .into_text()
        .map_err(|source| UpdateWorkspaceManifestError::Edit { path: path.clone(), source })?;
    write(path, text.as_bytes())
        .map_err(|source| UpdateWorkspaceManifestError::Write { path: path.clone(), source })
}

/// Write `contents` to `path` atomically: a sibling temp file in the same
/// directory is written, flushed to disk, and renamed over `path`. The
/// rename replaces the destination's directory entry, so a
/// `pnpm-workspace.yaml` that is a symlink is overwritten rather than
/// followed, and a crash mid-write cannot leave a torn manifest.
fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    pnpm_fs::write_atomic(path, contents.as_bytes())
}

mod build_settings;
mod catalog_references;
mod field_updates;
mod routing;

mod version_policies;
