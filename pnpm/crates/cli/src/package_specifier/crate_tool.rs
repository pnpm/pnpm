use super::{
    CARGO_PROTOCOL,
    EcosystemPackageSpecifier,
    PackageSpecifierPlan,
    ParsedSpecifier,
    RegistryPackageSpecifier,
    parse_specifier,
};
use crate::cli_args::add::AddRequest;
use miette::Result;

impl PackageSpecifierPlan {
    /// [`PackageSpecifierPlan::parse`], except that a crate stays among the
    /// npm packages, in its place, as the `crate:` tool `package.json` lists.
    pub(crate) fn parse_crates_as_tools(
        package_names: impl IntoIterator<Item = AddRequest>,
    ) -> Result<Self> {
        let mut node_packages = Vec::new();
        let mut ecosystem_packages = Vec::new();
        for package_name in package_names {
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

#[cfg(test)]
mod tests;
