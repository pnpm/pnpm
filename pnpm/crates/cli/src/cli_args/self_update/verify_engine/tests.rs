use super::{
    super::SelfUpdateError,
    EngineComponent,
    EngineToVerify,
    PlatformBinaries,
    collect_engine_components,
    plain_version,
    signatures::{
        FailureCategory,
        SignatureFailure,
        build_client,
        find_signature_failure,
    },
};
use crate::cli_args::self_update::{
    install_pnpm::{
        exe_platform_pkg_dir_name,
        native_target_name,
        run_install,
    },
    verify_engine::signatures::{
        NpmSigningKey,
        PackageSignature,
        signature_validates_against,
        verify_one,
    },
};
use base64::Engine as _;
use p256::ecdsa::SigningKey;
use pnpm_config::Config;
use pnpm_graph_hasher::{
    host_arch,
    host_libc,
    host_platform,
};
use pnpm_lockfile::{
    EnvLockfile,
    SnapshotDepRef,
};
use pnpm_network::RetryOpts;
use pnpm_reporter::SilentReporter;
use pnpm_store_dir::StoreDir;
use pnpm_testing_utils::fixtures::{
    sha512_integrity,
    tarball_with_manifest,
};
use std::time::Duration;

fn signing_key() -> SigningKey {
    SigningKey::from_slice(&[0x42; 32]).expect("valid P-256 scalar")
}

fn public_key_b64(key: &SigningKey) -> String {
    use p256::pkcs8::EncodePublicKey;
    let der = key
        .verifying_key()
        .to_public_key_der()
        .expect("encode SPKI");
    base64::engine::general_purpose::STANDARD.encode(der.as_bytes())
}

fn sign_b64(key: &SigningKey, message: &str) -> String {
    use p256::ecdsa::{
        Signature,
        signature::Signer,
    };
    let signature: Signature = key.sign(message.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(signature.to_der().as_bytes())
}

fn component() -> EngineComponent {
    EngineComponent {
        name: "pnpm".to_string(),
        registry: "https://registry.example.com/".to_string(),
        version: "12.0.0".to_string(),
        integrity: "sha512-deadbeef".to_string(),
    }
}

fn signed_message(component: &EngineComponent) -> String {
    format!("{}@{}:{}", component.name, component.version, component.integrity)
}

#[test]
fn verify_one_accepts_only_a_genuine_signature() {
    let key = signing_key();
    let pub_b64 = public_key_b64(&key);
    let message = "pnpm@12.0.0:sha512-deadbeef";
    let sig = sign_b64(&key, message);

    assert!(verify_one(&pub_b64, message, &sig), "a genuine signature validates");
    // A signature over different bytes must not validate the message.
    assert!(!verify_one(&pub_b64, "pnpm@12.0.1:sha512-deadbeef", &sig));
    // Malformed key / signature material is a non-match, not a panic.
    assert!(!verify_one("not-base64!!", message, &sig));
    assert!(!verify_one(&pub_b64, message, "not-base64!!"));
}

#[test]
fn signature_validates_accepts_a_trusted_unexpired_key() {
    let key = signing_key();
    let pub_b64 = public_key_b64(&key);
    let component = component();
    let keys = [NpmSigningKey { keyid: "SHA256:test", key: &pub_b64, expires: None }];
    let signatures = [PackageSignature {
        keyid: "SHA256:test".to_string(),
        sig: sign_b64(&key, &signed_message(&component)),
    }];
    assert!(signature_validates_against(&component, &signatures, None, &keys));
}

#[test]
fn signature_validates_rejects_an_expired_key() {
    let key = signing_key();
    let pub_b64 = public_key_b64(&key);
    let component = component();
    let keys = [NpmSigningKey {
        keyid: "SHA256:test",
        key: &pub_b64,
        expires: Some("2000-01-01T00:00:00.000Z"),
    }];
    let signatures = [PackageSignature {
        keyid: "SHA256:test".to_string(),
        sig: sign_b64(&key, &signed_message(&component)),
    }];
    // Published after the key expired, so even a valid signature is rejected.
    assert!(!signature_validates_against(
        &component,
        &signatures,
        Some("2020-01-01T00:00:00.000Z"),
        &keys,
    ));
}

#[test]
fn signature_validates_rejects_unknown_keyid_and_empty_signatures() {
    let key = signing_key();
    let pub_b64 = public_key_b64(&key);
    let component = component();
    let keys = [NpmSigningKey { keyid: "SHA256:test", key: &pub_b64, expires: None }];

    let unknown = [PackageSignature {
        keyid: "SHA256:unknown".to_string(),
        sig: sign_b64(&key, &signed_message(&component)),
    }];
    assert!(!signature_validates_against(&component, &unknown, None, &keys));
    assert!(!signature_validates_against(&component, &[], None, &keys));
}

#[test]
fn plain_version_reads_only_plain_references() {
    let plain: SnapshotDepRef = "1.2.3".parse().expect("parse plain ref");
    assert_eq!(plain_version(&plain), Some("1.2.3".to_string()));

    let alias: SnapshotDepRef = "foo@1.2.3".parse().expect("parse alias ref");
    assert_eq!(plain_version(&alias), None);

    let link = SnapshotDepRef::Link("packages/x".to_string());
    assert_eq!(plain_version(&link), None);
}

/// An env lockfile pinning both pnpm builds at 11.0.0, whose `@pnpm/exe`
/// snapshot lists `platform_optional_deps` as its platform binaries.
fn env_lockfile(platform_optional_deps: &[(&str, &str)]) -> EnvLockfile {
    env_lockfile_owned_by("@pnpm/exe", platform_optional_deps)
}

/// Like [`env_lockfile`], with the platform binaries listed by `owner`.
fn env_lockfile_owned_by(owner: &str, platform_optional_deps: &[(&str, &str)]) -> EnvLockfile {
    let packages =
        |name: &str| serde_json::json!({ "resolution": { "integrity": format!("sha512-{name}") } });
    let mut package_entries = serde_json::Map::new();
    for name in ["pnpm", "@pnpm/exe"] {
        package_entries.insert(format!("{name}@11.0.0"), packages(name));
    }
    let mut optional_dependencies = serde_json::Map::new();
    for (name, version) in platform_optional_deps {
        package_entries.insert(format!("{name}@{version}"), packages(name));
        optional_dependencies.insert(
            (*name).to_string(),
            serde_json::Value::String((*version).to_string()),
        );
    }
    let mut snapshots = serde_json::Map::new();
    for name in ["pnpm", "@pnpm/exe"] {
        snapshots.insert(format!("{name}@11.0.0"), serde_json::json!({}));
    }
    snapshots.insert(
        format!("{owner}@11.0.0"),
        serde_json::json!({ "optionalDependencies": optional_dependencies }),
    );
    serde_json::from_value(serde_json::json!({
        "lockfileVersion": "9.0",
        "importers": {
            ".": {
                "packageManagerDependencies": {
                    "pnpm": { "specifier": "11.0.0", "version": "11.0.0" },
                    "@pnpm/exe": { "specifier": "11.0.0", "version": "11.0.0" },
                },
            },
        },
        "packages": package_entries,
        "snapshots": snapshots,
    }))
    .expect("build the env lockfile")
}

fn host_platform_pkg_name() -> String {
    format!("@pnpm/{}", exe_platform_pkg_dir_name(host_platform(), host_arch(), host_libc()))
}

fn engine_to_verify(package: &str, platform_binaries: PlatformBinaries) -> EngineToVerify<'_> {
    EngineToVerify { label: "pnpm@11.0.0", package, version: "11.0.0", platform_binaries }
}

#[test]
fn approval_covers_only_the_selected_wrapper_and_its_matching_binaries() {
    let env = env_lockfile(&[
        ("@pnpm/linux-x64", "11.0.0"),
        ("@pnpm/win-arm64", "11.0.1"),
        ("@pnpm/exe.other", "11.0.0"),
        ("other", "11.0.0"),
    ]);
    let engine = engine_to_verify("@pnpm/exe", PlatformBinaries::PnpmExe);
    let config = Config {
        minimum_release_age_exclude: Some(vec!["existing".to_string()]),
        ..Config::default()
    };
    let approved = engine.config_for_age_exempt_release(&env, &config).unwrap();
    assert_eq!(config.minimum_release_age_exclude.unwrap(), ["existing"]);
    assert!(approved.resolved_minimum_release_age_strict());
    assert_eq!(
        approved.minimum_release_age_exclude.unwrap(),
        ["existing", "@pnpm/exe@11.0.0", "@pnpm/linux-x64@11.0.0"],
    );
}

#[tokio::test]
async fn installing_an_approved_release_does_not_prompt_again_for_its_platform_packages() {
    let mut server = mockito::Server::new_async().await;
    let version = "11.0.0";
    let binaries = [("@pnpm/exe.linux-x64", version), ("@pnpm/exe.darwin-arm64", version)];
    let env = env_lockfile_owned_by("pnpm", &binaries);
    let optional = std::collections::BTreeMap::from(binaries);
    for name in std::iter::once("pnpm").chain(optional.keys().copied()) {
        let mut manifest = serde_json::json!({"name": name, "version": version});
        if name == "pnpm" {
            manifest["optionalDependencies"] = serde_json::json!(optional);
        }
        let tarball = tarball_with_manifest(&manifest);
        let path = format!("/{name}/-/package.tgz");
        manifest["dist"] = serde_json::json!({
            "tarball": format!("{}{path}", server.url()),
            "integrity": sha512_integrity(&tarball),
        });
        server
            .mock("GET", path.as_str())
            .with_body(tarball)
            .create_async()
            .await;
        let document = serde_json::json!({
            "name": name,
            "dist-tags": {"latest": version},
            "time": {(version): pnpm_time::format_rfc3339(jiff::Timestamp::now())},
            "versions": {(version): manifest},
        });
        let path = format!("/{}", pnpm_network::encode_package_name(name));
        server
            .mock("GET", path.as_str())
            .with_body(document.to_string())
            .create_async()
            .await;
    }

    let root = tempfile::tempdir().unwrap();
    let mut config = Config {
        cache_dir: root.path().join("cache"),
        fetch_retries: 0,
        store_dir: StoreDir::new(root.path().join("store")),
        ..Config::default()
    };
    config.package_manager_bootstrap.registry = format!("{}/", server.url());
    let engine = engine_to_verify("pnpm", PlatformBinaries::PnpmExe);
    let approved = engine.config_for_age_exempt_release(&env, &config).unwrap();
    let slot = root.path().join("slot");
    std::fs::create_dir(&slot).unwrap();
    run_install::<SilentReporter>(&approved, &slot, "pnpm", version, None, None)
        .await
        .unwrap();
    let lockfile = std::fs::read_to_string(slot.join("pnpm-lock.yaml")).unwrap();
    for (binary, _) in binaries {
        assert!(lockfile.contains(binary), "{lockfile}");
    }
    assert!(!slot.join("pnpm-workspace.yaml").exists());
}

#[test]
fn only_the_package_that_is_installed_is_verified() {
    let env = env_lockfile(&[(&host_platform_pkg_name(), "11.0.0")]);

    let components = collect_engine_components(
        &env,
        &Config::default(),
        &engine_to_verify("pnpm", PlatformBinaries::None),
    )
    .expect("the JavaScript pnpm is verifiable on its own");

    assert_eq!(
        components
            .iter()
            .map(|component| component.name.as_str())
            .collect::<Vec<_>>(),
        ["pnpm"],
    );
}

#[test]
fn the_javascript_pnpm_verifies_where_the_pinned_exe_has_no_host_binary() {
    let env = env_lockfile(&[("@pnpm/exe.aix-mips", "11.0.0")]);

    collect_engine_components(
        &env,
        &Config::default(),
        &engine_to_verify("pnpm", PlatformBinaries::None),
    )
    .expect("a foreign-platform @pnpm/exe does not block the JavaScript pnpm");
}

/// `link_exe_platform_binary` hardlinks the host binary over the engine's own
/// bin whichever engine listed it, so this one runs too.
#[test]
fn a_platform_binary_listed_by_the_javascript_pnpm_is_verified() {
    let platform_name = host_platform_pkg_name();
    let env = env_lockfile_owned_by("pnpm", &[(&platform_name, "11.0.0")]);

    let components = collect_engine_components(
        &env,
        &Config::default(),
        &engine_to_verify("pnpm", PlatformBinaries::None),
    )
    .expect("the JavaScript pnpm and the binary it lists are verifiable");

    assert_eq!(
        components
            .iter()
            .map(|component| component.name.as_str())
            .collect::<Vec<_>>(),
        ["pnpm", platform_name.as_str()],
    );
}

#[test]
fn a_native_engine_verifies_the_host_platform_binary() {
    let platform_name = host_platform_pkg_name();
    let env = env_lockfile(&[(&platform_name, "11.0.0")]);

    let components = collect_engine_components(
        &env,
        &Config::default(),
        &engine_to_verify("@pnpm/exe", PlatformBinaries::PnpmExe),
    )
    .expect("the native engine and its host binary are verifiable");

    assert_eq!(
        components
            .iter()
            .map(|component| component.name.as_str())
            .collect::<Vec<_>>(),
        ["@pnpm/exe", platform_name.as_str()],
    );
}

#[test]
fn a_native_engine_whose_snapshot_lists_no_platform_binaries_is_unverifiable() {
    // `pnpm` owns the (empty) optional dependencies, so `@pnpm/exe` has none
    // recorded at all.
    let env = env_lockfile_owned_by("pnpm", &[]);

    let Err(error) = collect_engine_components(
        &env,
        &Config::default(),
        &engine_to_verify("@pnpm/exe", PlatformBinaries::PnpmExe),
    ) else {
        panic!("an engine with no platform binaries recorded cannot be verified");
    };

    assert!(matches!(error, SelfUpdateError::EngineIdentityUnverifiable { .. }), "{error:?}");
}

#[test]
fn a_native_engine_without_a_binary_for_the_host_is_refused() {
    let env = env_lockfile(&[("@pnpm/exe.aix-mips", "11.0.0")]);

    let Err(error) = collect_engine_components(
        &env,
        &Config::default(),
        &engine_to_verify("@pnpm/exe", PlatformBinaries::PnpmExe),
    ) else {
        panic!("an engine with no binary for the host cannot run");
    };

    let SelfUpdateError::EngineNoNativeBinary { label, target } = error else {
        panic!("expected a no-native-binary error, got {error:?}");
    };
    assert_eq!(label, "@pnpm/exe@11.0.0");
    assert_eq!(target, native_target_name(host_platform(), host_arch(), host_libc()));
}

#[test]
fn an_engine_the_lockfile_does_not_pin_is_unverifiable() {
    let env = env_lockfile(&[(&host_platform_pkg_name(), "11.0.0")]);
    let engine = EngineToVerify {
        label: "pnpm@11.0.1",
        package: "pnpm",
        version: "11.0.1",
        platform_binaries: PlatformBinaries::None,
    };

    let Err(error) = collect_engine_components(&env, &Config::default(), &engine) else {
        panic!("an unpinned engine cannot be verified");
    };

    assert!(matches!(error, SelfUpdateError::EngineIdentityUnverifiable { .. }), "{error:?}");
}

#[test]
fn tolerable_without_signature_requires_a_soft_category_and_a_non_canonical_registry() {
    let failure = |category: FailureCategory, registry: &str| SignatureFailure {
        label: "pnpm@12.0.0".to_string(),
        registry: registry.to_string(),
        reason: "reason".to_string(),
        category,
    };
    let mirror = "https://mirror.example.com/";
    assert!(failure(FailureCategory::Unreachable, mirror).tolerable_without_signature());
    assert!(failure(FailureCategory::Uncovered, mirror).tolerable_without_signature());
    assert!(!failure(FailureCategory::Absent, mirror).tolerable_without_signature());
    assert!(!failure(FailureCategory::Invalid, mirror).tolerable_without_signature());
    // The canonical registry always provides signatures for genuine
    // releases, so nothing is tolerated there, under any URL-equivalent
    // spelling of it.
    for canonical in [
        "https://registry.npmjs.org",
        "https://Registry.NPMJS.org:443/",
        "https://registry.npmjs.org:443",
        "https://user:pass@registry.npmjs.org/",
        "https://user:p\rass@registry.npmjs.org/",
    ] {
        assert!(
            !failure(FailureCategory::Unreachable, canonical).tolerable_without_signature(),
            "{canonical} must count as canonical",
        );
        assert!(!failure(FailureCategory::Uncovered, canonical).tolerable_without_signature());
    }
}

fn no_retry() -> RetryOpts {
    RetryOpts {
        retries: 0,
        factor: 2,
        min_timeout: Duration::from_millis(1),
        max_timeout: Duration::from_millis(1),
    }
}

fn packument_body(name: &str, version: &str, signatures_json: &str) -> String {
    format!(
        r#"{{"name":"{name}","time":{{"{version}":"2024-01-01T00:00:00.000Z"}},"versions":{{"{version}":{{"dist":{{"signatures":{signatures_json}}}}}}}}}"#,
    )
}

async fn mock_packument(server: &mut mockito::ServerGuard, signatures_json: &str) -> mockito::Mock {
    server
        .mock("GET", "/pnpm")
        .with_status(200)
        .with_body(packument_body("pnpm", "12.0.0", signatures_json))
        .create_async()
        .await
}

fn signatures_json(key: &SigningKey, message: &str) -> String {
    format!(r#"[{{"keyid":"SHA256:test","sig":"{}"}}]"#, sign_b64(key, message))
}

/// `find_signature_failure` against a mirror at `server` and a fallback at
/// `fallback_registry`, trusting only the test key.
async fn find_failure_with_fallback(
    component: &EngineComponent,
    fallback_registry: &str,
) -> Option<SignatureFailure> {
    let key = signing_key();
    let pub_b64 = public_key_b64(&key);
    let keys = [NpmSigningKey { keyid: "SHA256:test", key: &pub_b64, expires: None }];
    let config = Config::default();
    let client = build_client(&config).expect("build client");
    find_signature_failure(component, fallback_registry, &keys, &client, no_retry(), &config).await
}

#[tokio::test]
async fn falls_back_to_the_canonical_registry_when_the_mirror_serves_no_signatures() {
    let mut mirror = mockito::Server::new_async().await;
    let mut fallback = mockito::Server::new_async().await;
    let component = EngineComponent { registry: format!("{}/", mirror.url()), ..component() };
    let _mirror = mock_packument(&mut mirror, "[]").await;
    let _fallback = mock_packument(
        &mut fallback,
        &signatures_json(&signing_key(), &signed_message(&component)),
    )
    .await;

    let failure = find_failure_with_fallback(&component, &fallback.url()).await;
    assert!(failure.is_none(), "expected a fallback pass, got {:?}", failure.map(|f| f.reason));
}

#[tokio::test]
async fn a_fallback_signature_still_fails_over_a_tampered_integrity() {
    let mut mirror = mockito::Server::new_async().await;
    let mut fallback = mockito::Server::new_async().await;
    let component = EngineComponent { registry: format!("{}/", mirror.url()), ..component() };
    let _mirror = mock_packument(&mut mirror, "[]").await;
    // The fallback signed different bytes than the lockfile pins.
    let _fallback = mock_packument(
        &mut fallback,
        &signatures_json(&signing_key(), "pnpm@12.0.0:sha512-genuine"),
    )
    .await;

    let failure =
        find_failure_with_fallback(&component, &fallback.url()).await.expect("failure expected");
    assert!(matches!(failure.category, FailureCategory::Invalid));
}

#[tokio::test]
async fn reports_unreachable_when_neither_registry_can_provide_a_signature() {
    let mut mirror = mockito::Server::new_async().await;
    let component = EngineComponent { registry: format!("{}/", mirror.url()), ..component() };
    let _mirror = mock_packument(&mut mirror, "[]").await;

    // The connect to the fallback address fails at once on every OS, so
    // consulting it fails.
    let failure = find_failure_with_fallback(&component, "http://0.0.0.0:9/")
        .await
        .expect("failure expected");
    assert!(matches!(failure.category, FailureCategory::Unreachable));
    assert!(failure.reason.contains("0.0.0.0:9"), "unexpected reason: {}", failure.reason);
}

#[tokio::test]
async fn does_not_retry_an_unavailable_fallback_registry() {
    let mut mirror = mockito::Server::new_async().await;
    let mut fallback = mockito::Server::new_async().await;
    let component = EngineComponent { registry: format!("{}/", mirror.url()), ..component() };
    let _mirror = mock_packument(&mut mirror, "[]").await;
    let fallback_mock = fallback
        .mock("GET", "/pnpm")
        .with_status(502)
        .expect(1)
        .create_async()
        .await;
    let retry_opts = RetryOpts {
        retries: 2,
        factor: 1,
        min_timeout: Duration::from_millis(1),
        max_timeout: Duration::from_millis(1),
    };
    let key = signing_key();
    let pub_b64 = public_key_b64(&key);
    let keys = [NpmSigningKey { keyid: "SHA256:test", key: &pub_b64, expires: None }];
    let config = Config::default();
    let client = build_client(&config).expect("build client");

    let failure =
        find_signature_failure(&component, &fallback.url(), &keys, &client, retry_opts, &config)
            .await
            .expect("failure expected");

    assert!(matches!(failure.category, FailureCategory::Unreachable));
    fallback_mock.assert_async().await;
}

#[tokio::test]
async fn reports_absent_when_a_reachable_fallback_has_no_signed_release() {
    let mut mirror = mockito::Server::new_async().await;
    let mut fallback = mockito::Server::new_async().await;
    let component = EngineComponent { registry: format!("{}/", mirror.url()), ..component() };
    let _mirror = mock_packument(&mut mirror, "[]").await;
    let _fallback = fallback
        .mock("GET", "/pnpm")
        .with_status(404)
        .create_async()
        .await;

    let failure =
        find_failure_with_fallback(&component, &fallback.url()).await.expect("failure expected");
    assert!(matches!(failure.category, FailureCategory::Absent));
}

#[tokio::test]
async fn verifies_via_the_fallback_when_the_mirror_serves_an_unusable_signature() {
    let mut mirror = mockito::Server::new_async().await;
    let mut fallback = mockito::Server::new_async().await;
    let component = EngineComponent { registry: format!("{}/", mirror.url()), ..component() };
    // e.g. a mirror caching a stale signature from a rotated-out key
    let _mirror =
        mock_packument(&mut mirror, r#"[{"keyid":"SHA256:rotated-out","sig":"c3RhbGU="}]"#).await;
    let _fallback = mock_packument(
        &mut fallback,
        &signatures_json(&signing_key(), &signed_message(&component)),
    )
    .await;

    let failure = find_failure_with_fallback(&component, &fallback.url()).await;
    assert!(failure.is_none(), "expected a fallback pass, got {:?}", failure.map(|f| f.reason));
}

#[tokio::test]
async fn reports_a_non_sha512_integrity_as_uncovered_without_consulting_any_registry() {
    // No servers are mocked: the category is decided before any fetch.
    let component = EngineComponent {
        integrity: "sha1-i+4AKGoXwAoTx+bm3ZqbOJIg7n8=".to_string(),
        ..component()
    };
    let failure = find_failure_with_fallback(&component, "http://127.0.0.1:9/")
        .await
        .expect("failure expected");
    assert!(matches!(failure.category, FailureCategory::Uncovered));
}

#[tokio::test]
async fn retries_a_packument_body_that_does_not_parse() {
    let mut registry = mockito::Server::new_async().await;
    let component = EngineComponent { registry: format!("{}/", registry.url()), ..component() };
    let valid = packument_body(
        "pnpm",
        "12.0.0",
        &signatures_json(&signing_key(), &signed_message(&component)),
    );
    let truncated = registry
        .mock("GET", "/pnpm")
        .with_status(200)
        .with_body(&valid[..valid.len() / 2])
        .expect(1)
        .create_async()
        .await;
    let complete = registry
        .mock("GET", "/pnpm")
        .with_status(200)
        .with_body(&valid)
        .expect(1)
        .create_async()
        .await;
    let retry_opts = RetryOpts {
        retries: 1,
        factor: 1,
        min_timeout: Duration::from_millis(1),
        max_timeout: Duration::from_millis(1),
    };
    let key = signing_key();
    let pub_b64 = public_key_b64(&key);
    let keys = [NpmSigningKey { keyid: "SHA256:test", key: &pub_b64, expires: None }];
    let config = Config::default();
    let client = build_client(&config).expect("build client");

    let failure =
        find_signature_failure(&component, &registry.url(), &keys, &client, retry_opts, &config)
            .await;

    assert!(failure.is_none(), "expected a pass, got {:?}", failure.map(|f| f.reason));
    truncated.assert_async().await;
    complete.assert_async().await;
}

#[tokio::test]
async fn retries_a_packument_body_cut_off_before_its_content_length() {
    use tokio::{
        io::{
            AsyncReadExt,
            AsyncWriteExt,
        },
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let registry = format!("http://{}/", listener.local_addr().unwrap());
    let component = EngineComponent { registry: registry.clone(), ..component() };
    let valid = packument_body(
        "pnpm",
        "12.0.0",
        &signatures_json(&signing_key(), &signed_message(&component)),
    );
    let responses = [
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            valid.len(),
            &valid[..valid.len() / 2],
        ),
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{valid}",
            valid.len(),
        ),
    ];
    let server = tokio::spawn(async move {
        for response in responses {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4096];
            let _ = socket.read(&mut request).await.unwrap();
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        }
    });
    let retry_opts = RetryOpts {
        retries: 1,
        factor: 1,
        min_timeout: Duration::from_millis(1),
        max_timeout: Duration::from_millis(1),
    };
    let key = signing_key();
    let pub_b64 = public_key_b64(&key);
    let keys = [NpmSigningKey { keyid: "SHA256:test", key: &pub_b64, expires: None }];
    let config = Config::default();
    let client = build_client(&config).expect("build client");

    let failure = tokio::time::timeout(
        Duration::from_secs(5),
        find_signature_failure(&component, &registry, &keys, &client, retry_opts, &config),
    )
    .await
    .expect("verification finished");

    assert!(failure.is_none(), "expected a pass, got {:?}", failure.map(|f| f.reason));
    server.await.expect("both responses served");
}
