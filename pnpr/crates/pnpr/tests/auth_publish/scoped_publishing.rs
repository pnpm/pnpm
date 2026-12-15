use super::{
    BASE64,
    Body,
    Request,
    ServiceExt,
    StatusCode,
    TempDir,
    Value,
    add_user_and_get_token,
    body_bytes,
    body_json,
    json,
    npm_tgz,
    publish_doc,
    router,
    sha1_hex,
    sri_sha512,
    static_config,
    static_config_with_packages,
};
use base64::Engine;

/// `libnpmpublish` (the library `pnpm publish` / `npm publish` use under
/// the hood) names the `_attachments` key by the full package name,
/// for `@scope/name` that's `@scope/name-1.0.0.tgz`, with a literal `/`
/// in the filename. The server has to accept that shape and normalize
/// it to the canonical `<basename>-<version>.tgz` form on disk, otherwise
/// `pnpm publish` against pnpr fails with 400 for every scoped
/// package; see `recursivePublish.ts` in `@pnpm/releasing.commands`.
#[tokio::test]
async fn publish_accepts_libnpmpublish_scoped_attachment_filename() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    let bytes = &npm_tgz("@pnpmtest/lib-pub-form", "1.0.0", b"libnpmpublish-form");
    let pkg = "@pnpmtest/lib-pub-form";
    let version = "1.0.0";
    // _attachments key is the FULL scoped name + version, NOT the basename.
    let scoped_filename = format!("{pkg}-{version}.tgz");
    let body = json!({
        "_id": pkg,
        "name": pkg,
        "dist-tags": { "latest": version },
        "versions": {
            version: {
                "name": pkg,
                "version": version,
                "dist": {
                    "tarball": format!("http://localhost:4873/{pkg}/-/lib-pub-form-{version}.tgz"),
                    "shasum": sha1_hex(bytes),
                    "integrity": sri_sha512(bytes),
                },
            },
        },
        "_attachments": {
            scoped_filename: {
                "content_type": "application/octet-stream",
                "data": BASE64.encode(bytes),
                "length": bytes.len(),
            },
        },
    });
    let request = Request::put(format!("/npm/{pkg}"))
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    // On disk: canonical `<basename>-<version>.tgz` path, NOT the
    // scoped form. That's where serve_tarball looks.
    let on_disk =
        crate::storage::hosted_file(&storage, "@pnpmtest/lib-pub-form", "lib-pub-form-1.0.0.tgz");
    assert_eq!(on_disk.expect("tarball should be mapped at its canonical name"), *bytes);

    // And it serves back via the spec URL form.
    let served = app
        .oneshot(
            Request::get("/npm/@pnpmtest/lib-pub-form/-/lib-pub-form-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(served.status(), StatusCode::OK);
    let served_bytes = body_bytes(served.into_body()).await;
    assert_eq!(served_bytes, *bytes);
}

#[tokio::test]
async fn unpublish_partial_writes_modified_packument() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    // Publish two versions, then PUT a modified packument with the
    // older one removed, simulating the partial-unpublish flow.
    for version in ["1.0.0", "2.0.0"] {
        let body = publish_doc("unpub-partial", version, version.as_bytes());
        let request = Request::put("/npm/unpub-partial")
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        app.clone()
            .oneshot(request)
            .await
            .unwrap();
    }

    // As npm does: read the packument for writing, and put it back without
    // the version. The retained version comes back without its integrity.
    let response = app
        .clone()
        .oneshot(
            Request::get("/npm/unpub-partial?write=true")
                .header("Authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut modified: Value =
        serde_json::from_slice(&body_bytes(response.into_body()).await).unwrap();
    modified["versions"]
        .as_object_mut()
        .unwrap()
        .remove("1.0.0");
    modified["time"]
        .as_object_mut()
        .unwrap()
        .remove("1.0.0");
    modified["versions"]["2.0.0"]["dist"]
        .as_object_mut()
        .unwrap()
        .remove("integrity");
    let request =
        Request::put(format!("/npm/unpub-partial/-rev/{}", modified["_rev"].as_str().unwrap()))
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&modified).unwrap()))
            .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    // GET packument back, should only contain 2.0.0.
    let response = app
        .clone()
        .oneshot(
            Request::get("/npm/unpub-partial")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let served = body_json(response.into_body()).await;
    assert_eq!(
        served["versions"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        vec!["2.0.0"],
    );
    // The PUT body dropped dist.integrity for the retained version; the server
    // restores the *exact* published hash (2.0.0 was published with its version
    // string as the tarball bytes), so the round-trip can neither strip nor
    // corrupt a published version's integrity.
    assert_eq!(
        served["versions"]["2.0.0"]["dist"]["integrity"],
        json!(sri_sha512(&npm_tgz("unpub-partial", "2.0.0", b"2.0.0"))),
        "the original published integrity must be restored, unchanged",
    );

    // DELETE the 1.0.0 tarball next.
    let request = Request::delete("/npm/unpub-partial/-/unpub-partial-1.0.0.tgz/-rev/anything")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert!(
        crate::storage::hosted_file(&storage, "unpub-partial", "unpub-partial-1.0.0.tgz").is_none(),
    );
    assert!(
        crate::storage::hosted_file(&storage, "unpub-partial", "unpub-partial-2.0.0.tgz").is_some(),
    );

    // Second DELETE of the same tarball is a no-op, verdaccio
    // returns 201 here too (idempotent). The pnpm unpublish flow
    // tolerates 404 separately as a fallback, but we shouldn't even
    // get there.
    let request = Request::delete("/npm/unpub-partial/-/unpub-partial-1.0.0.tgz/-rev/anything")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}

/// Deleting a hosted tarball must not remove cache subsystems or cached package entries.
#[tokio::test]
async fn unpublish_tarball_preserves_cache_subsystems_and_cached_entries() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    let body = publish_doc("blend-pkg", "1.0.0", b"hosted-bytes");
    let request = Request::put("/npm/blend-pkg")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );

    let cached_package_dir = storage.join(".pnpr-cache").join("blend-pkg");
    std::fs::create_dir_all(&cached_package_dir).unwrap();
    std::fs::write(cached_package_dir.join("cached.tgz"), b"cached-tarball").unwrap();

    let cache_subsystem = storage.join(".pnpr-cache").join("osv");
    std::fs::create_dir_all(&cache_subsystem).unwrap();
    std::fs::write(cache_subsystem.join("data.txt"), b"cache-data").unwrap();

    let request = Request::delete("/npm/blend-pkg/-/blend-pkg-1.0.0.tgz/-rev/anything")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );

    assert!(crate::storage::hosted_file(&storage, "blend-pkg", "blend-pkg-1.0.0.tgz").is_none());
    assert!(
        cached_package_dir.join("cached.tgz").exists(),
        "cached package directory must remain intact",
    );
    assert!(
        cache_subsystem.join("data.txt").exists(),
        "cache subsystem directory must remain intact",
    );

    let response = app
        .oneshot(
            Request::get("/npm/blend-pkg/-/blend-pkg-1.0.0.tgz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unpublish_force_removes_entire_package() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    let body = publish_doc("unpub-force", "1.0.0", b"contents");
    let request = Request::put("/npm/unpub-force")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    app.clone()
        .oneshot(request)
        .await
        .unwrap();
    assert!(
        pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "unpub-force"
        )
        .is_some(),
    );

    let request = Request::delete("/npm/unpub-force")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert!(
        pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "unpub-force"
        )
        .is_none(),
    );

    // Re-fetch returns 404 (static mode + no on-disk packument).
    let response = app
        .oneshot(
            Request::get("/npm/unpub-force")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unpublish_package_without_rev_suffix() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    for (pkg, path) in
        [("unpub-clean", "/npm/unpub-clean"), ("@scope/unpub-clean", "/npm/@scope/unpub-clean")]
    {
        let body = publish_doc(pkg, "1.0.0", b"contents");
        let publish = Request::put(path)
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        assert_eq!(
            app.clone()
                .oneshot(publish)
                .await
                .unwrap()
                .status(),
            StatusCode::CREATED,
        );
        assert!(
            pnpr_fixtures::read_hosted_document(&storage, "", pnpr_storage::Ecosystem::Npm, pkg)
                .is_some(),
        );

        let delete = Request::delete(path)
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone()
                .oneshot(delete)
                .await
                .unwrap()
                .status(),
            StatusCode::CREATED,
        );
        assert!(
            pnpr_fixtures::read_hosted_document(&storage, "", pnpr_storage::Ecosystem::Npm, pkg)
                .is_none(),
        );
    }
}

#[tokio::test]
async fn unpublish_scoped_tarball_via_six_segment_route() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    let body = publish_doc("@scope/unpub", "1.0.0", b"bytes");
    let request = Request::put("/npm/@scope/unpub")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    app.clone()
        .oneshot(request)
        .await
        .unwrap();
    assert!(crate::storage::hosted_file(&storage, "@scope/unpub", "unpub-1.0.0.tgz").is_some());

    // pnpm reconstructs the DELETE URL from the rewritten tarball URL
    // in the packument, which uses literal `/` for the scope segment
    // (not `%2F`). That lands on the 6-seg route.
    let request = Request::delete("/npm/@scope/unpub/-/unpub-1.0.0.tgz/-rev/anything")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert!(crate::storage::hosted_file(&storage, "@scope/unpub", "unpub-1.0.0.tgz").is_none());
}

#[tokio::test]
async fn unpublish_tarball_via_version_route_url() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    for (pkg, put_path, delete_path, blob_name) in [
        (
            "unpub-ver",
            "/npm/unpub-ver",
            "/npm/unpub-ver@1.0.0/-rev/anything",
            "unpub-ver-1.0.0.tgz",
        ),
        (
            "unpub-ver-clean",
            "/npm/unpub-ver-clean",
            "/npm/unpub-ver-clean@1.0.0",
            "unpub-ver-clean-1.0.0.tgz",
        ),
        (
            "unpub-tar-clean",
            "/npm/unpub-tar-clean",
            "/npm/unpub-tar-clean/-/unpub-tar-clean-1.0.0.tgz",
            "unpub-tar-clean-1.0.0.tgz",
        ),
        (
            "@scope/unpub-ver",
            "/npm/@scope/unpub-ver",
            "/npm/@scope/unpub-ver@1.0.0/-rev/anything",
            "unpub-ver-1.0.0.tgz",
        ),
        (
            "@scope/unpub-ver-clean",
            "/npm/@scope/unpub-ver-clean",
            "/npm/@scope/unpub-ver-clean@1.0.0",
            "unpub-ver-clean-1.0.0.tgz",
        ),
        (
            "@scope/unpub-tar-clean",
            "/npm/@scope/unpub-tar-clean",
            "/npm/@scope/unpub-tar-clean/-/unpub-tar-clean-1.0.0.tgz",
            "unpub-tar-clean-1.0.0.tgz",
        ),
    ] {
        let body = publish_doc(pkg, "1.0.0", b"bytes");
        let request = Request::put(put_path)
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let publish = app
            .clone()
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(publish.status(), StatusCode::CREATED);
        assert!(crate::storage::hosted_file(&storage, pkg, blob_name).is_some());

        let request = Request::delete(delete_path)
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let response = app
            .clone()
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        assert!(crate::storage::hosted_file(&storage, pkg, blob_name).is_none());
    }

    // A version cannot be published with the reserved `+r<digits>` build
    // metadata, and a reserved revision identifier must not delete the hosted
    // `.tgz` blob of the version it names.
    for (version, status) in [("1.0.0+r0", StatusCode::BAD_REQUEST), ("1.0.0", StatusCode::CREATED)]
    {
        let body = publish_doc("unpub-rev", version, b"bytes");
        let request = Request::put("/npm/unpub-rev")
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        assert_eq!(
            app.clone()
                .oneshot(request)
                .await
                .unwrap()
                .status(),
            status,
            "{version}",
        );
    }
    let hosted_blob = || crate::storage::hosted_file(&storage, "unpub-rev", "unpub-rev-1.0.0.tgz");
    assert!(hosted_blob().is_some());

    let request = Request::delete("/npm/unpub-rev@1.0.0+r0/-rev/anything")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(hosted_blob().is_some());
}

#[tokio::test]
async fn missing_unpublish_policy_denies_destructive_writes() {
    let tmp = TempDir::new().unwrap();
    let (config, storage) = static_config_with_packages(
        &tmp,
        "  'missing-unpublish':
    access: $all
    publish: alice",
    );
    let app = router(config);
    let (app, alice) = add_user_and_get_token(app, "alice", "secret123").await;

    let body = publish_doc("missing-unpublish", "1.0.0", b"contents");
    let request = Request::put("/npm/missing-unpublish")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {alice}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );

    let request = Request::delete("/npm/missing-unpublish/-rev/anything")
        .header("Authorization", format!("Bearer {alice}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
    );
    assert!(
        pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "missing-unpublish"
        )
        .is_some(),
    );
}

#[tokio::test]
async fn packument_replacement_requires_publish_and_unpublish_policy() {
    let tmp = TempDir::new().unwrap();
    let (config, storage) = static_config_with_packages(
        &tmp,
        "  'replace-policy':
    access: $all
    publish: $authenticated
    unpublish: admin",
    );
    let app = router(config);
    let (app, alice) = add_user_and_get_token(app, "alice", "secret123").await;
    let (app, admin) = add_user_and_get_token(app, "admin", "secret123").await;

    let body = publish_doc("replace-policy", "1.0.0", b"contents");
    let request = Request::put("/npm/replace-policy")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {alice}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );

    let mut replacement: Value = serde_json::from_slice(
        &pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "replace-policy",
        )
        .unwrap(),
    )
    .unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::get("/npm/replace-policy")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    replacement["_rev"] = body_json(response.into_body()).await["_rev"].clone();
    replacement["owner"] = json!("admin");

    let request =
        Request::put(format!("/npm/replace-policy/-rev/{}", replacement["_rev"].as_str().unwrap()))
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {alice}"))
            .body(Body::from(serde_json::to_vec(&replacement).unwrap()))
            .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
    );
    let on_disk: Value = serde_json::from_slice(
        &pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "replace-policy",
        )
        .unwrap(),
    )
    .unwrap();
    assert!(on_disk.get("owner").is_none());

    let request =
        Request::put(format!("/npm/replace-policy/-rev/{}", replacement["_rev"].as_str().unwrap()))
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {admin}"))
            .body(Body::from(serde_json::to_vec(&replacement).unwrap()))
            .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );
    let on_disk: Value = serde_json::from_slice(
        &pnpr_fixtures::read_hosted_document(
            &storage,
            "",
            pnpr_storage::Ecosystem::Npm,
            "replace-policy",
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(on_disk["owner"], "admin");
}

/// Two different versions of the same package, published concurrently,
/// both survive: the per-package serialization guard makes each publish
/// read-merge-write atomic, so neither overwrites the other's version
/// (the lost-update the guard exists to prevent). Without the guard the
/// two publishes can read the same empty packument and the second write
/// clobbers the first version.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_publishes_of_distinct_versions_all_survive() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage.clone()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    let publish = |version: &'static str| {
        let app = app.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let body = publish_doc("racer", version, version.as_bytes());
            let request = Request::put("/npm/racer")
                .header("content-type", "application/json")
                .header("Authorization", format!("Bearer {token}"))
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap();
            app.oneshot(request).await
                .unwrap()
                .status()
        })
    };

    let first_publish = publish("1.0.0");
    let second_publish = publish("2.0.0");
    let (first, second) = tokio::join!(first_publish, second_publish);
    let first = first.unwrap();
    let second = second.unwrap();
    assert_eq!(first, StatusCode::CREATED);
    assert_eq!(second, StatusCode::CREATED);

    let on_disk =
        pnpr_fixtures::read_hosted_document(&storage, "", pnpr_storage::Ecosystem::Npm, "racer")
            .ok_or("no hosted document")
            .expect("packument written");
    let packument: Value = serde_json::from_slice(&on_disk).unwrap();
    assert_eq!(packument["versions"]["1.0.0"]["version"], "1.0.0", "1.0.0 must survive");
    assert_eq!(packument["versions"]["2.0.0"]["version"], "2.0.0", "2.0.0 must survive");
}

#[tokio::test]
async fn unpublishing_last_version_removes_package_from_reads_and_search() {
    let tmp = TempDir::new().unwrap();
    let storage = tmp.path().to_path_buf();
    let app = router(static_config(storage));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;

    let body = publish_doc("@scope/last-ver", "1.0.0", b"bytes");
    let publish = Request::put("/npm/@scope/last-ver")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(publish)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );

    let search_before = app
        .clone()
        .oneshot(
            Request::get("/npm/-/v1/search?text=last-ver")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(search_before.status(), StatusCode::OK);
    let search_before = body_json(search_before.into_body()).await;
    assert_eq!(search_before["total"], json!(1));
    assert_eq!(search_before["objects"][0]["package"]["name"], json!("@scope/last-ver"));
    assert_eq!(search_before["objects"][0]["package"]["version"], json!("1.0.0"));
    assert_eq!(search_before["objects"][0]["package"]["publisher"], json!({ "username": "alice" }));
    assert_eq!(
        search_before["objects"][0]["package"]["maintainers"],
        json!([{ "username": "alice" }]),
    );

    let delete = Request::delete("/npm/@scope/last-ver@1.0.0")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(delete)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED,
    );

    let packument = app
        .clone()
        .oneshot(
            Request::get("/npm/@scope/last-ver")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(packument.status(), StatusCode::NOT_FOUND);

    let search_after = app
        .oneshot(
            Request::get("/npm/-/v1/search?text=last-ver")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(search_after.status(), StatusCode::OK);
    let search_after = body_json(search_after.into_body()).await;
    assert_eq!(search_after["total"], json!(0));
    assert_eq!(search_after["objects"], json!([]));
}

#[tokio::test]
async fn publish_and_rewrite_ignore_submitted_time() {
    const BACKDATED: &str = "2000-01-01T00:00:00.000Z";
    let tmp = TempDir::new().unwrap();
    let app = router(static_config(tmp.path().to_path_buf()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;
    let read_for_write = || async {
        let response = app
            .clone()
            .oneshot(
                Request::get("/npm/backdated?write=true")
                    .header("Authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        body_json(response.into_body()).await
    };

    for version in ["1.0.0", "2.0.0"] {
        let mut body = publish_doc("backdated", version, version.as_bytes());
        body["time"] = json!({ "created": BACKDATED, "modified": BACKDATED, version: BACKDATED });
        let request = Request::put("/npm/backdated")
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let response = app
            .clone()
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
    }
    let published = read_for_write().await;
    let stored_time = published["time"]
        .as_object()
        .unwrap()
        .clone();
    for key in ["created", "modified", "1.0.0", "2.0.0"] {
        let value = stored_time[key].as_str().unwrap();
        assert_ne!(value, BACKDATED, "time.{key} must come from the registry clock");
    }

    let mut rewrite = published.clone();
    rewrite["versions"]
        .as_object_mut()
        .unwrap()
        .remove("1.0.0");
    rewrite["time"] = json!({ "created": BACKDATED, "modified": BACKDATED, "2.0.0": BACKDATED });
    let request =
        Request::put(format!("/npm/backdated/-rev/{}", rewrite["_rev"].as_str().unwrap()))
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&rewrite).unwrap()))
            .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let mut rewritten = read_for_write().await["time"]
        .as_object()
        .unwrap()
        .clone();
    let modified = rewritten.remove("modified").unwrap();
    let modified = modified.as_str().unwrap();
    assert_ne!(modified, BACKDATED);
    assert!(
        modified >= stored_time["modified"].as_str().unwrap(),
        "the rewrite must not move time.modified back",
    );
    let mut expected = stored_time;
    expected.remove("1.0.0");
    expected.remove("modified");
    assert_eq!(rewritten, expected);
}

#[tokio::test]
async fn a_rewrite_that_removes_no_version_keeps_the_stored_time() {
    const BACKDATED: &str = "2000-01-01T00:00:00.000Z";
    let tmp = TempDir::new().unwrap();
    let app = router(static_config(tmp.path().to_path_buf()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;
    let read_for_write = || async {
        let response = app
            .clone()
            .oneshot(
                Request::get("/npm/unchanged?write=true")
                    .header("Authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        body_json(response.into_body()).await
    };
    let body = publish_doc("unchanged", "1.0.0", b"1.0.0");
    let request = Request::put("/npm/unchanged")
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let published = read_for_write().await;

    let mut rewrite = published.clone();
    rewrite["time"]["modified"] = json!(BACKDATED);
    let request =
        Request::put(format!("/npm/unchanged/-rev/{}", rewrite["_rev"].as_str().unwrap()))
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&rewrite).unwrap()))
            .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    assert_eq!(read_for_write().await["time"], published["time"]);
}

#[tokio::test]
async fn a_rewrite_that_changes_a_tag_moves_modified() {
    let tmp = TempDir::new().unwrap();
    let app = router(static_config(tmp.path().to_path_buf()));
    let (app, token) = add_user_and_get_token(app, "alice", "secret123").await;
    let read_for_write = || async {
        let response = app
            .clone()
            .oneshot(
                Request::get("/npm/retagged?write=true")
                    .header("Authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        body_json(response.into_body()).await
    };
    for version in ["1.0.0", "2.0.0"] {
        let body = publish_doc("retagged", version, version.as_bytes());
        let request = Request::put("/npm/retagged")
            .header("content-type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let response = app
            .clone()
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
    }
    let published = read_for_write().await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let mut rewrite = published.clone();
    rewrite["dist-tags"]["previous"] = json!("1.0.0");
    let request = Request::put(format!("/npm/retagged/-rev/{}", rewrite["_rev"].as_str().unwrap()))
        .header("content-type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(serde_json::to_vec(&rewrite).unwrap()))
        .unwrap();
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    let rewritten = read_for_write().await;
    assert_eq!(rewritten["dist-tags"]["previous"], "1.0.0");
    assert!(
        rewritten["time"]["modified"].as_str().unwrap()
            > published["time"]["modified"].as_str().unwrap(),
        "a rewrite that changes the package must move time.modified forward",
    );
}
