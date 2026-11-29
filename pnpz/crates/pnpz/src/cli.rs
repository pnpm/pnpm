use crate::{
    commands::{
        self,
        export::ExportArguments,
    },
    manifest::Group,
};
use clap::{
    Parser,
    Subcommand,
};
use std::{
    ffi::OsString,
    path::PathBuf,
};

#[derive(Debug, Parser)]
#[command(name = "pnpz", version, about = "System packages from the Nix binary cache, without Nix")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Add packages to `pnpz.yaml` and install them.
    Add {
        /// Packages as `<name>` or `<name>@<version>`, for example `python@3.12`.
        #[arg(required = true)]
        packages: Vec<String>,
        /// Add them as development packages, which `export` leaves out.
        #[arg(short = 'D', long)]
        dev: bool,
    },
    /// Install the packages `pnpz.yaml` lists.
    Install {
        /// Fail if `pnpz-lock.yaml` does not match `pnpz.yaml`.
        #[arg(long)]
        frozen: bool,
    },
    /// Run a command with the project's packages on `PATH`.
    Run {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<OsString>,
    },
    /// Start a shell with the project's packages on `PATH`.
    Shell,
    /// Write a container image that holds the project's packages, without
    /// the development packages, to pipe into `podman load`.
    Export(ExportArguments),
    /// Mounts a store at `/nix` and runs a command. `run` and `shell` call
    /// this in a fresh process, because namespaces need a single thread.
    #[command(name = "__enter", hide = true)]
    Enter {
        store_root: PathBuf,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<OsString>,
    },
}

/// Parses the command line and runs the command it names.
pub fn run() -> miette::Result<()> {
    match Args::parse().command {
        Command::Enter { store_root, command } => commands::enter(&store_root, &command),
        Command::Add { packages, dev } => {
            let group = if dev { Group::Development } else { Group::Runtime };
            commands::add(&packages, group)
        }
        Command::Export(arguments) => commands::export::export(&arguments),
        Command::Install { frozen } => commands::install(frozen),
        Command::Run { command } => commands::run(&command),
        Command::Shell => commands::shell(),
    }
}
