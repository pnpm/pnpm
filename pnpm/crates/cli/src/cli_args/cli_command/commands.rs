use super::super::{
    access::AccessArgs,
    add::AddArgs,
    approve_builds::ApproveBuildsArgs,
    audit::AuditArgs,
    bin::BinArgs,
    bugs::BugsArgs,
    cache::CacheCommand,
    cat_file::CatFileArgs,
    cat_index::CatIndexArgs,
    catalog::CatalogArgs,
    change::ChangeArgs,
    ci::CiArgs,
    clean::CleanArgs,
    completion::{
        CompletionArgs,
        CompletionServerArgs,
    },
    config::{
        ConfigArgs,
        ConfigGetAliasArgs,
        ConfigSetAliasArgs,
    },
    create::CreateArgs,
    dedupe::DedupeArgs,
    deploy::DeployArgs,
    deprecate::DeprecateArgs,
    dist_tag::DistTagArgs,
    dlx::DlxArgs,
    docs::DocsArgs,
    doctor::DoctorArgs,
    edit::EditArgs,
    env::EnvArgs,
    exec::ExecArgs,
    fetch::FetchArgs,
    find_hash::FindHashArgs,
    fund::FundArgs,
    ignored_builds::IgnoredBuildsArgs,
    import::ImportArgs,
    init::InitArgs,
    install::InstallCommandArgs,
    install_test::InstallTestArgs,
    lane::LaneArgs,
    licenses::LicensesArgs,
    link::LinkArgs,
    list::ListArgs,
    login::LoginArgs,
    logout::LogoutArgs,
    outdated::OutdatedArgs,
    owner::OwnerArgs,
    pack::PackArgs,
    pack_app::PackAppArgs,
    patch::PatchArgs,
    patch_commit::PatchCommitArgs,
    patch_remove::PatchRemoveArgs,
    peers::PeersArgs,
    permissions::{
        ApproveArgs,
        PermissionsArgs,
        PermissionsCommand,
    },
    ping::PingArgs,
    pipeline::PipelineArgs,
    pkg::PkgArgs,
    prefix::PrefixArgs,
    profile::ProfileArgs,
    prune::PruneArgs,
    publish::PublishArgs,
    rebuild::RebuildArgs,
    remove::RemoveArgs,
    repo::RepoArgs,
    restart::RestartArgs,
    root::RootArgs,
    run::RunArgs,
    runtime::RuntimeArgs,
    sbom::SbomArgs,
    script_shortcut::ScriptShortcutArgs,
    search::SearchArgs,
    self_update::SelfUpdateArgs,
    set_script::SetScriptArgs,
    setup::SetupArgs,
    shim::ShimArgs,
    stage::StageArgs,
    star::StarArgs,
    stars::StarsArgs,
    store::StoreCommand,
    tasks::TasksArgs,
    team::TeamArgs,
    token::TokenArgs,
    undeprecate::UndeprecateArgs,
    unlink::UnlinkArgs,
    unpublish::UnpublishArgs,
    unstar::UnstarArgs,
    update::UpdateArgs,
    version::VersionArgs,
    view::ViewArgs,
    whoami::WhoamiArgs,
    why::WhyArgs,
    with::WithArgs,
};
use clap::Subcommand;
use pnpm_default_reporter::SummaryScope;

#[derive(Debug, strum::IntoStaticStr, Subcommand)]
#[strum(serialize_all = "kebab-case")]
pub enum CliCommand {
    /// Manage package access and visibility on the registry.
    Access(AccessArgs),
    /// Initialize a package.json
    Init(InitArgs),
    /// Concurrently runs a command in all subdirectory projects.
    #[clap(visible_aliases = ["multi", "m"])]
    Recursive,
    /// Add a package
    Add(AddArgs),
    /// Opens an installed package's folder in the default text editor.
    Edit(EditArgs),
    /// Install packages
    #[clap(visible_alias = "i")]
    Install(InstallCommandArgs),
    /// Runs a `pnpm install` followed immediately by a `pnpm test`. Accepts the same arguments as `pnpm install`, plus `--no-bail` to continue running workspace tests after a failure.
    #[clap(name = "install-test", visible_alias = "it")]
    InstallTest(InstallTestArgs),
    /// Update packages to their newest version based on the specified range
    #[clap(visible_aliases = ["up", "upgrade"])]
    Update(UpdateArgs),
    /// Check for outdated package and GitHub Actions dependencies
    Outdated(OutdatedArgs),
    /// Checks for known security issues with the installed packages.
    Audit(AuditArgs),
    /// Record a change intent: which packages a change affects, the bump
    /// type for each, and a summary that becomes the changelog entry.
    Change(ChangeArgs),
    /// Apply the pending change intents (`pnpm version -r`).
    Version(VersionArgs),
    /// Manage per-package release lanes.
    Lane(LaneArgs),
    /// Opens the bug tracker URL of a package in the default browser.
    #[clap(visible_alias = "issues")]
    Bugs(BugsArgs),
    /// List installed packages.
    #[clap(visible_alias = "ls")]
    List(ListArgs),
    /// List installed packages in long format.
    #[clap(visible_alias = "la")]
    Ll(ListArgs),
    /// Check the licenses of the installed packages.
    #[clap(visible_aliases = ["licences"])]
    Licenses(LicensesArgs),
    /// Retrieve the funding information of the installed packages.
    Fund(FundArgs),
    /// Shows the packages that depend on `pkg`
    Why(WhyArgs),
    /// View registry information about a package.
    #[clap(visible_aliases = ["info", "show", "v"])]
    View(ViewArgs),
    /// Generate a Software Bill of Materials (SBOM).
    Sbom(SbomArgs),
    /// Displays your pnpm username.
    Whoami(WhoamiArgs),
    /// Deprecates a version of a package in the registry.
    Deprecate(DeprecateArgs),
    /// Removes deprecation from a version of a package in the registry. Only works on already deprecated versions.
    Undeprecate(UndeprecateArgs),
    /// Removes a package from the registry.
    Unpublish(UnpublishArgs),
    /// Marks a package as a favorite.
    Star(StarArgs),
    /// Unmarks a package as a favorite.
    Unstar(UnstarArgs),
    /// Lists all packages starred by a specific user.
    Stars(StarsArgs),
    /// Manage a package's distribution tags.
    #[clap(name = "dist-tag", visible_alias = "dist-tags")]
    DistTag(DistTagArgs),
    /// Test connectivity to the configured registry.
    Ping(PingArgs),
    /// Run diagnostics on the pnpm installation and environment.
    Doctor(DoctorArgs),
    /// Search for packages in the registry.
    #[clap(visible_aliases = ["s", "se", "find"])]
    Search(SearchArgs),
    /// Rebuild a package.
    Rebuild(RebuildArgs),
    // A variant of its own rather than a `visible_alias` of `rebuild`,
    // because the script that overrides a built-in command is looked up
    // under the name that was typed.
    /// Rebuild a package.
    ///
    /// An `rb` script in `package.json` replaces this command, the way a
    /// `rebuild` script replaces `pnpm rebuild`. Run `pnpm pm rb` for the
    /// built-in command regardless.
    #[clap(name = "rb")]
    Rb(RebuildArgs),
    /// Create a tarball from a package.
    ///
    /// Use --silent to suppress the tarball contents and summary.
    /// With --json, lifecycle output and the final JSON result remain visible.
    Pack(PackArgs),
    /// Publish a package to the registry
    Publish(PublishArgs),
    /// Stage packages for publishing, deferring proof-of-presence (2FA) to a
    /// later point in time.
    Stage(StageArgs),
    /// Removes packages from `node_modules` and from the project's `package.json`.
    // Unlike npm, pnpm does not treat "r" as an alias of "remove" to avoid
    // confusion with "run" and "recursive".
    #[clap(visible_aliases = ["uninstall", "rm", "un", "uni"])]
    Remove(RemoveArgs),
    /// Prepare a package for patching.
    Patch(PatchArgs),
    /// Generate a patch out of a directory.
    #[clap(name = "patch-commit")]
    PatchCommit(PatchCommitArgs),
    /// Remove existing patch files.
    #[clap(name = "patch-remove")]
    PatchRemove(PatchRemoveArgs),
    /// Checks for unmet or missing peer dependency issues.
    #[clap(name = "peers")]
    Peers(PeersArgs),
    /// Set a script in package.json
    #[clap(visible_alias = "ss")]
    SetScript(SetScriptArgs),
    /// Runs a package's "test" script, if one was provided.
    #[clap(visible_aliases = ["t", "tst"])]
    Test(ScriptShortcutArgs),
    /// Runs a defined package script.
    #[clap(visible_alias = "run-script")]
    Run(RunArgs),
    /// Inspect tasks in concurrency groups.
    /// A same-named script takes precedence. Use `pnpm pm tasks` to force the built-in.
    Tasks(TasksArgs),
    /// Runs a named pipeline of workspace tasks the way a CI run would:
    /// a frozen install, affected-since-base selection, the task graph in
    /// dependency order without bailing, and cached task results restored
    /// instead of re-run.
    Pipeline(PipelineArgs),
    /// Run a shell command in the context of a project.
    Exec(ExecArgs),
    /// Run a package in a temporary environment.
    #[clap(version = pnpm_config::PNPM_VERSION, disable_version_flag = true)]
    Dlx(DlxArgs),
    /// Creates a project from a `create-*` starter kit.
    Create(CreateArgs),
    /// Print shell completion code to stdout.
    Completion(CompletionArgs),
    /// Dynamic completion endpoint used by generated shell scripts.
    #[clap(name = "completion-server", hide = true)]
    CompletionServer(CompletionServerArgs),
    /// Runs an arbitrary command specified in the package's start property of its scripts object.
    Start(ScriptShortcutArgs),
    /// Runs a package's "stop" script, if one was provided.
    Stop(ScriptShortcutArgs),
    /// Restarts a package. Runs "stop", "restart" (if present), and "start"
    /// scripts, and associated pre- and post- scripts.
    Restart(RestartArgs),
    /// Lists the packages that include the file with the specified hash.
    FindHash(FindHashArgs),
    /// Manage runtimes.
    #[clap(visible_alias = "rt")]
    Runtime(RuntimeArgs),
    /// Manage Node.js versions. Deprecated in favour of `pnpm runtime`.
    Env(EnvArgs),
    /// Manage context-aware shims for packages that are not installed
    /// globally, so a project decides which version runs.
    Shim(ShimArgs),
    /// Print the directory where pnpm will install executables.
    Bin(BinArgs),
    /// Safely remove `node_modules` directories from the current project
    /// (or every workspace project) without following NTFS junctions into
    /// their targets. A `clean` script in `package.json` overrides
    /// the built-in command.
    Clean(CleanArgs),
    /// Alias of `clean`: same behavior, except a `purge` script
    /// (not a `clean` script) overrides it when present.
    #[clap(name = "purge")]
    Purge(CleanArgs),
    /// Runs clean then install with a frozen lockfile.
    #[clap(visible_aliases = ["clean-install", "ic", "install-clean"])]
    Ci(CiArgs),
    /// Print the effective `node_modules` directory.
    Root(RootArgs),
    /// Print the current package prefix.
    Prefix(PrefixArgs),
    /// Manage the pnpm configuration files.
    #[clap(visible_alias = "c")]
    Config(ConfigArgs),
    /// Print the config value at the provided property path, such as
    /// `nodeVersion` or `catalog.react`. Shorthand for `pnpm config get`.
    Get(ConfigGetAliasArgs),
    /// Set the config key to the value provided. Shorthand for
    /// `pnpm config set`.
    Set(ConfigSetAliasArgs),
    /// Manages your package.json.
    Pkg(PkgArgs),
    /// Pack a `CommonJS` entry file into a standalone executable for one or more target platforms.
    #[clap(name = "pack-app")]
    PackApp(PackAppArgs),
    /// Managing the package store.
    #[clap(subcommand)]
    Store(StoreCommand),
    /// Inspect and manage the metadata cache.
    #[clap(subcommand)]
    Cache(CacheCommand),
    /// Manage the catalogs of the workspace.
    Catalog(CatalogArgs),
    /// Prints the contents of a file based on the hash value stored in the index file.
    CatFile(CatFileArgs),
    /// Prints the index file of a specific package from the store.
    CatIndex(CatIndexArgs),
    /// List the denied builds and the builds awaiting approval. Same as `pnpm
    /// permissions list --capability=build --status=denied,pending`.
    IgnoredBuilds(IgnoredBuildsArgs),
    /// Approve or deny the build scripts of dependencies. Same as `pnpm
    /// permissions approve --capability=build`.
    ApproveBuilds(ApproveBuildsArgs),
    /// Review what dependencies may do: run build scripts and provide agent
    /// skills.
    Permissions(PermissionsArgs),
    /// Approve or deny what dependencies may do. Same as `pnpm permissions
    /// approve`.
    Approve(ApproveArgs),
    /// Links a local package as a dependency
    #[clap(visible_aliases = ["ln"])]
    Link(LinkArgs),
    /// Generates a pnpm-lock.yaml from an external lockfile
    Import(ImportArgs),
    /// Deduplicate packages in the lockfile
    Dedupe(DedupeArgs),
    /// Deploy a package from a workspace
    Deploy(DeployArgs),
    /// Remove extraneous packages
    Prune(PruneArgs),
    /// Fetch packages from the lockfile into the virtual store
    Fetch(FetchArgs),
    /// Removes links to a local package and reinstalls it
    #[clap(visible_aliases = ["dislink"])]
    Unlink(UnlinkArgs),
    /// Opens the documentation of a package in the browser.
    #[clap(visible_alias = "home")]
    Docs(DocsArgs),
    /// Prints the URL of a package's repository and opens it in the browser.
    Repo(RepoArgs),
    /// Updates pnpm to the latest version (or the one specified)
    SelfUpdate(SelfUpdateArgs),
    /// Sets up pnpm
    Setup(SetupArgs),
    /// Log in to an npm registry.
    #[clap(visible_alias = "adduser")]
    Login(LoginArgs),
    /// Manage organization teams and team memberships.
    Team(TeamArgs),
    /// Manage package owners on the registry.
    #[clap(visible_alias = "owners")]
    Owner(OwnerArgs),
    /// Log out of an npm registry.
    Logout(LogoutArgs),
    /// Runs pnpm at a specific version (or the currently running one) for a
    /// single invocation, ignoring the "packageManager" and
    /// "devEngines.packageManager" fields of the project's manifest.
    With(WithArgs),
    /// Change settings on your registry profile.
    Profile(ProfileArgs),
    /// Manage authentication tokens on the registry.
    Token(TokenArgs),
    #[clap(external_subcommand)]
    External(Vec<String>),
}

impl CliCommand {
    /// The name npm reports for the running command in the `npm_command`
    /// environment variable. Running a script (`pnpm run`, the `test`,
    /// `start` and `stop` shortcuts, and a bare `pnpm <script>`) reports
    /// `run-script`; everything else reports the command's own name, with the
    /// variants that spell an alias reporting the name the command is
    /// registered under.
    pub(crate) fn npm_command_name(&self) -> &'static str {
        match self {
            CliCommand::Run(_)
            | CliCommand::Test(_)
            | CliCommand::Start(_)
            | CliCommand::Stop(_)
            | CliCommand::External(_) => "run-script",
            CliCommand::Ll(_) => "list",
            CliCommand::Rb(_) => "rebuild",
            CliCommand::Purge(_) => "clean",
            command => command.into(),
        }
    }

    /// Whether this is a `config get` / `config list` scoped to the global
    /// config, in any of its spellings.
    pub(super) fn reads_global_config(&self) -> bool {
        match self {
            CliCommand::Config(args) => args.reads_global_config(),
            CliCommand::Get(args) => args.flags.is_global(),
            _ => false,
        }
    }

    /// Whether `--global` was passed. pnpm parses it as one CLI-wide
    /// option; pacquet declares it per subcommand.
    pub(crate) fn is_global(&self) -> bool {
        match self {
            CliCommand::Add(args) => args.target.global,
            CliCommand::Approve(args) => args.global,
            CliCommand::ApproveBuilds(args) => args.global,
            CliCommand::Bin(args) => args.global,
            CliCommand::Config(args) => args.flags.is_global(),
            CliCommand::Env(args) => args.global,
            CliCommand::Get(args) => args.flags.is_global(),
            CliCommand::Set(args) => args.flags.is_global(),
            CliCommand::List(args) | CliCommand::Ll(args) => args.global,
            CliCommand::Outdated(args) => args.global,
            CliCommand::Peers(args) => args.global,
            CliCommand::Permissions(args) => {
                matches!(&args.command, Some(crate::cli_args::permissions::PermissionsCommand::Approve(args)) if args.global)
            }
            CliCommand::Prefix(args) => args.global,
            CliCommand::Remove(args) => args.global,
            CliCommand::Root(args) => args.global,
            CliCommand::Runtime(args) => args.global,
            CliCommand::Update(args) => args.selection.global,
            CliCommand::Why(args) => args.global,
            _ => false,
        }
    }

    /// Whether the command's only subject is `package.json` or
    /// `node_modules`, so a directory that holds only a `Cargo.toml` or a
    /// `pyproject.toml` is not a project it can act on.
    ///
    /// Such a command resolves `--dir` through
    /// [`super::super::prefix::find_npm_local_prefix`], which walks past a Cargo
    /// or Python package to the npm project around it. The commands that
    /// install or record dependencies keep the wider walk, so
    /// `pnpm add crate:…` still edits the nearest `Cargo.toml`, and so do
    /// the ones that report across ecosystems, `licenses` and `outdated`
    /// among them.
    pub(super) fn acts_on_the_npm_project(&self) -> bool {
        matches!(
            self,
            CliCommand::Bin(_)
                | CliCommand::Clean(_)
                | CliCommand::Edit(_)
                | CliCommand::Exec(_)
                | CliCommand::External(_)
                | CliCommand::Fund(_)
                | CliCommand::Pkg(_)
                | CliCommand::Purge(_)
                | CliCommand::Restart(_)
                | CliCommand::Root(_)
                | CliCommand::Run(_)
                | CliCommand::SetScript(_)
                | CliCommand::Start(_)
                | CliCommand::Stop(_)
                | CliCommand::Tasks(_)
                | CliCommand::Test(_),
        )
    }

    pub(in super::super) fn recursive_by_default(&self) -> bool {
        matches!(
            self,
            CliCommand::Install(_)
                | CliCommand::Dedupe(_)
                | CliCommand::Prune(_)
                | CliCommand::InstallTest(_)
                | CliCommand::Import(_)
                | CliCommand::List(_)
                | CliCommand::Ll(_)
                | CliCommand::Why(_)
                | CliCommand::Peers(_)
                | CliCommand::Permissions(PermissionsArgs {
                    command: Some(PermissionsCommand::Check),
                })
                | CliCommand::Ci(_),
        )
    }

    /// Whether `recursiveInstall: false` narrows a run without selectors to
    /// the active project and its workspace dependencies. `permissions check`
    /// gates everything that is installed, however it was installed.
    pub(in super::super) fn follows_recursive_install(&self) -> bool {
        self.recursive_by_default() && !matches!(self, CliCommand::Permissions(_))
    }

    /// Whether this run prints the `Scope:` line naming the workspace
    /// projects it selected. pnpm gates this on two things at once: the
    /// command must be one of the few that report scope, and the run must
    /// be workspace-wide; either asked for with `-r` / `--filter`, or
    /// because the command is workspace-wide by nature (`install`, `prune`).
    pub(crate) fn reports_scope(&self, recursive: bool) -> bool {
        let reports_scope = matches!(
            self,
            CliCommand::Install(_)
                | CliCommand::Link(_)
                | CliCommand::Prune(_)
                | CliCommand::Rebuild(_)
                | CliCommand::Rb(_)
                | CliCommand::Remove(_)
                | CliCommand::Unlink(_)
                | CliCommand::Update(_)
                | CliCommand::Run(_)
                | CliCommand::Test(_),
        );
        reports_scope
            && (recursive || matches!(self, CliCommand::Install(_) | CliCommand::Prune(_)))
    }

    /// Whether reporter output (warnings, progress) goes to stderr so this
    /// command's stdout stays a clean, machine-readable value. Covers pnpm's
    /// `COMMANDS_WITH_STDERR_REPORTER` plus invocations that select JSON or
    /// parseable output.
    pub(crate) fn uses_stderr_reporter(&self) -> bool {
        matches!(
            self,
            CliCommand::Dlx(_)
                | CliCommand::Create(_)
                | CliCommand::Config(_)
                | CliCommand::Get(_)
                | CliCommand::Set(_)
                | CliCommand::Sbom(_)
                | CliCommand::Shim(_)
                | CliCommand::With(_)
                | CliCommand::Store(_)
                | CliCommand::Prefix(_)
                | CliCommand::Root(_)
                | CliCommand::Bin(_),
        ) || self.prints_structured_stdout()
    }

    fn prints_structured_stdout(&self) -> bool {
        self.prints_json_errors()
            || match self {
                CliCommand::Access(args) => args.json,
                CliCommand::Cache(command) => cache_prints_structured_stdout(command),
                CliCommand::CatIndex(_) => true,
                CliCommand::Fund(args) => args.json,
                CliCommand::List(args) | CliCommand::Ll(args) => args.output.parseable,
                CliCommand::Pipeline(args) => args.prints_json_plan(),
                CliCommand::Pkg(args) => pkg_prints_structured_stdout(args),
                CliCommand::Profile(args) => args.json || args.parseable,
                CliCommand::Run(args) => args.dry_run && args.json,
                CliCommand::Search(args) => args.json,
                CliCommand::Team(args) => args.json || args.parseable,
                CliCommand::Token(args) => args.json || args.parseable,
                CliCommand::Version(args) => args.json,
                CliCommand::Why(args) => args.output.parseable,
                _ => false,
            }
    }

    pub(crate) fn prints_json_errors(&self) -> bool {
        match self {
            CliCommand::Add(args) => args.install.preview.json,
            CliCommand::Install(args) => args.json,
            CliCommand::Publish(args) => args.flags.output.json,
            CliCommand::Stage(args) => args.flags.output.json,
            CliCommand::View(args) => args.json,
            CliCommand::Pack(args) => args.json,
            CliCommand::Audit(args) => args.json,
            CliCommand::Doctor(args) => args.json,
            CliCommand::Licenses(args) => args.json,
            CliCommand::List(args) | CliCommand::Ll(args) => args.output.json,
            CliCommand::Outdated(args) => args.uses_json_output(),
            CliCommand::Peers(args) => args.json,
            CliCommand::Permissions(args) => args.lists_json(),
            CliCommand::Why(args) => args.output.json,
            _ => false,
        }
    }

    /// See [`pnpm_default_reporter::set_edits_manifests`].
    /// Whether the command installs dependencies, so its lifecycle scripts
    /// are summarized in the checks footer.
    pub(crate) fn summarizes_scripts(&self) -> bool {
        matches!(
            self,
            CliCommand::Install(_)
                | CliCommand::Add(_)
                | CliCommand::Update(_)
                | CliCommand::Remove(_)
                | CliCommand::Rebuild(_)
                | CliCommand::Rb(_)
                | CliCommand::Link(_)
                | CliCommand::Unlink(_)
                | CliCommand::Prune(_)
                | CliCommand::Dedupe(_)
                | CliCommand::Import(_)
                | CliCommand::Fetch(_)
                | CliCommand::Ci(_)
                | CliCommand::Deploy(_),
        )
    }

    pub(crate) fn edits_manifests(&self) -> bool {
        matches!(self, CliCommand::Add(_) | CliCommand::Remove(_) | CliCommand::Update(_))
    }

    pub(crate) fn default_reporter_summary_scope(&self) -> SummaryScope {
        match self {
            #[expect(
                clippy::match_same_arms,
                reason = "registry commands are named to show they never report on every prefix"
            )]
            CliCommand::Access(_) => SummaryScope::CurrentPrefix,
            CliCommand::Star(_) | CliCommand::Stars(_) | CliCommand::Unstar(_) => {
                SummaryScope::CurrentPrefix
            }
            CliCommand::Add(args) if args.target.global => SummaryScope::AllPrefixes,
            CliCommand::Remove(args) if args.global => SummaryScope::AllPrefixes,
            CliCommand::Runtime(args) if args.global => SummaryScope::AllPrefixes,
            CliCommand::Env(args) if args.global => SummaryScope::AllPrefixes,
            CliCommand::Update(args) if args.selection.global => SummaryScope::AllPrefixes,
            CliCommand::Dlx(_) | CliCommand::Create(_) => SummaryScope::AllPrefixes,
            _ => SummaryScope::CurrentPrefix,
        }
    }
}

fn cache_prints_structured_stdout(command: &CacheCommand) -> bool {
    match command {
        CacheCommand::Path | CacheCommand::View { .. } => true,
        CacheCommand::List { .. }
        | CacheCommand::ListRegistries
        | CacheCommand::Delete { .. }
        | CacheCommand::Prune { .. } => false,
    }
}

fn pkg_prints_structured_stdout(args: &PkgArgs) -> bool {
    match args.command {
        crate::cli_args::pkg::PkgSubcommand::Get(_) => true,
        crate::cli_args::pkg::PkgSubcommand::Set(_)
        | crate::cli_args::pkg::PkgSubcommand::Delete(_)
        | crate::cli_args::pkg::PkgSubcommand::Fix => false,
    }
}
