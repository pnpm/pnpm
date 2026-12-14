use super::{
    FetchShasumsFileError,
    MirrorClient,
    NodeResolver,
    NodeResolverError,
    assets::{
        bin_spec_for_platform,
        parse_node_file_name,
    },
    exact_release_version,
    normalize_node_runtime_version_specifier,
    parse_node_specifier,
    read_musl_assets,
    read_node_assets_from_mirror,
};
use pnpm_lockfile::{
    LockfileResolution,
    PlatformAssetResolution,
    VariationsResolution,
};
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    ResolutionPolicyOptions,
    ResolutionRefreshOptions,
    ResolveOptions,
    Resolver,
    UpdateBehavior,
    VariantPlatforms,
    WantedDependency,
};
use pretty_assertions::assert_eq;
use std::{
    path::Path,
    sync::Arc,
    time::Duration,
};

const NO_RETRY: RetryOpts =
    RetryOpts { retries: 0, factor: 1, min_timeout: Duration::ZERO, max_timeout: Duration::ZERO };

fn resolver() -> NodeResolver {
    let mut resolver = NodeResolver::new(Arc::new(ThrottledClient::new_for_installs()));
    resolver.retry_opts = NO_RETRY;
    resolver
}

fn mirror_client<'a>(
    http_client: &'a ThrottledClient,
    auth_headers: &'a AuthHeaders,
    cache_dir: Option<&'a Path>,
) -> MirrorClient<'a> {
    MirrorClient { http_client, auth_headers, cache_dir, retry_opts: NO_RETRY }
}

#[tokio::test]
async fn declines_non_node_alias() {
    let wanted = WantedDependency {
        alias: Some("foo".to_string()),
        bare_specifier: Some("runtime:22.0.0".to_string()),
        ..WantedDependency::default()
    };
    let outcome = resolver()
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap();
    assert!(outcome.is_none());
}

/// `node` alias without a `runtime:` prefix is declined, that shape
/// is owned by the npm resolver (`node` could be a package name too).
#[tokio::test]
async fn declines_node_without_runtime_prefix() {
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("^22".to_string()),
        ..WantedDependency::default()
    };
    let outcome = resolver()
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap();
    assert!(outcome.is_none());
}

#[tokio::test]
async fn offline_raises_no_offline_nodejs_resolution() {
    let mut resolver = resolver();
    resolver.offline = true;
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("runtime:22.0.0".to_string()),
        ..WantedDependency::default()
    };
    let err = resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap_err();
    let code: &dyn miette::Diagnostic =
        err.downcast_ref::<super::NodeResolverError>().expect("error is a NodeResolverError");
    assert_eq!(
        code.code()
            .map(|code| code.to_string())
            .as_deref(),
        Some("ERR_PNPM_NO_OFFLINE_NODEJS_RESOLUTION"),
    );
}

fn locked_node_opts(update: UpdateBehavior, update_checksums: bool) -> ResolveOptions {
    ResolveOptions {
        refresh: ResolutionRefreshOptions {
            current_pkg: Some(CurrentPkg {
                id: "node@runtime:26.10.0".into(),
                name: Some("node".to_string()),
                version: Some("26.10.0".to_string()),
                resolution: LockfileResolution::Variations(VariationsResolution {
                    variants: Vec::new(),
                }),
                published_at: None,
                manifest: None,
            }),
            update,
            update_checksums,
            ..ResolutionRefreshOptions::default()
        },
        ..ResolveOptions::default()
    }
}

#[tokio::test]
async fn keeps_the_locked_runtime_without_network() {
    let mut resolver = resolver();
    resolver.offline = true;
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("runtime:^26".to_string()),
        ..WantedDependency::default()
    };
    let result = resolver
        .resolve(&wanted, &locked_node_opts(UpdateBehavior::Off, false))
        .await
        .unwrap()
        .expect("node resolver claims the runtime dependency");
    assert_eq!(result.id.as_str(), "node@runtime:26.10.0");
    assert_eq!(result.normalized_bare_specifier, None);
}

#[tokio::test]
async fn a_locked_runtime_from_another_release_channel_is_resolved_again() {
    let mut resolver = resolver();
    resolver.offline = true;
    let mut opts = locked_node_opts(UpdateBehavior::Off, false);
    let current = opts.refresh.current_pkg.as_mut().expect("locked runtime");
    current.id = "node@runtime:26.0.0-nightly20260101abcdef".into();
    current.version = Some("26.0.0-nightly20260101abcdef".to_string());
    let wanted = |bare_specifier: &str| WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some(bare_specifier.to_string()),
        ..WantedDependency::default()
    };

    let kept = resolver
        .resolve(&wanted("runtime:nightly/^26"), &opts)
        .await
        .unwrap()
        .expect("node resolver claims the runtime dependency");
    assert_eq!(kept.id.as_str(), "node@runtime:26.0.0-nightly20260101abcdef");

    for other_channel in ["runtime:rc/^26", "runtime:^26"] {
        let err = resolver
            .resolve(&wanted(other_channel), &opts)
            .await
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<super::NodeResolverError>(),
            Some(super::NodeResolverError::Offline),
        ));
    }
}

#[tokio::test]
async fn a_kept_runtime_still_rejects_an_unknown_release_channel() {
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("runtime:unknown/^26".to_string()),
        ..WantedDependency::default()
    };
    let err = resolver()
        .resolve(&wanted, &locked_node_opts(UpdateBehavior::Off, false))
        .await
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref::<super::NodeResolverError>(),
        Some(super::NodeResolverError::InvalidReleaseChannel(_)),
    ));
}

#[tokio::test]
async fn update_and_checksum_refresh_re_resolve_the_locked_runtime() {
    let mut resolver = resolver();
    resolver.offline = true;
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("runtime:^26".to_string()),
        ..WantedDependency::default()
    };
    for opts in [
        locked_node_opts(UpdateBehavior::Compatible, false),
        locked_node_opts(UpdateBehavior::Off, true),
    ] {
        let err = resolver.resolve(&wanted, &opts).await.unwrap_err();
        assert!(matches!(
            err.downcast_ref::<super::NodeResolverError>(),
            Some(super::NodeResolverError::Offline),
        ));
    }
}

#[test]
fn parses_node_file_names() {
    let version = "22.0.0";
    let linux =
        parse_node_file_name("node-v22.0.0-linux-x64.tar.gz", version).expect("linux glibc");
    assert_eq!(linux.platform, "linux");
    assert_eq!(linux.arch, "x64");
    assert!(!linux.is_musl);

    let musl =
        parse_node_file_name("node-v22.0.0-linux-x64-musl.tar.gz", version).expect("linux musl");
    assert_eq!(musl.platform, "linux");
    assert_eq!(musl.arch, "x64");
    assert!(musl.is_musl);

    let windows = parse_node_file_name("node-v22.0.0-win-x64.zip", version).expect("windows");
    assert_eq!(windows.platform, "win");
    assert_eq!(windows.arch, "x64");
    assert!(!windows.is_musl);

    let windows_arm64 =
        parse_node_file_name("node-v22.0.0-win-arm64.zip", version).expect("windows arm64");
    assert_eq!(windows_arm64.platform, "win");
    assert_eq!(windows_arm64.arch, "arm64");
    assert!(!windows_arm64.is_musl);

    assert!(parse_node_file_name("node-v22.0.0.pkg", version).is_none());
    assert!(parse_node_file_name("node-v22.0.0-headers.tar.gz", version).is_none());
}

#[test]
fn bin_spec_is_a_named_map() {
    use pnpm_lockfile::BinarySpec;
    use std::collections::BTreeMap;

    assert_eq!(
        bin_spec_for_platform("linux"),
        BinarySpec::Map(BTreeMap::from([("node".to_string(), "bin/node".to_string())])),
    );
    assert_eq!(
        bin_spec_for_platform("win32"),
        BinarySpec::Map(BTreeMap::from([("node".to_string(), "node.exe".to_string())])),
    );
}

#[test]
fn normalized_runtime_spec_preserves_version_prefix() {
    let cases = [
        ("22", None, "22.11.0"),
        ("^22", None, "^22.11.0"),
        ("22", Some("runtime:~22.0.0"), "~22.11.0"),
        ("^22", Some("runtime:22.0.0"), "22.11.0"),
        ("rc/^22", None, "^22.11.0"),
        ("22", Some("runtime:^22.0.0-rc.0"), "^22.11.0"),
        ("22", Some("tool:~22.0.0"), "~22.11.0"),
    ];
    for (version_spec, prev_specifier, expected) in cases {
        assert_eq!(
            normalize_node_runtime_version_specifier(version_spec, "22.11.0", prev_specifier),
            expected,
            "version_spec={version_spec:?}, prev_specifier={prev_specifier:?}",
        );
    }

    assert_eq!(normalize_node_runtime_version_specifier("^22", "22.0.0-rc.0", None), "22.0.0-rc.0");
}

/// `add node@runtime:<spec>` saves the picked version, not the requested
/// range, `runtime:26` must reach the manifest as `runtime:26.5.0`.
#[tokio::test]
async fn resolve_save_specifier_pins_the_picked_version() {
    let mut server = mockito::Server::new_async().await;
    let index = server
        .mock("GET", "/download/release/index.json")
        .with_status(200)
        .with_body(
            r#"[
                {"version": "v26.5.0", "lts": false},
                {"version": "v26.4.0", "lts": false},
                {"version": "v24.13.0", "lts": "Krypton"}
            ]"#,
        )
        .expect_at_least(1)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "release".to_string(),
        format!("{}/download/release/", server.url()),
    );

    let cases = [
        ("26", None, "runtime:26.5.0"),
        ("^26", None, "runtime:^26.5.0"),
        ("26", Some("runtime:~26.4.0"), "runtime:~26.5.0"),
        ("", None, "runtime:26.5.0"),
        ("lts", None, "runtime:24.13.0"),
        ("26", Some("tool:^26.4.0"), "runtime:^26.5.0"),
    ];
    for (version_spec, prev_specifier, expected) in cases {
        assert_eq!(
            resolver
                .resolve_save_specifier(
                    version_spec,
                    prev_specifier,
                    &ResolutionPolicyOptions::default()
                )
                .await
                .unwrap(),
            expected,
            "version_spec={version_spec:?}, prev_specifier={prev_specifier:?}",
        );
    }
    index.assert_async().await;
}

#[tokio::test]
async fn resolve_save_specifier_errors_when_no_version_satisfies() {
    let mut server = mockito::Server::new_async().await;
    let _index = server
        .mock("GET", "/download/release/index.json")
        .with_status(200)
        .with_body(r#"[{"version": "v26.5.0", "lts": false}]"#)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "release".to_string(),
        format!("{}/download/release/", server.url()),
    );

    let err = resolver
        .resolve_save_specifier("99", None, &ResolutionPolicyOptions::default())
        .await
        .unwrap_err();
    let code: &dyn miette::Diagnostic = &err;
    assert_eq!(
        code.code()
            .map(|code| code.to_string())
            .as_deref(),
        Some("ERR_PNPM_NODEJS_VERSION_NOT_FOUND"),
    );
}

#[tokio::test]
async fn release_asset_reader_requires_signature_when_requested() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS_WITH_ONE_NODE_ASSET)
        .create_async()
        .await;
    let _signature = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt.sig")
        .with_status(404)
        .create_async()
        .await;
    let err = read_node_assets_from_mirror(
        &mirror_client(&ThrottledClient::new_for_installs(), &AuthHeaders::default(), None),
        &format!("{}/download/release/", server.url()),
        "22.11.0",
        false,
        true,
    )
    .await
    .expect_err("stable release assets must require a SHASUMS signature");

    assert!(matches!(err, NodeResolverError::FetchVerifiedNodeShasums(_)));
}

#[tokio::test]
async fn prerelease_asset_reader_does_not_require_signature() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/rc/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS_WITH_ONE_NODE_ASSET)
        .create_async()
        .await;
    let assets = read_node_assets_from_mirror(
        &mirror_client(&ThrottledClient::new_for_installs(), &AuthHeaders::default(), None),
        &format!("{}/download/rc/", server.url()),
        "22.11.0",
        false,
        false,
    )
    .await
    .expect("unsigned channels use the raw SHASUMS file");

    assert_eq!(assets.len(), 1);
}

#[tokio::test]
async fn a_failed_shasums_download_is_retried_under_the_resolver_policy() {
    let mut server = mockito::Server::new_async().await;
    let failure = server
        .mock("GET", "/download/rc/v22.11.0/SHASUMS256.txt")
        .with_status(503)
        .expect(1)
        .create_async()
        .await;
    let shasums = server
        .mock("GET", "/download/rc/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS_WITH_ONE_NODE_ASSET)
        .expect(1)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.retry_opts = RetryOpts { retries: 1, ..NO_RETRY };

    let assets = resolver
        .read_node_assets(&format!("{}/download/rc/", server.url()), "22.11.0", "rc")
        .await
        .expect("the retry fetches the SHASUMS file");

    assert_eq!(assets.len(), 1);
    failure.assert_async().await;
    shasums.assert_async().await;
}

#[test]
fn exact_release_versions_are_their_own_resolution() {
    let exact = |specifier: &str| {
        exact_release_version(&parse_node_specifier(specifier).expect("valid specifier"))
    };
    assert_eq!(exact("22.11.0").as_deref(), Some("22.11.0"));
    assert_eq!(exact("v22.11.0").as_deref(), Some("22.11.0"));
    assert_eq!(exact("release/22.11.0").as_deref(), Some("22.11.0"));
    assert_eq!(exact("release/v22.11.0").as_deref(), Some("22.11.0"));
    assert_eq!(exact("^22.11.0"), None);
    assert_eq!(exact("22.11"), None);
    assert_eq!(exact("22.11.0-rc.1"), None);
    assert_eq!(exact("rc/22.11.0"), None);
    assert_eq!(exact("latest"), None);
    assert_eq!(exact("lts"), None);
}

/// An exact stable version is saved verbatim without consulting the
/// release index: the mirror here is unroutable, so any network access
/// would fail the call.
#[tokio::test]
async fn resolve_save_specifier_saves_an_exact_version_without_network() {
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "release".to_string(),
        "http://127.0.0.1:9/download/release/".to_string(),
    );

    assert_eq!(
        resolver
            .resolve_save_specifier("22.11.0", None, &ResolutionPolicyOptions::default())
            .await
            .unwrap(),
        "runtime:22.11.0",
    );
}

#[tokio::test]
async fn release_age_uses_the_whole_utc_release_day_for_an_exact_pin() {
    let mut server = mockito::Server::new_async().await;
    let _index = server
        .mock("GET", "/index.json")
        .with_body(
            r#"[
        {"version":"v20.0.0","date":"2025-03-01"},
        {"version":"v20.0.0-rc.1","date":"2025-02-01"}
    ]"#,
        )
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "release".to_string(),
        format!("{}/", server.url()),
    );
    for selector in ["runtime:20.0.0", "runtime:20.0.0+build.1"] {
        let wanted = WantedDependency {
            alias: Some("node".to_string()),
            bare_specifier: Some(selector.to_string()),
            ..WantedDependency::default()
        };
        let mut opts = ResolveOptions::default();
        opts.specifier.calc_specifier = true;
        for (cutoff, immature) in [("2025-03-01T12:00:00Z", true), ("2025-03-02T00:00:00Z", false)]
        {
            opts.policy.published_by = Some(cutoff.parse().unwrap());
            let result = resolver
                .resolve(&wanted, &opts)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(result.id.as_str(), "node@runtime:20.0.0");
            assert_eq!(result.policy_violation.is_some(), immature);
        }
    }
}

#[tokio::test]
async fn fallback_cutoff_picks_the_lowest_eligible_runtime_and_checks_undated_rows_separately() {
    let mut server = mockito::Server::new_async().await;
    let _index = server
        .mock("GET", "/index.json")
        .with_body(
            r#"[
        {"version":"v21.0.0"}, {"version":"v20.2.0","date":"2025-03-10"},
        {"version":"v20.1.0","date":"2025-03-01","lts":"Iron"}, {"version":"v20.0.0","date":"2025-02-01","lts":"Iron"},
        {"version":"v19.0.0","date":"2025-02-01"}
    ]"#,
        )
        .create_async()
        .await;
    let mirror = format!("{}/", server.url());
    let policy = ResolutionPolicyOptions {
        published_by: Some("2025-01-01T00:00:00Z".parse().unwrap()),
        fallback_published_by: Some("2025-03-05T00:00:00Z".parse().unwrap()),
        ..ResolutionPolicyOptions::default()
    };
    let mut resolver = resolver();
    for selector in ["^20", "lts", "iron"] {
        let pick = resolver
            .select_release(&mirror, selector, &policy)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pick.version, "20.0.0", "selector: {selector}");
        assert!(!pick.immature);
    }
    let pick = resolver
        .select_release(&mirror, "^21", &policy)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pick.version, "21.0.0");
    assert!(!pick.immature);
    resolver.ignore_missing_time = false;
    assert!(matches!(
        resolver.select_release(&mirror, "^21", &policy).await,
        Err(NodeResolverError::MissingReleaseDate { .. })
    ));
}

/// An exact-version resolve skips the release index, so a nonexistent
/// version first fails its asset fetch; the resolver must then consult
/// the index and raise the canonical not-found error rather than the
/// raw fetch failure.
#[tokio::test]
async fn exact_resolve_of_a_nonexistent_version_raises_version_not_found() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/release/v22.99.0/SHASUMS256.txt")
        .with_status(404)
        .create_async()
        .await;
    let index = server
        .mock("GET", "/download/release/index.json")
        .with_status(200)
        .with_body(r#"[{"version": "v22.11.0", "lts": false}]"#)
        .expect(1)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "release".to_string(),
        format!("{}/download/release/", server.url()),
    );
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("runtime:22.99.0".to_string()),
        ..WantedDependency::default()
    };

    let err = resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap_err();
    let code: &dyn miette::Diagnostic =
        err.downcast_ref::<NodeResolverError>().expect("error is a NodeResolverError");
    assert_eq!(
        code.code()
            .map(|code| code.to_string())
            .as_deref(),
        Some("ERR_PNPM_NODEJS_VERSION_NOT_FOUND"),
    );
    index.assert_async().await;
}

/// When the index confirms the exact version exists, the asset-fetch
/// failure is the real error and must surface unchanged.
#[tokio::test]
async fn exact_resolve_keeps_the_asset_error_when_the_version_exists() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/release/v22.11.0/SHASUMS256.txt")
        .with_status(500)
        .create_async()
        .await;
    let _index = server
        .mock("GET", "/download/release/index.json")
        .with_status(200)
        .with_body(r#"[{"version": "v22.11.0", "lts": false}]"#)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "release".to_string(),
        format!("{}/download/release/", server.url()),
    );
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("runtime:22.11.0".to_string()),
        ..WantedDependency::default()
    };

    let err = resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap_err();
    let err = err.downcast_ref::<NodeResolverError>().expect("error is a NodeResolverError");
    assert!(matches!(err, NodeResolverError::FetchVerifiedNodeShasums(_)));
}

/// A SHASUMS body cached by an earlier resolve serves the next one
/// without any network access: the mock expects exactly one hit.
#[tokio::test]
async fn asset_reader_serves_repeat_reads_from_the_cache() {
    let mut server = mockito::Server::new_async().await;
    let shasums = server
        .mock("GET", "/download/rc/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS_WITH_ONE_NODE_ASSET)
        .expect(1)
        .create_async()
        .await;
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");
    let client = ThrottledClient::new_for_installs();
    let mirror = format!("{}/download/rc/", server.url());

    let fetched = read_node_assets_from_mirror(
        &mirror_client(&client, &AuthHeaders::default(), Some(cache_dir.path())),
        &mirror,
        "22.11.0",
        false,
        false,
    )
    .await
    .expect("fetch the asset list");
    let cached = read_node_assets_from_mirror(
        &mirror_client(&client, &AuthHeaders::default(), Some(cache_dir.path())),
        &mirror,
        "22.11.0",
        false,
        false,
    )
    .await
    .expect("serve the asset list from the cache");

    assert_eq!(fetched.len(), 1);
    assert_eq!(cached.len(), 1);
    shasums.assert_async().await;
}

#[tokio::test]
async fn musl_reader_reports_no_assets_for_a_release_without_musl_builds() {
    let assets = read_musl_assets_from_mock(404, None).await
        .expect("a release without musl builds resolves to no musl assets");

    assert!(assets.is_empty());
}

#[tokio::test]
async fn musl_reader_propagates_a_blocked_mirror() {
    let err = read_musl_assets_from_mock(403, None).await
        .expect_err("a blocked mirror fails the resolve");

    assert!(matches!(
        err,
        NodeResolverError::FetchShasumsFile(FetchShasumsFileError::StatusNotOk { status: 403, .. })
    ));
}

#[tokio::test]
async fn musl_reader_propagates_a_mirror_server_error() {
    let err = read_musl_assets_from_mock(500, None).await
        .expect_err("an erroring mirror fails the resolve");

    assert!(matches!(
        err,
        NodeResolverError::FetchShasumsFile(FetchShasumsFileError::StatusNotOk { status: 500, .. })
    ));
}

#[tokio::test]
async fn musl_reader_propagates_an_unreachable_mirror() {
    // No test binds a privileged port, so the connect is refused. A port
    // freed by dropping an ephemeral listener can be taken by a mock
    // registry in a parallel test. `0.0.0.0` fails at once on Windows too.
    let err = read_musl_assets(
        &mirror_client(&ThrottledClient::new_for_installs(), &AuthHeaders::default(), None),
        "http://0.0.0.0:1/download/release/",
        "22.11.0",
    )
    .await
    .expect_err("an unreachable mirror fails the resolve");

    assert!(matches!(
        err,
        NodeResolverError::FetchShasumsFile(FetchShasumsFileError::Network { .. })
    ));
}

#[tokio::test]
async fn musl_reader_keeps_only_the_musl_assets() {
    let assets = read_musl_assets_from_mock(200, Some(SHASUMS_WITH_GLIBC_AND_MUSL_ASSETS))
        .await
        .expect("read the musl asset list");

    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].targets[0].libc.as_deref(), Some("musl"));
}

async fn read_musl_assets_from_mock(
    status: usize,
    body: Option<&str>,
) -> Result<Vec<PlatformAssetResolution>, NodeResolverError> {
    let mut server = mockito::Server::new_async().await;
    let mut mock =
        server.mock("GET", "/download/release/v22.11.0/SHASUMS256.txt").with_status(status);
    if let Some(body) = body {
        mock = mock.with_body(body);
    }
    let _mock = mock.create_async().await;

    read_musl_assets(
        &mirror_client(&ThrottledClient::new_for_installs(), &AuthHeaders::default(), None),
        &format!("{}/download/release/", server.url()),
        "22.11.0",
    )
    .await
}

const SHASUMS_WITH_GLIBC_AND_MUSL_ASSETS: &str = "\
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  node-v22.11.0-linux-x64.tar.gz
696cb00a4b9d0e4dd2eb95e5fe32e8ff1ac2c3dfe54c7a2a5f03f7f9e6f0b1c2  node-v22.11.0-linux-x64-musl.tar.gz
";

const SHASUMS_WITH_ONE_NODE_ASSET: &str = "\
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  node-v22.11.0-linux-x64.tar.gz
";

const SHASUMS_WITH_WIN_ASSETS_NODE_22: &str = "\
b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2  node-v22.11.0-win-x64.zip
a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1  node-v22.11.0-win-arm64.zip
";

const SHASUMS_WITH_WIN_X64_NODE_18: &str = "\
c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3  node-v18.20.0-win-x64.zip
";

#[tokio::test]
async fn resolves_native_win_arm64_variant_for_node_20_plus() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/rc/v22.11.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS_WITH_WIN_ASSETS_NODE_22)
        .create_async()
        .await;
    let client = ThrottledClient::new_for_installs();
    let mirror = format!("{}/download/rc/", server.url());

    let assets = read_node_assets_from_mirror(
        &mirror_client(&client, &AuthHeaders::default(), None),
        &mirror,
        "22.11.0",
        false,
        false,
    )
    .await
    .expect("fetch the asset list");

    let win_arm64 = assets
        .iter()
        .find(|asset| {
            asset.targets
                .iter()
                .any(|target| target.os == "win32" && target.cpu == "arm64")
        })
        .expect("win32-arm64 variant exists");

    assert_eq!(win_arm64.targets.len(), 1);
    assert_eq!(win_arm64.targets[0].os, "win32");
    assert_eq!(win_arm64.targets[0].cpu, "arm64");
}

#[tokio::test]
async fn includes_win32_arm64_target_on_win_x64_variant_for_node_under_20() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/rc/v18.20.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS_WITH_WIN_X64_NODE_18)
        .create_async()
        .await;
    let client = ThrottledClient::new_for_installs();
    let mirror = format!("{}/download/rc/", server.url());

    let assets = read_node_assets_from_mirror(
        &mirror_client(&client, &AuthHeaders::default(), None),
        &mirror,
        "18.20.0",
        false,
        false,
    )
    .await
    .expect("fetch the asset list");

    assert_eq!(assets.len(), 1);
    let targets = &assets[0].targets;
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].os, "win32");
    assert_eq!(targets[0].cpu, "x64");
    assert_eq!(targets[1].os, "win32");
    assert_eq!(targets[1].cpu, "arm64");
}

const SHASUMS_FOR_THREE_PLATFORMS: &str = "\
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  node-v22.11.0-rc.1-linux-x64.tar.gz
a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1  node-v22.11.0-rc.1-darwin-arm64.tar.gz
b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2  node-v22.11.0-rc.1-win-x64.zip
";

fn variant_platforms(resolution: &LockfileResolution) -> Vec<(String, String)> {
    let LockfileResolution::Variations(variations) = resolution else {
        panic!("a runtime resolves to variants, got {resolution:?}");
    };
    variations.variants
        .iter()
        .flat_map(|variant| &variant.targets)
        .map(|target| (target.os.clone(), target.cpu.clone()))
        .collect()
}

#[tokio::test]
async fn a_locked_runtime_is_resolved_again_for_the_resolve_platforms() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/rc/v22.11.0-rc.1/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS_FOR_THREE_PLATFORMS)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "rc".to_string(),
        format!("{}/download/rc/", server.url()),
    );
    let platform = |os: &str, cpu: &str, libc: Option<&str>| pnpm_lockfile::PlatformSelector {
        os: os.to_string(),
        cpu: cpu.to_string(),
        libc: libc.map(ToString::to_string),
    };
    resolver.platforms = pnpm_resolving_resolver_base::VariantPlatforms {
        resolve: Some(vec![
            platform("linux", "x64", Some("glibc")),
            platform("win32", "x64", None),
        ]),
        refresh: false,
        offline: false,
    };
    let mut opts = locked_node_opts(UpdateBehavior::Off, false);
    let current = opts.refresh.current_pkg.as_mut().expect("locked runtime");
    current.id = "node@runtime:22.11.0-rc.1".into();
    current.version = Some("22.11.0-rc.1".to_string());
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("runtime:rc/^22".to_string()),
        ..WantedDependency::default()
    };

    let kept = resolver
        .resolve(&wanted, &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(variant_platforms(&kept.resolution), Vec::<(String, String)>::new());

    resolver.platforms.refresh = true;
    let refreshed = resolver
        .resolve(&wanted, &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(refreshed.id.as_str(), "node@runtime:22.11.0-rc.1");
    assert_eq!(
        variant_platforms(&refreshed.resolution),
        [("linux".to_string(), "x64".to_string()), ("win32".to_string(), "x64".to_string())],
    );
}

fn selector(os: &str, cpu: &str, libc: Option<&str>) -> pnpm_lockfile::PlatformSelector {
    pnpm_lockfile::PlatformSelector {
        os: os.to_string(),
        cpu: cpu.to_string(),
        libc: libc.map(ToString::to_string),
    }
}

fn refreshing(resolve: Vec<pnpm_lockfile::PlatformSelector>, offline: bool) -> VariantPlatforms {
    VariantPlatforms { resolve: Some(resolve), refresh: true, offline }
}

fn locked_at(version: &str) -> ResolveOptions {
    let mut opts = locked_node_opts(UpdateBehavior::Off, false);
    let current = opts.refresh.current_pkg.as_mut().expect("locked runtime");
    current.id = format!("node@runtime:{version}").into();
    current.version = Some(version.to_string());
    opts
}

fn wanted_node(spec: &str) -> WantedDependency {
    WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some(spec.to_string()),
        ..WantedDependency::default()
    }
}

#[tokio::test]
async fn an_offline_refresh_fails_without_a_request() {
    let mut resolver = resolver();
    resolver.platforms = refreshing(vec![selector("linux", "x64", Some("glibc"))], true);
    let err = resolver
        .resolve(&wanted_node("runtime:rc/^22"), &locked_at("22.11.0-rc.1"))
        .await
        .unwrap_err();
    assert!(err.is::<pnpm_resolving_resolver_base::OfflineRuntimeRefreshError>(), "{err}");
}

#[tokio::test]
async fn a_stable_lock_kept_for_another_channel_is_read_from_the_release_mirror() {
    let mut server = mockito::Server::new_async().await;
    let rc = server
        .mock("GET", mockito::Matcher::Regex("^/download/rc/".to_string()))
        .expect(0)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "rc".to_string(),
        format!("{}/download/rc/", server.url()),
    );
    resolver.mirrors.node_download_mirrors.insert(
        "release".to_string(),
        format!("{}/download/release/", server.url()),
    );
    resolver.platforms = refreshing(vec![selector("linux", "x64", Some("glibc"))], false);
    let _ = resolver.resolve(&wanted_node("runtime:rc/^22"), &locked_at("22.11.0")).await;
    rc.assert_async().await;
}

const SHASUMS_FOR_ARM_AND_IA32: &str = "\
d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4  node-v22.11.0-rc.1-linux-ppc64le.tar.gz
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  node-v22.11.0-rc.1-linux-x64.tar.gz
a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1  node-v22.11.0-rc.1-linux-armv7l.tar.gz
b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2  node-v22.11.0-rc.1-win-x86.zip
";

#[tokio::test]
async fn arm_ia32_and_ppc64le_keep_the_archives_nodejs_names() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/rc/v22.11.0-rc.1/SHASUMS256.txt")
        .with_body(SHASUMS_FOR_ARM_AND_IA32)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "rc".to_string(),
        format!("{}/download/rc/", server.url()),
    );
    resolver.platforms = refreshing(
        vec![
            selector("linux", "arm", Some("glibc")),
            selector("win32", "ia32", None),
            selector("linux", "ppc64", Some("glibc")),
        ],
        false,
    );
    let result = resolver
        .resolve(&wanted_node("runtime:rc/^22"), &locked_at("22.11.0-rc.1"))
        .await
        .unwrap()
        .unwrap();
    let mut platforms = variant_platforms(&result.resolution);
    platforms.sort();
    assert_eq!(
        platforms,
        [
            ("linux".to_string(), "armv7l".to_string()),
            ("linux".to_string(), "ppc64le".to_string()),
            ("win32".to_string(), "x86".to_string()),
        ],
    );
}

const SHASUMS_WITH_WIN_X64_NODE_18_RC: &str = "\
c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3  node-v18.20.0-rc.1-win-x64.zip
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  node-v18.20.0-rc.1-linux-x64.tar.gz
";

#[tokio::test]
async fn win32_arm64_keeps_the_x64_archive_of_node_below_20() {
    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/download/rc/v18.20.0-rc.1/SHASUMS256.txt")
        .with_body(SHASUMS_WITH_WIN_X64_NODE_18_RC)
        .create_async()
        .await;
    let mut resolver = resolver();
    resolver.mirrors.node_download_mirrors.insert(
        "rc".to_string(),
        format!("{}/download/rc/", server.url()),
    );
    resolver.platforms = refreshing(vec![selector("win32", "arm64", None)], false);
    let result = resolver
        .resolve(&wanted_node("runtime:rc/^18"), &locked_at("18.20.0-rc.1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(variant_platforms(&result.resolution), [("win32".to_string(), "arm64".to_string())]);
}
