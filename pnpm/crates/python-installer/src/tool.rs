//! A Python distribution installed as a project's tool: a `pypi:` entry of
//! `devDependencies`.
//!
//! A tool is resolved on its own and installed into an environment of its
//! own, so it shares no distribution with a Python project or another tool.
//! Its directory in the store is the project that environment belongs to:
//!
//! - `.python-version` pins the Python release series the lockfile records.
//! - `.venv` links to the environment.
//! - `package` is what an install links: a manifest that names the tool's
//!   commands, and a launcher for each in `bin`.

mod commands;
mod lock;

use super::{
    Environments,
    InstallOptions,
    Interpreter,
    Interpreters,
    StoreSession,
    environment::{
        Asked,
        LockfileInputs,
        PythonPrepare,
        Shared,
        publish_link,
    },
    generation::EnvironmentProject,
    manifest::{
        DependencySelection,
        Manifest,
    },
};
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_pypi_tool::{
    BuilderFuture,
    LockedPypiTool,
    MANIFEST_FILE,
    PypiToolBuilder,
    ResolvedPypiTool,
};
use pnpm_reporter::Reporter;
use pnpm_tool_protocol::pypi_version_specifiers;
use std::{
    collections::BTreeMap,
    fs,
    marker::PhantomData,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        Mutex,
    },
};

/// The directory of a tool's directory that an install links.
const PACKAGE_DIR: &str = "package";

/// The [`PypiToolBuilder`] that resolves and installs tools for an install
/// configured by `config`.
pub fn tool_builder<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
) -> Arc<dyn PypiToolBuilder> {
    Arc::new(Builder::<Reporter> {
        config: tool_config(config),
        http_client,
        reporter: PhantomData,
    })
}

struct Builder<Reporter> {
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    reporter: PhantomData<fn() -> Reporter>,
}

impl<Reporter: self::Reporter + 'static> PypiToolBuilder for Builder<Reporter> {
    fn resolve<'a>(
        &'a self,
        name: &'a str,
        specifiers: &'a str,
    ) -> BuilderFuture<'a, ResolvedPypiTool> {
        Box::pin(self.resolve_tool(name, specifiers))
    }

    fn build<'a>(&'a self, tool: LockedPypiTool<'a>) -> BuilderFuture<'a, PathBuf> {
        Box::pin(self.build_tool(tool))
    }

    /// The launchers of a tool name its directory in the store by path, so
    /// the store is an input beside the platform.
    fn build_inputs(&self) -> String {
        let store_dir = self.config.store_dir.pypi_tools();
        pnpm_crypto_hash::create_short_hash(&format!("{}\0{}", platform(), store_dir.display()))
    }
}

impl<Reporter: self::Reporter + 'static> Builder<Reporter> {
    fn context(&self) -> InstallOptions {
        InstallOptions {
            config: self.config,
            http_client: Arc::clone(&self.http_client),
            lockfile_only: false,
            frozen_lockfile: true,
        }
    }

    async fn resolve_tool(&self, name: &str, specifiers: &str) -> Result<ResolvedPypiTool> {
        let specifiers = pypi_version_specifiers(specifiers)
            .into_diagnostic()
            .wrap_err_with(|| format!("read the version specifiers of Python tool {name}"))?;
        let requirement = pnpm_python_resolver::parse_requirement(&format!("{name}{specifiers}"))?;
        let root = self.config.store_dir.unique_tmp_dir("pypi-tool");
        fs::create_dir_all(&root)
            .into_diagnostic()
            .wrap_err_with(|| format!("create {}", root.display()))?;
        let context = self.context();
        let session = StoreSession::open(self.config)?;
        let resolved = self.resolve_in(&session.tool_run(&context), &root, requirement).await;
        let closed = session.close().await;
        let _ = fs::remove_dir_all(&root);
        closed.and(resolved)
    }

    async fn resolve_in(
        &self,
        shared: &Shared<'_>,
        root: &Path,
        requirement: pep508_rs::Requirement,
    ) -> Result<ResolvedPypiTool> {
        let selected = Selected::for_tool::<Reporter>(shared, root).await?;
        let prepare = selected.prepare(shared);
        let requirements = [requirement];
        let (mut registry, inputs) =
            prepare.configured_registry(&requirements, &Manifest::parse("")?)?;
        let lock = prepare.lockfile::<Reporter>(
            &mut registry,
            LockfileInputs {
                existing: None,
                lock_path: &root.join("pylock.toml"),
                requirements: &requirements,
                inputs,
                requires_python: None,
                local: Arc::from([]),
                members: &[],
            },
        )
        .await?;
        let python = selected.interpreter.target.environment.python_version().to_string();
        lock::resolved_tool(&requirements[0].name, python, &lock)
    }

    /// The directory of `tool` that an install links, with its environment
    /// installed unless an earlier install left it in the store. `--force`
    /// installs it again.
    async fn build_tool(&self, tool: LockedPypiTool<'_>) -> Result<PathBuf> {
        let requirement =
            pnpm_python_resolver::parse_requirement(&format!("{}=={}", tool.name, tool.version))
                .wrap_err("read the Python tool pnpm-lock.yaml records")?;
        let tool_dir = self.config.store_dir
            .pypi_tools()
            .join(build_key(tool));
        let package_dir = tool_dir.join(PACKAGE_DIR);
        if !self.config.force && is_installed(&tool_dir) {
            return Ok(package_dir);
        }
        if self.config.frozen_store {
            miette::bail!(
                "Cannot install Python tool {} {} because the store is read-only (frozenStore is enabled)",
                tool.name,
                tool.version,
            );
        }
        fs::create_dir_all(&tool_dir)
            .and_then(|()| {
                fs::write(
                    tool_dir.join(".python-version"),
                    format!("{}\n", tool.environment.python),
                )
            })
            .into_diagnostic()
            .wrap_err_with(|| format!("create {}", tool_dir.display()))?;
        let context = self.context();
        let session = StoreSession::open(self.config)?;
        let installed =
            self.install_in(&session.tool_run(&context), &tool_dir, (tool, requirement)).await;
        session.close().await?;
        commands::write_package(&package_dir, tool, &installed?)?;
        Ok(package_dir)
    }

    /// Install the environment of `tool` and make it the one `tool_dir`
    /// links to. Returns the commands of the tool.
    async fn install_in(
        &self,
        shared: &Shared<'_>,
        tool_dir: &Path,
        (tool, requirement): (LockedPypiTool<'_>, pep508_rs::Requirement),
    ) -> Result<Vec<commands::Command>> {
        let selected = Selected::for_tool::<Reporter>(shared, tool_dir).await?;
        let prepare = selected.prepare(shared);
        let requirements = [requirement];
        let (mut registry, inputs) =
            prepare.configured_registry(&requirements, &Manifest::parse("")?)?;
        let lock = lock::lockfile(tool.environment, inputs, &selected.interpreter.target)?;
        let project = EnvironmentProject { root: tool_dir, members: &[], local: &[] };
        let generation = prepare
            .environment::<Reporter>(&mut registry, project, &lock, &requirements)
            .await
            .wrap_err_with(|| {
                format!(
                    "install Python tool {} as pnpm-lock.yaml records it. If it was resolved \
                     for another platform, name this one in supportedArchitectures and \
                     resolve the tool again with pnpm update",
                    tool.name,
                )
            })?
            .expect("an install that is not lockfile-only makes an environment");
        let commands = commands::of_wheel(&registry, &requirements[0].name, tool_dir)?;
        publish_link(tool_dir, generation.directory.path())?;
        let _ = generation.directory.keep();
        Ok(commands)
    }
}

impl StoreSession {
    /// What installing or resolving one tool shares, which is what a run
    /// of one project that declares no distribution does.
    fn tool_run<'a>(&'a self, context: &'a InstallOptions) -> Shared<'a> {
        let asked = Asked { resolve: false, selection: DependencySelection::ALL };
        self.shared(context, asked, BTreeMap::new())
    }
}

/// The interpreter a tool runs on and the environments it is locked for.
struct Selected {
    interpreter: Arc<Interpreter>,
    environments: Environments,
}

impl Selected {
    /// The interpreter the `.python-version` in `root` asks for, or else
    /// the one the machine offers first.
    async fn for_tool<Reporter: self::Reporter + 'static>(
        shared: &Shared<'_>,
        root: &Path,
    ) -> Result<Self> {
        let config = shared.context.config;
        let interpreter = Interpreters::new(config, &shared.context.http_client)
            .select_accepting::<Reporter>(root, None)
            .await?;
        let environments = Environments::of(config, &interpreter)?;
        Ok(Self { interpreter, environments })
    }

    fn prepare<'a>(&'a self, shared: &'a Shared<'a>) -> PythonPrepare<'a> {
        PythonPrepare::for_project(shared, &self.interpreter, &self.environments)
    }
}

/// Whether an earlier install finished installing the tool in `tool_dir`.
/// The manifest is written last. The link names the environment by
/// absolute path, so it leads nowhere in a store that was moved.
fn is_installed(tool_dir: &Path) -> bool {
    tool_dir
        .join(PACKAGE_DIR)
        .join(MANIFEST_FILE)
        .is_file()
        && tool_dir.join(".venv").is_dir()
}

/// The name of the directory of a tool in the store: the releases its
/// environment is chosen from, its Python version, and the platform it
/// runs on. The wheels are left out, since an entry also pins the wheels
/// other tools take.
fn build_key(tool: LockedPypiTool<'_>) -> String {
    let releases = tool.environment.distributions
        .iter()
        .map(|distribution| format!("{}\0{}", distribution.name, distribution.version))
        .collect::<Vec<_>>()
        .join("\0");
    let python = &tool.environment.python;
    let key = format!("{}\0{}\0{}\0{python}\0{releases}", platform(), tool.name, tool.version);
    pnpm_crypto_hash::create_short_hash(&key)
}

/// The machine an environment runs on, with its C library, which decides
/// the wheels it takes.
fn platform() -> String {
    let libc = pnpm_detect_libc::detect().map_or("", |libc| libc.as_str());
    format!("{}\0{}\0{libc}", std::env::consts::OS, std::env::consts::ARCH)
}

/// `config` for a tool, which the Python settings of the workspace do not
/// reach: `python.versions`, `python.overrides` and `python.constraints`
/// are for its projects.
///
/// An install reads its configuration through a `'static` reference, so a
/// changed copy is leaked, once for each configuration.
fn tool_config(config: &'static Config) -> &'static Config {
    let python = &config.python;
    if python.versions.is_empty()
        && python.overrides.is_empty()
        && python.constraints.is_empty()
    {
        return config;
    }
    static TOOL_CONFIGS: Mutex<Vec<(usize, &'static Config)>> = Mutex::new(Vec::new());
    let mut tool_configs = TOOL_CONFIGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let source = std::ptr::from_ref(config).addr();
    if let Some((_, tool_config)) = tool_configs
        .iter()
        .find(|(known, _)| *known == source)
    {
        return tool_config;
    }
    let mut tool_config = config.clone();
    tool_config.python.versions.clear();
    tool_config.python.overrides.clear();
    tool_config.python.constraints.clear();
    let tool_config: &'static Config = tool_config.leak();
    tool_configs.push((source, tool_config));
    tool_config
}

#[cfg(test)]
mod tests;
