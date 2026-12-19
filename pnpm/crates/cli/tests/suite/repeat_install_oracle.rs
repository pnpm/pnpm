//! Sequences of installs, filtered installs, and edits, checked against the
//! install a gate stands in for, across lockfile layouts, linkers, and
//! injected workspace packages.
//!
//! After every step, each gate is checked in both directions:
//!
//! - **Install gate.** `pnpm install` takes its fast path exactly when a full
//!   install (`optimisticRepeatInstall: false`) of the same tree changes
//!   nothing in `node_modules` or the lockfiles.
//! - **Run gate.** `verifyDepsBeforeRun: error` lets a filtered command run
//!   exactly when a clean install of a copy of the sources resolves the
//!   selected projects' dependencies the same way and records the same
//!   lockfile entries for them.
//!
//! Right after an install, every gate it satisfied reports the tree up to
//! date without installing again.
pub use _utils::*;
pub use inputs::Input;

use command_extra::CommandExtra;

use crate::_utils;

use std::{
    cell::{
        Cell,
        RefCell,
    },
    collections::{
        BTreeMap,
        HashMap,
    },
    ffi::{
        OsStr,
        OsString,
    },
    fs,
    path::{
        Path,
        PathBuf,
    },
    process::{
        Command,
        Output,
    },
    time::{
        Duration,
        SystemTime,
    },
};

use indexmap::IndexMap;
use pnpm_lockfile::{
    PackageKey,
    ProjectSnapshot,
    SnapshotEntry,
};
use pnpm_package_manager::prune_unreachable_packages;
use pnpm_testing_utils_registry::{
    command_env::CommandTestExt,
    registry::TestRegistry,
};
use serde_json::{
    Map,
    Value,
    json,
};

#[derive(Debug, Clone)]
enum Driver {
    V12,
    V11(OsString),
    Mixed { bundle: OsString, next_v11: Cell<bool> },
}

thread_local! {
    static CURRENT_DRIVER: RefCell<Driver> = const { RefCell::new(Driver::V12) };
}

fn run_across_drivers(layout: Layout, scenario: fn(Layout)) {
    CURRENT_DRIVER.with(|driver| *driver.borrow_mut() = Driver::V12);
    scenario(layout);
    if let Some(bundle) = read_v11_bundle_path() {
        CURRENT_DRIVER.with(|driver| *driver.borrow_mut() = Driver::V11(bundle.clone()));
        scenario(layout);
        if layout.shared_lockfile {
            CURRENT_DRIVER.with(|driver| {
                *driver.borrow_mut() = Driver::Mixed { bundle, next_v11: Cell::new(false) }
            });
            scenario(layout);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Layout {
    hoisted: bool,
    shared_lockfile: bool,
    inject_workspace_packages: bool,
}

impl Layout {
    /// An injected layout turns `dedupeInjectedDeps` off. With it on, an
    /// injected package whose dependencies match its source is linked, and
    /// no scenario here would hold a copy.
    fn workspace_yaml(self) -> String {
        format!(
            "nodeLinker: {}\nsharedWorkspaceLockfile: {}\ninjectWorkspacePackages: {}\n{}",
            if self.hoisted { "hoisted" } else { "isolated" },
            self.shared_lockfile,
            self.inject_workspace_packages,
            if self.inject_workspace_packages { "dedupeInjectedDeps: false\n" } else { "" },
        )
    }
}

const PROJECTS: [&str; 3] = ["a", "b", "c"];

/// The gate a check lets refuse a tree that a full install leaves as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AllowedRefusal {
    None,
    Install,
    /// The run gate compares workspace-wide inputs, so an edit to one refuses
    /// every selection, the ones it leaves as they are included
    /// (pnpm/tasks#219).
    Run,
}

struct Scenario {
    driver: Driver,
    fixture: WorkspaceFixture,
    layout: Layout,
    oracle_runs: usize,
    /// A project depends on a local tarball or directory.
    local_file_dependency: bool,
    /// A project depends on a local directory that is no workspace project.
    local_directory_dependency: bool,
    /// A filtered install left a workspace project uninstalled that a selected
    /// project holds an injected copy of. v11's run gate still requires that
    /// project's modules directory.
    uninstalled_injected_project: bool,
}

/// What an install leaves behind that a user can observe: where every
/// dependency resolves from each project, the commands each project's
/// `node_modules/.bin` offers, the files of every registry dependency a
/// project declares, every lockfile, and every `.modules.yaml` manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    tree: BTreeMap<String, String>,
    bins: BTreeMap<String, Vec<String>>,
    dependency_files: BTreeMap<String, BTreeMap<String, String>>,
    /// The files of every injected workspace package copy held in
    /// `node_modules`, keyed `<importer>/<name>`. A re-import rewrites these,
    /// so the snapshot records them to catch a copy a skipped install left
    /// stale.
    injected_files: BTreeMap<String, BTreeMap<String, String>>,
    lockfiles: BTreeMap<String, String>,
    modules: BTreeMap<String, pnpm_modules_yaml::Modules>,
}

/// What a lockfile records for one project: its importer entry and the
/// package snapshots it reaches, injected workspace packages included.
type ProjectLockfileEntry = (ProjectSnapshot, Option<HashMap<PackageKey, SnapshotEntry>>);

/// Where the selected projects' dependencies resolve from, the commands their
/// `node_modules/.bin` offers, and the entries that record them in the wanted
/// and the current lockfiles.
type SelectionView = (
    BTreeMap<String, String>,
    BTreeMap<String, Vec<String>>,
    BTreeMap<String, [Option<ProjectLockfileEntry>; 2]>,
);

impl Scenario {
    /// A workspace whose `c` depends on its sibling `a`, so a selection reaches
    /// a project it did not name, and whose `b` has a dev dependency.
    fn new(layout: Layout) -> Self {
        let driver = CURRENT_DRIVER.with(|driver| driver.borrow().clone());
        let fixture = WorkspaceFixture::with_lockfile_verification();
        fixture.append_workspace_yaml(&layout.workspace_yaml());
        fixture.write_root_manifest("root", ManifestDeps::default());
        let scenario = Self {
            driver,
            fixture,
            layout,
            oracle_runs: 0,
            local_file_dependency: false,
            local_directory_dependency: false,
            uninstalled_injected_project: false,
        };
        scenario.set_dependencies("a", &json!({ "@pnpm.e2e/foo": "100.0.0" }));
        scenario.write_manifest(
            "b",
            json!({
                "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
                "devDependencies": { "@pnpm.e2e/bar": "100.0.0" },
            }),
        );
        scenario.set_dependencies("c", &json!({ "a": "workspace:*", "@pnpm.e2e/bar": "100.0.0" }));
        scenario
    }

    fn command_at_with<Args, Arg>(
        &self,
        v11_bundle: Option<&OsStr>,
        cwd: &Path,
        args: Args,
    ) -> Output
    where
        Args: IntoIterator<Item = Arg>,
        Arg: AsRef<OsStr>,
    {
        pnpm_at(&self.fixture, v11_bundle, cwd, args)
    }

    fn command_at<Args, Arg>(&self, cwd: &Path, args: Args) -> Output
    where
        Args: IntoIterator<Item = Arg>,
        Arg: AsRef<OsStr>,
    {
        driver_command_at(&self.driver, &self.fixture, cwd, args)
    }

    fn workspace(&self) -> &Path {
        &self.fixture.workspace
    }

    fn manifest_path(&self, project: &str) -> PathBuf {
        self.workspace()
            .join("packages")
            .join(project)
            .join("package.json")
    }

    /// The lockfile that records `project`.
    fn lockfile_of(&self, project: &str) -> PathBuf {
        if self.layout.shared_lockfile {
            self.workspace().join("pnpm-lock.yaml")
        } else {
            self.workspace()
                .join("packages")
                .join(project)
                .join("pnpm-lock.yaml")
        }
    }

    fn set_dependencies(&self, project: &str, dependencies: &Value) {
        self.write_manifest(project, json!({ "dependencies": dependencies }));
    }

    fn write_manifest(&self, project: &str, groups: Value) {
        let path = self.manifest_path(project);
        fs::create_dir_all(path.parent().expect("project dir")).expect("create project dir");
        let mut manifest = json!({ "name": project, "version": "1.0.0", "private": true });
        let Value::Object(groups) = groups else { panic!("the groups must be an object") };
        manifest
            .as_object_mut()
            .expect("a manifest object")
            .extend(groups);
        fs::write(&path, serde_json::to_string_pretty(&manifest).expect("serialize"))
            .expect("write package.json");
    }

    /// Set the top-level `key` of `pnpm-workspace.yaml` to the flow-style
    /// `value`, or remove it.
    fn set_workspace_setting(&self, key: &str, value: Option<&str>) {
        let path = self.workspace().join("pnpm-workspace.yaml");
        let yaml = fs::read_to_string(&path).expect("read pnpm-workspace.yaml");
        let prefix = format!("{key}:");
        let mut lines = yaml
            .lines()
            .filter(|line| !line.starts_with(&prefix))
            .map(str::to_string)
            .collect::<Vec<_>>();
        lines.extend(value.map(|value| format!("{key}: {value}")));
        fs::write(&path, format!("{}\n", lines.join("\n"))).expect("write pnpm-workspace.yaml");
    }

    /// Whether the CLI that runs the next `pnpm install` offers its fast path
    /// in this layout.
    ///
    /// A dedicated lockfile records an injected package's dependencies in its
    /// `file:` snapshot, which the install fast path does not compare, so both
    /// CLIs refuse it (pnpm/tasks#145). With a shared lockfile, v11 also
    /// refuses the install fast path to refresh injected copies (pnpm/pnpm#15679).
    /// v11 refuses it over any local file dependency, unchanged or not, and
    /// both CLIs over a local directory dependency.
    fn offers_next_install_fast_path(&self) -> bool {
        if self.local_directory_dependency {
            return false;
        }
        if self.local_file_dependency && self.next_is_v11() {
            return false;
        }
        if !self.layout.inject_workspace_packages {
            return true;
        }
        self.layout.shared_lockfile && !self.next_is_v11()
    }

    fn next_is_v11(&self) -> bool {
        match &self.driver {
            Driver::V12 => false,
            Driver::V11(_) => true,
            Driver::Mixed { next_v11, .. } => next_v11.get(),
        }
    }

    /// Runs `pnpm install` with `args` and tells whether it took the fast
    /// path, or ran in a layout that never offers it.
    fn install_takes_fast_path(&self, args: &[&str]) -> bool {
        let offered = self.offers_next_install_fast_path();
        self.install(args) || !offered
    }

    /// `pnpm install` with `args`, returning whether it took the fast path:
    /// it said "Already up to date" without starting a resolution or an
    /// import.
    fn install(&self, args: &[&str]) -> bool {
        let output = self.command_at(
            self.workspace(),
            ["install", "--no-frozen-lockfile"].iter().chain(args),
        );
        took_install_fast_path(&output)
    }

    /// Run `node -e ""` through `exec` for `selection` under
    /// `verifyDepsBeforeRun: action`, returning whether the command ran.
    fn exec(&self, selection: &[&str], action: &str) -> bool {
        let args = exec_args(selection, action);
        let check_output = |output: Output| {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                !stderr.contains("left node_modules out of date"),
                "{:?} ({:?}): the install the gate spawned for {selection:?} did not converge:\n{stderr}",
                self.layout,
                self.driver,
            );
            output.status.success()
        };
        if action == "error"
            && let Driver::Mixed { bundle, next_v11 } = &self.driver
        {
            let first_v11 = next_v11.get();
            next_v11.set(!first_v11);
            let first_out = self.command_at_with(
                first_v11.then_some(bundle.as_os_str()),
                self.workspace(),
                &args,
            );
            let first_err = String::from_utf8_lossy(&first_out.stderr).into_owned();
            let first_std = String::from_utf8_lossy(&first_out.stdout).into_owned();
            let first = check_output(first_out);
            let second_out = self.command_at_with(
                (!first_v11).then_some(bundle.as_os_str()),
                self.workspace(),
                &args,
            );
            let second_err = String::from_utf8_lossy(&second_out.stderr).into_owned();
            let second_std = String::from_utf8_lossy(&second_out.stdout).into_owned();
            let second = check_output(second_out);
            if self.uninstalled_injected_project {
                // The CLIs disagree here; the oracle holds v12's verdict.
                return if first_v11 { second } else { first };
            }
            assert_eq!(
                first, second,
                "{:?}: v11 and v12 run gates disagreed for {selection:?} (first_v11={first_v11})\nfirst stdout: {first_std}\nfirst stderr: {first_err}\nsecond stdout: {second_std}\nsecond stderr: {second_err}",
                self.layout,
            );
            return first;
        }
        check_output(self.command_at(self.workspace(), &args))
    }

    /// [`Self::exec`] without a filter, from `project` (`.` for the root).
    fn exec_from(&self, project: &str, action: &str) -> bool {
        let cwd = self.workspace().join(project);
        let args =
            [&*format!("--config.verify-deps-before-run={action}"), "exec", "node", "-e", ""];
        if action == "error"
            && let Driver::Mixed { bundle, next_v11 } = &self.driver
        {
            let first_v11 = next_v11.get();
            next_v11.set(!first_v11);
            let first = self
                .command_at_with(first_v11.then_some(bundle.as_os_str()), &cwd, args)
                .status
                .success();
            let second = self
                .command_at_with((!first_v11).then_some(bundle.as_os_str()), &cwd, args)
                .status
                .success();
            assert_eq!(
                first, second,
                "{:?}: v11 and v12 run gates disagreed from {project} (first_v11={first_v11})",
                self.layout,
            );
            return first;
        }
        self.command_at(&cwd, args).status.success()
    }

    /// Drop the validation records from every state.
    fn strip_validation(&self) {
        for state_path in walk_files(self.workspace())
            .into_iter()
            .filter(|path| path.ends_with("node_modules/.pnpm-workspace-state-v1.json"))
        {
            let mut state: Value =
                serde_json::from_str(&fs::read_to_string(&state_path).expect("read the state"))
                    .expect("parse the state");
            state
                .as_object_mut()
                .expect("a state object")
                .remove("validation");
            fs::write(&state_path, serde_json::to_string_pretty(&state).expect("serialize"))
                .expect("write the state");
        }
    }

    /// Where every dependency of `projects` resolves from in the tree under
    /// `workspace`.
    fn tree(
        workspace: &Path,
        projects: &[&str],
        groups: DependencyGroups,
    ) -> BTreeMap<String, String> {
        let mut resolver = TreeView::new(workspace);
        projects
            .iter()
            .map(|project| {
                let dir = workspace.join("packages").join(project);
                ((*project).to_string(), resolver.project(&dir, groups))
            })
            .collect()
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            tree: Self::tree(self.workspace(), &PROJECTS, DependencyGroups::All),
            bins: workspace_bins(self.workspace()),
            dependency_files: dependency_files(self.workspace()),
            injected_files: injected_dependency_files(self.workspace()),
            lockfiles: workspace_lockfiles(self.workspace()),
            modules: self.modules_manifests(),
        }
    }

    /// Under the mixed driver, the modules manifests without the records
    /// pnpm v11 leaves stale: it merges the previous install's
    /// `hoistedDependencies` into the new ones, so two snapshots can claim one
    /// alias, and a filtered install empties `injectedDeps`. The hoisted
    /// aliases are compared, not the snapshots holding them.
    fn modules_manifests(&self) -> BTreeMap<String, pnpm_modules_yaml::Modules> {
        let mut manifests = workspace_modules_manifests(self.workspace());
        if !matches!(self.driver, Driver::Mixed { .. }) {
            return manifests;
        }
        for modules in manifests.values_mut() {
            let aliases = modules.hoisted_dependencies
                .drain(..)
                .flat_map(|(_, aliases)| aliases)
                .collect();
            modules.hoisted_dependencies = IndexMap::from([(String::new(), aliases)]);
            modules.injected_deps = None;
        }
        manifests
    }

    /// The entries that record `projects` in the wanted and the current
    /// lockfiles.
    fn importers(
        &self,
        workspace: &Path,
        projects: &[&str],
    ) -> BTreeMap<String, [Option<ProjectLockfileEntry>; 2]> {
        projects
            .iter()
            .map(|project| {
                let (dir, importer_id) = if self.layout.shared_lockfile {
                    (workspace.to_path_buf(), format!("packages/{project}"))
                } else {
                    (workspace.join("packages").join(project), ".".into())
                };
                ((*project).to_string(), lockfile_entries(&dir, &importer_id))
            })
            .collect()
    }

    fn selection_view(&self, workspace: &Path, selection: &[&str]) -> SelectionView {
        let mut bins = workspace_bins(workspace);
        bins.retain(|importer, _| {
            selection
                .iter()
                .any(|project| *importer == format!("packages/{project}"))
        });
        (
            Self::tree(workspace, selection, DependencyGroups::Production),
            bins,
            self.importers(workspace, selection),
        )
    }

    /// Clean-installed copy of the sources.
    fn oracle_workspace(&mut self) -> PathBuf {
        self.oracle_runs += 1;
        let copy = self
            .workspace()
            .with_file_name(format!("oracle-{}", self.oracle_runs));
        copy_sources(self.workspace(), &copy);
        let groups = if self.recorded_production_only() {
            DependencyGroups::Production
        } else {
            DependencyGroups::All
        };
        install_and_verify(&self.fixture, &copy, groups, || {
            Self::tree(&copy, &PROJECTS, DependencyGroups::All)
        });
        copy
    }

    /// Whether the last install left the dev dependencies out, so a run gate
    /// holds the tree to a production install.
    fn recorded_production_only(&self) -> bool {
        let candidates = if self.layout.shared_lockfile {
            vec![self.workspace().to_path_buf()]
        } else {
            vec![self.workspace().join("packages/a"), self.workspace().to_path_buf()]
        };
        candidates
            .into_iter()
            .find_map(|state_dir| {
                fs::read_to_string(state_dir.join("node_modules/.pnpm-workspace-state-v1.json"))
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            })
            .is_some_and(|state| state["settings"]["dev"] == false)
    }

    /// The run gate for `selection` lets the command through exactly when
    /// the selection already is what a clean install makes it.
    #[track_caller]
    fn assert_run_gate(&self, oracle: &Path, selection: &[&str], allowed: AllowedRefusal) {
        let passed = self.exec(selection, "error");
        let actual = self.selection_view(self.workspace(), selection);
        let expected = self.selection_view(oracle, selection);
        let current = actual == expected;
        assert!(
            !passed || current,
            "{:?} ({:?}): the run gate for {selection:?} let the command run, but a clean install \
             differs:\n  actual: {actual:#?}\n  expected: {expected:#?}",
            self.layout,
            self.driver,
        );
        let v11_holds_injected_project =
            self.uninstalled_injected_project && matches!(self.driver, Driver::V11(_));
        assert!(
            passed || !current || allowed == AllowedRefusal::Run || v11_holds_injected_project,
            "{:?} ({:?}): the run gate for {selection:?} refused, but a clean install changes nothing \
             for it",
            self.layout,
            self.driver,
        );
    }

    /// `pnpm install` takes its fast path exactly when a full install changes
    /// nothing, and takes it on the next run.
    #[track_caller]
    fn assert_install_gate(&self, oracle: Option<&Path>, allowed: AllowedRefusal) {
        let before = self.snapshot();
        self.assert_initial_install(&before, oracle, allowed);
        let settled = self.snapshot();
        self.assert_repeat_install(&settled, "repeat install");
        if matches!(self.driver, Driver::Mixed { .. }) {
            self.assert_repeat_install(&settled, "cross-CLI repeat install");
        }
        let frozen = self.command_at(self.workspace(), ["install", "--frozen-lockfile"]);
        assert_success(&frozen);
        assert_eq!(
            self.snapshot(),
            settled,
            "{:?} ({:?}): a frozen install must accept and preserve the converged snapshot",
            self.layout,
            self.driver,
        );
        if self.layout.shared_lockfile {
            let dedupe = self.command_at(self.workspace(), ["dedupe", "--check"]);
            assert_success(&dedupe);
        }
    }

    #[track_caller]
    fn assert_initial_install(
        &self,
        before: &Snapshot,
        oracle: Option<&Path>,
        allowed: AllowedRefusal,
    ) {
        let offered = self.offers_next_install_fast_path();
        if self.install(&[]) {
            let after = self.snapshot();
            let mut expected = before.clone();
            if let Some(oracle) = oracle
                && after.lockfiles != before.lockfiles
            {
                expected.lockfiles = workspace_lockfiles(oracle);
            }
            assert_eq!(
                after, expected,
                "{:?} ({:?}): the install fast path modified the snapshot",
                self.layout, self.driver,
            );
            assert!(!self.install(&["--config.optimistic-repeat-install=false"]));
            assert_eq!(
                self.snapshot(),
                expected,
                "{:?} ({:?}): the install fast path was taken, but a full install changes the tree",
                self.layout,
                self.driver,
            );
        } else if allowed != AllowedRefusal::Install && offered {
            assert_ne!(
                self.snapshot(),
                *before,
                "{:?} ({:?}): the install fast path was refused, but the install changed nothing",
                self.layout,
                self.driver,
            );
        }
    }

    #[track_caller]
    fn assert_repeat_install(&self, settled: &Snapshot, description: &str) {
        let raw_modules_before = workspace_raw_modules_manifests(self.workspace());
        let offered = self.offers_next_install_fast_path();
        assert!(
            self.install_takes_fast_path(&[]),
            "{:?} ({:?}): a {description} must take the fast path",
            self.layout,
            self.driver,
        );
        assert_eq!(
            self.snapshot(),
            *settled,
            "{:?} ({:?}): a {description} must be byte-identical",
            self.layout,
            self.driver,
        );
        if offered {
            assert_eq!(
                workspace_raw_modules_manifests(self.workspace()),
                raw_modules_before,
                "{:?} ({:?}): a fast-path {description} must not rewrite .modules.yaml",
                self.layout,
                self.driver,
            );
        }
    }

    /// Every gate over the workspace, then the convergence the install leaves.
    #[track_caller]
    fn check_gates(&mut self) {
        self.check_gates_allowing(AllowedRefusal::None);
    }

    /// [`Self::check_gates`] after an edit to an input outside the manifests.
    #[track_caller]
    fn check_gates_after_a_workspace_input_edit(&mut self) {
        self.check_gates_allowing(AllowedRefusal::Run);
    }

    #[track_caller]
    fn check_gates_allowing(&mut self, allowed: AllowedRefusal) {
        let oracle = self.check_run_gates_allowing(allowed);
        self.assert_install_gate(Some(oracle.as_path()), allowed);
        for selection in [&["a"][..], &["b"], &["c"], &PROJECTS] {
            assert!(
                self.exec(selection, "error"),
                "{:?} ({:?}): the run gate for {selection:?} must pass right after a full install",
                self.layout,
                self.driver,
            );
        }
    }

    /// The run gate of every selection against a clean install, leaving the
    /// workspace as it was. Returns the clean-installed copy.
    #[track_caller]
    fn check_run_gates_allowing(&mut self, allowed: AllowedRefusal) -> PathBuf {
        let oracle = self.oracle_workspace();
        for selection in [&["a"][..], &["b"], &["c"], &PROJECTS] {
            self.assert_run_gate(&oracle, selection, allowed);
        }
        oracle
    }

    /// `exec` under the `install` action, then the properties that action
    /// promises: the command ran, and the gate is quiet on the next run.
    #[track_caller]
    fn exec_installing(&self, selection: &[&str]) {
        assert!(self.exec(selection, "install"), "the gated command must run");
        assert!(
            self.exec(selection, "error"),
            "{:?}: the install the gate spawned for {selection:?} must satisfy the gate",
            self.layout,
        );
        let repeat_count = if matches!(&self.driver, Driver::Mixed { .. }) { 2 } else { 1 };
        for _ in 0..repeat_count {
            let repeat = self.command_at(self.workspace(), exec_args(selection, "install"));
            assert_success(&repeat);
            let records = ndjson_records(&repeat);
            assert!(
                !records
                    .iter()
                    .any(|record| record["name"] == "pnpm:stage"),
                "{:?} ({:?}): the run gate for {selection:?} must be quiet after the install it spawned",
                self.layout,
                self.driver,
            );
        }
    }
}

/// `pnpm` at `cwd`: the v11 bundle when one is given, v12 otherwise.
fn pnpm_at<Args, Arg>(
    fixture: &WorkspaceFixture,
    v11_bundle: Option<&OsStr>,
    cwd: &Path,
    args: Args,
) -> Output
where
    Args: IntoIterator<Item = Arg>,
    Arg: AsRef<OsStr>,
{
    if let Some(bundle) = v11_bundle {
        return fixture.v11_command_at(bundle, cwd, args);
    }
    pnpm_in(cwd)
        .without_ambient_pnpm_config()
        .with_current_dir(cwd)
        .with_env("PNPM_CONFIG_REGISTRY", fixture.registry.mock_instance.url())
        .with_env("XDG_CONFIG_HOME", fixture.workspace.with_file_name("xdg-config"))
        .with_arg("--reporter=ndjson")
        .with_args(args)
        .output()
        .expect("run pnpm")
}

/// `pnpm` at `cwd` through the CLI `driver` picks next.
fn driver_command_at<Args, Arg>(
    driver: &Driver,
    fixture: &WorkspaceFixture,
    cwd: &Path,
    args: Args,
) -> Output
where
    Args: IntoIterator<Item = Arg>,
    Arg: AsRef<OsStr>,
{
    match driver {
        Driver::V12 => pnpm_at(fixture, None, cwd, args),
        Driver::V11(bundle) => pnpm_at(fixture, Some(bundle), cwd, args),
        Driver::Mixed { bundle, next_v11 } => {
            let use_v11 = next_v11.get();
            next_v11.set(!use_v11);
            pnpm_at(fixture, use_v11.then_some(bundle.as_os_str()), cwd, args)
        }
    }
}

/// Whether a successful `pnpm install` took the fast path: it said "Already
/// up to date" without starting a resolution or an import.
fn took_install_fast_path(output: &Output) -> bool {
    assert_success(output);
    let records = ndjson_records(output);
    let up_to_date = records
        .iter()
        .any(|record| record["message"] == "Already up to date");
    let staged = records
        .iter()
        .any(|record| record["name"] == "pnpm:stage");
    up_to_date && !staged
}

/// What the wanted and the current lockfile under `dir` record for
/// `importer_id`.
fn lockfile_entries(dir: &Path, importer_id: &str) -> [Option<ProjectLockfileEntry>; 2] {
    let entry = |lockfile: PathBuf| {
        let mut lockfile = lockfile.is_file().then(|| read_lockfile(&lockfile))?;
        lockfile.importers.retain(|id, _| id == importer_id);
        let importer = lockfile.importers.get(importer_id)?.clone();
        prune_unreachable_packages(&mut lockfile);
        Some((importer, lockfile.snapshots))
    };
    [entry(dir.join("pnpm-lock.yaml")), entry(dir.join("node_modules/.pnpm/lock.yaml"))]
}

/// The directories whose `node_modules` an install links: the root and every
/// project.
fn importer_dirs() -> impl Iterator<Item = String> {
    std::iter::once(".".to_string()).chain(PROJECTS.map(|project| format!("packages/{project}")))
}

/// The entries of every importer's `node_modules/.bin`. An importer without
/// any is left out, so an empty directory counts as a missing one.
fn workspace_bins(workspace: &Path) -> BTreeMap<String, Vec<String>> {
    importer_dirs()
        .filter_map(|importer| {
            let mut names = fs::read_dir(workspace.join(&importer).join("node_modules/.bin"))
                .ok()?
                .map(|entry| {
                    entry
                        .expect("read a .bin entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect::<Vec<_>>();
            names.sort();
            (!names.is_empty()).then_some((importer, names))
        })
        .collect()
}

/// The files of every registry dependency each project declares, keyed by
/// `<project>/<dependency>`: a patch changes them and leaves the version as
/// it was.
fn dependency_files(workspace: &Path) -> BTreeMap<String, BTreeMap<String, String>> {
    PROJECTS
        .iter()
        .flat_map(|project| {
            registry_dependency_dirs(&workspace.join("packages").join(project))
                .into_iter()
                .filter_map(move |(name, dir)| Some((format!("{project}/{name}"), dir?)))
        })
        .map(|(key, dir)| {
            let real = fs::canonicalize(&dir).expect("canonicalize a dependency");
            (key, dir_files(&real))
        })
        .collect()
}

/// Every file under `root` as `relative/path` to its text, skipping any nested
/// `node_modules`.
fn dir_files(root: &Path) -> BTreeMap<String, String> {
    walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|entry| entry.file_name() != "node_modules")
        .map(|entry| entry.expect("walk a dependency"))
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            let relative = entry
                .path()
                .strip_prefix(root)
                .expect("under the dependency")
                .to_string_lossy()
                .replace('\\', "/");
            let text =
                String::from_utf8_lossy(&fs::read(entry.path()).expect("read a dependency file"))
                    .into_owned();
            (relative, text)
        })
        .collect()
}

/// The files of every injected workspace package copy an importer holds in
/// `node_modules`, keyed `<importer>/<name>`. Only dependencies named after a
/// workspace project are considered, since registry dependencies also resolve
/// into the virtual store and [`dependency_files`] already records them.
/// The resolved link is canonicalized first: a linked workspace dependency
/// resolves to its source outside `node_modules` and is left out, an injected
/// one to a real directory inside the virtual store, whose contents a
/// re-import rewrites.
fn injected_dependency_files(workspace: &Path) -> BTreeMap<String, BTreeMap<String, String>> {
    importer_dirs()
        .flat_map(|importer| {
            let project_dir = workspace.join(&importer);
            let manifest: Value = fs::read_to_string(project_dir.join("package.json"))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or(Value::Null);
            ["dependencies", "optionalDependencies", "devDependencies"]
                .iter()
                .filter_map(|group| manifest[*group].as_object())
                .map(Map::keys)
                .flat_map(std::iter::Iterator::cloned)
                .filter(|name| PROJECTS.contains(&name.as_str()))
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(move |name| {
                    let dir = _utils::resolve_node_modules_package(&project_dir, &name)?;
                    let real = fs::canonicalize(&dir).ok()?;
                    if !real.is_dir()
                        || !real
                            .components()
                            .any(|part| part.as_os_str() == "node_modules")
                    {
                        return None;
                    }
                    Some((format!("{importer}/{name}"), dir_files(&real)))
                })
        })
        .collect()
}

fn exec_args(selection: &[&str], action: &str) -> Vec<String> {
    let mut args = vec![format!("--config.verify-deps-before-run={action}")];
    for project in selection {
        args.push("--filter".to_string());
        args.push((*project).to_string());
    }
    args.extend(["exec", "node", "-e", ""].map(str::to_string));
    args
}

/// Overwrite `path` with `contents`, keeping the mtime it had: what `cp -p`,
/// `rsync -a`, an archive extraction, or a Docker `COPY` of an older file
/// leaves behind.
fn write_keeping_mtime(path: &Path, contents: &str) {
    let mtime =
        fs::metadata(path).and_then(|metadata| metadata.modified()).expect("read the mtime");
    fs::write(path, contents).expect("write the file");
    set_mtime(path, mtime);
}

fn rewrite_unchanged(path: &Path) {
    let contents = fs::read(path).expect("read the file");
    fs::write(path, contents).expect("rewrite the file");
}

fn set_mtime(path: &Path, mtime: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(mtime))
        .expect("set the mtime");
}

fn install_and_verify<Tree: std::fmt::Debug + PartialEq>(
    fixture: &WorkspaceFixture,
    workspace: &Path,
    groups: DependencyGroups,
    tree: impl Fn() -> Tree,
) {
    let install = |args: &[&str]| {
        let groups: &[&str] = match groups {
            DependencyGroups::All => &[],
            DependencyGroups::Production => &["--prod"],
        };
        assert_success(&fixture.command_at(workspace, args.iter().chain(groups)));
    };
    install(&["install", "--no-frozen-lockfile"]);
    let expected_tree = tree();
    let expected_lockfiles = workspace_lockfiles(workspace);
    fixture.clear_lockfile_verification();
    install(&["install", "--frozen-lockfile", "--config.optimistic-repeat-install=false"]);
    assert_eq!(tree(), expected_tree);
    assert_eq!(workspace_lockfiles(workspace), expected_lockfiles);
}

fn fetch_then_offline_frozen_install(layout: Layout) {
    let scenario = Scenario::new(layout);
    let seed = scenario.workspace();
    assert_success(&scenario.fixture.command_at(
        seed,
        [
            "install",
            "--no-frozen-lockfile",
            "--store-dir",
            "../seed-store",
            "--config.cache-dir=../seed-cache",
        ],
    ));
    let workspace = &seed.with_file_name("offline");
    if layout.shared_lockfile {
        fs::create_dir(workspace).unwrap();
        for name in [".npmrc", "pnpm-workspace.yaml", "pnpm-lock.yaml"] {
            fs::copy(seed.join(name), workspace.join(name)).unwrap();
        }
        assert_success(&scenario.fixture.command_at(workspace, ["fetch"]));
        fs::copy(seed.join("package.json"), workspace.join("package.json")).unwrap();
        copy_sources(&seed.join("packages"), &workspace.join("packages"));
    } else {
        copy_sources(seed, workspace);
        assert_success(&scenario.fixture.command_at(workspace, ["-r", "fetch"]));
    }
    let offline_install = || {
        assert_success(&scenario.fixture.command_at(
            workspace,
            [
                "install",
                "--offline",
                "--frozen-lockfile",
                "--config.optimistic-repeat-install=false",
            ],
        ));
        assert_eq!(workspace_lockfiles(workspace), workspace_lockfiles(seed));
        assert_eq!(
            Scenario::tree(workspace, &PROJECTS, DependencyGroups::All),
            Scenario::tree(seed, &PROJECTS, DependencyGroups::All),
        );
        assert_eq!(workspace_bins(workspace), workspace_bins(seed));
    };
    // Preserve fetch's registry verdict across workspace discovery (pnpm/pnpm#18409).
    offline_install();
    scenario.fixture.clear_lockfile_verification();
    offline_install();
}

fn a_full_install_converges(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    assert!(!scenario.install(&[]));
    scenario.check_gates();
}

/// pnpm/pnpm#17011: a pull changes two projects, and a filtered command
/// installs only one of them.
fn a_pull_then_a_filtered_command_for_one_project(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    for project in ["a", "b"] {
        scenario.set_dependencies(
            project,
            &json!({ "@pnpm.e2e/foo": "100.0.0", "@pnpm.e2e/bar": "100.0.0" }),
        );
    }
    scenario.install(&["--lockfile-only"]);
    scenario.exec_installing(&["a"]);
    scenario.check_gates();
}

fn a_filtered_install_into_a_fresh_workspace(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&["--filter", "b"]);
    scenario.check_gates();
}

fn a_filtered_install_then_a_deleted_lockfile(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&["--filter", "b"]);
    fs::remove_file(scenario.lockfile_of("b")).expect("delete the lockfile");
    // pnpm v11 uses the current lockfile as a stand-in without writing the
    // wanted one, so only v12's refusal and restoring install are asserted.
    if matches!(&scenario.driver, Driver::V12) {
        assert!(
            !scenario.exec(&["b"], "error"),
            "{:?}: the run gate must refuse a missing lockfile",
            scenario.layout,
        );
        scenario.exec_installing(&["b"]);
    } else {
        scenario.install(&[]);
    }
    scenario.check_gates();
}

fn a_filtered_install_an_edit_then_a_deleted_lockfile(layout: Layout) {
    for project in ["a", "b", "c"] {
        let mut scenario = Scenario::new(layout);
        scenario.install(&[]);
        scenario.install(&["--filter", project]);
        scenario.set_dependencies(project, &json!({ "@pnpm.e2e/foo": "100.0.0" }));
        if matches!(scenario.driver, Driver::V12) {
            fs::remove_file(scenario.lockfile_of(project)).expect("delete the lockfile");
        }
        scenario.check_gates_after_a_workspace_input_edit();
    }
}

/// A filtered install for `c` installs its workspace dependency `a` too.
fn a_filtered_install_reaching_a_workspace_dependency(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&["--filter", "c"]);
    scenario.uninstalled_injected_project =
        layout.inject_workspace_packages && layout.shared_lockfile;
    assert!(
        scenario.install_takes_fast_path(&["--filter", "c"]),
        "{layout:?}: a repeat of the same filtered install must take the fast path",
    );
    scenario.check_gates();
}

/// An edit to a project the next filtered install does not select.
fn an_edit_outside_the_next_filtered_install(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    scenario.set_dependencies("b", &json!({ "@pnpm.e2e/bar": "100.0.0" }));
    scenario.install(&["--filter", "a"]);
    scenario.check_gates();
}

fn filtered_commands_for_every_project_after_a_pull(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    scenario.set_dependencies("a", &json!({ "@pnpm.e2e/bar": "100.0.0" }));
    scenario.set_dependencies("b", &json!({ "@pnpm.e2e/foo": "100.0.0" }));
    scenario.install(&["--lockfile-only"]);
    for project in PROJECTS {
        scenario.exec_installing(&[project]);
    }
    assert!(
        scenario.install_takes_fast_path(&[]),
        "{layout:?}: once every project was installed, a full install has nothing to do",
    );
    scenario.check_gates();
}

/// A rewrite that keeps the content, as `touch`, a `git checkout` of the same
/// blob, or a formatter that changed nothing leaves.
fn rewritten_but_unchanged_inputs_keep_the_fast_path(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    rewrite_unchanged(&scenario.lockfile_of("a"));
    rewrite_unchanged(&scenario.manifest_path("a"));
    assert!(
        scenario.install_takes_fast_path(&[]),
        "{layout:?}: unchanged inputs keep the fast path",
    );
    scenario.check_gates();
}

/// An edit that leaves the manifest's mtime where it was.
fn a_manifest_edit_that_keeps_its_mtime(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    let path = scenario.manifest_path("b");
    let edited = fs::read_to_string(&path)
        .expect("read package.json")
        .replace("@pnpm.e2e/pkg-with-1-dep", "@pnpm.e2e/foo");
    write_keeping_mtime(&path, &edited);
    scenario.check_gates();
}

/// A manifest and a lockfile swapped for ones whose mtimes predate the last
/// install, as restoring both from an older checkout leaves them.
fn a_lockfile_swap_that_keeps_an_older_mtime(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    let lockfile = scenario.lockfile_of("b");
    let manifest = scenario.manifest_path("b");
    let original = fs::read_to_string(&manifest).expect("read the manifest");
    scenario.set_dependencies("b", &json!({ "@pnpm.e2e/foo": "100.0.0" }));
    let edited = fs::read_to_string(&manifest).expect("read the manifest");
    scenario.install(&["--lockfile-only"]);
    let swapped = fs::read_to_string(&lockfile).expect("read the lockfile");
    fs::write(&manifest, &original).expect("restore the manifest");
    scenario.install(&[]);
    fs::write(&lockfile, &swapped).expect("swap the lockfile");
    fs::write(&manifest, &edited).expect("swap the manifest");
    let an_hour_ago = SystemTime::now() - Duration::from_hours(1);
    set_mtime(&lockfile, an_hour_ago);
    set_mtime(&manifest, an_hour_ago);
    scenario.check_gates();
}

/// The install an unfiltered command spawns covers the whole workspace, so a
/// project another filtered install left out is installed only where the
/// command needs it.
fn an_unfiltered_command_after_a_filtered_install_of_another_project(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&["--filter", "b"]);
    assert!(
        scenario.exec_from("packages/b", "error"),
        "{layout:?}: a command in the installed project does not need the projects the install \
         left out",
    );
    assert!(
        !scenario.exec_from("packages/a", "error"),
        "{layout:?}: a command in a project the filtered install left out needs it installed",
    );
    assert!(scenario.exec_from("packages/a", "install"), "the gated command must run");
    assert!(scenario.exec_from("packages/a", "error"), "the gate's install must satisfy it");
    scenario.check_gates();
}

/// A root script may act on every project, so an unfiltered command from the
/// root is held to an edit anywhere in a workspace with one lockfile.
fn a_root_command_after_an_edit_in_a_project(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    scenario.set_dependencies("b", &json!({ "@pnpm.e2e/bar": "100.0.0" }));
    if layout.shared_lockfile {
        assert!(!scenario.exec_from(".", "error"), "{layout:?}: the edited project is stale");
        assert!(scenario.exec_from(".", "install"), "the gated command must run");
        assert!(scenario.exec_from(".", "error"), "the gate's install must satisfy it");
    }
    scenario.check_gates();
}

/// A state without validation records is proven again from the lockfiles once
/// and then recorded. After a filtered install the install gate refuses it
/// outright: the current lockfile cannot show which projects that install
/// left out.
fn a_state_without_validation_records(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    scenario.strip_validation();
    scenario.check_gates();

    scenario.set_dependencies("b", &json!({ "@pnpm.e2e/bar": "100.0.0" }));
    scenario.install(&["--filter", "a"]);
    scenario.strip_validation();
    scenario.check_gates_allowing(AllowedRefusal::Install);
}

/// A production install leaves the dev dependencies out, and an install of
/// every group after it adds them.
fn a_production_install_then_every_group(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&["--prod"]);
    scenario.check_gates();
}

/// A workspace root without a manifest is no importer.
fn a_workspace_without_a_root_manifest(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    fs::remove_file(scenario.workspace().join("package.json")).expect("remove the root manifest");
    scenario.install(&["--filter", "a"]);
    scenario.check_gates();
    scenario.set_dependencies("b", &json!({ "@pnpm.e2e/bar": "100.0.0" }));
    scenario.check_gates();
}

/// `overrides` added, changed, and removed.
fn overrides_edited(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    for overrides in [
        Some("{ '@pnpm.e2e/dep-of-pkg-with-1-dep': '100.1.0' }"),
        Some("{ '@pnpm.e2e/dep-of-pkg-with-1-dep': '101.0.0' }"),
        None,
    ] {
        scenario.set_workspace_setting("overrides", overrides);
        scenario.check_gates_after_a_workspace_input_edit();
    }
}

/// A `readPackage` hook that adds a dependency at `{version}` to
/// `@pnpm.e2e/foo`.
const PNPMFILE_ADDING_A_DEPENDENCY: &str = "module.exports = { hooks: { readPackage (pkg) {
  if (pkg.name === '@pnpm.e2e/foo') {
    pkg.dependencies = { ...pkg.dependencies, '@pnpm.e2e/dep-of-pkg-with-1-dep': '{version}' }
  }
  return pkg
} } }
";

/// A `readPackage` hook added, changed, and removed.
fn a_pnpmfile_hook_edited(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    let pnpmfile = scenario.workspace().join(".pnpmfile.cjs");
    for added_version in ["100.0.0", "101.0.0"] {
        fs::write(&pnpmfile, PNPMFILE_ADDING_A_DEPENDENCY.replace("{version}", added_version))
            .expect("write the pnpmfile");
        scenario.check_gates_after_a_workspace_input_edit();
    }
    fs::remove_file(&pnpmfile).expect("remove the pnpmfile");
    scenario.check_gates_after_a_workspace_input_edit();
}

/// A `readPackage` hook that rewrites a workspace project's own specifier of
/// `a`. It maps `workspace:*` too, so a manifest can declare the specifier the
/// lockfile records while the hook resolves another one.
const PNPMFILE_REWRITING_A_PROJECT_SPECIFIER: &str =
    "module.exports = { hooks: { readPackage (pkg) {
  const rewritten = { '*': 'workspace:*', 'workspace:*': 'workspace:^' }[pkg.dependencies?.a]
  if (rewritten) pkg.dependencies.a = rewritten
  return pkg
} } }
";

/// A `readPackage` hook that rewrites `c`'s specifier of its sibling `a`, then
/// edits to that specifier, then an edit to `c` that leaves its dependencies
/// alone.
fn a_pnpmfile_hook_rewriting_a_project_specifier(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    fs::write(scenario.workspace().join(".pnpmfile.cjs"), PNPMFILE_REWRITING_A_PROJECT_SPECIFIER)
        .expect("write the pnpmfile");
    scenario.check_gates_after_a_workspace_input_edit();
    let dependencies = |specifier| json!({ "a": specifier, "@pnpm.e2e/bar": "100.0.0" });
    for specifier in ["*", "workspace:*"] {
        scenario.set_dependencies("c", &dependencies(specifier));
        scenario.check_gates();
    }
    scenario.write_manifest(
        "c",
        json!({ "description": "edited", "dependencies": dependencies("workspace:*") }),
    );
    scenario.check_gates();
}

/// A `packageExtensions` entry that adds a dependency to the workspace project
/// `c`, then an edit to `c` that leaves its dependencies alone.
fn a_package_extension_of_a_project_then_an_edit(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    scenario.set_workspace_setting(
        "packageExtensions",
        Some("{ c: { dependencies: { '@pnpm.e2e/foo': '100.0.0' } } }"),
    );
    scenario.check_gates_after_a_workspace_input_edit();
    scenario.write_manifest(
        "c",
        json!({
            "description": "edited",
            "dependencies": { "a": "workspace:*", "@pnpm.e2e/bar": "100.0.0" },
        }),
    );
    scenario.check_gates();
}

/// A `readPackage` hook that gives `a` a dependency on a local tarball no
/// manifest declares.
const PNPMFILE_ADDING_A_LOCAL_TARBALL: &str = "module.exports = { hooks: { readPackage (pkg) {
  if (pkg.name === 'a') pkg.dependencies = { ...pkg.dependencies, 'local-pkg': 'file:../../vendor/local-pkg.tgz' }
  return pkg
} } }
";

/// A local tarball that only a `readPackage` hook depends on, replaced with
/// other contents.
fn a_local_tarball_a_hook_adds_then_replaced(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    let tarball = scenario.workspace().join("vendor/local-pkg.tgz");
    let write_tarball = |version: &str| {
        fs::create_dir_all(tarball.parent().expect("vendor dir")).expect("create vendor dir");
        fs::write(
            &tarball,
            pnpm_testing_utils_registry::fixtures::tarball_with_manifest(
                &json!({ "name": "local-pkg", "version": version }),
            ),
        )
        .expect("write the local tarball");
    };
    write_tarball("1.0.0");
    fs::write(scenario.workspace().join(".pnpmfile.cjs"), PNPMFILE_ADDING_A_LOCAL_TARBALL)
        .expect("write the pnpmfile");
    scenario.install(&[]);
    scenario.local_file_dependency = true;
    scenario.check_gates();
    write_tarball("1.0.1");
    scenario.check_gates_after_a_workspace_input_edit();
}

/// `patchedDependencies` added, its patch file edited, and the entry removed.
fn a_patch_added_edited_and_removed(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.set_dependencies("a", &json!({ "@pnpm.e2e/foo": "100.0.0", "is-positive": "1.0.0" }));
    scenario.install(&[]);
    let patch = scenario.workspace().join("patches/is-positive@1.0.0.patch");
    fs::create_dir_all(patch.parent().expect("patches dir")).expect("create the patches dir");
    fs::write(&patch, crate::repeat_install::IS_POSITIVE_PATCH).expect("write the patch");
    scenario.set_workspace_setting(
        "patchedDependencies",
        Some("{ 'is-positive@1.0.0': 'patches/is-positive@1.0.0.patch' }"),
    );
    scenario.check_gates_after_a_workspace_input_edit();
    let edited = crate::repeat_install::IS_POSITIVE_PATCH.replace("// patched", "// patched again");
    fs::write(&patch, edited).expect("edit the patch");
    scenario.check_gates_after_a_workspace_input_edit();
    scenario.set_workspace_setting("patchedDependencies", None);
    scenario.check_gates_after_a_workspace_input_edit();
}

/// `dedupePeers` turned on and off with a peer dependency in the tree.
fn dedupe_peers_toggled(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.write_manifest(
        "b",
        json!({
            "dependencies": {
                "@pnpm.e2e/abc-parent-with-ab": "1.0.0",
                "@pnpm.e2e/peer-c": "1.0.0",
            },
            "devDependencies": { "@pnpm.e2e/bar": "100.0.0" },
        }),
    );
    scenario.install(&[]);
    for dedupe_peers in [Some("true"), None] {
        scenario.set_workspace_setting("dedupePeers", dedupe_peers);
        scenario.check_gates_after_a_workspace_input_edit();
    }
}

/// A workspace project's command renamed, which its dependent `c` links.
fn a_workspace_bin_renamed(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    fs::create_dir_all(scenario.workspace().join("packages/a")).expect("create project a");
    fs::write(scenario.workspace().join("packages/a/tool.js"), "#!/usr/bin/env node\n")
        .expect("write the command");
    let declare_command = |scenario: &Scenario, command: &str| {
        scenario.write_manifest(
            "a",
            json!({
                "dependencies": { "@pnpm.e2e/foo": "100.0.0" },
                "bin": { command: "tool.js" },
            }),
        );
    };
    // The hoisted linker places a dependency it hoists to the root, with its
    // commands in the root's `.bin`, which is on the PATH of `c`'s scripts.
    let links = |scenario: &Scenario, command: &str| {
        let bins = workspace_bins(scenario.workspace());
        ["packages/c", "."]
            .iter()
            .filter_map(|importer| bins.get(*importer))
            .flatten()
            .any(|name| name.starts_with(command))
    };
    declare_command(&scenario, "a-tool");
    scenario.install(&[]);
    assert!(links(&scenario, "a-tool"), "{layout:?}: c links the command of its dependency a");
    declare_command(&scenario, "a-cli");
    // The gate holds a changed command to the project that declares it, so
    // the run gate for `a` refuses too.
    scenario.check_gates_allowing(AllowedRefusal::Run);
    assert!(links(&scenario, "a-cli"), "{layout:?}: c links the renamed command");
    assert!(!links(&scenario, "a-tool"), "{layout:?}: c no longer links the old command");
}

/// The `@pnpm.e2e` scope routed to a registry that does not serve the
/// version `b` locked.
///
/// The routes a lockfile was resolved through live in the workspace state,
/// which the oracle, a copy without `node_modules`, does not have. So the
/// install in place is the install gate's oracle here, and the run gate
/// leaves the move to it.
fn a_scope_route_moved(layout: Layout) {
    let scenario = Scenario::new(layout);
    let old_registry = scenario.fixture.registry.mock_instance.url().to_string();
    scenario.set_workspace_setting(
        "registries",
        Some(&format!("{{ '@pnpm.e2e': '{old_registry}' }}")),
    );
    scenario.install(&[]);
    let locked_version = read_lockfile(&scenario.lockfile_of("b")).packages
        .into_iter()
        .flatten()
        .find(|(key, _)| key.name.to_string() == "@pnpm.e2e/dep-of-pkg-with-1-dep")
        .map(|(key, _)| key.suffix.to_string())
        .expect("b locks @pnpm.e2e/dep-of-pkg-with-1-dep");
    let new_registry = TestRegistry::start_with_own_storage(
        scenario
            .workspace()
            .parent()
            .expect("the fixture root"),
    );
    new_registry.remove_version("@pnpm.e2e/dep-of-pkg-with-1-dep", &locked_version);
    scenario.set_workspace_setting(
        "registries",
        Some(&format!("{{ '@pnpm.e2e': '{}' }}", new_registry.url())),
    );
    // pnpm v11 holds the run gate to the recorded routes, so only v12's
    // verdict is asserted.
    if matches!(scenario.driver, Driver::V12) {
        assert!(
            scenario.exec(&["b"], "error"),
            "{layout:?}: b's script runs from the installed tree, whichever registry its scope routes to",
        );
    }
    scenario.assert_install_gate(None, AllowedRefusal::None);
    for selection in [&["a"][..], &["b"], &["c"], &PROJECTS] {
        assert!(
            scenario.exec(selection, "error"),
            "{layout:?}: the run gate for {selection:?} must pass right after a full install",
        );
    }
}

/// Edits to `b`, its dependencies first, each kept by the next.
fn manifest_fields_edited(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    let mut manifest = json!({
        "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
        "devDependencies": { "@pnpm.e2e/bar": "100.0.0" },
    });
    for (field, value, allowed) in [
        ("dependencies", json!({ "@pnpm.e2e/foo": "100.0.0" }), AllowedRefusal::None),
        ("description", json!("edited"), AllowedRefusal::None),
        ("scripts", json!({ "build": r#"node -e """# }), AllowedRefusal::None),
        ("version", json!("1.0.1"), AllowedRefusal::None),
        ("engines", json!({ "node": ">=1" }), AllowedRefusal::None),
    ] {
        manifest[field] = value;
        scenario.write_manifest("b", manifest.clone());
        scenario.check_gates_allowing(allowed);
    }
}

/// A local directory dependency of `c` that is no workspace project, then a
/// dependency added to its manifest.
fn a_local_directory_edited(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    let directory = scenario.workspace().join("vendor/local-dir");
    let write_manifest = |dependencies: &Value| {
        let manifest =
            json!({ "name": "local-dir", "version": "1.0.0", "dependencies": dependencies });
        fs::write(directory.join("package.json"), manifest.to_string())
            .expect("write the local directory's manifest");
    };
    fs::create_dir_all(&directory).expect("create the local directory");
    write_manifest(&json!({}));
    scenario.set_dependencies(
        "c",
        &json!({
            "a": "workspace:*",
            "@pnpm.e2e/bar": "100.0.0",
            "local-dir": "file:../../vendor/local-dir",
        }),
    );
    scenario.install(&[]);
    scenario.local_file_dependency = true;
    scenario.local_directory_dependency = true;
    scenario.check_gates();
    write_manifest(&json!({ "@pnpm.e2e/foo": "100.0.0" }));
    scenario.check_gates_after_a_workspace_input_edit();
}

/// A comment added to the file at `relative`, which changes no setting.
fn a_comment_added(layout: Layout, relative: &str) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    let path = scenario.workspace().join(relative);
    let mut text = fs::read_to_string(&path).expect("read the file");
    text.push_str("# a comment\n");
    fs::write(&path, text).expect("write the file");
    scenario.check_gates();
}

fn a_comment_added_to_the_npmrc(layout: Layout) {
    a_comment_added(layout, ".npmrc");
}

fn a_comment_added_to_the_workspace_manifest(layout: Layout) {
    a_comment_added(layout, "pnpm-workspace.yaml");
}

fn a_project_added(layout: Layout) {
    let mut scenario = Scenario::new(layout);
    scenario.install(&[]);
    scenario.set_dependencies("d", &json!({ "@pnpm.e2e/foo": "100.0.0" }));
    scenario.check_gates_after_a_workspace_input_edit();
}

const fn edits_of(input: Input) -> fn(Layout) {
    match input {
        Input::Manifest => manifest_fields_edited,
        Input::Lockfile => a_lockfile_swap_that_keeps_an_older_mtime,
        Input::Pnpmfile => a_pnpmfile_hook_edited,
        Input::PatchFile => a_patch_added_edited_and_removed,
        Input::LocalTarball => a_local_tarball_a_hook_adds_then_replaced,
        Input::LocalDirectory => a_local_directory_edited,
        Input::Npmrc => a_comment_added_to_the_npmrc,
        Input::WorkspaceManifest => a_comment_added_to_the_workspace_manifest,
        Input::ProjectDirectories => a_project_added,
    }
}

mod generated;
mod inputs;
mod lone_project;

macro_rules! matrix {
    ($($module:ident: $layout:expr,)*) => {
        $(
            mod $module {
                use super::Layout;

                const LAYOUT: Layout = $layout;

                #[test]
                fn fetch_then_offline_frozen_install() {
                    super::fetch_then_offline_frozen_install(LAYOUT);
                }

                matrix!(@tests
                    a_full_install_converges,
                    a_pull_then_a_filtered_command_for_one_project,
                    a_filtered_install_into_a_fresh_workspace,
                    a_filtered_install_then_a_deleted_lockfile,
                    a_filtered_install_an_edit_then_a_deleted_lockfile,
                    a_filtered_install_reaching_a_workspace_dependency,
                    an_edit_outside_the_next_filtered_install,
                    filtered_commands_for_every_project_after_a_pull,
                    rewritten_but_unchanged_inputs_keep_the_fast_path,
                    a_manifest_edit_that_keeps_its_mtime,
                    an_unfiltered_command_after_a_filtered_install_of_another_project,
                    a_root_command_after_an_edit_in_a_project,
                    a_state_without_validation_records,
                    a_production_install_then_every_group,
                    a_workspace_without_a_root_manifest,
                    overrides_edited,
                    a_pnpmfile_hook_rewriting_a_project_specifier,
                    a_package_extension_of_a_project_then_an_edit,
                    dedupe_peers_toggled,
                    a_workspace_bin_renamed,
                    a_scope_route_moved,
                );

                matrix!(@inputs
                    an_edit_to_a_manifest: Manifest,
                    an_edit_to_a_lockfile: Lockfile,
                    an_edit_to_a_pnpmfile: Pnpmfile,
                    an_edit_to_a_patch_file: PatchFile,
                    an_edit_to_a_local_tarball: LocalTarball,
                    an_edit_to_a_local_directory: LocalDirectory,
                    an_edit_to_the_npmrc: Npmrc,
                    an_edit_to_the_workspace_manifest: WorkspaceManifest,
                    an_edit_to_the_project_directories: ProjectDirectories,
                );
            }
        )*
    };
    (@tests $($scenario:ident,)*) => {
        $(
            #[test]
            fn $scenario() {
                super::run_across_drivers(LAYOUT, super::$scenario);
            }
        )*
    };
    (@inputs $($test:ident: $input:ident,)*) => {
        // Every input has a test: the match fails to compile without one.
        const _: fn(super::Input) = |input| match input {
            $(super::Input::$input => {})*
        };

        $(
            #[test]
            fn $test() {
                super::run_across_drivers(LAYOUT, super::edits_of(super::Input::$input));
            }
        )*
    };
}

matrix! {
    isolated: Layout {
        hoisted: false,
        shared_lockfile: true,
        inject_workspace_packages: false,
    },
    isolated_injected: Layout {
        hoisted: false,
        shared_lockfile: true,
        inject_workspace_packages: true,
    },
    isolated_dedicated_lockfiles: Layout {
        hoisted: false,
        shared_lockfile: false,
        inject_workspace_packages: false,
    },
    isolated_dedicated_lockfiles_injected: Layout {
        hoisted: false,
        shared_lockfile: false,
        inject_workspace_packages: true,
    },
    hoisted: Layout {
        hoisted: true,
        shared_lockfile: true,
        inject_workspace_packages: false,
    },
    hoisted_injected: Layout {
        hoisted: true,
        shared_lockfile: true,
        inject_workspace_packages: true,
    },
    hoisted_dedicated_lockfiles: Layout {
        hoisted: true,
        shared_lockfile: false,
        inject_workspace_packages: false,
    },
    hoisted_dedicated_lockfiles_injected: Layout {
        hoisted: true,
        shared_lockfile: false,
        inject_workspace_packages: true,
    },
}

#[test]
fn ci_and_auto_dedupe_gate_converges_across_v11_and_v12() {
    let layout = Layout { hoisted: false, shared_lockfile: true, inject_workspace_packages: false };
    CURRENT_DRIVER.with(|driver| *driver.borrow_mut() = Driver::V12);
    let scenario = Scenario::new(layout);
    scenario.fixture.append_workspace_yaml("autoDedupe: true\n");

    let run_in_ci = |v11_bundle: Option<&OsStr>, args: &[&str]| {
        let command = if let Some(bundle) = v11_bundle {
            Command::new("node").with_arg(bundle).with_arg("--config.confirm-modules-purge=false")
        } else {
            pnpm_in(scenario.workspace())
        };
        command
            .without_ambient_pnpm_config()
            .with_current_dir(scenario.workspace())
            .with_env("CI", "true")
            .with_env("PNPM_CONFIG_CI", "true")
            .with_env("PNPM_CONFIG_REGISTRY", scenario.fixture.registry.mock_instance.url())
            .with_env("XDG_CONFIG_HOME", scenario.fixture.workspace.with_file_name("xdg-config"))
            .with_arg("--reporter=ndjson")
            .with_args(args)
            .output()
            .expect("run pnpm in CI")
    };

    let first_ci = run_in_ci(None, &["install", "--no-frozen-lockfile"]);
    assert_success(&first_ci);
    let second_ci = run_in_ci(None, &["install", "--no-frozen-lockfile"]);
    assert_success(&second_ci);
    let records = ndjson_records(&second_ci);
    assert!(
        records
            .iter()
            .any(|record| record["message"] == "Already up to date")
            && !records
                .iter()
                .any(|record| record["name"] == "pnpm:stage"),
        "v12 repeat install in CI with autoDedupe: true must take the fast path",
    );
    let ci_exec =
        run_in_ci(None, &["--config.verify-deps-before-run=error", "exec", "node", "-e", ""]);
    assert_success(&ci_exec);
    if let Some(bundle) = read_v11_bundle_path() {
        let v11_ci_repeat = run_in_ci(Some(&bundle), &["install", "--no-frozen-lockfile"]);
        assert_success(&v11_ci_repeat);
        let v11_ci_records = ndjson_records(&v11_ci_repeat);
        assert!(
            v11_ci_records
                .iter()
                .any(|record| record["message"] == "Already up to date")
                && !v11_ci_records
                    .iter()
                    .any(|record| record["name"] == "pnpm:stage"),
            "v11 repeat install in CI after v12 CI install must take the fast path",
        );
        let v11_ci_exec = run_in_ci(
            Some(&bundle),
            &["--config.verify-deps-before-run=error", "exec", "node", "-e", ""],
        );
        assert_success(&v11_ci_exec);
    }

    // Outside CI, v12 records `autoDedupe: true` in `pnpm-state.yaml`; v11 must
    // accept that state on its fast path and preserve `autoDedupe: true` when it
    // rewrites the state file so a subsequent v12 gate still converges.
    assert!(scenario.install(&[]));
    if let Some(bundle) = read_v11_bundle_path() {
        let v11_repeat = scenario.command_at_with(
            Some(&bundle),
            scenario.workspace(),
            ["install", "--no-frozen-lockfile"],
        );
        assert_success(&v11_repeat);
        let v11_records = ndjson_records(&v11_repeat);
        assert!(
            v11_records
                .iter()
                .any(|record| record["message"] == "Already up to date")
                && !v11_records
                    .iter()
                    .any(|record| record["name"] == "pnpm:stage"),
            "v11 repeat install must accept v12's recorded autoDedupe setting",
        );

        scenario.set_dependencies("a", &json!({ "@pnpm.e2e/bar": "100.0.0" }));
        let v11_filtered = scenario.command_at_with(
            Some(&bundle),
            scenario.workspace(),
            ["install", "--no-frozen-lockfile", "--filter", "a"],
        );
        assert_success(&v11_filtered);

        assert!(
            scenario.install(&["--filter", "a"]),
            "v12 filtered repeat install must take the fast path after v11 rewrote pnpm-state.yaml",
        );
        assert!(
            scenario.exec(&["a"], "error"),
            "v12 verifyDepsBeforeRun=error must pass after v11 rewrote pnpm-state.yaml",
        );
    }
}

#[test]
fn verify_deps_install_forwards_lockfile_dir_and_converges() {
    let layout = Layout { hoisted: false, shared_lockfile: true, inject_workspace_packages: false };
    run_across_drivers(layout, |layout| {
        let scenario = Scenario::new(layout);
        scenario.write_manifest(
            "a",
            json!({
                "dependencies": {
                    "@pnpm.e2e/foo": "100.0.0"
                },
                "scripts": {
                    "test": r#"node -e "require('@pnpm.e2e/foo/package.json')""#
                }
            }),
        );
        let project_dir = scenario
            .workspace()
            .join("packages")
            .join("a");
        let lockfile_dir = scenario.workspace().with_file_name("shared-lockfile-dir");
        let _ = fs::remove_dir_all(&lockfile_dir);
        fs::create_dir_all(&lockfile_dir).expect("create lockfile dir");
        let lockfile_dir = lockfile_dir.canonicalize().unwrap_or(lockfile_dir);

        let lockfile_dir_arg = format!("--lockfile-dir={}", lockfile_dir.display());
        let first_run = scenario.command_at(
            &project_dir,
            [lockfile_dir_arg.as_str(), "--config.verify-deps-before-run=install", "run", "test"],
        );
        assert_success(&first_run);
        assert!(
            lockfile_dir.join("pnpm-lock.yaml").is_file(),
            "spawned install must write pnpm-lock.yaml in --lockfile-dir",
        );
        assert!(
            !scenario
                .workspace()
                .join("pnpm-lock.yaml")
                .exists()
                && !project_dir.join("pnpm-lock.yaml").exists(),
            "spawned install must not write pnpm-lock.yaml in the workspace or project directory",
        );
        assert!(
            lockfile_dir
                .join("node_modules")
                .join(".pnpm-workspace-state-v1.json")
                .is_file(),
            "spawned install must write workspace state under --lockfile-dir",
        );

        let second_run = scenario.command_at(
            &project_dir,
            [lockfile_dir_arg.as_str(), "--config.verify-deps-before-run=error", "run", "test"],
        );
        assert_success(&second_run);
    });
}
