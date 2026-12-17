//! The resolution of a Python distribution.

use super::LockfileResolution;
use serde::{
    Deserialize,
    Serialize,
};
use ssri::Integrity;

/// A wheel of a Python distribution. The name and the version of the
/// distribution are in the package's key.
///
/// A distribution that pins one wheel records it as its resolution. One
/// that pins several records a [`super::VariationsResolution`] of them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PypiResolution {
    /// The wheel's file name, when it is not the last segment of `url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub url: String,
    pub integrity: Integrity,
}

impl PypiResolution {
    /// A wheel named `name`, which is recorded only when `url` does not
    /// end with it.
    #[must_use]
    pub fn new(name: String, url: String, integrity: Integrity) -> Self {
        let name = (url_file_name(&url) != name).then_some(name);
        Self { name, url, integrity }
    }

    /// The wheel's file name, which names the interpreters and the
    /// platforms that install it.
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.name.as_deref().unwrap_or_else(|| url_file_name(&self.url))
    }
}

impl LockfileResolution {
    /// The wheels a distribution pins, or `None` for a resolution that is
    /// not a distribution's.
    #[must_use]
    pub fn pypi_wheels(&self) -> Option<Vec<&PypiResolution>> {
        match self {
            LockfileResolution::Pypi(wheel) => Some(vec![wheel]),
            LockfileResolution::Variations(variations) => variations.variants
                .iter()
                .map(|variant| match &variant.resolution {
                    LockfileResolution::Pypi(wheel) => Some(wheel),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
                .filter(|wheels| !wheels.is_empty()),
            _ => None,
        }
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
