//! The versions of a package as the catalog lists them, and the choice of
//! one.

use super::{
    CatalogPackage,
    CatalogSystem,
    Failure,
};
use crate::{
    manifest::LATEST,
    version::{
        Version,
        is_prerelease,
    },
};
use pnpz_nix_store::StorePath;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(super) struct PackageDocument {
    #[serde(default)]
    pub(super) releases: Vec<Release>,
}

/// One version of a package at one nixpkgs attribute. The catalog lists a
/// version once for each attribute that had it.
#[derive(Deserialize)]
pub(super) struct Release {
    version: String,
    /// When nixpkgs last had this version, as an ISO 8601 time.
    #[serde(default)]
    last_updated: String,
    #[serde(default)]
    platforms: Vec<Platform>,
}

#[derive(Deserialize)]
struct Platform {
    system: String,
    attribute_path: String,
    commit_hash: String,
    /// Absent or `null` when the catalog recorded no store paths for the
    /// system. Such a platform is not a build pnpz can install.
    #[serde(default)]
    outputs: Option<Vec<Output>>,
}

#[derive(Deserialize)]
struct Output {
    name: String,
    path: String,
    #[serde(default)]
    default: bool,
}

/// The release [`Catalog::resolve`](super::Catalog::resolve) documents. [`is_prerelease`] tells a
/// prerelease, and [`Version`] orders two versions.
pub(super) fn newest(
    releases: &[Release],
    specifier: &str,
    systems: &[String],
) -> Result<CatalogPackage, Failure> {
    let matching: Vec<&Release> = releases
        .iter()
        .filter(|release| matches(&release.version, specifier))
        .collect();
    if matching.is_empty() {
        return Err(Failure::NotFound);
    }
    matching
        .into_iter()
        .filter(|release| {
            systems
                .iter()
                .all(|system| release.build_for(system).is_some())
        })
        .max_by_key(|release| release.rank(specifier))
        .ok_or(Failure::NoBuild)?
        .package(systems)
        .map_err(Failure::Invalid)
}

/// Whether `version` is `specifier` or continues it with another part: `3.12`
/// matches `3.12.4` and `3.12rc1`, and not `3.120`.
fn matches(version: &str, specifier: &str) -> bool {
    specifier == LATEST
        || version
            .strip_prefix(specifier)
            .is_some_and(|rest| !rest.starts_with(|next: char| next.is_ascii_digit()))
}

impl Release {
    /// The platform entry of `system`, when it lists store paths.
    fn build_for(&self, system: &str) -> Option<(&Platform, &[Output])> {
        self.platforms
            .iter()
            .filter(|platform| platform.system == system)
            .find_map(|platform| match platform.outputs.as_deref() {
                Some(outputs) if !outputs.is_empty() => Some((platform, outputs)),
                _ => None,
            })
    }

    /// Orders the releases that match `specifier`. See [`newest`].
    fn rank(&self, specifier: &str) -> (bool, bool, Version, &str) {
        (
            self.version == specifier,
            !is_prerelease(&self.version),
            Version::parse(&self.version),
            &self.last_updated,
        )
    }

    fn package(&self, systems: &[String]) -> Result<CatalogPackage, String> {
        let systems = systems
            .iter()
            .filter_map(|system| Some((system, self.build_for(system)?)))
            .map(|(system, (platform, outputs))| {
                let build = CatalogSystem {
                    nixpkgs: platform.commit_hash.clone(),
                    attr: platform.attribute_path.clone(),
                    outputs: default_outputs(outputs)?,
                };
                Ok((system.clone(), build))
            })
            .collect::<Result<_, String>>()?;
        Ok(CatalogPackage { version: self.version.clone(), systems })
    }
}

/// The outputs the catalog marks as installed by default, keyed by output
/// name. A package that marks none gets all of them.
fn default_outputs(outputs: &[Output]) -> Result<BTreeMap<String, StorePath>, String> {
    let has_default = outputs.iter().any(|output| output.default);
    outputs
        .iter()
        .filter(|output| output.default || !has_default)
        .map(|output| match StorePath::from_absolute(&output.path) {
            Ok(path) => Ok((output.name.clone(), path)),
            Err(error) => Err(error.to_string()),
        })
        .collect()
}

#[cfg(test)]
mod tests;
