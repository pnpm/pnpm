use super::install::InstallArgs;
use clap::Args;

#[derive(Debug, Args)]
pub struct CiArgs {
    #[clap(flatten)]
    pub install_args: InstallArgs,
}
