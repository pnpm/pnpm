use super::{
    JobKey,
    MAX_ACTIVE_PACKUMENTS,
    schedule,
    wait,
};
use crate::server::{
    AppState,
    routing::state_and_router,
};
use pnpr_auth::AuthState;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
};
use serde_json::{
    Value,
    json,
};
use std::time::Duration;

fn state(dir: &std::path::Path, upstream: &str) -> AppState {
    let path = dir.join("pnpr.yaml");
    std::fs::write(&path, format!("storage: ./store\nroutes:\n  allowedPrivateNetworks: [127.0.0.0/8]\nregistries:\n  mirror:\n    type: upstream\n    url: {upstream}\n    public: true\ndefaultRegistry: mirror\n")).unwrap();
    let config = pnpr_fixtures::load_seeded_config(
        &path,
        "127.0.0.1:0".parse().unwrap(),
        Some("http://example.test".to_string()),
    );
    state_and_router(config, AuthState::in_memory(), None).unwrap().0
}

#[tokio::test]
async fn queued_packages_complete_after_capacity_returns() {
    let mut server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state(tmp.path(), &server.url());
    let routing = state.routing();
    let upstream = &routing.upstream_clients["mirror"];
    let held = state.inner.proxy.integrity_backfill.slots
        .acquire_many(u32::try_from(MAX_ACTIVE_PACKUMENTS).unwrap())
        .await
        .unwrap();
    let mut packages = Vec::new();
    let mut mocks = Vec::new();
    for index in 0..=MAX_ACTIVE_PACKUMENTS {
        let name =
            CanonicalPackageName::parse(&format!("example-{index}"), Ecosystem::Npm).unwrap();
        let filename = name.tarball_name_for_version("1.0.0");
        let route = format!("/{}/-/{filename}", name.as_str());
        mocks.push(
            server
                .mock("GET", route.as_str())
                .with_status(200)
                .with_body("archive")
                .expect(1)
                .create_async()
                .await,
        );
        let doc = json!({"name":name.as_str(), "versions":{"1.0.0":{"dist":{"tarball":format!("{}{route}", server.url())}}}});
        state.inner.storage
            .write_upstream_document("test", &name, &serde_json::to_vec(&doc).unwrap())
            .await
            .unwrap();
        schedule(&state, "test", upstream, &name);
        packages.push(name);
    }
    assert_eq!(
        state.inner.proxy.integrity_backfill.jobs
            .lock()
            .unwrap()
            .len(),
        MAX_ACTIVE_PACKUMENTS + 1,
    );
    drop(held);
    for name in packages {
        tokio::time::timeout(
            Duration::from_secs(10),
            wait(&state, &JobKey::new("test".to_owned(), upstream, &name)),
        )
        .await
        .unwrap();
        let bytes = state.inner.storage
            .read_upstream_document_any("test", &name)
            .await
            .unwrap()
            .unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            doc["versions"]["1.0.0"]["dist"]["integrity"],
            ssri::IntegrityOpts::new()
                .algorithm(ssri::Algorithm::Sha512)
                .chain(b"archive")
                .result()
                .to_string(),
        );
    }
    for mock in mocks {
        mock.assert_async().await;
    }
    assert!(
        state.inner.proxy.integrity_backfill.jobs
            .lock()
            .unwrap()
            .is_empty(),
    );
}

#[tokio::test]
async fn a_refresh_during_backfill_retries_the_new_document() {
    let mut server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state(tmp.path(), &server.url());
    let routing = state.routing();
    let upstream = &routing.upstream_clients["mirror"];
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let url = server.url();
    let document = |file: &str| {
        serde_json::to_vec(&json!({"versions":{"1.0.0":{"dist":{
            "tarball":format!("{url}/example/-/{file}.tgz")
        }}}}))
        .unwrap()
    };
    let (started, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let (release, ready) = std::sync::mpsc::channel();
    let ready = std::sync::Mutex::new(ready);
    let old = server
        .mock("GET", "/example/-/old.tgz")
        .with_status(200)
        .with_chunked_body(move |writer| {
            started.send(()).unwrap();
            ready
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            writer.write_all(b"old")
        })
        .expect(1)
        .create_async()
        .await;
    let new = server
        .mock("GET", "/example/-/new.tgz")
        .with_status(200)
        .with_body("new")
        .expect(1)
        .create_async()
        .await;
    state.inner.storage
        .write_upstream_document("test", &name, &document("old"))
        .await
        .unwrap();
    schedule(&state, "test", upstream, &name);
    tokio::time::timeout(Duration::from_secs(10), observed.recv()).await.unwrap().unwrap();
    let fetch_seq = state.inner.proxy.packument_writes.begin_fetch();
    super::super::refresh_cached_packument(&state, "test", &name, document("new"), fetch_seq)
        .await
        .unwrap();
    schedule(&state, "test", upstream, &name);
    release.send(()).unwrap();
    tokio::time::timeout(
        Duration::from_secs(10),
        wait(&state, &JobKey::new("test".to_owned(), upstream, &name)),
    )
    .await
    .unwrap();
    let bytes = state.inner.storage
        .read_upstream_document_any("test", &name)
        .await
        .unwrap()
        .unwrap();
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        doc["versions"]["1.0.0"]["dist"]["integrity"],
        ssri::IntegrityOpts::new()
            .algorithm(ssri::Algorithm::Sha512)
            .chain(b"new")
            .result()
            .to_string(),
    );
    assert!(
        state.inner.storage
            .open_upstream_blob("test", &name, "old.tgz")
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        state.inner.storage
            .open_upstream_blob("test", &name, "new.tgz")
            .await
            .unwrap()
            .is_some(),
    );
    old.assert_async().await;
    new.assert_async().await;
}

#[tokio::test]
async fn failed_pins_are_not_retried_by_download_requests() {
    let mut server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state(tmp.path(), &server.url());
    let routing = state.routing();
    let upstream = &routing.upstream_clients["mirror"];
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let filename = "example-1.0.0.tgz";
    let archive = server
        .mock("GET", "/example/-/example-1.0.0.tgz")
        .with_status(404)
        .expect(1)
        .create_async()
        .await;
    let doc = json!({"versions":{"1.0.0":{"dist":{"tarball":format!("{}/example/-/{filename}", server.url())}}}});
    state.inner.storage
        .write_upstream_document("test", &name, &serde_json::to_vec(&doc).unwrap())
        .await
        .unwrap();
    schedule(&state, "test", upstream, &name);
    wait(&state, &JobKey::new("test".to_owned(), upstream, &name)).await;
    for _ in 0..2 {
        super::wait_for_pin(&state, "test", upstream, &name, filename).await.unwrap();
    }
    assert!(
        state.inner.proxy.integrity_backfill.jobs
            .lock()
            .unwrap()
            .is_empty(),
    );
    archive.assert_async().await;
}

#[tokio::test]
async fn pin_waits_are_bounded_and_skip_unusable_metadata() {
    let server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state(tmp.path(), &server.url());
    let mut config = state.routing().upstreams["mirror"].clone();
    config.requests.timeout = Duration::from_millis(20);
    let upstream = pnpr_upstream::Upstream::new("mirror".to_owned(), &config);
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let filename = "example-1.0.0.tgz";
    let mut doc = json!({"versions":{"1.0.0":{"dist":{"tarball":format!("{}/example/-/{filename}", server.url())}}}});
    state.inner.storage
        .write_upstream_document("test", &name, &serde_json::to_vec(&doc).unwrap())
        .await
        .unwrap();
    state.inner.proxy.integrity_backfill.jobs
        .lock()
        .unwrap()
        .insert(
            JobKey::new("test".to_owned(), &upstream, &name),
            super::PendingJob { changed: false, completion: tokio::sync::watch::channel(()).0 },
        );
    tokio::time::timeout(
        Duration::from_secs(1),
        super::wait_for_pin(&state, "test", &upstream, &name, filename),
    )
    .await
    .unwrap()
    .unwrap();
    doc["versions"]["1.0.0"]["dist"]["integrity"] = json!("invalid");
    state.inner.storage
        .write_upstream_document("test", &name, &serde_json::to_vec(&doc).unwrap())
        .await
        .unwrap();
    config.requests.timeout = Duration::from_secs(10);
    let upstream = pnpr_upstream::Upstream::new("mirror".to_owned(), &config);
    tokio::time::timeout(
        Duration::from_secs(1),
        super::wait_for_pin(&state, "test", &upstream, &name, filename),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn a_download_resumes_cached_work_after_restart() {
    let mut server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let app = state(tmp.path(), &server.url());
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let filename = "example-1.0.0.tgz";
    let archive = server
        .mock("GET", "/example/-/example-1.0.0.tgz")
        .with_status(200)
        .with_body("archive")
        .expect(1)
        .create_async()
        .await;
    let doc = json!({"versions":{"1.0.0":{"dist":{"tarball":format!("{}/example/-/{filename}", server.url())}}}});
    app.inner.storage
        .write_upstream_document("test", &name, &serde_json::to_vec(&doc).unwrap())
        .await
        .unwrap();
    drop(app);
    let app = state(tmp.path(), &server.url());
    let routing = app.routing();
    let upstream = &routing.upstream_clients["mirror"];
    super::wait_for_pin(&app, "test", upstream, &name, filename).await.unwrap();
    let bytes = app.inner.storage
        .read_upstream_document_any("test", &name)
        .await
        .unwrap()
        .unwrap();
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(doc["versions"]["1.0.0"]["dist"]["integrity"].as_str().is_some());
    archive.assert_async().await;
}

#[tokio::test]
async fn a_caller_limited_to_the_cache_does_not_use_up_the_attempt_of_one_who_may_fetch() {
    let mut server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let app = state(tmp.path(), &server.url());
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let filename = "example-1.0.0.tgz";
    let archive = server
        .mock("GET", "/example/-/example-1.0.0.tgz")
        .with_status(200)
        .with_body("archive")
        .expect(1)
        .create_async()
        .await;
    let doc = json!({"versions":{"1.0.0":{"dist":{"tarball":format!("{}/example/-/{filename}", server.url())}}}});
    let unpinned = serde_json::to_vec(&doc).unwrap();
    app.inner.storage.write_upstream_document("test", &name, &unpinned).await.unwrap();
    let routing = app.routing();
    let upstream = &routing.upstream_clients["mirror"];
    let reader = upstream.clone().cached_only("reader".to_owned());
    let is_pinned = async || {
        let bytes = app.inner.storage
            .read_upstream_document_any("test", &name)
            .await
            .unwrap()
            .unwrap();
        let doc: Value = serde_json::from_slice(&bytes).unwrap();
        doc["versions"]["1.0.0"]["dist"]["integrity"].is_string()
    };

    super::wait_for_pin(&app, "test", &reader, &name, filename).await.unwrap();
    assert!(!is_pinned().await);
    super::wait_for_pin(&app, "test", upstream, &name, filename).await.unwrap();
    assert!(is_pinned().await);

    // With the tarball cached, the reader pins without a fetch.
    let mut rewritten = doc;
    rewritten["rewritten"] = json!(true);
    let unpinned = serde_json::to_vec(&rewritten).unwrap();
    app.inner.storage.write_upstream_document("test", &name, &unpinned).await.unwrap();
    super::wait_for_pin(&app, "test", &reader, &name, filename).await.unwrap();
    assert!(is_pinned().await);
    archive.assert_async().await;
}

#[tokio::test]
async fn waiting_applies_the_cap_after_vulnerability_screening() {
    let mut server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let mut app = state(tmp.path(), &server.url());
    let advisories = tmp.path().join("advisories");
    std::fs::create_dir(&advisories).unwrap();
    let advisory = advisories.join("advisory.json");
    std::fs::write(&advisory, serde_json::to_vec(&json!({
        "id":"GHSA-example", "affected":[{"package":{"ecosystem":"npm","name":"example"},"versions":["1.0.0"]}]
    })).unwrap()).unwrap();
    std::sync::Arc::get_mut(&mut app.inner).unwrap().osv_index =
        Some(std::sync::Arc::new(pnpr_osv::OsvIndex::load_from_path(&advisories).unwrap()));
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let mut doc = json!({"versions":{}});
    for index in 0..65 {
        doc["versions"][format!("1.0.{index}")] = json!({"dist":{"tarball":format!("{}/example/-/example-1.0.{index}.tgz",server.url())}});
    }
    let last = doc["versions"]
        .as_object()
        .unwrap()
        .keys()
        .next_back()
        .unwrap()
        .clone();
    let filename = format!("example-{last}.tgz");
    app.inner.storage
        .write_upstream_document("test", &name, &serde_json::to_vec(&doc).unwrap())
        .await
        .unwrap();
    let archive = server
        .mock("GET", mockito::Matcher::Regex("/example/-/example-.*".to_string()))
        .with_status(200)
        .with_body("archive")
        .expect(64)
        .create_async()
        .await;
    let held = app.inner.proxy.integrity_backfill.slots
        .acquire_many(u32::try_from(MAX_ACTIVE_PACKUMENTS).unwrap())
        .await
        .unwrap();
    let routing = app.routing();
    let upstream = &routing.upstream_clients["mirror"];
    schedule(&app, "test", upstream, &name);
    let waiter_state = app.clone();
    let waiter_name = name.clone();
    let mut waiter = tokio::spawn(async move {
        let routing = waiter_state.routing();
        let upstream = &routing.upstream_clients["mirror"];
        super::wait_for_pin(&waiter_state, "test", upstream, &waiter_name, &filename)
            .await
            .unwrap();
    });
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut waiter).await.is_err());
    drop(held);
    tokio::time::timeout(Duration::from_secs(10), waiter).await.unwrap().unwrap();
    let bytes = app.inner.storage
        .read_upstream_document_any("test", &name)
        .await
        .unwrap()
        .unwrap();
    let pinned: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(pinned["versions"][&last]["dist"]["integrity"].as_str().is_some());
    archive.assert_async().await;
}

#[tokio::test]
async fn a_full_queue_rejects_pin_waits_and_allows_a_later_retry() {
    let mut server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let app = state(tmp.path(), &server.url());
    let routing = app.routing();
    let upstream = &routing.upstream_clients["mirror"];
    let held = app.inner.proxy.integrity_backfill.slots
        .acquire_many(u32::try_from(MAX_ACTIVE_PACKUMENTS).unwrap())
        .await
        .unwrap();
    let mut packages = Vec::new();
    for index in 0..super::MAX_OUTSTANDING_PACKUMENTS {
        let name =
            CanonicalPackageName::parse(&format!("example-{index}"), Ecosystem::Npm).unwrap();
        schedule(&app, "test", upstream, &name);
        packages.push(name);
    }
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let filename = "example-1.0.0.tgz";
    let doc = json!({"versions":{"1.0.0":{"dist":{"tarball":format!("{}/example/-/{filename}",server.url())}}}});
    app.inner.storage
        .write_upstream_document("test", &name, &serde_json::to_vec(&doc).unwrap())
        .await
        .unwrap();
    schedule(&app, "test", upstream, &name);
    assert_eq!(
        app.inner.proxy.integrity_backfill.jobs
            .lock()
            .unwrap()
            .len(),
        super::MAX_OUTSTANDING_PACKUMENTS,
    );
    let err = super::wait_for_pin(&app, "test", upstream, &name, filename).await.unwrap_err();
    assert!(matches!(err, pnpr_error::RegistryError::TooManyRequests { .. }));
    drop(held);
    for name in packages {
        wait(&app, &JobKey::new("test".to_owned(), upstream, &name)).await;
    }
    let archive = server
        .mock("GET", "/example/-/example-1.0.0.tgz")
        .with_status(200)
        .with_body("archive")
        .expect(1)
        .create_async()
        .await;
    super::wait_for_pin(&app, "test", upstream, &name, filename).await.unwrap();
    let bytes = app.inner.storage
        .read_upstream_document_any("test", &name)
        .await
        .unwrap()
        .unwrap();
    let pinned: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(pinned["versions"]["1.0.0"]["dist"]["integrity"].as_str().is_some());
    archive.assert_async().await;
}

#[tokio::test]
async fn refresh_cached_packument_rejects_older_fetch_completion_after_newer_write() {
    let server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state(tmp.path(), &server.url());
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let doc = |sig: &str| {
        serde_json::to_vec(&json!({
            "versions": {
                "1.0.0": {
                    "dist": {
                        "tarball": format!("{}/example/-/example-1.0.0.tgz?sig={sig}", server.url()),
                        "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    }
                }
            }
        }))
        .unwrap()
    };

    let earliest_stale_seq = state.inner.proxy.packument_writes.begin_fetch();
    let older_valid_seq = state.inner.proxy.packument_writes.begin_fetch();
    let newer_failed_seq = state.inner.proxy.packument_writes.begin_fetch();

    // A newer refresh that fails to parse or persist must not advance the
    // committed sequence or suppress a pending valid fetch.
    assert!(
        super::super::refresh_cached_packument(
            &state,
            "test",
            &name,
            b"{malformed".to_vec(),
            newer_failed_seq,
        )
        .await
        .is_err(),
    );
    let super::super::RefreshOutcome::Stored(initial) = super::super::refresh_cached_packument(
        &state,
        "test",
        &name,
        doc("initial"),
        older_valid_seq,
    )
    .await
    .unwrap() else {
        panic!("pending valid fetch still commits after newer failed refresh");
    };
    let initial_json: Value = serde_json::from_slice(&initial.bytes).unwrap();
    assert!(
        initial_json["versions"]["1.0.0"]["dist"]["tarball"]
            .as_str()
            .unwrap()
            .ends_with("?sig=initial"),
    );

    let newer_refresh_seq = state.inner.proxy.packument_writes.begin_fetch();
    let older_read_seq = earliest_stale_seq;

    let super::super::RefreshOutcome::Stored(accepted) = super::super::refresh_cached_packument(
        &state,
        "test",
        &name,
        doc("rotated"),
        newer_refresh_seq,
    )
    .await
    .unwrap() else {
        panic!("newer refresh stored");
    };
    let accepted_json: Value = serde_json::from_slice(&accepted.bytes).unwrap();
    assert!(
        accepted_json["versions"]["1.0.0"]["dist"]["tarball"]
            .as_str()
            .unwrap()
            .ends_with("?sig=rotated"),
    );

    let super::super::RefreshOutcome::Stored(stale_result) =
        super::super::refresh_cached_packument(
            &state,
            "test",
            &name,
            doc("expired"),
            older_read_seq,
        )
        .await
        .unwrap()
    else {
        panic!("stale read returns newer stored bytes");
    };
    let returned_json: Value = serde_json::from_slice(&stale_result.bytes).unwrap();
    assert!(
        returned_json["versions"]["1.0.0"]["dist"]["tarball"]
            .as_str()
            .unwrap()
            .ends_with("?sig=rotated"),
    );

    let stored = state.inner.storage
        .read_upstream_document_any("test", &name)
        .await
        .unwrap()
        .unwrap();
    let stored_json: Value = serde_json::from_slice(&stored).unwrap();
    assert!(
        stored_json["versions"]["1.0.0"]["dist"]["tarball"]
            .as_str()
            .unwrap()
            .ends_with("?sig=rotated"),
    );
}

#[tokio::test]
async fn failed_purge_still_suppresses_older_fetch_and_cached_reads() {
    let mut server = mockito::Server::new_async().await;
    let server_url = server.url();
    let tmp = tempfile::tempdir().unwrap();
    let state = state(tmp.path(), &server_url);
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();
    let doc = |sig: &str| {
        serde_json::to_vec(&json!({
            "versions": {
                "1.0.0": {
                    "dist": {
                        "tarball": format!("{server_url}/example/-/example-1.0.0.tgz?sig={sig}"),
                        "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    }
                }
            }
        }))
        .unwrap()
    };

    state.inner.storage
        .write_upstream_document("fail-ns", &name, &doc("stale"))
        .await
        .unwrap();

    let older_fetch_seq = state.inner.proxy.packument_writes.begin_fetch();
    let purge_seq = state.inner.proxy.packument_writes.begin_fetch();

    let purged = crate::server::upstream_packuments::purge::purge_cached_package_with(
        &state,
        "fail-ns",
        &name,
        purge_seq,
        || async { Err(std::io::Error::other("simulated removal failure").into()) },
    )
    .await
    .unwrap();
    assert!(matches!(purged, crate::server::upstream_packuments::purge::PurgeOutcome::Purged,));
    let retained_doc =
        state.inner.config.storage.cache_dir.join("fail-ns/packages/@/example/document.json");
    assert!(retained_doc.exists());
    assert!(
        state.inner.storage
            .read_upstream_document_any("fail-ns", &name)
            .await
            .unwrap()
            .is_none(),
    );

    // An older pre-404 fetch completion is rejected without restoring or returning metadata.
    assert!(matches!(
        super::super::refresh_cached_packument(
            &state,
            "fail-ns",
            &name,
            doc("pre-404"),
            older_fetch_seq,
        )
        .await
        .unwrap(),
        super::super::RefreshOutcome::SupersededByPurge,
    ));
    assert!(state.inner.proxy.packument_writes.is_purged("fail-ns".to_owned(), &name));

    // Across a restart, a fresh AppState with empty in-memory write order still
    // suppresses the retained file on both storage reads and stale-if-error recovery.
    drop(state);
    let state = self::state(tmp.path(), &server_url);
    let routing = state.routing();
    let upstream = &routing.upstream_clients["mirror"];
    assert!(!state.inner.proxy.packument_writes.is_purged("fail-ns".to_owned(), &name));
    assert!(retained_doc.exists());
    assert!(
        state.inner.storage
            .read_upstream_document_any("fail-ns", &name)
            .await
            .unwrap()
            .is_none(),
    );
    let outage_mock = server
        .mock("GET", "/example")
        .with_status(503)
        .expect(1)
        .create_async()
        .await;
    assert!(
        crate::server::upstream_packuments::load_upstream_packument(
            &state,
            "fail-ns",
            upstream,
            &name,
            Duration::from_secs(3600),
        )
        .await
        .is_err(),
    );
    outage_mock.assert_async().await;

    // A cached read also ignores any purged copy and re-checks upstream (404).
    let not_found_mock = server
        .mock("GET", "/example")
        .with_status(404)
        .expect(1)
        .create_async()
        .await;
    assert!(
        crate::server::upstream_packuments::load_upstream_packument(
            &state,
            "fail-ns",
            upstream,
            &name,
            Duration::from_secs(3600),
        )
        .await
        .unwrap()
        .is_none(),
    );
    not_found_mock.assert_async().await;

    // Re-seed a fresh purged marker across restart so `refresh_cached_packument`
    // is tested while the durable `.purged` marker is actively present on disk.
    state.inner.storage
        .write_upstream_document("fail-ns", &name, &doc("stale-2"))
        .await
        .unwrap();
    state.inner.storage.mark_upstream_package_purged("fail-ns", &name).await.unwrap();
    drop(state);
    let state = self::state(tmp.path(), &server_url);
    assert!(state.inner.storage.is_upstream_package_purged("fail-ns", &name).await.unwrap());
    let republished_seq = state.inner.proxy.packument_writes.begin_fetch();
    assert!(matches!(
        super::super::refresh_cached_packument(
            &state,
            "fail-ns",
            &name,
            doc("republished"),
            republished_seq,
        )
        .await
        .unwrap(),
        super::super::RefreshOutcome::Stored(_),
    ));
    assert!(!state.inner.proxy.packument_writes.is_purged("fail-ns".to_owned(), &name));
    assert!(!state.inner.storage.is_upstream_package_purged("fail-ns", &name).await.unwrap());
    let republished = state.inner.storage
        .read_upstream_document_any("fail-ns", &name)
        .await
        .unwrap()
        .expect("republished packument is readable after clearing purge marker");
    let republished_json: Value = serde_json::from_slice(&republished).unwrap();
    assert!(
        republished_json["versions"]["1.0.0"]["dist"]["tarball"]
            .as_str()
            .unwrap()
            .ends_with("?sig=republished"),
    );
}

#[tokio::test]
async fn superseded_by_purge_returns_none_before_reading_broken_storage() {
    let server = mockito::Server::new_async().await;
    let tmp = tempfile::tempdir().unwrap();
    let state = state(tmp.path(), &server.url());
    let name = CanonicalPackageName::parse("example", Ecosystem::Npm).unwrap();

    let older_fetch_seq = state.inner.proxy.packument_writes.begin_fetch();
    let purge_seq = state.inner.proxy.packument_writes.begin_fetch();
    crate::server::upstream_packuments::purge::purge_cached_package_with(
        &state,
        "broken-ns",
        &name,
        purge_seq,
        || async { Ok(true) },
    )
    .await
    .unwrap();

    // Place a directory at `document.json` so `read_upstream_document_any` errors.
    let doc_dir =
        state.inner.config.storage.cache_dir.join("broken-ns/packages/@/example/document.json");
    std::fs::create_dir_all(&doc_dir).unwrap();
    assert!(state.inner.storage.read_upstream_document_any("broken-ns", &name).await.is_err());

    let outcome = super::super::refresh_cached_packument(
        &state,
        "broken-ns",
        &name,
        b"{\"versions\":{}}".to_vec(),
        older_fetch_seq,
    )
    .await
    .unwrap();
    assert!(matches!(outcome, super::super::RefreshOutcome::SupersededByPurge));
}
