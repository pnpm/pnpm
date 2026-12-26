use crate::cli_args::license_file::{
    MAX_LICENSE_FILE_SIZE,
    read_license_file_bounded,
};
use std::path::Path;

/// Whether `--gather-license-texts` collects license file contents for
/// `CycloneDX` evidence.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum LicenseTextMode {
    #[default]
    Skip,
    Gather,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LicenseText {
    pub(super) name: String,
    pub(super) content: String,
}

/// The license texts shipped in an installed package directory, ordered by
/// file name. Best-effort: symlinks, non-regular files, oversized files, blank
/// files, and files that are not UTF-8 are skipped.
pub(super) fn read_license_texts(pkg_dir: &Path, remaining_bytes: &mut usize) -> Vec<LicenseText> {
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
    "c", "cjs", "coffee", "cpp", "cs", "css", "cts", "go", "h", "java", "js", "json", "jsx", "kt",
    "less", "lua", "map", "mjs", "mts", "php", "pl", "ps1", "py", "rb", "rs", "scss", "sh",
    "svelte", "swift", "toml", "ts", "tsx", "vue", "xml", "yaml", "yml",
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

#[cfg(test)]
mod tests;
