use super::StoredPackage;
use regex::Regex;
use std::{
    collections::HashSet,
    path::Path,
    sync::OnceLock,
};
use tokio::io::AsyncReadExt;

const MAX_LICENSE_FILE_SIZE: usize = 1024 * 1024;

const LICENSE_FILES: &[&str] = &[
    "LICENSE",
    "LICENCE",
    "LICENSE.md",
    "LICENCE.md",
    "LICENSE.txt",
    "LICENCE.txt",
    "MIT-LICENSE.txt",
    "MIT-LICENSE.md",
    "MIT-LICENSE",
];

const LICENSE_NAMES: &[&str] = &[
    "Apache1_1",
    "Apache-1.1",
    "Apache 1.1",
    "Apache2",
    "Apache-2.0",
    "Apache 2.0",
    "BSD",
    "BSD-4-Clause",
    "CC01",
    "CC0-1.0",
    "CC0 1.0",
    "CDDL1",
    "CDDL-1.0",
    "Common Development and Distribution License 1.0",
    "EPL1",
    "EPL-1.0",
    "Eclipse Public License 1.0",
    "GPLv2",
    "GPL-2.0-only",
    "GPLv3",
    "GPL-3.0-only",
    "ISC",
    "LGPL",
    "LGPL-3.0-only",
    "LGPL2_1",
    "LGPL-2.1-only",
    "MIT",
    "MPL1_1",
    "MPL-1.1",
    "Mozilla Public License 1.1",
    "MPL2",
    "MPL-2.0",
    "Mozilla Public License 2.0",
    "NewBSD",
    "BSD-3-Clause",
    "New BSD",
    "OFL",
    "OFL-1.1",
    "SIL OPEN FONT LICENSE Version 1.1",
    "Python",
    "PSF-2.0",
    "Python Software Foundation License",
    "Ruby",
    "SimplifiedBSD",
    "BSD-2-Clause",
    "Simplified BSD",
    "WTFPL",
    "0BSD",
    "BSD Zero Clause License",
    "Zlib",
    "zlib/libpng license",
];

pub(super) async fn resolve_license_from_dir(
    manifest_license: Option<String>,
    dir: &Path,
    cached: Option<&StoredPackage<'_>>,
) -> Option<String> {
    let Some(contents) = read_first_license_file(dir, cached).await else {
        return manifest_license;
    };
    Some(
        detect_license_from_text(&String::from_utf8_lossy(&contents))
            .unwrap_or_else(|| "Unknown".to_string()),
    )
}

async fn read_first_license_file(
    dir: &Path,
    cached: Option<&StoredPackage<'_>>,
) -> Option<Vec<u8>> {
    for name in LICENSE_FILES {
        if let Some(contents) = read_license_file(&dir.join(name)).await {
            return Some(contents);
        }
    }
    if let Some(cached) = cached {
        for name in LICENSE_FILES {
            if let Some(path) = cached.file_path(name)
                && let Some(contents) = read_license_file(&path).await
            {
                return Some(contents);
            }
        }
    }
    None
}

/// The license file's contents, or `None` when the path is not a regular
/// file, is too large to be one, or cannot be read. A symlink is not
/// followed: the license of a package is a file the package ships.
async fn read_license_file(path: &Path) -> Option<Vec<u8>> {
    let file = open_no_follow(path).await.ok()?;
    let metadata = file
        .metadata()
        .await
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let len = usize::try_from(metadata.len())
        .ok()
        .filter(|len| *len <= MAX_LICENSE_FILE_SIZE)?;
    let mut contents = Vec::with_capacity(len);
    file.take((MAX_LICENSE_FILE_SIZE + 1) as u64)
        .read_to_end(&mut contents)
        .await
        .ok()?;
    (contents.len() <= MAX_LICENSE_FILE_SIZE).then_some(contents)
}

#[cfg(not(target_os = "wasi"))]
async fn open_no_follow(path: &Path) -> std::io::Result<tokio::fs::File> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW);
    #[cfg(windows)]
    options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    options.open(path).await
}

fn detect_license_from_text(contents: &str) -> Option<String> {
    static LICENSE_PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = LICENSE_PATTERN.get_or_init(|| {
        let alternatives = LICENSE_NAMES
            .iter()
            .map(|name| regex::escape(name))
            .collect::<Vec<_>>()
            .join("|");
        Regex::new(&format!(r"(?i)\b({alternatives})\b"))
            .expect("license names form a valid regular expression")
    });
    let mut seen = HashSet::new();
    let matches = pattern
        .find_iter(contents)
        .map(|matched| matched.as_str())
        .filter(|matched| seen.insert(*matched))
        .collect::<Vec<_>>();
    (!matches.is_empty()).then(|| matches.join(" OR "))
}

pub(super) fn extract_license_author(manifest: &serde_json::Value) -> Option<String> {
    match manifest.get("author")? {
        serde_json::Value::String(author) => {
            if author.is_empty() {
                return Some(String::new());
            }
            let name_end = author
                .find(['(', '<'])
                .unwrap_or(author.len());
            let name = author[..name_end].trim();
            (!name.is_empty()).then(|| name.to_string())
        }
        serde_json::Value::Object(author) => author
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(ToString::to_string),
        _ => None,
    }
}

pub(super) fn extract_license_homepage(manifest: &serde_json::Value) -> Option<String> {
    if let Some(homepage) = manifest
        .get("homepage")
        .and_then(serde_json::Value::as_str)
        .filter(|url| !url.is_empty())
    {
        return Some(if url::Url::parse(homepage).is_ok() {
            homepage.to_string()
        } else {
            format!("http://{homepage}")
        });
    }

    let repository = match manifest.get("repository")? {
        serde_json::Value::String(repository) => repository,
        serde_json::Value::Object(repository) => {
            repository.get("url").and_then(serde_json::Value::as_str)?
        }
        _ => return None,
    };
    super::HostedGit::package_docs_url(repository)
}

#[cfg(test)]
mod tests;

#[cfg(target_os = "wasi")]
fn open_no_follow(path: &Path) -> std::future::Ready<std::io::Result<tokio::fs::File>> {
    std::future::ready(pnpm_fs::open_file_without_following(path).map(tokio::fs::File::from_std))
}
