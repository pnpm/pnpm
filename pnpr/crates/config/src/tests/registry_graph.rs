use super::{
    super::FeatureOverrides,
    listen,
    load_with_graph,
    load_with_graph_and_overrides,
};
use pnpr_error::RegistryError;
use pnpr_registry::Ecosystem;
use std::path::Path;

/// A router registry routes each package to exactly one concrete source (the
/// first listed source whose declared patterns claim it) the safe
/// alternative to a multi-upstream fallback chain.
#[test]
fn from_yaml_str_router_routes_each_package_to_one_source() {
    let yaml = "\
storage: ./s
registries:
  npmjs:
    type: upstream
    url: https://registry.npmjs.org/
    public: true
  corp:
    type: upstream
    url: https://npm.corp.example/
    packages: { '@corp/*': {} }
  main:
    type: router
    sources: [corp, npmjs]
defaultRegistry: main
";
    let config = load_with_graph(yaml, Path::new("/x"), listen(), None).unwrap();
    // Both upstream registries are exposed as upstreams for serving.
    assert!(config.routing.upstreams.contains_key("npmjs"));
    assert!(config.routing.upstreams.contains_key("corp"));
    assert!(config.routing.upstreams["npmjs"].public);
    assert!(!config.routing.upstreams["corp"].public);
    assert_eq!(config.routing.registries.default_registry(), Some("main"));
    assert!(config.routing.registries.is_router("main"));
    match config.routing.registries.resolve("main", Ecosystem::Npm, "@corp/secret") {
        pnpr_registry::Resolved::Concrete { registry, .. } => assert_eq!(registry, "corp"),
        other => panic!("expected @corp/* -> corp, got {other:?}"),
    }
    match config.routing.registries.resolve("main", Ecosystem::Npm, "lodash") {
        pnpr_registry::Resolved::Concrete { registry, .. } => assert_eq!(registry, "npmjs"),
        other => panic!("expected lodash -> npmjs, got {other:?}"),
    }
}

/// A misordered router (the pattern-less catch-all listed before a narrower
/// private source) fails config load rather than silently serving a private
/// scope from the public source.
#[test]
fn from_yaml_str_rejects_misordered_router() {
    let yaml = "\
storage: ./s
registries:
  npmjs: { type: upstream, url: https://registry.npmjs.org/, public: true }
  acme: { type: hosted, namespace: acme, packages: { '@acme/*': {} } }
  main:
    type: router
    sources: [npmjs, acme]
";
    let err = load_with_graph(yaml, Path::new("/x"), listen(), None)
        .expect_err("misordered router must be rejected");
    assert!(err.to_string().contains("unreachable"), "unexpected error: {err}");
}

/// An unsupported wildcard key in a registry's `packages:` fails config load, named
/// for the offending registry, rather than becoming a claim that never matches.
#[test]
fn from_yaml_str_rejects_invalid_registry_pattern() {
    let yaml = "\
storage: ./s
registries:
  acme: { type: hosted, namespace: acme, packages: { '@acme/ba*r': {} } }
";
    let err = load_with_graph(yaml, Path::new("/x"), listen(), None)
        .expect_err("an unsupported registry pattern must be rejected");
    let message = err.to_string();
    assert!(message.contains("acme"), "expected the registry named, got: {message}");
    assert!(message.contains("@acme/ba*r"), "expected the pattern named, got: {message}");
}

/// A duplicate key within one registry's `packages:` map fails config load,
/// the one within-registry error (selection is by specificity, so nothing
/// else about the map can be a defect).
#[test]
fn from_yaml_str_rejects_duplicate_registry_pattern() {
    let yaml = "\
storage: ./s
registries:
  acme: { type: hosted, namespace: acme, packages: { '@acme/*': {}, '@acme/*': {} } }
";
    let err = load_with_graph(yaml, Path::new("/x"), listen(), None)
        .expect_err("a duplicate packages key must be rejected");
    assert!(err.to_string().contains("@acme/*"), "{err}");
}

/// `defaultRegistry` naming an undefined registry fails closed.
#[test]
fn from_yaml_str_rejects_undefined_default_registry() {
    let yaml = "\
storage: ./s
registries:
  npmjs: { type: upstream, url: https://registry.npmjs.org/, public: true }
defaultRegistry: ghost
";
    let err = load_with_graph(yaml, Path::new("/x"), listen(), None)
        .expect_err("undefined default target must be rejected");
    assert!(err.to_string().contains("defaultRegistry"), "unexpected error: {err}");
}

/// Two hosted registries of the same ecosystem sharing a `namespace`
/// would alias the same storage, so the collision must be rejected at load,
/// while two hosted registries of different ecosystems may share a `namespace`.
#[test]
fn from_yaml_str_rejects_duplicate_hosted_namespace_within_ecosystem_and_allows_across_ecosystems()
{
    let yaml = "\
storage: ./s
registries:
  acme:
    type: hosted
    namespace: shared
  acme-mirror:
    type: hosted
    namespace: shared
";
    let err = load_with_graph(yaml, Path::new("/x"), listen(), None)
        .expect_err(
            "two hosted registries of the same ecosystem on the same namespace must be rejected",
        );
    assert!(err.to_string().contains("reuses the `namespace`"), "unexpected error: {err}");

    let cross_ecosystem = "\
storage: ./s
registries:
  acme-npm:
    type: hosted
    namespace: shared
  acme-cargo:
    type: hosted
    ecosystem: cargo
    namespace: shared
";
    let mut config = load_with_graph(cross_ecosystem, Path::new("/x"), listen(), None).unwrap();
    config.routing.ensure_valid_registry_graph(config.features.registry.enabled).unwrap();
    assert_eq!(config.routing.hosted["acme-npm"].namespace, "shared");
    assert_eq!(config.routing.hosted["acme-cargo"].namespace, "shared");
}

/// A dot-prefixed `namespace` would alias a reserved dot-directory inside the
/// storage root, most dangerously `.pnpr-cache`, putting authoritative
/// packages under the path operators are told is safe to wipe.
#[test]
fn from_yaml_str_rejects_dot_prefixed_hosted_namespace() {
    for namespace in [".pnpr-cache", ".metadata", ".hidden"] {
        let yaml = format!(
            "storage: ./s\nregistries:\n  sneaky:\n    type: hosted\n    namespace: {namespace}\n",
        );
        let err = load_with_graph(&yaml, Path::new("/x"), listen(), None)
            .expect_err("a dot-prefixed hosted namespace must be rejected");
        assert!(err.to_string().contains("path-safe"), "unexpected error for {namespace:?}: {err}");
    }
}

/// Windows strips a trailing dot from a path component and opens a device
/// name such as `con` as a device. Storage escapes uppercase letters, so
/// `NUL.txt` is stored under a name that is neither.
#[test]
fn from_yaml_str_rejects_hosted_namespaces_windows_cannot_store() {
    for namespace in ["acme.", "con", "nul.txt", "com1", "nul.TXT"] {
        let yaml = format!(
            "storage: ./s\nregistries:\n  sneaky:\n    type: hosted\n    namespace: {namespace}\n",
        );
        let err = load_with_graph(&yaml, Path::new("/x"), listen(), None)
            .expect_err("a namespace Windows cannot store must be rejected");
        assert!(err.to_string().contains("path-safe"), "unexpected error for {namespace:?}: {err}");
    }
    for namespace in ["NUL.txt", "Con", "console", "com0"] {
        let yaml = format!(
            "storage: ./s\nregistries:\n  fine:\n    type: hosted\n    namespace: {namespace}\n",
        );
        load_with_graph(&yaml, Path::new("/x"), listen(), None)
            .unwrap_or_else(|err| panic!("rejected {namespace:?}: {err}"));
    }
}

/// A registry name is a URL path segment and a lockfile key prefix, so a name
/// outside the prefix grammar fails at load.
#[test]
fn from_yaml_str_rejects_malformed_registry_names() {
    for name in [
        "'a/b'",
        "'npm/local'",
        "'..'",
        "'.hidden'",
        "'a b'",
        "'a%2Fb'",
        "'a?b'",
        "'a#b'",
        "'C:d'",
        "'1st'",
        "'-a'",
        "'_a'",
        "'team+a'",
        "'a~b'",
        "'@acme'",
        "'café'",
    ] {
        let yaml = format!("storage: ./s\nregistries:\n  {name}:\n    type: hosted\n");
        let err = load_with_graph(&yaml, Path::new("/x"), listen(), None)
            .expect_err("a malformed registry name must be rejected");
        assert!(
            err.to_string().contains("must start with a letter"),
            "unexpected error for {name}: {err}",
        );
    }
}

/// A registry named like a dependency specifier prefix would make
/// `<pkg>@<name>:<version>` ambiguous.
#[test]
fn from_yaml_str_rejects_reserved_registry_names() {
    for name in ["npm", "jsr", "workspace", "file", "git", "pkg", "PKG"] {
        let yaml = format!("storage: ./s\nregistries:\n  {name}:\n    type: hosted\n");
        let err = load_with_graph(&yaml, Path::new("/x"), listen(), None)
            .expect_err("a reserved registry name must be rejected");
        assert!(
            err.to_string().contains("reserved dependency specifier prefix"),
            "unexpected error for {name}: {err}",
        );
    }
}

#[test]
fn from_yaml_str_accepts_well_formed_registry_names() {
    for name in ["npmjs", "gh", "Team-A", "a.b_c-1"] {
        let yaml = format!("storage: ./s\nregistries:\n  {name}:\n    type: hosted\n");
        load_with_graph(&yaml, Path::new("/x"), listen(), None)
            .unwrap_or_else(|err| panic!("rejected {name}: {err}"));
    }
}

/// `--disable-registry` skips upstream-credential resolution but still
/// validates the registry graph, so a misconfigured router fails startup on a
/// resolver-only tier too instead of surfacing only when the registry is
/// re-enabled.
#[test]
fn cli_disable_registry_still_validates_the_registry_graph() {
    let yaml = "\
storage: ./s
registries:
  main:
    type: router
    sources: [ghost]
";
    let overrides = FeatureOverrides {
        disable_registry: true,
        disable_resolver: false,
        disable_artifacts: false,
        disable_pipeline: false,
    };
    let err = load_with_graph_and_overrides(yaml, Path::new("/x"), Some(listen()), None, overrides)
        .expect_err("a broken registry graph must fail even with the registry disabled");
    assert!(err.to_string().contains("ghost"), "unexpected error: {err}");
}

/// The internally-tagged registry enum names the valid kinds, so a typo'd `type:`
/// fails to load rather than being silently misrouted.
#[test]
fn from_yaml_str_rejects_unknown_registry_type() {
    let yaml = "\
storage: ./s
registries:
  npmjs:
    type: mirror
    url: https://registry.npmjs.org/
";
    let err = load_with_graph(yaml, Path::new("/x"), listen(), None)
        .expect_err("an unknown registry `type:` must be rejected");
    let message = err.to_string();
    assert!(message.contains("hosted"), "expected the valid kinds listed, got: {message}");
    assert!(message.contains("upstream"), "expected the valid kinds listed, got: {message}");
}

#[test]
fn from_yaml_str_reads_registry_ecosystems() {
    let yaml = "
registries:
  crates:
    type: hosted
    ecosystem: cargo
    namespace: crates
    packages:
      Demo_Crate: {}
  cratesio:
    type: upstream
    ecosystem: cargo
    url: https://index.crates.io/
    public: true
  cargo:
    type: router
    sources: [crates, cratesio]
  internal:
    type: hosted
    ecosystem: pypi
    namespace: python
    packages:
      Demo_Pkg.Extra: {}
      '**': {}
  local:
    type: hosted
";
    let config = load_with_graph(yaml, Path::new("/x"), listen(), None).unwrap();
    let registries = &config.routing.registries;
    assert_eq!(registries.ecosystem("crates"), Some(Ecosystem::Cargo));
    assert_eq!(registries.ecosystem("cratesio"), Some(Ecosystem::Cargo));
    assert_eq!(registries.ecosystem("cargo"), None);
    assert_eq!(registries.ecosystem("internal"), Some(Ecosystem::Pypi));
    assert_eq!(registries.ecosystem("local"), Some(Ecosystem::Npm));
    // Exact-name keys are canonicalized the way each ecosystem compares names.
    assert!(matches!(
        registries.resolve("cargo", Ecosystem::Cargo, "demo-crate"),
        pnpr_registry::Resolved::Concrete { registry: "crates", .. }
    ));
    assert!(matches!(
        registries.resolve("internal", Ecosystem::Pypi, "demo-pkg-extra"),
        pnpr_registry::Resolved::Concrete { registry: "internal", .. }
    ));
}

#[test]
fn from_yaml_str_accepts_mixed_routers_and_rejects_unknown_ecosystems_and_bad_keys() {
    let mixed = "
registries:
  crates: { type: hosted, ecosystem: cargo, namespace: crates }
  npmjs: { type: upstream, url: https://registry.npmjs.org/, public: true }
  main: { type: router, sources: [crates, npmjs] }
defaultRegistry: main
";
    let config = load_with_graph(mixed, Path::new("/x"), listen(), None).unwrap();
    assert!(matches!(
        config.routing.registries.resolve_default(Ecosystem::Cargo, "serde"),
        pnpr_registry::Resolved::Concrete { registry: "crates", .. }
    ));
    assert!(matches!(
        config.routing.registries.resolve_default(Ecosystem::Npm, "serde"),
        pnpr_registry::Resolved::Concrete { registry: "npmjs", .. }
    ));
    assert_eq!(
        config.routing.registries.resolve_default(Ecosystem::Pypi, "serde"),
        pnpr_registry::Resolved::Unclaimed,
    );

    let unknown = "
registries:
  gems: { type: hosted, ecosystem: rubygems }
";
    let err = load_with_graph(unknown, Path::new("/x"), listen(), None).unwrap_err();
    assert!(matches!(err, RegistryError::InvalidConfig { .. }), "{err}");

    let bad_crate_key = "
registries:
  crates:
    type: hosted
    ecosystem: cargo
    packages:
      'not a crate': {}
";
    let err = load_with_graph(bad_crate_key, Path::new("/x"), listen(), None).unwrap_err();
    assert!(err.to_string().contains(r#"cargo registry "crates" `packages:` key"#), "{err}");
}

#[test]
fn non_npm_router_sources_reject_scoped_wildcard_claims() {
    for ecosystem in ["cargo", "pypi"] {
        let yaml = format!(
            r"
registries:
  hosted:
    type: hosted
    ecosystem: {ecosystem}
    packages:
      '@scope/*': {{}}
  upstream:
    type: upstream
    ecosystem: {ecosystem}
    url: https://upstream.test/
    public: true
  main:
    type: router
    sources: [hosted, upstream]
defaultRegistry: main
",
        );
        let err = load_with_graph(&yaml, Path::new("/x"), listen(), None).unwrap_err();
        assert!(matches!(err, RegistryError::InvalidConfig { .. }), "{err}");
        assert!(err.to_string().contains("packages:"), "{err}");
    }
}

#[test]
fn an_image_registry_claims_repository_prefixes_and_exact_repositories() {
    let yaml = "
registries:
  images:
    type: hosted
    ecosystem: oci
    namespace: images
    packages:
      'acme/*': {}
      'library/nginx': {}
defaultRegistry: images
";
    let config = load_with_graph(yaml, Path::new("/x"), listen(), None).unwrap();
    for repository in ["acme/app", "acme/team/tool", "library/nginx"] {
        assert!(
            matches!(
                config.routing.registries.resolve_default(Ecosystem::Oci, repository),
                pnpr_registry::Resolved::Concrete { registry: "images", .. }
            ),
            "{repository} should resolve to the image registry",
        );
    }
    assert_eq!(
        config.routing.registries.resolve_default(Ecosystem::Oci, "other/app"),
        pnpr_registry::Resolved::Unclaimed,
    );
}

#[test]
fn image_registry_keys_are_normalized_and_validated() {
    let case_folded = "
registries:
  images:
    type: hosted
    ecosystem: oci
    packages:
      'ACME/*': {}
defaultRegistry: images
";
    let config = load_with_graph(case_folded, Path::new("/x"), listen(), None).unwrap();
    assert!(matches!(
        config.routing.registries.resolve_default(Ecosystem::Oci, "acme/app"),
        pnpr_registry::Resolved::Concrete { registry: "images", .. }
    ));

    let duplicate = "
registries:
  images:
    type: hosted
    ecosystem: oci
    packages:
      'ACME/*': {}
      'acme/*': {}
";
    let err = load_with_graph(duplicate, Path::new("/x"), listen(), None).unwrap_err();
    assert!(err.to_string().contains("duplicates normalized key"), "{err}");

    let bad_key = "
registries:
  images:
    type: hosted
    ecosystem: oci
    packages:
      'acme/app/*': {}
";
    let err = load_with_graph(bad_key, Path::new("/x"), listen(), None).unwrap_err();
    assert!(err.to_string().contains(r#"oci registry "images" `packages:` key"#), "{err}");
}

#[test]
fn ecosystem_groups_are_rejected_even_with_an_explicit_namespace() {
    for ecosystem in Ecosystem::all() {
        for namespace in ["", ", namespace: internal", ", namespace: ''"] {
            let yaml =
                format!("registries:\n  {ecosystem}:\n    internal: {{type: hosted{namespace}}}\n");
            let error = load_with_graph(&yaml, Path::new("/x"), listen(), None)
                .expect_err("registries must be declared directly under registries");
            assert!(error.to_string().contains("type"), "{error}");
        }
    }
}

#[test]
fn ecosystem_default_does_not_assign_the_registry_ecosystem() {
    let yaml = "registries:\n  local: {type: hosted}\ndefaultRegistry:\n  cargo: local\n";
    let error = load_with_graph(yaml, Path::new("/x"), listen(), None)
        .expect_err("a registry without ecosystem is npm, regardless of the default");
    assert!(error.to_string().contains("defaultRegistry"), "{error}");
    assert!(error.to_string().contains("local"), "{error}");
}

#[test]
fn ecosystem_default_requires_a_router_source_for_that_ecosystem() {
    for (sources, valid) in [("js", false), ("js, crates", true)] {
        let yaml = format!(
            "registries:\n  js: {{type: hosted, namespace: js}}\n  crates: {{type: hosted, ecosystem: cargo, namespace: crates}}\n  main: {{type: router, sources: [{sources}]}}\ndefaultRegistry:\n  cargo: main\n",
        );
        let result = load_with_graph(&yaml, Path::new("/x"), listen(), None);
        if valid {
            let config = result.unwrap();
            assert_eq!(
                config.routing.registries.resolve_default(Ecosystem::Cargo, "demo"),
                pnpr_registry::Resolved::Concrete {
                    registry: "crates",
                    kind: pnpr_registry::ConcreteKind::Hosted,
                },
            );
        } else {
            let error = result.expect_err("a Cargo default must have a Cargo source");
            assert!(error.to_string().contains("cargo"), "{error}");
            assert!(error.to_string().contains("main"), "{error}");
        }
    }
}

#[test]
fn tarballs_tar_marks_a_registry_as_a_tar_registry() {
    let yaml = "
registries:
  npmjs:
    type: upstream
    url: https://registry.npmjs.org/
    public: true
  zstd:
    type: router
    sources: [npmjs]
    tarballs: tar
";
    let config = load_with_graph(yaml, Path::new("/x"), listen(), None).unwrap();
    assert!(config.routing.tar_registries.contains("zstd"));
    assert!(!config.routing.tar_registries.contains("npmjs"));
}

#[test]
fn a_tgz_router_cannot_list_a_hosted_tar_registry() {
    let yaml = "
registries:
  local:
    type: hosted
    tarballs: tar
    packages:
      '@acme/*':
  main:
    type: router
    sources: [local]
";
    let error = load_with_graph(yaml, Path::new("/x"), listen(), None).unwrap_err();
    assert!(
        error.to_string().contains(r#"router "main" serves `.tgz` files but lists "local""#),
        "{error}",
    );

    let tar_router = format!("{yaml}    tarballs: tar\n");
    let config = load_with_graph(&tar_router, Path::new("/x"), listen(), None).unwrap();
    assert!(config.routing.tar_registries.contains("local"));
    assert!(config.routing.tar_registries.contains("main"));
}

#[test]
fn tarballs_is_refused_outside_npm() {
    let yaml = "
registries:
  crates:
    type: upstream
    ecosystem: cargo
    url: https://index.crates.io/
    public: true
    tarballs: tar
";
    let error = load_with_graph(yaml, Path::new("/x"), listen(), None).unwrap_err();
    assert!(error.to_string().contains("tarballs"), "{error}");
}

#[test]
fn cargo_claims_reject_separator_alias_duplicates() {
    let yaml = "
registries:
  crates:
    type: hosted
    ecosystem: cargo
    packages:
      demo-crate: {}
      Demo_Crate: {}
";
    let err = load_with_graph(yaml, Path::new("/x"), listen(), None).unwrap_err();
    assert!(err.to_string().contains("duplicates normalized key"), "{err}");
}

#[test]
fn files_registries_are_upstream_only_and_alone_read_checksums() {
    let hosted = "registries:\n  runtimes: { type: hosted, ecosystem: files }";
    let err = load_with_graph(hosted, Path::new("/x"), listen(), None).unwrap_err();
    assert!(err.to_string().contains("only an upstream serves"), "{err}");
    let npm = "registries:\n  npmjs: { type: upstream, url: 'https://registry.npmjs.org/', public: true, checksums: SHASUMS256.txt }";
    let err = load_with_graph(npm, Path::new("/x"), listen(), None).unwrap_err();
    assert!(err.to_string().contains("only a `files` registry reads"), "{err}");
    for manifest in ["v1/SUMS", "'SUMS#backup'", "'SUMS?x'", "SUMS%2F", ".SUMS"] {
        let yaml = format!(
            "registries:\n  runtimes: {{ type: upstream, ecosystem: files, url: 'https://nodejs.org/dist/', public: true, checksums: {manifest} }}",
        );
        let err = load_with_graph(&yaml, Path::new("/x"), listen(), None).unwrap_err();
        assert!(err.to_string().contains("must be a file name"), "{manifest}: {err}");
    }
    let valid = "registries:\n  runtimes: { type: upstream, ecosystem: files, url: 'https://nodejs.org/dist/', public: true, checksums: SHASUMS256.txt }";
    let config = load_with_graph(valid, Path::new("/x"), listen(), None).unwrap();
    assert_eq!(
        config.routing.upstreams["runtimes"].caching.checksums,
        Some(crate::FileChecksums::Manifest("SHASUMS256.txt".to_string())),
    );
}

#[test]
fn github_is_a_files_checksum_source_apart_from_a_manifest() {
    let upstream = |fields: &str| {
        format!(
            "registries:\n  releases: {{ type: upstream, url: 'https://api.github.com', public: true{fields} }}",
        )
    };
    let valid = upstream(", ecosystem: files, api: github");
    let config = load_with_graph(&valid, Path::new("/x"), listen(), None).unwrap();
    assert_eq!(
        config.routing.upstreams["releases"].caching.checksums,
        Some(crate::FileChecksums::GitHub),
    );
    let npm = upstream(", api: github");
    let err = load_with_graph(&npm, Path::new("/x"), listen(), None).unwrap_err();
    assert!(err.to_string().contains("only a `files` registry reads"), "{err}");
    let both = upstream(", ecosystem: files, api: github, checksums: SHASUMS256.txt");
    let err = load_with_graph(&both, Path::new("/x"), listen(), None).unwrap_err();
    assert!(err.to_string().contains("exclude each other"), "{err}");
}
