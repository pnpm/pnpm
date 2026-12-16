use super::{
    CliArgs,
    CliCommand,
    CommandFactory,
    DefaultWorkspaceScope,
    Diagnostic,
    Display,
    Error,
    ErrorKind,
    Pipe,
    ReporterType,
};

use crate::{
    cli_args::reporter::ReporterFlags,
    config_overrides::{
        ConfigOverrides,
        GlobalConflict,
    },
};
use std::path::{
    Path,
    PathBuf,
};

/// Error type of [`CliArgs::apply_workspace_root`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum WorkspaceRootError {
    #[display("--workspace-root may not be used with --global")]
    #[diagnostic(code(ERR_PNPM_OPTIONS_CONFLICT))]
    GlobalConflict,

    #[display("--workspace-root may only be used inside a workspace")]
    #[diagnostic(code(ERR_PNPM_NOT_IN_WORKSPACE))]
    NotInWorkspace,

    #[diagnostic(transparent)]
    FindWorkspaceDir(#[error(source)] pnpm_workspace::FindWorkspaceDirError),
}

impl CliArgs {
    pub(crate) fn reporter_flags(&self) -> ReporterFlags {
        ReporterFlags {
            reporter: self.output.presentation.reporter,
            loglevel: self.output.presentation.loglevel,
        }
    }

    pub(crate) fn effective_reporter(&self) -> ReporterType {
        self.effective_reporter_with_config(None, None)
    }

    pub(crate) fn effective_reporter_with_config(
        &self,
        config_loglevel: Option<pnpm_config::LogLevel>,
        config_reporter: Option<pnpm_config::ReporterType>,
    ) -> ReporterType {
        self.reporter_flags().resolve(config_loglevel, config_reporter)
    }

    /// Reject the command-line settings a `--global` command cannot honour.
    /// The `config` commands read `--global` as `--location=global`, so
    /// pnpm does not check them.
    pub(crate) fn check_global_conflicts(
        &self,
        config_overrides: &ConfigOverrides,
    ) -> Result<(), GlobalConflict> {
        match self.command {
            CliCommand::Config(_) | CliCommand::Get(_) | CliCommand::Set(_) => Ok(()),
            _ if self.command.is_global() => config_overrides.check_global_conflicts(),
            _ => Ok(()),
        }
    }

    pub fn validate_command_scoped_global_options(&self) -> Result<(), clap::Error> {
        if matches!(&self.command, CliCommand::Add(args) if args.save.hidden_ambiguous_t) {
            return Err(Self::ambiguous_add_short_option_error());
        }
        if self.workspace.ordering.resume_from.is_some() {
            self.validate_run_scoped_global_option("--resume-from")?;
        }
        if self.workspace.execution.report_summary {
            self.validate_report_summary_global_option()?;
        }
        if self.workspace.execution.no_bail {
            self.validate_no_bail_global_option()?;
        }
        if self.workspace.execution.if_present {
            self.validate_if_present_top_level_option()?;
        }
        if self.workspace.ordering.parallel {
            self.validate_parallel_global_option()?;
        }
        if self.workspace.execution.sequential {
            self.validate_sequential_top_level_option()?;
        }
        if self.output.lifecycle.hide_prefix {
            self.validate_run_scoped_global_option("--reporter-hide-prefix")?;
        }
        if self.output.lifecycle.no_hide_prefix {
            self.validate_run_scoped_global_option("--no-reporter-hide-prefix")?;
        }
        Ok(())
    }

    /// Promote the command to recursive mode when a `--filter` /
    /// `--filter-prod` selector is present, even without an explicit
    /// `-r` / `--recursive`.
    ///
    /// Setting `recursive = true` whenever a filter is given applies
    /// CLI-wide rather than being special-cased per command. Call once on
    /// the parsed args before dispatch; both the install fast-path bail
    /// and [`Self::run`] then observe the promoted flag.
    pub fn promote_recursive_for_filter(&mut self) {
        if !self.workspace.selection.filter.is_empty()
            || !self.workspace.selection.filter_prod.is_empty()
        {
            self.workspace.recursive = true;
        }
    }

    /// Apply the recursive-run settings represented by pnpm's
    /// `--parallel` shorthand.
    pub fn apply_parallel_run_options(&mut self) {
        if self.workspace.ordering.parallel {
            self.workspace.recursive = true;
            self.workspace.ordering.no_sort = true;
            self.output.lifecycle.stream = true;
        }
    }

    /// Resolve a `--dir` the command line did not give to pnpm's local
    /// prefix: the nearest ancestor of the process cwd that holds a
    /// project. pnpm's `config.dir` is that prefix, so a command run from
    /// a plain subdirectory of a project acts on the project rather than
    /// on the subdirectory. Which manifests count as a project depends on
    /// the command; see [`CliCommand::acts_on_the_npm_project`]. Call
    /// before anything reads `--dir`.
    ///
    /// A cwd that cannot be read leaves `--dir` at its default, which the
    /// canonicalization in [`Self::run`] then reports on.
    pub fn apply_local_prefix(&mut self) -> miette::Result<()> {
        if self.paths.dir_from_command_line {
            return Ok(());
        }
        let Ok(cwd) = std::env::current_dir() else {
            return Ok(());
        };
        self.paths.dir = if self.command.acts_on_the_npm_project() {
            super::super::prefix::find_npm_local_prefix(&cwd)?
        } else {
            super::super::prefix::find_local_prefix(&cwd)?
        };
        Ok(())
    }

    /// Apply `--workspace-root` / `-w`: point `--dir` at the workspace
    /// root so the command runs on the root project. Call after
    /// [`Self::promote_recursive_for_filter`] and before anything reads
    /// `--dir`, matching where pnpm's CLI parser applies it.
    ///
    /// The `--dir` resolution mirrors pnpm's `findWorkspaceDir`: real path
    /// first, because a case-insensitive filesystem otherwise finds the
    /// root under one spelling and the members under another; then a
    /// lexical fallback, so an unresolvable `--dir` is not fatal.
    ///
    /// The fallback resolves `..` itself rather than leaving the components
    /// in place. [`pnpm_workspace::find_workspace_dir`] walks ancestors
    /// lexically, so a `--dir` that climbs out of the workspace and lands
    /// on a directory that does not exist (`../../elsewhere`) would
    /// otherwise walk right back up through its own `..` components and
    /// select the workspace the user pointed away from.
    pub fn apply_workspace_root(&mut self) -> Result<(), WorkspaceRootError> {
        if !self.workspace.selection.workspace_root {
            return Ok(());
        }
        if self.command.is_global() {
            return Err(WorkspaceRootError::GlobalConflict);
        }
        self.paths.dir = find_workspace_root_dir(&self.paths.dir)?;
        // pnpm's parser writes the workspace root into `cliOptions.dir`, so
        // `-w` also decides where `init` scaffolds.
        self.paths.dir_from_command_line = true;
        Ok(())
    }

    /// A read of the global config takes no settings from a workspace, not
    /// even one named by `PNPM_CONFIG_WORKSPACE_DIR`.
    pub fn ignore_workspace_for_global_config_read(&mut self) {
        if self.command.reads_global_config() {
            self.paths.ignore_workspace = true;
        }
    }

    /// Promote commands marked recursive-by-default by pnpm when they run
    /// inside a workspace.
    pub fn promote_recursive_by_default(&mut self) {
        let dir = resolve_real_dir(&self.paths.dir);
        // `--ignore-workspace` runs the project standalone, so there is no
        // workspace to be recursive over: promoting anyway makes the
        // selection discover the project's own subdirectories as if they
        // were workspace projects.
        if !self.workspace.recursive
            && !self.paths.ignore_workspace
            && !self.command.is_global()
            && self.command.recursive_by_default()
            && let Ok(Some(workspace_dir)) = pnpm_workspace::find_workspace_dir(&dir)
        {
            if dir != resolve_real_dir(&workspace_dir) {
                match self.command {
                    CliCommand::List(_) | CliCommand::Ll(_) => return,
                    CliCommand::Why(_) => {
                        self.workspace.default_scope =
                            DefaultWorkspaceScope::CurrentProjectAndDependencies;
                    }
                    _ => {}
                }
            }
            self.workspace.recursive = true;
        }
    }

    /// `restart` also runs scripts and accepts its own `--if-present`,
    /// so the top-level spelling is valid for it too, unlike the
    /// recursive-only flags, which `restart` rejects. `exec` is the
    /// reverse: it takes the recursive-only flags but runs arbitrary
    /// commands rather than scripts, so pnpm rejects `--if-present`
    /// for it and pacquet must too.
    fn validate_if_present_top_level_option(&self) -> Result<(), clap::Error> {
        match self.command {
            CliCommand::Restart(_) => Ok(()),
            CliCommand::Exec(_) => Err(Self::unexpected_argument_error("--if-present")),
            _ => self.validate_run_scoped_global_option("--if-present"),
        }
    }

    fn validate_sequential_top_level_option(&self) -> Result<(), clap::Error> {
        if matches!(self.command, CliCommand::Run(_) | CliCommand::External(_)) {
            return Ok(());
        }
        Err(Self::unexpected_argument_error("--sequential"))
    }

    fn validate_run_scoped_global_option(&self, option: &str) -> Result<(), clap::Error> {
        if matches!(
            self.command,
            CliCommand::Run(_)
                | CliCommand::Exec(_)
                | CliCommand::External(_)
                | CliCommand::Test(_)
                | CliCommand::Start(_)
                | CliCommand::Stop(_),
        ) {
            return Ok(());
        }
        Err(Self::unexpected_argument_error(option))
    }

    fn unexpected_argument_error(option: &str) -> clap::Error {
        Self::command()
            .error(ErrorKind::UnknownArgument, format!("unexpected argument '{option}' found"))
    }

    fn ambiguous_add_short_option_error() -> clap::Error {
        Self::command()
            .error(
                ErrorKind::UnknownArgument,
                "short option '-T' is ambiguous, use '--save-types' or '--tilde'",
            )
    }

    fn validate_report_summary_global_option(&self) -> Result<(), clap::Error> {
        if matches!(self.command, CliCommand::Publish(_) | CliCommand::Stage(_)) {
            return Ok(());
        }
        self.validate_run_scoped_global_option("--report-summary")
    }

    fn validate_no_bail_global_option(&self) -> Result<(), clap::Error> {
        if matches!(
            self.command,
            CliCommand::Rebuild(_) | CliCommand::Rb(_) | CliCommand::InstallTest(_),
        ) {
            return Ok(());
        }
        self.validate_run_scoped_global_option("--no-bail")
    }

    fn validate_parallel_global_option(&self) -> Result<(), clap::Error> {
        if matches!(
            self.command,
            CliCommand::Run(_)
                | CliCommand::Exec(_)
                | CliCommand::External(_)
                | CliCommand::Test(_)
                | CliCommand::Start(_)
                | CliCommand::Stop(_),
        ) {
            return Ok(());
        }
        Err(Self::unexpected_argument_error("--parallel"))
    }
}

impl super::CliNetworkArgs {
    pub(crate) fn apply(&self, config: &mut pnpm_config::Config) {
        config.apply_proxy_cli_overrides(
            self.https_proxy.as_deref(),
            self.http_proxy.as_deref(),
            self.no_proxy.as_deref(),
        );
        if let Some(https_proxy) = &self.https_proxy {
            config.cli_settings.insert("httpsProxy".to_string());
            push_cli_token(config, "https-proxy", https_proxy.clone());
        }
        if let Some(http_proxy) = &self.http_proxy {
            config.cli_settings.insert("httpProxy".to_string());
            push_cli_token(config, "http-proxy", http_proxy.clone());
        }
        if let Some(no_proxy) = &self.no_proxy {
            config.cli_settings.insert("noProxy".to_string());
            config.cli_settings.insert("noproxy".to_string());
            push_cli_token(config, "no-proxy", no_proxy.clone());
        }
        if let Some(registry) = self.registry.as_deref() {
            push_cli_token(config, "registry", registry.to_owned());
        }
    }
}

pub(in crate::cli_args) fn push_cli_token(
    config: &mut pnpm_config::Config,
    key: &str,
    value: String,
) {
    config.cli.npmrc_tokens.retain(|(existing, _)| {
        let normalized = pnpm_config::naming_cases::to_kebab_case(existing);
        normalized != key && !(key == "no-proxy" && normalized == "noproxy")
    });
    config.cli.npmrc_tokens.push((key.to_string(), value));
}

pub(crate) fn find_workspace_root_dir(dir: &Path) -> Result<PathBuf, WorkspaceRootError> {
    pnpm_workspace::find_workspace_dir(&resolve_real_dir(dir))
        .map_err(WorkspaceRootError::FindWorkspaceDir)?
        .ok_or(WorkspaceRootError::NotInWorkspace)
}

fn resolve_real_dir(dir: &Path) -> PathBuf {
    pnpm_fs::canonicalize_preserving_mapped_drive(dir)
        .or_else(|_| std::path::absolute(dir))
        .unwrap_or_else(|_| dir.to_path_buf())
        .pipe_deref(pnpm_fs::lexical_normalize)
}
