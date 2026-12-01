use super::{
    BTreeMap,
    EnvLockfile,
    FixtureResolver,
    PackageKey,
    SpecifierAndResolution,
    TempDir,
    clean_spec,
    harness,
    options,
};
use crate::{
    resolve_optional_subdeps,
    resolve_platforms::record_resolve_platforms,
};
use pnpm_lockfile::SnapshotEntry;
use pnpm_package_is_installable::SupportedPlatform;

fn linux() -> Vec<SupportedPlatform> {
    vec!["linux-x64".parse().unwrap()]
}

fn locked() -> SpecifierAndResolution {
    SpecifierAndResolution { specifier: "1.0.0".to_string(), version: "1.0.0".to_string() }
}

#[test]
fn a_kept_undeclared_config_dependency_leaves_the_record_as_it_was() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let platforms = linux();
    let mut opts = options(&harness, root.path(), false);
    opts.lockfile.resolve_platforms = Some(&platforms);
    let mut env = EnvLockfile::create();
    for name in ["declared", "undeclared"] {
        env.root_importer_mut().config_dependencies
            .insert(name.to_string(), locked());
    }
    let mut config_deps = BTreeMap::new();
    config_deps.insert("declared".to_string(), clean_spec("1.0.0"));

    record_resolve_platforms(&mut env, &config_deps, &opts);
    assert_eq!(env.resolve_platforms(), None);

    config_deps.insert("undeclared".to_string(), clean_spec("1.0.0"));
    record_resolve_platforms(&mut env, &config_deps, &opts);
    assert_eq!(env.resolve_platforms(), Some(["linux-x64".to_string()].as_slice()));
}

#[tokio::test]
async fn a_config_dependency_shared_with_the_pinned_pnpm_keeps_every_platform() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let platforms = linux();
    let mut opts = options(&harness, root.path(), false);
    opts.lockfile.resolve_platforms = Some(&platforms);
    let platform = |name: &str, os: &str| serde_json::json!({ "name": name, "version": "12.0.0", "os": [os], "cpu": ["x64"] });
    let resolver = FixtureResolver::new()
        .package(platform("@pnpm/exe.linux-x64", "linux"))
        .package(platform("@pnpm/exe.win32-x64", "win32"));
    let manifest = serde_json::json!({
        "name": "pnpm",
        "version": "12.0.0",
        "optionalDependencies": {
            "@pnpm/exe.linux-x64": "12.0.0",
            "@pnpm/exe.win32-x64": "12.0.0",
        },
    });
    let mut env = EnvLockfile::create();
    env.root_importer_mut().package_manager_dependencies = Some(BTreeMap::from([(
        "pnpm".to_string(),
        SpecifierAndResolution { specifier: "12.0.0".to_string(), version: "12.0.0".to_string() },
    )]));
    let pnpm: PackageKey = "pnpm@12.0.0".parse().unwrap();
    env.snapshots.insert(pnpm, SnapshotEntry::default());

    let shared = resolve_optional_subdeps("pnpm", &manifest, &resolver, &opts, &mut env)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared.len(), 2);

    let other = serde_json::json!({ "name": "other", "version": "12.0.0", "optionalDependencies": manifest["optionalDependencies"] });
    let filtered = resolve_optional_subdeps("other", &other, &resolver, &opts, &mut env)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(filtered.len(), 1);
}
