//! Normalises the `(platform, arch)` pair into the directory-name
//! shape nodejs.org publishes for.

use pnpm_lockfile::node_archive_cpu;

/// Translate the `(platform, arch)` pair pnpm sees at install time into
/// the directory-name shape nodejs.org actually publishes for.
///
/// `node_version` is optional because the macOS Apple-Silicon rule
/// only matters when a concrete version is in hand; callers that
/// haven't picked one yet pass `None` and accept the default mapping.
#[must_use]
pub fn get_normalized_arch(platform: &str, arch: &str, node_version: Option<&str>) -> String {
    if let Some(version) = node_version
        && let Some(major) = node_major(version)
        && arch == "arm64"
        && ((platform == "darwin" && major < 16) || (platform == "win32" && major < 20))
    {
        return "x64".to_string();
    }
    node_archive_cpu(platform, arch).to_string()
}

pub(crate) fn node_major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

#[cfg(test)]
mod tests;
