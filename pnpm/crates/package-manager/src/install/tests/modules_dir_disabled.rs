//! `enableModulesDir: false`: no `node_modules`, but a populated store.

use super::super::{
    Install,
    ProjectMutation,
};
use crate::PolicyExcludes;
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    MaybeLazyLockfile,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::SilentReporter;
use pnpm_store_dir::{
    StoreIndex,
    store_index_key,
};
use pnpm_testing_utils_registry::registry::TestRegistry;
use std::path::Path;
use tempfile::tempdir;

const INCOMPATIBLE: &str = "@pnpm.e2e/not-compatible-with-any-os";

struct Project {
    dir: tempfile::TempDir,
    config: &'static Config,
    manifest: PackageManifest,
}

fn project(registry: &TestRegistry) -> Project {
    let dir = tempdir().unwrap();
    let modules_dir = dir.path().join("node_modules");
    let mut manifest = PackageManifest::create_if_needed(dir.path().join("package.json")).unwrap();
    manifest.add_dependency("@pnpm.e2e/pkg-with-1-dep", "100.0.0", DependencyGroup::Prod).unwrap();
    manifest.add_dependency(INCOMPATIBLE, "1.0.0", DependencyGroup::Optional).unwrap();
    manifest.save().unwrap();

    let mut config = Config::new();
    config.store_dir = dir.path().join("pacquet-store").into();
    config.global_virtual_store_dir = config.store_dir.links();
    config.install_state_dir = modules_dir.join(".pacquet");
    config.modules_dir = modules_dir;
    config.registry = registry.url().to_string();
    config.registry_options_by_url.insert(
        registry.url().to_string(),
        pnpm_lockfile::RegistryOptions {
            server_type: Some(pnpm_lockfile::RegistryServerType::Pnpr),
            ..Default::default()
        },
    );
    config.enable_modules_dir = false;
    Project { dir, config: config.leak(), manifest }
}

/// The explicit flags of one run; the config's `enable_modules_dir = false`
/// is set either way.
#[derive(Default)]
struct Flags {
    lockfile_only: bool,
    frozen: bool,
    /// Load the lockfile the last run wrote without requiring the run to be
    /// frozen, so a manifest change resolves only what changed.
    reuse_lockfile: bool,
}

async fn install(
    project: &Project,
    Flags {
        lockfile_only,
        frozen,
        reuse_lockfile,
    }: Flags,
) {
    let lockfile = (frozen || reuse_lockfile).then(|| read_lockfile(project.dir.path()));
    Install {
        lockfile_policy: crate::InstallLockfilePolicy {
            frozen,
            prefer_frozen: Some(frozen),
            ignore_manifest_check: false,
            settings: crate::LockfileSettingsPolicy::Check,
            trust: false,
            update_checksums: false,
            excludes: PolicyExcludes::Persist,
            disable_optimistic_repeat: true,
        },
        execution: crate::InstallExecution {
            skip_runtimes: false,
            mutation: ProjectMutation::InstallWorkspace,
            installs_only: true,
            node_linker: pnpm_config::NodeLinker::default(),
            lockfile_only,
            dry_run: false,
        },
        resolution: crate::ResolutionInputs {
            update_seed_policy: crate::UpdateSeedPolicy::KeepAll,
            local_filesystem_policy: Default::default(),
            preferred_versions_override: None,
            auth_override: None,
            observer: None,
            peer_issues_sink: None,
            deps_requiring_build_sink: None,
        },
        context: crate::InstallInvocation {
            http_client: &Default::default(),
            config: project.config,
            manifest: &project.manifest,
            emit_initial_manifest: true,
            lockfile: MaybeLazyLockfile::Loaded(lockfile.as_ref()),
            lockfile_path: None,
        },
        fetching: crate::InstallFetching {
            tarball_mem_cache: Default::default(),
            http_client_arc: std::sync::Arc::new(Default::default()),
            resolved_packages: &Default::default(),
        },
        projects: crate::InstallProjects {
            dependency_groups: [DependencyGroup::Prod, DependencyGroup::Optional],
            supported_architectures: None,
            catalogs_override: None,
            pnpmfile_hook_override: None,
            workspace_projects_override: None,
            dedicated: None,
            discovered_workspace: None,
        },
    }
    .run::<SilentReporter>()
    .await
    .expect("install without a modules dir should succeed");
}

fn read_lockfile(dir: &Path) -> Lockfile {
    let lockfile_path = dir.join(Lockfile::FILE_NAME);
    let content = std::fs::read_to_string(&lockfile_path).expect("read lockfile");
    Lockfile::parse(&content, &lockfile_path).expect("parse lockfile").expect("lockfile")
}

/// The lockfile's registry packages, split into the ones the host can
/// install and the one it cannot, each as its store-index key.
fn store_keys(lockfile: &Lockfile) -> (Vec<String>, String) {
    let mut installable = Vec::new();
    let mut incompatible = None;
    for (key, metadata) in lockfile.packages.as_ref().expect("resolved packages") {
        let LockfileResolution::Registry(registry) = &metadata.resolution else {
            panic!("fixture packages resolve to the registry");
        };
        let store_key = store_index_key(&registry.integrity.to_string(), &key.pkg_id());
        if key.pkg_id().starts_with(INCOMPATIBLE) {
            incompatible = Some(store_key);
        } else {
            installable.push(store_key);
        }
    }
    assert!(installable.len() >= 2, "the fixture pulls in a dependency of its own");
    (installable, incompatible.expect("the optional dependency is resolved"))
}

fn keys_in_store(config: &Config, keys: &[String]) -> Vec<String> {
    let Some(index) = StoreIndex::shared_readonly_in(&config.store_dir) else {
        return Vec::new();
    };
    let found = index
        .lock()
        .expect("lock index")
        .contains_many(keys)
        .expect("query index");
    let mut found: Vec<String> = found.into_iter().collect();
    found.sort();
    found
}

#[tokio::test]
async fn fresh_install_without_modules_dir_fetches_the_packages_into_the_store() {
    let registry = TestRegistry::start();
    let project = project(&registry);

    install(&project, Flags::default()).await;

    assert!(!project.config.modules_dir.exists(), "no node_modules is written");
    let lockfile = read_lockfile(project.dir.path());
    let (mut installable, incompatible) = store_keys(&lockfile);
    installable.sort();
    assert_eq!(keys_in_store(project.config, &installable), installable);
    assert!(
        keys_in_store(project.config, &[incompatible]).is_empty(),
        "another platform's package is not fetched",
    );
}

#[tokio::test]
async fn frozen_install_without_modules_dir_fetches_the_packages_into_the_store() {
    let registry = TestRegistry::start();
    let project = project(&registry);

    // `--lockfile-only` writes the lockfile and still fetches nothing.
    install(&project, Flags { lockfile_only: true, ..Flags::default() }).await;
    let lockfile = read_lockfile(project.dir.path());
    let (mut installable, incompatible) = store_keys(&lockfile);
    installable.sort();
    assert!(
        keys_in_store(project.config, &installable).is_empty(),
        "a lockfile-only run fetches nothing",
    );

    install(&project, Flags { frozen: true, ..Flags::default() }).await;

    assert!(!project.config.modules_dir.exists(), "no node_modules is written");
    assert_eq!(keys_in_store(project.config, &installable), installable);
    assert!(
        keys_in_store(project.config, &[incompatible]).is_empty(),
        "another platform's package is not fetched",
    );
}

/// The fresh path resolves only what changed and reuses the rest of the
/// lockfile. The reused packages never pass through the resolver's prefetch,
/// yet with no `node_modules` to link they have to reach the store too, as
/// pnpm v10 fetched every package on this path.
#[tokio::test]
async fn fresh_install_reusing_the_lockfile_fetches_the_reused_packages_into_the_store() {
    let registry = TestRegistry::start();
    let mut project = project(&registry);
    // `--lockfile-only` records the resolution and leaves the store empty.
    install(&project, Flags { lockfile_only: true, ..Flags::default() }).await;
    let (mut reused, _) = store_keys(&read_lockfile(project.dir.path()));
    reused.sort();
    assert!(
        keys_in_store(project.config, &reused).is_empty(),
        "a lockfile-only run fetches nothing",
    );

    project.manifest
        .add_dependency("@pnpm.e2e/hello-world-js-bin", "1.0.0", DependencyGroup::Prod)
        .unwrap();
    project.manifest.save().unwrap();
    install(&project, Flags { reuse_lockfile: true, ..Flags::default() }).await;

    assert!(!project.config.modules_dir.exists(), "no node_modules is written");
    assert_eq!(keys_in_store(project.config, &reused), reused, "the reused packages are fetched");
    let (all, _) = store_keys(&read_lockfile(project.dir.path()));
    assert_eq!(keys_in_store(project.config, &all).len(), all.len(), "so is the added one");
}
