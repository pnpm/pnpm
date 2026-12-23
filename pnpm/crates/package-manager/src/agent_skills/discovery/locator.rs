use crate::importer_root_dir;
use pnpm_config::NodeLinker;
use pnpm_deps_restorer::{
    ImporterModulesDirs,
    is_local_directory_version,
    link_target_dir,
    normalize_build_dep_path,
    parse_dep_path_name_version,
    validate_importer_id,
};
use pnpm_lockfile::PackageKey;
use serde_json::Value;
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    fs,
    ops::Bound,
    path::{
        Path,
        PathBuf,
    },
};

use super::super::SyncAgentSkills;

/// Resolves direct dependency directories across workspace importers.
pub(super) struct Locator {
    modules_dirs: ImporterModulesDirs,
    canonical_locations: HashMap<String, Option<PathBuf>>,
}

impl Locator {
    pub(super) fn new(input: &SyncAgentSkills<'_>) -> Self {
        let modules_dirs = if input.config.modules_dir.starts_with(input.workspace_root)
            || input.config.explicit_settings.contains_key("modulesDir")
        {
            ImporterModulesDirs::from_config(input.config, input.workspace_root)
        } else {
            let name = input.config.modules_dir_name();
            ImporterModulesDirs::new(input.workspace_root, Path::new(name), name.to_os_string())
        };
        Self { modules_dirs, canonical_locations: HashMap::new() }
    }

    /// Whether `importer_id` is a safe lockfile importer key with an installed
    /// modules directory (when the isolated linker requires one).
    pub(super) fn importer_ready(&self, input: &SyncAgentSkills<'_>, importer_id: &str) -> bool {
        if validate_importer_id(importer_id).is_err() {
            return false;
        }
        if input.config.node_linker == NodeLinker::Hoisted {
            return true;
        }
        self.modules_dirs.of_importer_id(importer_id).is_dir()
    }

    /// The installed directory of a non-`link:` direct dependency `alias`
    /// resolving to `dep_path`.
    pub(super) fn resolved_package_dir(
        &mut self,
        input: &SyncAgentSkills<'_>,
        importer_id: &str,
        alias: &str,
        dep_path: &str,
    ) -> Option<PathBuf> {
        if !is_package_name(alias) {
            return None;
        }
        if input.config.node_linker != NodeLinker::Hoisted {
            return Some(self.modules_dirs.of_importer_id(importer_id).join(alias));
        }
        let recorded = recorded_locations(input.hoisted_locations?, dep_path);
        if recorded.is_empty() {
            return None;
        }
        self.hoisted_package_dir(input, importer_id, alias, &recorded)
    }

    /// The installed symlink and expected target directory of a `link:` direct
    /// dependency (`workspace:*` or `link:`).
    pub(super) fn link_dirs(
        &self,
        input: &SyncAgentSkills<'_>,
        importer_id: &str,
        alias: &str,
        target: &str,
    ) -> Option<(PathBuf, PathBuf)> {
        if !is_package_name(alias) {
            return None;
        }
        let installed_dir = self.modules_dirs.of_importer_id(importer_id).join(alias);
        if !installed_dir.is_dir() {
            return None;
        }
        let importer_dir = importer_root_dir(input.workspace_root, importer_id);
        let expected_dir = link_target_dir(&importer_dir, target);
        Some((installed_dir, expected_dir))
    }

    fn hoisted_package_dir(
        &mut self,
        input: &SyncAgentSkills<'_>,
        importer_id: &str,
        alias: &str,
        recorded: &[String],
    ) -> Option<PathBuf> {
        // Only the root's modules directory is the configured one: the
        // hoisted linker keeps `node_modules` in workspace projects.
        let root_modules_dir = input.config.modules_dir
            .strip_prefix(input.workspace_root)
            .map(Path::to_path_buf)
            .unwrap_or_else(|_| input.config.modules_dir_name().into())
            .to_string_lossy()
            .replace('\\', "/");
        let direct_slot = Path::new(importer_id)
            .ancestors()
            .map(Path::to_string_lossy)
            .map(|text| text.replace('\\', "/"))
            .map(|dir| match dir.as_str() {
                "" | "." => format!("{root_modules_dir}/{alias}"),
                dir => format!("{dir}/node_modules/{alias}"),
            })
            .find(|location| recorded.contains(location))
            .map(|location| input.workspace_root.join(location));
        if direct_slot.is_some() {
            return direct_slot;
        }
        let alias_link = self.modules_dirs.of_importer_id(importer_id).join(alias);
        let alias_real = fs::canonicalize(&alias_link).ok()?;
        recorded
            .iter()
            .any(|loc| {
                self.canonical_location(input.workspace_root, loc).as_ref() == Some(&alias_real)
            })
            .then_some(alias_link)
    }

    fn canonical_location(&mut self, workspace_root: &Path, loc: &str) -> Option<PathBuf> {
        self.canonical_locations
            .entry(loc.to_string())
            .or_insert_with(|| fs::canonicalize(workspace_root.join(loc)).ok())
            .clone()
    }
}

/// The directories recorded for `dep_path` and for the other peer variants
/// of the same package version and patch.
///
/// The hoisted linker records a directory under the key of the copy that
/// holds it. Peer variants of one package version can share a directory,
/// so the one a project resolves may be recorded under another variant's
/// key.
fn recorded_locations(locations: &BTreeMap<String, Vec<String>>, dep_path: &str) -> Vec<String> {
    let Ok(key) = dep_path.parse::<PackageKey>() else {
        return locations
            .get(dep_path)
            .cloned()
            .unwrap_or_default();
    };
    let variant = format!("{}@{}", key.name, key.suffix.without_peer_bindings());
    let is_patched = !key.suffix.patch_group().is_empty();
    locations
        .range::<str, _>((Bound::Included(variant.as_str()), Bound::Unbounded))
        .take_while(|(recorded, _)| recorded.starts_with(&variant))
        .filter(|(recorded, _)| continues_with_peers(&recorded[variant.len()..], is_patched))
        .flat_map(|(_, dirs)| dirs.iter().cloned())
        .collect()
}

/// Whether `rest`, what a recorded key has after the requested version and
/// patch, is empty or peer groups. A longer version is another package, and
/// so is a patch group after a key that has none.
fn continues_with_peers(rest: &str, is_patched: bool) -> bool {
    let starts_a_patch = rest.starts_with("(patch_hash=");
    rest.is_empty() || (rest.starts_with('(') && (is_patched || !starts_a_patch))
}

/// Whether `alias` names a package, `name` or `@scope/name`, and so stays
/// inside the `node_modules` directory it is joined to.
pub(super) fn is_package_name(alias: &str) -> bool {
    let segments: Vec<&str> = alias.split('/').collect();
    let plain = |segment: &&str| {
        !segment.is_empty() && *segment != "." && *segment != ".." && !segment.contains('\\')
    };
    match segments.as_slice() {
        [name] => plain(name),
        [scope, name] => scope.starts_with('@') && plain(scope) && plain(name),
        _ => false,
    }
}

/// Build the normalized `<pkg_name>@link:<workspace_rel_dir>` depPath for a
/// linked directory dependency.
pub(super) fn link_dep_path(
    workspace_root: &Path,
    expected_dir: &Path,
    package_dir: &Path,
    alias: &str,
) -> String {
    let pkg_name = manifest_package_name(package_dir).unwrap_or_else(|| alias.to_string());
    let root = pnpm_fs::lexical_normalize(workspace_root);
    let rel = pnpm_fs::relative_path(&root, expected_dir).to_string_lossy().replace('\\', "/");
    let rel = if rel.is_empty() { "." } else { rel.as_str() };
    format!("{pkg_name}@link:{rel}")
}

/// Normalize the depPath of a `file:` directory that ships skills without a
/// `package.json` `name` field, where the local resolver synthesized the
/// directory's basename instead of the project's declared package name.
pub(super) fn resolved_dep_path(resolved: &str, package_dir: &Path, alias: &str) -> String {
    let normalized = normalize_build_dep_path(resolved);
    let Some((_, version)) = parse_dep_path_name_version(&normalized) else {
        return resolved.to_string();
    };
    if is_local_directory_version(version) && manifest_package_name(package_dir).is_none() {
        return format!("{alias}@{version}");
    }
    resolved.to_string()
}

fn manifest_package_name(package_dir: &Path) -> Option<String> {
    let manifest_path = package_dir.join("package.json");
    if !pnpm_fs::is_symlink_or_junction(&manifest_path).is_ok_and(|symlink| !symlink)
        || !manifest_path.is_file()
    {
        return None;
    }
    let content = fs::read_to_string(&manifest_path).ok()?;
    let parsed: Value = serde_json::from_str(&content).ok()?;
    let name = parsed.get("name")?.as_str()?;
    is_package_name(name).then(|| name.to_string())
}
