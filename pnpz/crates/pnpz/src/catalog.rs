//! The catalog maps a package name and version to the store paths nixpkgs
//! built for it on each system.
//!
//! This proof of concept reads the public Nixhub index, which lists the
//! versions of a package with their store paths. The catalog pnpr is meant to
//! publish replaces it.

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_network::{
    ThrottledClient,
    encode_uri_component,
};
use pnpz_nix_store::StorePath;
use release::{
    PackageDocument,
    Release,
    newest,
};
use reqwest::StatusCode;
use std::{
    collections::BTreeMap,
    sync::Arc,
};

pub const DEFAULT_CATALOG_URL: &str = "https://search.devbox.sh";

/// Overrides [`DEFAULT_CATALOG_URL`].
pub const CATALOG_URL_ENV: &str = "PNPZ_CATALOG_URL";

pub struct Catalog {
    client: Arc<ThrottledClient>,
    base_url: String,
}

/// One version of a package, as the catalog resolved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPackage {
    pub version: String,
    /// The build of each system the package was resolved for.
    pub systems: BTreeMap<String, CatalogSystem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSystem {
    pub nixpkgs: String,
    pub attr: String,
    /// The outputs an install puts in the environment, keyed by output name.
    pub outputs: BTreeMap<String, StorePath>,
}

#[derive(Debug, Display, Error, Diagnostic)]
pub enum CatalogError {
    #[display("the catalog has no package {name}@{specifier}")]
    #[diagnostic(code(ERR_PNPZ_PACKAGE_NOT_FOUND))]
    NotFound { name: String, specifier: String },
    #[display("the catalog request for {name}@{specifier} failed: {source}")]
    #[diagnostic(code(ERR_PNPZ_CATALOG_REQUEST))]
    Request { name: String, specifier: String, source: reqwest::Error },
    #[display("the catalog answered {status} for {name}@{specifier}")]
    #[diagnostic(code(ERR_PNPZ_CATALOG_STATUS))]
    Status { name: String, specifier: String, status: StatusCode },
    #[display("the catalog entry for {name}@{specifier} is invalid: {reason}")]
    #[diagnostic(code(ERR_PNPZ_CATALOG_INVALID))]
    Invalid { name: String, specifier: String, reason: String },
    #[display("the catalog has no build of {name}@{specifier} for {}", systems.join(" and "))]
    #[diagnostic(
        code(ERR_PNPZ_NO_BUILD_FOR_SYSTEM),
        help(
            "pnpz installs a version only when the catalog lists its store paths for every platform the project locks"
        )
    )]
    NoBuild { name: String, specifier: String, systems: Vec<String> },
}

/// A [`CatalogError`] before it names the package.
enum Failure {
    NotFound,
    Request(reqwest::Error),
    Status(StatusCode),
    Invalid(String),
    NoBuild,
}

impl Catalog {
    pub fn new(client: Arc<ThrottledClient>, base_url: &str) -> Self {
        Self { client, base_url: base_url.trim_end_matches('/').to_string() }
    }

    /// Resolves `specifier` (an exact version, a version prefix, or `latest`)
    /// to one version of the package `name`. Of the versions that match
    /// `specifier` and have a build for every one of `systems`, it is the
    /// first that differs from the others by, in this order:
    ///
    /// 1. having `specifier` as its whole version;
    /// 2. not being a prerelease;
    /// 3. being the newer version;
    /// 4. the later time nixpkgs last had it.
    ///
    /// The catalog can resolve a version itself. That is not used: for some
    /// packages its `latest` is years old, or has no store paths.
    pub async fn resolve(
        &self,
        name: &str,
        specifier: &str,
        systems: &[String],
    ) -> Result<CatalogPackage, CatalogError> {
        let found = match self.releases(name).await {
            Ok(releases) => newest(&releases, specifier, systems),
            Err(failure) => Err(failure),
        };
        found.map_err(|failure| {
            let (name, specifier) = (name.to_string(), specifier.to_string());
            match failure {
                Failure::NotFound => CatalogError::NotFound { name, specifier },
                Failure::Request(source) => CatalogError::Request { name, specifier, source },
                Failure::Status(status) => CatalogError::Status { name, specifier, status },
                Failure::Invalid(reason) => CatalogError::Invalid { name, specifier, reason },
                Failure::NoBuild => {
                    CatalogError::NoBuild { name, specifier, systems: systems.to_vec() }
                }
            }
        })
    }

    /// Every version of the package `name` the catalog lists.
    async fn releases(&self, name: &str) -> Result<Vec<Release>, Failure> {
        let url = format!("{}/v2/pkg?name={}", self.base_url, encode_uri_component(name));
        let client = self.client.acquire_for_url(&url).await;
        let response = client
            .get(&url)
            .send()
            .await
            .map_err(Failure::Request)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Err(Failure::NotFound),
            status => return Err(Failure::Status(status)),
        }
        let document: PackageDocument = response.json().await.map_err(Failure::Request)?;
        Ok(document.releases)
    }
}

mod release;
