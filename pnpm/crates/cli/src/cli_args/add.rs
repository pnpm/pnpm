pub(crate) mod allow_build;

pub use arguments::{
    AddIncludeArgs,
    AddInstallArgs,
    AddRequest,
    AddSaveArgs,
    AddTargetArgs,
};

pub(crate) use allow_build::{
    AllowBuildSelector,
    apply_allow_build,
    parse_allow_build_selectors,
};
pub(crate) use execution::{
    AddGroups,
    AddTargets,
    add_package,
    add_packages,
};

mod arguments;

use crate::{
    cargo_manifest::CargoDependencyKind,
    cli_args::{
        install::{
            included_dependency_groups,
            resolve_bool_override,
        },
        recursive,
        reporter::{
            ReporterType,
            reporter_emit,
        },
        supported_architectures::SupportedArchitecturesArgs,
        workspace_option::workspace_link_root,
    },
};
use clap::Args;
use derive_more::{
    Display,
    Error,
};

use miette::{
    Diagnostic,
    IntoDiagnostic,
};
use pnpm_config::Config;
use pnpm_package_manager::{
    SaveRangeStyle,
    build_workspace_packages_map,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PROJECT_MANIFEST_BASENAMES,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
};
use pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency;
use pnpm_resolving_resolver_base::WorkspacePackages;
use std::{
    collections::BTreeMap,
    path::Path,
};

#[derive(Debug, Clone, Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror `pnpm add`'s CLI options")]
pub struct AddDependencyOptions {
    /// Install the specified packages as regular dependencies.
    #[clap(short = 'P', visible_short_alias = 'p', long)]
    save_prod: bool,
    /// Install the specified packages as devDependencies.
    #[clap(short = 'D', visible_short_alias = 'd', long)]
    save_dev: bool,
    /// Install the specified packages as optionalDependencies.
    #[clap(short = 'O', visible_short_alias = 'o', long)]
    save_optional: bool,
    /// Install crate: packages as Cargo build dependencies.
    #[clap(long = "save-build")]
    save_build: bool,
    /// Add the packages to devDependencies as tools, which link only their commands into the project.
    #[clap(
        long = "save-tool",
        conflicts_with_all = ["save_prod", "save_optional", "save_build", "save_peer"],
    )]
    save_tool: bool,
    /// Using --save-peer will add one or more packages to peerDependencies and install them as dev dependencies
    #[clap(long, overrides_with = "no_save_peer")]
    save_peer: bool,
    /// Don't add the packages to peerDependencies, overriding a
    /// `savePeer: true` setting.
    #[clap(long = "no-save-peer", overrides_with = "save_peer")]
    no_save_peer: bool,
}

impl AddDependencyOptions {
    pub(crate) fn python_development(&self) -> miette::Result<bool> {
        if self.save_build || self.save_optional || self.save_peer {
            return Err(miette::miette!(
                "pypi: dependencies do not support --save-build, --save-optional or --save-peer"
            ));
        }
        if self.save_prod && self.save_dev {
            return Err(miette::miette!(
                "pypi: dependencies do not support combining --save-prod and --save-dev"
            ));
        }
        Ok(self.save_dev)
    }

    pub(crate) fn save_build(&self) -> bool {
        self.save_build
    }

    pub(crate) fn save_tool(&self) -> bool {
        self.save_tool
    }

    /// The groups an add with these options saves to, and installs
    /// `included`.
    pub(crate) fn add_groups(
        &self,
        included: Vec<DependencyGroup>,
        save_types: bool,
    ) -> execution::AddGroups<Vec<DependencyGroup>> {
        execution::AddGroups {
            save_target: self.save_target(),
            included: Some(included),
            save_types,
            save_tool: self.save_tool,
        }
    }

    /// `--save-peer` / `--no-save-peer` layered over the `savePeer` setting.
    /// A tool is only a development dependency, so `--save-tool` ignores the
    /// setting.
    fn with_save_peer_setting(self, save_peer: bool) -> Self {
        Self {
            save_peer: !self.save_tool
                && resolve_bool_override(self.save_peer, self.no_save_peer, save_peer),
            ..self
        }
    }

    /// Whether to add entry to `"dependencies"`.
    fn save_prod(&self) -> bool {
        let &AddDependencyOptions {
            save_prod,
            save_dev,
            save_optional,
            save_build,
            save_tool,
            save_peer,
            no_save_peer: _,
        } = self;
        save_prod || (!save_dev && !save_optional && !save_build && !save_tool && !save_peer)
    }

    /// Whether to add entry to `"devDependencies"`.
    fn save_dev(&self) -> bool {
        let &AddDependencyOptions {
            save_prod,
            save_dev,
            save_optional,
            save_build,
            save_tool,
            save_peer,
            no_save_peer: _,
        } = self;
        save_dev || save_tool || (!save_prod && !save_optional && !save_build && save_peer)
    }

    /// Whether to add entry to `"optionalDependencies"`.
    fn save_optional(&self) -> bool {
        self.save_optional
    }

    /// Whether to add entry to `"peerDependencies"`.
    fn save_peer(&self) -> bool {
        self.save_peer
    }

    pub(crate) fn cargo_dependency_kind(
        &self,
        has_node_packages: bool,
    ) -> miette::Result<CargoDependencyKind> {
        if self.save_optional || self.save_peer {
            return Err(miette::miette!(
                "crate: dependencies do not support --save-optional or --save-peer"
            ));
        }
        if self.save_build && has_node_packages {
            return Err(miette::miette!(
                "--save-build cannot be applied to Node.js packages in a mixed add"
            ));
        }
        let selected = [self.save_prod, self.save_dev, self.save_build]
            .into_iter()
            .filter(|selected| *selected)
            .count();
        if selected > 1 {
            return Err(miette::miette!(
                "crate: dependencies can be added to only one dependency table at a time"
            ));
        }
        Ok(if self.save_dev {
            CargoDependencyKind::Development
        } else if self.save_build {
            CargoDependencyKind::Build
        } else {
            CargoDependencyKind::Normal
        })
    }

    /// Convert the `--save-*` flags to an iterator of [`DependencyGroup`]
    /// which selects which target group to save to.
    fn dependency_groups(&self) -> impl Iterator<Item = DependencyGroup> {
        std::iter::empty()
            .chain(self.save_prod().then_some(DependencyGroup::Prod))
            .chain(self.save_dev().then_some(DependencyGroup::Dev))
            .chain(self.save_optional().then_some(DependencyGroup::Optional))
            .chain(self.save_peer().then_some(DependencyGroup::Peer))
    }

    /// The save target for the install layer: `Some` when a `--save-*`
    /// flag names it explicitly, `None` when pnpm infers it per package
    /// (an already-declared dependency is updated in the group it
    /// occupies; a new one lands in `dependencies`).
    pub(crate) fn save_target(&self) -> Option<Vec<DependencyGroup>> {
        let &AddDependencyOptions {
            save_prod,
            save_dev,
            save_optional,
            save_build,
            save_tool,
            save_peer,
            no_save_peer: _,
        } = self;
        (save_prod || save_dev || save_optional || save_build || save_tool || save_peer).then(
            || self.dependency_groups().collect(),
        )
    }
}

#[derive(Debug, Clone, Args)]
pub struct AddArgs {
    /// Names of the packages to add.
    #[clap(required = true)]
    pub package_names: Vec<AddRequest>,
    /// --save-prod, --save-dev, --save-optional, --save-peer
    #[clap(flatten)]
    pub dependency_options: AddDependencyOptions,
    /// `--prod` / `--dev`: which dependency groups end up in `node_modules`.
    #[clap(flatten)]
    pub include: AddIncludeArgs,
    /// `--cpu`, `--os`, and `--libc` filters for which optional dependencies are installed.
    #[clap(flatten)]
    pub supported_architectures: SupportedArchitecturesArgs,
    #[clap(flatten)]
    pub scripts: crate::cli_args::install_options::ScriptExecutionArgs,
    #[clap(flatten)]
    pub save: AddSaveArgs,
    #[clap(flatten)]
    pub target: AddTargetArgs,
    #[clap(flatten)]
    pub install: AddInstallArgs,
}

impl AddArgs {
    /// `cli_dir` is the directory `pnpm add` was invoked from, which differs
    /// from `dir` when that directory has no manifest of its own.
    pub(crate) fn check_workspace_root(
        &self,
        config: &Config,
        dir: &Path,
        cli_dir: &Path,
        reporter: ReporterType,
    ) -> miette::Result<()> {
        if config.recursive
            || config.workspace_root
            || resolve_bool_override(
                self.target.ignore_workspace_root_check,
                self.target.no_ignore_workspace_root_check,
                config.ignore_workspace_root_check,
            )
            || config.workspace_dir.as_deref() != Some(dir)
        {
            return Ok(());
        }
        let patterns = pnpm_workspace::read_workspace_manifest(dir)
            .into_diagnostic()?
            .map(|manifest| pnpm_workspace::workspace_package_patterns(&manifest));
        if is_uninitialized_workspace_project_dir(config, dir, cli_dir, patterns.as_deref())? {
            return Err(AddError::AddingToRootFromUninitializedProject.into());
        }
        if patterns.is_none_or(|patterns| patterns.len() <= 1) {
            return Ok(());
        }
        if config.warn_on_add_to_workspace_root && !self.target.no_ignore_workspace_root_check {
            warn_adding_to_root(reporter);
            return Ok(());
        }
        Err(AddError::AddingToRoot.into())
    }

    pub(crate) fn apply_cli_config(&self, config: &mut Config) {
        self.scripts.apply(config);
        if self.save.types || self.save.no_save_types {
            config.cli_settings.insert("saveTypes".to_string());
        }
        config.save_types =
            resolve_bool_override(self.save.types, self.save.no_save_types, config.save_types);
        self.install.dedupe.apply(config);
        if self.target.ignore_workspace_root_check || self.target.no_ignore_workspace_root_check {
            config.cli_settings.insert("ignoreWorkspaceRootCheck".to_string());
        }
        config.ignore_workspace_root_check = resolve_bool_override(
            self.target.ignore_workspace_root_check,
            self.target.no_ignore_workspace_root_check,
            config.ignore_workspace_root_check,
        );
        if self.install.optional || self.install.no_optional {
            config.cli_settings.insert("optional".to_string());
        }
        config.optional =
            resolve_bool_override(self.install.optional, self.install.no_optional, config.optional);
        config.cli.included_dependency_groups = Some(self.included_groups(config));
        if self.install.force {
            config.cli_settings.insert("force".to_string());
        }
        config.force = self.install.force || config.force;
    }

    /// The dependency groups the install that follows the manifest edit
    /// resolves and materializes. Distinct from
    /// [`AddDependencyOptions::save_target`], which names the manifest
    /// group the added packages are written to.
    fn included_groups(&self, config: &Config) -> Vec<DependencyGroup> {
        included_dependency_groups(self.include.prod, self.include.dev, config.optional).collect()
    }

    /// The `--config` selectors parsed into the `name → specifier` pairs to
    /// record, or `None` when `--config` was not passed.
    ///
    /// Callers must run this *before* [`State::init`](crate::state::State::init): that scaffolds a
    /// `package.json` on disk, so rejecting an invalid selector afterwards
    /// would leave a half-created project behind. A version-less selector
    /// resolves the `latest` tag, matching the default `add` behavior.
    pub(super) fn parse_config_dependencies(
        &self,
    ) -> miette::Result<Option<BTreeMap<String, String>>> {
        if !self.target.config {
            return Ok(None);
        }

        let mut added = BTreeMap::new();
        for package_name in &self.package_names {
            let selector = package_name.selector();
            let parsed = parse_wanted_dependency(selector);
            let Some(name) = parsed.alias else {
                return Err(miette::miette!(
                    "'{selector}' is not a valid package name for a configuration dependency",
                ));
            };
            let specifier = parsed.bare_specifier.unwrap_or_else(|| "latest".to_string());
            added.insert(name, specifier);
        }
        Ok(Some(added))
    }

    /// The style that decides the saved range: `--save-exact` /
    /// `--tilde` / `--save-prefix` layered over the `saveExact` and `savePrefix`
    /// settings, mirroring pnpm's `getRangeSpecStyle`.
    fn range_spec_style(&self, config: &Config) -> SaveRangeStyle {
        let cli_save_prefix = (!self.save.exact)
            .then_some(())
            .and_then(|()| self.save.tilde.then_some("~").or(self.save.prefix.as_deref()));
        if self.save.exact || cli_save_prefix.is_some() {
            return SaveRangeStyle::Requested(RangeSpecStyle::from_save_options(
                self.save.exact,
                cli_save_prefix,
            ));
        }
        SaveRangeStyle::Default(RangeSpecStyle::from_save_options(
            config.save_exact,
            config.save_prefix.as_deref(),
        ))
    }

    /// The workspace packages `--workspace` links the added dependencies
    /// to, indexed by name and version. `Ok(None)` means the flag was not
    /// passed.
    pub(crate) fn workspace_link_targets(
        &self,
        config: &Config,
    ) -> miette::Result<Option<WorkspacePackages>> {
        workspace_link_root(self.target.workspace, config.workspace_dir.as_deref())?
            .map(|workspace_root| {
                recursive::discover_workspace_projects(workspace_root, config)
                    .map(|(projects, _)| {
                        build_workspace_packages_map(Some(&projects)).unwrap_or_default()
                    })
            })
            .transpose()
    }
}

fn warn_adding_to_root(reporter: ReporterType) {
    reporter_emit(reporter)(&LogEvent::Global(GlobalLog {
        level: LogLevel::Warn,
        message: "Adding the dependency to the workspace root. To add it to the root without this warning, use the -w flag (or --workspace-root).".to_string(),
    }));
}

/// The `workspace:` requests `--workspace` resolves in place of the
/// selectors the user typed: `foo` becomes `foo@workspace:*`, `foo@^1`
/// becomes `foo@workspace:^1`, and an explicit `workspace:` range is kept.
///
/// `--workspace` asks to link packages the workspace has, so a selector
/// naming one it does not have is an error rather than a registry
/// fallback.
fn workspace_selectors(
    selectors: &[String],
    workspace_packages: &WorkspacePackages,
) -> Result<Vec<String>, AddError> {
    selectors
        .iter()
        .map(|selector| {
            let parsed = parse_wanted_dependency(selector);
            let Some(name) = parsed.alias else {
                return Err(AddError::NoPkgNameInSpec { selector: selector.clone() });
            };
            if !workspace_packages.contains_key(&name) {
                return Err(AddError::WorkspacePackageNotFound { name });
            }
            Ok(match parsed.bare_specifier {
                None => format!("{name}@workspace:*"),
                Some(range) if range.starts_with("workspace:") => selector.clone(),
                Some(range) => format!("{name}@workspace:{range}"),
            })
        })
        .collect()
}

/// `pnpm add` run from a directory that the workspace patterns select but
/// that has no manifest yet falls back to the workspace root. Such a
/// directory is most likely a package that was not initialized.
fn is_uninitialized_workspace_project_dir(
    config: &Config,
    workspace_dir: &Path,
    cli_dir: &Path,
    patterns: Option<&[String]>,
) -> miette::Result<bool> {
    if cli_dir == workspace_dir
        || PROJECT_MANIFEST_BASENAMES
            .iter()
            .any(|basename| cli_dir.join(basename).exists())
    {
        return Ok(false);
    }
    let opts = pnpm_workspace::FindWorkspaceProjectsOpts {
        patterns: Some(
            patterns
                .map(<[String]>::to_vec)
                .unwrap_or_else(|| vec![".".to_string()]),
        ),
        ignored_directories: config.managed_directories(),
    };
    pnpm_workspace::is_workspace_project_dir(workspace_dir, cli_dir, &opts).into_diagnostic()
}

#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum AddError {
    #[display(
        "Running this command will add the dependency to the workspace root, which might not be what you want - if you really meant it, make it explicit by running this command again with the -w flag (or --workspace-root). If you don't want to see this warning anymore, you may set the ignore-workspace-root-check setting to true."
    )]
    #[diagnostic(code(ERR_PNPM_ADDING_TO_ROOT))]
    AddingToRoot,

    #[display(
        r#"Running this command in a workspace package directory without a package manifest will add the dependency to the workspace root, which might not be what you want. If this directory is meant to be a package, create a package manifest first, for example by running "pnpm init" to generate a package.json. If you really meant it, make it explicit by running this command again with the -w flag (or --workspace-root). If you don't want to see this warning anymore, you may set the ignore-workspace-root-check setting to true."#
    )]
    #[diagnostic(code(ERR_PNPM_ADDING_TO_ROOT))]
    AddingToRootFromUninitializedProject,

    #[display(
        "Cannot declare {request} as the package manager of a filtered selection of projects"
    )]
    #[diagnostic(
        code(ERR_PNPM_PACKAGE_MANAGER_IN_SELECTION),
        help(
            "Which package manager a project uses is declared in that project. Run the command in the project itself, without a filter."
        )
    )]
    PackageManagerInSelection {
        #[error(not(source))]
        request: String,
    },

    /// A `--workspace` selector named a package that no workspace project
    /// publishes.
    #[display(r#""{name}" not found in the workspace"#)]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_PACKAGE_NOT_FOUND))]
    WorkspacePackageNotFound {
        #[error(not(source))]
        name: String,
    },

    /// A `--workspace` selector carried no package name to look up in the
    /// workspace, such as a bare path or URL.
    #[display(r#"Cannot update/install from workspace through "{selector}""#)]
    #[diagnostic(code(ERR_PNPM_NO_PKG_NAME_IN_SPEC))]
    NoPkgNameInSpec {
        #[error(not(source))]
        selector: String,
    },
}

#[cfg(test)]
mod tests;

mod execution;
