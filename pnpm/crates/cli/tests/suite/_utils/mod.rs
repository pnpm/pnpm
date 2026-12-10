#[cfg(windows)]
pub use pnpm_testing_utils_registry::console;
#[cfg(unix)]
pub use pnpm_testing_utils_registry::terminal;

pub use pnpm_testing_utils_registry::bin::read_v11_bundle_path;

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_lockfile::{
    Lockfile,
    PkgName,
    ProjectSnapshot,
    SnapshotEntry,
};
use pnpm_modules_yaml::{
    Host as ModulesHost,
    Modules,
    read_modules_manifest,
};
use pnpm_store_dir::{
    CafsFileInfo,
    StoreDir,
    StoreIndex,
};
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
    fs::is_symlink_or_junction,
};
use pnpm_workspace_state::WorkspaceState;
use serde_json::{
    Map,
    Value,
    json,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
    },
    ffi::OsStr,
    fmt::Write as _,
    fs,
    io::Write as _,
    path::{
        Path,
        PathBuf,
    },
    process::{
        Child,
        Command,
        ExitStatus,
        Output,
    },
    thread,
    time::{
        Duration,
        Instant,
    },
};
use tempfile::TempDir;
use text_block_macros::text_block;

/// Fresh `node <bundle>` invocation anchored in `workspace` with ambient pnpm
/// config cleared.
#[must_use]
pub fn v11_in(bundle: &OsStr, workspace: &Path) -> Command {
    let command = Command::new("node").with_arg(bundle);
    command.with_current_dir(workspace).without_ambient_pnpm_config()
}

/// pnpm has no `dedupePeerDependents`, so a test that compares pnpm v11's
/// peer resolution with pnpm's turns it off in pnpm v11.
pub const V11_WITHOUT_PEER_DEDUPE: &str = "--config.dedupe-peer-dependents=false";

#[cfg(unix)]
pub fn write_executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, body).expect("write executable");
    let mut perms = fs::metadata(path).expect("stat executable").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).expect("chmod executable");
}

pub fn write_fake_bin(bin_dir: &Path, name: &str, marker: &str) {
    fs::create_dir_all(bin_dir).expect("create the bin dir");
    #[cfg(unix)]
    write_executable(&bin_dir.join(name), &format!("#!/bin/sh\necho {marker}\n"));
    #[cfg(windows)]
    fs::write(bin_dir.join(format!("{name}.cmd")), format!("@echo {marker}\r\n"))
        .expect("write the command shim");
}

/// Fresh `pnpm` invocation anchored in `workspace`, for tests that run
/// the binary more than once (an `assert_cmd` command is consumed by
/// its first `.assert()`).
#[must_use]
pub fn pnpm_in(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .without_ambient_pnpm_config()
}

pub fn init_registry_workspace(workspace: &Path, registry: &str) {
    // An .npmrc alone does not stop project discovery above the fixture.
    fs::write(workspace.join("pnpm-workspace.yaml"), "{}\n").expect("write workspace marker");
    fs::write(workspace.join(".npmrc"), format!("registry={registry}\n")).expect("write registry");
}

/// How long [`wait_for_child`] and [`wait_for_child_output`] give a child
/// before they stop it and fail the test. A fixture that holds a process
/// until something cancels it holds for longer than this, so a missed
/// cancellation fails on this deadline rather than ending the run itself.
pub const CHILD_DEADLINE: Duration = Duration::from_secs(30);

pub fn wait_for_child(child: &mut Child) -> ExitStatus {
    wait_for_child_with_deadline(child, CHILD_DEADLINE)
}

pub fn wait_for_child_with_deadline(child: &mut Child, timeout: Duration) -> ExitStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().expect("read child status") {
            return status;
        }
        if Instant::now() >= deadline {
            child.kill().expect("stop stalled child");
            child.wait().expect("reap stalled child");
            panic!("child did not finish before the deadline");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn wait_for_child_output(child: &mut Child, path: &Path, expected: &str) {
    let deadline = Instant::now() + CHILD_DEADLINE;
    loop {
        let output = fs::read_to_string(path).unwrap_or_default();
        if output.contains(expected) {
            return;
        }
        if let Some(status) = child.try_wait().expect("read child status") {
            panic!("child exited with {status} before writing {expected:?}:\n{output}");
        }
        if Instant::now() >= deadline {
            child.kill().expect("stop stalled child");
            child.wait().expect("reap stalled child");
            panic!("child did not write {expected:?} before the deadline:\n{output}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub fn assert_child_output_stays_absent(child: &mut Child, path: &Path, unexpected: &str) {
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        let output = fs::read_to_string(path).expect("read child output");
        assert!(!output.contains(unexpected), "unexpected {unexpected:?}:\n{output}");
        assert!(
            child
                .try_wait()
                .expect("read child status")
                .is_none(),
            "child exited while it was expected to remain blocked:\n{output}",
        );
        if Instant::now() >= deadline {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Make the spawned `pnpm` style its output.
///
/// Whether a run carries ANSI styles is otherwise decided by the
/// inherited `FORCE_COLOR` / `CLICOLOR_FORCE` / `NO_COLOR`, so a
/// contributor's shell or a CI runner can flip it under a test that
/// asserts on the styling. [`without_colors`] is the counterpart.
#[must_use]
pub fn with_colors(mut command: Command) -> Command {
    command = command.without_env("NO_COLOR").with_env("FORCE_COLOR", "1");
    command
}

/// Make the spawned `pnpm` leave its output unstyled. See
/// [`with_colors`] for why a test pins this.
#[must_use]
pub fn without_colors(mut command: Command) -> Command {
    command = command
        .without_env("FORCE_COLOR")
        .without_env("CLICOLOR_FORCE")
        .with_env("NO_COLOR", "1");
    command
}

/// Strip whitespace and box-drawing glyphs out of a miette report so a
/// substring assertion can't be broken by where the renderer chose to
/// hard-wrap the message.
#[must_use]
pub fn flatten_report(report: &str) -> String {
    report
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .filter(|ch| !matches!(ch, '│' | '├' | '╰' | '─' | '▶' | '×'))
        .collect()
}

/// Flip the `virtualStoreType` key in the `pnpm-workspace.yaml`
/// that [`pnpm_testing_utils_registry::bin::CommandTempCwd::add_mocked_registry`]
/// populated with `storeDir` / `cacheDir` / `virtualStoreType: project`.
/// The replacement is in-place rather than appended so the file stays
/// valid YAML (pnpm rejects duplicate top-level mapping keys).
pub fn enable_gvs_in_workspace_yaml(workspace: &Path, extra_yaml: &str) {
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    let flipped = yaml.replace("virtualStoreType: project", "virtualStoreType: global");
    assert_ne!(
        flipped, yaml,
        "expected the default `virtualStoreType: project` line written by \
         `CommandTempCwd::add_mocked_registry`: has the helper changed?",
    );
    let mut yaml = flipped;
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str(extra_yaml);
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");
}

/// Minutes elapsed since 2022-03-01T00:00:00Z, for [`set_minimum_release_age`].
///
/// The mocked registry publishes `@pnpm.e2e/bravo-dep` at 1.0.0
/// (2022-02-01), 1.0.1 (2022-02-22), and 1.1.0 (2022-05-01, the `latest`
/// tag) (see `version_publish_time` in `pnpr/crates/pnpr-fixtures/src/lib.rs`)
/// so this cutoff makes 1.1.0 the only immature version.
#[must_use]
pub fn bravo_dep_mature_up_to_1_0_1_minimum_release_age() -> u64 {
    minutes_since(1_646_092_800) // 2022-03-01T00:00:00Z
}

/// Minutes elapsed since 2022-04-15T00:00:00Z, for [`set_minimum_release_age`].
///
/// The mocked registry publishes `@pnpm.e2e/bravo@1.0.0` on 2022-04-01 and
/// `@pnpm.e2e/bravo-dep@1.1.0` on 2022-05-01, so this cutoff admits the
/// former and not the latter.
#[must_use]
pub fn bravo_mature_bravo_dep_1_1_0_immature_minimum_release_age() -> u64 {
    minutes_since(1_649_980_800) // 2022-04-15T00:00:00Z
}

fn minutes_since(cutoff_unix_secs: u64) -> u64 {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_secs();
    (now_secs - cutoff_unix_secs) / 60
}

/// Append a top-level `key: value` line to the `pnpm-workspace.yaml` the
/// harness already wrote. Appending is only valid while the harness never
/// writes the key itself (pnpm rejects duplicate top-level mapping keys),
/// so the guard assert fails loudly if that changes.
pub fn append_workspace_yaml_key(workspace: &Path, key: &str, value: impl std::fmt::Display) {
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    let key_prefix = format!("{key}:");
    assert!(
        !yaml
            .lines()
            .any(|line| line.starts_with(&key_prefix)),
        "pnpm-workspace.yaml already has a `{key}:` key, update this helper",
    );
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    writeln!(yaml, "{key}: {value}").unwrap();
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");
}

/// The sorted `packages:` keys of the lockfile in `dir`, what the
/// upstream tests read as `lockfile.packages['<name>@<version>']`.
#[must_use]
pub fn lockfile_package_keys(dir: &Path) -> Vec<String> {
    let mut keys = read_lockfile(&dir.join("pnpm-lock.yaml")).packages
        .into_iter()
        .flatten()
        .map(|(key, _)| key.to_string())
        .collect::<Vec<_>>();
    keys.sort();
    keys
}

/// Append an `update.ignoreDeps` block to the `pnpm-workspace.yaml` the
/// harness already wrote.
pub fn set_ignore_dependencies(workspace: &Path, names: &[&str]) {
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    // Fail loudly if the harness ever starts writing `update`,
    // appending a second top-level mapping key produces invalid YAML.
    assert!(
        !yaml
            .lines()
            .any(|line| line == "update:"),
        "pnpm-workspace.yaml already has an `update:` key, update this helper",
    );
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str("update:\n  ignoreDeps:\n");
    for name in names {
        writeln!(yaml, r#"    - "{name}""#).unwrap();
    }
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");
}

/// [`append_workspace_yaml_key`] for the `minimumReleaseAge` setting.
pub fn set_minimum_release_age(workspace: &Path, minutes: u64) {
    append_workspace_yaml_key(workspace, "minimumReleaseAge", minutes);
}

/// Snapshot-friendly view of every row in `<store>/v11/index.db`.
///
/// The outer key is the `SQLite` key (`"{integrity}\t{pkgId}"`). The inner
/// map is the package's files; one entry per path inside the tarball.
/// `checked_at` is scrubbed because its value depends on install time.
#[must_use]
pub fn index_file_contents(store_dir: &Path) -> BTreeMap<String, BTreeMap<String, CafsFileInfo>> {
    let store = StoreDir::new(store_dir);
    // open_readonly: we're just reading for snapshot assertions, so don't
    // create WAL sidecars or otherwise mutate the store.
    let index = StoreIndex::open_readonly_in(&store).expect("open v11 index.db");

    let mut out = BTreeMap::new();
    for key in index.keys().expect("list index keys") {
        let row = index
            .get(&key)
            .expect("read index row")
            .expect("row disappeared");
        let files = row.files
            .into_iter()
            .map(|(filename, mut info)| {
                info.checked_at = None;
                (filename, info)
            })
            .collect();
        out.insert(key, files);
    }
    out
}

/// Parse `<workspace>/node_modules/.pnpm/lock.yaml`, the current
/// lockfile describing what the last install materialized.
#[must_use]
pub fn read_current_lockfile(workspace: &Path) -> pnpm_lockfile::Lockfile {
    let text = fs::read_to_string(workspace.join("node_modules/.pnpm/lock.yaml"))
        .expect("read the current lockfile");
    serde_saphyr::from_str(&text).expect("parse the current lockfile")
}

/// Dependency groups for [`write_project_manifest`] /
/// [`WorkspaceFixture::project`].
#[derive(Default, Clone, Copy)]
pub struct ManifestDeps<'a> {
    pub prod: &'a [(&'a str, &'a str)],
    pub dev: &'a [(&'a str, &'a str)],
    pub optional: &'a [(&'a str, &'a str)],
    pub peer: &'a [(&'a str, &'a str)],
}

/// A `packages/*` workspace against the mocked registry: project
/// scaffolding, CLI invocation with NDJSON capture, and readers for
/// the lockfiles and install-state files.
pub struct WorkspaceFixture {
    /// RAII guard for the temporary directory the workspace lives in.
    _root: TempDir,
    pub workspace: PathBuf,
    pub registry: AddMockedRegistry,
}

impl WorkspaceFixture {
    #[must_use]
    pub fn new() -> Self {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let fixture = Self { _root: root, workspace, registry: npmrc_info };
        fixture.append_workspace_yaml("packages:\n  - 'packages/*'\n");
        fixture
    }

    #[must_use]
    pub fn with_lockfile_verification() -> Self {
        let fixture = Self::new();
        fixture.append_workspace_yaml("blockExoticSubdeps: true\ntrustLockfile: false\n");
        fixture
    }

    /// A newly written lockfile can already have a successful verification record.
    pub fn clear_lockfile_verification(&self) {
        let record = self.registry.cache_dir.join(pnpm_lockfile_verification::CACHE_FILE_NAME);
        if record.exists() {
            fs::remove_file(record).expect("remove lockfile verification record");
        }
    }

    pub fn append_workspace_yaml(&self, text: &str) {
        let path = self.workspace.join("pnpm-workspace.yaml");
        let mut yaml = fs::read_to_string(&path).expect("read pnpm-workspace.yaml");
        if !yaml.ends_with('\n') {
            yaml.push('\n');
        }
        yaml.push_str(text);
        fs::write(path, yaml).expect("write pnpm-workspace.yaml");
    }

    pub fn write_root_manifest(&self, name: &str, deps: ManifestDeps<'_>) {
        write_project_manifest(&self.workspace, name, deps);
    }

    pub fn project(&self, dir: &str, name: &str, deps: ManifestDeps<'_>) -> PathBuf {
        let project = self.workspace.join("packages").join(dir);
        write_project_manifest(&project, name, deps);
        project
    }

    pub fn command_at<Args, Arg>(&self, cwd: &Path, args: Args) -> Output
    where
        Args: IntoIterator<Item = Arg>,
        Arg: AsRef<OsStr>,
    {
        Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(cwd)
            .without_ambient_pnpm_config()
            .with_env("PNPM_CONFIG_REGISTRY", self.registry.mock_instance.url())
            .with_env("XDG_CONFIG_HOME", self.workspace.with_file_name("xdg-config"))
            .with_arg("--reporter=ndjson")
            .with_args(args)
            .output()
            .expect("run pacquet")
    }

    pub fn v11_command_at<Args, Arg>(&self, bundle: &OsStr, cwd: &Path, args: Args) -> Output
    where
        Args: IntoIterator<Item = Arg>,
        Arg: AsRef<OsStr>,
    {
        v11_in(bundle, cwd)
            .with_env("PNPM_CONFIG_REGISTRY", self.registry.mock_instance.url())
            .with_env("XDG_CONFIG_HOME", self.workspace.with_file_name("xdg-config"))
            .with_arg("--config.confirm-modules-purge=false")
            .with_arg("--reporter=ndjson")
            .with_args(args)
            .output()
            .expect("run the pnpm v11 bundle")
    }

    pub fn run<Args, Arg>(&self, args: Args) -> Vec<Value>
    where
        Args: IntoIterator<Item = Arg>,
        Arg: AsRef<OsStr>,
    {
        self.run_at(&self.workspace, args)
    }

    pub fn run_at<Args, Arg>(&self, cwd: &Path, args: Args) -> Vec<Value>
    where
        Args: IntoIterator<Item = Arg>,
        Arg: AsRef<OsStr>,
    {
        let output = self.command_at(cwd, args);
        assert_success(&output);
        ndjson_records(&output)
    }

    #[must_use]
    pub fn wanted(&self) -> Lockfile {
        read_lockfile(&self.workspace.join("pnpm-lock.yaml"))
    }

    #[must_use]
    pub fn current(&self) -> Lockfile {
        read_lockfile(&self.workspace.join("node_modules/.pnpm/lock.yaml"))
    }

    #[must_use]
    pub fn modules(&self) -> Modules {
        read_modules_manifest::<ModulesHost>(&self.workspace.join("node_modules"))
            .expect("read .modules.yaml")
            .expect(".modules.yaml exists")
    }

    pub fn write_modules(&self, modules: Modules) {
        pnpm_modules_yaml::write_modules_manifest::<ModulesHost>(
            &self.workspace.join("node_modules"),
            modules,
        )
        .expect("write .modules.yaml");
    }

    #[must_use]
    pub fn state(&self) -> WorkspaceState {
        let path = self.workspace.join("node_modules/.pnpm-workspace-state-v1.json");
        serde_json::from_str(&fs::read_to_string(path).expect("read workspace state"))
            .expect("parse workspace state")
    }

    #[must_use]
    pub fn package_map(&self) -> Value {
        let path = self.workspace.join("node_modules/.package-map.json");
        serde_json::from_str(&fs::read_to_string(path).expect("read package map"))
            .expect("parse package map")
    }

    #[must_use]
    pub fn slot(&self, name: &str, version: &str) -> PathBuf {
        self.workspace
            .join("node_modules/.pnpm")
            .join(format!("{}@{version}", name.replace('/', "+")))
    }
}

impl Default for WorkspaceFixture {
    fn default() -> Self {
        Self::new()
    }
}

pub fn write_project_manifest(project: &Path, name: &str, deps: ManifestDeps<'_>) {
    fs::create_dir_all(project).expect("create project directory");
    let mut manifest = Map::from_iter([
        ("name".to_string(), Value::String(name.to_string())),
        ("version".to_string(), Value::String("1.0.0".to_string())),
        ("private".to_string(), Value::Bool(true)),
    ]);
    insert_dependency_group(&mut manifest, "dependencies", deps.prod);
    insert_dependency_group(&mut manifest, "devDependencies", deps.dev);
    insert_dependency_group(&mut manifest, "optionalDependencies", deps.optional);
    insert_dependency_group(&mut manifest, "peerDependencies", deps.peer);
    fs::write(
        project.join("package.json"),
        serde_json::to_string_pretty(&Value::Object(manifest)).expect("serialize package.json"),
    )
    .expect("write package.json");
}

fn insert_dependency_group(manifest: &mut Map<String, Value>, group: &str, deps: &[(&str, &str)]) {
    if deps.is_empty() {
        return;
    }
    manifest.insert(
        group.to_string(),
        Value::Object(
            deps.iter()
                .map(|(name, spec)| (name.to_string(), Value::String(spec.to_string())))
                .collect(),
        ),
    );
}

#[must_use]
/// A gzipped tar holding `entries`, each a `(path, contents)` pair.
pub fn gzipped_tarball(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, contents) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, path, contents.as_bytes()).expect("append tar entry");
    }
    let tar = builder.into_inner().expect("finish the tar archive");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&tar).expect("gzip the tarball");
    encoder.finish().expect("finish the gzip stream")
}

pub fn read_manifest(project: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(project.join("package.json")).expect("read package.json"),
    )
    .expect("parse package.json")
}

pub fn write_manifest_value(project: &Path, manifest: &Value) {
    fs::write(
        project.join("package.json"),
        serde_json::to_string_pretty(manifest).expect("serialize package.json"),
    )
    .expect("write package.json");
}

pub fn set_dependency(project: &Path, group: &str, name: &str, spec: &str) {
    let mut manifest = read_manifest(project);
    let object = manifest.as_object_mut().expect("manifest is an object");
    let dependencies = object
        .entry(group)
        .or_insert_with(|| json!({}));
    dependencies
        .as_object_mut()
        .expect("dependency group is an object")
        .insert(name.to_string(), Value::String(spec.to_string()));
    write_manifest_value(project, &manifest);
}

pub fn set_version(project: &Path, version: &str) {
    let mut manifest = read_manifest(project);
    manifest["version"] = Value::String(version.to_string());
    write_manifest_value(project, &manifest);
}

pub fn replace_dependencies(project: &Path, deps: &[(&str, &str)]) {
    let mut manifest = read_manifest(project);
    manifest["dependencies"] = Value::Object(
        deps.iter()
            .map(|(name, spec)| (name.to_string(), Value::String(spec.to_string())))
            .collect(),
    );
    write_manifest_value(project, &manifest);
}

#[must_use]
pub fn dependency_spec(project: &Path, group: &str, name: &str) -> Option<String> {
    read_manifest(project)
        .get(group)
        .and_then(Value::as_object)
        .and_then(|dependencies| dependencies.get(name))
        .and_then(Value::as_str)
        .map(str::to_string)
}

#[must_use]
pub fn read_lockfile(path: &Path) -> Lockfile {
    if path
        .parent()
        .is_some_and(|parent| parent.ends_with(".pnpm"))
        && path
            .file_name()
            .is_some_and(|name| name == Lockfile::CURRENT_FILE_NAME)
    {
        return Lockfile::load_current_from_install_state_dir(
            path.parent().expect(".pnpm directory"),
        )
        .unwrap_or_else(|error| panic!("parse current lockfile {}: {error}", path.display()))
        .unwrap_or_else(|| panic!("empty current lockfile {}", path.display()));
    }
    let contents = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("read lockfile {}: {error}", path.display()));
    Lockfile::parse(&contents, path)
        .unwrap_or_else(|error| panic!("parse lockfile {}: {error}\n{contents}", path.display()))
        .unwrap_or_else(|| panic!("empty lockfile {}", path.display()))
}

#[must_use]
pub fn snapshot_dependency_targets(
    lockfile: &pnpm_lockfile::Lockfile,
    snapshot_prefix: &str,
    dep_name: &str,
) -> Vec<String> {
    let Some(snapshots) = &lockfile.snapshots else { return Vec::new() };
    let mut targets = Vec::new();
    for (key, entry) in snapshots {
        if !key.to_string().starts_with(snapshot_prefix) {
            continue;
        }
        let Some(deps) = &entry.dependencies else { continue };
        for (name, target) in deps {
            if name.to_string() == dep_name {
                targets.push(target.to_string());
            }
        }
    }
    targets
}

#[must_use]
pub fn parse_lockfile_value(text: &str) -> serde_json::Value {
    if pnpm_lockfile::is_json_document(text) {
        pnpm_lockfile::from_json_str(text)
            .unwrap_or_else(|error| panic!("parse JSON lockfile value: {error}\n{text}"))
    } else {
        serde_saphyr::from_str(text)
            .unwrap_or_else(|error| panic!("parse YAML lockfile value: {error}\n{text}"))
    }
}

/// Rewrite one snapshot's dependency pin in the lockfile at
/// `lockfile_path`, the structured stand-in for the hand-written
/// lockfiles the upstream tests use to stage wanted/current divergence.
/// `new_ref` takes any `snapshots:` dependency shape (`100.0.0`,
/// `link:packages/foo`, ...).
pub fn repin_snapshot_dependency(
    lockfile_path: &Path,
    snapshot_key: &str,
    dependency: &str,
    new_ref: &str,
) {
    let mut lockfile = read_lockfile(lockfile_path);
    let snapshots = lockfile.snapshots.as_mut().expect("lockfile has snapshots");
    let key = snapshots
        .keys()
        .find(|key| key.to_string() == snapshot_key)
        .cloned()
        .unwrap_or_else(|| panic!("missing snapshot {snapshot_key}"));
    let pin = snapshots
        .get_mut(&key)
        .expect("snapshot entry exists")
        .dependencies
        .as_mut()
        .expect("snapshot has dependencies")
        .get_mut(&dependency.parse().expect("parse the dependency name"))
        .unwrap_or_else(|| panic!("snapshot {snapshot_key} does not pin {dependency}"));
    *pin = serde_saphyr::from_str(new_ref).expect("parse the new dependency ref");
    lockfile
        .save_to_path(lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("write the rewritten lockfile");
}

/// A package script that creates `relative_path` as an empty file: the
/// portable stand-in for `touch`, which Windows has no program for.
///
/// The path is relative, so the marker lands in whatever directory the
/// runner gave the script, which is what the recursive suites assert on.
#[must_use]
pub fn write_marker_script(relative_path: &str) -> String {
    format!(r#"node -e "require('fs').writeFileSync('{relative_path}', '')""#)
}

/// A package script that writes its pid to `started_marker` and then
/// holds past [`CHILD_DEADLINE`], so a cancellation that never arrives
/// fails on that deadline rather than on the script's own exit. Nothing
/// ends the hold, so a run the test gave up on leaves the script behind.
///
/// The marker is renamed into place, so a sibling waiting for it never
/// reads it half written. It carries the pid because a run's exit code
/// does not say whether the script went with the run or was orphaned when
/// pnpm killed the shell above it, and [`is_running`] does.
#[must_use]
pub fn hold_until_cancelled_script(project: &Path, started_marker: &str) -> String {
    let hold = (CHILD_DEADLINE * 2).as_millis();
    let fixture = write_node_fixture(
        project,
        "hold-until-cancelled.js",
        text_block! {
            "const fs = require('node:fs')"
            "const [marker, hold] = process.argv.slice(2)"
            "fs.writeFileSync(`${marker}.tmp`, String(process.pid))"
            "fs.renameSync(`${marker}.tmp`, marker)"
            "setTimeout(() => {}, Number(hold))"
        },
    );
    format!("node {fixture} {started_marker} {hold}")
}

/// A package script that waits for `marker` to appear and then fails with
/// `code`, so a sibling script's failure lands while that sibling is still
/// running and the run has something in flight to cancel.
#[must_use]
pub fn exit_when_marked_script(project: &Path, marker: &str, code: i32) -> String {
    let fixture = write_node_fixture(
        project,
        "exit-when-marked.js",
        text_block! {
            "const fs = require('node:fs')"
            "const [marker, code] = process.argv.slice(2)"
            "const wait = () => fs.existsSync(marker) ? process.exit(Number(code)) : setTimeout(wait, 10)"
            "wait()"
        },
    );
    format!("node {fixture} {marker} {code}")
}

/// Place `source` in `project` under `name` and return `name`, for a
/// package script to run with `node`.
///
/// `project` is created first: a caller building a workspace manifest
/// names its projects before `write_workspace` makes their directories.
fn write_node_fixture(project: &Path, name: &str, source: &str) -> String {
    fs::create_dir_all(project).expect("create the project directory");
    fs::write(project.join(name), source).expect("write the node fixture");
    name.to_string()
}

/// The process id a fixture script wrote to `path`. A marker that exists
/// holds the whole id, since [`hold_until_cancelled_script`] renames it
/// into place.
#[cfg(unix)]
pub fn read_pid(path: &Path) -> libc::pid_t {
    fs::read_to_string(path)
        .expect("read the recorded pid")
        .trim()
        .parse()
        .expect("the fixture recorded its pid")
}

/// Whether `pid` still names a live process. One the kernel no longer
/// knows is gone, and so is one that has exited and only waits to be
/// reaped; one that refuses the probe is still there.
#[cfg(unix)]
#[must_use]
pub fn is_running(pid: libc::pid_t) -> bool {
    let Ok(target) = u32::try_from(pid) else { return false };
    if !pnpm_ffi_signal::target_exists(pnpm_ffi_signal::Target::Process(target)) {
        return false;
    }
    !has_exited(pid)
}

/// Whether `pid` has exited, whether or not anything has reaped it yet.
///
/// An orphan stays a zombie until init takes it over, which the probe in
/// [`is_running`] cannot tell from a running process. `ps` names that
/// state, and names nothing at all once init has been: a process reaped
/// between the probe and this call is gone rather than running, which is
/// the likeliest order for the script a test has just had cancelled.
#[cfg(unix)]
fn has_exited(pid: libc::pid_t) -> bool {
    let state = std::process::Command::new("ps")
        .with_args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("run ps");
    state.stdout
        .trim_ascii_start()
        .first()
        .is_none_or(|&flag| flag == b'Z')
}

/// How long [`wait_for_marker_script`] gives another project's script to
/// reach its marker.
///
/// Longer than [`CHILD_DEADLINE`], which waits on a child the test spawned
/// itself. Reaching a marker here takes a whole `pacquet` run to schedule,
/// install and spawn the project that writes it, which on a loaded runner
/// costs tens of seconds. The deadline is a deadlock detector, so a pair
/// that never overlaps fails instead of hanging, and the `slow-timeout` in
/// `.config/nextest.toml` stops a test that makes no progress well after
/// it.
const MARKER_DEADLINE: Duration = Duration::from_mins(2);

/// A package script that waits for `relative_path` to appear, paired with
/// the [`write_marker_script`] of whichever project it waits on.
///
/// The marker outlives its writer, so one wait shows an ordering. Overlap
/// takes a reciprocal pair, each waiting for the other.
#[must_use]
pub fn wait_for_marker_script(relative_path: &str) -> String {
    let deadline = MARKER_DEADLINE.as_millis();
    format!(
        r#"node -e "const fs = require('fs'); const deadline = Date.now() + {deadline}; (function poll () {{ if (fs.existsSync('{relative_path}')) process.exit(0); if (Date.now() > deadline) process.exit(1); setTimeout(poll, 50) }})()""#,
    )
}

/// A package script that appends `line` and a newline to `relative_path`,
/// the portable stand-in for `echo <line> >> <path>`. `cmd` would carry
/// the spaces before its redirection operator into the file, and would
/// end the line with a carriage return the readers do not expect.
///
/// The newline comes from `String.fromCharCode` rather than a `\n`
/// escape: `sh -c` unescapes the backslash before Node sees it while
/// `cmd /d /s /c` passes it through, so an escape would hand the two
/// platforms different programs.
#[must_use]
pub fn append_line_script(line: &str, relative_path: &str) -> String {
    format!(
        r#"node -e "require('fs').appendFileSync('{relative_path}', '{line}' + String.fromCharCode(10))""#,
    )
}

/// Assert that `shim` is a bin a caller could actually invoke.
///
/// What that takes differs per platform: Unix has the executable bit on
/// the extensionless shim, while Windows has no such bit and relies on the
/// `.cmd` / `.ps1` launchers written next to it.
pub fn assert_bin_linked(shim: &Path) {
    assert!(shim.exists(), "the bin must be linked at {shim:?}");
    #[cfg(unix)]
    assert!(
        pnpm_testing_utils_registry::fs::is_path_executable(shim),
        "the bin shim at {shim:?} must be executable",
    );
    #[cfg(windows)]
    for extension in ["cmd", "ps1"] {
        let launcher = shim.with_file_name(format!(
            "{}.{extension}",
            shim.file_name()
                .expect("bin shim has a file name")
                .to_string_lossy(),
        ));
        assert!(launcher.exists(), "the bin shim at {shim:?} needs its {extension} launcher");
    }
}

pub fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

pub fn assert_failure(output: &Output) {
    assert!(
        !output.status.success(),
        "command succeeded\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[must_use]
pub fn ndjson_records(output: &Output) -> Vec<Value> {
    [&output.stderr[..], &output.stdout[..]]
        .into_iter()
        .flat_map(|stream| {
            String::from_utf8_lossy(stream)
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect()
}

/// Whether a `name: "pnpm" / level: "error"` log carries `message`.
#[must_use]
pub fn has_pnpm_error_log(records: &[Value], message: &str) -> bool {
    records
        .iter()
        .any(|record| {
            record.get("name").and_then(Value::as_str) == Some("pnpm")
                && record.get("level").and_then(Value::as_str) == Some("error")
                && record.get("message").and_then(Value::as_str) == Some(message)
        })
}

/// The `name: "pnpm" / level: "info"` log pnpm's headless installer
/// emits when it is entered with an up-to-date lockfile.
#[must_use]
pub fn has_up_to_date_log(records: &[Value]) -> bool {
    records
        .iter()
        .any(|record| {
            record.get("name").and_then(Value::as_str) == Some("pnpm")
                && record.get("level").and_then(Value::as_str) == Some("info")
                && record.get("message").and_then(Value::as_str)
                    == Some("Lockfile is up to date, resolution step is skipped")
        })
}

#[must_use]
pub fn importer<'a>(lockfile: &'a Lockfile, id: &str) -> &'a ProjectSnapshot {
    lockfile.importers
        .get(id)
        .unwrap_or_else(|| panic!("missing importer {id:?}: {:?}", lockfile.importers.keys()))
}

#[must_use]
pub fn importer_version(lockfile: &Lockfile, id: &str, name: &str) -> String {
    let name: PkgName = name.parse().expect("parse package name");
    let snapshot = importer(lockfile, id);
    snapshot.dependencies
        .as_ref()
        .and_then(|dependencies| dependencies.get(&name))
        .or_else(|| {
            snapshot.dev_dependencies
                .as_ref()
                .and_then(|dependencies| dependencies.get(&name))
        })
        .or_else(|| {
            snapshot.optional_dependencies
                .as_ref()
                .and_then(|dependencies| dependencies.get(&name))
        })
        .unwrap_or_else(|| panic!("missing dependency {name} in importer {id}"))
        .version
        .to_string()
}

#[must_use]
pub fn importer_specifier(lockfile: &Lockfile, id: &str, name: &str) -> String {
    let name: PkgName = name.parse().expect("parse package name");
    importer(lockfile, id).dependencies
        .as_ref()
        .and_then(|dependencies| dependencies.get(&name))
        .unwrap_or_else(|| panic!("missing dependency {name} in importer {id}"))
        .specifier
        .clone()
}

#[must_use]
pub fn importer_ids(lockfile: &Lockfile) -> BTreeSet<String> {
    lockfile.importers
        .keys()
        .cloned()
        .collect()
}

#[must_use]
pub fn snapshot_entries(lockfile: &Lockfile, name: &str) -> Vec<(String, SnapshotEntry)> {
    lockfile.snapshots
        .as_ref()
        .into_iter()
        .flatten()
        .filter(|(key, _)| {
            key.to_string()
                .starts_with(&format!("{name}@"))
        })
        .map(|(key, snapshot)| (key.to_string(), snapshot.clone()))
        .collect()
}

#[must_use]
pub fn has_snapshot(lockfile: &Lockfile, name: &str, version: &str) -> bool {
    lockfile.snapshots
        .as_ref()
        .is_some_and(|snapshots| {
            snapshots
                .keys()
                .any(|key| {
                    let key = key.to_string();
                    key == format!("{name}@{version}")
                        || key.starts_with(&format!("{name}@{version}("))
                })
        })
}

#[must_use]
pub fn has_link(project: &Path, name: &str) -> bool {
    is_symlink_or_junction(&project.join("node_modules").join(name)).unwrap_or(false)
}

#[must_use]
pub fn canonical_path(path: &Path) -> String {
    dunce::canonicalize(path)
        .unwrap_or_else(|error| panic!("canonicalize {}: {error}", path.display()))
        .to_string_lossy()
        .into_owned()
}

pub fn assert_full_wanted(lockfile: &Lockfile, ids: &[&str]) {
    assert_eq!(
        importer_ids(lockfile),
        ids.iter()
            .map(ToString::to_string)
            .collect(),
        "wanted lockfile must retain every real importer",
    );
}

#[must_use]
pub fn importer_has_group_dependency(
    lockfile: &Lockfile,
    id: &str,
    group: &str,
    dependency: &str,
) -> bool {
    let name: PkgName = dependency.parse().expect("parse package name");
    let importer = importer(lockfile, id);
    match group {
        "dependencies" => importer.dependencies.as_ref(),
        "devDependencies" => importer.dev_dependencies.as_ref(),
        "optionalDependencies" => importer.optional_dependencies.as_ref(),
        _ => panic!("unsupported dependency group {group}"),
    }
    .is_some_and(|dependencies| dependencies.contains_key(&name))
}

/// The dependency the Git-conflict fixtures lock. The mocked registry also
/// publishes 3.1.0, which satisfies [`CONFLICTED_SPECIFIER`] and is what a
/// resolution that discarded the conflicted lockfile would pick.
pub const CONFLICTED_DEPENDENCY: &str = "@pnpm.e2e/multi-version-b";
pub const CONFLICTED_SPECIFIER: &str = ">=2.0.0 <3.1.1";
/// The version merging the two conflict sides keeps: the newer of the
/// two they locked.
pub const CONFLICTED_MERGED_VERSION: &str = "3.0.0";

/// Leave `workspace` holding a `pnpm-lock.yaml` Git left conflicted
/// between two valid lockfiles, and a manifest both sides satisfy. The
/// sides lock different versions of [`CONFLICTED_DEPENDENCY`], so a run
/// that dropped one of them is visible in what ends up locked.
///
/// Returns the conflicted text, which a test that installs more than once
/// writes back to restore the conflict.
pub fn write_conflicted_lockfile_fixture(workspace: &Path) -> String {
    let ours = locked_conflict_side(workspace, "2.0.0");
    let theirs = locked_conflict_side(workspace, CONFLICTED_MERGED_VERSION);
    assert_ne!(ours, theirs, "the conflict sides must lock different graphs");
    write_manifest_value(
        workspace,
        &json!({ "dependencies": { CONFLICTED_DEPENDENCY: CONFLICTED_SPECIFIER } }),
    );
    let conflicted = format!("<<<<<<< HEAD\n{ours}=======\n{theirs}>>>>>>> branch\n");
    fs::write(workspace.join("pnpm-lock.yaml"), &conflicted).expect("write conflicted lockfile");
    conflicted
}

/// Lock `version` for [`CONFLICTED_DEPENDENCY`] in `workspace`, then
/// restate the importer's specifier as [`CONFLICTED_SPECIFIER`]. Both
/// sides have to agree on the specifier the way two branches that only
/// moved the locked version do.
fn locked_conflict_side(workspace: &Path, version: &str) -> String {
    write_manifest_value(workspace, &json!({ "dependencies": { CONFLICTED_DEPENDENCY: version } }));
    pnpm_in(workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    fs::read_to_string(workspace.join("pnpm-lock.yaml"))
        .expect("read locked side")
        .replace(&format!("specifier: {version}"), &format!("specifier: '{CONFLICTED_SPECIFIER}'"))
}

/// The registry also publishes 3.1.0, which satisfies the fixture's
/// range, so the version assertion below is what separates a merge from
/// a fresh resolution that discarded a side.
pub fn assert_merged_conflicted_lockfile(workspace: &Path, stdout: &str) {
    eprintln!("STDOUT:\n{stdout}");
    assert!(
        stdout.contains("Merge conflict detected in pnpm-lock.yaml and successfully merged"),
        "the merge must be reported",
    );
    assert!(!stdout.contains("Ignoring broken lockfile"), "the lockfile must not be discarded");
    let written = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(!written.contains("<<<<<<<"), "the conflict markers must be gone:\n{written}");
    assert_eq!(
        importer_version(
            &read_lockfile(&workspace.join("pnpm-lock.yaml")),
            ".",
            CONFLICTED_DEPENDENCY
        ),
        CONFLICTED_MERGED_VERSION,
    );
}

/// Every regular file under `root`, without following links.
pub fn walk_files(root: &Path) -> Vec<PathBuf> {
    walkdir::WalkDir::new(root)
        .into_iter()
        .map(|entry| entry.expect("walk the workspace"))
        .filter(|entry| entry.file_type().is_file())
        .map(walkdir::DirEntry::into_path)
        .collect()
}

/// Copy everything under `from` except the `node_modules` directories.
pub fn copy_sources(from: &Path, to: &Path) {
    for entry in walkdir::WalkDir::new(from)
        .into_iter()
        .filter_entry(|entry| entry.file_name() != "node_modules")
    {
        let entry = entry.expect("walk the workspace");
        let target = to.join(
            entry
                .path()
                .strip_prefix(from)
                .expect("under the workspace"),
        );
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target).expect("create a directory in the copy");
        } else {
            fs::copy(entry.path(), &target).expect("copy a source file");
        }
    }
}

/// Every lockfile under `workspace`, the current ones included.
#[must_use]
pub fn workspace_lockfiles(workspace: &Path) -> BTreeMap<String, String> {
    walk_files(workspace)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name == "pnpm-lock.yaml" || name == "lock.yaml")
        })
        .map(|path| {
            let relative = path.strip_prefix(workspace).expect("under the workspace");
            let text = fs::read_to_string(&path).expect("read a lockfile");
            (relative.to_string_lossy().replace('\\', "/"), text)
        })
        .collect()
}

fn normalize_dir_map(map: &mut BTreeMap<String, Vec<String>>) {
    for dirs in map.values_mut() {
        for dir in dirs.iter_mut() {
            *dir = dir.replace('\\', "/");
        }
        dirs.sort();
    }
}

fn read_normalized_modules_manifest(modules_dir: &Path) -> Modules {
    let mut manifest = read_modules_manifest::<ModulesHost>(modules_dir)
        .expect("read .modules.yaml")
        .expect(".modules.yaml exists");
    manifest.pruned_at.clear();
    manifest.package_manager.clear();
    manifest.store_dir.clear();
    manifest.virtual_store_dir = pathdiff::diff_paths(&manifest.virtual_store_dir, modules_dir)
        .unwrap_or_else(|| PathBuf::from(&manifest.virtual_store_dir))
        .to_string_lossy()
        .replace('\\', "/");
    manifest.pending_builds.sort();
    manifest.skipped.sort();
    if let Some(injected_deps) = &mut manifest.injected_deps {
        normalize_dir_map(injected_deps);
        if injected_deps.is_empty() {
            manifest.injected_deps = None;
        }
    }
    if manifest.allow_builds.as_ref().is_some_and(BTreeMap::is_empty) {
        manifest.allow_builds = None;
    }
    if manifest.ignored_builds.as_ref().is_some_and(indexmap::IndexSet::is_empty) {
        manifest.ignored_builds = None;
    }
    if let Some(hoisted_locations) = &mut manifest.hoisted_locations {
        normalize_dir_map(hoisted_locations);
    }
    manifest
}

/// Every `node_modules/.modules.yaml` under `workspace` as raw file text.
#[must_use]
pub fn workspace_raw_modules_manifests(workspace: &Path) -> BTreeMap<String, String> {
    walk_files(workspace)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name == pnpm_modules_yaml::MODULES_FILENAME)
        })
        .map(|path| {
            let relative = path.strip_prefix(workspace).expect("under the workspace");
            let text = fs::read_to_string(&path).expect("read .modules.yaml");
            (relative.to_string_lossy().replace('\\', "/"), text)
        })
        .collect()
}

/// Every `node_modules/.modules.yaml` under `workspace`, normalized so
/// run-specific timestamps, CLI version strings, and host store paths do not
/// mask layout differences.
#[must_use]
pub fn workspace_modules_manifests(workspace: &Path) -> BTreeMap<String, Modules> {
    walk_files(workspace)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name == pnpm_modules_yaml::MODULES_FILENAME)
        })
        .map(|path| {
            let modules_dir = path.parent().expect("modules directory");
            let relative = path.strip_prefix(workspace).expect("under the workspace");
            let manifest = read_normalized_modules_manifest(modules_dir);
            (relative.to_string_lossy().replace('\\', "/"), manifest)
        })
        .collect()
}

#[derive(Clone, Copy)]
pub enum DependencyGroups {
    All,
    Production,
}

/// Resolves dependencies through `node_modules` the way Node.js does, from
/// each package's real path, and spells the result without absolute paths.
pub struct TreeView {
    root: PathBuf,
    memo: HashMap<PathBuf, String>,
}

impl TreeView {
    #[must_use]
    pub fn new(workspace: &Path) -> Self {
        let root = fs::canonicalize(workspace).expect("canonicalize workspace");
        Self { root, memo: HashMap::new() }
    }

    pub fn project(&mut self, project_dir: &Path, groups: DependencyGroups) -> String {
        let manifest = read_manifest_or_null(project_dir);
        let groups: &[&str] = match groups {
            DependencyGroups::All => &["dependencies", "optionalDependencies", "devDependencies"],
            DependencyGroups::Production => &["dependencies", "optionalDependencies"],
        };
        let dependencies = declared_dependencies(&manifest, groups);
        self.dependencies(project_dir, &dependencies)
    }

    fn dependencies(&mut self, from: &Path, names: &[String]) -> String {
        let resolved = names
            .iter()
            .map(|name| {
                let target = resolve_node_modules_package(from, name)
                    .map(|dir| self.package(&dir))
                    .unwrap_or_else(|| "<missing>".to_string());
                format!("{name}={target}")
            })
            .collect::<Vec<_>>();
        format!("{{{}}}", resolved.join(","))
    }

    fn package(&mut self, dir: &Path) -> String {
        let real = fs::canonicalize(dir).expect("canonicalize a resolved dependency");
        if let Some(seen) = self.memo.get(&real) {
            return seen.clone();
        }
        self.memo.insert(real.clone(), "<cycle>".to_string());
        let manifest = read_manifest_or_null(&real);
        let label = match real.strip_prefix(&self.root) {
            Ok(relative)
                if !relative
                    .components()
                    .any(|part| part.as_os_str() == "node_modules") =>
            {
                format!("workspace:{}", relative.to_string_lossy().replace('\\', "/"))
            }
            _ => format!(
                "{}@{}",
                manifest["name"].as_str().unwrap_or_default(),
                manifest["version"].as_str().unwrap_or_default(),
            ),
        };
        let dependencies =
            declared_dependencies(&manifest, &["dependencies", "optionalDependencies"]);
        let described = format!("{label}{}", self.dependencies(&real, &dependencies));
        self.memo.insert(real, described.clone());
        described
    }
}

/// Where Node.js finds each dependency `project_dir` declares from the
/// registry, every group included. Workspace dependencies are left out.
#[must_use]
pub fn registry_dependency_dirs(project_dir: &Path) -> Vec<(String, Option<PathBuf>)> {
    let manifest = read_manifest_or_null(project_dir);
    declared_dependencies(&manifest, &["dependencies", "optionalDependencies", "devDependencies"])
        .into_iter()
        .filter(|name| {
            ["dependencies", "optionalDependencies", "devDependencies"]
                .iter()
                .filter_map(|group| manifest[*group][name].as_str())
                .all(|spec| !spec.starts_with("workspace:"))
        })
        .map(|name| {
            let dir = resolve_node_modules_package(project_dir, &name);
            (name, dir)
        })
        .collect()
}

fn read_manifest_or_null(dir: &Path) -> Value {
    fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

fn declared_dependencies(manifest: &Value, groups: &[&str]) -> Vec<String> {
    let mut names = groups
        .iter()
        .filter_map(|group| manifest[*group].as_object())
        .map(Map::keys)
        .flat_map(std::iter::Iterator::cloned)
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

/// Node.js's lookup of `name` from a package at `from`.
#[must_use]
pub fn resolve_node_modules_package(from: &Path, name: &str) -> Option<PathBuf> {
    from.ancestors()
        .filter(|dir| {
            dir.file_name()
                .is_none_or(|base| base != "node_modules")
        })
        .map(|dir| dir.join("node_modules"))
        .map(|joined| joined.join(name))
        .find(|candidate| candidate.join("package.json").is_file())
}

/// Assert that a shim's text does not name `path` in any form a shim writes
/// it: native, forward-slashed, or the `/mnt/<drive>` form Windows shims use.
pub fn assert_shim_omits_path(shim: &str, path: &Path) {
    let path = path.to_string_lossy().replace('\\', "/");
    let without_drive = path
        .split_once(':')
        .map(|(_, rest)| rest)
        .unwrap_or(path.as_str());
    assert!(
        !shim.replace('\\', "/").contains(without_drive),
        "the shim must not contain {path:?}: {shim:?}",
    );
}

pub fn is_summary_change_line(line: &str) -> bool {
    ["+ ", "- ", "↑ ", "↓ ", "~ "]
        .iter()
        .any(|sign| line.starts_with(sign))
}

/// The body of a successful GET of `url`.
pub fn http_get(url: &str) -> Vec<u8> {
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(async { reqwest::get(url).await?.error_for_status()?.bytes().await })
        .unwrap()
        .to_vec()
}

/// Pin the `pnpm` that prepares a git dependency to the binary under test,
/// and point it at this test's registry, store, and directories, so host
/// settings and a host `pnpm` cannot change how the dependency is prepared.
pub fn with_pnpm_preparing_git_deps(
    command: Command,
    root: &Path,
    npmrc_info: &AddMockedRegistry,
) -> Command {
    let pnpm_dir = assert_cmd::cargo::cargo_bin("pnpm")
        .parent()
        .expect("the pnpm binary has a parent directory")
        .to_path_buf();
    let path = std::env::join_paths(
        std::iter::once(pnpm_dir)
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .expect("join PATH");
    command
        .with_env("PATH", path)
        .with_env("PNPM_CONFIG_REGISTRY", npmrc_info.mock_instance.url())
        .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
        .with_env("PNPM_CONFIG_FROZEN_LOCKFILE", "false")
        .with_env("PNPM_HOME", root.join("pnpm-home"))
        .with_env("XDG_DATA_HOME", root.join("data"))
        .with_env("XDG_STATE_HOME", root.join("state"))
        .with_env("XDG_CACHE_HOME", root.join("cache-home"))
}
