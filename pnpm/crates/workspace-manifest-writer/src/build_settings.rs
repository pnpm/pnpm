use super::{
    UpdateWorkspaceManifestError,
    edit,
    has_control_char,
    manifest_lock::lock_workspace_manifest,
    model::Manifest,
    read_manifest_at,
    render,
    routing::{
        ManifestTarget,
        read_owning_manifest,
    },
    unsupported_inline_key,
    write_or_remove_manifest,
    write_or_remove_manifest_with,
};
use pnpm_config::{
    AllowBuild,
    PackagePermissions,
    SkillsPermission,
};
use std::path::Path;

/// The value of one `permissions` entry: the capability the decision is
/// about is the variant, so no caller can pair a `skills` decision with a
/// `build` capability. Serialized untagged, matching the YAML shapes
/// `permissions` writes.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(untagged)]
pub enum PermissionValue {
    /// All-or-nothing: the package may (`true`) or may not (`false`) run
    /// build scripts.
    Build(bool),
    /// Whether pnpm links the agent skills the package ships: all, none
    /// (a denial, never offered again), or exactly the chosen ones.
    Skills(SkillsPermission),
}

/// Upsert `name → bool` entries into `dir`'s `pnpm-workspace.yaml`
/// `allowBuilds:` block (creating the file/block if absent), preserving the
/// rest of the document's formatting, and write the file back only when
/// something actually changed. Records which dependencies may (`true`) or
/// may not (`false`) run build scripts.
///
/// When the file has a `permissions` block, each decision lands there as
/// [`set_permissions`] places a [`PermissionValue::Build`]: a
/// `permissions.<name>.build` entry outranks `allowBuilds.<name>`, so an
/// `allowBuilds` write would not take effect.
///
/// `entries` is iterated in its own order; pass an ordered map for a
/// deterministic result.
pub fn set_allow_builds<'a, Entries>(
    dir: &Path,
    entries: Entries,
) -> Result<(), UpdateWorkspaceManifestError>
where
    Entries: IntoIterator<Item = (&'a str, bool)>,
{
    update_allow_builds(dir, entries, &[])
}

/// Record `globalPackagesConfig.permissions` decisions in the global
/// `config.yaml` at `path`, creating the file, its directory, and the
/// section if absent. Preserves the rest of the document's formatting, and
/// writes the file back only when something changed.
pub fn set_global_packages_permissions(
    path: &Path,
    permissions: &std::collections::BTreeMap<String, PackagePermissions>,
) -> Result<(), UpdateWorkspaceManifestError> {
    let target = ManifestTarget::root_manifest(path);
    let mut manifest = read_manifest_at(path)?;
    reject_unsupported_permission_blocks(path, &manifest, permissions)?;
    validate_global_permission_entries_impl(path, permissions)?;
    if !record_permission_decisions(&mut manifest, permissions) {
        return Ok(());
    }
    write_global_config(&target, path, manifest)
}

fn reject_unsupported_permission_blocks(
    path: &Path,
    manifest: &Manifest,
    permissions: &std::collections::BTreeMap<String, PackagePermissions>,
) -> Result<(), UpdateWorkspaceManifestError> {
    let blocks =
        permission_block_paths(manifest.document.sections.global_permissions(), permissions);
    let paths = blocks
        .iter()
        .map(Vec::as_slice)
        .collect::<Vec<_>>();
    if let Some(key) = unsupported_inline_key(manifest.document.text(), &paths) {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock {
            path: path.to_path_buf(),
            key,
        });
    }
    Ok(())
}

fn permission_block_paths<'a>(
    path: &'static [&'static str],
    permissions: &'a std::collections::BTreeMap<String, PackagePermissions>,
) -> Vec<Vec<&'a str>> {
    let mut blocks =
        vec![vec!["globalPackagesConfig"], vec!["globalPackagesConfig", "permissions"]];
    blocks.push(path.to_vec());
    for name in permissions.keys() {
        blocks.push([path, &[name.as_str()]].concat());
    }
    blocks
}

fn validate_global_permission_entries_impl(
    path: &Path,
    permissions: &std::collections::BTreeMap<String, PackagePermissions>,
) -> Result<(), UpdateWorkspaceManifestError> {
    for (name, entry) in permissions {
        validate_global_permission_entry(path, name, entry)?;
    }
    Ok(())
}

fn record_permission_decisions(
    manifest: &mut Manifest,
    permissions: &std::collections::BTreeMap<String, PackagePermissions>,
) -> bool {
    if permissions.is_empty() {
        return false;
    }
    let mut batch = edit::ManifestBatch::new(manifest);
    let mut changed = false;
    for (name, entry) in permissions {
        if let Some(allowed) = entry.build.as_ref().and_then(AllowBuild::decided) {
            changed |= edit::set_global_packages_permission_in_batch(
                &mut batch,
                manifest,
                name,
                "build",
                &PermissionValue::Build(allowed),
            );
        }
        if let Some(skills) = entry.skills.as_ref() {
            changed |= edit::set_global_packages_permission_in_batch(
                &mut batch,
                manifest,
                name,
                "skills",
                &PermissionValue::Skills(skills.clone()),
            );
        }
    }
    let _ = batch.finish(manifest, &[]);
    changed
}

/// Write the global `config.yaml`, creating its directory. A file this
/// writes in place of a missing one or of a symlink is readable only by its
/// owner: the document may hold credentials outside the edited section.
fn write_global_config(
    target: &ManifestTarget,
    path: &Path,
    manifest: Manifest,
) -> Result<(), UpdateWorkspaceManifestError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|source| UpdateWorkspaceManifestError::Write {
                path: path.to_path_buf(),
                source,
            })?;
    }
    write_or_remove_manifest_with(target, manifest, pnpm_fs::write_atomic_private_if_new)
}

fn validate_global_permission_entry(
    path: &Path,
    name: &str,
    entry: &PackagePermissions,
) -> Result<(), UpdateWorkspaceManifestError> {
    if has_control_char(name) {
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path: path.to_path_buf(),
            value: name.to_string(),
        });
    }
    if let Some(SkillsPermission::Chosen(chosen)) = entry.skills.as_ref()
        && let Some(skill) = chosen.iter().find(|skill| has_control_char(skill))
    {
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path: path.to_path_buf(),
            value: skill.clone(),
        });
    }
    Ok(())
}

/// Record `globalPackagesConfig.skills.dirs` in the global `config.yaml`.
pub fn set_global_packages_skills_dirs(
    path: &Path,
    dirs: &[String],
) -> Result<(), UpdateWorkspaceManifestError> {
    write_skills_dirs(
        path,
        dirs,
        &[
            &["globalPackagesConfig"],
            &["globalPackagesConfig", "skills"],
            &["globalPackagesConfig", "skills", "dirs"],
        ],
        edit::set_global_packages_skills_dirs,
    )
}

/// Record the top-level `skills.dirs` in the global `config.yaml` at `path`,
/// creating the file and blocks if absent and preserving the rest of the
/// document's formatting.
///
/// An empty `dirs` removes the entry (and the `skills` block when it held
/// nothing else), so the detected directories decide again: pnpm only writes
/// a decision it has read. A user can still write an empty list by hand to
/// turn agent skills off.
pub fn set_global_skills_dirs(
    path: &Path,
    dirs: &[String],
) -> Result<(), UpdateWorkspaceManifestError> {
    write_skills_dirs(path, dirs, &[&["skills"], &["skills", "dirs"]], edit::set_skills_dirs)
}

fn write_skills_dirs(
    path: &Path,
    dirs: &[String],
    blocks: &[&[&str]],
    apply: fn(&mut Manifest, &[String]) -> bool,
) -> Result<(), UpdateWorkspaceManifestError> {
    let target = ManifestTarget::root_manifest(path);
    let mut manifest = read_manifest_at(path)?;
    if let Some(key) = unsupported_inline_key(manifest.document.text(), blocks) {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock {
            path: path.to_path_buf(),
            key,
        });
    }
    // The splices write every item on its own line, so a control character
    // in a directory would corrupt the document.
    if let Some(dir) = dirs.iter().find(|dir| has_control_char(dir)) {
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path: path.to_path_buf(),
            value: dir.clone(),
        });
    }
    if !apply(&mut manifest, dirs) {
        return Ok(());
    }
    write_global_config(&target, path, manifest)
}

/// Top-level `pnpm-workspace.yaml` settings that `allowBuilds:` replaced in
/// pnpm v11.
pub const LEGACY_BUILD_SETTINGS: &[&str] = &[
    "onlyBuiltDependencies",
    "onlyBuiltDependenciesFile",
    "neverBuiltDependencies",
    "ignoredBuiltDependencies",
];

/// Same as [`set_allow_builds`], but also deletes the
/// [`LEGACY_BUILD_SETTINGS`] in the same write. Used by `pnpm
/// approve-builds` so a workspace migrated from pnpm v10 is not left with
/// dead build settings next to the `allowBuilds:` it writes.
pub fn set_allow_builds_clearing_legacy<'a, Entries>(
    dir: &Path,
    entries: Entries,
) -> Result<(), UpdateWorkspaceManifestError>
where
    Entries: IntoIterator<Item = (&'a str, bool)>,
{
    update_allow_builds(dir, entries, LEGACY_BUILD_SETTINGS)
}

fn update_allow_builds<'a, Entries>(
    dir: &Path,
    entries: Entries,
    removed_fields: &[&str],
) -> Result<(), UpdateWorkspaceManifestError>
where
    Entries: IntoIterator<Item = (&'a str, bool)>,
{
    let _lock = lock_workspace_manifest(dir)?;
    let (target, mut manifest) = read_owning_manifest(dir, "allowBuilds")?;
    let path = target.path.clone();

    let entries: Vec<(&str, bool)> = entries.into_iter().collect();
    let blocks = permission_blocks(
        manifest.document.sections.permissions(),
        entries.iter().map(|(name, _)| *name),
    );
    let blocks: Vec<&[&str]> = blocks
        .iter()
        .map(Vec::as_slice)
        .collect();
    validate_allow_build_entries(&manifest, &path, &entries, &blocks)?;

    let mut changed = record_permissions(
        &mut manifest,
        entries
            .into_iter()
            .map(|(name, allowed)| (name, PermissionValue::Build(allowed)))
            .collect(),
    );
    for key in removed_fields {
        changed |= edit::remove_top_level_field(&mut manifest, key);
    }
    if !changed {
        return Ok(());
    }

    write_or_remove_manifest(&target, manifest)
}

/// Refuse an `allowBuilds` write the line-based splices cannot make safely:
/// one into an inline block at `blocks`, or one whose name holds a control
/// character. The block-style splice writes `name: true` on one line, so a
/// control character in `name` (e.g. a newline from a crafted
/// `--allow-build`) would corrupt the document.
fn validate_allow_build_entries(
    manifest: &Manifest,
    path: &Path,
    entries: &[(&str, bool)],
    blocks: &[&[&str]],
) -> Result<(), UpdateWorkspaceManifestError> {
    if !entries.is_empty()
        && let Some(key) = unsupported_inline_key(manifest.document.text(), blocks)
    {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock {
            path: path.to_path_buf(),
            key,
        });
    }
    if let Some((name, _)) = entries.iter().find(|(name, _)| has_control_char(name)) {
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path: path.to_path_buf(),
            value: (*name).to_string(),
        });
    }
    Ok(())
}

/// Record `permissions` decisions in `dir`'s `pnpm-workspace.yaml`,
/// deleting the [`LEGACY_BUILD_SETTINGS`] in the same write.
///
/// A [`PermissionValue::Build`] decision lands in `permissions` only when
/// the file already has a `permissions` block, and the package's
/// `allowBuilds` entry is then removed. Otherwise it lands in
/// `allowBuilds`, which pnpm versions without `permissions` read too. A
/// `PermissionValue::Skills` decision always lands in `permissions`; this
/// pnpm is the only reader of that capability.
pub fn set_permissions<'a, Entries>(
    dir: &Path,
    entries: Entries,
) -> Result<(), UpdateWorkspaceManifestError>
where
    Entries: IntoIterator<Item = (&'a str, PermissionValue)>,
{
    let _lock = lock_workspace_manifest(dir)?;
    let (target, mut manifest) = read_owning_manifest(dir, "allowBuilds")?;
    let path = target.path.clone();
    let entries: Vec<(&str, PermissionValue)> = entries.into_iter().collect();
    validate_permission_entries(&manifest, &path, &entries)?;

    let mut changed = record_permissions(&mut manifest, entries);
    for key in LEGACY_BUILD_SETTINGS {
        changed |= edit::remove_top_level_field(&mut manifest, key);
    }
    if !changed {
        return Ok(());
    }
    write_or_remove_manifest(&target, manifest)
}

/// The blocks a build or permission decision for `names` may be spliced
/// into: `allowBuilds`, `permissions`, and each named package's
/// `permissions` entry.
fn permission_blocks<'a>(
    path: &[&'static str],
    names: impl Iterator<Item = &'a str>,
) -> Vec<Vec<&'a str>> {
    let mut blocks = vec![vec!["allowBuilds"], vec!["permissions"]];
    blocks.push(path.to_vec());
    blocks.extend(names.map(|name| [path, &[name]].concat()));
    blocks
}

/// Refuse a write the line-based splices cannot make safely.
fn validate_permission_entries(
    manifest: &Manifest,
    path: &Path,
    entries: &[(&str, PermissionValue)],
) -> Result<(), UpdateWorkspaceManifestError> {
    let blocks = permission_blocks(
        manifest.document.sections.permissions(),
        entries.iter().map(|(name, _)| *name),
    );
    let blocks: Vec<&[&str]> = blocks
        .iter()
        .map(Vec::as_slice)
        .collect();
    if !entries.is_empty()
        && let Some(key) = unsupported_inline_key(manifest.document.text(), &blocks)
    {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock {
            path: path.to_path_buf(),
            key,
        });
    }
    // The block- and flow-style splices write every value on one line, so a
    // control character in a package key or a chosen skill name would
    // corrupt the document, refuse instead.
    for (name, value) in entries {
        if has_control_char(name) {
            return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
                path: path.to_path_buf(),
                value: (*name).to_string(),
            });
        }
        if let PermissionValue::Skills(SkillsPermission::Chosen(chosen)) = value
            && let Some(skill) = chosen.iter().find(|skill| has_control_char(skill))
        {
            return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
                path: path.to_path_buf(),
                value: skill.clone(),
            });
        }
    }
    Ok(())
}

/// Upsert `entries`, sending build decisions to `allowBuilds` unless the
/// document already has `permissions`. Returns whether anything changed.
fn record_permissions(manifest: &mut Manifest, entries: Vec<(&str, PermissionValue)>) -> bool {
    if entries.is_empty() {
        return false;
    }
    let builds_in_permissions = manifest.document.keys
        .iter()
        .any(|key| key == "permissions");
    let mut batch = edit::ManifestBatch::new(manifest);
    let mut changed = false;
    for (name, value) in entries {
        match &value {
            PermissionValue::Build(allowed) if !builds_in_permissions => {
                changed |= edit::add_allow_build_in_batch(&mut batch, manifest, name, *allowed);
            }
            PermissionValue::Build(_) => {
                changed |=
                    edit::set_permission_in_batch(&mut batch, manifest, name, "build", &value);
                changed |= edit::remove_allow_build_in_batch(&mut batch, manifest, name);
            }
            PermissionValue::Skills(_) => {
                changed |=
                    edit::set_permission_in_batch(&mut batch, manifest, name, "skills", &value);
            }
        }
    }
    let _ = batch.finish(manifest, &[]);
    changed
}

/// The value an install writes for a package whose build it ignored. Not a
/// decision (pnpm's build policy only acts on `true` / `false`) so it is
/// purely a prompt to edit, next to the packages the user already decided.
pub const UNDECIDED_ALLOW_BUILD: &str = "set this to true or false";

/// Add an [`UNDECIDED_ALLOW_BUILD`] entry to `dir`'s `pnpm-workspace.yaml`
/// `allowBuilds:` block (creating the file/block if absent) for every name
/// in `names` that has no entry there yet, preserving the rest of the
/// document's formatting. Names that already have one (decided or not)
/// are left alone, so this never overwrites a user's answer.
///
/// `names` is iterated in its own order; pass an ordered collection for a
/// deterministic result.
pub fn scaffold_allow_builds<'a, Names>(
    dir: &Path,
    names: Names,
) -> Result<(), UpdateWorkspaceManifestError>
where
    Names: IntoIterator<Item = &'a str>,
{
    let _lock = lock_workspace_manifest(dir)?;
    let (target, mut manifest) = read_owning_manifest(dir, "allowBuilds")?;
    let path = target.path.clone();

    let names: Vec<&str> = names.into_iter().collect();
    if names.is_empty() {
        return Ok(());
    }
    if let Some(key) = unsupported_inline_key(manifest.document.text(), &[&["allowBuilds"]]) {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock { path, key });
    }
    if let Some(name) = names.iter().find(|name| has_control_char(name)) {
        // Same guard as `set_allow_builds`: the block-style splice writes
        // the entry on one line, so a control character in `name` would
        // corrupt the document.
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path,
            value: (*name).to_string(),
        });
    }

    let rendered_placeholder = render::render_value(UNDECIDED_ALLOW_BUILD);
    let mut batch = edit::ManifestBatch::new(&mut manifest);
    let mut changed = false;
    for name in names {
        changed |= edit::add_undecided_allow_build_in_batch(
            &mut batch,
            &mut manifest,
            name,
            UNDECIDED_ALLOW_BUILD,
            &rendered_placeholder,
        );
    }
    let _ = batch.finish(&mut manifest, &[]);
    if !changed {
        return Ok(());
    }

    write_or_remove_manifest(&target, manifest)
}
