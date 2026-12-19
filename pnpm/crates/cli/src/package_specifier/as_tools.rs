use super::{
    AddRequest,
    CARGO_PROTOCOL,
    EcosystemPackageSpecifier,
    PYTHON_PROTOCOL,
    PackageSpecifierPlan,
    ParsedSpecifier,
    RegistryPackageSpecifier,
    Shown,
    parse_specifier,
};
use miette::Result;
use pnpm_python_installer::VersionOrUrl;

impl PackageSpecifierPlan {
    /// [`PackageSpecifierPlan::parse`], except that a crate and a Python
    /// distribution stay among the npm packages, in their place, as the
    /// `crate:` and `pypi:` tools `package.json` lists.
    pub(crate) fn parse_as_tools(
        package_names: impl IntoIterator<Item = AddRequest>,
    ) -> Result<Self> {
        let mut node_packages = Vec::new();
        let mut ecosystem_packages = Vec::new();
        for package_name in package_names {
            let source = package_name.selector().to_string();
            match parse_specifier(package_name)? {
                ParsedSpecifier::Node(package) => node_packages.push(package),
                ParsedSpecifier::Ecosystem(EcosystemPackageSpecifier::Cargo(package)) => {
                    node_packages.push(
                        package
                            .crate_tool_selector()
                            .as_str()
                            .into(),
                    );
                }
                ParsedSpecifier::Ecosystem(EcosystemPackageSpecifier::Python(requirement)) => {
                    node_packages.push(
                        pypi_tool_selector(&requirement, Shown(&source))?.as_str().into(),
                    );
                }
                ParsedSpecifier::Ecosystem(package) => ecosystem_packages.push(package),
            }
        }
        Ok(Self { node_packages, ecosystem_packages })
    }
}

impl RegistryPackageSpecifier {
    /// The `crate:<name>[@<requirement>]` selector of this crate as a tool.
    fn crate_tool_selector(&self) -> String {
        match &self.version_spec {
            Some(version_spec) => format!("{CARGO_PROTOCOL}{}@{version_spec}", self.name),
            None => format!("{CARGO_PROTOCOL}{}", self.name),
        }
    }
}

/// The `pypi:<name>[@<specifiers>]` selector of the distribution the PEP 508
/// `requirement` names, as a tool. A tool is a release of the index, so a
/// requirement with extras, a marker, or a URL names none.
fn pypi_tool_selector(requirement: &str, source: Shown<'_>) -> Result<String> {
    let parsed = pnpm_python_resolver::parse_requirement(requirement)?;
    let plain = parsed.extras.is_empty() && parsed.marker.is_true();
    match parsed.version_or_url {
        None if plain => Ok(format!("{PYTHON_PROTOCOL}{}", parsed.name)),
        Some(VersionOrUrl::VersionSpecifier(specifiers)) if plain => {
            Ok(format!("{PYTHON_PROTOCOL}{}@{specifiers}", parsed.name))
        }
        _ => Err(miette::miette!(
            "--save-tool adds a Python distribution by name and version, which {source} is not"
        )),
    }
}

#[cfg(test)]
mod tests;
