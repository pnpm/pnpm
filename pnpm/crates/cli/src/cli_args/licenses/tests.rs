use super::{
    BelongsTo,
    LicenseInfo,
    LicensesArgs,
    LicensesDependencyOptions,
    dependencies::{
        LicensesInclude,
        collect_dependencies,
        compare_package_names,
        select_newer_version,
    },
    license_resolver::{
        extract_license_author,
        extract_license_homepage,
    },
    lockfiles::LicensedDependency,
    record_license,
    render_package_name,
};
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    PeerEdgeOptions,
};
use pnpm_modules_yaml::IncludedDependencies as Include;
use pnpm_package_is_installable::InstallabilityOptions;
use serde_json::json;
use tempfile::TempDir;

#[test]
fn license_store_slot_follows_the_lockfile_runtime_pin() {
    let dir = TempDir::new().unwrap();
    let lockfile = |importers: &str| -> Lockfile {
        serde_saphyr::from_str(&format!(
            "lockfileVersion: '9.0'\nimporters: {importers}\nsnapshots:\n  native@1.0.0: {{}}\n",
        ))
        .unwrap()
    };
    let unpinned = lockfile("{}");
    let pinned = lockfile(
        "\n  .:\n    devDependencies:\n      node:\n        specifier: runtime:18.0.0\n        version: runtime:18.0.0",
    );
    let key = "native@1.0.0".parse().unwrap();
    let mut config = Config {
        enable_global_virtual_store: true,
        global_virtual_store_dir: dir.path().join("store/links"),
        ..Config::default()
    };
    config.allow_builds.insert("native".to_owned(), true);
    let slot_dir = |config: &Config, lockfile: &Lockfile| {
        crate::cli_args::lockfile_layout::lockfile_layout(config, dir.path(), lockfile)
            .unwrap()
            .slot_dir(&key)
    };
    let pinned_18 = pnpm_deps_restorer::VirtualStoreLayout::new(
        &config,
        Some(&pnpm_graph_hasher::engine_name(18, None, None)),
        pinned.snapshots.as_ref(),
        pinned.packages.as_ref(),
        Some(&pnpm_deps_restorer::AllowBuildPolicy::from_config(&config).unwrap()),
        Some(dir.path()),
    )
    .slot_dir(&key);
    assert_eq!(slot_dir(&config, &pinned), pinned_18);
    let host = slot_dir(&config, &unpinned);
    config.node_version = Some("20.0.0".to_owned());
    assert_eq!(slot_dir(&config, &unpinned), host, "nodeVersion does not move the store slot");
    assert_eq!(slot_dir(&config, &pinned), pinned_18);
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"devEngines":{"runtime":{"name":"node","version":"20.0.0","onFail":"warn"}}}"#,
    )
    .unwrap();
    assert_eq!(slot_dir(&config, &unpinned), host, "an undownloaded runtime does not either");
}

#[test]
fn test_include_logic() {
    let opts =
        LicensesDependencyOptions { prod: false, dev: false, no_optional: false, optional: false };
    let include = opts.include(true);
    assert!(include.groups.dependencies);
    assert!(include.groups.dev_dependencies);
    assert!(include.groups.optional_dependencies);
    assert!(include.project_optional_dependencies);

    let opts_prod =
        LicensesDependencyOptions { prod: true, dev: false, no_optional: false, optional: false };
    let include_prod = opts_prod.include(true);
    assert!(include_prod.groups.dependencies);
    assert!(!include_prod.groups.dev_dependencies);
    assert!(include_prod.groups.optional_dependencies);
    assert!(include_prod.project_optional_dependencies);

    let opts_dev =
        LicensesDependencyOptions { prod: false, dev: true, no_optional: false, optional: false };
    let include_dev = opts_dev.include(true);
    assert!(!include_dev.groups.dependencies);
    assert!(include_dev.groups.dev_dependencies);
    assert!(include_dev.groups.optional_dependencies);
    assert!(!include_dev.project_optional_dependencies);

    let opts_dev_no_optional =
        LicensesDependencyOptions { prod: false, dev: true, no_optional: true, optional: false };
    let include_dev_no_optional = opts_dev_no_optional.include(true);
    assert!(!include_dev_no_optional.groups.dependencies);
    assert!(include_dev_no_optional.groups.dev_dependencies);
    assert!(!include_dev_no_optional.groups.optional_dependencies);
    assert!(!include_dev_no_optional.project_optional_dependencies);

    let opts_optional =
        LicensesDependencyOptions { prod: false, dev: false, no_optional: false, optional: true };
    let include_optional = opts_optional.include(true);
    assert!(!include_optional.groups.dependencies);
    assert!(!include_optional.groups.dev_dependencies);
    assert!(include_optional.groups.optional_dependencies);
    assert!(include_optional.project_optional_dependencies);

    let opts_no_optional =
        LicensesDependencyOptions { prod: false, dev: false, no_optional: true, optional: false };
    let include_no_optional = opts_no_optional.include(true);
    assert!(include_no_optional.groups.dependencies);
    assert!(include_no_optional.groups.dev_dependencies);
    assert!(!include_no_optional.groups.optional_dependencies);
    assert!(!include_no_optional.project_optional_dependencies);
}

#[tokio::test]
async fn requires_a_lockfile() {
    let dir = TempDir::new().unwrap();
    let config = Config::default();
    let args = LicensesArgs {
        json: true,
        long: false,
        dependency_options: LicensesDependencyOptions {
            prod: false,
            dev: false,
            no_optional: false,
            optional: false,
        },
        params: vec!["list".to_string()],
    };

    let res = args.run(&config, dir.path(), false).await;
    assert_eq!(
        res.unwrap_err()
            .code()
            .unwrap()
            .to_string(),
        "ERR_PNPM_LICENSES_NO_LOCKFILE",
    );
}

#[tokio::test]
async fn test_no_subcommand_matches_pnpm_error_code() {
    let dir = TempDir::new().unwrap();
    let config = Config::default();
    let args = LicensesArgs {
        json: false,
        long: false,
        dependency_options: LicensesDependencyOptions {
            prod: false,
            dev: false,
            no_optional: false,
            optional: false,
        },
        params: vec![],
    };

    let err = args.run(&config, dir.path(), false).await.unwrap_err();
    assert!(format!("{err:?}").contains("ERR_PNPM_LICENCES_NO_SUBCOMMAND"));
}

#[test]
fn collects_every_importer_and_filters_unsupported_subtrees() {
    let lockfile: Lockfile = serde_saphyr::from_str(
        r"
lockfileVersion: '9.0'
importers:
  .:
    devDependencies:
      dev-only:
        specifier: 1.0.0
        version: 1.0.0
      darwin-only:
        specifier: 1.0.0
        version: 1.0.0
      '@esbuild/darwin-arm64':
        specifier: 1.0.0
        version: 1.0.0
  packages/a:
    dependencies:
      prod-only:
        specifier: 1.0.0
        version: 1.0.0
      required-darwin:
        specifier: 1.0.0
        version: 1.0.0
    optionalDependencies:
      linux-only:
        specifier: 1.0.0
        version: 1.0.0
packages:
  '@esbuild/darwin-arm64@1.0.0':
    resolution: {integrity: sha512-inferred-darwin}
  dev-only@1.0.0:
    resolution: {integrity: sha512-dev}
  darwin-only@1.0.0:
    resolution: {integrity: sha512-darwin}
    os: [darwin]
  hidden-child@1.0.0:
    resolution: {integrity: sha512-hidden}
  linux-only@1.0.0:
    resolution: {integrity: sha512-linux}
    os: [linux]
  prod-only@1.0.0:
    resolution: {integrity: sha512-prod}
  required-child@1.0.0:
    resolution: {integrity: sha512-required-child}
  required-darwin@1.0.0:
    resolution: {integrity: sha512-required-darwin}
    os: [darwin]
  visible-child@1.0.0:
    resolution: {integrity: sha512-visible}
snapshots:
  '@esbuild/darwin-arm64@1.0.0':
    optional: true
  dev-only@1.0.0: {}
  darwin-only@1.0.0:
    optional: true
    dependencies:
      hidden-child: 1.0.0
  hidden-child@1.0.0: {}
  linux-only@1.0.0:
    optional: true
  prod-only@1.0.0:
    dependencies:
      visible-child: 1.0.0
  required-child@1.0.0: {}
  required-darwin@1.0.0:
    dependencies:
      required-child: 1.0.0
  visible-child@1.0.0: {}
",
    )
    .unwrap();
    let include = LicensesInclude {
        groups: Include { dependencies: true, dev_dependencies: true, optional_dependencies: true },
        project_optional_dependencies: true,
    };

    let dependencies = collect_dependencies(
        &lockfile,
        lockfile.importers.keys(),
        include,
        &InstallabilityOptions {
            current_os: "linux",
            current_cpu: "x64",
            current_libc: "glibc",
            ..Default::default()
        },
        PeerEdgeOptions::default(),
    );

    assert_eq!(dependencies.len(), 6);
    assert_eq!(dependencies[&"dev-only@1.0.0".parse().unwrap()], BelongsTo::Dev);
    // An optional dependency the host does support is kept, classified by
    // `detect_dep_types` like any other reachable package.
    assert_eq!(dependencies[&"linux-only@1.0.0".parse().unwrap()], BelongsTo::Prod);
    assert_eq!(dependencies[&"prod-only@1.0.0".parse().unwrap()], BelongsTo::Prod);
    assert_eq!(dependencies[&"required-child@1.0.0".parse().unwrap()], BelongsTo::Prod);
    assert_eq!(dependencies[&"required-darwin@1.0.0".parse().unwrap()], BelongsTo::Prod);
    assert_eq!(dependencies[&"visible-child@1.0.0".parse().unwrap()], BelongsTo::Prod);
}

#[test]
fn renders_dev_classification() {
    let info = LicenseInfo {
        name: "dev-only".to_string(),
        versions: vec!["1.0.0".to_string()],
        paths: Vec::new(),
        license: "MIT".to_string(),
        registry_name: None,
        belongs_to: BelongsTo::Dev,
        selected_version: "1.0.0".to_string(),
        author: None,
        homepage: None,
        description: None,
    };

    let rendered = render_package_name(&info);
    assert!(rendered.starts_with("dev-only "));
    assert!(rendered.contains("(dev)"));
}

#[test]
fn renders_named_registry_alias_and_dev_classification() {
    let prod = LicenseInfo {
        name: "pkg-a".to_string(),
        versions: vec!["1.0.0".to_string()],
        paths: Vec::new(),
        license: "MIT".to_string(),
        registry_name: Some("work".to_string()),
        belongs_to: BelongsTo::Prod,
        selected_version: "1.0.0".to_string(),
        author: None,
        homepage: None,
        description: None,
    };
    let rendered_prod = console::strip_ansi_codes(&render_package_name(&prod)).into_owned();
    assert_eq!(rendered_prod, "pkg-a (work)");

    let dev = LicenseInfo { belongs_to: BelongsTo::Dev, ..prod };
    let rendered_dev = console::strip_ansi_codes(&render_package_name(&dev)).into_owned();
    assert_eq!(rendered_dev, "pkg-a (work) (dev)");
}

#[test]
fn selects_latest_version_classification_with_semver_precedence() {
    let mut info = LicenseInfo {
        name: "multiple-versions".to_string(),
        versions: vec!["2.0.0".to_string()],
        paths: Vec::new(),
        license: "MIT".to_string(),
        registry_name: None,
        belongs_to: BelongsTo::Prod,
        selected_version: "2.0.0".to_string(),
        author: None,
        homepage: None,
        description: None,
    };

    assert!(select_newer_version(&mut info, "10.0.0", BelongsTo::Dev));
    assert_eq!(info.belongs_to, BelongsTo::Dev);
    assert_eq!(info.selected_version, "10.0.0");
    assert!(!select_newer_version(&mut info, "3.0.0", BelongsTo::Prod));
    assert_eq!(info.belongs_to, BelongsTo::Dev);
}

#[test]
fn compares_package_names_like_javascript_locale_compare() {
    let mut names = [
        "string-width",
        "stringify-object",
        "string_decoder",
        "a~b",
        "a/b",
        "a.b",
        "a-b",
        "a_b",
        "a0b",
        "aab",
        "ab",
    ];
    names.sort_by(|left, right| compare_package_names(left, right));
    assert_eq!(
        names,
        [
            "a_b",
            "a-b",
            "a.b",
            "a/b",
            "a~b",
            "a0b",
            "aab",
            "ab",
            "string_decoder",
            "string-width",
            "stringify-object",
        ],
    );
}

#[test]
fn normalizes_author_for_license_reports() {
    assert_eq!(
        extract_license_author(&json!({
            "author": "The Babel Team <team@babel.dev> (https://babel.dev/team)"
        })),
        Some("The Babel Team".to_string()),
    );
    assert_eq!(
        extract_license_author(&json!({ "author": { "name": "The Babel Team" } })),
        Some("The Babel Team".to_string()),
    );
    assert_eq!(extract_license_author(&json!({ "author": "" })), Some(String::new()));
}

#[test]
fn normalizes_homepage_for_license_reports() {
    assert_eq!(
        extract_license_homepage(&json!({ "homepage": "babel.dev" })),
        Some("http://babel.dev".to_string()),
    );
    assert_eq!(
        extract_license_homepage(&json!({
            "repository": "git+https://github.com/babel/babel.git"
        })),
        Some("https://github.com/babel/babel#readme".to_string()),
    );
}

const OPTIONAL_PEER_LOCKFILE: &str = "lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      abc:
        specifier: 1.0.0
        version: 1.0.0(peer-a@1.0.0)(peer-c@1.0.0)
    devDependencies:
      peer-a:
        specifier: 1.0.0
        version: 1.0.0
      peer-c:
        specifier: 1.0.0
        version: 1.0.0
packages:
  abc@1.0.0:
    resolution: {integrity: sha512-abc}
    peerDependencies:
      peer-a: ^1.0.0
      peer-c: ^1.0.0
    peerDependenciesMeta:
      peer-c:
        optional: true
  peer-a@1.0.0:
    resolution: {integrity: sha512-a}
  peer-c@1.0.0:
    resolution: {integrity: sha512-c}
snapshots:
  abc@1.0.0(peer-a@1.0.0)(peer-c@1.0.0):
    dependencies:
      peer-a: 1.0.0
    optionalDependencies:
      peer-c: 1.0.0
  peer-a@1.0.0: {}
  peer-c@1.0.0: {}
";

fn optional_peer_dependencies(include: LicensesInclude) -> Vec<(String, BelongsTo)> {
    let lockfile: Lockfile = serde_saphyr::from_str(OPTIONAL_PEER_LOCKFILE).unwrap();
    let mut dependencies = collect_dependencies(
        &lockfile,
        lockfile.importers.keys(),
        include,
        &InstallabilityOptions::default(),
        PeerEdgeOptions::default(),
    )
    .into_iter()
    .map(|(key, belongs_to)| (key.to_string(), belongs_to))
    .collect::<Vec<_>>();
    dependencies.sort_by(|left, right| left.0.cmp(&right.0));
    dependencies
}

#[test]
fn a_prod_listing_leaves_out_an_optional_peer_only_a_dev_dependency_provides() {
    let dependencies = optional_peer_dependencies(LicensesInclude {
        groups: Include {
            dependencies: true,
            dev_dependencies: false,
            optional_dependencies: true,
        },
        project_optional_dependencies: true,
    });
    assert_eq!(
        dependencies,
        [
            ("abc@1.0.0(peer-a@1.0.0)(peer-c@1.0.0)".to_string(), BelongsTo::Prod),
            ("peer-a@1.0.0".to_string(), BelongsTo::Prod),
        ],
    );
}

#[test]
fn a_dev_dependency_that_satisfies_an_optional_peer_stays_dev() {
    let dependencies = optional_peer_dependencies(LicensesInclude {
        groups: Include { dependencies: true, dev_dependencies: true, optional_dependencies: true },
        project_optional_dependencies: true,
    });
    assert_eq!(
        dependencies,
        [
            ("abc@1.0.0(peer-a@1.0.0)(peer-c@1.0.0)".to_string(), BelongsTo::Prod),
            ("peer-a@1.0.0".to_string(), BelongsTo::Prod),
            ("peer-c@1.0.0".to_string(), BelongsTo::Dev),
        ],
    );
}

#[tokio::test]
async fn license_report_keeps_newest_metadata_and_every_installed_version() {
    let workspace = TempDir::new().unwrap();
    let mut groups = indexmap::IndexMap::new();
    for version in ["1.0.0", "3.0.0", "2.0.0"] {
        let dir = workspace.path().join(version);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            json!({
                "name": "alpha",
                "version": version,
                "license": "MIT",
                "author": version,
                "homepage": format!("https://example.com/{version}"),
                "description": version,
            })
            .to_string(),
        )
        .unwrap();
        let dependency = LicensedDependency {
            store_key: None,
            key: format!("alpha@{version}").parse().unwrap(),
            belongs_to: BelongsTo::Prod,
            name: "alpha".to_string(),
            version: version.to_string(),
            registry_name: None,
        };
        record_license(&mut groups, &dependency, &dir, None).await;
    }
    let info = &groups["MIT"][&("alpha".to_string(), None)];
    assert_eq!(info.author.as_deref(), Some("3.0.0"));
    assert_eq!(info.homepage.as_deref(), Some("https://example.com/3.0.0"));
    assert_eq!(info.description.as_deref(), Some("3.0.0"));
    assert_eq!(info.versions, ["1.0.0", "3.0.0", "2.0.0"]);
    assert_eq!(info.paths.len(), 3);
}

#[tokio::test]
async fn license_report_separates_default_and_named_registry_packages() {
    let workspace = TempDir::new().unwrap();
    let mut groups = indexmap::IndexMap::new();

    for (subdir, key_str, version, registry_name) in [
        ("default", "alpha@1.0.0", "1.0.0", None),
        ("work-1", "alpha@work:1.0.0", "1.0.0", Some("work".to_string())),
        ("work-2", "alpha@work:2.0.0", "2.0.0", Some("work".to_string())),
    ] {
        let dir = workspace.path().join(subdir);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            json!({ "name": "alpha", "version": version, "license": "MIT" }).to_string(),
        )
        .unwrap();
        let dependency = LicensedDependency {
            store_key: None,
            key: key_str.parse().unwrap(),
            belongs_to: BelongsTo::Prod,
            name: "alpha".to_string(),
            version: version.to_string(),
            registry_name,
        };
        record_license(&mut groups, &dependency, &dir, None).await;
    }

    let mit = &groups["MIT"];
    assert_eq!(mit.len(), 2);
    let default_entry = &mit[&("alpha".to_string(), None)];
    assert_eq!(default_entry.versions, ["1.0.0"]);
    assert_eq!(default_entry.registry_name, None);

    let work_entry = &mit[&("alpha".to_string(), Some("work".to_string()))];
    assert_eq!(work_entry.versions, ["1.0.0", "2.0.0"]);
    assert_eq!(work_entry.registry_name.as_deref(), Some("work"));
}
