use super::{
    Manifest,
    ManifestBatch,
    render,
    render_bool,
};
use crate::build_settings::PermissionValue;
use pnpm_config::SkillsPermission;

/// Upsert `permissions.<pkg>.<capability>: <value>` in `batch`.
pub(crate) fn set_permission_in_batch(
    batch: &mut ManifestBatch,
    manifest: &Manifest,
    pkg: &str,
    capability: &str,
    value: &PermissionValue,
) -> bool {
    let mut path = manifest.document.sections.permissions().to_vec();
    path.push(pkg);
    batch.set_nested_entry(
        &path,
        capability,
        &render_permission_value(value),
        &permission_json(value),
    )
}

/// Add `permissions.<pkg>.<capability>: <rendered_placeholder>` in `batch` when absent.
pub(crate) fn scaffold_permission_in_batch(
    batch: &mut ManifestBatch,
    manifest: &Manifest,
    pkg: &str,
    capability: &str,
    placeholder_json: &serde_json::Value,
    rendered_placeholder: &str,
) -> bool {
    let mut path = manifest.document.sections.permissions().to_vec();
    path.push(pkg);
    batch.set_nested_entry_if_absent(&path, capability, rendered_placeholder, placeholder_json)
}

/// Filter `names` to those not already present in `allowBuilds` or `permissions.<name>.build`.
pub(crate) fn unrecorded_scaffold_names<'a>(
    manifest: &Manifest,
    names: Vec<&'a str>,
) -> Vec<&'a str> {
    if names.is_empty() {
        return names;
    }
    let doc: Option<serde_json::Value> = serde_saphyr::from_str(manifest.document.text()).ok();
    let perms_path = manifest.document.sections.permissions();
    names
        .into_iter()
        .filter(|&name| {
            if manifest.allow_builds
                .as_ref()
                .is_some_and(|builds| builds.contains_key(name))
            {
                return false;
            }
            let has_build = doc
                .as_ref()
                .is_some_and(|root| {
                    perms_path
                        .iter()
                        .chain([&name, &"build"])
                        .try_fold(root, |value, seg| value.get(seg))
                        .is_some()
                });
            !has_build
        })
        .collect()
}

/// Upsert `globalPackagesConfig.permissions.<pkg>.<capability>: <value>` in `batch`.
pub(crate) fn set_global_packages_permission_in_batch(
    batch: &mut ManifestBatch,
    manifest: &Manifest,
    pkg: &str,
    capability: &str,
    value: &PermissionValue,
) -> bool {
    let mut path = manifest.document.sections.global_permissions().to_vec();
    path.push(pkg);
    batch.set_nested_entry(
        &path,
        capability,
        &render_permission_value(value),
        &permission_json(value),
    )
}

/// Remove `pkg`'s entry from `allowBuilds:` in `batch`, dropping the block when empty.
pub(crate) fn remove_allow_build_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    pkg: &str,
) -> bool {
    const ALLOW_BUILDS: &str = "allowBuilds";
    let Some(allow_builds) = manifest.allow_builds.as_mut() else { return false };
    if allow_builds.shift_remove(pkg).is_none() {
        return false;
    }
    if allow_builds.is_empty() {
        manifest.allow_builds = None;
        manifest.document.keys.retain(|key| key != ALLOW_BUILDS);
        batch.remove_whole_top_block(ALLOW_BUILDS);
        return true;
    }
    batch.remove_from_top_block(ALLOW_BUILDS, pkg)
}

/// The entry's value text: booleans plain, a chosen skills list inline in
/// flow style (`skills: [guide, migrate]`), one line per entry, so every
/// splice above stays line-based.
fn render_permission_value(value: &PermissionValue) -> String {
    match value {
        PermissionValue::Build(allowed) => render_bool(*allowed).to_string(),
        PermissionValue::Skills(SkillsPermission::All(allowed)) => {
            render_bool(*allowed).to_string()
        }
        PermissionValue::Skills(SkillsPermission::Chosen(chosen)) => {
            format!(
                "[{}]",
                chosen
                    .iter()
                    .map(|skill| render_flow_item(skill))
                    .collect::<Vec<String>>()
                    .join(", "),
            )
        }
    }
}

/// `item` rendered for a flow sequence. A plain scalar there ends at a flow
/// indicator, and a skill name is a directory name a package chose, so one
/// holding an indicator is double-quoted.
fn render_flow_item(item: &str) -> String {
    if item.contains([',', '[', ']', '{', '}']) {
        serde_json::to_string(item).expect("serializing a string to JSON never fails")
    } else {
        render::render_value(item)
    }
}

/// The value as JSON, compared against what the document records for the
/// no-op decision.
fn permission_json(value: &PermissionValue) -> serde_json::Value {
    serde_json::to_value(value).expect("a permission value serializes to JSON")
}
