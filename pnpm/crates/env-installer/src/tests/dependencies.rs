use super::{
    BTreeMap,
    ConfigDepError,
    EnvLockfile,
    FixtureResolver,
    PackageKey,
    SilentReporter,
    SpecifierAndResolution,
    TempDir,
    build_resolver,
    clean_spec,
    harness,
    is_package_manager_resolved,
    options,
    pnpm_engine_packages,
    resolve_and_install_config_deps,
    resolve_package_manager_integrities,
};
use pnpm_package_is_installable::SupportedPlatform;

#[tokio::test]
async fn records_optional_subdeps_with_platform_fields() {
    let harness = harness();
    let (resolver, _cache) = build_resolver(&harness.registry_url);
    let root = TempDir::new().unwrap();

    let mut config_deps = BTreeMap::new();
    config_deps.insert(
        "@pnpm.e2e/support-different-architectures".to_string(),
        clean_spec("1.0.0"),
    );

    resolve_and_install_config_deps::<SilentReporter>(
        &config_deps,
        &resolver,
        &options(&harness, root.path(), false),
    )
    .await
    .unwrap();

    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    let parent_key = "@pnpm.e2e/support-different-architectures@1.0.0".parse().unwrap();
    let optionals = env.snapshots[&parent_key].optional_dependencies
        .as_ref()
        .expect("optional subdeps recorded");
    assert_eq!(optionals.len(), 8, "all eight platform variants are recorded");

    let only_linux = "@pnpm.e2e/only-linux-x64-glibc@1.0.0".parse().unwrap();
    let metadata = env.packages.get(&only_linux).expect("platform subdep recorded in packages");
    assert_eq!(metadata.os.as_deref(), Some(["linux".to_string()].as_slice()));
    assert_eq!(metadata.cpu.as_deref(), Some(["x64".to_string()].as_slice()));
    assert_eq!(metadata.libc.as_deref(), Some(["glibc".to_string()].as_slice()));
}

#[tokio::test]
async fn resolves_package_manager_dependencies_graph() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let resolver = FixtureResolver::new()
        .package(serde_json::json!({
            "name": "pnpm",
            "version": "11.0.0",
            "bin": "bin/pnpm.cjs",
            "engines": { "node": ">=22.0.0" },
        }))
        .package(serde_json::json!({
            "name": "@pnpm/exe",
            "version": "11.0.0",
            "bin": { "pnpm": "bin/pnpm.cjs" },
            "dependencies": { "detect-libc": "2.0.0" },
            "optionalDependencies": { "@pnpm/linuxstatic-x64": "11.0.0" },
        }))
        .package(serde_json::json!({
            "name": "detect-libc",
            "version": "2.0.0",
            "engines": { "node": ">=8" },
        }))
        .package(serde_json::json!({
            "name": "@pnpm/linuxstatic-x64",
            "version": "11.0.0",
            "cpu": ["x64"],
            "os": ["linux"],
            "libc": "musl",
        }));

    resolve_package_manager_integrities(
        pnpm_engine_packages("11.0.0"),
        "^11.0.0",
        "11.0.0",
        &resolver,
        &options(&harness, root.path(), false),
        false,
    )
    .await
    .unwrap();

    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    let pm_deps = env.importers[EnvLockfile::ROOT_IMPORTER_KEY]
        .package_manager_dependencies
        .as_ref()
        .expect("package manager deps recorded");
    assert_eq!(pm_deps["pnpm"].specifier, "^11.0.0");
    assert_eq!(pm_deps["pnpm"].version, "11.0.0");
    assert_eq!(pm_deps["@pnpm/exe"].specifier, "^11.0.0");
    assert_eq!(pm_deps["@pnpm/exe"].version, "11.0.0");

    let pnpm_key: PackageKey = "pnpm@11.0.0".parse().unwrap();
    let exe_key: PackageKey = "@pnpm/exe@11.0.0".parse().unwrap();
    let libc_key: PackageKey = "detect-libc@2.0.0".parse().unwrap();
    let platform_key: PackageKey = "@pnpm/linuxstatic-x64@11.0.0".parse().unwrap();

    assert_eq!(env.packages[&pnpm_key].has_bin, Some(true));
    assert_eq!(env.packages[&pnpm_key].engines.as_ref().unwrap()["node"], ">=22.0.0");
    assert_eq!(env.packages[&exe_key].has_bin, Some(true));
    assert_eq!(env.packages[&platform_key].libc.as_deref(), Some(["musl".to_string()].as_slice()));

    let exe_snapshot = &env.snapshots[&exe_key];
    let detect_libc_name = "detect-libc".parse().unwrap();
    let platform_name = "@pnpm/linuxstatic-x64".parse().unwrap();
    let detect_libc_ref =
        exe_snapshot.dependencies.as_ref().unwrap()[&detect_libc_name].to_string();
    assert_eq!(detect_libc_ref, "2.0.0");
    assert_eq!(
        exe_snapshot.optional_dependencies.as_ref().unwrap()[&platform_name].to_string(),
        "11.0.0",
    );
    assert!(env.snapshots[&platform_key].optional);
    assert!(!env.snapshots[&libc_key].optional);
    assert!(is_package_manager_resolved(&env, "^11.0.0", "11.0.0", None));
    assert!(!is_package_manager_resolved(&env, "~11.0.0", "11.0.0", None));

    let mut env_with_extra_pm_dep = env.clone();
    env_with_extra_pm_dep.importers
        .get_mut(EnvLockfile::ROOT_IMPORTER_KEY)
        .unwrap()
        .package_manager_dependencies
        .as_mut()
        .unwrap()
        .insert(
            "yarn".to_string(),
            SpecifierAndResolution { specifier: "1.0.0".to_string(), version: "1.0.0".to_string() },
        );
    assert!(!is_package_manager_resolved(&env_with_extra_pm_dep, "^11.0.0", "11.0.0", None));
}

#[tokio::test]
async fn resolves_package_manager_dependencies_without_exe_from_v12() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let resolver = FixtureResolver::new()
        .package(serde_json::json!({
            "name": "pnpm",
            "version": "12.0.0",
            "bin": { "pnpm": "pnpm" },
            "optionalDependencies": { "@pnpm/exe.linux-x64": "12.0.0" },
        }))
        .package(serde_json::json!({
            "name": "@pnpm/exe.linux-x64",
            "version": "12.0.0",
            "cpu": ["x64"],
            "os": ["linux"],
        }));

    resolve_package_manager_integrities(
        pnpm_engine_packages("12.0.0"),
        "^12.0.0",
        "12.0.0",
        &resolver,
        &options(&harness, root.path(), false),
        false,
    )
    .await
    .unwrap();

    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    let pm_deps = env.importers[EnvLockfile::ROOT_IMPORTER_KEY]
        .package_manager_dependencies
        .as_ref()
        .expect("package manager deps recorded");
    assert_eq!(pm_deps.len(), 1);
    assert_eq!(pm_deps["pnpm"].specifier, "^12.0.0");
    assert_eq!(pm_deps["pnpm"].version, "12.0.0");
    assert!(!pm_deps.contains_key("@pnpm/exe"));

    let pnpm_key: PackageKey = "pnpm@12.0.0".parse().unwrap();
    let platform_key: PackageKey = "@pnpm/exe.linux-x64@12.0.0".parse().unwrap();
    assert!(env.packages.contains_key(&pnpm_key));
    assert!(env.packages.contains_key(&platform_key));
    let platform_name = "@pnpm/exe.linux-x64".parse().unwrap();
    assert_eq!(
        env.snapshots[&pnpm_key].optional_dependencies.as_ref().unwrap()[&platform_name].to_string(
        ),
        "12.0.0",
    );
    assert!(is_package_manager_resolved(&env, "^12.0.0", "12.0.0", None));
}

#[tokio::test]
async fn resolves_package_manager_dependencies_without_exe_before_it_was_published() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let resolver = FixtureResolver::new()
        .package(serde_json::json!({
            "name": "pnpm",
            "version": "6.16.0",
            "bin": { "pnpm": "bin/pnpm.cjs", "pnpx": "bin/pnpx.cjs" },
        }));

    resolve_package_manager_integrities(
        pnpm_engine_packages("6.16.0"),
        "^6.0.0",
        "6.16.0",
        &resolver,
        &options(&harness, root.path(), false),
        false,
    )
    .await
    .unwrap();

    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    let pm_deps = env.importers[EnvLockfile::ROOT_IMPORTER_KEY]
        .package_manager_dependencies
        .as_ref()
        .expect("package manager deps recorded");
    assert_eq!(pm_deps.len(), 1);
    assert_eq!(pm_deps["pnpm"].specifier, "^6.0.0");
    assert_eq!(pm_deps["pnpm"].version, "6.16.0");
    assert!(!pm_deps.contains_key("@pnpm/exe"));

    let pnpm_key: PackageKey = "pnpm@6.16.0".parse().unwrap();
    assert!(env.packages.contains_key(&pnpm_key));
    assert!(env.snapshots.contains_key(&pnpm_key));
    assert!(is_package_manager_resolved(&env, "^6.0.0", "6.16.0", None));
    assert!(!is_package_manager_resolved(&env, "^6.0.0", "6.17.1", None));
}

#[tokio::test]
async fn resolves_package_manager_dependencies_with_exe_at_first_published_version() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let resolver = FixtureResolver::new()
        .package(serde_json::json!({
            "name": "pnpm",
            "version": "6.17.1",
            "bin": { "pnpm": "bin/pnpm.cjs", "pnpx": "bin/pnpx.cjs" },
        }))
        .package(serde_json::json!({
            "name": "@pnpm/exe",
            "version": "6.17.1",
            "bin": { "pnpm": "pnpm" },
            "optionalDependencies": { "@pnpm/macos-arm64": "6.17.1" },
        }))
        .package(serde_json::json!({
            "name": "@pnpm/macos-arm64",
            "version": "6.17.1",
            "cpu": ["arm64"],
            "os": ["darwin"],
        }));

    resolve_package_manager_integrities(
        pnpm_engine_packages("6.17.1"),
        "^6.0.0",
        "6.17.1",
        &resolver,
        &options(&harness, root.path(), false),
        false,
    )
    .await
    .unwrap();

    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    let pm_deps = env.importers[EnvLockfile::ROOT_IMPORTER_KEY]
        .package_manager_dependencies
        .as_ref()
        .expect("package manager deps recorded");
    assert_eq!(pm_deps.len(), 2);
    assert_eq!(pm_deps["pnpm"].version, "6.17.1");
    assert_eq!(pm_deps["@pnpm/exe"].version, "6.17.1");

    let exe_key: PackageKey = "@pnpm/exe@6.17.1".parse().unwrap();
    let platform_key: PackageKey = "@pnpm/macos-arm64@6.17.1".parse().unwrap();
    assert!(env.packages.contains_key(&exe_key));
    assert!(env.packages.contains_key(&platform_key));
    assert!(is_package_manager_resolved(&env, "^6.0.0", "6.17.1", None));
}

#[tokio::test]
async fn rejects_optional_subdep_with_non_exact_version() {
    let harness = harness();
    let (resolver, _cache) = build_resolver(&harness.registry_url);
    let root = TempDir::new().unwrap();

    // @pnpm.e2e/foobar declares `@pnpm.e2e/bar: "^100.0.0"` as an
    // optionalDependency, a range, which config deps forbid.
    let mut config_deps = BTreeMap::new();
    config_deps.insert("@pnpm.e2e/foobar".to_string(), clean_spec("100.0.0"));

    let error = resolve_and_install_config_deps::<SilentReporter>(
        &config_deps,
        &resolver,
        &options(&harness, root.path(), false),
    )
    .await
    .expect_err("a non-exact optional subdep must be rejected");
    assert!(
        matches!(error, ConfigDepError::OptionalNotExact { .. }),
        "unexpected error: {error:?}",
    );
}

fn pnpm_with_platform_packages() -> FixtureResolver {
    let platform = |name: &str, os: &str, cpu: &str| serde_json::json!({ "name": name, "version": "12.0.0", "os": [os], "cpu": [cpu] });
    FixtureResolver::new()
        .package(serde_json::json!({
            "name": "pnpm",
            "version": "12.0.0",
            "bin": { "pnpm": "pnpm" },
            "optionalDependencies": {
                "@pnpm/exe.linux-x64": "12.0.0",
                "@pnpm/exe.darwin-arm64": "12.0.0",
                "@pnpm/exe.win32-x64": "12.0.0",
            },
        }))
        .package(platform("@pnpm/exe.linux-x64", "linux", "x64"))
        .package(platform("@pnpm/exe.darwin-arm64", "darwin", "arm64"))
        .package(platform("@pnpm/exe.win32-x64", "win32", "x64"))
}

fn platforms(names: &[&str]) -> Vec<SupportedPlatform> {
    names
        .iter()
        .map(|name| name.parse::<SupportedPlatform>())
        .map(Result::unwrap)
        .collect()
}

fn recorded_platform_packages(env: &EnvLockfile) -> Vec<String> {
    let pnpm_key: PackageKey = "pnpm@12.0.0".parse().unwrap();
    let mut names: Vec<_> = env.snapshots[&pnpm_key].optional_dependencies
        .iter()
        .flatten()
        .map(|(name, _)| name.to_string())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn package_manager_dependencies_cover_only_the_resolve_platforms() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let resolve = platforms(&["linux-x64", "darwin-arm64"]);
    let mut opts = options(&harness, root.path(), false);
    opts.lockfile.resolve_platforms = Some(&resolve);

    resolve_package_manager_integrities(
        pnpm_engine_packages("12.0.0"),
        "^12.0.0",
        "12.0.0",
        &pnpm_with_platform_packages(),
        &opts,
        false,
    )
    .await
    .unwrap();

    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    assert_eq!(recorded_platform_packages(&env), ["@pnpm/exe.darwin-arm64", "@pnpm/exe.linux-x64"]);
    let win32: PackageKey = "@pnpm/exe.win32-x64@12.0.0".parse().unwrap();
    assert!(!env.packages.contains_key(&win32));
    assert_eq!(
        env.resolve_platforms(pnpm_lockfile::EnvDependencyGroup::PackageManager),
        Some(SupportedPlatform::sorted_names(&resolve).as_slice()),
    );
    assert!(is_package_manager_resolved(&env, "^12.0.0", "12.0.0", Some(&resolve)));
    assert!(!is_package_manager_resolved(&env, "^12.0.0", "12.0.0", None));
}

#[tokio::test]
async fn a_changed_resolve_list_resolves_package_manager_dependencies_again() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let linux = platforms(&["linux-x64"]);
    let mut opts = options(&harness, root.path(), false);
    opts.lockfile.resolve_platforms = Some(&linux);
    resolve_package_manager_integrities(
        pnpm_engine_packages("12.0.0"),
        "^12.0.0",
        "12.0.0",
        &pnpm_with_platform_packages(),
        &opts,
        false,
    )
    .await
    .unwrap();

    let widened = platforms(&["linux-x64", "win32-x64"]);
    let mut frozen = options(&harness, root.path(), true);
    frozen.lockfile.resolve_platforms = Some(&widened);
    let error = resolve_package_manager_integrities(
        pnpm_engine_packages("12.0.0"),
        "^12.0.0",
        "12.0.0",
        &pnpm_with_platform_packages(),
        &frozen,
        false,
    )
    .await
    .unwrap_err();
    assert!(matches!(error, ConfigDepError::FrozenLockfileOutdated { .. }), "{error:?}");

    let mut opts = options(&harness, root.path(), false);
    opts.lockfile.resolve_platforms = Some(&widened);
    resolve_package_manager_integrities(
        pnpm_engine_packages("12.0.0"),
        "^12.0.0",
        "12.0.0",
        &pnpm_with_platform_packages(),
        &opts,
        false,
    )
    .await
    .unwrap();
    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    assert_eq!(recorded_platform_packages(&env), ["@pnpm/exe.linux-x64", "@pnpm/exe.win32-x64"]);

    resolve_package_manager_integrities(
        pnpm_engine_packages("12.0.0"),
        "^12.0.0",
        "12.0.0",
        &pnpm_with_platform_packages(),
        &options(&harness, root.path(), false),
        false,
    )
    .await
    .unwrap();
    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    assert_eq!(recorded_platform_packages(&env).len(), 3);
    assert_eq!(env.resolve_platforms(pnpm_lockfile::EnvDependencyGroup::PackageManager), None);
    assert!(env.settings.is_none());
}

fn recorded_subdep_platforms(env: &EnvLockfile) -> Vec<String> {
    let parent_key: PackageKey = "@pnpm.e2e/support-different-architectures@1.0.0".parse().unwrap();
    let mut platforms: Vec<_> = env.snapshots[&parent_key].optional_dependencies
        .iter()
        .flatten()
        .map(|(name, version)| {
            let key: PackageKey = format!("{name}@{version}").parse().unwrap();
            let metadata = &env.packages[&key];
            let field = |values: Option<&[String]>| values.unwrap_or_default().join(",");
            format!(
                "{}-{}{}",
                field(metadata.os.as_deref()),
                field(metadata.cpu.as_deref()),
                metadata.libc
                    .as_deref()
                    .map(|libc| format!("-{}", libc.join(",")))
                    .unwrap_or_default(),
            )
        })
        .collect();
    platforms.sort();
    platforms
}

async fn install_support_different_architectures(
    harness: &super::Harness,
    root: &std::path::Path,
    resolve: Option<&[SupportedPlatform]>,
    frozen: bool,
) -> Result<(), ConfigDepError> {
    let (resolver, _cache) = build_resolver(&harness.registry_url);
    let mut config_deps = BTreeMap::new();
    config_deps.insert(
        "@pnpm.e2e/support-different-architectures".to_string(),
        clean_spec("1.0.0"),
    );
    let mut opts = options(harness, root, frozen);
    opts.lockfile.resolve_platforms = resolve;
    resolve_and_install_config_deps::<SilentReporter>(&config_deps, &resolver, &opts).await
}

#[tokio::test]
async fn config_dependencies_record_the_optional_subdeps_of_the_resolve_platforms() {
    let harness = harness();
    let root = TempDir::new().unwrap();
    let install = |resolve, frozen| {
        install_support_different_architectures(&harness, root.path(), resolve, frozen)
    };

    let linux = platforms(&["linux-x64"]);
    install(Some(&linux), false).await.unwrap();
    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    let linux_only = recorded_subdep_platforms(&env);
    assert!(!linux_only.is_empty());
    assert!(
        linux_only
            .iter()
            .all(|platform| platform.starts_with("linux-x64")),
        "{linux_only:?}",
    );
    assert_eq!(
        env.resolve_platforms(pnpm_lockfile::EnvDependencyGroup::Config),
        Some(SupportedPlatform::sorted_names(&linux).as_slice()),
    );

    let widened = platforms(&["linux-x64", "darwin-arm64"]);
    let error = install(Some(&widened), true).await.unwrap_err();
    assert!(matches!(error, ConfigDepError::FrozenLockfileOutdated { .. }), "{error:?}");
    install(Some(&widened), false).await.unwrap();
    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    let with_darwin = recorded_subdep_platforms(&env);
    assert!(
        with_darwin
            .iter()
            .any(|platform| platform.starts_with("darwin-arm64")),
        "{with_darwin:?}",
    );
    assert!(with_darwin.len() > linux_only.len(), "{with_darwin:?}");

    install(None, false).await.unwrap();
    let env = EnvLockfile::read(root.path()).unwrap().expect("env lockfile written");
    assert_eq!(recorded_subdep_platforms(&env).len(), 8);
    assert!(env.settings.is_none());
}
