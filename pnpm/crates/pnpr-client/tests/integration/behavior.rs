use super::{
    Arc,
    ArtifactBlobRequest,
    ArtifactCandidate,
    ArtifactSubject,
    BASE64,
    BTreeMap,
    Barrier,
    HashSet,
    OwnerScope,
    PackageIdentity,
    PnprClient,
    PnprClientError,
    RegistryDeclaration,
    ResolveArtifactsOptions,
    Sha512,
    SigningKey,
    TcpListener,
    TestRegistry,
    capture_one_request_with_response,
    deps,
    options,
    signed_artifact_fixture,
    signed_artifact_fixture_for_platform,
    start_pnpr,
    start_pnpr_artifacts,
    start_pnpr_inner,
};
use base64::Engine as _;
use p256::pkcs8::EncodePublicKey as _;
use sha2::Digest as _;
use tokio::io::{
    AsyncReadExt as _,
    AsyncWriteExt as _,
};

#[tokio::test]
async fn resolves_a_package() {
    let registry = TestRegistry::start();
    let (pnpr_url, pnpr_auth, _storage) = start_pnpr(registry.url()).await;

    let client = PnprClient::new(pnpr_url);

    let outcome = client
        .resolve(options(registry.url(), &pnpr_auth, deps([("@foo/no-deps", "1.0.0")])))
        .await
        .expect("install should succeed");

    let packages = outcome.lockfile.packages.as_ref().expect("lockfile has packages");
    assert!(
        packages
            .keys()
            .map(std::string::ToString::to_string)
            .any(|text| text.starts_with("@foo/no-deps@1.0.0")),
        "lockfile should contain @foo/no-deps@1.0.0, got: {:?}",
        packages
            .keys()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
    );

    assert!(outcome.stats.total_packages >= 1);
}

#[tokio::test]
async fn handshake_rejects_a_non_pnpr_server() {
    // A plain registry has no `/-/pnpr` route and 404s the handshake.
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/-/pnpr")
        .with_status(404)
        .create_async()
        .await;

    let client = PnprClient::new(server.url());
    let err = client.handshake().await.expect_err("a non-pnpr server should be rejected");
    assert!(err.to_string().contains("/-/pnpr returned 404"), "got: {err}");
    mock.assert_async().await;
}

#[tokio::test]
async fn artifact_capability_is_disabled_by_default() {
    let (pnpr_url, _pnpr_auth, _storage) =
        start_pnpr_inner(None, Vec::new(), Vec::new(), false).await;
    let client = PnprClient::new(pnpr_url);
    client.handshake().await.expect("resolver capability");
    let error = client
        .handshake_artifacts()
        .await
        .expect_err("artifact capability must require an explicit opt-in");
    assert!(error.to_string().contains("does not advertise shared artifact protocol"));
}

#[tokio::test]
async fn artifact_handshake_is_independent_from_the_resolver_protocol() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/-/pnpr")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"pnpr":{"protocols":{"resolver":{"versions":[],"features":["projectTransforms"]},"artifacts":{"versions":[0]}}}}"#)
        .create_async()
        .await;

    PnprClient::new(server.url())
        .handshake_artifacts()
        .await
        .expect("artifact-only capability is supported");
    mock.assert_async().await;
}

#[tokio::test]
async fn publishes_resolves_and_verifies_an_organization_artifact() {
    let (pnpr_url, pnpr_auth, _storage) = start_pnpr_artifacts().await;
    let client = PnprClient::new(pnpr_url);
    client.handshake_artifacts().await.expect("artifact capability");

    let (publish, public_key, expected_blob, _blobs) = signed_artifact_fixture();
    client
        .publish_artifact(&publish, Some(&pnpr_auth))
        .await
        .expect("publish signed artifact");

    let candidate = ArtifactCandidate {
        key: publish.key.clone(),
        subject: ArtifactSubject::dependency_side_effects(
            PackageIdentity { name: "native-addon".to_string(), version: "1.0.0".to_string() },
            "sha512-source",
        ),
        owner: OwnerScope::organization("pnpr-client"),
    };
    let package_name = "native-addon".to_string();
    let untrusted_key = SigningKey::from_slice(&[8; 32]).expect("alternate fixture private key");
    let untrusted_public_key = p256::PublicKey::from(untrusted_key.verifying_key())
        .to_public_key_der()
        .expect("encode alternate fixture public key")
        .as_bytes()
        .to_vec();
    let untrusted = client
        .resolve_artifacts(ResolveArtifactsOptions {
            candidates: vec![candidate.clone()],
            supported_tags: vec!["pnpm:v1:linux-x64-node22-glibc2.17".to_string()],
            trusted_keys: BTreeMap::from([("acme-2026".to_string(), untrusted_public_key)]),
            quarantined_envelope_digests: BTreeMap::new(),
            on_rejected_artifact: None,
            authorization: Some(pnpr_auth.clone()),
            build_policy: pnpm_pnpr_client::ArtifactBuildPolicy {
                eligible_packages: HashSet::from([package_name.clone()]),
                allowed_builds: HashSet::from([package_name.clone()]),
                ignore_scripts: false,
            },
        })
        .await
        .expect("an invalid signature is a cache miss");
    assert!(untrusted.is_empty());

    let mut mismatched_candidate = candidate.clone();
    let ArtifactSubject::DependencySideEffects { package, .. } = &mut mismatched_candidate.subject
    else {
        unreachable!()
    };
    package.version = "2.0.0".to_string();
    let mismatched = client
        .resolve_artifacts(ResolveArtifactsOptions {
            candidates: vec![mismatched_candidate],
            supported_tags: vec!["pnpm:v1:linux-x64-node22-glibc2.17".to_string()],
            trusted_keys: BTreeMap::from([("acme-2026".to_string(), public_key.clone())]),
            quarantined_envelope_digests: BTreeMap::new(),
            on_rejected_artifact: None,
            authorization: Some(pnpr_auth.clone()),
            build_policy: pnpm_pnpr_client::ArtifactBuildPolicy {
                eligible_packages: HashSet::from([package_name.clone()]),
                allowed_builds: HashSet::from([package_name.clone()]),
                ignore_scripts: false,
            },
        })
        .await
        .expect("a mismatched signed package identity is a cache miss");
    assert!(mismatched.is_empty());

    let selected = client
        .resolve_artifacts(ResolveArtifactsOptions {
            candidates: vec![candidate.clone()],
            supported_tags: vec!["pnpm:v1:linux-x64-node22-glibc2.17".to_string()],
            trusted_keys: BTreeMap::from([("acme-2026".to_string(), public_key.clone())]),
            quarantined_envelope_digests: BTreeMap::new(),
            on_rejected_artifact: None,
            authorization: Some(pnpr_auth.clone()),
            build_policy: pnpm_pnpr_client::ArtifactBuildPolicy {
                eligible_packages: HashSet::from([package_name.clone()]),
                allowed_builds: HashSet::from([package_name.clone()]),
                ignore_scripts: false,
            },
        })
        .await
        .expect("resolve signed artifact");
    let artifact = selected.get(&publish.key).expect("trusted compatible variant selected");
    assert_eq!(artifact.payload.owner, OwnerScope::organization("pnpr-client"));
    assert_eq!(artifact.envelope_digest.len(), 64);
    let quarantined_digest = artifact.envelope_digest.clone();
    let quarantined = client
        .resolve_artifacts(ResolveArtifactsOptions {
            candidates: vec![candidate.clone()],
            supported_tags: vec!["pnpm:v1:linux-x64-node22-glibc2.17".to_string()],
            trusted_keys: BTreeMap::from([("acme-2026".to_string(), public_key.clone())]),
            quarantined_envelope_digests: BTreeMap::from([(
                candidate.key.clone(),
                HashSet::from([quarantined_digest.clone()]),
            )]),
            on_rejected_artifact: None,
            authorization: Some(pnpr_auth.clone()),
            build_policy: pnpm_pnpr_client::ArtifactBuildPolicy {
                eligible_packages: HashSet::from([package_name.clone()]),
                allowed_builds: HashSet::from([package_name.clone()]),
                ignore_scripts: false,
            },
        })
        .await
        .expect("a quarantined variant is a cache miss");
    assert!(quarantined.is_empty());
    let bytes = client
        .download_artifact_blob(
            &ArtifactBlobRequest {
                owner: candidate.owner,
                integrity: artifact.payload.manifest.added[0].integrity.clone(),
            },
            artifact.payload.manifest.added[0].size,
            Some(&pnpr_auth),
        )
        .await
        .expect("download verified blob");
    assert_eq!(bytes, expected_blob);
}

#[tokio::test]
async fn artifact_lookup_preserves_script_eligibility_and_allow_build_policy() {
    let (publish, public_key, _, _blobs) = signed_artifact_fixture();
    let candidate = ArtifactCandidate {
        key: publish.key,
        subject: ArtifactSubject::dependency_side_effects(
            PackageIdentity { name: "native-addon".to_string(), version: "1.0.0".to_string() },
            "sha512-source",
        ),
        owner: OwnerScope::organization("pnpr-client"),
    };
    let package_name = "native-addon".to_string();
    let supported_tags = vec!["pnpm:v1:linux-x64-node22-glibc2.17".to_string()];
    let trusted_keys = BTreeMap::from([("acme-2026".to_string(), public_key)]);
    let client = PnprClient::new("http://127.0.0.1:9/");

    for (ignore_scripts, eligible_packages, allowed_builds) in [
        (true, HashSet::from([package_name.clone()]), HashSet::from([package_name.clone()])),
        (false, HashSet::new(), HashSet::from([package_name.clone()])),
        (false, HashSet::from([package_name]), HashSet::new()),
    ] {
        let selected = client
            .resolve_artifacts(ResolveArtifactsOptions {
                candidates: vec![candidate.clone()],
                supported_tags: supported_tags.clone(),
                trusted_keys: trusted_keys.clone(),
                quarantined_envelope_digests: BTreeMap::new(),
                on_rejected_artifact: None,
                authorization: None,
                build_policy: pnpm_pnpr_client::ArtifactBuildPolicy {
                    eligible_packages,
                    allowed_builds,
                    ignore_scripts,
                },
            })
            .await
            .expect("a denied remote build must not contact pnpr");
        assert!(selected.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
async fn probe_concurrent_artifact_publications_repeatedly() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("warn,pnpr=debug,pnpr_shared_artifacts=debug,pnpr_error=debug")
        .with_test_writer()
        .try_init();
    for _ in 0..25 {
        publish_concurrently().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
async fn concurrent_artifact_publications_apply_the_variant_limit_at_read_time() {
    publish_concurrently().await;
}

async fn publish_concurrently() {
    const PUBLICATIONS: usize = 16;

    let (pnpr_url, pnpr_auth, _storage) = start_pnpr_artifacts().await;
    let (fixture, _, _, _blobs) = signed_artifact_fixture_for_platform(0);
    let (payload, _) = fixture.envelope.decode_payload().expect("decode fixture payload");
    let candidate =
        ArtifactCandidate { key: fixture.key, subject: payload.subject, owner: payload.owner };
    // One client, as a publishing pnpm has: sixteen of them would be
    // sixteen connection pools opening sixteen sockets, which is
    // contention the limit under test has nothing to do with. The
    // barrier is what makes the publications overlap.
    let client = Arc::new(PnprClient::new(pnpr_url.clone()));
    let barrier = Arc::new(Barrier::new(PUBLICATIONS + 1));
    let mut publications = Vec::with_capacity(PUBLICATIONS);
    for index in 0..PUBLICATIONS {
        let barrier = Arc::clone(&barrier);
        let client = Arc::clone(&client);
        let pnpr_auth = pnpr_auth.clone();
        let (publish, _, _, blobs) = signed_artifact_fixture_for_platform(index);
        publications.push(tokio::spawn(async move {
            let _blobs = blobs;
            barrier.wait().await;
            client.publish_artifact(&publish, Some(&pnpr_auth)).await
        }));
    }
    barrier.wait().await;

    for publication in publications {
        publication.await.expect("publication task").expect("publish artifact variant");
    }

    let response = reqwest::Client::new()
        .post(format!("{pnpr_url}-/pnpr/v0/artifacts/resolve"))
        .header(reqwest::header::AUTHORIZATION, pnpr_auth)
        .json(&pnpm_pnpr_client::ResolveArtifactsRequest { candidates: vec![candidate] })
        .send()
        .await
        .expect("resolve artifacts response")
        .error_for_status()
        .expect("successful artifact resolve")
        .json::<serde_json::Value>()
        .await
        .expect("artifact resolve JSON");
    let variants =
        response["artifacts"][0]["variants"].as_array().expect("artifact variants array");
    assert_eq!(variants.len(), pnpm_shared_artifact_protocol::MAX_VARIANTS_PER_CANDIDATE);
}

/// An upload the server reads to its end keeps its connection, whether it
/// stored the blob or verified a copy already stored. One refused before
/// its body arrived leaves that body on the wire, so the connection cannot
/// carry another request. The answer says so, and the publisher's next
/// request goes to a connection of its own rather than into a socket the
/// server has already shut.
#[tokio::test]
async fn only_an_upload_refused_before_it_arrives_retires_its_connection() {
    let (pnpr_url, pnpr_auth, _storage) = start_pnpr_artifacts().await;
    let authority = pnpr_url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    let blob = b"native-addon";
    let integrity = format!("sha512-{}", BASE64.encode(Sha512::digest(blob)));
    let integrity: String = url::form_urlencoded::byte_serialize(integrity.as_bytes()).collect();
    let upload_head = |length: u64| {
        format!(
            "PUT /-/pnpr/v0/artifacts/blobs/pnpr-client/{integrity} HTTP/1.1\r\n\
             host: {authority}\r\n\
             authorization: {pnpr_auth}\r\n\
             content-type: application/octet-stream\r\n\
             content-length: {length}\r\n\r\n",
        )
    };
    let request = upload_head(blob.len() as u64);

    let mut socket = tokio::net::TcpStream::connect(&authority).await.expect("connect to pnpr");
    let stored = put_blob(&mut socket, &request, blob).await;
    assert!(stored.starts_with("HTTP/1.1 201 "), "the first upload stores the blob: {stored}");
    assert!(
        !stored.to_ascii_lowercase().contains("connection: close"),
        "an upload that stored its blob keeps its connection: {stored}",
    );

    // Reaching the server at all proves the first answer kept the
    // connection.
    let verified = put_blob(&mut socket, &request, blob).await;
    assert!(
        verified.starts_with("HTTP/1.1 200 "),
        "an upload of a stored blob stores nothing: {verified}",
    );
    assert!(
        !verified.to_ascii_lowercase().contains("connection: close"),
        "an upload verified against the stored blob keeps its connection: {verified}",
    );

    let oversized = upload_head(pnpm_shared_artifact_protocol::MAX_BLOB_SIZE + 1);
    let refused = put_blob(&mut socket, &oversized, b"").await;
    assert!(refused.starts_with("HTTP/1.1 400 "), "an oversized upload is refused: {refused}");
    assert!(
        refused.to_ascii_lowercase().contains("connection: close"),
        "an upload refused before it arrived retires its connection: {refused}",
    );

    let mut remainder = Vec::new();
    socket.read_to_end(&mut remainder).await.expect("read the closed connection");
    let body = String::from_utf8_lossy(&remainder);
    assert!(!body.contains("HTTP/1.1"), "nothing follows the refusal: {body}");
}

/// Send one blob upload on `socket` and return its response head.
async fn put_blob(socket: &mut tokio::net::TcpStream, request: &str, blob: &[u8]) -> String {
    socket.write_all(request.as_bytes()).await.expect("write the upload head");
    socket.write_all(blob).await.expect("write the upload body");
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let read = socket.read(&mut byte).await.expect("read the response head");
        assert_ne!(read, 0, "the response head ended early: {:?}", String::from_utf8_lossy(&head));
        head.extend_from_slice(&byte);
    }
    String::from_utf8(head).expect("the response head is UTF-8")
}

#[tokio::test]
async fn artifact_blob_misses_and_errors_are_caller_scoped() {
    let (pnpr_url, pnpr_auth, _storage) = start_pnpr_artifacts().await;
    let http = reqwest::Client::new();
    let missing_integrity = format!("sha512-{}", BASE64.encode(Sha512::digest(b"missing")));
    let blob_url = |integrity: &str| {
        let integrity: String =
            url::form_urlencoded::byte_serialize(integrity.as_bytes()).collect();
        format!("{pnpr_url}-/pnpr/v0/artifacts/blobs/pnpr-client/{integrity}")
    };
    let missing = http
        .get(blob_url(&missing_integrity))
        .header(reqwest::header::AUTHORIZATION, &pnpr_auth)
        .send()
        .await
        .expect("missing blob response");
    assert_eq!(missing.status(), reqwest::StatusCode::NOT_FOUND);
    assert_eq!(missing.headers()[reqwest::header::CACHE_CONTROL], "private, no-store");
    assert_eq!(missing.headers()[reqwest::header::VARY], "Authorization");

    let invalid = http
        .get(blob_url("not-an-integrity"))
        .header(reqwest::header::AUTHORIZATION, &pnpr_auth)
        .send()
        .await
        .expect("invalid blob response");
    assert_eq!(invalid.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(invalid.headers()[reqwest::header::CACHE_CONTROL], "private, no-store");
    assert_eq!(invalid.headers()[reqwest::header::VARY], "Authorization");
}

#[tokio::test]
async fn organization_artifact_existence_is_not_exposed_to_another_owner() {
    let (pnpr_url, pnpr_auth, _storage) = start_pnpr_artifacts().await;
    let client = PnprClient::new(pnpr_url);
    let (publish, public_key, _, _blobs) = signed_artifact_fixture();
    client
        .publish_artifact(&publish, Some(&pnpr_auth))
        .await
        .expect("publish artifact");

    let selected = client
        .resolve_artifacts(ResolveArtifactsOptions {
            candidates: vec![ArtifactCandidate {
                key: publish.key,
                subject: ArtifactSubject::dependency_side_effects(
                    PackageIdentity {
                        name: "native-addon".to_string(),
                        version: "1.0.0".to_string(),
                    },
                    "sha512-source",
                ),
                owner: OwnerScope::organization("another-owner"),
            }],
            supported_tags: vec!["pnpm:v1:linux-x64-node22-glibc2.17".to_string()],
            trusted_keys: BTreeMap::from([("acme-2026".to_string(), public_key)]),
            quarantined_envelope_digests: BTreeMap::new(),
            on_rejected_artifact: None,
            authorization: Some(pnpr_auth),
            build_policy: pnpm_pnpr_client::ArtifactBuildPolicy {
                eligible_packages: HashSet::from(["native-addon".to_string()]),
                allowed_builds: HashSet::from(["native-addon".to_string()]),
                ignore_scripts: false,
            },
        })
        .await
        .expect("cross-owner lookup is a masked miss");
    assert!(selected.is_empty());
}

/// The client describes its registries to the server the way its own
/// `registries` setting does, so a scope the client routes elsewhere resolves
/// from that registry and not from the request's default one.
///
/// This is also the contract test for the two ends of the protocol: the
/// server reads the declarations under the key the client writes them.
#[tokio::test]
async fn resolves_a_scope_from_the_registry_declared_for_it() {
    let registry = TestRegistry::start();
    // A default registry that is allowlisted but serves nothing: reaching it
    // for the scoped package is the failure this test is looking for.
    let dead_default = "http://127.0.0.1:9/";
    let (pnpr_url, pnpr_auth, _storage) = start_pnpr_inner(
        None,
        Vec::new(),
        vec![registry.url().to_string(), dead_default.to_string()],
        false,
    )
    .await;

    let mut opts = options(dead_default, &pnpr_auth, deps([("@foo/no-deps", "1.0.0")]));
    opts.routing.registries = indexmap::IndexMap::from([(
        registry.url().to_string(),
        RegistryDeclaration {
            scopes: Some(vec!["@foo".to_string()]),
            ..RegistryDeclaration::default()
        },
    )]);

    let outcome = PnprClient::new(pnpr_url).resolve(opts).await.expect("install should succeed");

    let packages = outcome.lockfile.packages.as_ref().expect("lockfile has packages");
    assert!(
        packages
            .keys()
            .map(std::string::ToString::to_string)
            .any(|text| text.starts_with("@foo/no-deps@1.0.0")),
        "the declared registry should have served the scope, got: {:?}",
        packages
            .keys()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
    );
}

/// A client describes its whole configuration, including scopes a given
/// resolve never reaches. Declaring a registry this pnpr does not serve is
/// therefore not an error by itself, only fetching from one is.
#[tokio::test]
async fn a_declared_registry_the_resolve_never_reaches_is_not_rejected() {
    let registry = TestRegistry::start();
    let (pnpr_url, pnpr_auth, _storage) = start_pnpr(registry.url()).await;

    let mut opts = options(registry.url(), &pnpr_auth, deps([("@foo/no-deps", "1.0.0")]));
    opts.routing.registries = indexmap::IndexMap::from([(
        "http://169.254.169.254/".to_string(),
        RegistryDeclaration {
            scopes: Some(vec!["@never-resolved".to_string()]),
            ..RegistryDeclaration::default()
        },
    )]);

    let outcome = PnprClient::new(pnpr_url).resolve(opts).await.expect("install should succeed");
    let packages = outcome.lockfile.packages.as_ref().expect("lockfile has packages");
    assert!(
        packages
            .keys()
            .map(std::string::ToString::to_string)
            .any(|text| text.starts_with("@foo/no-deps@1.0.0")),
    );
}

/// The SSRF boundary still holds where it matters: a scope the resolve *does*
/// reach is refused before the request leaves the server.
#[tokio::test]
async fn a_declared_registry_the_resolve_reaches_is_refused() {
    let registry = TestRegistry::start();
    let (pnpr_url, pnpr_auth, _storage) = start_pnpr(registry.url()).await;

    let mut opts = options(registry.url(), &pnpr_auth, deps([("@foo/no-deps", "1.0.0")]));
    opts.routing.registries = indexmap::IndexMap::from([(
        "http://169.254.169.254/".to_string(),
        RegistryDeclaration {
            scopes: Some(vec!["@foo".to_string()]),
            ..RegistryDeclaration::default()
        },
    )]);

    let Err(error) = PnprClient::new(pnpr_url).resolve(opts).await else {
        panic!("an off-allowlist registry the resolve reaches must be refused")
    };
    let error = error.to_string();
    assert!(error.contains("is not allowed by this pnpr server"), "{error}");
    assert!(error.contains("169.254.169.254"), "the refused origin is named: {error}");
}

#[tokio::test]
async fn unreadable_error_bodies_keep_the_request_and_status() {
    for (length, body) in [(100, "short"), (65537, "")] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}",
        );
        let server = tokio::spawn(capture_one_request_with_response(listener, response));
        let error = PnprClient::new(format!("http://{address}"))
            .resolve(options(
                "https://registry.example.test/",
                "token",
                deps([("example-package", "1.0.0")]),
            ))
            .await
            .unwrap_err();
        let PnprClientError::Server { message, code } = error else {
            panic!("expected a server error, got {error}");
        };
        assert!(
            message.starts_with("/-/pnpr/v0/resolve returned 503 Service Unavailable:"),
            "{message}",
        );
        assert!(message.contains("failed to read"), "{message}");
        assert!(code.is_none());
        if length > 65536 {
            assert!(message.contains("65536-byte limit"), "{message}");
        }
        assert!(server.await.unwrap().starts_with("POST /-/pnpr/v0/resolve "));
    }
}
