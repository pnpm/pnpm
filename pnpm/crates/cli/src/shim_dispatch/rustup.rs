//! The `rustup` shim: the rustup commands that ask which toolchain applies
//! and where it is, answered from the store on a machine without rustup.
//!
//! Tools that build against one toolchain, such as `cargo-dylint`, run
//! these rather than read a toolchain file themselves. With rustup
//! installed, the shim runs it instead.

use super::{
    Candidate,
    ShimInvocation,
    run_program::exec_program,
    rust_toolchain::{
        RUSTUP,
        RustSelection,
        ToolchainOverride,
        find_rust_candidate,
        global_toolchain,
        installed_rustup,
        prepare_named_toolchain,
        run_rust_toolchain,
        toolchain_override,
    },
    trust::is_trusted,
};
use clap::{
    Parser,
    Subcommand,
};
use miette::{
    IntoDiagnostic,
    miette,
};
use pnpm_config::ShimPolicy;
use pnpm_rust_toolchain::{
    InstalledToolchain,
    Profile,
    ToolchainRequest,
    find_toolchain_file,
    parse_toolchain_name,
    rustup_settings_file,
    toolchain_name,
};
use std::{
    ffi::OsString,
    path::Path,
};

/// The rustup commands pnpm answers on a machine without rustup.
#[derive(Debug, Parser)]
#[command(name = "rustup", disable_help_subcommand = true)]
struct RustupArgs {
    #[command(subcommand)]
    command: RustupCommand,
}

#[derive(Debug, Subcommand)]
enum RustupCommand {
    /// Print the path of a tool of a toolchain.
    Which {
        /// The toolchain to look in. Defaults to the active one.
        #[arg(long)]
        toolchain: Option<String>,
        command: String,
    },
    /// Show what applies in the current directory.
    Show {
        #[command(subcommand)]
        command: ShowCommand,
    },
    /// Run a tool of a toolchain.
    Run {
        /// Accepted for rustup's sake. A toolchain is always installed.
        #[arg(long)]
        install: bool,
        toolchain: String,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<OsString>,
    },
    /// Install toolchains.
    Toolchain {
        #[command(subcommand)]
        command: ToolchainCommand,
    },
    /// Add components to a toolchain.
    Component {
        #[command(subcommand)]
        command: ComponentCommand,
    },
    /// Add the standard library of other targets to a toolchain.
    Target {
        #[command(subcommand)]
        command: TargetCommand,
    },
}

#[derive(Debug, Subcommand)]
enum ShowCommand {
    /// Print the name of the active toolchain and why it is active.
    ActiveToolchain,
}

#[derive(Debug, Subcommand)]
enum ToolchainCommand {
    /// Install the toolchains of the given releases.
    Install {
        #[arg(required = true)]
        toolchains: Vec<String>,
        /// `minimal` or `default`.
        #[arg(long)]
        profile: Option<String>,
        #[arg(short, long, value_delimiter = ',')]
        component: Vec<String>,
        #[arg(short, long, value_delimiter = ',')]
        target: Vec<String>,
        /// Accepted for rustup's sake.
        #[arg(long)]
        no_self_update: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ComponentCommand {
    Add {
        /// The toolchain to add to. Defaults to the active one.
        #[arg(long)]
        toolchain: Option<String>,
        #[arg(required = true)]
        components: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
enum TargetCommand {
    Add {
        /// The toolchain to add to. Defaults to the active one.
        #[arg(long)]
        toolchain: Option<String>,
        #[arg(required = true)]
        targets: Vec<String>,
    },
}

/// What a rustup command is answered from.
struct Invocation<'a> {
    shim: &'a ShimInvocation<'a>,
    /// A leading `+<toolchain>` argument.
    plus_toolchain: Option<&'a OsString>,
    policy: ShimPolicy,
    state_dir: &'a Path,
}

pub(super) fn dispatch_rustup(
    shim: &ShimInvocation<'_>,
    args: &[OsString],
    policy: ShimPolicy,
    state_dir: &Path,
) -> i32 {
    if let Some(rustup) = installed_rustup(shim) {
        return exec_program(&rustup, args);
    }
    let (plus_toolchain, args) = match args.split_first() {
        Some((first, rest)) if first.as_encoded_bytes().starts_with(b"+") => (Some(first), rest),
        _ => (None, args),
    };
    let argv = std::iter::once(OsString::from(RUSTUP)).chain(args.iter().cloned());
    let command = match RustupArgs::try_parse_from(argv) {
        Ok(parsed) => parsed.command,
        Err(error) => {
            let _ = error.print();
            if error.use_stderr() {
                pnpm_diagnostics::eprintln!(
                    "\npnpm answers these rustup commands on a machine without rustup. Install rustup for the others.",
                );
            }
            return error.exit_code();
        }
    };
    let invocation = Invocation { shim, plus_toolchain, policy, state_dir };
    invocation
        .run(command)
        .unwrap_or_else(|error| {
            pnpm_diagnostics::eprintln!("pnpm: {error:?}");
            1
        })
}

impl Invocation<'_> {
    fn run(&self, command: RustupCommand) -> miette::Result<i32> {
        match command {
            RustupCommand::Which { toolchain, command } => {
                self.which(toolchain.as_deref(), &command)
            }
            RustupCommand::Show {
                command: ShowCommand::ActiveToolchain,
            } => self.show_active_toolchain(),
            RustupCommand::Run { toolchain, command, .. } => self.run_tool(&toolchain, &command),
            RustupCommand::Toolchain { command } => self.install_toolchains(command),
            RustupCommand::Component {
                command: ComponentCommand::Add { toolchain, components },
            } => {
                let request = self.selected_request(toolchain.as_deref())?;
                self.install(request, &components, &[])
            }
            RustupCommand::Target {
                command: TargetCommand::Add { toolchain, targets },
            } => {
                let request = self.selected_request(toolchain.as_deref())?;
                self.install(request, &[], &targets)
            }
        }
    }

    fn show_active_toolchain(&self) -> miette::Result<i32> {
        let active = self.active_toolchain()?;
        let name = toolchain_name(&active.request.channel)
            .ok_or_else(|| miette!("Rust toolchains are not published for this machine"))?;
        pnpm_diagnostics::println!("{name} ({})", active.reason);
        Ok(0)
    }

    fn run_tool(&self, toolchain: &str, command: &[OsString]) -> miette::Result<i32> {
        let request = release_request(toolchain)?;
        let (tool, args) = command.split_first().expect("clap requires a command");
        let Some(tool) = tool.to_str() else {
            let tool = tool.display();
            return Err(miette!("{tool} is not a tool of a toolchain"));
        };
        Ok(run_rust_toolchain(self.shim, self.state_dir, &request, tool, args))
    }

    fn install_toolchains(&self, command: ToolchainCommand) -> miette::Result<i32> {
        let ToolchainCommand::Install {
            toolchains,
            profile,
            component,
            target,
            ..
        } = command;
        let profile = parse_profile(profile.as_deref())?;
        for toolchain in &toolchains {
            let channel = parse_toolchain_name(toolchain).ok_or_else(|| not_a_release(toolchain))?;
            let request = ToolchainRequest { profile, ..ToolchainRequest::for_channel(channel) };
            self.install(request, &component, &target)?;
        }
        Ok(0)
    }

    fn which(&self, toolchain: Option<&str>, command: &str) -> miette::Result<i32> {
        let request = self.selected_request(toolchain)?;
        let named = prepare_named_toolchain(self.state_dir, &request)?;
        let program = InstalledToolchain { dir: named.link() }.executable(command);
        if !program.is_file() {
            return Err(miette!("Rust {} as installed has no {command}", request.channel));
        }
        pnpm_diagnostics::println!("{}", program.display());
        Ok(0)
    }

    /// Install `request` with `components` and `targets` added.
    fn install(
        &self,
        request: ToolchainRequest,
        components: &[String],
        targets: &[String],
    ) -> miette::Result<i32> {
        let request = request
            .with_components(components.iter().map(String::as_str))
            .map_err(|reason| miette!("{reason}"))?
            .with_targets(targets.iter().map(String::as_str));
        if let Some(target) = targets
            .iter()
            .find(|target| !request.targets.contains(target))
        {
            return Err(miette!("{target} is not a target Rust publishes a standard library for"));
        }
        prepare_named_toolchain(self.state_dir, &request)?;
        Ok(0)
    }

    /// The toolchain `toolchain` names, or the active one.
    fn selected_request(&self, toolchain: Option<&str>) -> miette::Result<ToolchainRequest> {
        match toolchain {
            Some(toolchain) => release_request(toolchain),
            None => Ok(self.active_toolchain()?.request),
        }
    }

    /// The toolchain a tool run here would use, in rustup's order: a
    /// `+<toolchain>` argument, `RUSTUP_TOOLCHAIN`, the nearest toolchain
    /// file, and then the default `pnpm add -g rust` installed.
    fn active_toolchain(&self) -> miette::Result<ActiveToolchain> {
        let cwd = std::env::current_dir().into_diagnostic()?;
        let rustup_toolchain = std::env::var_os("RUSTUP_TOOLCHAIN");
        let plus_toolchain = self.plus_toolchain.map(std::slice::from_ref).unwrap_or_default();
        match toolchain_override(plus_toolchain, rustup_toolchain.as_deref()) {
            Some(ToolchainOverride::Release { channel, selector_args }) => {
                let reason = if selector_args > 0 {
                    "overridden by +toolchain on the command line"
                } else {
                    "overridden by environment variable RUSTUP_TOOLCHAIN"
                };
                let request =
                    ToolchainRequest::for_channel_in(channel, &cwd).map_err(miette::Report::new)?;
                return Ok(ActiveToolchain { request, reason: reason.to_string() });
            }
            Some(ToolchainOverride::Dir(_) | ToolchainOverride::Rustup) => {
                return Err(needs_rustup());
            }
            None => {}
        }
        match find_rust_candidate(&cwd, rustup_settings_file().as_deref()) {
            RustSelection::Managed(candidate) => self.toolchain_of_file(candidate),
            RustSelection::Rustup => Err(needs_rustup()),
            RustSelection::Unpinned => global_toolchain(self.shim.bin_dir)
                .map(|request| ActiveToolchain { request, reason: "default".to_string() })
                .ok_or_else(|| {
                    miette!(
                        r#"No Rust toolchain is active here. Add a rust-toolchain.toml, or install a default one with "pnpm add -g rust"."#
                    )
                }),
        }
    }

    fn toolchain_of_file(&self, candidate: Candidate) -> miette::Result<ActiveToolchain> {
        let trusted = matches!(self.policy, ShimPolicy::Auto | ShimPolicy::Always)
            || is_trusted(&candidate, self.shim.name, self.state_dir);
        let Candidate::RustToolchain { project_dir, request, .. } = candidate else {
            unreachable!("a toolchain file names a Rust toolchain");
        };
        if !trusted {
            let project_dir = project_dir.display();
            return Err(miette!("The toolchain file in {project_dir} is not trusted"));
        }
        let file = find_toolchain_file(&project_dir, &project_dir).unwrap_or(project_dir);
        Ok(ActiveToolchain { request, reason: format!("overridden by '{}'", file.display()) })
    }
}

/// The toolchain that applies, and rustup's words for why.
struct ActiveToolchain {
    request: ToolchainRequest,
    reason: String,
}

/// The request for the release `toolchain` names, as a `+<toolchain>`
/// argument to a tool selects it.
fn release_request(toolchain: &str) -> miette::Result<ToolchainRequest> {
    let channel = parse_toolchain_name(toolchain).ok_or_else(|| not_a_release(toolchain))?;
    let cwd = std::env::current_dir().into_diagnostic()?;
    ToolchainRequest::for_channel_in(channel, &cwd).map_err(miette::Report::new)
}

fn parse_profile(profile: Option<&str>) -> miette::Result<Profile> {
    match profile {
        None | Some("default") => Ok(Profile::Default),
        Some("minimal") => Ok(Profile::Minimal),
        Some(other) => Err(miette!("pnpm does not install the {other} profile")),
    }
}

fn not_a_release(toolchain: &str) -> miette::Report {
    miette!("{toolchain} is not a Rust release for this machine. Install rustup to use it.")
}

fn needs_rustup() -> miette::Report {
    miette!(
        "The toolchain that applies here is one only rustup resolves. Install rustup to use it."
    )
}
