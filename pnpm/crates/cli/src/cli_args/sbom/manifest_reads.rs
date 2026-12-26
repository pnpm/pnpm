use super::{
    BomRef,
    LicenseText,
    LicenseTextMode,
    SbomComponent,
    metadata::{
        extract_bugs_url,
        extract_description,
        extract_repository,
    },
};
use crate::cli_args::license_file::{
    MAX_LICENSE_FILE_SIZE,
    read_license_file_bounded,
};
use pnpm_deps_restorer::VirtualStoreLayout;
use pnpm_lockfile::PkgNameVerPeer;
use pnpm_package_manifest::{
    extract_author,
    extract_homepage,
    extract_license,
    safe_read_package_json_from_dir,
};
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
};

const MAX_TOTAL_LICENSE_TEXTS_BYTES: usize = 64 * 1024 * 1024;

/// The installed manifests the walk reads component metadata from.
///
/// A component takes its metadata from the first installed copy any importer
/// reaches. One whose first importer has no installed copy takes it from a
/// later importer's, so a merged report does not depend on which project was
/// installed.
#[derive(Default)]
pub(super) struct ManifestReads {
    /// The `bom_ref` of each component that carries the metadata of a manifest.
    described: HashSet<BomRef>,
    /// Package directories already tried, whether a manifest was found or not.
    read_dirs: HashSet<PathBuf>,
    /// `--gather-license-texts`: whether components also carry the license
    /// texts found in their installed package directory.
    license_texts: LicenseTextMode,
    /// Remaining byte budget for gathered license texts across the report.
    remaining_license_bytes: usize,
}

impl ManifestReads {
    pub(super) fn new(license_texts: LicenseTextMode) -> Self {
        Self {
            license_texts,
            remaining_license_bytes: match license_texts {
                LicenseTextMode::Skip => 0,
                LicenseTextMode::Gather => MAX_TOTAL_LICENSE_TEXTS_BYTES,
            },
            ..Default::default()
        }
    }

    /// Records that the component `bom_ref` already carries a manifest's
    /// metadata, such as a linked workspace project's own.
    pub(super) fn mark_described(&mut self, bom_ref: BomRef) {
        self.described.insert(bom_ref);
    }

    /// Reads license texts from `dir` when `--gather-license-texts` is
    /// enabled and the report budget has room left.
    pub(super) fn read_license_texts(&mut self, dir: &Path) -> Vec<LicenseText> {
        match self.license_texts {
            LicenseTextMode::Skip => return Vec::new(),
            LicenseTextMode::Gather => {}
        }
        if self.remaining_license_bytes == 0 {
            return Vec::new();
        }
        read_license_texts(dir, &mut self.remaining_license_bytes)
    }

    /// Fills `component`'s metadata from the copy of `key` installed in
    /// `layout`, unless the component already has a manifest's metadata or
    /// that directory was read before.
    pub(super) fn describe(
        &mut self,
        component: &mut SbomComponent,
        key: &PkgNameVerPeer,
        layout: Option<&VirtualStoreLayout>,
    ) {
        let Some(layout) = layout else {
            return;
        };
        if self.described.contains(&component.bom_ref) {
            return;
        }
        let requested_dir = layout
            .slot_dir(key)
            .join("node_modules")
            .join(&component.name);
        if !self.read_dirs.insert(requested_dir) {
            return;
        }
        let Some(pkg_dir) = layout
            .canonical_slot_dir(key)
            .and_then(|slot_dir| confined_package_dir(&slot_dir, &component.name))
        else {
            return;
        };
        let manifest = safe_read_package_json_from_dir(&pkg_dir);
        let Ok(Some(manifest)) = manifest else {
            return;
        };
        component.license = extract_license(&manifest);
        component.description = extract_description(&manifest);
        component.author = extract_author(&manifest);
        component.homepage = extract_homepage(&manifest);
        component.repository = extract_repository(&manifest);
        component.bugs_url = extract_bugs_url(&manifest);
        component.license_texts = self.read_license_texts(&pkg_dir);
        self.mark_described(component.bom_ref.clone());
    }
}

/// The license texts shipped in an installed package directory, ordered by
/// file name. Best-effort: symlinks, non-regular files, oversized files, blank
/// files, and files that are not UTF-8 are skipped.
fn read_license_texts(pkg_dir: &Path, remaining_bytes: &mut usize) -> Vec<LicenseText> {
    let Ok(entries) = std::fs::read_dir(pkg_dir) else {
        return Vec::new();
    };
    let mut file_names: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            is_license_file_name(&entry.file_name())
                && entry.file_type().is_ok_and(|kind| kind.is_file())
        })
        .map(|entry| entry.file_name())
        .collect();
    file_names.sort_unstable();
    let mut texts = Vec::new();
    for file_name in file_names {
        if *remaining_bytes == 0 {
            break;
        }
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let max_bytes = (*remaining_bytes).min(MAX_LICENSE_FILE_SIZE);
        let Some(bytes) = read_license_file_bounded(&pkg_dir.join(&file_name), max_bytes) else {
            continue;
        };
        let Ok(content) = String::from_utf8(bytes) else {
            continue;
        };
        if content.trim().is_empty() {
            continue;
        }
        *remaining_bytes = remaining_bytes.saturating_sub(content.len());
        texts.push(LicenseText { name: name.to_owned(), content });
    }
    texts
}

/// Extensions of the code and data files a package may name after licenses,
/// such as `license-checker.js` or `licenses.json`.
const NON_LICENSE_EXTENSIONS: &[&str] = &[
    "c", "cjs", "cpp", "cs", "cts", "go", "h", "java", "js", "json", "jsx", "map", "mjs", "mts",
    "php", "ps1", "py", "rb", "rs", "sh", "ts", "tsx",
];

fn is_license_file_name(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let lowercase = name.to_ascii_lowercase();
    let has_license_prefix = ["license", "licence", "copying"]
        .iter()
        .any(|prefix| lowercase.starts_with(prefix));
    let is_code_or_data = lowercase
        .rsplit_once('.')
        .is_some_and(|(_, extension)| NON_LICENSE_EXTENSIONS.contains(&extension));
    has_license_prefix && !is_code_or_data
}

/// The resolved directory of `package_name` in the slot, or `None` when it is
/// missing or resolves outside the slot's own `node_modules`. `slot_dir` must be
/// canonical.
fn confined_package_dir(slot_dir: &Path, package_name: &str) -> Option<PathBuf> {
    let node_modules = slot_dir.join("node_modules");
    let package_dir = pnpm_fs::join_slash_separated_path(node_modules.clone(), package_name);
    if !pnpm_fs::is_subdir(&node_modules, &package_dir) {
        return None;
    }
    let package_dir = std::fs::canonicalize(package_dir).ok()?;
    pnpm_fs::is_subdir(&node_modules, &package_dir).then_some(package_dir)
}

#[cfg(test)]
mod tests;
