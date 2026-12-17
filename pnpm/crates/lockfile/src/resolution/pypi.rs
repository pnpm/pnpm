//! The resolution of a tool installed from a Python distribution.

use serde::{
    Deserialize,
    Serialize,
};
use ssri::Integrity;

/// A tool installed from the wheels of a Python distribution. The name and
/// the version of the distribution are in the package's key.
///
/// The tool runs in an environment of its own, which holds `packages` and
/// nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PypiResolution {
    /// The Python release series the environment is created with, such as
    /// `3.13`.
    pub python: String,
    /// The PEP 508 markers of the environments `packages` was resolved for.
    pub environments: Vec<String>,
    /// The distribution and everything it requires.
    pub packages: Vec<PypiPackage>,
}

/// A distribution in the environment of a [`PypiResolution`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PypiPackage {
    pub name: String,
    pub version: String,
    /// The PEP 508 marker of the environments that install the
    /// distribution. Absent when all of them do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    /// The wheel of each environment that installs the distribution.
    pub wheels: Vec<PypiWheel>,
}

/// A wheel of a [`PypiPackage`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PypiWheel {
    /// The wheel's file name, when it is not the last segment of `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub url: String,
    pub integrity: Integrity,
}

impl PypiWheel {
    /// A wheel named `name`, which is recorded only when `url` does not
    /// end with it.
    #[must_use]
    pub fn new(name: String, url: String, integrity: Integrity) -> Self {
        let name = (url_file_name(&url) != name).then_some(name);
        Self { name, url, integrity }
    }

    /// The wheel's file name.
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.name.as_deref().unwrap_or_else(|| url_file_name(&self.url))
    }
}

/// The last path segment of `url`.
fn url_file_name(url: &str) -> &str {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url);
    path.rsplit('/').next().unwrap_or(path)
}
