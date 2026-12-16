pub(crate) use release::selected_projects;

use crate::cli_args::{
    change::{
        render_release_plan,
        to_engine_projects,
    },
    changelog::{
        self,
        confirmed_published_versions,
        unpublished_release_dirs,
    },
    recursive::{
        AutoExcludeRoot,
        check_workspace_requirements,
        discover_workspace_projects,
        select_recursive_projects,
    },
};
use bump::{
    Bump,
    inc,
    parse_bump,
    parse_current_version,
};
use clap::{
    Args,
    ValueHint,
};
use git::version_from_git;
use miette::Context;
use node_semver::{
    Identifier,
    Version,
};
use pnpm_config::Config;
use pnpm_executor::{
    RunPostinstallHooks,
    run_lifecycle_hook,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_publish::{
    Host,
    RunCommand,
    is_git_repo,
};
use pnpm_versioning::{
    AssembleReleasePlanOptions,
    apply_release_plan,
    assemble_release_plan,
    read_change_intents,
    read_ledger,
};

use serde_json::{
    Value,
    json,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Bump the version of a package: `pnpm version <bump|semver>` applies an
/// npm-style bump to the current package (or, with `-r`, to every selected
/// workspace package), while the bare `pnpm version -r` applies the pending
/// change intents.
#[derive(Debug, Args)]
pub struct VersionArgs {
    /// A valid semver version (e.g. 1.2.3) or one of: major, minor, patch,
    /// premajor, preminor, prepatch, prerelease, from-git. Omit it and pass `-r` to
    /// apply the pending change intents instead.
    pub params: Vec<String>,
    /// Print what the command would do without changing anything.
    #[clap(long = "dry-run")]
    pub dry_run: bool,
    /// Sets the prerelease identifier (e.g. alpha, beta, rc).
    #[clap(long)]
    pub preid: Option<String>,
    /// Allow bumping to the same version.
    #[clap(long = "allow-same-version")]
    pub allow_same_version: bool,
    /// Show information in JSON format.
    #[clap(long)]
    pub json: bool,
    /// With the bare `pnpm version -r`: a file with a summary of the
    /// release. It goes above the release notes composed from the change
    /// intents for a registry declared `serverType: pnpr`: the publication's
    /// note, or the package's version note when the release has one
    /// package.
    #[clap(long = "release-notes", value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub release_notes: Option<String>,
    #[clap(flatten)]
    pub git: VersionGitArgs,
}

#[derive(Debug, Clone, clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror `pnpm version`'s CLI options")]
pub struct VersionGitArgs {
    /// Don't check if the working tree is clean.
    #[clap(long = "no-git-checks")]
    pub no_git_checks: bool,
    /// Commit message. "%s" is replaced with the new version. Default is "%s".
    #[clap(long, short = 'm')]
    pub message: Option<String>,
    /// Don't create a commit or tag for the version bump. Git commits and
    /// tags are always skipped in recursive mode.
    #[clap(long = "no-git-tag-version")]
    pub no_git_tag_version: bool,
    /// Skip running git commit hooks when committing the version bump.
    #[clap(long = "no-commit-hooks")]
    pub no_commit_hooks: bool,
    /// Sign the generated git tag with GPG.
    #[clap(long = "sign-git-tag")]
    pub sign_git_tag: bool,
    /// Sets the tag prefix. Defaults to the `tagVersionPrefix` setting,
    /// or "v" when the setting is unset. Set to empty string to remove the
    /// prefix.
    #[clap(long = "tag-version-prefix")]
    pub tag_version_prefix: Option<String>,
}

impl VersionArgs {
    pub async fn run<Reporter: pnpm_reporter::Reporter>(
        self,
        config: &Config,
        dir: &Path,
        recursive: bool,
    ) -> miette::Result<()> {
        match self.params.first().map(String::as_str) {
            None if recursive => self.release_from_intents::<Reporter>(config, dir).await,
            _ if self.release_notes.is_some() => {
                Err(VersionError::ReleaseNotesWithoutIntents.into())
            }
            None => Err(VersionError::MissingBump.into()),
            Some(_) => self.npm_style_bump::<Reporter>(config, dir, recursive),
        }
    }

    fn effective_tag_version_prefix<'a>(&'a self, config: &'a Config) -> &'a str {
        self.git.tag_version_prefix.as_deref().unwrap_or(&config.tag_version_prefix)
    }

    /// Apply an npm-style bump (`pnpm version <major|minor|…|x.y.z>`) to
    /// the package at `dir`, or to every selected workspace package when
    /// `recursive`. Mirrors the TypeScript handler: git-tree check, per-
    /// package bump with `preversion`/`version` hooks, a commit and tag for
    /// the single-package form, then `postversion` hooks and the report.
    fn npm_style_bump<Reporter: pnpm_reporter::Reporter>(
        &self,
        config: &Config,
        dir: &Path,
        recursive: bool,
    ) -> miette::Result<()> {
        let raw = self.params[0].as_str();
        let git_cwd = config.workspace_dir.clone().unwrap_or_else(|| dir.to_path_buf());
        let tag_version_prefix = self.effective_tag_version_prefix(config);
        let bump = if raw == "from-git" {
            Bump::Explicit(version_from_git(&git_cwd, tag_version_prefix)?)
        } else {
            parse_bump(raw)?
        };
        let check = if recursive {
            working_tree::Scope::Repository
        } else {
            working_tree::Scope::Package(dir)
        };
        self.check_working_tree(config, &git_cwd, check)?;

        let changes = self.collect_version_changes::<Reporter>(&bump, config, dir, recursive)?;
        if changes.is_empty() {
            return Err(VersionError::NoPackagesToVersion.into());
        }

        // In recursive mode, multiple packages can be bumped to different
        // versions in a single run, and there is no obvious single version to
        // tag the commit with. Skip the git commit and tag entirely then.
        if !self.dry_run
            && !recursive
            && config.git_tag_version
            && !self.git.no_git_tag_version
            && is_git_repo::<Host>(&git_cwd)
        {
            self.commit_and_tag(&changes[0], &git_cwd, tag_version_prefix)?;
        }

        for change in &changes {
            run_version_lifecycle_hook::<Reporter>(
                "postversion",
                change,
                config,
                dir,
                self.dry_run,
            )?;
        }

        self.report_version_changes(&changes);
        Ok(())
    }

    /// Bump every package this run covers: the selected workspace projects
    /// when `recursive`, otherwise the package at `dir` alone.
    fn collect_version_changes<Reporter: pnpm_reporter::Reporter>(
        &self,
        bump: &Bump,
        config: &Config,
        dir: &Path,
        recursive: bool,
    ) -> miette::Result<Vec<VersionChange>> {
        if !recursive {
            let change = self.bump_package_version::<Reporter>(dir, bump, config, dir)?;
            return Ok(change.into_iter().collect());
        }
        let base = config.workspace_dir.clone().unwrap_or_else(|| dir.to_path_buf());
        let (projects, _) = discover_workspace_projects(&base, config)?;
        let selection =
            select_recursive_projects(&projects, config, &base, AutoExcludeRoot::Disabled)?;
        if !self.dry_run {
            check_workspace_requirements(
                &selection,
                config,
                &base,
                <Reporter as pnpm_reporter::Reporter>::emit,
            )?;
        }
        // Check every selected version before bumping any, so an invalid one
        // can't leave the packages before it already bumped.
        for pkg_dir in selection.selected.keys() {
            check_current_version(pkg_dir)?;
        }
        let mut changes = Vec::new();
        for pkg_dir in selection.selected.keys() {
            if let Some(change) = self.bump_package_version::<Reporter>(pkg_dir, bump, config, dir)?
            {
                changes.push(change);
            }
        }
        Ok(changes)
    }

    fn report_version_changes(&self, changes: &[VersionChange]) {
        if self.json {
            let entries: Vec<Value> = changes
                .iter()
                .map(|change| {
                    json!({
                        "name": change.name,
                        "currentVersion": change.current_version,
                        "newVersion": change.new_version,
                        "path": change.path,
                    })
                })
                .collect();
            pnpm_diagnostics::println!(
                "{}",
                serde_json::to_string_pretty(&entries).expect("serialize changes"),
            );
            return;
        }

        use std::fmt::Write as _;
        let mut output = String::from(if self.dry_run {
            "Version bump plan:\n"
        } else {
            "Version bumped successfully:\n"
        });
        for change in changes {
            writeln!(
                output,
                "{}: {} → {}",
                change.name, change.current_version, change.new_version,
            )
            .expect("write to string");
        }
        pnpm_diagnostics::print!("{output}");
    }

    /// Bump one package's manifest, running its `preversion` and `version`
    /// lifecycle hooks around the write. Both the write and the hooks are
    /// skipped on a dry run. Returns `None` (bumping nothing) when the
    /// manifest has no name or no version.
    fn bump_package_version<Reporter: pnpm_reporter::Reporter>(
        &self,
        pkg_dir: &Path,
        bump: &Bump,
        config: &Config,
        init_cwd: &Path,
    ) -> miette::Result<Option<VersionChange>> {
        let manifest_path = pnpm_workspace::project_manifest_path(pkg_dir);
        let mut manifest = PackageManifest::from_path(manifest_path.clone())
            .wrap_err_with(|| format!("reading {}", manifest_path.display()))?;

        let Some((name, current)) = package_version_identity(&manifest) else {
            return Ok(None);
        };

        let current_version = parse_current_version(pkg_dir, &current)?;

        self.preversion_hook::<Reporter>(
            pkg_dir.to_path_buf(),
            manifest_path.clone(),
            name.clone(),
            &current,
            config,
            init_cwd,
        )?;

        let new_version = self.next_package_version(&current_version, bump, &current)?;

        if !self.dry_run {
            if !config.ignore_scripts && manifest.value()["scripts"]["preversion"].is_string() {
                manifest = PackageManifest::from_path(manifest_path.clone())
                    .wrap_err_with(|| format!("reading {}", manifest_path.display()))?;
            }
            set_manifest_version(&mut manifest, new_version.clone());
            manifest
                .save()
                .wrap_err_with(|| format!("saving {}", manifest_path.display()))?;
        }

        let change = VersionChange {
            name,
            current_version: current,
            new_version,
            path: pkg_dir.to_path_buf(),
            manifest_path,
        };
        run_version_lifecycle_hook::<Reporter>("version", &change, config, init_cwd, self.dry_run)?;
        Ok(Some(change))
    }

    fn preversion_hook<Reporter: pnpm_reporter::Reporter>(
        &self,
        pkg_dir: PathBuf,
        manifest_path: PathBuf,
        name: String,
        current: &str,
        config: &Config,
        init_cwd: &Path,
    ) -> miette::Result<()> {
        let pre_change = VersionChange {
            name,
            current_version: current.to_string(),
            new_version: current.to_string(),
            path: pkg_dir,
            manifest_path,
        };
        run_version_lifecycle_hook::<Reporter>(
            "preversion",
            &pre_change,
            config,
            init_cwd,
            self.dry_run,
        )
    }

    fn next_package_version(
        &self,
        current_version: &Version,
        bump: &Bump,
        current: &str,
    ) -> miette::Result<String> {
        let new_version = match bump {
            Bump::Explicit(version) => version.clone(),
            // An empty --preid means "no preid", as in the TypeScript CLI,
            // where the empty string is falsy to semver's inc().
            Bump::Release(release) => inc(
                current_version,
                *release,
                self.preid
                    .as_deref()
                    .filter(|preid| !preid.is_empty()),
            )
            .ok_or_else(|| VersionError::BumpFailed {
                current: current.to_string(),
                bump: self.params[0].clone(),
            })?,
        }
        .to_string();

        if new_version == current && !self.allow_same_version {
            return Err(VersionError::VersionNotChanged { version: current.to_string() }.into());
        }

        Ok(new_version)
    }
}

/// Run one `preversion` / `version` / `postversion` script of the bumped
/// package, when the manifest declares it, scripts are not ignored and this
/// is not a dry run. The manifest is re-read so the `version` and
/// `postversion` hooks see the bumped version.
fn run_version_lifecycle_hook<Reporter: pnpm_reporter::Reporter>(
    stage: &str,
    change: &VersionChange,
    config: &Config,
    init_cwd: &Path,
    dry_run: bool,
) -> miette::Result<()> {
    if config.ignore_scripts || dry_run {
        return Ok(());
    }
    let manifest = PackageManifest::from_path(change.manifest_path.clone())
        .wrap_err_with(|| format!("reading {}", change.manifest_path.display()))?;
    let Some(script) = manifest
        .value()
        .get("scripts")
        .and_then(|scripts| scripts.get(stage))
        .and_then(Value::as_str)
        .filter(|script| !script.is_empty())
        .map(ToString::to_string)
    else {
        return Ok(());
    };

    let root_modules_dir = change.path.join(&config.modules_dir);
    let (bin_dir, extra_env) = project_scripts_bin_dir_and_env(change, config);
    let script_shell = config.script_shell.as_ref().map(PathBuf::from);
    let run_opts = RunPostinstallHooks {
        environment: super::run::script_environment(config, init_cwd, &extra_env),
        execution: pnpm_executor::ScriptExecutionOptions {
            extra_bin_paths: &config.extra_bin_paths,
            node_gyp_bin: pnpm_executor::bundled_node_gyp_bin(),
            shell: script_shell.as_deref(),
            shell_emulator: config.shell_emulator,
            wd_bin_dir: Some(&bin_dir),
        },
        dep_path: &change.name,
        pkg_root: &change.path,
        root_modules_dir: &root_modules_dir,

        unsafe_perm: config.unsafe_perm,

        optional: false,
    };
    let parent_env: HashMap<String, String> = std::env::vars().collect();
    run_lifecycle_hook::<Reporter>(stage, &script, &run_opts, manifest.value(), &parent_env)
        .map_err(miette::Report::new)
}

fn project_scripts_bin_dir_and_env(
    change: &VersionChange,
    config: &Config,
) -> (PathBuf, HashMap<String, String>) {
    let modules_dir = config.project_modules_dir(&change.path, Some(&change.name));
    let mut extra_env = config.extra_env.clone();
    config.prepend_project_node_path::<pnpm_config::Host>(
        &mut extra_env,
        &change.path,
        &modules_dir,
    );
    (modules_dir.join(".bin"), extra_env)
}

/// One package's version bump: what it was, what it became, and where its
/// manifest lives.
#[derive(Debug)]
struct VersionChange {
    name: String,
    current_version: String,
    new_version: String,
    path: PathBuf,
    manifest_path: PathBuf,
}

/// Fail with `ERR_PNPM_INVALID_VERSION` when the package at `pkg_dir` has a
/// version that `pnpm version` can't bump.
fn check_current_version(pkg_dir: &Path) -> miette::Result<()> {
    let manifest_path = pnpm_workspace::project_manifest_path(pkg_dir);
    let manifest = PackageManifest::from_path(manifest_path.clone())
        .wrap_err_with(|| format!("reading {}", manifest_path.display()))?;
    if let Some((_, current)) = package_version_identity(&manifest) {
        parse_current_version(pkg_dir, &current)?;
    }
    Ok(())
}

fn package_version_identity(manifest: &PackageManifest) -> Option<(String, String)> {
    let name = manifest
        .value()
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let current = manifest
        .value()
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if name.is_empty() || current.is_empty() {
        return None;
    }
    Some((name.to_string(), current.to_string()))
}

/// Set `version` in `manifest` without saving it. The manifest must be an
/// object, which it is once any of its fields were read.
pub(crate) fn set_manifest_version(manifest: &mut PackageManifest, version: String) {
    manifest
        .value_mut()
        .as_object_mut()
        .expect("a manifest whose fields were read is a JSON object")
        .insert("version".to_owned(), Value::String(version));
}

#[cfg(test)]
mod tests;

mod bump;

mod release;

mod error;
use error::VersionError;

mod git;
mod working_tree;
