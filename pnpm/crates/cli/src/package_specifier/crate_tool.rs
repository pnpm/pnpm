use super::{
    CARGO_PROTOCOL,
    EcosystemPackageSpecifier,
    PackageSpecifierPlan,
    RegistryPackageSpecifier,
};

impl PackageSpecifierPlan {
    /// Move the crates back to the npm packages as `crate:` tools, which
    /// `package.json` lists. For a project that does not use Cargo.
    pub(crate) fn take_crate_tools(&mut self) {
        let mut others = Vec::with_capacity(self.ecosystem_packages.len());
        for specifier in std::mem::take(&mut self.ecosystem_packages) {
            match specifier {
                EcosystemPackageSpecifier::Cargo(package) => {
                    self.node_packages.push(
                        package
                            .crate_tool_selector()
                            .as_str()
                            .into(),
                    );
                }
                other => others.push(other),
            }
        }
        self.ecosystem_packages = others;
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
