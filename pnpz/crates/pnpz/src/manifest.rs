use crate::template::{
    Segment,
    UnterminatedPlaceholderError,
    segments,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    collections::BTreeMap,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

pub const MANIFEST_FILE_NAME: &str = "pnpz.yaml";

/// The version a package gets when its entry names none.
pub const LATEST: &str = "latest";

/// The variable pnpz builds from the packages, which `env` cannot set.
const SEARCH_PATH_VARIABLE: &str = "PATH";

/// A project's declaration of the system packages it needs.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    /// The [`Group::Runtime`] packages, as `<name>` or `<name>@<version>`
    /// entries.
    ///
    /// The entries are strings, not a map from name to version, because YAML
    /// reads an unquoted `3.10` as the number `3.1`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    packages: Vec<String>,
    /// The [`Group::Development`] packages, in the same form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    dev_packages: Vec<String>,
    /// Variables to set for the project's commands. See [`crate::template`]
    /// for what a value may hold.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    env: BTreeMap<String, String>,
    /// The platforms to lock, in nixpkgs' naming. Empty means the host's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub systems: Vec<String>,
}

/// Where a package is needed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Group {
    /// Wherever the project runs.
    #[default]
    Runtime,
    /// Where the project is developed and built. An exported image leaves
    /// these packages out.
    Development,
}

impl Group {
    #[must_use]
    pub const fn is_runtime(&self) -> bool {
        match self {
            Self::Runtime => true,
            Self::Development => false,
        }
    }
}

/// One package as the manifest declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// The version the entry asks for.
    pub specifier: String,
    pub group: Group,
}

#[derive(Debug, Display, Error, Diagnostic)]
pub enum ManifestError {
    #[display("failed to read {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPZ_MANIFEST_READ))]
    Read { path: PathBuf, source: io::Error },
    #[display("failed to write {}: {source}", path.display())]
    #[diagnostic(code(ERR_PNPZ_MANIFEST_WRITE))]
    Write { path: PathBuf, source: io::Error },
    #[display("{} is not a valid manifest: {source}", path.display())]
    #[diagnostic(code(ERR_PNPZ_MANIFEST_INVALID))]
    Invalid { path: PathBuf, source: yaml_serde::Error },
    #[display("{spec:?} is not a package in the form <name> or <name>@<version>")]
    #[diagnostic(code(ERR_PNPZ_INVALID_PACKAGE_SPEC))]
    InvalidSpec { spec: String },
    #[display("{MANIFEST_FILE_NAME} lists the package {name} more than once")]
    #[diagnostic(code(ERR_PNPZ_DUPLICATE_PACKAGE))]
    DuplicatePackage { name: String },
    #[display("{MANIFEST_FILE_NAME} cannot set the variable {name:?}")]
    #[diagnostic(
        code(ERR_PNPZ_INVALID_VARIABLE),
        help(
            "a variable has a name without `=`, and pnpz builds {SEARCH_PATH_VARIABLE} from the packages"
        )
    )]
    InvalidVariable { name: String },
    #[display("the value of {variable} in {MANIFEST_FILE_NAME} is invalid: {source}")]
    #[diagnostic(code(ERR_PNPZ_INVALID_VARIABLE_VALUE))]
    InvalidValue { variable: String, source: UnterminatedPlaceholderError },
    #[display(
        "{variable} in {MANIFEST_FILE_NAME} names the package {package}, which the manifest does not list"
    )]
    #[diagnostic(code(ERR_PNPZ_VARIABLE_OF_UNKNOWN_PACKAGE))]
    UnknownPackage { variable: String, package: String },
}

impl Manifest {
    /// Reads the manifest in `directory`. A missing file is an empty manifest.
    pub fn load(directory: &Path) -> Result<Self, ManifestError> {
        let path = directory.join(MANIFEST_FILE_NAME);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => return Err(ManifestError::Read { path, source }),
        };
        let manifest: Self =
            yaml_serde::from_str(&text).map_err(|source| ManifestError::Invalid { path, source })?;
        let packages = manifest.declared_packages()?;
        for (variable, value) in &manifest.env {
            check_variable(variable, value, &packages)?;
        }
        Ok(manifest)
    }

    pub fn save(&self, directory: &Path) -> Result<(), ManifestError> {
        let path = directory.join(MANIFEST_FILE_NAME);
        let text = yaml_serde::to_string(self).expect("a manifest serializes to YAML");
        fs::write(&path, text).map_err(|source| ManifestError::Write { path, source })
    }

    /// The declared packages, keyed by name.
    #[must_use]
    pub fn packages(&self) -> BTreeMap<String, Declaration> {
        self.declared_packages().expect("entries are validated when they enter the manifest")
    }

    fn declared_packages(&self) -> Result<BTreeMap<String, Declaration>, ManifestError> {
        let runtime = self.packages
            .iter()
            .map(|spec| (spec, Group::Runtime));
        let development = self.dev_packages
            .iter()
            .map(|spec| (spec, Group::Development));
        let mut declared = BTreeMap::new();
        for (spec, group) in runtime.chain(development) {
            let (name, specifier) = parse_spec(spec)?;
            let declaration = Declaration { specifier, group };
            if declared.insert(name.clone(), declaration).is_some() {
                return Err(ManifestError::DuplicatePackage { name });
            }
        }
        Ok(declared)
    }

    /// The variables to set, as templates. See [`crate::template`].
    #[must_use]
    pub const fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// Adds `spec` to `group`, replacing any entry for the same package.
    pub fn add(&mut self, spec: &str, group: Group) -> Result<(), ManifestError> {
        let (name, _) = parse_spec(spec)?;
        let is_other_package =
            |existing: &String| parse_spec(existing).is_ok_and(|(other, _)| other != name);
        self.packages.retain(is_other_package);
        self.dev_packages.retain(is_other_package);
        let entries = match group {
            Group::Runtime => &mut self.packages,
            Group::Development => &mut self.dev_packages,
        };
        entries.push(spec.to_string());
        entries.sort();
        Ok(())
    }
}

fn parse_spec(spec: &str) -> Result<(String, String), ManifestError> {
    let (name, version) = spec
        .split_once('@')
        .unwrap_or((spec, LATEST));
    let is_valid = !name.is_empty()
        && !version.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.+".contains(&byte));
    if !is_valid {
        return Err(ManifestError::InvalidSpec { spec: spec.to_string() });
    }
    Ok((name.to_string(), version.to_string()))
}

fn check_variable(
    variable: &str,
    value: &str,
    packages: &BTreeMap<String, Declaration>,
) -> Result<(), ManifestError> {
    let is_settable = !variable.is_empty()
        && !variable.contains(['=', '\0'])
        && !value.contains('\0')
        && variable != SEARCH_PATH_VARIABLE;
    if !is_settable {
        return Err(ManifestError::InvalidVariable { name: variable.to_string() });
    }
    let variable = variable.to_string();
    let segments = match segments(value) {
        Ok(segments) => segments,
        Err(source) => return Err(ManifestError::InvalidValue { variable, source }),
    };
    let unknown = segments
        .into_iter()
        .find_map(|segment| match segment {
            Segment::Package(name) if !packages.contains_key(name) => Some(name.to_string()),
            Segment::Package(_) | Segment::Text(_) => None,
        });
    match unknown {
        Some(package) => Err(ManifestError::UnknownPackage { variable, package }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
