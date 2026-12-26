//! A new hosted registry serves nobody until a grant covers it, whichever way
//! it was created.

use super::{
    GRANTS,
    app_router,
    config_path,
    grant_names,
    load_config,
    login,
    put_grant,
    reload_config,
    send,
};
use axum::http::StatusCode;
use pnpr::Config;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
};
use pnpr_storage::{
    HostedDocumentVersion,
    Storage,
};
use serde_json::{
    Value,
    json,
};
use tempfile::TempDir;

const REGISTRIES: &str = "/-/pnpr/v0/admin/registries";

struct Callers {
    root: String,
    member: String,
    nonmember: String,
}

/// A hosted registry, its namespace, and the team `member` is in.
struct Hosted<'a> {
    key: &'a str,
    namespace: &'a str,
    team: &'a str,
}

impl Hosted<'_> {
    fn package(&self, name: &str) -> String {
        format!("/npm/~{}/{name}", self.key)
    }
}

async fn callers(app: &axum::Router) -> Callers {
    Callers {
        root: login(app, "root").await,
        member: login(app, "carol").await,
        nonmember: login(app, "bob").await,
    }
}

/// Store a package without a request, so a denied read is told apart from a
/// missing package.
async fn store_package(config: &Config, namespace: &str, name: &str) {
    let package = CanonicalPackageName::parse(name, Ecosystem::Npm).unwrap();
    let document = json!({ "name": name, "versions": {}, "dist-tags": {} }).to_string();
    Storage::from_config(&config.storage)
        .unwrap()
        .for_hosted(namespace, Ecosystem::Npm)
        .write_hosted_document_if_current(
            &package,
            document.as_bytes(),
            Some(&HostedDocumentVersion::Unversioned),
            None,
        )
        .await
        .unwrap();
}

async fn get(app: &axum::Router, path: &str, token: Option<&str>) -> StatusCode {
    send(app, "GET", path, token, None).await.0
}

async fn publish(
    app: &axum::Router,
    hosted: &Hosted<'_>,
    name: &str,
    token: Option<&str>,
) -> StatusCode {
    let document = crate::npm::publish_doc(name, "1.0.0", b"tarball-contents");
    send(app, "PUT", &hosted.package(name), token, Some(document)).await.0
}

async fn assert_denied(app: &axum::Router, hosted: &Hosted<'_>, callers: &Callers) {
    for token in [None, Some(&callers.root), Some(&callers.member), Some(&callers.nonmember)] {
        let token = token.map(String::as_str);
        assert_eq!(get(app, &hosted.package("existing"), token).await, StatusCode::NOT_FOUND);
        let status = publish(app, hosted, "first", token).await;
        assert!(status.is_client_error(), "{status}");
    }
}

async fn grant(app: &axum::Router, callers: &Callers, hosted: &Hosted<'_>, subjects: Value) {
    let body = json!({ "registries": [hosted.key], "subjects": subjects });
    let (status, stored) = put_grant(app, &callers.root, hosted.key, body).await;
    assert_eq!(status, StatusCode::OK, "{stored}");
}

/// The statuses of the metadata and the archive of `first`.
async fn reads(app: &axum::Router, hosted: &Hosted<'_>, token: Option<&str>) -> [StatusCode; 2] {
    let metadata = hosted.package("first");
    let archive = format!("{metadata}/-/first-1.0.0.tgz");
    [get(app, &metadata, token).await, get(app, &archive, token).await]
}

const READABLE: [StatusCode; 2] = [StatusCode::OK; 2];
const MASKED: [StatusCode; 2] = [StatusCode::NOT_FOUND; 2];

/// `hosted` was just created: it denies everyone, and then admits exactly
/// whom each explicit grant names.
async fn assert_opens_only_by_grant(app: &axum::Router, config: &Config, hosted: Hosted<'_>) {
    let callers = callers(app).await;
    let (_, listed) = send(app, "GET", GRANTS, Some(&callers.root), None).await;
    for grant in listed["grants"].as_array().unwrap() {
        let registries = grant["registries"].as_array().unwrap();
        assert!(!registries.contains(&json!(hosted.key)), "{grant}");
    }
    store_package(config, hosted.namespace, "existing").await;
    assert_denied(app, &hosted, &callers).await;

    let team = format!("team:{}", hosted.team);
    grant(app, &callers, &hosted, json!({ team: ["read", "publish"] })).await;
    let (member, nonmember) = (Some(callers.member.as_str()), Some(callers.nonmember.as_str()));
    assert_eq!(publish(app, &hosted, "first", member).await, StatusCode::CREATED);
    assert_eq!(reads(app, &hosted, member).await, READABLE);
    assert_eq!(reads(app, &hosted, nonmember).await, MASKED);
    assert_eq!(reads(app, &hosted, None).await, MASKED);

    grant(app, &callers, &hosted, json!({ "$authenticated": ["read"] })).await;
    assert_eq!(reads(app, &hosted, nonmember).await, READABLE);
    assert_eq!(reads(app, &hosted, None).await, MASKED);
    assert_eq!(publish(app, &hosted, "second", nonmember).await, StatusCode::FORBIDDEN);

    grant(app, &callers, &hosted, json!({ "$all": ["read"] })).await;
    assert_eq!(reads(app, &hosted, None).await, READABLE);
    assert_eq!(publish(app, &hosted, "second", None).await, StatusCode::UNAUTHORIZED);
    assert_eq!(publish(app, &hosted, "second", nonmember).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_hosted_registry_of_the_first_startup_opens_only_by_grant() {
    let dir = TempDir::new().unwrap();
    let yaml = format!(
        "storage: {}\nauth:\n  admins: [alice]\n  registryAdmins: [root]\n",
        dir.path().join("storage").display(),
    );
    std::fs::write(config_path(dir.path()), yaml).unwrap();
    let config = reload_config(dir.path());
    let app = app_router(config.clone());
    let root = login(&app, "root").await;
    assert_eq!(grant_names(&app, &root).await, ["npmjs"]);

    let alice = login(&app, "alice").await;
    let teams = "/npm/~local/-/org/acme/team";
    let bob = login(&app, "bob").await;
    let create = Some(json!({ "name": "readers" }));
    assert_eq!(send(&app, "PUT", teams, Some(&bob), create.clone()).await.0, StatusCode::NOT_FOUND);
    let (status, team) = send(&app, "PUT", teams, Some(&root), create).await;
    assert_eq!(status, StatusCode::CREATED);
    let add = Some(json!({ "user": "carol" }));
    let (status, _) =
        send(&app, "PUT", "/npm/~local/-/team/acme/readers/user", Some(&alice), add).await;
    assert_eq!(status, StatusCode::CREATED);
    let team = team["id"].as_str().unwrap();
    let hosted = Hosted { key: "local", namespace: "local", team };
    assert_opens_only_by_grant(&app, &config, hosted).await;
}

#[tokio::test]
async fn an_imported_hosted_registry_opens_only_by_grant() {
    let dir = TempDir::new().unwrap();
    let config = load_config(dir.path()).await;
    let file = dir.path().join("registries.yaml");
    let export = pnpr::RegistriesSubcommand::Export { out: Some(file.clone()) };
    pnpr::run_command(&config, pnpr::Command::Registries { action: export })
        .await
        .unwrap();
    let mut document: Value =
        serde_saphyr::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    document["registries"]["vault"] = json!({ "type": "hosted", "namespace": "vault" });
    std::fs::write(&file, document.to_string()).unwrap();
    let import = pnpr::RegistriesSubcommand::Import { file, dry_run: false, check: false };
    pnpr::run_command(&config, pnpr::Command::Registries { action: import })
        .await
        .unwrap();

    let app = app_router(reload_config(dir.path()));
    let hosted = Hosted { key: "vault", namespace: "vault", team: "readers" };
    assert_opens_only_by_grant(&app, &config, hosted).await;
}

#[tokio::test]
async fn a_hosted_registry_the_admin_api_adds_opens_only_by_grant() {
    let entry = json!({ "type": "hosted", "namespace": "vault" });
    for whole_document in [false, true] {
        let dir = TempDir::new().unwrap();
        let config = load_config(dir.path()).await;
        let app = app_router(config.clone());
        let root = login(&app, "root").await;
        let (path, body) = if whole_document {
            let (_, mut document) = send(&app, "GET", REGISTRIES, Some(&root), None).await;
            document["registries"]["vault"] = entry.clone();
            (REGISTRIES.to_string(), document)
        } else {
            (format!("{REGISTRIES}/vault"), entry.clone())
        };
        let (status, outcome) = send(&app, "PUT", &path, Some(&root), Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{outcome}");
        let hosted = Hosted { key: "vault", namespace: "vault", team: "readers" };
        assert_opens_only_by_grant(&app, &config, hosted).await;
    }
}

#[tokio::test]
async fn an_upstream_turned_into_a_hosted_registry_leaves_its_grants_behind() {
    let dir = TempDir::new().unwrap();
    let config = load_config(dir.path()).await;
    let app = app_router(config.clone());
    let root = login(&app, "root").await;
    let path = format!("{REGISTRIES}/vault");
    let upstream =
        json!({ "type": "upstream", "url": "https://registry.npmjs.org/", "public": true });
    assert_eq!(send(&app, "PUT", &path, Some(&root), Some(upstream)).await.0, StatusCode::OK);
    let (_, seeded) = send(&app, "GET", &format!("{GRANTS}/vault"), Some(&root), None).await;
    assert_eq!(seeded["subjects"], json!({ "$all": ["cache", "read"] }));

    let entry = json!({ "type": "hosted", "namespace": "vault" });
    assert_eq!(send(&app, "PUT", &path, Some(&root), Some(entry)).await.0, StatusCode::OK);
    let hosted = Hosted { key: "vault", namespace: "vault", team: "readers" };
    assert_opens_only_by_grant(&app, &config, hosted).await;
}

#[tokio::test]
async fn a_grant_on_every_registry_covers_a_new_hosted_registry() {
    let dir = TempDir::new().unwrap();
    let config = load_config(dir.path()).await;
    let app = app_router(config.clone());
    let root = login(&app, "root").await;
    let every = json!({ "registries": ["*"], "subjects": { "$authenticated": ["read"] } });
    assert_eq!(put_grant(&app, &root, "every", every).await.0, StatusCode::OK);
    let entry = json!({ "type": "hosted", "namespace": "vault" });
    let path = format!("{REGISTRIES}/vault");
    assert_eq!(send(&app, "PUT", &path, Some(&root), Some(entry)).await.0, StatusCode::OK);
    store_package(&config, "vault", "existing").await;
    let bob = login(&app, "bob").await;
    assert_eq!(get(&app, "/npm/~vault/existing", Some(&bob)).await, StatusCode::OK);
    assert_eq!(get(&app, "/npm/~vault/existing", None).await, StatusCode::NOT_FOUND);
}
