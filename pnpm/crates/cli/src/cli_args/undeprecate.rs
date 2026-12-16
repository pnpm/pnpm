use super::deprecate::{
    DeprecateContext,
    DeprecateError,
    parse_package_spec,
    undeprecate_versions,
};
use crate::cli_args::package_spec::PackageSpec;
use clap::Args;
use pnpm_config::Config;

#[derive(Debug, Args)]
pub struct UndeprecateArgs {
    /// The base URL of the npm registry.
    #[clap(long)]
    pub registry: Option<String>,

    /// One-time password for registries that require two-factor authentication.
    #[clap(long)]
    pub otp: Option<String>,

    /// The package name.
    pub params: Vec<String>,
}

impl UndeprecateArgs {
    pub async fn run(self, config: &Config) -> miette::Result<Option<String>> {
        let context = DeprecateContext::new(config, self.registry.as_deref(), self.otp)?;

        if self.params.is_empty() {
            return Err(DeprecateError::UndeprecateRequired.into());
        }
        if self.params.len() > 1 {
            return Err(DeprecateError::UndeprecateNoMessage.into());
        }

        let spec = &self.params[0];
        let PackageSpec { name: package_name, version } = parse_package_spec(spec)?;

        let output = undeprecate_versions(&context, &package_name, version.as_deref()).await?;
        Ok(Some(output))
    }
}
