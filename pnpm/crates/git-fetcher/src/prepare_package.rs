//! Prepare a git-hosted package for installation.
//!
//! Decides whether a git-hosted package needs building, runs the
//! synthesized `<pm>-install` (which transitively runs npm/yarn/pnpm's
//! built-in `prepare` lifecycle), then any remaining `prepublish*`
//! scripts. Honors the `allowBuild` gate, and rejects sub-paths that
//! escape the git root via [`safe_join_path`].

use crate::{
    error::PreparePackageError,
    pm_shims::{
        provide_running_pnpm,
        shim_names,
        write_pm_shims,
    },
    preferred_pm::{
        PreferredPm,
        WantedPm,
        detect_wanted_pm,
    },
    process::Command,
};

use pnpm_executor::{
    LifecycleScriptError,
    RunPostinstallHooks,
    run_lifecycle_hook,
};
use pnpm_network::redact_and_sanitize;
use pnpm_package_manifest::safe_read_project_manifest_from_dir;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};

use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        LazyLock,
        Mutex,
        PoisonError,
    },
};
mod temporary_package_json;
use temporary_package_json::TemporaryPackageJson;

/// Scripts to re-run after `<pm>-install` finishes. `prepare` itself
/// runs automatically as part of `<pm>-install` (npm/yarn/pnpm fold it
/// into the install lifecycle), so we don't need to invoke it
/// separately.
///
/// Note: `prepublishOnly` is intentionally omitted here; neither npm
/// nor Yarn run it for git-hosted deps.
const PREPUBLISH_SCRIPTS: &[&str] = &["prepublish", "prepack", "publish"];

/// Closure shape used to ask the install policy whether the package at
/// a dep path is allowed to run lifecycle scripts. `Some(false)` explicitly
/// skips preparation; `None` requires a decision before installation.
///
/// We pass a closure rather than `&AllowBuildPolicy` so the
/// `pnpm-git-fetcher` crate stays free of a back-edge into
/// `pnpm-package-manager`. The caller adapts whatever policy
/// structure it has into this shape.
pub type AllowBuildFn<'a> = Box<dyn Fn(&str) -> Option<bool> + Send + Sync + 'a>;
pub type AllowBuildRef<'a> = &'a (dyn Fn(&str) -> Option<bool> + Send + Sync);

/// Caller-supplied context for [`prepare_package`].
pub struct PreparePackageOptions<'a> {
    pub scripts: crate::PrepareScriptOptions<'a>,
    pub allow_build: AllowBuildFn<'a>,
    /// The package's resolution id, the bare `git+…#<commit>` or
    /// archive URL. The gated dep path is synthesized from it and the
    /// fetched manifest's name, so the policy sees the same
    /// `<name>@<id>` key a lockfile would record.
    pub pkg_resolution_id: &'a str,
    pub extra_bin_paths: &'a [PathBuf],
    pub extra_env: &'a HashMap<String, String>,
}

/// Result of [`prepare_package`], distinguishing a package that requires
/// preparation from one whose preparation was explicitly skipped.
#[derive(Debug)]
pub struct PreparedPackage {
    pub ignored_build: bool,
    pub pkg_dir: PathBuf,
    pub should_be_built: bool,
}

impl PreparedPackage {
    pub(crate) fn store_index_key<'a>(
        &self,
        requested_key: &'a str,
        package_id: &str,
        ignore_scripts: bool,
    ) -> std::borrow::Cow<'a, str> {
        if self.should_be_built
            && ((self.ignored_build && !ignore_scripts)
                || (!self.ignored_build && requested_key.ends_with("\tnot-built")))
        {
            pnpm_store_dir::git_hosted_store_index_key(package_id, !self.ignored_build).into()
        } else {
            requested_key.into()
        }
    }
}

pub fn prepare_package<Reporter: self::Reporter>(
    opts: &PreparePackageOptions<'_>,
    git_root_dir: &Path,
    sub_dir: Option<&str>,
) -> Result<PreparedPackage, PreparePackageError> {
    let pkg_dir = safe_join_path(git_root_dir, sub_dir)?;
    let manifest =
        safe_read_project_manifest_from_dir(&pkg_dir).map_err(PreparePackageError::ReadManifest)?;

    let Some(manifest) = manifest else {
        return Ok(PreparedPackage { pkg_dir, should_be_built: false, ignored_build: false });
    };
    let scripts = manifest.get("scripts").and_then(Value::as_object);
    if scripts.is_none_or(serde_json::Map::is_empty)
        || !package_requires_prepare(&manifest, &pkg_dir)
    {
        return Ok(PreparedPackage { pkg_dir, should_be_built: false, ignored_build: false });
    }
    if opts.scripts.ignore
        || !resolve_package_build_permission(
            opts.allow_build.as_ref(),
            opts.pkg_resolution_id,
            &manifest,
        )?
    {
        return Ok(PreparedPackage { pkg_dir, should_be_built: true, ignored_build: true });
    }

    let wanted_pm = detect_wanted_pm(git_root_dir, Some(&manifest));
    let pm = wanted_pm.pm;
    let dep_path = manifest_dep_path(&manifest);

    let mut extra_bin_paths = opts.extra_bin_paths.to_vec();
    // Kept alive until the prepare is over: dropping it takes the shims
    // with it.
    let shims_dir =
        provide_wanted_pm::<Reporter>(&wanted_pm, &dep_path, opts.scripts.running_pnpm)?;
    if let Some(dir) = shims_dir.as_ref() {
        extra_bin_paths.insert(0, dir.path().to_path_buf());
    }

    let extra_env = prepare_env(opts.extra_env, opts.scripts.running_pnpm.pm_on_fail);
    let run_opts = opts.lifecycle_options(&dep_path, &pkg_dir, &extra_bin_paths, &extra_env);

    run_package_prepare::<Reporter>(pm, &run_opts, &pkg_dir, &manifest)?;
    remove_install_node_modules(&pkg_dir)?;

    Ok(PreparedPackage { pkg_dir, should_be_built: true, ignored_build: false })
}

impl PreparePackageOptions<'_> {
    fn lifecycle_options<'a>(
        &'a self,
        dep_path: &'a str,
        pkg_dir: &'a Path,
        extra_bin_paths: &'a [PathBuf],
        extra_env: &'a HashMap<String, String>,
    ) -> RunPostinstallHooks<'a> {
        RunPostinstallHooks {
            environment: pnpm_executor::ScriptEnvironment {
                init_cwd: pkg_dir,
                node_execpath: self.scripts.node_execpath,
                npm_execpath: self.scripts.npm_execpath,
                node_gyp_path: pnpm_executor::bundled_node_gyp_entry(),
                user_agent: self.scripts.user_agent,
                extra_env,
            },
            execution: pnpm_executor::ScriptExecutionOptions {
                extra_bin_paths,
                node_gyp_bin: pnpm_executor::bundled_node_gyp_bin(),
                shell: self.scripts.shell,
                shell_emulator: false,
                wd_bin_dir: None,
            },
            dep_path,
            pkg_root: pkg_dir,
            root_modules_dir: pkg_dir,

            unsafe_perm: self.scripts.unsafe_perm,

            optional: false,
        }
    }
}

/// The environment the prepare scripts run with: the caller's `extra_env`
/// with `strictDepBuilds` turned off and the install's `pmOnFail` passed on.
///
/// The install that prepares the package runs in a temporary checkout,
/// where nobody can approve the build scripts of the package's own
/// dependencies. Those builds are skipped there, as they are without
/// `strictDepBuilds`, rather than failing the outer install.
///
/// That install also reads the package manager the dependency pins, and a
/// `pmOnFail` given on the command line would not otherwise reach it.
fn prepare_env(
    extra_env: &HashMap<String, String>,
    pm_on_fail: Option<&str>,
) -> HashMap<String, String> {
    let mut env = extra_env.clone();
    // Both spellings: pnpm reads either, and a user's own variable in the
    // other one must not win.
    for key in ["pnpm_config_strict_dep_builds", "PNPM_CONFIG_STRICT_DEP_BUILDS"] {
        env.insert(key.to_string(), "false".to_string());
    }
    if let Some(pm_on_fail) = pm_on_fail {
        for key in ["pnpm_config_pm_on_fail", "PNPM_CONFIG_PM_ON_FAIL"] {
            env.insert(key.to_string(), pm_on_fail.to_string());
        }
    }
    env
}

fn manifest_dep_path(manifest: &Value) -> String {
    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("");
    format!("{name}@{version}")
}

/// Run `<pm> install` and then the prepublish lifecycle scripts, each
/// against the manifest with that script injected.
fn run_install_and_prepublish<Reporter: self::Reporter>(
    pm: PreferredPm,
    run_opts: &RunPostinstallHooks<'_>,
    manifest: &Value,
) -> Result<(), PreparePackageError> {
    let parent_env: HashMap<String, String> = std::env::vars().collect();
    let mut working_manifest = manifest.clone();
    let install_stage = format!("{}-install", pm.name());
    let install_script = format!("{} install", pm.name());
    inject_script(&mut working_manifest, &install_stage, &install_script);
    run_lifecycle_hook::<Reporter>(
        &install_stage,
        &install_script,
        run_opts,
        &working_manifest,
        &parent_env,
    )
    .map_err(map_lifecycle_err)?;

    for &script_name in PREPUBLISH_SCRIPTS {
        let Some((stage, script)) =
            prepublish_invocation(&mut working_manifest, pm.name(), script_name)
        else {
            continue;
        };
        run_lifecycle_hook::<Reporter>(&stage, &script, run_opts, &working_manifest, &parent_env)
            .map_err(map_lifecycle_err)?;
    }
    Ok(())
}

fn run_package_prepare<Reporter: self::Reporter>(
    pm: PreferredPm,
    run_opts: &RunPostinstallHooks<'_>,
    pkg_dir: &Path,
    manifest: &Value,
) -> Result<(), PreparePackageError> {
    let package_json = TemporaryPackageJson::create_if_missing(pkg_dir, manifest)?;
    let preparation = run_install_and_prepublish::<Reporter>(pm, run_opts, manifest);
    finish_package_prepare(preparation, package_json.cleanup())
}

fn finish_package_prepare(
    preparation: Result<(), PreparePackageError>,
    cleanup: Result<(), PreparePackageError>,
) -> Result<(), PreparePackageError> {
    match preparation {
        Err(error) => Err(error),
        Ok(()) => cleanup,
    }
}

/// Remove the install-time `node_modules` so the deps don't leak
/// into the CAS. Ignore `NotFound` (the script may not have
/// populated `node_modules` at all).
fn remove_install_node_modules(pkg_dir: &Path) -> Result<(), PreparePackageError> {
    match fs::remove_dir_all(pkg_dir.join("node_modules")) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(PreparePackageError::Io(error))
        }
        _ => Ok(()),
    }
}

/// The lifecycle stage and command one prepublish script runs as, or `None`
/// when the package declares no such script.
///
/// Only pnpm runs a package's own script names; every other package manager is
/// driven through a synthesized `<pm>-run-<script>` stage, which is injected
/// into the working manifest so the hook runner can find it.
fn prepublish_invocation(
    working_manifest: &mut Value,
    pm_name: &str,
    script_name: &str,
) -> Option<(String, String)> {
    let script_body = working_manifest
        .get("scripts")
        .and_then(|scripts| scripts.get(script_name))
        .and_then(Value::as_str)
        .filter(|script| !script.is_empty())
        .map(str::to_owned)?;
    if pm_name == "pnpm" {
        return Some((script_name.to_string(), script_body));
    }
    let stage = format!("{pm_name}-run-{script_name}");
    let script = format!("{pm_name} run {script_name}");
    inject_script(working_manifest, &stage, &script);
    Some((stage, script))
}

/// Whether the package manager on `PATH` can install what the dependency
/// ships.
///
/// Having the command is not enough when the lockfile constrains the
/// line: Yarn Classic cannot read a Berry lockfile, and a host copy from
/// the wrong line is no more usable than no copy at all. A host version
/// that cannot be read counts as unusable, so the dependency gets the one
/// it asked for rather than a coin flip.
/// Put the package manager the dependency asks for on the build's `PATH`,
/// returning the scratch directory its shims live in, the caller keeps
/// that alive for the prepare, because dropping it takes the shims with
/// it.
///
/// pnpm provides the package manager when the dependency pinned a version
/// (that pin is what its authors test against) or when the host cannot
/// satisfy what the dependency ships. Otherwise the host's own install is
/// left to do the job it has always done, which is also what happens when
/// the shims cannot be written for an unpinned one.
///
/// A `pmOnFail` other than `download` leaves pnpm itself to the running
/// pnpm, whatever version the dependency pins.
fn provide_wanted_pm<Reporter: self::Reporter>(
    wanted_pm: &WantedPm,
    dep_path: &str,
    running_pnpm: crate::RunningPnpm<'_>,
) -> Result<Option<tempfile::TempDir>, PreparePackageError> {
    let pnpm_execpath = running_pnpm.execpath;
    if wanted_pm.pm == PreferredPm::Pnpm
        && running_pnpm.pm_on_fail.is_some_and(|on_fail| on_fail != "download")
    {
        return Ok(provide_running_pnpm(pnpm_execpath));
    }
    if !wanted_pm.pinned && host_can_prepare(wanted_pm) {
        return Ok(None);
    }
    let Some(pnpm_execpath) = pnpm_execpath else {
        if wanted_pm.pinned {
            // Without the running pnpm there is nothing to forward a shim
            // to, which is the case where pnpm is embedded rather than run
            // as a command. The host's package manager prepares the
            // package instead, so the dependency is built by a version it
            // did not ask for and the user hears about it.
            Reporter::emit(&LogEvent::Pnpm(PnpmLog {
                level: LogLevel::Warn,
                message: format!(
                    "Cannot provide {} to prepare {dep_path}: preparing it with the host's instead.",
                    describe_wanted_pm(wanted_pm),
                ),
                prefix: String::new(),
            }));
        }
        return Ok(None);
    };
    match provide_package_manager(wanted_pm, pnpm_execpath) {
        Ok(dir) => Ok(Some(dir)),
        // A pin is what the dependency's own authors test against, so
        // preparing it with whatever the host happens to have would
        // silently produce a different tree.
        Err(error) if wanted_pm.pinned => Err(PreparePackageError::PackageManagerUnavailable {
            package_manager: describe_wanted_pm(wanted_pm),
            source: error,
        }),
        Err(error) => {
            let name = wanted_pm.pm.name();
            tracing::warn!(
                target: "pacquet::git_fetcher",
                "could not provide {name} for the build: {error}",
            );
            Ok(None)
        }
    }
}

/// Write the shims for `wanted` into a scratch directory, returning it so
/// the caller can put it on the build's `PATH` and drop it afterwards.
fn provide_package_manager(
    wanted: &WantedPm,
    pnpm_execpath: &Path,
) -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    write_pm_shims(dir.path(), wanted, pnpm_execpath)?;
    Ok(dir)
}

fn describe_wanted_pm(wanted: &WantedPm) -> String {
    match &wanted.version_spec {
        Some(version_spec) => format!("{}@{version_spec}", wanted.pm.name()),
        None => wanted.pm.name().to_string(),
    }
}

fn host_can_prepare(wanted: &WantedPm) -> bool {
    // Every unpinned git dependency asks this, and the answer cannot
    // change under a running install: the host's package managers are not
    // pnpm's to install.
    /// A package manager and the version the dependency wants of it.
    type HostQuestion = (PreferredPm, Option<String>);

    static ANSWERS: LazyLock<Mutex<HashMap<HostQuestion, bool>>> = LazyLock::new(Mutex::default);

    // A panic while the cache was held says nothing about the answers
    // already in it, and refusing to prepare a dependency over it would
    // be a worse outcome than a stale entry could ever be.
    let lock = || ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);

    let key = (wanted.pm, wanted.version_spec.clone());
    if let Some(answer) = lock().get(&key) {
        return *answer;
    }
    let answer = probe_host(wanted);
    lock().insert(key, answer);
    answer
}

fn probe_host(wanted: &WantedPm) -> bool {
    let wanted_range = wanted.version_spec
        .as_deref()
        .map(node_semver::Range::parse)
        .and_then(Result::ok);
    // A dependency's scripts reach for any of the package manager's names
    // (`yarnpkg` as readily as `yarn`) and nothing says two of them on
    // one host are the same install, so each has to answer for itself.
    shim_names(wanted.pm)
        .all(|name| {
            let Ok(program) = which::which(name) else {
                return false;
            };
            let Some(wanted_range) = wanted_range.as_ref() else {
                return true;
            };
            let Ok(output) = Command::new(program).arg("--version").output() else {
                return false;
            };
            // A version printed by a command that then failed says nothing
            // about what that command can do.
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .next()
                    .map(str::trim)
                    .map(node_semver::Version::parse)
                    .and_then(Result::ok)
                    .is_some_and(|version| version.satisfies(wanted_range))
        })
}

pub fn resolve_package_build_permission(
    allow_build: AllowBuildRef<'_>,
    pkg_resolution_id: &str,
    manifest: &Value,
) -> Result<bool, PreparePackageError> {
    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("");
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("");
    let allow_build_dep_path = format!("{name}@{pkg_resolution_id}");
    if let Some(allowed) = allow_build(&allow_build_dep_path) {
        return Ok(allowed);
    }
    Err(PreparePackageError::NotAllowed {
        name: name.to_string(),
        version: version.to_string(),
        help: build_approval_help(name, pkg_resolution_id),
    })
}

fn build_approval_help(name: &str, resolution_id: &str) -> String {
    // A resolution ID encodes an scp-style remote with an HTTPS prefix.
    // The literal SSH account is part of the approval key.
    let check_id = resolution_id
        .strip_prefix("git+https://git@")
        .or_else(|| resolution_id.strip_prefix("git+ssh://git@"))
        .map(|remote| format!("ssh://{remote}"))
        .unwrap_or_else(|| resolution_id.to_owned());
    let instruction = r#"Add the exact resolved package key to "allowBuilds" in your project's pnpm-workspace.yaml to allow it to run scripts."#;
    if resolution_id.contains('?')
        || redact_and_sanitize(&check_id) != check_id
        || redact_and_sanitize(name) != name
    {
        return format!(
            "{instruction} pnpm cannot safely display this key. Its format is <package-name>@<resolved-source>, including the commit and any subdirectory for a Git checkout.",
        );
    }
    let key = Value::String(format!("{name}@{resolution_id}"));
    format!("{instruction} For example:\nallowBuilds:\n  {key}: true")
}

/// Decide whether the package needs building.
pub fn package_requires_prepare(manifest: &Value, pkg_dir: &Path) -> bool {
    let Some(scripts) = manifest.get("scripts").and_then(Value::as_object) else {
        return false;
    };
    if scripts
        .get("prepare")
        .and_then(Value::as_str)
        .is_some_and(|script| !script.is_empty())
    {
        return true;
    }
    let has_prepublish_script = PREPUBLISH_SCRIPTS
        .iter()
        .any(|name| {
            scripts
                .get(*name)
                .and_then(Value::as_str)
                .is_some_and(|script| !script.is_empty())
        });
    if !has_prepublish_script {
        return false;
    }
    let main_file = manifest
        .get("main")
        .and_then(Value::as_str)
        .unwrap_or("index.js");
    !pkg_dir.join(main_file).exists()
}

/// Join `sub` onto `root` and reject results that climb outside.
///
/// `sub` is a resolution's `path` field, which keeps the leading slash
/// of the `#path:/packages/foo` specifier it came from. That slash is
/// rooted at the repo, not the filesystem, so it is stripped before
/// joining. [`Path::join`] would otherwise discard `root` and treat
/// the whole thing as absolute, unlike the `path.join` upstream uses.
pub(crate) fn safe_join_path(
    root: &Path,
    sub: Option<&str>,
) -> Result<PathBuf, PreparePackageError> {
    let sub = sub
        .unwrap_or("")
        .trim_start_matches(['/', '\\']);
    let joined = if sub.is_empty() { root.to_path_buf() } else { root.join(sub) };
    let canonical_root = root.canonicalize().map_err(PreparePackageError::Io)?;
    let Ok(canonical_joined) = joined.canonicalize() else {
        return Err(PreparePackageError::InvalidPath { path: sub.to_string() });
    };
    if !canonical_joined.starts_with(&canonical_root) {
        return Err(PreparePackageError::InvalidPath { path: sub.to_string() });
    }
    if !canonical_joined.is_dir() {
        return Err(PreparePackageError::InvalidPath { path: sub.to_string() });
    }
    Ok(joined)
}

/// Write `(stage, script)` into the working manifest's `scripts` map
/// so the next `run_lifecycle_hook` invocation can look it up.
fn inject_script(manifest: &mut Value, stage: &str, script: &str) {
    let scripts = manifest.get_mut("scripts").and_then(Value::as_object_mut);
    if let Some(scripts) = scripts {
        scripts.insert(stage.to_string(), Value::String(script.to_string()));
    }
}

fn map_lifecycle_err(source: LifecycleScriptError) -> PreparePackageError {
    PreparePackageError::LifecycleFailed { source }
}

#[cfg(test)]
mod tests;
